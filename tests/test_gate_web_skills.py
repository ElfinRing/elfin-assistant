from datetime import datetime, timedelta

from jarvis_local.dispatch import parse_tool_json
from jarvis_local.gate import RequestGate
from jarvis_local.schedule import Scheduler
from jarvis_local.webmod import is_public_http_url, sanitize_query


def test_unknown_tool_blocked():
    ok, reason = parse_tool_json('{"action":"shell_exec","arguments":{"cmd":"dir"}}')
    assert not ok


def test_valid_volume_tool():
    ok, data = parse_tool_json('{"action":"set_volume","arguments":{"percent":30}}')
    assert ok
    assert data["arguments"]["percent"] == 30


def test_localhost_blocked():
    assert not is_public_http_url("http://127.0.0.1:8000/health")
    assert not is_public_http_url("file:///C:/Windows/notepad.exe")


def test_sanitize_paths():
    q = sanitize_query("ошибка в Y:\\secret\\file.txt пароль123")
    assert "Y:" not in q
    assert "пароль" not in q.lower()


def test_text_without_system_check_blocked(monkeypatch):
    gate = RequestGate()
    decision = gate.allow_interactive(source="text", text="открой блокнот", audio=None, utterance_id="1", system_ok=False)
    assert not decision["ok"]


def test_old_dev_switch_is_ignored(monkeypatch):
    monkeypatch.setenv("JARVIS_DEV_UNGATED", "1")
    gate = RequestGate()
    decision = gate.allow_interactive(source="text", text="открой блокнот", audio=None, utterance_id="1", system_ok=False)
    assert not decision["ok"]


def test_stop_allowed_without_profile(monkeypatch):
    gate = RequestGate()
    decision = gate.allow_interactive(source="voice", text="Элфин, стоп", audio=None, utterance_id="1")
    assert decision.get("stop_only")


def test_schedule_preview_and_dedup(isolated_schedule):
    sch = Scheduler()
    from pathlib import Path

    from jarvis_local.paths import RUNTIME_DIR

    opened = Path(sch.conn.execute("PRAGMA database_list").fetchone()[2]).resolve()
    assert opened == isolated_schedule.resolve()
    assert RUNTIME_DIR.resolve() not in opened.parents
    when = datetime.now() + timedelta(minutes=5)
    rule = sch.add_once("тест", when)
    preview = sch.preview_next(rule["id"])
    assert preview
    sch.enable(rule["id"])
    first = sch.due(now=rule["next_utc"] + 1)
    second = sch.due(now=rule["next_utc"] + 2)
    assert len(first) == 1
    assert second == []
