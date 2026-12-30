from jarvis_local.tasks import TaskCenter


def test_task_center_pause_resume_priority(tmp_path, monkeypatch):
    from jarvis_local import tasks as tasks_mod

    monkeypatch.setattr(tasks_mod, "DB", tmp_path / "tasks.sqlite")
    center = TaskCenter()
    created = center.create("Проверка", "цель", [{"id": "1"}])
    assert center.pause(created["id"])["ok"]
    assert center.get(created["id"])["status"] == "На паузе"
    assert center.resume(created["id"])["ok"]
    assert center.set_priority(created["id"], 5)["ok"]
    assert center.cancel(created["id"])["ok"]


def test_tasks_never_open_live_store(tmp_path_factory):
    from pathlib import Path

    from jarvis_local.paths import RUNTIME_DIR

    center = TaskCenter()
    opened = Path(center.conn.execute("PRAGMA database_list").fetchone()[2]).resolve()
    center.conn.close()
    assert tmp_path_factory.getbasetemp().resolve() in opened.parents
    assert RUNTIME_DIR.resolve() not in opened.parents


def test_probe_scripts_do_not_create_live_tasks():
    import re

    from jarvis_local.paths import ROOT

    for folder in ("gui/scripts", "reports", "runtime"):
        for script in (ROOT / folder).glob("*.py"):
            text = script.read_text(encoding="utf-8", errors="ignore")
            assert not re.search(r"""["']/v1/task["']""", text), script
            assert not re.search(r"""paste\(["']QA-\w+-TASK""", text), script
            if "TaskCenter()" in text:
                assert re.search(r"tasks\w*\.DB\s*=", text), script


def test_probe_scripts_do_not_change_live_schedule():
    import re

    from jarvis_local.paths import ROOT

    for folder in ("gui/scripts", "reports", "runtime"):
        for script in (ROOT / folder).glob("*.py"):
            text = script.read_text(encoding="utf-8", errors="ignore")
            assert not re.search(r"""["']/v1/schedule["']""", text), script
            assert not re.search(r"""paste\(["']QA-\w+-RULE""", text), script
            if "Scheduler()" in text:
                assert re.search(r"schedule\w*\.DB\s*=", text), script
            for block in re.findall(r"""go\(["']schedule["']\)\n((?:[ \t]+\S.*\n?)*)""", text):
                assert not re.search(r"\b(click|paste|key)\(", block), script
