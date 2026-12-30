from jarvis_local.memory import MemoryStore


def test_remember_search_forget(tmp_path, monkeypatch):
    monkeypatch.setattr("jarvis_local.memory.MEMORY_DIR", tmp_path)
    store = MemoryStore(owner="tester")
    saved = store.remember("В DemoOps используем PostgreSQL и React с Material UI", project="DemoOps")
    assert saved["ok"]
    found = store.search("Какую библиотеку интерфейса мы выбрали для DemoOps?", project="DemoOps")
    assert found
    store.forget(saved["id"])
    again = store.search("Material UI DemoOps", project="DemoOps")
    assert all(item["id"] != saved["id"] for item in again)


def test_secret_rejected(tmp_path, monkeypatch):
    monkeypatch.setattr("jarvis_local.memory.MEMORY_DIR", tmp_path)
    store = MemoryStore(owner="tester")
    result = store.remember("пароль от почты 12345")
    assert not result["ok"]


def test_project_isolation(tmp_path, monkeypatch):
    monkeypatch.setattr("jarvis_local.memory.MEMORY_DIR", tmp_path)
    store = MemoryStore(owner="tester")
    saved = store.remember("В DemoOps используем PostgreSQL и React с Material UI", project="DemoOps")
    assert saved["ok"]
    other = store.search("Material UI", project="OtherProject")
    assert all(item["project"] != "DemoOps" for item in other)
