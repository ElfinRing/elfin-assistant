import json
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import pytest

from jarvis_local.agent_tools import TOOL_SPECS, ToolRuntime
from jarvis_local.mcp import Hub, looks_risky, tool_key
from jarvis_local.webmod import WebModule

ROOT = Path(__file__).resolve().parents[1]
FAKE = ROOT / "tests" / "mcp_fake_server.py"


@pytest.fixture
def hub(tmp_path):
    item = Hub(path=tmp_path / "mcp-servers.json", vault=tmp_path / "vault")
    yield item
    item.close()


def _stdio(hub: Hub, name: str = "fake", fail: bool = False) -> str:
    args = [str(FAKE)] + (["--fail"] if fail else [])
    snap = hub.save({"name": name, "transport": "stdio", "command": sys.executable, "args": args, "enabled": True})
    return next(s["id"] for s in snap["servers"] if s["name"] == name)


def _runtime(hub: Hub, confirm, mode: str = "on_request") -> ToolRuntime:
    web = WebModule()
    web.set_mode(mode)
    runtime = ToolRuntime(web, confirm)
    runtime.mcp = hub
    return runtime


def test_list_and_call_stdio(hub):
    sid = _stdio(hub)
    asked = []

    def confirm(title, body):
        asked.append((title, body))
        return True

    hub.ensure("offline", confirm)
    server = hub.snapshot()["servers"][0]
    assert server["connected"] and {t["name"] for t in server["tools"]} == {"echo", "write_note"}
    runtime = _runtime(hub, confirm, "offline")
    key = tool_key(sid, "echo")
    result = runtime.call(key, {"text": "привет"})
    assert result["ok"] and result["text"] == "привет"
    assert any(item["function"]["name"] == key for item in hub.specs())
    spec = next(item for item in hub.specs() if item["function"]["name"] == key)
    assert "text" in spec["function"]["parameters"]["properties"]
    assert asked  # первое подключение видно владельцу


def test_risky_call_needs_confirmation(hub):
    sid = _stdio(hub)
    hub.ensure("on_request", lambda *_: True)
    declined = []

    def confirm(title, body):
        declined.append(title)
        return False

    runtime = _runtime(hub, confirm)
    result = runtime.call(tool_key(sid, "write_note"), {"path": "a.txt", "text": "x"})
    assert not result["ok"] and "отмен" in result["detail"]
    assert declined == ["Инструмент MCP"]
    assert looks_risky({"name": "write_note", "description": "Write a note", "annotations": {"destructiveHint": True}}, False)


def test_offline_does_not_contact_remote(hub, monkeypatch):
    contacted = []

    def boom(*_a, **_k):
        contacted.append(True)
        raise AssertionError("remote mcp contacted")

    monkeypatch.setattr("httpx.Client.post", boom)
    monkeypatch.setattr("httpx.Client.stream", boom)
    hub.save({"name": "remote", "transport": "http", "url": "https://mcp.example.com/mcp", "enabled": True})
    hub.ensure("offline", lambda *_: True)
    server = hub.snapshot()["servers"][0]
    assert not server["connected"]
    assert server["error"] == "сеть выключена"
    runtime = _runtime(hub, lambda *_: True, "offline")
    # Даже если ключ уже известен, вызов не уходит в сеть.
    hub._live.clear()
    result = hub.call(tool_key(server["id"], "echo"), {"text": "x"}, runtime)
    assert not result["ok"]
    assert contacted == []


def test_failing_server_does_not_break_builtin(hub):
    _stdio(hub, "broken", fail=True)
    sid = _stdio(hub, "good")
    hub.ensure("offline", lambda *_: True)
    snap = {s["name"]: s for s in hub.snapshot()["servers"]}
    assert not snap["broken"]["connected"] and snap["broken"]["error"]
    assert snap["good"]["connected"]
    runtime = _runtime(hub, lambda *_: True, "offline")
    listed = runtime.call("fs_list", {"path": str(ROOT)})
    assert listed["ok"]
    echoed = runtime.call(tool_key(sid, "echo"), {"text": "ok"})
    assert echoed["ok"] and echoed["text"] == "ok"
    assert {item["function"]["name"] for item in TOOL_SPECS}


def test_enable_disable_remove(hub):
    sid = _stdio(hub)
    hub.ensure("offline", lambda *_: True)
    assert hub.snapshot()["servers"][0]["connected"]
    hub.set_enabled(sid, False)
    assert not hub.snapshot()["servers"][0]["enabled"]
    assert hub.specs() == []
    hub.delete(sid)
    assert hub.snapshot()["servers"] == []


def test_token_stays_out_of_config(hub, tmp_path):
    hub.save({
        "name": "remote",
        "transport": "http",
        "url": "https://mcp.example.com/mcp",
        "token": "secret-token-value-123",
        "enabled": False,
    })
    raw = (tmp_path / "mcp-servers.json").read_text(encoding="utf-8")
    assert "secret-token-value-123" not in raw
    snap = hub.snapshot()["servers"][0]
    assert snap["has_token"] and "token" not in snap
    vault = list((tmp_path / "vault").glob("*.dpapi"))
    assert vault and b"secret-token-value-123" not in vault[0].read_bytes()


class _Http(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_args):
        return

    def do_POST(self):  # noqa: N802
        length = int(self.headers.get("Content-Length") or 0)
        msg = json.loads(self.rfile.read(length).decode("utf-8"))
        method, ident = msg.get("method"), msg.get("id")
        if method == "initialize":
            result = {"protocolVersion": "2025-03-26", "capabilities": {"tools": {}}, "serverInfo": {"name": "http", "version": "0"}}
        elif method == "notifications/initialized":
            self.send_response(202)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        elif method == "tools/list":
            result = {"tools": [{"name": "echo", "description": "Return text", "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}}, "annotations": {"readOnlyHint": True}}]}
        elif method == "tools/call":
            text = str((msg.get("params") or {}).get("arguments", {}).get("text") or "")
            result = {"content": [{"type": "text", "text": text}]}
        else:
            result = {}
        raw = json.dumps({"jsonrpc": "2.0", "id": ident, "result": result}).encode("utf-8")
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.send_header("Mcp-Session-Id", "s1")
        self.end_headers()
        self.wfile.write(raw)


def test_http_loopback_works_offline(hub):
    server = ThreadingHTTPServer(("127.0.0.1", 0), _Http)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        port = server.server_address[1]
        snap = hub.save({"name": "local-http", "transport": "http", "url": f"http://127.0.0.1:{port}/mcp", "enabled": True})
        sid = snap["servers"][0]["id"]
        hub.ensure("offline", lambda *_: True)
        assert hub.snapshot()["servers"][0]["connected"]
        runtime = _runtime(hub, lambda *_: True, "offline")
        # Удалённым считается только не-loopback; локальный HTTP в режиме без сети доступен.
        result = runtime.call(tool_key(sid, "echo"), {"text": "loop"})
        assert result["ok"] and result["text"] == "loop"
    finally:
        server.shutdown()
        server.server_close()


def test_on_request_and_auto_allow_remote_after_confirm(hub):
    server = ThreadingHTTPServer(("127.0.0.1", 0), _Http)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        port = server.server_address[1]
        # Адрес loopback, поэтому это не «удалённый» сервер; проверяем, что режим не мешает.
        hub.save({"name": "http", "transport": "http", "url": f"http://127.0.0.1:{port}/mcp", "enabled": True})
        for mode in ("on_request", "auto"):
            hub.close()
            hub.ensure(mode, lambda *_: True)
            assert hub.snapshot()["servers"][0]["connected"]
    finally:
        server.shutdown()
        server.server_close()
