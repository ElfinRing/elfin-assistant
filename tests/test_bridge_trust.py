import json
import os
import subprocess
import sys
import threading
from pathlib import Path
from types import SimpleNamespace

import httpx
import pytest

from jarvis_local import access, bridge, gate, native_path, peer
from jarvis_local import session as session_mod


@pytest.fixture
def owner(tmp_path, monkeypatch):
    folder = tmp_path / "owner"
    monkeypatch.setattr(access, "PROFILE_DIR", folder)
    monkeypatch.setattr(access, "PROFILE_PATH", folder / "profile.dpapi")
    monkeypatch.setattr(access, "OWNER_PATH", folder / "owner.json")
    monkeypatch.setattr(access, "_confirm_text_default", lambda: False)
    monkeypatch.setattr(session_mod, "session_locked", lambda: False)
    monkeypatch.setattr(bridge, "session_locked", lambda: False)
    return gate.RequestGate()


def make_session(g, confirm=False):
    s = session_mod.JarvisSession.__new__(session_mod.JarvisSession)
    s.events, s.asked, s.done = [], [], []
    s.emit = lambda e, p: s.events.append((e, p))
    s.confirm = lambda t, b: s.asked.append((t, b)) or confirm
    s.speak_enabled, s.private_mode, s.bridge_mode, s.state = False, False, True, ""
    s.gate = g
    s._turn_local = threading.local()
    s.client = SimpleNamespace(history=[], _remember=lambda *a, **k: None)
    s.macros = SimpleNamespace(match=lambda t: {"name": "m"})
    s.run_macro = lambda m: s.done.append(m)
    return s


def say(s, caller, source="text", text="привет"):
    s._turn_local.caller = caller
    s.handle_utterance(text, source=source)


def test_window_text_needs_no_confirmation(owner):
    s = make_session(owner)
    say(s, "window")
    assert s.done and not s.asked


def test_option_restores_confirmation(owner):
    owner.access.set_confirm_text(True)
    s = make_session(owner)
    say(s, "window")
    assert s.asked and not s.done
    (access.PROFILE_DIR / "policy.json").write_text("{", "utf-8")
    assert owner.access.confirm_text()


@pytest.mark.parametrize("caller", ["", "external"])
def test_other_callers_need_confirmation(owner, caller, monkeypatch):
    if caller:
        monkeypatch.setenv("JARVIS_DEV_UNGATED", "1")
    s = make_session(owner)
    say(s, caller)
    assert s.asked and not s.done


def test_voice_check_stays(owner, monkeypatch):
    owner.access.save_profile({"sid": owner.access.owner_sid, "embedding": [1.0], "threshold": 0.45})
    monkeypatch.setattr(owner.speaker, "verify", lambda audio, profile: {"ok": False, "reason": "reject"})
    for name in ("JARVIS_DEV_UNGATED", "JARVIS_TEST_MIC", "JARVIS_SETUP_SANDBOX"):
        monkeypatch.setenv(name, "1")
    s = make_session(owner, confirm=True)
    say(s, "window", source="voice")
    assert not s.done


def test_locked_or_foreign_account(owner, monkeypatch):
    s = make_session(owner)
    owner.access.locked_session = True
    say(s, "window")
    owner.access.locked_session = False
    monkeypatch.setattr(access, "current_sid", lambda: "S-1-5-21-1-2-3-1001")
    say(s, "window")
    assert not s.done


@pytest.fixture
def server(owner, monkeypatch):
    s = make_session(owner)
    s.health = lambda: {}
    s.snapshot_lists = lambda: {"ok": True}
    state = bridge.BridgeState.__new__(bridge.BridgeState)
    state.session = s
    state.clients, state.lock, state.busy = [], threading.Lock(), threading.Lock()
    state.chat_id, state.chats, state.next_chat, state.turn = "", {}, "", threading.local()
    state.generation, state.turn_lock, state.active_cancel = 0, threading.Lock(), None
    state.last_turn, state.cuts = None, {}
    state.pending, state.confirm_lock, state.external = {}, threading.Lock(), threading.Lock()
    state.keeper = SimpleNamespace(embedder=SimpleNamespace(ready=False), _running=None, begin_turn=lambda: None,
                                   end_turn=lambda: None)
    monkeypatch.setattr(bridge, "STATE", state)
    srv = bridge.BridgeServer(("127.0.0.1", 0), bridge.Handler)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    yield state, f"http://127.0.0.1:{srv.server_port}"
    srv.shutdown()
    srv.server_close()


def test_web_pages_are_rejected(server, monkeypatch):
    _, url = server
    monkeypatch.setattr(peer, "is_owner_client", lambda *a: True)
    for headers in ({"Origin": "https://evil.example"}, {"Sec-Fetch-Site": "cross-site"}, {"Host": "evil.example"}):
        assert httpx.post(url + "/v1/utterance", json={"text": "x"}, headers=headers).status_code == 403
        assert httpx.get(url + "/v1/events", headers=headers).status_code == 403


def test_foreign_process_is_limited(server):
    state, url = server
    assert httpx.get(url + "/health").json()["client_trusted"] is False
    for path in ("/v1/lists", "/v1/events", "/v1/models"):
        assert httpx.get(url + path).status_code == 403
    for path in ("/v1/confirm", "/v1/policy", "/v1/look", "/v1/skill", "/v1/private", "/v1/enroll", "/v1/context"):
        assert httpx.post(url + path, json={"ok": True, "confirm_text": False}).status_code == 403
    assert httpx.post(url + "/v1/utterance", json={"text": "привет"}).status_code == 409
    events = state.subscribe()
    body = {"text": "привет", "source": "voice", "chat_id": "c", "history": [], "interrupt": True}
    assert httpx.post(url + "/v1/utterance", json=body).status_code == 200
    while events.get(timeout=5)["event"] != "idle":
        pass
    assert state.session.asked and not state.session.done
    assert not state.chats and state.generation == 0


def test_disabling_confirmation_asks(server, monkeypatch):
    state, url = server
    monkeypatch.setattr(peer, "is_owner_client", lambda *a: True)
    assert httpx.post(url + "/v1/policy", json={"confirm_text": True}).json()["confirm_text"] is True
    state.confirm = lambda t, b: False
    assert httpx.post(url + "/v1/policy", json={"confirm_text": False}).json() == {
        "ok": False, "confirm_text": True, "detail": "Подтверждение сообщений осталось включено"}
    state.confirm = lambda t, b: True
    assert httpx.post(url + "/v1/policy", json={"confirm_text": False}).json()["confirm_text"] is False


def test_peer_identity_of_real_process(server, monkeypatch):
    state, url = server
    exe = Path(getattr(sys, "_base_executable", sys.executable))
    code = f"import urllib.request,json;print(json.load(urllib.request.urlopen('{url}/health'))['client_trusted'])"

    def ask():
        return subprocess.run([str(exe), "-c", code], capture_output=True, text=True, timeout=30).stdout.strip()

    assert ask() == "False"
    monkeypatch.setattr(peer, "CLIENT_EXE", exe)
    assert ask() == "True"
    state.session.gate.access.owner_sid = "S-1-5-21-1-2-3-1001"
    state.session.gate.access.owner_sid_ok = lambda: True
    assert ask() == "False"


def test_native_path(tmp_path):
    model = tmp_path / "Папка" / "model"
    model.mkdir(parents=True)
    before = os.getcwd()
    seen = native_path.load_native(model, lambda p: (p, os.path.samefile(p, model)))
    assert seen == ("model", True) and os.getcwd() == before
    assert native_path.load_native(tmp_path / "Папка", lambda p: (p, os.path.samefile(p, tmp_path / "Папка"))) == (".", True)


def test_private_notice_only_on_change(server, monkeypatch):
    state, url = server
    s = state.session
    s.memory = SimpleNamespace(private_mode=False)
    state.keeper.flips = 0
    assert "private_mode" not in httpx.get(url + "/health").json()
    monkeypatch.setattr(peer, "is_owner_client", lambda *a: True)

    def switch(enabled):
        assert httpx.post(url + "/v1/private", json={"enabled": enabled}).json()["ok"]
        assert s.private_mode is enabled and s.memory.private_mode is enabled
        assert httpx.get(url + "/health").json()["private_mode"] is enabled
        return [p["text"] for e, p in s.events if e == "notice"]

    assert switch(False) == [] and switch(False) == []
    assert switch(True) == ["Приватный режим включён"]
    assert switch(True) == ["Приватный режим включён"]
    assert switch(False) == ["Приватный режим включён", "Приватный режим выключен"]
    assert switch(False) == ["Приватный режим включён", "Приватный режим выключен"]


def test_web_mode_notice_only_on_change(server, monkeypatch):
    from jarvis_local import i18n
    from jarvis_local.webmod import WebModule

    state, url = server
    s = state.session
    s.web = WebModule()
    monkeypatch.setattr(peer, "is_owner_client", lambda *a: True)

    def switch(mode, **extra):
        assert httpx.post(url + "/v1/web_mode", json={"mode": mode, **extra}).json()["mode"] == mode
        return [p["text"] for e, p in s.events if e == "notice"]

    assert switch("on_request") == [] and switch("on_request") == []
    assert switch("auto") == ["Веб: Автопоиск"]
    assert switch("auto") == ["Веб: Автопоиск"]
    assert switch("offline") == ["Веб: Автопоиск", "Веб: Без сети"]
    assert switch("on_request")[-1] == "Веб: По запросу"
    assert httpx.post(url + "/v1/web_mode", json={"mode": "other"}).status_code == 500
    assert s.cycle_web_mode() == "auto" and len(s.events) == 4
    assert i18n.activate("en")
    try:
        assert [i18n.tr(session_mod.WEB_MODE_NOTICES[m]) for m in ("offline", "on_request", "auto")] == [
            "Web: Offline", "Web: On request", "Web: Auto search"]
    finally:
        i18n.activate("ru")


def test_restoring_saved_modes_is_silent(server, monkeypatch):
    from jarvis_local.webmod import WebModule

    state, url = server
    s = state.session
    s.web, s.memory, state.keeper.flips = WebModule(), SimpleNamespace(private_mode=False), 0
    monkeypatch.setattr(peer, "is_owner_client", lambda *a: True)
    for _ in range(2):
        assert httpx.post(url + "/v1/web_mode", json={"mode": "auto", "quiet": True}).json()["ok"]
        assert httpx.post(url + "/v1/private", json={"enabled": True, "quiet": True}).json()["ok"]
    assert s.web.mode == "auto" and s.private_mode and s.memory.private_mode
    assert not s.events
