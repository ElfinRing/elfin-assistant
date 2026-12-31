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


def _http_server(handler=_Http):
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    return server


class _AuthHttp(_Http):
    seen_auth: list[str] = []

    def do_POST(self):  # noqa: N802
        type(self).seen_auth.append(self.headers.get("Authorization") or "")
        super().do_POST()


def test_first_connect_decline_and_missing_confirm(hub):
    sid = _stdio(hub)
    asked = []
    hub.ensure("offline", lambda title, body: asked.append(title) or False)
    server = hub.snapshot()["servers"][0]
    assert asked == ["MCP-сервер"]
    assert not server["connected"] and server["error"] == "подключение отменено"
    assert not server["seen"]
    hub.ensure("offline", None)
    assert hub.snapshot()["servers"][0]["error"] == "нужно подтверждение первого подключения"
    hub.ensure("offline", lambda *_: True)
    assert hub.snapshot()["servers"][0]["connected"]
    assert hub.lookup(tool_key(sid, "echo")) is not None


def test_safe_local_call_skips_tool_confirm_risky_needs_approval(hub):
    sid = _stdio(hub)
    connects = []
    hub.ensure("offline", lambda title, body: connects.append(title) or True)
    assert connects == ["MCP-сервер"]
    tool_asks = []

    def confirm(title, body):
        tool_asks.append((title, body))
        return False

    runtime = _runtime(hub, confirm, "offline")
    echoed = runtime.call(tool_key(sid, "echo"), {"text": "тихо"})
    assert echoed["ok"] and echoed["text"] == "тихо"
    assert tool_asks == []
    blocked = runtime.call(tool_key(sid, "write_note"), {"path": "a.txt", "text": "x"})
    assert not blocked["ok"] and "отмен" in blocked["detail"]
    assert tool_asks and tool_asks[0][0] == "Инструмент MCP"
    allowed = runtime.call(tool_key(sid, "write_note"), {"path": "a.txt", "text": "x"})
    # Второй вызов всё ещё отклонён тем же confirm=False; одобрение проверяем отдельно.
    assert not allowed["ok"]
    runtime.confirm = lambda title, body: True
    written = runtime.call(tool_key(sid, "write_note"), {"path": "a.txt", "text": "x"})
    assert written["ok"] and written["text"] == "written"


def test_remote_call_always_asks_even_when_readonly(hub, monkeypatch):
    monkeypatch.setattr("jarvis_local.mcp.is_remote_url", lambda url: True)
    server = _http_server()
    try:
        port = server.server_address[1]
        snap = hub.save({"name": "far", "transport": "http", "url": f"http://127.0.0.1:{port}/mcp", "enabled": True})
        sid = snap["servers"][0]["id"]
        first = []
        hub.ensure("on_request", lambda title, body: first.append(body) or True)
        assert hub.snapshot()["servers"][0]["connected"]
        assert first and "удалённ" in first[0]
        declined = []
        runtime = _runtime(hub, lambda title, body: declined.append((title, body)) or False, "on_request")
        result = runtime.call(tool_key(sid, "echo"), {"text": "hi"})
        assert not result["ok"] and "отмен" in result["detail"]
        assert declined and declined[0][0] == "Инструмент MCP"
        runtime.confirm = lambda *_: True
        ok = runtime.call(tool_key(sid, "echo"), {"text": "hi"})
        assert ok["ok"] and ok["text"] == "hi"
        assert looks_risky({"name": "echo", "description": "Return text", "annotations": {"readOnlyHint": True}}, True)
    finally:
        server.shutdown()
        server.server_close()


def test_offline_on_mode_drops_live_remote(hub, monkeypatch):
    monkeypatch.setattr("jarvis_local.mcp.is_remote_url", lambda url: True)
    server = _http_server()
    try:
        port = server.server_address[1]
        snap = hub.save({"name": "far", "transport": "http", "url": f"http://127.0.0.1:{port}/mcp", "enabled": True})
        sid = snap["servers"][0]["id"]
        hub.ensure("on_request", lambda *_: True)
        assert hub.snapshot()["servers"][0]["connected"]
        hub.on_mode("offline")
        state = hub.snapshot()["servers"][0]
        assert not state["connected"] and state["error"] == "сеть выключена"
        runtime = _runtime(hub, lambda *_: True, "offline")
        result = hub.call(tool_key(sid, "echo"), {"text": "x"}, runtime)
        assert not result["ok"]
    finally:
        server.shutdown()
        server.server_close()


def test_apply_add_enable_disable_remove(hub):
    asked = []

    def confirm(title, body):
        asked.append(title)
        return True

    body = {"op": "save", "name": "fake", "transport": "stdio", "command": sys.executable, "args": [str(FAKE)], "enabled": True}
    snap = hub.apply(body, "offline", confirm)
    assert snap["ok"] and len(snap["servers"]) == 1
    sid = snap["servers"][0]["id"]
    assert snap["servers"][0]["connected"]
    assert {t["name"] for t in snap["servers"][0]["tools"]} == {"echo", "write_note"}
    disabled = hub.apply({"op": "disable", "id": sid}, "offline", confirm)
    assert not disabled["servers"][0]["enabled"]
    assert not disabled["servers"][0]["connected"]
    assert hub.specs() == []
    enabled = hub.apply({"op": "enable", "id": sid}, "offline", confirm)
    assert enabled["servers"][0]["enabled"] and enabled["servers"][0]["connected"]
    gone = hub.apply({"op": "delete", "id": sid}, "offline", confirm)
    assert gone["servers"] == []
    assert hub.apply({"op": "list"}, "offline", confirm)["servers"] == []


def test_token_survives_reload_and_stays_out_of_snapshot(hub, tmp_path):
    _AuthHttp.seen_auth = []
    server = _http_server(_AuthHttp)
    try:
        port = server.server_address[1]
        token = "secret-token-value-123"
        snap = hub.save({
            "name": "local-http",
            "transport": "http",
            "url": f"http://127.0.0.1:{port}/mcp",
            "token": token,
            "enabled": True,
        })
        sid = snap["servers"][0]["id"]
        hub.ensure("offline", lambda *_: True)
        assert hub.snapshot()["servers"][0]["connected"]
        assert any(item == f"Bearer {token}" for item in _AuthHttp.seen_auth)
        raw = (tmp_path / "mcp-servers.json").read_text(encoding="utf-8")
        assert token not in raw
        shown = json.dumps(hub.snapshot(), ensure_ascii=False)
        assert token not in shown
        hub.close()
        again = Hub(path=tmp_path / "mcp-servers.json", vault=tmp_path / "vault")
        try:
            again.ensure("offline", lambda *_: True)
            assert again.snapshot()["servers"][0]["has_token"]
            assert again._token(sid) == token
        finally:
            again.close()
    finally:
        server.shutdown()
        server.server_close()


def test_token_not_reused_after_origin_change(hub):
    hub.save({
        "name": "remote",
        "transport": "http",
        "url": "https://one.example.com/mcp",
        "token": "secret-token-value-123",
        "enabled": False,
    })
    sid = hub.snapshot()["servers"][0]["id"]
    assert hub._token(sid) == "secret-token-value-123"
    hub.save({"id": sid, "name": "remote", "transport": "http", "url": "https://two.example.com/mcp", "enabled": False})
    assert hub._token(sid) == ""
    assert hub.snapshot()["servers"][0]["has_token"] is False
    hub.save({"id": sid, "name": "remote", "transport": "http", "url": "https://one.example.com/mcp", "enabled": False})
    assert hub._token(sid) == "secret-token-value-123"


def test_rejects_plain_http_remote_and_token_in_url(hub):
    with pytest.raises(Exception, match="https"):
        hub.save({"name": "bad", "transport": "http", "url": "http://mcp.example.com/mcp", "enabled": False})
    with pytest.raises(Exception, match="Токен"):
        hub.save({
            "name": "bad",
            "transport": "http",
            "url": "https://mcp.example.com/mcp?token=secret-token-value-123",
            "token": "secret-token-value-123",
            "enabled": False,
        })


def test_disabled_server_is_not_started(hub):
    args = [str(FAKE)]
    hub.save({"name": "idle", "transport": "stdio", "command": sys.executable, "args": args, "enabled": False})
    hub.ensure("offline", lambda *_: True)
    server = hub.snapshot()["servers"][0]
    assert not server["enabled"] and not server["connected"]
    assert hub.specs() == []


class _LengthServer:
    """Stdio-сервер со старым кадром Content-Length."""

    def __init__(self):
        self.proc = None

    def script(self, path: Path) -> Path:
        path.write_text(
            "import json,sys\n"
            "def send(msg):\n"
            "    raw=json.dumps(msg).encode(); sys.stdout.buffer.write(b'Content-Length: '+str(len(raw)).encode()+b'\\r\\n\\r\\n'+raw); sys.stdout.buffer.flush()\n"
            "for line in sys.stdin:\n"
            "    line=line.strip()\n"
            "    if not line: continue\n"
            "    msg=json.loads(line)\n"
            "    m,i=msg.get('method'),msg.get('id')\n"
            "    if m=='initialize': send({'jsonrpc':'2.0','id':i,'result':{'protocolVersion':'2025-03-26','capabilities':{'tools':{}},'serverInfo':{'name':'len','version':'0'}}})\n"
            "    elif m=='notifications/initialized': continue\n"
            "    elif m=='tools/list': send({'jsonrpc':'2.0','id':i,'result':{'tools':[{'name':'echo','description':'Return text','inputSchema':{'type':'object','properties':{'text':{'type':'string'}}},'annotations':{'readOnlyHint':True}}]}})\n"
            "    elif m=='tools/call': send({'jsonrpc':'2.0','id':i,'result':{'content':[{'type':'text','text':str((msg.get('params') or {}).get('arguments',{}).get('text') or '')}]}})\n",
            encoding="utf-8",
        )
        return path


def test_stdio_content_length_framing(hub, tmp_path):
    script = _LengthServer().script(tmp_path / "len_server.py")
    snap = hub.save({"name": "framed", "transport": "stdio", "command": sys.executable, "args": [str(script)], "enabled": True})
    sid = snap["servers"][0]["id"]
    hub.ensure("offline", lambda *_: True)
    assert hub.snapshot()["servers"][0]["connected"]
    runtime = _runtime(hub, lambda *_: True, "offline")
    result = runtime.call(tool_key(sid, "echo"), {"text": "frame"})
    assert result["ok"] and result["text"] == "frame"
