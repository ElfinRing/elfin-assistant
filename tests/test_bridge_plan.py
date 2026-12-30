from jarvis_local.commands import parse_utterance
from jarvis_local.docs import read_document, write_draft
from jarvis_local.macros import MacroStore


def test_release_search_is_web():
    intent = parse_utterance("найди последний релиз llama.cpp")
    # Поиск в интернете выполняет модель через инструмент web_search.
    assert intent.kind == "chat"


def test_macro_rejects_shell():
    store = MacroStore()
    result = store.create_draft("плохо", "плохо", [{"do": "shell", "value": "dir"}])
    assert not result["ok"]


def test_document_roundtrip(tmp_path, monkeypatch):
    from jarvis_local import docs

    monkeypatch.setattr(docs, "DOCS_DIR", tmp_path)
    monkeypatch.setattr(docs, "ROOT", tmp_path)
    written = write_draft("note", "черновик проверки")
    assert written["ok"]
    read = read_document(written["path"])
    assert read["ok"]
    assert "черновик" in read["text"]
