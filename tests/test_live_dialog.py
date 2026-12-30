import importlib.util
import json
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from types import SimpleNamespace

import numpy as np
import pytest

from jarvis_local import bridge, chat_context, duplex, llm, llm_stream
from jarvis_local import session as session_mod
from jarvis_local.llm import OpenJarvisClient


@pytest.mark.parametrize("text", ["Угу.", "Ага", "Да.", "Да-да.", "Ну да.", "М-м-м.", "Ага, понятно.", "Хорошо, продолжай."])
def test_backchannel_keeps_answer(text):
    assert duplex.classify(text) == "backchannel"
    assert not duplex.takes_floor_early(text)


@pytest.mark.parametrize("text,kind", [
    ("Стой!", "hold"), ("Подожди секунду.", "hold"), ("Стоп.", "stop"), ("Нет.", "take"),
    ("А почему?", "take"), ("Да, а что насчёт зимы?", "take"), ("Подожди, уточню: только про зиму.", "take"),
])
def test_floor_taking(text, kind):
    assert duplex.classify(text) == kind


def test_quick_backchannel():
    assert duplex.quick_backchannel("угу", False, 400)
    assert not duplex.quick_backchannel("угу", True, 400)
    assert not duplex.quick_backchannel("да но", False, 400)
    assert not duplex.quick_backchannel("нет", False, 400)


def test_strict_mode_and_echo_text():
    assert duplex.classify("А теперь добавь, что я еду с собакой.", strict=True) == "take"
    assert duplex.classify("Мама купила хлеб и молоко.", strict=True) == "ignore"
    said = "Сегодня хорошая погода, и мы пойдём гулять в парк."
    assert duplex.classify("хорошая погода и мы пойдём гулять", said) == "echo"
    assert duplex.classify("Продолжение следует...") == "noise"


def frames(levels):
    return [np.full(duplex.FRAME, v, dtype="float32") for v in levels]


def run(listener, mic, ref=None):
    ref = ref or [0.0] * len(mic)
    return [e for m, r in zip(frames(mic), frames(ref)) for e in listener.feed(m, r)]


def fake_listener():
    return duplex.Listener(lambda f: 0.95 if duplex.rms(f) > 0.002 else 0.0)


def envelope(n=150):
    return [0.05 + 0.15 * ((i // 4) % 3) / 2 for i in range(n)]


def test_echo_does_not_trigger():
    ref = envelope()
    mic = [0.0] * 8 + [v * 0.02 for v in ref[:-8]]
    assert run(fake_listener(), mic, ref) == []


def test_voice_over_playback_triggers_and_ends():
    ref = envelope()
    mic = [v * 0.02 for v in ref]
    mic[60:90] = [0.1] * 30
    events = run(fake_listener(), mic, ref)
    assert [e["event"] for e in events] == ["onset", "end"]
    assert events[0]["playing"]


def test_voice_in_headphones_is_not_taken_for_echo():
    ref = [0.1] * 50 + [0.0] * 10 + [0.1] * 8 + [0.0] * 40
    mic = [0.0] * 60 + [0.1] * 8 + [0.0] * 40
    listener = fake_listener()
    assert run(listener, mic, ref)[0]["event"] == "onset"
    assert listener.echo.coupling < 0.1


def test_threshold_is_higher_while_playing():
    quiet = [0.002] * 20
    assert run(fake_listener(), quiet)[0]["event"] == "onset"
    assert run(fake_listener(), quiet, envelope(20)) == []


def serve(chunks, hold=None):
    class H(BaseHTTPRequestHandler):
        def log_message(self, *a):
            pass

        def do_POST(self):
            self.rfile.read(int(self.headers["Content-Length"]))
            self.send_response(200)
            self.end_headers()
            for c in chunks:
                self.wfile.write(f"data: {json.dumps({'choices': [{'delta': c}]})}\n\n".encode())
                self.wfile.flush()
            if hold:
                hold.wait(10)
            else:
                self.wfile.write(b"data: [DONE]\n\n")

    server = ThreadingHTTPServer(("127.0.0.1", 0), H)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def test_stream_merges_tool_calls(monkeypatch):
    server = serve([
        {"tool_calls": [{"index": 0, "id": "a", "function": {"name": "fs_list", "arguments": '{"pa'}}]},
        {"tool_calls": [{"index": 0, "function": {"arguments": 'th": "C"}'}}]},
    ])
    monkeypatch.setattr(llm_stream, "PORT", server.server_port)
    msg = llm_stream.stream_chat({}, threading.Event())
    server.shutdown()
    assert msg["tool_calls"][0]["function"] == {"name": "fs_list", "arguments": '{"path": "C"}'}


def test_stream_cancel_is_immediate(monkeypatch):
    hold, cancel = threading.Event(), threading.Event()
    server = serve([{"content": "Первая фраза."}], hold)
    monkeypatch.setattr(llm_stream, "PORT", server.server_port)
    started = time.monotonic()
    msg = llm_stream.stream_chat({}, cancel, lambda _: cancel.set())
    hold.set()
    server.shutdown()
    assert msg == {"content": "Первая фраза.", "cancelled": True}
    assert time.monotonic() - started < 3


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
    return c


def test_cancel_keeps_steps_and_partial(client, monkeypatch):
    cancel = threading.Event()
    call = {"id": "1", "type": "function", "function": {"name": "fs_list", "arguments": '{"path": "C:/docs"}'}}
    replies = [{"content": "", "tool_calls": [call]}]
    sent = []

    def stream(payload, event, on_text=None):
        sent.append(json.loads(json.dumps(payload)))
        if replies:
            return replies.pop(0)
        event.set()
        return {"content": "В папке лежит отчёт. Ещё там", "cancelled": True}

    monkeypatch.setattr(llm_stream, "stream_chat", stream)
    runtime = SimpleNamespace(call=lambda n, a: {"ok": True, "files": ["report.txt"]})
    assert client.ask_with_tools("что лежит в документах?", None, runtime, cancel_event=cancel) == ""
    client.cut_last("В папке лежит отчёт.")
    last = client.dialog()[-1]
    assert last == {"role": "assistant", "content": "В папке лежит отчёт.", "interrupted": True}
    current = client._compose("а только таблицы?", None)[2]
    assert "что лежит в документах?" in current and "report.txt" in current and current.endswith("а только таблицы?")


def test_bridge_interrupts_and_follows_up(client, monkeypatch):
    state = bridge.BridgeState.__new__(bridge.BridgeState)
    state.clients, state.lock, state.busy = [], threading.Lock(), threading.Lock()
    state.chat_id, state.chats, state.next_chat, state.turn = "", {}, "", threading.local()
    state.generation, state.turn_lock, state.active_cancel = 0, threading.Lock(), None
    state.last_turn, state.cuts = None, {}
    state.pending, state.confirm_lock = {}, threading.Lock()
    started, seen = threading.Event(), []

    def handle(text, source, audio):
        cancel = state.session._turn_local.cancel
        if text == "первый":
            started.set()
            assert cancel.wait(5)
            client._remember(text, "начало и продолжение", interrupted=True)
        else:
            seen.append((client.followup, client.dialog()[-1]["content"]))
            client._remember(text, "готово")

    state.session = SimpleNamespace(client=client, _turn_local=threading.local(), state="", handle_utterance=handle,
                                    interrupt_reply=lambda: None)
    monkeypatch.setattr(bridge, "STATE", state)
    handler = bridge.Handler.__new__(bridge.Handler)
    handler._send = lambda *a: None
    events = state.subscribe()
    handler._utterance({"text": "первый", "turn": "t1"})
    assert started.wait(5)
    handler._utterance({"text": "второй", "turn": "t2", "interrupt": True, "cut_turn": "t1", "spoken": "начало"})
    assert [events.get(timeout=5)["turn"] for _ in range(2)] == ["t1", "t2"]
    assert seen == [(True, "начало")]


def test_speech_survives_failed_sentence(monkeypatch):
    s = session_mod.JarvisSession.__new__(session_mod.JarvisSession)
    s.speak_enabled, s.private_mode, s.tts_interrupt, s.input_level = True, False, threading.Event(), 0.0
    s.emit = lambda e, p: None
    played = []

    def synth(text):
        if "Вторая" in text:
            raise ValueError("bad")
        return text

    s.tts = SimpleNamespace(available=lambda: True, synthesize_wav_bytes=synth)
    monkeypatch.setattr(session_mod, "play_wav_bytes", lambda wav, **k: played.append(wav))
    s.speak("Первая фраза ответа. Вторая фраза ответа. Третья фраза ответа.")
    assert len(played) == 2 and "Третья" in played[1]


def test_speech_text_normalizes_numbers():
    path = Path(__file__).resolve().parents[1] / "gui" / "scripts" / "speech_text.py"
    spec = importlib.util.spec_from_file_location("speech_text", path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    out = mod.normalize("Python 3.12 вышел в 2023 году")
    assert not any(c.isdigit() or "a" <= c.lower() <= "z" for c in out)
