"""Клиент MCP: локальные stdio-серверы и удалённые HTTP/SSE.

Определения серверов лежат в config/mcp-servers.json без токенов.
Токены шифруются Windows DPAPI и привязываются к адресу или команде сервера.
Сломанный сервер не мешает остальным и встроенным инструментам.
"""

from __future__ import annotations

import json
import os
import queue
import re
import subprocess
import threading
import time
from pathlib import Path
from typing import Any, Callable
from urllib.parse import urljoin, urlparse

import httpx

from . import dpapi
from .logutil import KNOWN_SECRETS, has_secret, hide_secrets, setup_logging
from .openai_client import is_loopback
from .paths import CONFIG_DIR, ROOT
from .winproc import hidden_kwargs

log = setup_logging()
PREFIX = "mcp_"
PROTOCOL = "2025-03-26"
MAX_SERVERS = 16
MAX_TOOLS = 64
MAX_NAME = 40
MAX_CMD = 400
MAX_ARGS = 800
MAX_URL = 500
MAX_TOKEN = 4096
CONNECT_S = 20
CALL_S = 45
ID_RE = re.compile(r"^m[0-9a-f]{10}$")
TOOL_RE = re.compile(r"^[A-Za-z0-9_-]{1,48}$")
SAFE_TOOL = re.compile(r"[^A-Za-z0-9_-]+")

# Подсказки в имени и описании: запись, отправка и прочие рискованные действия.
RISK_RE = re.compile(
    r"\b(?:write|delete|remove|unlink|rmdir|overwrite|rename|move|mkdir|create|update|put|post|"
    r"send|email|upload|publish|exec|execute|shell|spawn|kill|chmod|chown|drop|format|install|"
    r"download|fetch|http|request|webhook)\b|"
    r"запис|удал|отправ|созда|перезапис|скача|загруз|выполн",
    re.I,
)
READ_RE = re.compile(
    r"\b(?:read|list|get|search|find|show|describe|stat|head|tail|lookup|query|echo|ping)\b|"
    r"прочит|список|найд|покаж|опис",
    re.I,
)

log_hidden = hide_secrets


class McpError(ValueError):
    pass


def _write(path: Path, data: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(path.name + ".tmp")
    tmp.write_bytes(data)
    os.replace(tmp, path)


def _clean(text: str, limit: int) -> str:
    return " ".join(str(text or "").split())[:limit]


def tool_key(server_id: str, name: str) -> str:
    safe = SAFE_TOOL.sub("_", name).strip("_")[:48] or "tool"
    return f"{PREFIX}{server_id}_{safe}"[:64]


def looks_risky(tool: dict[str, Any], remote: bool) -> bool:
    """Удалённый вызов всегда уходит с компьютера. Локальный — если пишет, шлёт или это неясно."""
    if remote:
        return True
    ann = tool.get("annotations") if isinstance(tool.get("annotations"), dict) else {}
    if ann.get("destructiveHint") is True or ann.get("openWorldHint") is True:
        return True
    blob = f"{tool.get('name') or ''} {tool.get('description') or ''}"
    if RISK_RE.search(blob):
        return True
    if ann.get("readOnlyHint") is True:
        return False
    return not READ_RE.search(str(tool.get("name") or ""))


def is_remote_url(url: str) -> bool:
    host = urlparse(url).hostname or ""
    return not is_loopback(host)


def normalize_url(raw: str) -> str:
    url = (raw or "").strip()
    try:
        parsed = urlparse(url)
        parsed.port  # noqa: B018
    except ValueError:
        raise McpError("Неверный адрес сервера") from None
    if parsed.scheme not in {"http", "https"} or not parsed.hostname or re.search(r"\s", url):
        raise McpError("Адрес должен начинаться с http:// или https://")
    if parsed.username or parsed.password:
        raise McpError("В адресе не должно быть логина и пароля")
    if parsed.scheme == "http" and not is_loopback(parsed.hostname):
        raise McpError("Для внешнего сервера нужен адрес https://")
    if len(url) > MAX_URL:
        raise McpError("Адрес слишком длинный")
    return url


def _origin(server: dict[str, Any]) -> str:
    if server.get("transport") == "http":
        parsed = urlparse(server.get("url") or "")
        host = (parsed.hostname or "").lower()
        port = parsed.port or (443 if parsed.scheme == "https" else 80)
        return f"{parsed.scheme}://{host}:{port}"
    return "stdio:" + (server.get("command") or "")


# ---------- JSON-RPC поверх stdio ----------

class StdioTransport:
    def __init__(self, command: str, args: list[str], cwd: str | None = None) -> None:
        argv = [command, *args]
        self.proc = subprocess.Popen(
            argv,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            cwd=cwd or None,
            **hidden_kwargs(),
        )
        self._ids = 0
        self._lock = threading.Lock()
        self._pending: dict[int, queue.Queue] = {}
        self._alive = True
        self._reader = threading.Thread(target=self._read, daemon=True)
        self._err = threading.Thread(target=self._drain_err, daemon=True)
        self._reader.start()
        self._err.start()

    def _drain_err(self) -> None:
        try:
            if self.proc.stderr:
                self.proc.stderr.read()
        except Exception:
            return

    def _read_message(self) -> dict | None:
        stdout = self.proc.stdout
        if stdout is None:
            return None
        header = b""
        while True:
            ch = stdout.read(1)
            if not ch:
                return None
            if ch in (b" ", b"\t", b"\r"):
                continue
            if ch == b"\n":
                continue
            header = ch
            break
        if header == b"{":
            rest = stdout.readline()
            raw = header + rest
            return json.loads(raw.decode("utf-8"))
        # Старый кадр Content-Length, как у части серверов.
        line = header + stdout.readline()
        headers = {line.split(b":", 1)[0].strip().lower(): line.split(b":", 1)[1].strip()} if b":" in line else {}
        while True:
            nxt = stdout.readline()
            if not nxt or nxt in (b"\n", b"\r\n"):
                break
            if b":" in nxt:
                key, val = nxt.split(b":", 1)
                headers[key.strip().lower()] = val.strip()
        length = int(headers.get(b"content-length") or 0)
        if length <= 0 or length > 8_000_000:
            raise McpError("сервер прислал слишком большой ответ")
        body = stdout.read(length)
        return json.loads(body.decode("utf-8"))

    def _read(self) -> None:
        try:
            while self._alive:
                msg = self._read_message()
                if msg is None:
                    break
                ident = msg.get("id")
                if ident is None:
                    continue
                pending = self._pending.get(int(ident))
                if pending is not None:
                    pending.put(msg)
        except Exception as exc:  # noqa: BLE001
            log.info("чтение MCP stdio: %s", exc)
        finally:
            self._alive = False
            for pending in list(self._pending.values()):
                pending.put({"error": {"message": "сервер закрыл соединение"}})

    def request(self, method: str, params: dict | None = None, timeout: float = CONNECT_S) -> Any:
        if not self._alive or self.proc.poll() is not None:
            raise McpError("сервер MCP не отвечает")
        with self._lock:
            self._ids += 1
            ident = self._ids
            wait: queue.Queue = queue.Queue()
            self._pending[ident] = wait
            payload = {"jsonrpc": "2.0", "id": ident, "method": method}
            if params is not None:
                payload["params"] = params
            raw = (json.dumps(payload, ensure_ascii=False) + "\n").encode("utf-8")
            try:
                assert self.proc.stdin is not None
                self.proc.stdin.write(raw)
                self.proc.stdin.flush()
            except Exception as exc:
                self._pending.pop(ident, None)
                raise McpError("не удалось отправить запрос серверу") from exc
        try:
            msg = wait.get(timeout=timeout)
        except queue.Empty:
            raise McpError("сервер MCP не ответил вовремя") from None
        finally:
            self._pending.pop(ident, None)
        if "error" in msg:
            err = msg["error"]
            detail = err.get("message") if isinstance(err, dict) else str(err)
            raise McpError(str(detail or "ошибка сервера MCP"))
        return msg.get("result")

    def notify(self, method: str, params: dict | None = None) -> None:
        payload = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            payload["params"] = params
        raw = (json.dumps(payload, ensure_ascii=False) + "\n").encode("utf-8")
        if self.proc.stdin is None:
            return
        self.proc.stdin.write(raw)
        self.proc.stdin.flush()

    def close(self) -> None:
        self._alive = False
        try:
            if self.proc.stdin:
                self.proc.stdin.close()
        except Exception:
            pass
        if self.proc.poll() is None:
            try:
                subprocess.run(["taskkill", "/T", "/F", "/PID", str(self.proc.pid)], capture_output=True, **hidden_kwargs())
            except Exception:
                self.proc.kill()


# ---------- HTTP / SSE ----------

def _parse_sse(text: str) -> list[dict]:
    events, data = [], []
    event = "message"
    for line in text.splitlines():
        if line.startswith("event:"):
            event = line[6:].strip() or "message"
        elif line.startswith("data:"):
            data.append(line[5:].lstrip())
        elif line == "":
            if data:
                events.append({"event": event, "data": "\n".join(data)})
            event, data = "message", []
    if data:
        events.append({"event": event, "data": "\n".join(data)})
    return events


def _json_from_http(response: httpx.Response) -> dict:
    ctype = (response.headers.get("content-type") or "").lower()
    text = response.text
    if "text/event-stream" in ctype or text.lstrip().startswith("event:") or "data:" in text[:40]:
        for item in _parse_sse(text):
            try:
                payload = json.loads(item["data"])
            except ValueError:
                continue
            if isinstance(payload, dict) and ("result" in payload or "error" in payload or payload.get("id") is not None):
                return payload
        raise McpError("сервер MCP не вернул ответ")
    try:
        payload = json.loads(text) if text.strip() else {}
    except ValueError as exc:
        raise McpError("сервер MCP вернул не JSON") from exc
    if not isinstance(payload, dict):
        raise McpError("сервер MCP вернул неверный ответ")
    return payload


class HttpTransport:
    def __init__(self, url: str, token: str = "") -> None:
        self.url = url
        self.token = token
        self.session = ""
        self._ids = 0
        self._sse_url = ""
        self._sse_queue: queue.Queue = queue.Queue()
        self._sse_stop = threading.Event()
        self._sse_thread: threading.Thread | None = None
        self.client = httpx.Client(timeout=CONNECT_S, follow_redirects=False)

    def _headers(self) -> dict[str, str]:
        headers = {
            "Content-Type": "application/json",
            "Accept": "application/json, text/event-stream",
            "User-Agent": "ElfinLocal/0.1",
        }
        if self.session:
            headers["Mcp-Session-Id"] = self.session
        if self.token:
            headers["Authorization"] = "Bearer " + self.token
        return headers

    def _check_url(self, url: str) -> None:
        parsed = urlparse(url)
        if parsed.scheme not in {"http", "https"} or not parsed.hostname:
            raise McpError("сервер MCP указал недопустимый адрес")
        if parsed.scheme == "http" and not is_loopback(parsed.hostname):
            raise McpError("сервер MCP указал незащищённый адрес")

    def request(self, method: str, params: dict | None = None, timeout: float = CONNECT_S) -> Any:
        if self._sse_url:
            return self._sse_request(method, params, timeout)
        self._ids += 1
        ident = self._ids
        payload: dict[str, Any] = {"jsonrpc": "2.0", "id": ident, "method": method}
        if params is not None:
            payload["params"] = params
        try:
            response = self.client.post(self.url, headers=self._headers(), json=payload, timeout=timeout)
        except httpx.HTTPError as exc:
            raise McpError("не удалось связаться с сервером MCP") from exc
        sid = response.headers.get("mcp-session-id") or response.headers.get("Mcp-Session-Id")
        if sid:
            self.session = sid
        if response.status_code in {404, 405, 415} and method == "initialize":
            self._open_sse()
            return self._sse_request(method, params, timeout)
        if response.status_code >= 400:
            raise McpError(f"сервер MCP ответил кодом {response.status_code}")
        msg = _json_from_http(response)
        if "error" in msg:
            err = msg["error"]
            detail = err.get("message") if isinstance(err, dict) else str(err)
            raise McpError(str(detail or "ошибка сервера MCP"))
        return msg.get("result")

    def notify(self, method: str, params: dict | None = None) -> None:
        payload: dict[str, Any] = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            payload["params"] = params
        target = self._sse_url or self.url
        try:
            self.client.post(target, headers=self._headers(), json=payload, timeout=CONNECT_S)
        except httpx.HTTPError:
            return

    def _open_sse(self) -> None:
        self._check_url(self.url)
        headers = {"Accept": "text/event-stream", "User-Agent": "ElfinLocal/0.1"}
        if self.token:
            headers["Authorization"] = "Bearer " + self.token

        def listen() -> None:
            try:
                with self.client.stream("GET", self.url, headers=headers, timeout=None) as stream:
                    buf = ""
                    for chunk in stream.iter_text():
                        if self._sse_stop.is_set():
                            break
                        buf += chunk
                        while "\n\n" in buf:
                            block, buf = buf.split("\n\n", 1)
                            for item in _parse_sse(block + "\n\n"):
                                if item["event"] == "endpoint":
                                    self._sse_queue.put({"endpoint": item["data"]})
                                else:
                                    try:
                                        self._sse_queue.put(json.loads(item["data"]))
                                    except ValueError:
                                        continue
            except Exception as exc:  # noqa: BLE001
                self._sse_queue.put({"error": {"message": str(exc)}})

        self._sse_thread = threading.Thread(target=listen, daemon=True)
        self._sse_thread.start()
        deadline = time.time() + CONNECT_S
        while time.time() < deadline:
            try:
                item = self._sse_queue.get(timeout=0.2)
            except queue.Empty:
                continue
            endpoint = item.get("endpoint") if isinstance(item, dict) else None
            if endpoint:
                target = urljoin(self.url, str(endpoint).strip())
                self._check_url(target)
                # Сообщения SSE можно слать только на тот же хост.
                if urlparse(target).hostname != urlparse(self.url).hostname:
                    raise McpError("сервер MCP указал чужой адрес")
                self._sse_url = target
                return
            if isinstance(item, dict) and item.get("error"):
                raise McpError("не удалось открыть поток SSE")
        raise McpError("сервер SSE не прислал адрес сообщений")

    def _sse_request(self, method: str, params: dict | None, timeout: float) -> Any:
        self._ids += 1
        ident = self._ids
        payload: dict[str, Any] = {"jsonrpc": "2.0", "id": ident, "method": method}
        if params is not None:
            payload["params"] = params
        try:
            response = self.client.post(self._sse_url, headers=self._headers(), json=payload, timeout=timeout)
        except httpx.HTTPError as exc:
            raise McpError("не удалось связаться с сервером MCP") from exc
        if response.status_code >= 400:
            raise McpError(f"сервер MCP ответил кодом {response.status_code}")
        deadline = time.time() + timeout
        while time.time() < deadline:
            try:
                msg = self._sse_queue.get(timeout=0.2)
            except queue.Empty:
                continue
            if isinstance(msg, dict) and msg.get("id") == ident:
                if "error" in msg:
                    err = msg["error"]
                    detail = err.get("message") if isinstance(err, dict) else str(err)
                    raise McpError(str(detail or "ошибка сервера MCP"))
                return msg.get("result")
        raise McpError("сервер MCP не ответил вовремя")

    def close(self) -> None:
        self._sse_stop.set()
        try:
            self.client.close()
        except Exception:
            pass


# ---------- сессия одного сервера ----------

class Session:
    def __init__(self, server: dict[str, Any], token: str = "") -> None:
        self.server = server
        if server["transport"] == "stdio":
            self.transport: StdioTransport | HttpTransport = StdioTransport(server["command"], server.get("args") or [])
        else:
            self.transport = HttpTransport(server["url"], token)
        self.tools: list[dict[str, Any]] = []

    def start(self) -> list[dict[str, Any]]:
        result = self.transport.request("initialize", {
            "protocolVersion": PROTOCOL,
            "capabilities": {},
            "clientInfo": {"name": "ELFIN", "version": "0.1.0"},
        })
        if not isinstance(result, dict):
            raise McpError("сервер MCP не принял подключение")
        self.transport.notify("notifications/initialized")
        listed = self.transport.request("tools/list", {})
        tools = listed.get("tools") if isinstance(listed, dict) else None
        if not isinstance(tools, list):
            tools = []
        clean = []
        for item in tools[:MAX_TOOLS]:
            if not isinstance(item, dict):
                continue
            name = str(item.get("name") or "").strip()
            if not name or len(name) > 128:
                continue
            schema = item.get("inputSchema") if isinstance(item.get("inputSchema"), dict) else {"type": "object", "properties": {}}
            clean.append({
                "name": name,
                "description": str(item.get("description") or name)[:500],
                "inputSchema": schema,
                "annotations": item.get("annotations") if isinstance(item.get("annotations"), dict) else {},
            })
        self.tools = clean
        return clean

    def call(self, name: str, arguments: dict[str, Any]) -> dict[str, Any]:
        result = self.transport.request("tools/call", {"name": name, "arguments": arguments or {}}, timeout=CALL_S)
        if not isinstance(result, dict):
            return {"ok": True, "text": str(result)}
        chunks = []
        for item in result.get("content") or []:
            if isinstance(item, dict) and item.get("type") == "text":
                chunks.append(str(item.get("text") or ""))
            elif isinstance(item, dict):
                chunks.append(json.dumps(item, ensure_ascii=False)[:2000])
        text = "\n".join(chunks).strip()
        if result.get("isError"):
            return {"ok": False, "detail": text or "инструмент MCP вернул ошибку"}
        return {"ok": True, "text": text[:24000], "truncated": len(text) > 24000}

    def close(self) -> None:
        try:
            self.transport.close()
        except Exception:
            pass


# ---------- хранилище и хаб ----------

class Hub:
    def __init__(self, path: Path | None = None, vault: Path | None = None) -> None:
        self.path = path or CONFIG_DIR / "mcp-servers.json"
        self.vault = vault or ROOT / "secure" / "mcp"
        self.lock = threading.RLock()
        self.servers: dict[str, dict[str, Any]] = {}
        self._tokens: dict[str, str] = {}
        self._live: dict[str, Session] = {}
        self._status: dict[str, dict[str, Any]] = {}
        self._load()

    def _load(self) -> None:
        try:
            data = json.loads(self.path.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            return
        if not isinstance(data, dict):
            return
        for item in data.get("servers") or []:
            try:
                server = self._normalize(item, existing=True)
                self.servers[server["id"]] = server
            except (McpError, KeyError, TypeError, ValueError):
                continue
        for sid in self.servers:
            self._token(sid)

    def _save(self) -> None:
        public = []
        for server in self.servers.values():
            public.append({k: server[k] for k in ("id", "name", "transport", "command", "args", "url", "enabled", "seen") if k in server})
        _write(self.path, json.dumps({"servers": public}, ensure_ascii=False, indent=2).encode("utf-8"))

    def _token_path(self, sid: str) -> Path:
        return self.vault / f"{sid}.dpapi"

    def _token(self, sid: str) -> str:
        if sid in self._tokens:
            return self._tokens[sid]
        token = ""
        path = self._token_path(sid)
        server = self.servers.get(sid) or {}
        if path.is_file() and server:
            try:
                blob = json.loads(dpapi.unprotect(path.read_bytes()).decode("utf-8"))
                if blob.get("origin") == _origin(server):
                    token = str(blob.get("token") or "")
            except (OSError, ValueError, AttributeError):
                log.info("токен MCP %s не прочитан", sid)
        if len(token) >= 8:
            KNOWN_SECRETS.add(token)
        self._tokens[sid] = token
        return token

    def _put_token(self, sid: str, token: str) -> None:
        blob = json.dumps({"origin": _origin(self.servers[sid]), "token": token}).encode("utf-8")
        _write(self._token_path(sid), dpapi.protect(blob))
        self._tokens[sid] = token
        if len(token) >= 8:
            KNOWN_SECRETS.add(token)

    def _drop_token(self, sid: str) -> None:
        self._token_path(sid).unlink(missing_ok=True)
        self._tokens[sid] = ""

    def _normalize(self, body: dict, existing: bool = False) -> dict[str, Any]:
        sid = str(body.get("id") or "")
        if existing:
            if not ID_RE.fullmatch(sid):
                raise McpError("сервер не найден")
        transport = str(body.get("transport") or "stdio")
        if transport not in {"stdio", "http"}:
            raise McpError("Нужен локальный запуск или адрес HTTP")
        name = _clean(body.get("name") or "", MAX_NAME)
        command = str(body.get("command") or "").strip()
        raw_args = body.get("args") or []
        if isinstance(raw_args, str):
            args = [a for a in raw_args.split("\n") if a.strip()] if "\n" in raw_args else _split_args(raw_args)
        else:
            args = [str(a) for a in raw_args]
        url = str(body.get("url") or "").strip()
        if transport == "stdio":
            if not command or len(command) > MAX_CMD or any(ch in command for ch in "|&;<>"):
                raise McpError("Укажите программу для локального сервера")
            if sum(len(a) for a in args) > MAX_ARGS:
                raise McpError("Слишком длинные аргументы")
            url = ""
        else:
            url = normalize_url(url)
            command, args = "", []
        if not name:
            name = Path(command).name if command else (urlparse(url).hostname or "MCP")
        blob = f"{name} {command} {url} {' '.join(args)}"
        if has_secret(blob):
            raise McpError("Похоже, токен попал не в то поле. Вставьте его в поле «Токен»")
        return {
            "id": sid,
            "name": name,
            "transport": transport,
            "command": command,
            "args": args,
            "url": url,
            "enabled": bool(body.get("enabled", True)),
            "seen": bool(body.get("seen", False)),
        }

    def snapshot(self) -> dict[str, Any]:
        with self.lock:
            items = []
            for server in self.servers.values():
                st = self._status.get(server["id"]) or {}
                items.append({
                    **{k: server[k] for k in ("id", "name", "transport", "command", "args", "url", "enabled", "seen")},
                    "has_token": bool(self._token(server["id"])),
                    "remote": server["transport"] == "http" and is_remote_url(server.get("url") or ""),
                    "connected": bool(st.get("connected")),
                    "error": st.get("error") or "",
                    "tools": st.get("tools") or [],
                })
            return {"ok": True, "servers": items}

    def save(self, body: dict) -> dict:
        token = str(body.get("token") or "").strip()
        if token.lower().startswith("bearer "):
            token = token[7:].strip()
        if token and (len(token) > MAX_TOKEN or not re.fullmatch(r"[\x21-\x7e]+", token)):
            raise McpError("В токене есть пробелы или недопустимые символы")
        with self.lock:
            sid = str(body.get("id") or "")
            old = self.servers.get(sid) if sid else None
            if not old and len(self.servers) >= MAX_SERVERS:
                raise McpError("Слишком много серверов MCP")
            if not sid:
                sid = "m" + os.urandom(5).hex()
            merged = {**(old or {}), **body, "id": sid}
            if old and "seen" not in body:
                merged["seen"] = old.get("seen", False)
            server = self._normalize(merged)
            if token and len(token) >= 8 and any(token in str(server.get(f) or "") for f in ("name", "command", "url")):
                raise McpError("Похоже, токен попал не в то поле. Вставьте его в поле «Токен»")
            if old and _origin(old) != _origin(server):
                server["seen"] = False
                self._drop(sid)
                # Кэш токена привязан к старому адресу: иначе он уйдёт на новый сервер.
                self._tokens.pop(sid, None)
            self.servers[sid] = server
            if token:
                self._put_token(sid, token)
            elif body.get("clear_token"):
                self._drop_token(sid)
            self._save()
            return self.snapshot()

    def delete(self, sid: str) -> dict:
        with self.lock:
            if sid not in self.servers:
                raise McpError("сервер не найден")
            self._drop(sid)
            self.servers.pop(sid, None)
            self._drop_token(sid)
            self._status.pop(sid, None)
            self._save()
            return self.snapshot()

    def set_enabled(self, sid: str, enabled: bool) -> dict:
        with self.lock:
            server = self.servers.get(sid)
            if server is None:
                raise McpError("сервер не найден")
            server["enabled"] = bool(enabled)
            if not enabled:
                self._drop(sid)
                self._status[sid] = {"connected": False, "tools": [], "error": ""}
            self._save()
            return self.snapshot()

    def _drop(self, sid: str) -> None:
        live = self._live.pop(sid, None)
        if live is not None:
            live.close()

    def close(self) -> None:
        with self.lock:
            for sid in list(self._live):
                self._drop(sid)

    def remote_blocked(self, server: dict, mode: str) -> str:
        if server["transport"] != "http" or not is_remote_url(server.get("url") or ""):
            return ""
        if mode == "offline":
            return "сеть выключена"
        return ""

    def ensure(self, mode: str, confirm: Callable[[str, str], bool] | None = None, only: str = "") -> None:
        """Подключает включённые серверы. Ошибка одного не останавливает остальные."""
        with self.lock:
            ids = [only] if only else list(self.servers)
        for sid in ids:
            try:
                self._ensure_one(sid, mode, confirm)
            except Exception as exc:  # noqa: BLE001
                log.info("MCP %s: %s", sid, log_hidden(str(exc)))
                with self.lock:
                    self._drop(sid)
                    self._status[sid] = {"connected": False, "tools": [], "error": str(exc)[:300]}

    def _ensure_one(self, sid: str, mode: str, confirm: Callable[[str, str], bool] | None) -> None:
        with self.lock:
            server = self.servers.get(sid)
            if server is None or not server.get("enabled"):
                self._drop(sid)
                return
            if sid in self._live:
                return
            blocked = self.remote_blocked(server, mode)
            if blocked:
                self._status[sid] = {"connected": False, "tools": [], "error": blocked}
                return
            snapshot = dict(server)
            token = self._token(sid)
        if not snapshot.get("seen"):
            if confirm is None:
                with self.lock:
                    self._status[sid] = {"connected": False, "tools": [], "error": "нужно подтверждение первого подключения"}
                return
            if snapshot["transport"] == "http" and is_remote_url(snapshot.get("url") or ""):
                host = urlparse(snapshot["url"]).hostname or snapshot["url"]
                body = f"Впервые подключиться к удалённому MCP-серверу «{snapshot['name']}»?\n\n{host}\nЗапросы уйдут с этого компьютера."
            else:
                shown = snapshot.get("command") or snapshot.get("url") or snapshot["name"]
                body = f"Запустить MCP-сервер «{snapshot['name']}»?\n\n{shown}"
            if not confirm("MCP-сервер", body):
                with self.lock:
                    self._status[sid] = {"connected": False, "tools": [], "error": "подключение отменено"}
                return
            with self.lock:
                if sid in self.servers:
                    self.servers[sid]["seen"] = True
                    self._save()
        session = Session(snapshot, token)
        try:
            tools = session.start()
        except Exception:
            session.close()
            raise
        with self.lock:
            self._drop(sid)
            self._live[sid] = session
            self._status[sid] = {
                "connected": True,
                "error": "",
                "tools": [{"name": t["name"], "description": t["description"]} for t in tools],
            }

    def specs(self) -> list[dict[str, Any]]:
        with self.lock:
            out = []
            for sid, session in self._live.items():
                server = self.servers.get(sid) or {}
                if not server.get("enabled"):
                    continue
                for tool in session.tools:
                    out.append({
                        "type": "function",
                        "function": {
                            "name": tool_key(sid, tool["name"]),
                            "description": f"MCP «{server.get('name') or sid}»: {tool['description']}",
                            "parameters": tool.get("inputSchema") or {"type": "object", "properties": {}},
                        },
                    })
            return out

    def lookup(self, key: str) -> tuple[str, dict[str, Any], dict[str, Any]] | None:
        if not key.startswith(PREFIX):
            return None
        with self.lock:
            for sid, session in self._live.items():
                server = self.servers.get(sid)
                if not server:
                    continue
                for tool in session.tools:
                    if tool_key(sid, tool["name"]) == key:
                        return sid, server, tool
        return None

    def call(self, key: str, arguments: dict[str, Any] | None, runtime) -> dict[str, Any]:
        found = self.lookup(key)
        if found is None:
            return {"ok": False, "detail": f"нет инструмента {key}"}
        sid, server, tool = found
        mode = getattr(getattr(runtime, "web", None), "mode", "")
        blocked = self.remote_blocked(server, mode)
        if blocked:
            return {"ok": False, "detail": blocked}
        remote = server["transport"] == "http" and is_remote_url(server.get("url") or "")
        preview = json.dumps(arguments or {}, ensure_ascii=False)
        if len(preview) > 400:
            preview = preview[:399] + "…"
        preview = hide_secrets(preview)
        # Инструменты MCP не одобряются заранее: рискованный вызов всегда спрашивает владельца.
        if looks_risky(tool, remote) or remote:
            title = "Инструмент MCP"
            where = urlparse(server.get("url") or "").hostname or "этот компьютер"
            body = f"Вызвать «{tool['name']}» на сервере «{server['name']}» ({where})?\n\n{preview}"
            if not runtime.confirm(title, body):
                return {"ok": False, "detail": "вызов отменён"}
        with self.lock:
            session = self._live.get(sid)
        if session is None:
            return {"ok": False, "detail": "сервер MCP не подключён"}
        try:
            return session.call(tool["name"], arguments or {})
        except Exception as exc:  # noqa: BLE001
            log.info("вызов MCP %s: %s", sid, log_hidden(str(exc)))
            with self.lock:
                self._drop(sid)
                self._status[sid] = {"connected": False, "tools": [], "error": str(exc)[:300]}
            return {"ok": False, "detail": str(exc)[:300]}

    def on_mode(self, mode: str) -> None:
        if mode != "offline":
            return
        with self.lock:
            for sid, server in self.servers.items():
                if server["transport"] == "http" and is_remote_url(server.get("url") or ""):
                    self._drop(sid)
                    self._status[sid] = {"connected": False, "tools": [], "error": "сеть выключена"}

    def apply(self, body: dict, mode: str, confirm: Callable[[str, str], bool]) -> dict:
        op = str(body.get("op") or "list")
        if op == "list":
            return self.snapshot()
        if op == "save":
            before = set(self.servers)
            self.save(body)
            sid = str(body.get("id") or "") or next(iter(set(self.servers) - before), "")
            if sid and self.servers.get(sid, {}).get("enabled"):
                self.ensure(mode, confirm, only=sid)
            return self.snapshot()
        sid = str(body.get("id") or "")
        if op == "delete":
            return self.delete(sid)
        if op == "enable":
            self.set_enabled(sid, True)
            self.ensure(mode, confirm, only=sid)
            return self.snapshot()
        if op == "disable":
            return self.set_enabled(sid, False)
        if op == "connect":
            self.ensure(mode, confirm, only=sid)
            return self.snapshot()
        raise McpError("Неизвестная операция")


def _split_args(raw: str) -> list[str]:
    text = (raw or "").strip()
    if not text:
        return []
    out, buf, quoted = [], [], False
    for ch in text:
        if ch == '"':
            quoted = not quoted
        elif ch.isspace() and not quoted:
            if buf:
                out.append("".join(buf))
                buf = []
        else:
            buf.append(ch)
    if buf or quoted:
        out.append("".join(buf))
    return out
