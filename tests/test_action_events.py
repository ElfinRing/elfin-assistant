import threading

import pytest

from jarvis_local import session as session_mod
from jarvis_local.action_target import MAX_TARGET, command_target, tool_target
from jarvis_local.agent_tools import ToolRuntime
from jarvis_local.safety import Intent
from jarvis_local.session import JarvisSession


def make_runtime(confirm=True):
    events = []
    runtime = ToolRuntime(None, lambda _t, _b: confirm, lambda e, p: events.append((e, p)))
    return runtime, events


@pytest.mark.parametrize(
    "name,args,expected",
    [
        ("fs_read", {"path": r"C:\Users\me\draft.txt"}, "draft.txt"),
        ("fs_list", {"path": "C:/Users/me/docs/"}, "docs"),
        ("fs_write", {"path": r"C:\a\note.txt", "content": "секрет"}, "note.txt"),
        ("fs_copy", {"src": r"C:\a\one.txt", "dst": r"C:\b\two.txt"}, "one.txt"),
        ("app_launch", {"name": "Paint", "args": "--secret"}, "Paint"),
        ("app_launch", {"name": r"C:\Tools\app.exe --token=1"}, "app"),
        ("run_file", {"path": r"C:\a\setup.exe", "args": "/S"}, "setup.exe"),
        ("web_search", {"query": "Алан Тьюринг"}, "Алан Тьюринг"),
        ("web_search", {"query": "что на https://example.com/a?key=1"}, "что на example.com"),
        ("web_fetch", {"url": "https://user:pw@www.example.com/a/b?token=1#x"}, "example.com"),
        ("download_file", {"url": "https://example.com/files/report.pdf?sig=abc"}, "report.pdf"),
        ("download_file", {"url": "https://example.com/get?id=5"}, "example.com"),
        ("window_list", {}, ""),
        ("fs_read", {"path": 42}, ""),
    ],
)
def test_tool_target(name, args, expected):
    assert tool_target(name, args) == expected


def test_long_target_is_cut():
    target = tool_target("web_search", {"query": "а" * 300})
    assert len(target) == MAX_TARGET and target.endswith("…")


def test_private_command_text_is_hidden():
    for action in ("remember", "dictate", "write_draft", "learn_rule"):
        assert command_target(action, {"text": "личный текст"}) == ""


def test_call_emits_target(tmp_path):
    path = tmp_path / "draft.txt"
    path.write_text("содержимое", encoding="utf-8")
    runtime, events = make_runtime()
    assert runtime.call("fs_read", {"path": str(path)})["ok"]
    assert [p for _, p in events] == [
        {"name": "fs_read", "stage": "исполнение", "target": "draft.txt"},
        {"name": "fs_read", "stage": "готово", "target": "draft.txt"},
    ]


def test_declined_confirm_is_cancelled(tmp_path):
    path = tmp_path / "draft.txt"
    path.write_text("x", encoding="utf-8")
    runtime, events = make_runtime(confirm=False)
    assert not runtime.call("fs_delete", {"path": str(path)})["ok"]
    assert path.exists()
    assert events[-1][1]["stage"] == "отменено"
    runtime.call("fs_read", {"path": str(tmp_path / "missing.txt")})
    assert events[-1][1]["stage"] == "ошибка"


def make_session(confirm=True):
    events = []
    s = JarvisSession.__new__(JarvisSession)
    s.emit = lambda e, p: events.append((e, p))
    s.confirm = lambda _t, _b: confirm
    s.speak_enabled = False
    s.reply_cancel = threading.Event()
    return s, events


def stages(events):
    return [p["stage"] for e, p in events if e == "action"]


def test_command_reports_result_before_reply(monkeypatch):
    s, events = make_session()
    monkeypatch.setattr(session_mod, "open_app", lambda _a: {"ok": True, "detail": "ok"})
    s.execute(Intent(kind="command", action="open_app", arguments={"app": "notepad"}))
    kinds = [e for e, _ in events]
    assert stages(events) == ["исполнение", "готово"]
    assert events[1][1]["target"] == "Блокнот"
    assert kinds.index("chat") > max(i for i, k in enumerate(kinds) if k == "action")

    events.clear()
    monkeypatch.setattr(session_mod, "open_app", lambda _a: {"ok": False, "detail": "нет"})
    s.execute(Intent(kind="command", action="open_app", arguments={"app": "notepad"}))
    assert stages(events) == ["исполнение", "ошибка"]


def test_command_cancel_and_macro():
    s, events = make_session(confirm=False)
    s.execute(Intent(kind="command", action="write_draft", arguments={"text": "текст"}))
    assert stages(events) == ["исполнение", "отменено"]
    assert "target" not in events[1][1]

    events.clear()
    s.run_macro({"name": "Утро", "steps": [{"do": "say", "value": "Привет"}]})
    actions = [p for e, p in events if e == "action"]
    assert actions == [
        {"name": "macro", "stage": "исполнение", "target": "Утро"},
        {"name": "macro", "stage": "готово", "target": "Утро"},
    ]
