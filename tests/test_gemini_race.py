import json
import logging
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import pytest

from jarvis_local import cloud_models, gemini_race, openai_client
from jarvis_local.gemini_race import FAST, SPARE, GeminiRace
from jarvis_local.openai_client import ApiError, OpenAIClient

HEAVY = "gemini-4-hydrogen"
ASK = {"messages": [{"role": "user", "content": "привет"}]}
BUSY = (503, "This model is currently experiencing high demand.")


class Server:
    """Поддельный Gemini: у каждой модели своя очередь ответов."""

    def __init__(self):
        self.replies, self.seen = {}, []
        srv = self

        class H(BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def do_POST(self):
                body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                srv.seen.append(body)
                line = srv.replies.get(body["model"]) or []
                r = line.pop(0) if line else f"ответ {body['model']}"
                try:
                    if isinstance(r, float):
                        time.sleep(r)
                        r = f"ответ {body['model']}"
                    if isinstance(r, tuple):
                        self.send_response(r[0])
                        self.end_headers()
                        self.wfile.write(json.dumps([{"error": {"code": r[0], "message": r[1]}}]).encode())
                        return
                    if isinstance(r, dict) and "bare" in r:
                        self.send_response(200)
                        self.send_header("Content-Type", "text/event-stream")
                        self.end_headers()
                        self.wfile.write(json.dumps(r["bare"], indent=1).encode())
                        return
                    delta = {"content": r} if isinstance(r, str) else r
                    self.send_response(200)
                    self.send_header("Content-Type", "text/event-stream")
                    self.end_headers()
                    self.wfile.write(f"data: {json.dumps({'choices': [{'delta': delta, 'finish_reason': 'stop'}]})}\n\ndata: [DONE]\n\n".encode())
                except OSError:
                    pass

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), H)
        self.server.daemon_threads = True
        self.url = f"http://127.0.0.1:{self.server.server_port}/v1"
        threading.Thread(target=self.server.serve_forever, args=(0.02,), daemon=True).start()

    def models(self):
        return [b["model"] for b in self.seen]


@pytest.fixture
def srv(monkeypatch):
    monkeypatch.setattr(gemini_race, "_RESTING", {})
    monkeypatch.setattr(gemini_race, "_STRIKES", {})
    monkeypatch.setattr(gemini_race, "log", logging.getLogger("test-race"))
    monkeypatch.setattr(openai_client, "NO_MINIMAL", set())
    monkeypatch.setattr(gemini_race, "HEDGE_LITE", 0.3)
    monkeypatch.setattr(gemini_race, "HEDGE_HEAVY", 0.4)
    monkeypatch.setattr(gemini_race, "DEADLINE", 2.0)
    monkeypatch.setattr(gemini_race, "PAUSE", 0.01)
    s = Server()
    yield s
    s.server.shutdown()


def client(srv, model):
    return OpenAIClient(srv.url, model, "zz-0000", flavor="gemini")


def test_effort_per_model(srv):
    assert client(srv, FAST).prepare(ASK)["reasoning_effort"] == "minimal"
    assert client(srv, HEAVY).prepare(ASK)["reasoning_effort"] == "low"
    assert client(srv, "gemini-3.8-flash").prepare(ASK)["reasoning_effort"] == "low"


def test_unsupported_minimal_becomes_low(srv):
    srv.replies[FAST] = [(400, "Thinking level MINIMAL is not supported for this model.")]
    c = client(srv, FAST)
    c.stream(ASK)
    assert [b["reasoning_effort"] for b in srv.seen] == ["minimal", "low"]
    assert client(srv, FAST).prepare(ASK)["reasoning_effort"] == "low"


def test_fast_answer_needs_one_request(srv):
    shown = []
    assert GeminiRace(client(srv, FAST)).stream(ASK, None, shown.append)["content"] == f"ответ {FAST}"
    assert srv.models() == [FAST] and shown == [f"ответ {FAST}"]


def test_overload_retried_then_backup(srv):
    srv.replies[FAST] = [BUSY]
    race = GeminiRace(client(srv, FAST))
    race.stream(ASK)
    assert srv.models() == [FAST, FAST]
    srv.replies[FAST] = [BUSY, BUSY]
    assert race.stream(ASK)["content"] == f"ответ {SPARE}"
    race.stream(ASK)
    assert srv.models()[-1] == SPARE


def test_silent_model_is_overtaken_and_rests(srv):
    srv.replies[HEAVY] = [1.5]
    told = []
    start = time.monotonic()
    assert GeminiRace(client(srv, HEAVY), told.append).stream(ASK)["content"] == f"ответ {FAST}"
    assert time.monotonic() - start < 1.4 and told == [FAST]
    GeminiRace(client(srv, HEAVY)).stream(ASK)
    assert srv.models() == [HEAVY, FAST, FAST]
    gemini_race._RESTING[HEAVY] = 0
    assert gemini_race.rest(HEAVY)
    assert gemini_race._RESTING[HEAVY] - time.monotonic() > gemini_race.COOLDOWN
    gemini_race.forgive(HEAVY)
    assert GeminiRace(client(srv, HEAVY)).stream(ASK)["content"] == f"ответ {HEAVY}"


def test_all_silent_gives_up(srv):
    srv.replies[FAST] = [3.0, 3.0]
    srv.replies[SPARE] = [3.0]
    start = time.monotonic()
    with pytest.raises(ApiError) as err:
        GeminiRace(client(srv, FAST)).stream(ASK)
    assert err.value.kind == "network" and time.monotonic() - start < 2.9


def test_errors(srv):
    srv.replies[FAST] = [(400, "API key not valid")]
    with pytest.raises(ApiError) as err:
        GeminiRace(client(srv, FAST)).stream(ASK)
    assert err.value.kind == "auth" and srv.models() == [FAST]
    srv.replies[FAST] = [(429, "quota exceeded")]
    srv.replies[SPARE] = [(404, "model not found")]
    with pytest.raises(ApiError) as err:
        GeminiRace(client(srv, FAST)).stream(ASK)
    assert err.value.kind == "limit"


def test_overload_inside_stream(srv):
    srv.replies[FAST] = [{"bare": {"error": {"code": 503, "message": "busy"}}},
                         {"bare": {"error": {"message": "The model is overloaded."}}}]
    assert GeminiRace(client(srv, FAST)).stream(ASK)["content"] == f"ответ {SPARE}"


def test_cancel(srv):
    srv.replies[FAST] = [1.5, 1.5]
    stop = threading.Event()
    threading.Timer(0.1, stop.set).start()
    assert GeminiRace(client(srv, FAST)).stream(ASK, stop)["cancelled"]


def test_foreign_signature_replaced(srv):
    call = {"id": "c1", "type": "function", "function": {"name": "fs_list", "arguments": "{}"},
            "extra_content": {"google": {"thought_signature": "own"}}}
    srv.replies[HEAVY] = [{"tool_calls": [call]}, BUSY]
    race = GeminiRace(client(srv, HEAVY))
    msg = race.stream(ASK)
    race.stream({"messages": [*ASK["messages"], {"role": "assistant", **msg}, {"role": "tool", "tool_call_id": "c1", "content": "{}"}]})
    sigs = [b["messages"][1]["tool_calls"][0]["extra_content"]["google"]["thought_signature"] for b in srv.seen[1:]]
    assert sigs == ["own", "skip_thought_signature_validator"]


def test_route_uses_race_only_for_gemini(tmp_path, monkeypatch):
    store = cloud_models.ModelStore(tmp_path / "cfg.json", tmp_path / "vault")
    assert store.connections["gemini"]["model"] == FAST
    for cid in ("gemini", "groq"):
        store.save({"id": cid, "key": "mock-key-for-race-0001"})
    kw = dict(private=False, offline=False, confirm=None, notify=lambda n: None, local_ok=lambda: True)
    store.select("gemini", consent=True)
    assert isinstance(store.route(**kw).client, GeminiRace)
    store.select("groq", consent=True)
    assert isinstance(store.route(**kw).client, OpenAIClient)
    cloud_models.KNOWN_SECRETS.discard("mock-key-for-race-0001")
