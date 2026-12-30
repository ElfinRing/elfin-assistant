"""Подключения к внешним моделям, выбор текущей модели и маршрут одного хода.

Настройки лежат в config/cloud-models.json без ключей. Ключи шифруются Windows DPAPI
и привязываются к адресу сервера, для которого их ввели.
"""

from __future__ import annotations

import json
import os
import re
import threading
from pathlib import Path
from typing import Any, Callable
from urllib.parse import urlparse

from . import chat_context, dpapi, gemini_race
from .logutil import KNOWN_SECRETS, has_secret, setup_logging
from .openai_client import ApiError, OpenAIClient, is_loopback
from .paths import CONFIG_DIR, ROOT

log = setup_logging()
LOCAL = "local"
MIN_CTX, MAX_CTX = 2048, 2_000_000


def _m(model: str, title: str, context: int, vision: bool = False, tools: bool = True) -> dict:
    return {"id": model, "title": title, "context": context, "tools": tools, "vision": vision}


# У Groq на бесплатном тарифе около 8000 токенов в минуту, поэтому рабочее окно меньше паспортного.
# У моделей с окном в сотни тысяч токенов рабочее окно ограничено, чтобы беречь лимиты.
PROVIDERS: dict[str, dict[str, Any]] = {
    "gemini": {
        "title": "Gemini", "base_url": "https://generativelanguage.googleapis.com/v1beta/openai", "preset": True,
        "key_url": "https://aistudio.google.com/apikey",
        "note": "На бесплатном тарифе Google может использовать эти данные для улучшения своих продуктов.",
        "models": [
            # Первая модель выбирается по умолчанию: она отвечает быстрее остальных.
            _m("gemini-3.5-flash-lite", "Gemini 3.5 Flash-Lite", 131072, True),
            _m("gemini-4-hydrogen", "Gemini 4 Hydrogen", 131072, True),
            _m("gemini-helium", "Gemini Helium", 131072, True),
            _m("gemini-3.8-flash", "Gemini 3.8 Flash", 131072, True),
        ],
    },
    "groq": {
        "title": "Groq", "base_url": "https://api.groq.com/openai/v1", "preset": True,
        "key_url": "https://console.groq.com/keys", "note": "",
        "models": [
            _m("openai/gpt-oss-120b", "GPT-OSS 120B", 8000),
            _m("openai/gpt-oss-20b", "GPT-OSS 20B", 8000),
            _m("qwen/qwen3.8-27b", "Qwen 3.8 27B", 8000),
        ],
    },
    "openrouter": {"title": "OpenRouter", "base_url": "https://openrouter.ai/api/v1", "key_url": "https://openrouter.ai/keys",
                   "models": [_m("openrouter/auto", "Автовыбор", 65536), _m("openrouter/free", "Бесплатные модели", 32768)]},
    "openai": {"title": "OpenAI", "base_url": "https://api.openai.com/v1", "key_url": "https://platform.openai.com/api-keys",
               "models": [_m("gpt-6-luna", "GPT-6 Luna", 131072, True)]},
    "xai": {"title": "xAI", "base_url": "https://api.x.ai/v1", "key_url": "https://console.x.ai",
            "models": [_m("grok-4.7", "Grok 4.7", 131072, True)]},
    "anthropic": {"title": "Anthropic", "base_url": "https://api.anthropic.com/v1", "key_url": "https://platform.claude.com/settings/keys",
                  "models": [_m("claude-sonnet-5-6", "Claude Sonnet 5.6", 131072, True)]},
    "custom": {"title": "Другой сервер", "base_url": "", "key_url": "", "models": []},
}
HOSTS = {urlparse(p["base_url"]).hostname: k for k, p in PROVIDERS.items() if p["base_url"]}


class SetupError(ValueError):
    pass


def normalize_url(raw: str) -> str:
    url = (raw or "").strip().rstrip("/")
    url = url.removesuffix("/chat/completions").rstrip("/")
    try:
        p = urlparse(url)
        p.port  # noqa: B018 — проверка номера порта
    except ValueError:
        raise SetupError("Неверный адрес сервера") from None
    if p.scheme not in {"http", "https"} or not p.hostname or re.search(r"\s", url):
        raise SetupError("Адрес должен начинаться с https://")
    if p.username or p.password or p.query or p.fragment:
        raise SetupError("В адресе не должно быть логина, ключа и параметров")
    if p.scheme == "http" and not is_loopback(p.hostname):
        raise SetupError("Для внешнего сервера нужен адрес https://")
    return url


def origin(url: str) -> str:
    p = urlparse(url)
    return f"{p.scheme}://{(p.hostname or '').lower()}:{p.port or (443 if p.scheme == 'https' else 80)}"


def flavor(url: str) -> str:
    return HOSTS.get((urlparse(url).hostname or "").lower(), "custom")


def _write(path: Path, data: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(path.name + ".tmp")
    tmp.write_bytes(data)
    os.replace(tmp, path)


class ModelStore:
    def __init__(self, path: Path | None = None, vault: Path | None = None) -> None:
        self.path = path or CONFIG_DIR / "cloud-models.json"
        self.vault = vault or ROOT / "secure" / "cloud"
        self.lock = threading.RLock()
        self.connections: dict[str, dict[str, Any]] = {}
        self.selected = LOCAL
        self.consents: set[str] = set()
        self._keys: dict[str, str] = {}
        self.on_change: Callable[[dict], None] | None = None
        for pid, p in PROVIDERS.items():
            if p.get("preset"):
                self.connections[pid] = self._preset(pid, p["models"][0]["id"])
        self._load()

    # ---------- хранение ----------

    @staticmethod
    def _preset(pid: str, model: str) -> dict[str, Any]:
        p = PROVIDERS[pid]
        m = next((m for m in p["models"] if m["id"] == model), p["models"][0])
        return {"id": pid, "provider": pid, "name": p["title"], "base_url": p["base_url"], "model": m["id"],
                "context": m["context"], "tools": m["tools"], "vision": m["vision"]}

    def _load(self) -> None:
        try:
            data = json.loads(self.path.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            return
        if not isinstance(data, dict):
            return
        for item in data.get("connections") or []:
            try:
                cid = str(item["id"])
                if not re.fullmatch(r"[a-z0-9]{1,32}", cid) or cid == LOCAL:
                    continue
                if PROVIDERS.get(cid, {}).get("preset"):
                    self.connections[cid] = self._preset(cid, str(item.get("model")))
                else:
                    self.connections[cid] = self._custom(cid, item)
            except (KeyError, TypeError, ValueError):
                continue
        self.consents = {str(c) for c in data.get("consents") or []}
        for cid in self.connections:
            self._key(cid)
        chosen = str(data.get("selected") or LOCAL)
        self.selected = chosen if chosen in self.connections else LOCAL

    def _save(self) -> None:
        data = {"selected": self.selected, "consents": sorted(self.consents), "connections": list(self.connections.values())}
        _write(self.path, json.dumps(data, ensure_ascii=False, indent=2).encode("utf-8"))

    def _key_path(self, cid: str) -> Path:
        return self.vault / f"{cid}.dpapi"

    def _key(self, cid: str) -> str:
        if cid in self._keys:
            return self._keys[cid]
        key = ""
        path = self._key_path(cid)
        if path.is_file():
            try:
                blob = json.loads(dpapi.unprotect(path.read_bytes()).decode("utf-8"))
                if blob.get("origin") == origin(self.connections[cid]["base_url"]):
                    key = str(blob.get("key") or "")
            except (OSError, ValueError, AttributeError):
                log.info("ключ подключения %s не прочитан", cid)
        if len(key) >= 8:
            KNOWN_SECRETS.add(key)
        self._keys[cid] = key
        return key

    def _put_key(self, cid: str, key: str) -> None:
        blob = json.dumps({"origin": origin(self.connections[cid]["base_url"]), "key": key}).encode("utf-8")
        _write(self._key_path(cid), dpapi.protect(blob))
        self._keys[cid] = key
        if len(key) >= 8:
            KNOWN_SECRETS.add(key)

    def _drop_key(self, cid: str) -> None:
        self._key_path(cid).unlink(missing_ok=True)
        self._keys[cid] = ""

    # ---------- описание ----------

    @staticmethod
    def _custom(cid: str, body: dict) -> dict[str, Any]:
        pid = str(body.get("provider") or "custom")
        if pid not in PROVIDERS or PROVIDERS[pid].get("preset"):
            pid = "custom"
        url = normalize_url(str(body.get("base_url") or PROVIDERS[pid]["base_url"]))
        model = str(body.get("model") or "").strip()
        if not model or len(model) > 200:
            raise SetupError("Укажи название модели")
        name = " ".join(str(body.get("name") or "").split())[:40] or (PROVIDERS[pid]["title"] if pid != "custom" else urlparse(url).hostname)
        if has_secret(f"{name} {model} {url}"):
            raise SetupError("Похоже, ключ попал не в то поле. Вставь его в поле «Ключ API»")
        try:
            ctx = int(body.get("context") or 32768)
        except (TypeError, ValueError):
            raise SetupError("Окно контекста задаётся числом токенов") from None
        if not MIN_CTX <= ctx <= MAX_CTX:
            raise SetupError(f"Окно контекста должно быть от {MIN_CTX} до {MAX_CTX} токенов")
        return {"id": cid, "provider": pid, "name": name, "base_url": url, "model": model, "context": ctx,
                "tools": bool(body.get("tools", True)), "vision": bool(body.get("vision", False))}

    def _ready(self, c: dict) -> bool:
        return bool(self._key(c["id"])) or (c["provider"] == "custom" and flavor(c["base_url"]) == "custom")

    @staticmethod
    def label(c: dict) -> str:
        p = PROVIDERS.get(c["provider"], {})
        title = next((m["title"] for m in p.get("models", []) if m["id"] == c["model"]), c["model"])
        return title if title.lower().startswith(c["name"].lower()) else f"{c['name']} · {title}"

    @staticmethod
    def consent_text(c: dict) -> str:
        host = urlparse(c["base_url"]).hostname
        note = PROVIDERS.get(flavor(c["base_url"]), {}).get("note", "")
        text = (f"Запросы к этой модели уходят провайдеру {c['name']} ({host}). Ему будут отправляться текст запроса, "
                "история текущего чата и результаты инструментов: содержимое прочитанных файлов, страниц и окон, "
                "а также подходящие к вопросу факты из памяти Элфина.")
        text += " Если модель понимает изображения, уйдут и снимки окон, которые Элфин осматривает по твоей просьбе."
        if note:
            text += " " + note
        return text + "\n\nВ приватном режиме история чата и факты из памяти не отправляются: уходят только текущий запрос и результаты инструментов этого хода. Предупреждение показывается один раз."

    def _consented(self, c: dict) -> bool:
        return origin(c["base_url"]) in self.consents

    def snapshot(self) -> dict[str, Any]:
        with self.lock:
            items = []
            for c in self.connections.values():
                items.append({**c, "label": self.label(c), "has_key": bool(self._key(c["id"])), "ready": self._ready(c),
                              "preset": bool(PROVIDERS[c["provider"]].get("preset")), "consented": self._consented(c),
                              "consent_text": self.consent_text(c)})
            providers = [{"id": k, "title": p["title"], "base_url": p["base_url"], "preset": bool(p.get("preset")),
                          "key_url": p.get("key_url", ""), "models": p["models"]} for k, p in PROVIDERS.items()]
            return {"ok": True, "selected": self.selected, "connections": items, "providers": providers}

    def _changed(self) -> dict[str, Any]:
        self._save()
        snap = self.snapshot()
        if self.on_change:
            self.on_change(snap)
        return snap

    # ---------- операции ----------

    def _get(self, cid: str) -> dict:
        c = self.connections.get(cid)
        if c is None:
            raise SetupError("Подключение не найдено")
        return c

    def save(self, body: dict) -> dict:
        key = str(body.get("key") or "").strip()
        if key.lower().startswith("bearer "):
            key = key[7:].strip()
        if key and (len(key) > 4096 or not re.fullmatch(r"[\x21-\x7e]+", key)):
            raise SetupError("В ключе есть пробелы или недопустимые символы")
        with self.lock:
            cid = str(body.get("id") or "")
            old = self._get(cid) if cid else None
            if old and PROVIDERS.get(cid, {}).get("preset"):
                new = self._preset(cid, str(body.get("model") or old["model"]))
            else:
                cid = cid or "c" + os.urandom(5).hex()
                new = self._custom(cid, {**(old or {}), **body})
                if key and len(key) >= 8 and any(key in str(new[f]) for f in ("name", "model", "base_url")):
                    raise SetupError("Похоже, ключ попал не в то поле. Вставь его в поле «Ключ API»")
            if old:
                self._key(cid)
                if origin(old["base_url"]) != origin(new["base_url"]):
                    self._drop_key(cid)  # прежний ключ другому серверу не отдаём
            self.connections[cid] = new
            if key:
                try:
                    self._put_key(cid, key)
                except OSError:
                    if old:
                        self.connections[cid] = old
                    else:
                        del self.connections[cid]
                    raise SetupError("Не удалось зашифровать ключ средствами Windows") from None
            if self.selected == cid and not (self._ready(new) and self._consented(new)):
                self.selected = LOCAL
            return {**self._changed(), "id": cid}

    def delete(self, cid: str) -> dict:
        with self.lock:
            self._get(cid)
            self._drop_key(cid)
            if not PROVIDERS.get(cid, {}).get("preset"):
                del self.connections[cid]
            if self.selected == cid:
                self.selected = LOCAL
            return self._changed()

    def select(self, cid: str, model: str = "", consent: bool = False) -> dict:
        with self.lock:
            if cid == LOCAL:
                self.selected = LOCAL
                return self._changed()
            c = self._get(cid)
            if not self._ready(c):
                raise SetupError("Сначала добавь ключ в настройках")
            if consent:
                self.consents.add(origin(c["base_url"]))
            if not self._consented(c):
                return {**self.snapshot(), "ok": False, "need_consent": True, "detail": "Нужно согласие на отправку данных"}
            if model and PROVIDERS.get(cid, {}).get("preset"):
                self.connections[cid] = self._preset(cid, model)
            gemini_race.forgive(self.connections[cid]["model"])  # явный выбор даёт модели новую попытку
            self.selected = cid
            return self._changed()

    def grant(self, c: dict) -> None:
        with self.lock:
            self.consents.add(origin(c["base_url"]))
            self._changed()

    def client(self, c: dict) -> OpenAIClient:
        with self.lock:
            cur = self.connections.get(c["id"])
            key = self._key(c["id"]) if cur and origin(cur["base_url"]) == origin(c["base_url"]) else ""
        return OpenAIClient(c["base_url"], c["model"], key, flavor=flavor(c["base_url"]),
                            max_output=max(512, min(8192, c["context"] // 5)))

    def check(self, cid: str) -> dict:
        """Короткий пробный запрос без данных пользователя."""
        with self.lock:
            c = dict(self._get(cid))
            if not self._ready(c):
                raise SetupError("Сначала сохрани ключ")
        client = self.client(c)
        probe = {"messages": [{"role": "user", "content": "Ответь одним словом: да"}]}
        try:
            try:
                client.stream(probe, timeout=25 if client.flavor == "gemini" else 40)
            except ApiError as exc:
                if client.flavor != "gemini" or exc.status < 500:
                    raise
                client.stream(probe, timeout=15)  # перегрузка Gemini часто проходит за секунду
        except ApiError as exc:
            log.info("проверка подключения %s: %s %s", cid, exc.kind, exc.status)
            if exc.kind != "empty":
                return {"ok": False, "detail": f"{self.label(c)}: {exc.reason}"}
        return {"ok": True, "detail": f"{self.label(c)}: подключение работает"}

    def current(self) -> dict | None:
        with self.lock:
            c = self.connections.get(self.selected)
            return dict(c) if c else None

    def route(self, *, private: bool, offline: bool, confirm, notify, local_ok) -> "Route | None":
        """Маршрут хода. None — отвечает локальная модель."""
        c = self.current()
        if c is None:
            return None
        label = self.label(c)
        host = urlparse(c["base_url"]).hostname or ""
        if offline and not is_loopback(host):
            notify(f"Сеть выключена, поэтому вместо {label} отвечает локальная модель.")
            return None
        with self.lock:
            ready, agreed = self._ready(c), self._consented(c)
        if not ready:
            notify(f"Для {label} нет ключа. Отвечает локальная модель.")
            return None
        if not agreed:
            if not confirm("Отправка данных в облако", self.consent_text(c)):
                notify(f"Запрос не отправлен провайдеру {c['name']}. Отвечает локальная модель.")
                return None
            self.grant(c)
        client = self.client(c)
        if c["id"] == "gemini" and client.flavor == "gemini":
            def switched(model: str) -> None:
                spare = self.label({**c, "model": model})
                notify(f"Модель {label} сейчас перегружена. Пока отвечает {spare}.")

            client = gemini_race.GeminiRace(client, switched)
        return Route(c, label, client, private, notify, local_ok)


class Route:
    """Внешняя модель на время одного хода. После сбоя ход доводит локальная модель."""

    def __init__(self, conn: dict, label: str, client: OpenAIClient, private: bool, notify, local_ok) -> None:
        self.conn, self.label, self.client = conn, label, client
        self.private = private
        self.notify, self.local_ok = notify, local_ok
        self.window = chat_context.FixedWindow(conn["context"])
        self.tools = bool(conn.get("tools", True))
        self.vision = bool(conn.get("vision"))
        self.failed = False
        self.shrunk = False

    @property
    def active(self) -> bool:
        return not self.failed

    def history(self, history: list[dict]) -> list[dict]:
        """Что из переписки можно отдать внешней модели."""
        if self.private:
            return []
        return [m for t in chat_context.split_turns(history) if not t[0].get("private") for m in t]

    def shrink(self) -> bool:
        if self.shrunk or self.window.n_ctx() <= MIN_CTX * 2:
            return False
        self.shrunk = True
        self.window = chat_context.FixedWindow(self.window.n_ctx() // 2)
        return True

    def fail(self, exc: ApiError) -> None:
        self.failed = True
        log.info("внешняя модель %s недоступна: %s %s", self.conn["id"], exc.kind, exc.status)
        if not self.local_ok():
            raise RuntimeError(f"{self.label}: {exc.reason}. Локальная модель тоже недоступна")
        self.notify(f"Модель {self.label} недоступна: {exc.reason}. Отвечает локальная модель.")

    def helper(self, messages: list[dict], cancel=None) -> str | None:
        """Вспомогательный запрос инструмента. None — пусть ответит локальная модель."""
        if self.failed:
            return None
        try:
            msg = self.client.stream({"messages": messages}, cancel, None, 90)
        except ApiError:
            return None
        return "" if msg.get("cancelled") else (msg.get("content") or "").strip()
