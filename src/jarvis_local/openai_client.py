"""Единый OpenAI-совместимый клиент: через него идут запросы и к локальному llama-server, и к облачным провайдерам."""

from __future__ import annotations

import base64
import http.client
import ipaddress
import json
import queue
import re
import socket
import ssl
import threading
import time
import urllib.request
from typing import Any, Callable
from urllib.parse import unquote, urlparse

import httpx

from .paths import LLAMA_PORT

EMIT_EVERY = 0.15
CONNECT_TIMEOUT = 12.0
MAX_WAIT = 20.0
TIMEOUT_REASON = "сервис не ответил вовремя"
# Модели Gemini, которым уровень minimal уже не подошёл.
NO_MINIMAL: set[str] = set()
OPTIONAL = ("reasoning_effort", "include_reasoning", "reasoning_format", "tool_choice", "max_tokens", "max_completion_tokens")


class StreamError(RuntimeError):
    pass


class ApiError(StreamError):
    """Отказ внешнего сервера. `reason` — короткая причина для пользователя, без тела ответа."""

    def __init__(self, kind: str, reason: str, status: int = 0, detail: str = "", retry_after: float | None = None) -> None:
        super().__init__(reason)
        self.kind, self.reason, self.status, self.detail, self.retry_after = kind, reason, status, detail, retry_after


def is_loopback(host: str) -> bool:
    host = (host or "").strip("[]").lower()
    if host == "localhost":
        return True
    try:
        return ipaddress.ip_address(host).is_loopback
    except ValueError:
        return False


def _text(content: Any) -> str:
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        return "".join(p.get("text") or "" for p in content if isinstance(p, dict) and not p.get("thought"))
    return ""


def strip_thoughts(text: str) -> str:
    text = re.sub(r"<(think|thought|thinking)>.*?</\1>", "", text, flags=re.S)
    return re.sub(r"^\s*<(think|thought|thinking)>.*\Z", "", text, flags=re.S)


def text_ready(parts: list[str], piece: str) -> bool:
    return bool(strip_thoughts("".join(parts) + piece).strip())


def _merge_call(calls: dict[int, dict[str, Any]], part: dict[str, Any], remote: bool = False) -> None:
    fn = part.get("function") or {}
    if remote and part.get("index") is None:
        # Некоторые серверы шлют параллельные вызовы без номера.
        last = max(calls) if calls else -1
        fresh = last < 0 or (part.get("id") and calls[last]["id"] and part["id"] != calls[last]["id"]) or (
            fn.get("name") and calls[last]["function"]["name"] and calls[last]["function"]["arguments"])
        index = last + 1 if fresh else last
    else:
        index = int(part.get("index") or 0)
    call = calls.setdefault(index, {"id": "", "type": "function", "function": {"name": "", "arguments": ""}})
    if part.get("id"):
        call["id"] = part["id"]
    if fn.get("name") and not (remote and call["function"]["name"] == fn["name"]):
        call["function"]["name"] += fn["name"]
    args = fn.get("arguments")
    if isinstance(args, str):
        call["function"]["arguments"] += args
    elif args:
        call["function"]["arguments"] = json.dumps(args, ensure_ascii=False)
    if remote and isinstance(part.get("extra_content"), dict):
        call["extra_content"] = part["extra_content"]


def _error_text(raw: Any) -> str:
    if isinstance(raw, (bytes, str)):
        text = raw.decode("utf-8", "replace") if isinstance(raw, bytes) else raw
        try:
            raw = json.loads(text)
        except ValueError:
            return text[:600]
    if isinstance(raw, list) and raw:
        raw = raw[0]
    if isinstance(raw, dict):
        err = raw.get("error", raw)
        if isinstance(err, dict):
            return " ".join(str(err.get(k)) for k in ("message", "code", "type", "status") if err.get(k))[:600]
        return str(err)[:600]
    return str(raw)[:600]


def _error_code(raw: str) -> int:
    try:
        data = json.loads(raw)
    except ValueError:
        return 0
    if isinstance(data, list) and data:
        data = data[0]
    err = data.get("error") if isinstance(data, dict) else None
    code = err.get("code") if isinstance(err, dict) else 0
    return code if isinstance(code, int) else 0


def _seconds(value: str | None, detail: str) -> float | None:
    try:
        return float(value) if value else _hint(detail)
    except ValueError:
        return _hint(detail)


def _hint(detail: str) -> float | None:
    m = re.search(r"(?:try again|retry) in (?:(\d+)m)?\s*([\d.]+)\s*(ms|s)", detail, re.I)
    if not m:
        return None
    try:
        sec = float(m.group(2)) / (1000 if m.group(3).lower() == "ms" else 1)
    except ValueError:
        return None
    return sec + 60 * int(m.group(1) or 0)


def classify(status: int, detail: str, retry_after: str | None = None) -> ApiError:
    low = detail.lower()
    wait = _seconds(retry_after, detail)

    def err(kind: str, reason: str) -> ApiError:
        return ApiError(kind, reason, status, detail, wait)

    if "tool_use_failed" in low or "failed to call a function" in low or "failed_generation" in low:
        return err("bad_call", "модель вернула неверный вызов инструмента")
    if status == 401 or re.search(r"api[ _]?key not valid|invalid[ _]api[ _]?key|incorrect api key|api_key_invalid|invalid x-api-key|authentication", low) and status in (0, 400, 403):
        return err("auth", "ключ не принят")
    if re.search(r"context[ _](length|window)|maximum context|too many tokens|prompt is too long|request too large|reduce the length|exceeds the maximum number of tokens", low) or status == 413:
        return err("context", "запрос не поместился в окно модели")
    if status in (402, 429) or re.search(r"rate[ _]limit|quota|resource_exhausted|insufficient|credit balance|billing", low):
        return err("limit", "исчерпан лимит запросов или баланс")
    if status == 403:
        return err("auth", "доступ запрещён: проверь ключ и доступность сервиса в регионе")
    if "location is not supported" in low or "unsupported_country" in low or "region" in low and status == 400:
        return err("auth", "сервис недоступен в этом регионе")
    if status in (0, 400, 404, 422, 501) and re.search(r"tool|function[ _]call", low) and re.search(
            r"not support|unsupported|does not support|doesn't support|no endpoints|not available|not enabled|not allowed|unknown|unrecognized|extra inputs|not permitted", low) and "tool_choice" not in low:
        return err("no_tools", "модель не поддерживает вызов инструментов")
    if status == 404 or re.search(r"model.{0,80}(not found|does not exist|decommissioned|not exist)|model_not_found|no such model", low):
        return err("model", "модель или адрес не найдены")
    if status >= 500 or status in (408, 529):
        return err("server", f"сбой на стороне сервиса (код {status})")
    if 300 <= status < 400:
        return err("model", "сервер перенаправляет запрос, проверь адрес")
    return err("rejected", f"сервис отклонил запрос (код {status})" if status else "сервис прервал ответ ошибкой")


def _tls() -> ssl.SSLContext:
    ctx = ssl.create_default_context()
    try:
        import certifi

        ctx.load_verify_locations(certifi.where())
    except Exception:
        pass
    return ctx


_TLS: ssl.SSLContext | None = None


def is_lite(model: str) -> bool:
    return "flash-lite" in (model or "").lower()


def gemini_effort(model: str) -> str:
    """У Flash-Lite мышление по умолчанию минимальное: уровень low включает его и добавляет секунды ожидания."""
    low = (model or "").lower()
    return "minimal" if is_lite(low) and low not in NO_MINIMAL else "low"


class OpenAIClient:
    """Клиент /chat/completions. `remote=False` — локальный llama-server с его расширениями."""

    def __init__(self, base_url: str, model: str = "", api_key: str = "", *, remote: bool = True,
                 flavor: str = "", max_output: int = 4096, timeout: float = 120.0) -> None:
        self.base_url = base_url.rstrip("/")
        self.model = model
        self._key = api_key
        self.remote = remote
        self.flavor = flavor
        self.max_output = max_output
        self.timeout = timeout
        self.dropped: set[str] = set()
        self.max_wait = MAX_WAIT
        self.on_start: Callable[[], None] | None = None  # пришёл первый текст или вызов инструмента
        url = urlparse(self.base_url)
        self.scheme, self.host = url.scheme, url.hostname or ""
        self.port = url.port or (443 if self.scheme == "https" else 80)
        self.path = url.path.rstrip("/") + "/chat/completions"

    def __repr__(self) -> str:
        return f"OpenAIClient({self.base_url!r}, {self.model!r})"

    @classmethod
    def local(cls, host: str = "127.0.0.1", port: int = LLAMA_PORT, model: str = "jarvis35") -> "OpenAIClient":
        return cls(f"http://{host}:{port}/v1", model, remote=False, timeout=180.0)

    @property
    def url(self) -> str:
        return self.base_url + "/chat/completions"

    # ---------- запросы ----------

    def complete(self, payload: dict[str, Any], timeout: float | None = None) -> dict[str, Any]:
        """Ответ целиком."""
        if self.remote:
            return self.stream(payload, timeout=timeout)
        response = httpx.post(self.url, json=payload, timeout=timeout or self.timeout)
        response.raise_for_status()
        return (response.json().get("choices") or [{}])[0].get("message") or {}

    def open_stream(self, payload: dict[str, Any], timeout: float | None = None):
        """Сырой поток для старого интерфейса ask_stream."""
        return httpx.stream("POST", self.url, json=payload, timeout=timeout or self.timeout)

    def stream(self, payload: dict[str, Any], cancel_event: threading.Event | None = None,
               on_text: Callable[[str], None] | None = None, timeout: float | None = None) -> dict[str, Any]:
        """Возвращает сообщение модели. При отмене — накопленный текст и признак `cancelled`."""
        timeout = timeout or self.timeout
        if not self.remote:
            return self._stream(payload, cancel_event, on_text, timeout)
        body = self.prepare(payload)
        waited = retried = False
        for _ in range(6):
            try:
                message = self._stream(body, cancel_event, on_text, timeout)
            except ApiError as exc:
                low = exc.detail.lower()
                if exc.kind == "bad_call" and not retried:
                    retried = True
                    continue
                if exc.kind == "limit" and exc.status == 429 and not waited and exc.retry_after is not None and exc.retry_after <= self.max_wait:
                    waited = True
                    if (cancel_event or threading.Event()).wait(exc.retry_after + 0.5):
                        return {"content": "", "cancelled": True}
                    continue
                if exc.status in (400, 422) and exc.kind in {"rejected", "no_tools"}:
                    if self.flavor == "gemini" and body.get("reasoning_effort") == "minimal" and re.search(r"thinking[ _]level|reasoning", low):
                        NO_MINIMAL.add(str(body["model"]).lower())
                        body["reasoning_effort"] = "low"
                        continue
                    bad = [k for k in OPTIONAL if k in body and k in low]
                    if not bad and "reasoning" in low:
                        bad = [k for k in OPTIONAL[:3] if k in body]
                    if bad:
                        if "max_tokens" in bad and "max_completion_tokens" in low and "max_completion_tokens" not in self.dropped:
                            body["max_completion_tokens"] = body.pop("max_tokens")
                            continue
                        for k in bad:
                            body.pop(k)
                            self.dropped.add(k)
                        continue
                raise
            except (TimeoutError, socket.timeout):
                raise ApiError("network", TIMEOUT_REASON) from None
            except (OSError, http.client.HTTPException):
                raise ApiError("network", "нет связи с сервисом") from None
            except (ValueError, TypeError, AttributeError, KeyError, IndexError):
                raise ApiError("server", "сервис прислал непонятный ответ") from None
            if not message.get("cancelled") and not message.get("tool_calls") and not (message.get("content") or "").strip():
                raise ApiError("empty", "модель вернула пустой ответ")
            return message
        raise ApiError("rejected", "сервис отклонил запрос")

    # ---------- приведение запроса к виду провайдера ----------

    def prepare(self, payload: dict[str, Any]) -> dict[str, Any]:
        model = self.model or payload.get("model", "")
        low = model.lower()
        body: dict[str, Any] = {"model": model, "messages": self._messages(payload.get("messages") or [])}
        limit = self.max_output
        if self.flavor == "openai" or self.flavor == "groq":
            body["max_completion_tokens"] = limit
        else:
            body["max_tokens"] = limit
        if self.flavor == "gemini":
            body["reasoning_effort"] = gemini_effort(low)
        elif self.flavor == "openai" and re.match(r"(gpt-[5-9]|o\d)", low):
            body["reasoning_effort"] = "low"
        if self.flavor == "groq":
            if "gpt-oss" in low:
                body.update(reasoning_effort="low", include_reasoning=False)
            elif "qwen" in low:
                body["reasoning_format"] = "hidden"
        if payload.get("tools"):
            tools = payload["tools"]
            if self.flavor == "gemini":
                # Gemini отклоняет пустой объект параметров.
                tools = [t if t["function"].get("parameters", {}).get("properties") else
                         {**t, "function": {k: v for k, v in t["function"].items() if k != "parameters"}} for t in tools]
            body["tools"] = tools
            # Принудительный вызов поддерживают не все, повтор запроса делает цикл инструментов.
            body["tool_choice"] = "auto"
        for k in self.dropped:
            body.pop(k, None)
        return body

    def _messages(self, messages: list[dict[str, Any]]) -> list[dict[str, Any]]:
        out: list[dict[str, Any]] = []
        for m in messages:
            role, content = m.get("role"), m.get("content")
            if role == "tool":
                out.append({"role": "tool", "tool_call_id": m.get("tool_call_id", ""), "content": content or "{}"})
            elif role == "assistant" and m.get("tool_calls"):
                calls = []
                for i, c in enumerate(m["tool_calls"]):
                    fn = dict(c.get("function") or {})
                    try:
                        if not isinstance(json.loads(fn.get("arguments") or "{}"), dict):
                            fn["arguments"] = "{}"
                    except (ValueError, TypeError):
                        fn["arguments"] = "{}"
                    call = {"id": c.get("id"), "type": "function", "function": fn}
                    if self.flavor == "gemini":
                        extra = c.get("extra_content")
                        if not extra and i == 0:
                            extra = {"google": {"thought_signature": "skip_thought_signature_validator"}}
                        if extra:
                            call["extra_content"] = extra
                    calls.append(call)
                item: dict[str, Any] = {"role": "assistant", "tool_calls": calls}
                if content:
                    item["content"] = content
                out.append(item)
            else:
                prev = out[-1] if out else None
                if prev and prev["role"] == role and role in {"user", "assistant"} and "tool_calls" not in prev:
                    a, b = prev["content"], content or ""
                    if isinstance(a, str) and isinstance(b, str):
                        prev["content"] = f"{a}\n\n{b}"
                    else:
                        parts = lambda x: [{"type": "text", "text": x}] if isinstance(x, str) else list(x)  # noqa: E731
                        prev["content"] = parts(a) + parts(b)
                else:
                    out.append({"role": role, "content": content or ""})
        return out

    # ---------- транспорт ----------

    def _headers(self) -> dict[str, str]:
        headers = {"Content-Type": "application/json"}
        if self.remote:
            headers.update({"Accept": "text/event-stream", "User-Agent": "ElfinLocal/1.0"})
            if self._key:
                headers["Authorization"] = f"Bearer {self._key}"
        return headers

    def _connect(self, timeout: float) -> http.client.HTTPConnection:
        if not self.remote:
            return http.client.HTTPConnection(self.host, self.port, timeout=timeout)
        if self.scheme != "https":
            return http.client.HTTPConnection(self.host, self.port, timeout=CONNECT_TIMEOUT)
        global _TLS
        if _TLS is None:
            _TLS = _tls()
        proxy = None
        try:
            proxy = urllib.request.getproxies().get("https")
            if proxy and urllib.request.proxy_bypass(self.host):
                proxy = None
        except Exception:
            proxy = None
        if proxy:
            p = urlparse(proxy if "://" in proxy else "http://" + proxy)
            if p.hostname and p.scheme in {"http", "https"}:
                conn = http.client.HTTPSConnection(p.hostname, p.port or 8080, timeout=CONNECT_TIMEOUT, context=_TLS)
                auth = {}
                if p.username:
                    pair = f"{unquote(p.username)}:{unquote(p.password or '')}".encode()
                    auth["Proxy-Authorization"] = "Basic " + base64.b64encode(pair).decode()
                conn.set_tunnel(self.host, self.port, headers=auth)
                return conn
        return http.client.HTTPSConnection(self.host, self.port, timeout=CONNECT_TIMEOUT, context=_TLS)

    def _clean(self, detail: str) -> str:
        return detail.replace(self._key, "***") if self._key else detail

    def _stream(self, payload, cancel_event, on_text, timeout) -> dict[str, Any]:
        body = json.dumps({**payload, "stream": True}).encode("utf-8")
        conn = self._connect(timeout)
        events: queue.Queue = queue.Queue()
        box: dict[str, Any] = {}
        remote = self.remote

        def read() -> None:
            try:
                conn.connect()
                box["sock"] = conn.sock
                if box.get("aborted"):
                    return
                if remote:
                    conn.sock.settimeout(timeout)
                conn.request("POST", self.path, body, self._headers())
                resp = conn.getresponse()
                if resp.status != 200:
                    if remote:
                        raise classify(resp.status, self._clean(_error_text(resp.read(8000))), resp.getheader("retry-after"))
                    detail = resp.read(500).decode("utf-8", "replace")
                    raise StreamError(f"llama ответил {resp.status}: {detail}")
                if remote and "json" in (resp.getheader("Content-Type") or "").lower():
                    parsed = json.loads(resp.read())
                    if isinstance(parsed, list) and parsed:
                        parsed = parsed[0]
                    if parsed.get("error"):
                        raise classify(0, self._clean(_error_text(parsed)))
                    events.put(("delta", (parsed.get("choices") or [{}])[0].get("message") or {}))
                    events.put(("end", None))
                    return
                finished = False
                for raw in resp:
                    if box.get("aborted"):
                        return
                    line = raw.decode("utf-8", "replace").strip()
                    if line.startswith("error:"):
                        if remote:
                            raise classify(0, self._clean(_error_text(line[6:].strip())))
                        raise StreamError(line[6:].strip())
                    if remote and line.startswith(("{", "[")):
                        # Ошибка посреди потока иногда приходит голым JSON.
                        rest = line + resp.read(8000).decode("utf-8", "replace")
                        code = _error_code(rest) if self.flavor == "gemini" else 0
                        raise classify(code, self._clean(_error_text(rest)))
                    if not line.startswith("data:"):
                        continue
                    data = line[5:].strip()
                    if data == "[DONE]":
                        finished = True
                        break
                    if remote and not data:
                        continue
                    parsed = json.loads(data)
                    if remote and isinstance(parsed, list) and parsed:
                        parsed = parsed[0]
                    if parsed.get("error"):
                        if remote:
                            err = parsed["error"]
                            code = err.get("code") if isinstance(err, dict) else 0
                            raise classify(code if isinstance(code, int) else 0, self._clean(_error_text(parsed)))
                        raise StreamError(str(parsed["error"]))
                    choice = (parsed.get("choices") or [{}])[0]
                    if choice.get("finish_reason"):
                        finished = True
                    events.put(("delta", choice.get("delta") or {}))
                if remote and not finished and self.flavor in {"gemini", "groq", "openai", "anthropic", "openrouter", "xai"}:
                    raise ApiError("network", "связь с сервисом оборвалась")
                events.put(("end", None))
            except Exception as exc:  # noqa: BLE001
                events.put(("error", exc))
            finally:
                conn.close()

        def abort() -> None:
            box["aborted"] = True
            sock = box.get("sock")
            if sock is not None:
                try:
                    socket.socket.shutdown(sock, socket.SHUT_RDWR)
                except OSError:
                    pass

        threading.Thread(target=read, daemon=True).start()
        parts: list[str] = []
        calls: dict[int, dict[str, Any]] = {}
        shown_at = 0.0
        on_start = self.on_start

        def text() -> str:
            joined = "".join(parts)
            return strip_thoughts(joined) if remote else joined

        while True:
            if cancel_event is not None and cancel_event.is_set():
                abort()
                return {"content": text(), "cancelled": True}
            try:
                kind, delta = events.get(timeout=0.05)
            except queue.Empty:
                continue
            if kind == "end":
                break
            if kind == "error":
                if cancel_event is not None and cancel_event.is_set():
                    return {"content": text(), "cancelled": True}
                raise delta
            for part in delta.get("tool_calls") or []:
                _merge_call(calls, part, remote)
            piece = _text(delta.get("content")) if remote else (delta.get("content") or "")
            if on_start is not None and (calls or (piece and text_ready(parts, piece))):
                on_start()
                on_start = None
            if piece:
                parts.append(piece)
                now = time.monotonic()
                if on_text is not None and not calls and now - shown_at >= EMIT_EVERY:
                    shown_at = now
                    shown = text().strip()
                    if shown:
                        on_text(shown)
        message: dict[str, Any] = {"content": text()}
        if calls:
            message["tool_calls"] = [calls[i] for i in sorted(calls)]
            for i, call in enumerate(message["tool_calls"]):
                call["id"] = call["id"] or f"call_{i}"
                call["function"]["arguments"] = call["function"]["arguments"] or "{}"
        return message
