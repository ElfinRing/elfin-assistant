import json
import re
import threading
from types import SimpleNamespace

import pytest
from PIL import Image

from jarvis_local import bridge, chat_context, i18n, llm, llm_stream, vision
from jarvis_local import session as session_mod
from jarvis_local.llm import OpenJarvisClient


class FakeWindow(chat_context.Window):
    def n_ctx(self):
        return 8192

    def count(self, text):
        return None

    def fixed(self, system, tools):
        return 1700


@pytest.fixture
def client(monkeypatch, tmp_path):
    monkeypatch.setattr(llm, "LOGS_DIR", tmp_path)
    c = OpenJarvisClient()
    c.window = FakeWindow()
    c.sent = []

    def stream(payload, event, on_text=None):
        c.sent.append(json.loads(json.dumps(payload)))
        return {"content": "ответ"}

    monkeypatch.setattr(llm_stream, "stream_chat", stream)
    return c


def ask(c, text="почему?"):
    return c.ask_with_tools(text, None, SimpleNamespace(call=lambda n, a: {"ok": True}), cancel_event=threading.Event())


def test_quote_reaches_model_and_stays_in_history(client):
    quote = {"text": "Небо голубое\nиз-за рассеяния", "role": "assistant"}
    client.quote = quote
    assert ask(client) == "ответ"
    current = client.sent[0]["messages"][-1]["content"]
    assert "> Небо голубое\n> из-за рассеяния" in current and current.endswith("почему?")
    assert client.dialog()[0] == {"role": "user", "content": "почему?", "quote": quote}
    assert client.quote is None
    client.load_history(client.dialog())
    ask(client, "дальше")
    messages = client.sent[1]["messages"]
    assert "Небо голубое" in messages[1]["content"] and messages[-1]["content"] == "дальше"


def test_quote_without_tools(client):
    client.quote = {"text": "мой план", "role": "user"}
    client.ask_cancellable("что думаешь?", cancel_event=threading.Event())
    assert "своё прежнее" in client.sent[0]["messages"][-1]["content"]


def test_clean_quote():
    assert chat_context.clean_quote({"text": "  "}) is None
    assert chat_context.clean_quote("x") is None
    q = chat_context.clean_quote({"text": "a" * 9000, "role": "system", "x": 1})
    assert set(q) == {"text", "role"} and q["role"] == "assistant" and len(q["text"]) < 3100


def test_prompts_translated(client):
    assert i18n.activate("en")
    try:
        client.images = [{"b64": "AAAA", "ocr": lambda: "hello"}]
        notes = [chat_context.quote_note({"text": "hi", "role": r}) for r in ("user", "assistant")]
        notes.append(chat_context.asked_text([{"content": "why", "quote": {"text": "hi"}}]))
        notes.append(client._attached()[1])
        told = []
        client.image_note = told.append
        assert client.check_images() == "" and len(told) == 1
        client.images = [{"b64": "AAAA", "ocr": lambda: ""}]
        told.append(client.check_images())
        client.route = SimpleNamespace(active=True, vision=False)
        told.append(client.check_images())
        client.images = [{"b64": "AAAA", "ocr": lambda: "hello"}]
        client.image_note = told.append
        client.check_images()
        client.route = None
        assert len(told) == 4
        notes += [i18n.tr(t) for t in told]
        client.window._vision = True
        notes.append(client._attached()[1])
        assert not any(re.search("[а-яА-Я]", n) for n in notes), notes
    finally:
        i18n.activate("ru")


def test_image_goes_to_vision_model_or_as_text(client, tmp_path, monkeypatch):
    path = tmp_path / "a.png"
    Image.new("RGB", (20, 10), "white").save(path)
    monkeypatch.setattr(vision, "ocr_image", lambda img: [{"text": "Итого 42"}])
    assert vision.load_attachment("a.png") is None and vision.load_attachment(str(tmp_path / "a.txt")) is None
    client.images = [vision.load_attachment(str(path))]
    ask(client, "что тут?")
    assert "Итого 42" in client.sent[0]["messages"][-1]["content"]
    client.window._vision = True
    client.images = [vision.load_attachment(str(path))]
    ask(client, "что тут?")
    assert client.sent[1]["messages"][-1]["content"][1]["image_url"]["url"].startswith("data:image/png;base64,")
    assert client.dialog()[-2] == {"role": "user", "content": "что тут?"} and not client.images


def test_no_vision_is_told_plainly(client, tmp_path, monkeypatch):
    path = tmp_path / "a.png"
    Image.new("RGB", (20, 10), "white").save(path)
    monkeypatch.setattr(vision, "ocr_image", lambda img: [])
    client.images = [vision.load_attachment(str(path))]
    assert "Зрение недоступно" in ask(client, "что тут?")
    client.images = [vision.load_attachment(str(path))]
    assert "Зрение недоступно" in client.ask_cancellable("что тут?", cancel_event=threading.Event())
    assert not client.sent and not client.images


def test_image_question_skips_commands(monkeypatch):
    monkeypatch.setattr(session_mod, "session_locked", lambda: False)
    s = session_mod.JarvisSession.__new__(session_mod.JarvisSession)
    s.gate = SimpleNamespace(allow_interactive=lambda **k: {"ok": True})
    s.append_chat = lambda *a: None
    s.client = SimpleNamespace(history=[], images=[{"b64": "AAAA"}])
    asked = []
    s.ask_model = asked.append
    s.handle_utterance("что это?")
    assert asked == ["что это?"]


def test_remember_this_takes_quote(monkeypatch):
    monkeypatch.setattr(session_mod, "session_locked", lambda: False)
    s = session_mod.JarvisSession.__new__(session_mod.JarvisSession)
    s.gate = SimpleNamespace(allow_interactive=lambda **k: {"ok": True})
    s.macros = SimpleNamespace(match=lambda t: None)
    s.append_chat = lambda *a: None
    s._find_skill = lambda t: (None, "")
    s.client = SimpleNamespace(history=[], quote={"text": "код домофона 12", "role": "user"})
    done = []
    s.execute = done.append
    s.handle_utterance("запомни это")
    s.handle_utterance("Запомни это.")
    assert [d.arguments["text"] for d in done] == ["код домофона 12"] * 2


def test_bridge_accepts_quote_only_from_window(client, monkeypatch):
    state = bridge.BridgeState.__new__(bridge.BridgeState)
    state.clients, state.lock, state.busy = [], threading.Lock(), threading.Lock()
    state.chat_id, state.chats, state.next_chat, state.turn = "", {}, "", threading.local()
    state.generation, state.turn_lock, state.active_cancel = 0, threading.Lock(), None
    state.last_turn, state.cuts = None, {}
    state.pending, state.confirm_lock = {}, threading.Lock()
    seen = []
    s = SimpleNamespace(client=client, _turn_local=threading.local(), state="", interrupt_reply=lambda: None,
                        handle_utterance=lambda text, source, audio: seen.append(client.quote))
    s.attach = lambda q, i: session_mod.JarvisSession.attach(s, q, i)
    state.session = s
    monkeypatch.setattr(bridge, "STATE", state)
    handler = bridge.Handler.__new__(bridge.Handler)
    handler._send = lambda *a: None
    events = state.subscribe()
    for caller in ("window", "external"):
        handler._utterance({"text": "да", "turn": "t", "quote": {"text": "q", "role": "user"}}, caller)
        events.get(timeout=5)
    assert seen == [{"text": "q", "role": "user"}, None] and client.quote is None
