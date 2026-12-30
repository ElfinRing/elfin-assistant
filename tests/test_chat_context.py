import json
import threading
from types import SimpleNamespace

import pytest

from jarvis_local import chat_context, llm
from jarvis_local import session as session_mod
from jarvis_local.bridge import BridgeState
from jarvis_local.llm import OpenJarvisClient
from jarvis_local.safety import Intent


class FakeWindow(chat_context.Window):
    def __init__(self, n_ctx=8192):
        super().__init__()
        self.size = n_ctx

    def n_ctx(self):
        return self.size

    def count(self, text):
        return None

    def fixed(self, system, tools):
        return 1700 if tools else 450


class Reply:
    def __init__(self, message):
        self.message = message

    def raise_for_status(self):
        pass

    def json(self):
        return {"choices": [{"message": self.message}]}


@pytest.fixture
def model(monkeypatch, tmp_path):
    box = SimpleNamespace(sent=[], replies=[])

    def post(_url, json, timeout):
        box.sent.append(__import__("copy").deepcopy(json))
        return Reply(box.replies.pop(0) if box.replies else {"content": "ответ"})

    monkeypatch.setattr(llm, "LOGS_DIR", tmp_path)
    monkeypatch.setattr(llm.httpx, "post", post)
    return box


def client(n_ctx=8192):
    c = OpenJarvisClient()
    c.window = FakeWindow(n_ctx)
    return c


def dialog(n, tag="q", filler=""):
    out = []
    for i in range(n):
        out += [{"role": "user", "content": f"{tag}{i} {filler}"}, {"role": "assistant", "content": f"a{i} {filler}"}]
    return out


def dump(messages):
    return json.dumps(messages, ensure_ascii=False)


def test_more_than_16_messages_reach_model(model):
    c = client()
    c.load_history([{"role": "user", "content": "Мой велосипед называется Ветер"}, {"role": "assistant", "content": "Ясно"}] + dialog(20))
    c.ask("дальше")
    assert len(c.dialog()) == 44
    assert "Ветер" in model.sent[0]["messages"][1]["content"]


def long_dialog():
    filler = "обсуждаем погоду и планы на неделю " * 8
    return [{"role": "user", "content": "Мой велосипед называется Ветер"}, {"role": "assistant", "content": "Отличное имя."}] + dialog(80, filler=filler)


@pytest.mark.parametrize("n_ctx", [8192, 16384])
def test_early_fact_beyond_window_is_recalled(model, n_ctx):
    c = client(n_ctx)
    c.load_history(long_dialog())
    c.ask_with_tools("Как называется мой велосипед?", None, None)
    messages = model.sent[0]["messages"]
    assert [m["role"] for m in messages].count("system") == 1
    assert messages[0]["content"] == c._prompt()
    assert messages[1]["role"] == "user"
    current = messages[-1]["content"]
    assert current.startswith(chat_context.DATA_OPEN) and "Ветер" in current
    assert current.endswith("Как называется мой велосипед?")
    assert chat_context.cost(messages[1:]) + 1700 + 900 <= n_ctx
    assert len(c.dialog()) == 164
    assert c.dialog()[-2] == {"role": "user", "content": "Как называется мой велосипед?"}
    assert chat_context.DATA_OPEN not in dump(c.dialog())


def test_attached_data_never_reaches_history(model, monkeypatch):
    c = client()
    c.load_history(long_dialog())
    seen = []
    c.on_history = lambda: seen.append(dump(c.dialog()))
    c.ask("Как называется мой велосипед?", ["факт из памяти"])
    assert "факт из памяти" in model.sent[-1]["messages"][-1]["content"]
    assert "факт из памяти" not in model.sent[-1]["messages"][0]["content"]
    c.ask("Что на экране?", None, image_b64="AAAA")
    assert chat_context.DATA_OPEN in model.sent[-1]["messages"][-1]["content"][0]["text"]

    class Stream:
        def __enter__(self):
            return self

        def __exit__(self, *a):
            pass

        def raise_for_status(self):
            pass

        def iter_lines(self):
            return iter(['data: {"choices": [{"delta": {"content": "ок"}}]}', "data: [DONE]"])

    monkeypatch.setattr(llm.httpx, "stream", lambda *a, **k: Stream())
    c.ask_stream("Где велосипед?")
    assert [m["content"] for m in c.dialog()[-6::2]] == ["Как называется мой велосипед?", "Что на экране?", "Где велосипед?"]
    assert len(seen) == 3 and not any(chat_context.DATA_OPEN in s for s in seen)


def test_window_moves_in_steps():
    costs = [300] * 200
    starts = [chat_context.window_start(costs[:n], 8000) for n in range(1, 200)]
    moves = [n for n in range(1, len(starts)) if starts[n] != starts[n - 1]]
    assert moves and all(b - a >= 5 for a, b in zip(moves, moves[1:]))
    assert starts == sorted(starts)
    for n, s in enumerate(starts, 1):
        assert sum(costs[s:n]) <= 8000 * (chat_context.WINDOW_HIGH if s else 1)
    assert chat_context.window_start([100, 9000], 8000) == 2


def test_prompt_prefix_survives_next_turns(model):
    c = client(14336)
    c.load_history(long_dialog())
    prefixes = []
    for q in ["Как называется мой велосипед?", "Расскажи подробнее про погоду на этой неделе, пожалуйста", "привет"]:
        c.ask_with_tools(q, None, None)
        prefixes.append(model.sent[-1]["messages"][:-1])
    for a, b in zip(prefixes, prefixes[1:]):
        assert b[: len(a)] == a


def test_bigger_window_keeps_more():
    sizes = []
    for n_ctx in (8192, 16384):
        c = client(n_ctx)
        c.load_history(long_dialog())
        sizes.append(len(c._compose("вопрос", None)[0]))
    assert sizes[1] > sizes[0]


def test_n_ctx_from_props(monkeypatch):
    reply = SimpleNamespace(json=lambda: {"default_generation_settings": {"n_ctx": 16384}})
    monkeypatch.setattr(chat_context.httpx, "get", lambda *a, **k: reply)
    assert chat_context.Window().n_ctx() == 16384


def test_tool_calls_survive_reload(model):
    path = r"D:\Архив\report.pdf"
    call = {"id": "c1", "type": "function", "function": {"name": "download_file", "arguments": '{"url": "https://example.com/r"}'}}
    model.replies = [{"content": "", "tool_calls": [call]}, {"content": "Скачал."}]
    runtime = SimpleNamespace(call=lambda name, args: {"ok": True, "path": path, "text": "я" * 5000})
    c = client()
    c.ask_with_tools("Скачай отчёт", None, runtime)
    saved = json.loads(dump(c.dialog()))
    assert [m["role"] for m in saved] == ["user", "assistant", "tool", "assistant"]
    assert "example.com/r" in saved[1]["tool_calls"][0]["function"]["arguments"]
    assert len(json.loads(saved[2]["content"])["text"]) == 5000

    again = client()
    again.load_history(saved)
    model.replies = [{"content": "", "tool_calls": [call]}, {"content": "Открыл."}]
    again.ask_with_tools("открой его", None, runtime)
    sent = model.sent[2]["messages"]
    assert sent[2]["tool_calls"][0]["function"]["name"] == "download_file"
    assert json.loads(sent[3]["content"])["path"] == path
    kept = json.loads(sent[3]["content"])["text"]
    assert kept.startswith("я") and len(kept) < 5000

    again.ask("где файл?")
    assert "report.pdf" in dump(model.sent[-1]["messages"])
    assert not any(m["role"] == "tool" for m in model.sent[-1]["messages"])


def test_loop_makes_room_for_results():
    messages = [{"role": "system", "content": "s"}] + dialog(10, filler="слово " * 50) + [{"role": "user", "content": "q"}]
    messages.append({"role": "tool", "content": "данные " * 2000})
    fitted, start = chat_context.fit_loop(messages, 21, 2000)
    assert fitted[start]["content"] == "q" and start == 1
    assert chat_context.cost(fitted[1:]) <= 2100


def test_direct_command_is_remembered(monkeypatch):
    s = session_mod.JarvisSession.__new__(session_mod.JarvisSession)
    s.emit = lambda e, p: None
    s.speak_enabled = False
    s.client = client()
    monkeypatch.setattr(session_mod, "set_volume", lambda v: {"ok": True, "detail": f"громкость {v}"})
    intent = Intent(kind="command", action="set_volume", arguments={"percent": 30})
    s._remembered("громкость 30", "set_volume", intent.arguments, lambda: s.execute(intent))
    saved = s.client.dialog()
    assert saved[0]["content"] == "громкость 30"
    assert saved[1]["command"] == {"action": "set_volume", "arguments": {"percent": 30}}
    assert "громкость 30" in saved[1]["content"]
    assert "Готово. громкость 30" in s.client._compose("какая громкость?", None)[2]

    forget = Intent(kind="command", action="forget_dialog", arguments={})
    s._remembered("забудь диалог", "forget_dialog", {}, lambda: s.execute(forget))
    assert s.client.dialog() == []


def make_state():
    state = BridgeState.__new__(BridgeState)
    state.clients, state.lock, state.busy = [], threading.Lock(), threading.Lock()
    state.chat_id, state.chats, state.next_chat, state.turn = "", {}, "", threading.local()
    state.session = SimpleNamespace(client=OpenJarvisClient())
    state.session.client.on_history = state.emit_context
    return state


def test_bridge_keeps_chats_apart():
    state = make_state()
    events = state.subscribe()
    client = state.session.client
    first = state.offer_chat({"chat_id": "1", "history": dialog(20, "one")})
    state.run_turn(first, lambda: client._remember("x", "y"))
    event = events.get_nowait()
    assert event["chat_id"] == "1" and len(event["history"]) == 42

    state.select_chat({"chat_id": "2", "history": []})
    assert client.dialog() == []

    # Устаревший снимок не затирает контекст, который мост уже дополнил.
    state.select_chat({"chat_id": "1", "history": dialog(20, "one")})
    assert len(client.dialog()) == 42

    state.run_turn("1", lambda: state.select_chat({"chat_id": "2"}))
    assert state.chat_id == "2"
