import json
import re
from types import SimpleNamespace

import pytest

from jarvis_local import agent_tools, i18n, windows_ops
from jarvis_local import session as session_mod
from jarvis_local.commands import MEDIA_ACTIONS, parse_utterance, validate_action


@pytest.fixture(autouse=True)
def _lang(monkeypatch):
    monkeypatch.delenv("JARVIS_LOCALES", raising=False)
    i18n.activate("ru")
    yield
    i18n.activate("ru")


@pytest.mark.parametrize("text,action", [
    ("тише", "volume_down"), ("Сделай потише, пожалуйста.", "volume_down"), ("Элфин, убавь звук", "volume_down"),
    ("громче", "volume_up"), ("Сделай музыку чуть громче", "volume_up"), ("прибавь громкость", "volume_up"),
    ("предыдущий трек", "media_prev"), ("Включи предыдущую песню", "media_prev"),
    ("следующий трек", "media_next"), ("Следующая песня!", "media_next"),
])
def test_russian(text, action):
    intent = parse_utterance(text)
    assert intent.action == action and validate_action(action, intent.arguments)[0]


@pytest.mark.parametrize("text,action", [
    ("quieter", "volume_down"), ("Turn the volume down", "volume_down"), ("Elfin, please turn it down", "volume_down"),
    ("louder", "volume_up"), ("volume up", "volume_up"),
    ("previous track", "media_prev"), ("play the previous song", "media_prev"),
    ("next track", "media_next"), ("skip this song", "media_next"),
    ("громче", "volume_up"),
])
def test_english(text, action):
    i18n.activate("en")
    intent = parse_utterance(text)
    assert intent.action == action and intent.spoken == text


@pytest.mark.parametrize("lang,text", [
    ("ru", "не делай громче"), ("ru", "почему стало тише?"), ("ru", "какой следующий трек в альбоме"),
    ("ru", "расскажи, почему ночью тише"), ("en", "don't make it louder"), ("en", "why is it quieter"),
    ("en", "what is the next track"), ("en", "next"),
])
def test_chat_stays_chat(lang, text):
    i18n.activate(lang)
    assert parse_utterance(text).action not in MEDIA_ACTIONS


def test_both_packs_define_commands():
    for pid in ("ru", "en"):
        media = i18n.load(pid).data["commands"]["media"]
        assert set(media) == MEDIA_ACTIONS
        for pats in media.values():
            for p in pats:
                re.compile(p)
    assert parse_utterance("громкость 30").arguments == {"percent": 30}


def test_commands_come_from_pack(tmp_path, monkeypatch):
    (tmp_path / "de.json").write_text(json.dumps({"commands": {"media": {"volume_up": ["lauter"], "stop_all": ["halt"]}}}), encoding="utf-8")
    monkeypatch.setenv("JARVIS_LOCALES", str(tmp_path))
    assert i18n.activate("de")
    assert parse_utterance("Lauter").action == "volume_up"
    assert parse_utterance("halt").action != "stop_all"


def test_default_pack_without_activation(monkeypatch):
    monkeypatch.setattr(i18n, "_active", i18n.Pack({"id": "ru", "source": True}))
    assert parse_utterance("тише").action == "volume_down"


class Vol:
    def __init__(self, v, muted=0):
        self.v, self.m = v, muted
    def GetMasterVolumeLevelScalar(self): return self.v
    def SetMasterVolumeLevelScalar(self, v, _): self.v = v
    def GetMute(self): return self.m
    def SetMute(self, m, _): self.m = m


def test_volume_steps(monkeypatch):
    vol = Vol(0.95, 1)
    monkeypatch.setattr(windows_ops, "_endpoint_volume", lambda: vol)
    assert windows_ops.media_action("volume_up")["current"] == 100 and vol.m == 0
    assert windows_ops.media_action("volume_down")["current"] == 90
    vol.v = 0.04
    assert windows_ops.media_action("volume_down")["current"] == 0


def test_tracks(monkeypatch):
    keys = []
    monkeypatch.setattr(windows_ops, "_media_key", keys.append)
    i18n.activate("en")
    for a in ("media_next", "media_prev"):
        out = windows_ops.media_action(a)
        assert out["ok"] and not re.search("[а-я]", i18n.tr(out["detail"]))
    assert keys == [0xB0, 0xB1]


def test_browser(monkeypatch):
    started = []
    monkeypatch.setattr(windows_ops, "default_browser", lambda: r"C:\B\chrome.exe")
    monkeypatch.setattr(windows_ops.subprocess, "Popen", lambda cmd, **k: started.append(cmd))
    monkeypatch.setattr(windows_ops, "_browser_windows", lambda n: [{"hwnd": 1, "title": "Chrome"}] if started else [])
    monkeypatch.setattr(windows_ops, "_raise_window", lambda h: True)
    assert windows_ops.open_app("browser")["ok"] and started == [[r"C:\B\chrome.exe"]]
    assert windows_ops.open_app("browser")["ok"] and len(started) == 1


def test_session_runs_media(monkeypatch):
    s = session_mod.JarvisSession.__new__(session_mod.JarvisSession)
    s.events = []
    s.emit = lambda e, p: s.events.append((e, p))
    s.set_state = lambda *_: None
    s.speak = lambda *_: None
    s.append_chat = lambda role, text: s.events.append(("chat", {"text": text}))
    monkeypatch.setattr(session_mod, "media_action", lambda a: {"ok": True, "detail": "громкость 40%"})
    s.execute(parse_utterance("тише"))
    assert ("action", {"name": "volume_down", "stage": "готово"}) in s.events
    assert s.events[-1][1]["text"] == "Готово. громкость 40%"


def test_found_files_in_event(tmp_path, monkeypatch):
    (tmp_path / "отчёт.txt").write_text("x")
    (tmp_path / "closed").mkdir()
    (tmp_path / "closed" / "отчёт2.txt").write_text("x")
    monkeypatch.setattr(agent_tools, "SECURE_DIR", tmp_path / "closed")
    events = []
    rt = agent_tools.ToolRuntime(SimpleNamespace(mode="auto"), lambda *_: False, lambda e, p: events.append(p))
    res = rt.call("fs_search", {"query": "отчёт", "root": str(tmp_path)})
    assert res["ok"] and events[-1]["files"] == [str(tmp_path / "отчёт.txt")]
    rt.call("fs_list", {"path": str(tmp_path), "pattern": "*.txt"})
    assert events[-1]["files"] == [str(tmp_path / "отчёт.txt")]
    rt.call("fs_list", {"path": str(tmp_path)})
    assert "files" not in events[-1]
