"""Запрос к Gemini с подстраховкой от перегрузки.

При сбое 5xx запрос повторяется или уходит запасной модели того же провайдера.
Если ответ не начался вовремя, параллельно запускается ещё одна попытка; побеждает та, что ответила первой.
"""

from __future__ import annotations

import json
import queue
import re
import threading
import time
from typing import Any, Callable

from .logutil import setup_logging
from .openai_client import TIMEOUT_REASON, ApiError, OpenAIClient, is_lite

log = setup_logging()

FAST = "gemini-3.5-flash-lite"
SPARE = "gemini-3-flash-preview"  # запасная для самой быстрой модели
HEDGE_LITE, HEDGE_HEAVY = 3.0, 10.0
DEADLINE = 25.0
IDLE = 30.0
PAUSE = 0.4
COOLDOWN = 180.0
MAX_COOLDOWN = 1200.0

# Модель -> момент, до которого её не ждём первой, и число неудач подряд.
_RESTING: dict[str, float] = {}
_STRIKES: dict[str, int] = {}


def resting(model: str) -> bool:
    return _RESTING.get(model, 0) > time.monotonic()


def rest(model: str) -> bool:
    """Каждая неудача подряд удлиняет перерыв, чтобы не ждать перегруженную модель снова и снова."""
    if is_lite(model) or resting(model):
        return False
    strikes = _STRIKES[model] = _STRIKES.get(model, 0) + 1
    _RESTING[model] = time.monotonic() + min(MAX_COOLDOWN, COOLDOWN * 2 ** min(strikes - 1, 4))
    return True


def forgive(model: str) -> None:
    _RESTING.pop(model, None)
    _STRIKES.pop(model, None)


def backup_for(model: str) -> str:
    return SPARE if model == FAST else FAST


def _transient(exc: ApiError) -> bool:
    if exc.kind == "server":
        return exc.status >= 500 or exc.status == 408
    if exc.kind == "rejected" and exc.status == 0:
        # Ошибка посреди потока без кода.
        return bool(re.search(r"high demand|overloaded|unavailable|internal|try again", exc.detail, re.I))
    return exc.kind == "empty" or (exc.kind == "network" and exc.reason == TIMEOUT_REASON)


def _slack(payload: dict) -> float:
    """Добавка к ожиданию для длинных запросов и картинок."""
    size, images = 0, 0
    for m in payload.get("messages") or []:
        content = m.get("content") or ""
        if isinstance(content, list):
            for part in content:
                if isinstance(part, dict) and part.get("type") == "image_url":
                    images += 1
                elif isinstance(part, dict):
                    size += len(part.get("text") or "")
        else:
            size += len(content)
        if m.get("tool_calls"):
            size += len(json.dumps(m["tool_calls"], ensure_ascii=False))
    return min(10.0, max(0, size - 30000) / 30000 + 3.0 * min(images, 2))


def _foreign(payload: dict) -> dict:
    """Подписи вызовов другой модели заменяются общей заглушкой при подготовке запроса."""
    out = []
    for m in payload.get("messages") or []:
        if m.get("tool_calls"):
            m = {**m, "tool_calls": [{k: v for k, v in c.items() if k != "extra_content"} for c in m["tool_calls"]]}
        out.append(m)
    return {**payload, "messages": out}


class _Try:
    def __init__(self, client: OpenAIClient) -> None:
        self.client = client
        self.stop = threading.Event()


class GeminiRace:
    """Клиент одного хода с тем же интерфейсом, что нужен циклу диалога."""

    def __init__(self, base: OpenAIClient, on_switch: Callable[[str], None] | None = None) -> None:
        self.base = base
        self.model = base.model
        self.max_output = base.max_output
        self.backup = backup_for(base.model)
        self.on_switch = on_switch
        self.switched = False
        self.authors: set[str] = set()  # модели, чьи вызовы инструментов лежат в текущем ходе

    def _client(self, model: str) -> OpenAIClient:
        c = OpenAIClient(self.base.base_url, model, self.base._key, flavor="gemini", max_output=self.max_output)
        c.max_wait = -1  # при лимите сразу пробуем другую модель
        return c

    def _plan(self) -> list[str]:
        if self.switched or resting(self.model):
            return [self.backup, self.backup]
        if is_lite(self.model):
            return [self.model, self.model, self.backup]
        return [self.model, self.backup, self.backup]

    def stream(self, payload: dict[str, Any], cancel_event: threading.Event | None = None,
               on_text: Callable[[str], None] | None = None, timeout: float | None = None) -> dict[str, Any]:
        plan = self._plan()
        extra = _slack(payload)
        idle = min(timeout or IDLE, IDLE)
        events: queue.Queue = queue.Queue()
        lock = threading.Lock()
        tries: list[_Try] = []
        live: list[_Try] = []
        state: dict[str, Any] = {"won": None, "closed": False}
        errors: list[tuple[str, ApiError]] = []

        def claim(t: _Try) -> bool:
            with lock:
                if state["won"] is None and not state["closed"]:
                    state["won"] = t
                    for other in tries:
                        if other is not t:
                            other.stop.set()
                return state["won"] is t

        def launch(model: str) -> None:
            t = _Try(self._client(model))
            t.client.on_start = lambda: claim(t)
            body = _foreign(payload) if self.authors - {model} else payload

            def show(text: str) -> None:
                if on_text is not None and claim(t):
                    on_text(text)

            def run() -> None:
                try:
                    events.put((t, t.client.stream(body, t.stop, show if on_text else None, idle), None))
                except ApiError as exc:
                    events.put((t, None, exc))
                except Exception:  # noqa: BLE001
                    events.put((t, None, ApiError("server", "сервис прислал непонятный ответ")))

            with lock:
                tries.append(t)
            live.append(t)
            threading.Thread(target=run, daemon=True).start()

        def close() -> None:
            with lock:
                state["closed"] = True
                for t in tries:
                    t.stop.set()

        def failure() -> ApiError:
            own = [e for m, e in errors if m == self.model]
            return (own or [e for _, e in errors] or [ApiError("network", TIMEOUT_REASON)])[-1]

        def won(t: _Try, message: dict) -> dict:
            model = t.client.model
            if message.get("tool_calls"):
                self.authors.add(model)
            if model == self.model:
                forgive(model)
            elif not self.switched:
                self.switched = True
                log.info("gemini: вместо %s отвечает %s", self.model, model)
                # О замене старшей модели сообщаем один раз за перерыв.
                if rest(self.model) and self.on_switch:
                    self.on_switch(model)
            return message

        def drop(model: str) -> None:
            plan[:] = [m for m in plan if m != model]

        started = launched = time.monotonic()
        launch(plan.pop(0))
        try:
            while True:
                if cancel_event is not None and cancel_event.is_set():
                    if state["won"] is None:
                        return {"content": "", "cancelled": True}
                    state["won"].stop.set()
                try:
                    t, message, exc = events.get(timeout=0.05)
                except queue.Empty:
                    if state["won"] is not None:
                        continue
                    now = time.monotonic()
                    if now - started > DEADLINE + extra:
                        with lock:
                            if state["won"] is not None:
                                continue
                            state["closed"] = True
                        log.info("gemini: %s молчит %.0f с", self.model, now - started)
                        raise ApiError("network", TIMEOUT_REASON)
                    last = tries[-1].client.model
                    if plan and now - launched > (HEDGE_LITE if is_lite(last) or last == SPARE else HEDGE_HEAVY) + extra:
                        launched = now
                        launch(plan.pop(0))
                    continue
                live.remove(t)
                model = t.client.model
                if exc is None:
                    if message.get("cancelled"):
                        if state["won"] is t:
                            return message
                        continue
                    if claim(t):
                        return won(t, message)
                    continue
                if state["won"] is t:
                    raise exc
                if state["won"] is not None:
                    continue
                errors.append((model, exc))
                log.info("gemini: %s не ответила: %s %s", model, exc.kind, exc.status)
                if exc.kind == "limit" and exc.status == 429:
                    drop(model)
                elif not _transient(exc):
                    if model == self.model:
                        raise exc
                    drop(model)  # запасная модель недоступна
                if not live:
                    if not plan or time.monotonic() - started > DEADLINE + extra:
                        raise failure()
                    if plan[0] == model and (cancel_event or threading.Event()).wait(PAUSE):
                        return {"content": "", "cancelled": True}
                    launched = time.monotonic()
                    launch(plan.pop(0))
        finally:
            close()
