import pytest

from jarvis_local import learn, macros, mcp, memory, schedule, skills, tasks


@pytest.fixture(autouse=True)
def isolated_schedule(tmp_path_factory, monkeypatch):
    """Тесты работают с временными базами и не трогают рабочие данные пользователя."""
    base = tmp_path_factory.mktemp("stores")
    db = base / "schedule.sqlite"
    monkeypatch.setattr(schedule, "DB", db)
    monkeypatch.setattr(macros, "DB", base / "macros.sqlite")
    monkeypatch.setattr(tasks, "DB", base / "tasks.sqlite")
    monkeypatch.setattr(memory, "MEMORY_DIR", base / "memory")
    monkeypatch.setattr(learn, "MEMORY_DIR", base / "memory")
    monkeypatch.setattr(skills, "DB", base / "skills" / "registry.sqlite")
    monkeypatch.setattr(mcp, "CONFIG_DIR", base / "config")
    monkeypatch.setattr(mcp, "ROOT", base)
    (base / "config").mkdir(parents=True, exist_ok=True)
    return db


def trust_window(session):
    """Тестовый путь вместо удалённого режима разработки: реплика считается набранной в окне владельца."""
    import threading
    from types import SimpleNamespace

    session._turn_local = getattr(session, "_turn_local", None) or threading.local()
    session._turn_local.caller = "window"
    session.gate.access = SimpleNamespace(confirm_text=lambda: False, owner_sid_ok=lambda: True)
