import json
import logging
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from types import SimpleNamespace

import httpx
import pytest

from jarvis_local import agent_tools, bridge, chat_context, cloud_models, llm, llm_stream, logutil, ui_control
from jarvis_local import session as session_mod
from jarvis_local.cloud_models import ModelStore, SetupError
from jarvis_local.openai_client import ApiError, OpenAIClient, classify

KEY = "mock-key-for-tests-0001"


def dump(x):
    return json.dumps(x, ensure_ascii=False)


class Mock:
    """Поддельный OpenAI-совместимый сервер."""

    def __init__(self):
        self.replies, self.seen, self.auth = [], [], []
        mock = self

        class H(BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def do_POST(self):
                body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                mock.seen.append(body)
                mock.auth.append(self.headers.get("Authorization"))
                r = mock.replies.pop(0) if mock.replies else "ответ из облака"
                if isinstance(r, tuple):
                    status, err = r[0], r[1]
                    self.send_response(status)
                    for k, v in (r[2] if len(r) > 2 else {}).items():
                        self.send_header(k, v)
                    self.end_headers()
                    self.wfile.write(json.dumps(err).encode())
                    return
                if isinstance(r, dict) and "raw" in r:
                    self.send_response(200)
                    self.send_header("Content-Type", "application/json")
                    self.end_headers()
                    self.wfile.write(json.dumps(r["raw"]).encode())
                    return
                delta = {"content": r} if isinstance(r, str) else r
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.end_headers()
                self.wfile.write(f"data: {json.dumps({'choices': [{'delta': delta, 'finish_reason': 'stop'}]})}\n\ndata: [DONE]\n\n".encode())

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), H)
        self.server.daemon_threads = True
        self.url = f"http://127.0.0.1:{self.server.server_port}/v1"
        threading.Thread(target=self.server.serve_forever, args=(0.02,), daemon=True).start()


@pytest.fixture
def mock():
    m = Mock()
    yield m
    m.server.shutdown()


@pytest.fixture
def store(tmp_path):
    yield ModelStore(tmp_path / "cfg.json", tmp_path / "vault")
    logutil.KNOWN_SECRETS.discard(KEY)


@pytest.fixture
def local(monkeypatch, tmp_path):
    sent = []

    def stream(payload, event, on_text=None, timeout=180):
        sent.append(json.loads(json.dumps(payload)))
        return {"content": "локальный ответ"}

    monkeypatch.setattr(llm, "LOGS_DIR", tmp_path)
    monkeypatch.setattr(llm_stream, "stream_chat", stream)
    return sent


def add(store, url, **kw):
    cid = store.save({"provider": "custom", "name": "Тест", "base_url": url, "model": "m1", "key": KEY, **kw})["id"]
    store.select(cid, consent=True)
    return cid


def make_session(store, monkeypatch, confirm=True):
    s = session_mod.JarvisSession.__new__(session_mod.JarvisSession)
    s.events, s.asked = [], []
    s.emit = lambda e, p: s.events.append((e, p))
    s.confirm = lambda t, b: s.asked.append((t, b)) or confirm
    s.speak_enabled, s.private_mode, s.bridge_mode = False, False, True
    s.reply_cancel = threading.Event()
    s.client = llm.OpenJarvisClient()
    s.client.window = chat_context.FixedWindow(8000)
    s.client.health = lambda: True
    s.client.private_turn = s._private
    s.models = store
    s.memory = SimpleNamespace(search=lambda *a, **k: [{"text": "ФАКТ-ПАМЯТИ"}], paused=False)
    s.learn = SimpleNamespace(relevant=lambda *a: [])
    s.web = SimpleNamespace(mode="auto")
    s.macros = SimpleNamespace(match=lambda t: None)
    s.gate = SimpleNamespace(allow_interactive=lambda **k: {"ok": True})
    monkeypatch.setattr(session_mod.experience, "find", lambda *a: None)
    monkeypatch.setattr(session_mod, "session_locked", lambda: False)
    from conftest import trust_window

    trust_window(s)
    return s


def notes(s):
    return [p["text"] for e, p in s.events if e == "model_note"]


def answer(s):
    return [p["text"] for e, p in s.events if e == "stream_done"][-1]


def dialog(n, size=200):
    out = []
    for i in range(n):
        out += [{"role": "user", "content": f"вопрос-{i} " + "слово " * size}, {"role": "assistant", "content": f"ответ-{i}"}]
    return out


def call(name, args, **extra):
    return {"tool_calls": [{"id": "c1", "type": "function", "function": {"name": name, "arguments": json.dumps(args)}, **extra}]}


# ---------- хранение ----------

def test_key_is_encrypted_and_never_exposed(store, tmp_path):
    snap = store.save({"id": "gemini", "key": KEY, "model": "gemini-3.8-flash"})
    assert KEY not in dump(snap)
    assert KEY not in (tmp_path / "cfg.json").read_text("utf-8")
    assert KEY.encode() not in (tmp_path / "vault" / "gemini.dpapi").read_bytes()
    again = ModelStore(tmp_path / "cfg.json", tmp_path / "vault")
    c = again.connections["gemini"]
    assert c["model"] == "gemini-3.8-flash" and again._key("gemini") == KEY
    assert KEY not in repr(again.client(c))
    record = logging.LogRecord("x", 20, "", 0, f"ошибка {KEY}", (), None)
    logutil.RedactFilter().filter(record)
    assert KEY not in record.msg
    again.delete("gemini")
    assert not (tmp_path / "vault" / "gemini.dpapi").exists() and "gemini" in again.connections


def test_key_stays_with_its_server(store, tmp_path):
    cid = add(store, "https://one.example/v1")
    store.save({"id": cid, "base_url": "https://two.example/v1"})
    assert store._key(cid) == "" and store.selected == "local"
    # Подмена адреса прямо в файле настроек тоже не выдаёт ключ.
    store.save({"id": cid, "key": KEY})
    cfg = tmp_path / "cfg.json"
    cfg.write_text(cfg.read_text("utf-8").replace("two.example", "evil.example"), "utf-8")
    assert ModelStore(cfg, tmp_path / "vault")._key(cid) == ""


@pytest.mark.parametrize("url", ["http://example.com/v1", "https://u:p@example.com", "https://example.com/v1?key=1", "ftp://x", ""])
def test_bad_urls(store, url):
    with pytest.raises(SetupError):
        store.save({"provider": "custom", "base_url": url, "model": "m"})


def test_presets_and_custom(store):
    snap = store.snapshot()
    assert [c["id"] for c in snap["connections"]] == ["gemini", "groq"]
    with pytest.raises(SetupError):
        store.select("groq", consent=True)
    store.save({"id": "groq", "key": KEY, "base_url": "https://evil.example"})
    assert store.connections["groq"]["base_url"] == "https://api.groq.com/openai/v1"
    cid = store.save({"provider": "openrouter", "base_url": "https://openrouter.ai/api/v1/chat/completions/", "model": "a/b"})["id"]
    assert store.connections[cid]["base_url"] == "https://openrouter.ai/api/v1"
    store.delete(cid)
    assert cid not in store.connections


# ---------- согласие ----------

def test_consent_once(store, mock, local, monkeypatch):
    cid = store.save({"provider": "custom", "name": "Тест", "base_url": mock.url, "model": "m1"})["id"]
    assert store.select(cid)["need_consent"] and store.selected == "local"
    store.selected = cid
    s = make_session(store, monkeypatch, confirm=False)
    s.ask_model("почему небо голубое?")
    assert not mock.seen and answer(s) == "локальный ответ"
    body = s.asked[0][1]
    assert all(w in body for w in ("текст запроса", "история", "результаты инструментов"))
    s.confirm = lambda t, b: s.asked.append((t, b)) or True
    s.ask_model("почему небо голубое?")
    s.ask_model("а закат?")
    assert len(s.asked) == 2 and len(mock.seen) == 2


# ---------- переключение и окно ----------

def test_switch_keeps_history_and_trims(store, mock, local, monkeypatch):
    s = make_session(store, monkeypatch)
    s.client.load_history(dialog(40))
    big = add(store, mock.url, context=100000)
    small = add(store, mock.url, context=8000, model="m2")
    store.select(big)
    s.ask_model("расскажи про космос")
    store.select(small)
    s.ask_model("а подробнее?")
    store.select("local")
    s.ask_model("и что дальше?")
    first, second = mock.seen
    assert mock.auth[0] == f"Bearer {KEY}" and "cache_prompt" not in first
    assert "ответ-0\"" in dump(first) and "ответ-0\"" not in dump(second)
    assert "расскажи про космос" in dump(second)
    assert chat_context.cost(second["messages"]) < 8000
    assert "а подробнее?" in dump(local[0])
    assert len(s.client.dialog()) == 86


def test_context_error_shrinks_once(store, mock, local, monkeypatch):
    add(store, mock.url, context=40000)
    s = make_session(store, monkeypatch)
    s.client.load_history(dialog(60))
    mock.replies = [(400, {"error": {"message": "maximum context length exceeded"}})]
    s.ask_model("расскажи про космос")
    assert len(mock.seen[1]["messages"]) < len(mock.seen[0]["messages"]) and not local


# ---------- инструменты ----------

def test_tools_roundtrip(store, mock, local, monkeypatch, tmp_path):
    f = tmp_path / "a.txt"
    f.write_text(f"данные файла {KEY}", "utf-8")
    add(store, mock.url)
    s = make_session(store, monkeypatch)
    mock.replies = [call("fs_read", {"path": str(f)}), "готово"]
    s.ask_model("прочитай файл")
    assert mock.seen[0]["tool_choice"] == "auto"
    tool = mock.seen[1]["messages"][-1]
    assert tool["role"] == "tool" and "данные файла" in tool["content"] and KEY not in dump(mock.seen)
    s.ask_model("что там было?")
    assert "данные файла" in dump(mock.seen[2]) and not any(m["role"] == "tool" for m in mock.seen[2]["messages"])


def test_gemini_signature_and_parallel_calls(mock):
    sig = {"google": {"thought_signature": "abc"}}
    a = call("fs_list", {}, extra_content=sig)["tool_calls"][0]
    b = {**call("fs_read", {"path": "x"})["tool_calls"][0], "id": "c2"}
    mock.replies = [{"tool_calls": [a, b]}]
    c = OpenAIClient(mock.url, "gemini-x", KEY, flavor="gemini")
    msg = c.stream({"messages": [], "tools": agent_tools.TOOL_SPECS})
    assert len(msg["tool_calls"]) == 2
    wl = next(t for t in mock.seen[0]["tools"] if t["function"]["name"] == "window_list")
    assert "parameters" not in wl["function"]
    body = c.prepare({"messages": [{"role": "assistant", "content": "", "tool_calls": msg["tool_calls"]}]})
    assert body["messages"][0]["tool_calls"][0]["extra_content"] == sig
    assert "extra_content" not in llm.plain_calls([{"tool_calls": msg["tool_calls"]}])[0]["tool_calls"][0]


def test_text_only_model(store, mock, local, monkeypatch):
    add(store, mock.url, tools=False)
    s = make_session(store, monkeypatch)
    mock.replies = ["не могу"]
    s.ask_model("удали файл отчёта")
    assert "tools" not in mock.seen[0] and "run_code" not in mock.seen[0]["messages"][0]["content"]
    assert answer(s) == "не могу"


def test_unsupported_tools_detected(store, mock, local, monkeypatch):
    add(store, mock.url)
    s = make_session(store, monkeypatch)
    mock.replies = [(400, {"error": "m1 does not support tools"}), "просто текст"]
    s.ask_model("расскажи про космос")
    assert "tools" not in mock.seen[1] and answer(s) == "просто текст" and "только текстом" in notes(s)[0]


def test_optional_param_dropped_and_json_reply(mock):
    mock.replies = [(400, {"error": {"message": "Unsupported parameter: max_tokens. Use max_completion_tokens"}}),
                    {"raw": {"choices": [{"message": {"content": "<think>хм</think>да"}}]}}]
    assert OpenAIClient(mock.url, "m").complete({"messages": []})["content"] == "да"
    assert "max_completion_tokens" in mock.seen[1]


# ---------- запасной путь ----------

@pytest.mark.parametrize("reply,why", [
    ((401, {"error": {"message": f"bad {KEY}"}}), "ключ не принят"),
    ((400, [{"error": {"message": "API key not valid. Please pass a valid API key."}}]), "ключ не принят"),
    ((429, {"error": {"message": "Rate limit reached"}}), "лимит"),
    ((503, {"error": "overloaded"}), "сбой"),
    ("", "пустой"),
])
def test_fallback(store, mock, local, monkeypatch, reply, why):
    add(store, mock.url)
    s = make_session(store, monkeypatch)
    mock.replies = [reply]
    s.ask_model("расскажи про космос")
    assert answer(s) == "локальный ответ" and why in notes(s)[0] and "локальная модель" in notes(s)[0]
    assert KEY not in dump(s.events) and store.selected != "local"


def test_no_network_falls_back(store, local, monkeypatch):
    add(store, "http://127.0.0.1:9/v1", tools=False)
    s = make_session(store, monkeypatch)
    s.ask_model("расскажи про космос")
    assert answer(s) == "локальный ответ" and "нет связи" in notes(s)[0]


def test_short_rate_limit_is_retried(mock):
    mock.replies = [(429, {"error": "slow down"}, {"retry-after": "0"}), "ок"]
    assert OpenAIClient(mock.url, "m").complete({"messages": []})["content"] == "ок"


def test_fallback_mid_loop_keeps_steps(store, mock, local, monkeypatch, tmp_path):
    add(store, mock.url, context=100000)
    s = make_session(store, monkeypatch)
    s.client.load_history(dialog(40))
    mock.replies = [call("fs_list", {"path": str(tmp_path)}), (429, {"error": "quota"})]
    s.ask_model("что лежит в папке?")
    sent = local[0]["messages"]
    assert sent[0]["content"].startswith(llm.SYSTEM_PROMPT)
    assert sent[-1]["role"] == "tool" and sent[-3]["content"].endswith("что лежит в папке?")
    assert chat_context.cost(sent) < 8000 and answer(s) == "локальный ответ"


def test_both_down(store, mock, local, monkeypatch):
    add(store, mock.url)
    s = make_session(store, monkeypatch)
    s.client.health = lambda: False
    mock.replies = [(401, {"error": "no"})]
    s.ask_model("расскажи про космос")
    assert any("тоже недоступна" in p.get("text", "") for e, p in s.events if e == "chat")


def test_offline_mode(store, local, monkeypatch):
    add(store, "https://example.invalid/v1")
    s = make_session(store, monkeypatch)
    s.web.mode = "offline"
    s.ask_model("расскажи про космос")
    assert answer(s) == "локальный ответ" and "Сеть выключена" in notes(s)[0]


# ---------- защита ----------

def test_private_mode_sends_only_current_turn(store, mock, local, monkeypatch):
    add(store, mock.url)
    s = make_session(store, monkeypatch)
    s.client.load_history([{"role": "user", "content": "СТАРОЕ"}, {"role": "assistant", "content": "x", "interrupted": True}])
    s.private_mode = True
    s.ask_model("ЛИЧНОЕ")
    sent = dump(mock.seen[0])
    assert "ЛИЧНОЕ" in sent and "СТАРОЕ" not in sent and "ФАКТ-ПАМЯТИ" not in sent
    assert len(mock.seen[0]["messages"]) == 2
    s.private_mode = False
    s.client.load_history(s.client.dialog())
    s.ask_model("обычный вопрос")
    sent = dump(mock.seen[1])
    assert "СТАРОЕ" in sent and "ЛИЧНОЕ" not in sent


def test_confirmations_and_guards_apply(store, mock, local, monkeypatch, tmp_path):
    f = tmp_path / "a.txt"
    f.write_text("x")
    script = tmp_path / "run.bat"
    script.write_text("echo hi")
    add(store, mock.url)
    s = make_session(store, monkeypatch, confirm=False)
    mock.replies = [call("fs_delete", {"path": str(f)}), call("app_launch", {"name": str(script)}), "не стал"]
    s.ask_model("удали файл")
    assert f.exists() and [t for t, _ in s.asked] == ["Удаление", "Запуск файла"]
    rt = agent_tools.ToolRuntime(s.web, lambda *a: False)
    assert rt._guard_read(agent_tools.SECURE_DIR / "cloud" / "x")
    rt.cloud_turn = True
    assert rt._guard_read(agent_tools.ROOT / "runtime" / "chats") and rt._guard_read(tmp_path / ".env")


def test_owner_gate_and_key_in_chat(store, mock, local, monkeypatch):
    add(store, mock.url)
    s = make_session(store, monkeypatch)
    s.handle_utterance(f"вот ключ {KEY}", source="text")
    assert not mock.seen and not s.client.dialog() and KEY not in dump(s.events)
    s.gate.allow_interactive = lambda **k: {"ok": False, "state": "Заблокировано"}
    s.handle_utterance("расскажи про космос", source="text")
    assert not mock.seen


def test_background_thread_stays_local(store, mock, local):
    add(store, mock.url)
    c = llm.OpenJarvisClient()
    c.route = store.route(private=False, offline=False, confirm=None, notify=print, local_ok=lambda: True)
    seen = []
    t = threading.Thread(target=lambda: seen.append(c.cloud))
    t.start()
    t.join()
    assert c.cloud and seen == [None]


def test_helper_uses_route(mock, local):
    route = SimpleNamespace(helper=lambda m, c=None: "из облака")
    ui_control._ROUTE.value = route
    try:
        assert ui_control._ask([]) == "из облака"
    finally:
        ui_control._ROUTE.value = None
    assert ui_control._ask([]) == "локальный ответ"


def test_classify():
    assert classify(404, "No endpoints found that support tool use").kind == "no_tools"
    assert classify(404, "The model `x` does not exist").kind == "model"
    assert classify(400, "Failed to call a function tool_use_failed").kind == "bad_call"
    assert isinstance(classify(418, ""), ApiError)


def test_bridge_api(store, monkeypatch):
    access = SimpleNamespace(locked_session=False, owner_sid_ok=lambda: True)
    state = SimpleNamespace(session=SimpleNamespace(models=store, gate=SimpleNamespace(access=access)))
    monkeypatch.setattr(bridge, "STATE", state)
    monkeypatch.setattr(bridge, "session_locked", lambda: False)
    monkeypatch.setattr(bridge.peer, "is_owner_client", lambda *a: True)
    srv = ThreadingHTTPServer(("127.0.0.1", 0), bridge.Handler)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    url = f"http://127.0.0.1:{srv.server_port}/v1/models"
    try:
        r = httpx.post(url, json={"op": "save", "id": "groq", "key": KEY})
        assert r.json()["ok"] and KEY not in r.text and KEY not in httpx.get(url).text
        assert httpx.post(url, json={"op": "select", "id": "groq"}).json()["need_consent"]
        assert httpx.post(url, json={"op": "delete", "id": "groq"}, headers={"Origin": "https://evil.example"}).status_code == 403
        assert httpx.get(url, headers={"Host": "evil.example"}).status_code == 403
        assert httpx.post(url, content=b"{}", headers={"Content-Type": "text/plain"}).status_code == 403
        access.locked_session = True
        assert not httpx.post(url, json={"op": "delete", "id": "groq"}).json()["ok"]
    finally:
        srv.shutdown()
