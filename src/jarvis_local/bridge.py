from __future__ import annotations

import json
import os
import queue
import socket
import sys
import threading
import traceback
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from typing import Any
from urllib.parse import urlparse

from .chat_memory import MemoryKeeper
from .cloud_models import ModelStore, SetupError
from .mcp import McpError
from .safety import session_locked
from .docs import DOCS_DIR
from .llm import clean_history
from .logutil import setup_logging
from . import dictation, i18n, peer
from .paths import BRIDGE_PORT, REPORTS_DIR, RUNTIME_DIR
from .session import JarvisSession

HOST = "127.0.0.1"
PORT = BRIDGE_PORT
# Предел для запроса посторонней программы: весь текст должен поместиться в окно подтверждения.
EXTERNAL_LIMIT = 600
log = setup_logging("elfin-core")


class BridgeState:
    def __init__(self) -> None:
        self.clients: list[queue.Queue] = []
        self.lock = threading.Lock()
        self.confirm_lock = threading.Lock()
        self.pending: dict[str, dict[str, Any]] = {}
        self.session = JarvisSession(emit=self.emit, confirm=self.confirm, speak_enabled=False, bridge_mode=True)
        self.busy = threading.Lock()
        self.generation = 0
        self.turn_lock = threading.Lock()
        self.active_cancel: threading.Event | None = None
        # Последний ход, попавший в контекст: (номер хода, чат, длина истории до него).
        self.last_turn: tuple[str, str, int] | None = None
        self.cuts: dict[str, str | None] = {}
        self.session._turn_local = threading.local()
        # Контекст диалогов по чатам. На диск его пишет клиент.
        self.chat_id = ""
        self.chats: dict[str, list[dict[str, Any]]] = {}
        self.next_chat = ""
        self.turn = threading.local()
        self.session.client.on_history = self.emit_context
        self.keeper = MemoryKeeper(
            self.session.client.context_plan,
            on_summary=lambda chat_id, summary: self.emit("summary", {"chat_id": chat_id, "summary": summary}),
            is_private=lambda: self.session.private_mode,
            log=log.info,
        )
        self.session.models = ModelStore()
        self.session.models.on_change = lambda snap: self.emit("models", snap)
        self.external = threading.Lock()

    def emit_context(self) -> None:
        if self.chat_id:
            history = self.session.client.dialog()
            self.emit("context", {"chat_id": self.chat_id, "history": history})
            keeper = getattr(self, "keeper", None)
            if keeper is not None:
                keeper.update(self.chat_id, history)

    def offer_chat(self, body: dict) -> str:
        """Принимает контекст чата от клиента. Уже известный мосту контекст свежее присланного."""
        chat_id = str(body.get("chat_id") or "")
        if chat_id:
            fresh = None
            with self.lock:
                if chat_id not in self.chats or body.get("replace"):
                    fresh = self.chats[chat_id] = clean_history(body.get("history"))
                    if chat_id == self.chat_id:
                        self.chat_id = ""
            keeper = getattr(self, "keeper", None)
            if keeper is not None:
                # Без явного признака приватности производные данные на диск не попадают.
                private = body.get("private") if isinstance(body.get("private"), bool) else None
                if fresh is not None:
                    keeper.attach(chat_id, fresh, body.get("summary"), private, bool(body.get("has_private")))
                else:
                    keeper.set_private(chat_id, private)
        return chat_id

    def use_chat(self, chat_id: str) -> None:
        """Вызывается под self.busy."""
        if not chat_id or chat_id == self.chat_id:
            return
        with self.lock:
            if self.chat_id:
                self.chats[self.chat_id] = self.session.client.dialog()
            self.session.client.load_history(self.chats.get(chat_id))
            self.chat_id = chat_id
            keeper = getattr(self, "keeper", None)
            if keeper is not None:
                self.session.client.memory = keeper.chats.get(chat_id)

    def select_chat(self, body: dict) -> None:
        chat_id = self.offer_chat(body)
        if not chat_id:
            return
        self.next_chat = chat_id
        self._apply_next_chat()

    def _apply_next_chat(self) -> None:
        if self.next_chat and self.busy.acquire(blocking=False):
            try:
                chat_id, self.next_chat = self.next_chat, ""
                self.use_chat(chat_id)
            finally:
                self.busy.release()

    def run_turn(self, chat_id: str, work) -> None:
        keeper = getattr(self, "keeper", None)
        if keeper is not None:
            keeper.begin_turn()
        try:
            with self.busy:
                self.use_chat(chat_id)
                self.turn.chat_id = chat_id
                try:
                    work()
                finally:
                    self.turn.chat_id = ""
        finally:
            if keeper is not None:
                keeper.end_turn()
        self._apply_next_chat()

    def emit(self, event: str, payload: dict[str, Any]) -> None:
        item = {"event": event, **i18n.event(event, payload)}
        turn_chat = getattr(getattr(self, "turn", None), "chat_id", "")
        if turn_chat:
            item.setdefault("chat_id", turn_chat)
        turn_id = getattr(getattr(self, "turn", None), "turn_id", "")
        if turn_id:
            item.setdefault("turn", turn_id)
        with self.lock:
            clients = list(self.clients)
        for client in clients:
            try:
                client.put_nowait(item)
            except Exception:
                pass

    def cancel_turns(self) -> int:
        """Отменяет текущий и ожидающие ходы. Возвращает номер нового поколения."""
        with self.turn_lock:
            self.generation += 1
            gen = self.generation
            if self.active_cancel is not None:
                self.active_cancel.set()
                self.session.interrupt_reply()
        with self.confirm_lock:
            for waiter in self.pending.values():
                waiter["ok"] = False
                waiter["event"].set()
        return gen

    def interrupt(self, turn_id: str, spoken: str | None) -> int:
        """Обрывает ход и оставляет в контексте только то, что пользователь успел услышать."""
        if turn_id:
            with self.turn_lock:
                self.cuts[turn_id] = spoken
        gen = self.cancel_turns()
        if turn_id:
            threading.Thread(target=self._apply_cut, args=(turn_id,), daemon=True).start()
        return gen

    def _apply_cut(self, turn_id: str) -> None:
        with self.busy:
            self._cut_locked(turn_id)

    def _cut_locked(self, turn_id: str) -> None:
        with self.turn_lock:
            if turn_id not in self.cuts:
                return
            spoken = self.cuts.pop(turn_id)
        last = self.last_turn
        if not last or last[0] != turn_id:
            return
        _, chat_id, before = last
        if chat_id:
            self.use_chat(chat_id)
        if len(self.session.client.history) > before:
            self.session.client.cut_last(spoken)

    def confirm(self, title: str, body: str) -> bool:
        cid = os.urandom(8).hex()
        waiter = {"event": threading.Event(), "ok": False}
        with self.confirm_lock:
            cancel = getattr(getattr(self.session, "_turn_local", None), "cancel", None)
            if cancel is not None and cancel.is_set():
                return False
            self.pending[cid] = waiter
        self.emit("confirm", {"id": cid, "title": title, "body": body})
        # Описание нового навыка читают дольше обычного вопроса.
        waiter["event"].wait(timeout=180 if title == "Новый навык" else 45)
        with self.confirm_lock:
            self.pending.pop(cid, None)
        return bool(waiter["ok"])

    def resolve_confirm(self, cid: str, ok: bool) -> dict:
        with self.confirm_lock:
            waiter = self.pending.get(cid)
        if not waiter:
            return {"ok": False, "detail": "подтверждение не найдено"}
        waiter["ok"] = bool(ok)
        waiter["event"].set()
        return {"ok": True}

    def subscribe(self) -> queue.Queue:
        q: queue.Queue = queue.Queue()
        with self.lock:
            self.clients.append(q)
        return q

    def unsubscribe(self, q: queue.Queue) -> None:
        with self.lock:
            if q in self.clients:
                self.clients.remove(q)


STATE: BridgeState | None = None


def _json_body(handler: BaseHTTPRequestHandler) -> dict:
    length = int(handler.headers.get("Content-Length") or 0)
    if length <= 0:
        return {}
    raw = handler.rfile.read(length)
    if not raw:
        return {}
    data = json.loads(raw.decode("utf-8"))
    return data if isinstance(data, dict) else {}


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, fmt: str, *args: Any) -> None:
        log.info("%s " + fmt, self.address_string(), *args)

    def _send(self, code: int, payload: dict | list, content_type: str = "application/json") -> None:
        if i18n.localized() and urlparse(self.path).path not in {"/health", "/v1/health", "/v1/lists"}:
            payload = i18n.fields(payload)
        raw = json.dumps(payload, ensure_ascii=False).encode("utf-8")
        self.send_response(code)
        self.send_header("Content-Type", content_type + "; charset=utf-8")
        self.send_header("Content-Length", str(len(raw)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(raw)

    def do_GET(self) -> None:  # noqa: N802
        assert STATE is not None
        path = urlparse(self.path).path
        if not self._trusted():
            self._deny()
            return
        if path in {"/health", "/v1/health"}:
            info = STATE.session.health()
            info["ok"] = True
            info["bridge"] = True
            info["client_trusted"] = self._owner_client()
            if info["client_trusted"]:
                # Окно сверяется с этим значением и передаёт режим, только если он отличается.
                info["private_mode"] = bool(getattr(STATE.session, "private_mode", False))
            mem = getattr(STATE.session.client, "memory", None)
            info["context"] = {
                "embeddings": STATE.keeper.embedder.ready,
                "vectors": len(mem.vectors) if mem else 0,
                "summary_until": (mem.summary or {}).get("until_turn", 0) if mem else 0,
                "summarizing": STATE.keeper._running is not None,
            }
            self._send(200, info)
            return
        if path in {"/v1/lists", "/v1/models", "/v1/mcp", "/v1/events"} and not self._owner_client():
            self._deny()
            return
        if path == "/v1/language":
            self._send(200, {"ok": True, "language": i18n.current(), "available": i18n.available()})
            return
        if path == "/v1/lists":
            self._send(200, STATE.session.snapshot_lists())
            return
        if path == "/v1/models":
            self._send(200, STATE.session.models.snapshot())
            return
        if path == "/v1/mcp":
            self._send(200, STATE.session.mcp.snapshot())
            return
        if path == "/v1/events":
            self._stream_events()
            return
        self._send(404, {"ok": False, "detail": "нет такого пути"})

    def do_POST(self) -> None:  # noqa: N802
        assert STATE is not None
        path = urlparse(self.path).path
        if not self._trusted():
            self._deny()
            return
        owner = self._owner_client()
        if not owner and path not in {"/v1/utterance", "/v1/stop"}:
            self._deny()
            return
        try:
            if not owner and int(self.headers.get("Content-Length") or 0) > 16384:
                self._deny()
                return
            body = _json_body(self)
        except Exception:
            self._send(400, {"ok": False, "detail": "некорректный JSON"})
            return
        try:
            if path == "/v1/utterance" and not owner:
                self._external(body)
                return
            if path == "/v1/policy":
                self._policy(body)
                return
            if path == "/v1/models":
                self._models(body)
                return
            if path == "/v1/mcp":
                self._mcp(body)
                return
            if path == "/v1/utterance":
                self._utterance(body, "window")
                return
            if path == "/v1/stop":
                STATE.cancel_turns()
                STATE.session.emergency_stop()
                self._send(200, {"ok": True})
                return
            if path == "/v1/interrupt":
                spoken = body.get("spoken")
                STATE.interrupt(str(body.get("turn") or ""), spoken if isinstance(spoken, str) else None)
                self._send(200, {"ok": True})
                return
            if path == "/v1/confirm":
                self._send(200, STATE.resolve_confirm(str(body.get("id") or ""), bool(body.get("ok"))))
                return
            if path == "/v1/web_mode":
                STATE.session.set_web_mode(str(body.get("mode") or "on_request"), quiet=body.get("quiet") is True)
                self._send(200, {"ok": True, "mode": STATE.session.web.mode})
                return
            if path == "/v1/private":
                if body.get("enabled"):
                    STATE.keeper.flips += 1
                STATE.session.set_private(bool(body.get("enabled")), quiet=body.get("quiet") is True)
                self._send(200, {"ok": True})
                return
            if path == "/v1/language":
                self._send(200, STATE.session.set_language(str(body.get("language") or "")))
                return
            if path == "/v1/style":
                self._send(
                    200,
                    STATE.session.set_style(
                        str(body.get("preset") or "jarvis"),
                        str(body.get("address") or "ty"),
                        emotion=str(body.get("emotion") or "normal"),
                        profanity=str(body.get("profanity") or "off"),
                    ),
                )
                return
            if path == "/v1/memory":
                self._send(200, self._memory(body))
                return
            if path == "/v1/skill":
                self._send(200, self._skill(body))
                return
            if path == "/v1/task":
                self._send(200, self._task(body))
                return
            if path == "/v1/schedule":
                self._send(200, self._schedule(body))
                return
            if path == "/v1/lesson":
                self._send(200, self._lesson(body))
                return
            if path == "/v1/look":
                query = str(body.get("query") or "Посмотри на экран")
                chat_id = STATE.offer_chat(body)
                if chat_id:
                    def look() -> None:
                        STATE.session._turn_local.private = bool(body.get("private"))
                        STATE.session.client.private_turn = STATE.session._private
                        try:
                            STATE.session.look_screen(query)
                        finally:
                            STATE.session._turn_local.private = False

                    threading.Thread(target=STATE.run_turn, args=(chat_id, look), daemon=True).start()
                else:
                    threading.Thread(target=STATE.session.look_screen, args=(query,), daemon=True).start()
                self._send(200, {"ok": True})
                return
            if path == "/v1/enroll":
                self._send(200, self._enroll(body))
                return
            if path == "/v1/dictation":
                self._send(200, dictation.insert_text(
                    str(body.get("text") or ""),
                    confirm_open=body.get("confirm_open") is True,
                ))
                return
            if path == "/v1/context":
                STATE.select_chat(body)
                self._send(200, {"ok": True})
                return
            if path == "/v1/reset":
                STATE.session.client.reset()
                self._send(200, {"ok": True})
                return
        except Exception as exc:
            log.info("ошибка моста: %s", exc)
            self._send(500, {"ok": False, "detail": str(exc)})
            return
        self._send(404, {"ok": False, "detail": "нет такого пути"})

    def _trusted(self) -> bool:
        """Страницы в браузере к мосту не допускаются."""
        host = (self.headers.get("Host") or "").rsplit(":", 1)[0].lower()
        browser = ("Origin", "Referer", "Sec-Fetch-Site", "Sec-Fetch-Mode", "Sec-Fetch-Dest")
        return host in {"127.0.0.1", "localhost"} and not any(self.headers.get(h) for h in browser)

    def _deny(self) -> None:
        self.close_connection = True
        try:
            # Непрочитанное тело запроса обрывает соединение раньше ответа.
            length = int(self.headers.get("Content-Length") or 0)
            if 0 < length <= 1_000_000:
                self.rfile.read(length)
        except Exception:
            pass
        self._send(403, {"ok": False, "detail": "запрос отклонён: управлять ядром можно только из окна Элфина"})

    def _owner_client(self) -> bool:
        assert STATE is not None
        access = getattr(getattr(STATE.session, "gate", None), "access", None)
        if access is None or not access.owner_sid_ok():
            return False
        try:
            server = self.connection.getsockname()[:2]
        except Exception:
            return False
        return peer.is_owner_client(tuple(self.client_address[:2]), tuple(server), getattr(access, "owner_sid", ""))

    def _external(self, body: dict) -> None:
        """Запрос посторонней программы выполняется только после подтверждения в окне."""
        assert STATE is not None
        text = str(body.get("text") or "").strip()
        if not text or len(text) > EXTERNAL_LIMIT:
            self._send(400, {"ok": False, "detail": f"нужен текст до {EXTERNAL_LIMIT} символов"})
            return
        if not STATE.clients:
            self._send(409, {"ok": False, "detail": "окно Элфина закрыто, подтвердить запрос некому"})
            return
        if not STATE.external.acquire(blocking=False):
            self._send(429, {"ok": False, "detail": "предыдущий запрос ещё выполняется"})
            return
        try:
            self._utterance({"text": text, "source": "text"}, "external", STATE.external.release)
        except Exception:
            STATE.external.release()
            raise

    def _policy(self, body: dict) -> None:
        assert STATE is not None
        access = STATE.session.gate.access
        wanted = body.get("confirm_text")
        if not isinstance(wanted, bool):
            self._send(400, {"ok": False, "detail": "нужно поле confirm_text"})
            return
        if access.locked_session or session_locked():
            self._send(200, {"ok": False, "confirm_text": access.confirm_text(), "detail": "Доступ заблокирован"})
            return
        if not wanted and access.confirm_text() and not STATE.confirm(
                "Проверка владельца", "Отключить подтверждение каждого сообщения, набранного в окне?"):
            self._send(200, {"ok": False, "confirm_text": True, "detail": "Подтверждение сообщений осталось включено"})
            return
        access.set_confirm_text(wanted)
        self._send(200, {"ok": True, "confirm_text": access.confirm_text()})

    def _models(self, body: dict) -> None:
        assert STATE is not None
        if not self._trusted() or "application/json" not in (self.headers.get("Content-Type") or ""):
            self._send(403, {"ok": False, "detail": "запрос отклонён"})
            return
        session, store = STATE.session, STATE.session.models
        op, cid = body.get("op"), str(body.get("id") or "")
        access = session.gate.access
        try:
            if access.locked_session or session_locked() or not access.owner_sid_ok():
                raise SetupError("Доступ заблокирован")
            if op == "save":
                result = store.save(body)
            elif op == "delete":
                result = store.delete(cid)
            elif op == "select":
                result = store.select(cid, str(body.get("model") or ""), body.get("consent") is True)
            elif op == "check":
                result = store.check(cid)
            else:
                raise SetupError("Неизвестная операция")
        except SetupError as exc:
            result = {"ok": False, "detail": str(exc)}
        except Exception as exc:  # noqa: BLE001
            log.info("ошибка настройки моделей: %s", type(exc).__name__)
            result = {"ok": False, "detail": "Не удалось выполнить операцию с моделями"}
        self._send(200, result)

    def _mcp(self, body: dict) -> None:
        assert STATE is not None
        if not self._trusted() or "application/json" not in (self.headers.get("Content-Type") or ""):
            self._send(403, {"ok": False, "detail": "запрос отклонён"})
            return
        session = STATE.session
        access = session.gate.access
        try:
            if access.locked_session or session_locked() or not access.owner_sid_ok():
                raise McpError("Доступ заблокирован")
            result = session.mcp.apply(body, session.web.mode, session.confirm)
        except McpError as exc:
            result = {"ok": False, "detail": str(exc)}
        except Exception as exc:  # noqa: BLE001
            log.info("ошибка настройки MCP: %s", type(exc).__name__)
            result = {"ok": False, "detail": "Не удалось выполнить операцию с MCP"}
        self._send(200, result)

    def _utterance(self, body: dict, caller: str = "", done=None) -> None:
        assert STATE is not None
        text = str(body.get("text") or "").strip()
        source = str(body.get("source") or "text")
        audio = body.get("audio")
        wav = body.get("wav")
        if wav and not audio:
            import wave
            from pathlib import Path

            import numpy as np

            path = Path(str(wav))
            if path.is_file():
                with wave.open(str(path), "rb") as fh:
                    frames = fh.readframes(fh.getnframes())
                    rate = fh.getframerate() or 16000
                    audio = np.frombuffer(frames, dtype=np.int16).astype("float32") / 32768.0
                    if rate != 16000 and audio.size:
                        target = max(1, int(audio.size * 16000 / rate))
                        audio = np.interp(np.linspace(0, audio.size - 1, target), np.arange(audio.size), audio).astype("float32")
        if not text:
            self._send(400, {"ok": False, "detail": "пустая реплика"})
            return

        turn_id = str(body.get("turn") or "")
        interrupt = bool(body.get("interrupt"))
        chat_id = STATE.offer_chat(body)
        if chat_id and (body.get("private") or STATE.session.private_mode):
            STATE.keeper.expect_private(chat_id)
        tags = {k: v for k, v in (("chat_id", chat_id), ("turn", turn_id)) if v}
        cut_turn = str(body.get("cut_turn") or "")

        if interrupt:
            spoken = body.get("spoken")
            gen = STATE.interrupt(cut_turn, spoken if isinstance(spoken, str) else None)
        else:
            gen = STATE.generation

        def work() -> None:
            if cut_turn:
                STATE._cut_locked(cut_turn)
            cancel = threading.Event()
            with STATE.turn_lock:
                stale = gen != STATE.generation
                if not stale:
                    STATE.active_cancel = cancel
                    STATE.session.reply_cancel = cancel
            STATE.turn.turn_id = turn_id
            try:
                if stale:
                    STATE.emit("idle", {"state": STATE.session.state})
                    return
                before = len(STATE.session.client.history)
                STATE.session._turn_local.cancel = cancel
                STATE.session._turn_local.tags = tags
                STATE.session._turn_local.private = bool(body.get("private"))
                STATE.session._turn_local.caller = caller
                STATE.session.client.private_turn = getattr(STATE.session, "_private", None)
                STATE.session.client.followup = interrupt
                if caller == "window" and hasattr(STATE.session, "attach"):
                    STATE.session.attach(body.get("quote"), body.get("images"))
                try:
                    STATE.session.handle_utterance(text, source=source, audio=audio)
                except Exception:
                    log.info(traceback.format_exc())
                    STATE.emit("notice", {"text": "Ошибка обработки реплики", "level": "error"})
                finally:
                    STATE.session.client.followup = False
                    if hasattr(STATE.session, "attach"):
                        STATE.session.attach(None, None)
                    STATE.session._turn_local.cancel = None
                    STATE.session._turn_local.tags = None
                    STATE.session._turn_local.private = False
                    STATE.session._turn_local.caller = ""
                    with STATE.turn_lock:
                        STATE.active_cancel = None
                    STATE.last_turn = (turn_id, chat_id, before)
                    STATE._cut_locked(turn_id)
                STATE.emit("idle", {"state": STATE.session.state})
            finally:
                STATE.turn.turn_id = ""

        def run() -> None:
            try:
                STATE.run_turn(chat_id, work)
            finally:
                if done is not None:
                    done()

        threading.Thread(target=run, daemon=True).start()
        try:
            self._send(200, {"ok": True})
        except OSError:
            pass

    def _memory(self, body: dict) -> dict:
        assert STATE is not None
        op = body.get("op")
        if op == "remember":
            return STATE.session.memory.remember(str(body.get("text") or ""), project=str(body.get("project") or "общее"))
        if op == "forget":
            return STATE.session.memory.forget(str(body.get("id") or ""))
        if op == "update":
            return STATE.session.memory.update(str(body.get("id") or ""), str(body.get("text") or ""))
        if op == "search":
            return {"ok": True, "items": STATE.session.memory.search(str(body.get("query") or ""), limit=50)}
        if op == "pause":
            return STATE.session.memory.set_paused(bool(body.get("paused", True)))
        return {"ok": False, "detail": "неизвестная операция памяти"}

    def _skill(self, body: dict) -> dict:
        assert STATE is not None
        from . import skills as skillmod

        session, op = STATE.session, body.get("op")
        store, sid = session.skills, str(body.get("id") or "")
        access = session.gate.access
        if access.locked_session or session_locked() or not access.owner_sid_ok():
            return {"ok": False, "detail": "Доступ заблокирован"}
        out: dict = {"ok": True}
        local = getattr(session, "_turn_local", None)
        if local is not None:
            local.private = bool(body.get("private"))
        try:
            if op == "propose":
                token, skill = session.draft_skill(str(body.get("task") or ""), str(body.get("name") or ""))
                out.update(token=token, skill=skillmod.view(skill))
            elif op == "save":
                out["skill"] = skillmod.view(session.save_skill(str(body.get("token") or "")))
            elif op == "discard":
                store.discard(str(body.get("token") or ""))
            elif op in {"enable", "disable"}:
                store.set_enabled(sid, op == "enable")
            elif op == "delete":
                store.delete(sid)
            elif op != "list":
                return {"ok": False, "detail": "неизвестная операция навыка"}
        except skillmod.SkillError as exc:
            out = {"ok": False, "detail": str(exc)}
        finally:
            if local is not None:
                local.private = False
        out["items"] = [skillmod.view(s) for s in store.list()]
        return out

    def _task(self, body: dict) -> dict:
        assert STATE is not None
        op = body.get("op")
        if op == "create":
            plan = [{"id": "1", "title": str(body.get("goal") or body.get("title") or ""), "status": "В очереди"}]
            return STATE.session.tasks.create(str(body.get("title") or "задача"), str(body.get("goal") or ""), plan, int(body.get("priority") or 1))
        if op == "pause":
            return STATE.session.tasks.pause(str(body.get("id") or ""))
        if op == "resume":
            return STATE.session.tasks.resume(str(body.get("id") or ""))
        if op == "cancel":
            return STATE.session.tasks.cancel(str(body.get("id") or ""))
        if op == "priority":
            return STATE.session.tasks.set_priority(str(body.get("id") or ""), int(body.get("priority") or 1))
        return {"ok": False, "detail": "неизвестная операция задачи"}

    def _schedule(self, body: dict) -> dict:
        assert STATE is not None
        from datetime import datetime, timedelta

        op = body.get("op")
        if op == "add":
            minutes = int(body.get("minutes") or 30)
            when = datetime.now() + timedelta(minutes=max(1, minutes))
            rule = STATE.session.scheduler.add_once(str(body.get("name") or "событие"), when)
            STATE.session.scheduler.enable(rule["id"])
            return {"ok": True, **rule, "status": "active"}
        if op == "pause":
            return STATE.session.scheduler.pause(str(body.get("id") or ""))
        if op == "enable":
            STATE.session.scheduler.enable(str(body.get("id") or ""))
            return {"ok": True}
        if op == "disable":
            return STATE.session.scheduler.disable(str(body.get("id") or ""))
        return {"ok": False, "detail": "неизвестная операция расписания"}

    def _lesson(self, body: dict) -> dict:
        assert STATE is not None
        op = body.get("op")
        if op == "disable":
            STATE.session.learn.disable(str(body.get("id") or ""))
            return {"ok": True}
        if op == "preview":
            return {"ok": True, "preview": STATE.session.learn.preview_rule(str(body.get("text") or ""), str(body.get("project") or "общее"))}
        if op == "confirm":
            preview = body.get("preview") or STATE.session.learn.preview_rule(str(body.get("text") or ""), "общее")
            lid = STATE.session.learn.confirm_rule(preview)
            return {"ok": True, "id": lid}
        return {"ok": False, "detail": "неизвестная операция урока"}

    def _enroll(self, body: dict) -> dict:
        assert STATE is not None
        op = body.get("op") or "chunk"
        if op == "start":
            return STATE.session.start_enroll()
        if op == "finish":
            return STATE.session.finish_enroll()
        if op == "cancel":
            STATE.session.enroll_chunks = []
            STATE.session.enroll_embeddings = []
            return {"ok": True, "op": "cancel", "count": 0, "detail": "регистрация отменена"}
        wav = body.get("wav")
        if wav:
            import wave
            import numpy as np
            from pathlib import Path

            path = Path(str(wav))
            with wave.open(str(path), "rb") as fh:
                frames = fh.readframes(fh.getnframes())
                rate = fh.getframerate() or 16000
                audio_arr = np.frombuffer(frames, dtype=np.int16).astype("float32") / 32768.0
            return STATE.session.enroll_audio(audio_arr, rate)
        audio = body.get("audio") or []
        return STATE.session.enroll_audio(audio, int(body.get("sample_rate") or 16000))

    def _stream_events(self) -> None:
        assert STATE is not None
        q = STATE.subscribe()
        self.send_response(200)
        self.send_header("Content-Type", "application/x-ndjson; charset=utf-8")
        self.send_header("Cache-Control", "no-store")
        self.send_header("Connection", "keep-alive")
        self.end_headers()
        try:
            self.wfile.write(b'{"event":"hello"}\n')
            self.wfile.flush()
            while True:
                try:
                    item = q.get(timeout=15)
                except queue.Empty:
                    item = {"event": "ping"}
                raw = (json.dumps(item, ensure_ascii=False) + "\n").encode("utf-8")
                self.wfile.write(raw)
                self.wfile.flush()
        except Exception:
            pass
        finally:
            STATE.unsubscribe(q)


class BridgeServer(ThreadingHTTPServer):
    # Другой процесс не должен занять тот же порт рядом с мостом.
    allow_reuse_address = False

    def server_bind(self) -> None:
        if hasattr(socket, "SO_EXCLUSIVEADDRUSE"):
            self.socket.setsockopt(socket.SOL_SOCKET, socket.SO_EXCLUSIVEADDRUSE, 1)
        super().server_bind()


def main() -> None:
    global STATE
    for stream in (sys.stdout, sys.stderr):
        if stream is not None and hasattr(stream, "reconfigure"):
            stream.reconfigure(encoding="utf-8", errors="replace")
    os.environ.setdefault("JARVIS_ROOT", str(RUNTIME_DIR.parent))
    DOCS_DIR.mkdir(parents=True, exist_ok=True)
    REPORTS_DIR.mkdir(parents=True, exist_ok=True)
    i18n.activate_saved()
    STATE = BridgeState()
    STATE.session.start_runtime()
    # Модель эмбеддингов грузится после старта моста, чтобы не задерживать его.
    threading.Timer(3.0, STATE.keeper.start).start()
    threading.Thread(target=STATE.session.gate.speaker.warmup, daemon=True).start()
    httpd = BridgeServer((HOST, PORT), Handler)
    log.info("мост слушает http://%s:%s", HOST, PORT)
    print(f"Elfin Core http://{HOST}:{PORT}", flush=True)
    try:
        httpd.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        STATE.session.shutdown()
        httpd.server_close()


if __name__ == "__main__":
    main()
