from jarvis_local import dictation
from jarvis_local.commands import parse_utterance


NOTEPAD = {"hwnd": 11, "pid": 22, "title": "заметки.txt - Блокнот", "exe": "notepad.exe", "cmd": "", "cls": "Notepad"}
TERMINAL = {"hwnd": 12, "pid": 23, "title": "Командная строка", "exe": "cmd.exe", "cmd": "", "cls": "ConsoleWindowClass"}
PASSWORD = {"hwnd": 13, "pid": 24, "title": "Введите пароль", "exe": "app.exe", "cmd": "", "cls": "Window"}
ELFIN = {"hwnd": 14, "pid": 25, "title": "ELFIN", "exe": "elfin.exe", "cmd": r"C:\Elfin\gui\dist\elfin.exe", "cls": "Window"}


def test_clean_transcript_keeps_language_and_limit():
    assert dictation.clean_transcript("  Привет,   мир. ") == "Привет, мир."
    assert dictation.clean_transcript("Hello world") == "Hello world"
    assert dictation.clean_transcript("x" * 9000) == "x" * dictation.MAX_CHARS
    assert dictation.MAX_SECONDS == 60.0


def test_protected_windows_are_closed_and_notepad_is_open():
    assert dictation.paste_block_reason(NOTEPAD) == ""
    assert "терминал" in dictation.paste_block_reason(TERMINAL)
    assert "парол" in dictation.paste_block_reason(PASSWORD)
    assert dictation.paste_block_reason(ELFIN) == ""
    assert "подтверждение" in dictation.paste_block_reason(ELFIN, confirm_open=True)
    assert dictation.paste_block_reason(NOTEPAD, confirm_open=True) == ""


def test_insert_pastes_and_restores_clipboard():
    calls = []
    saved = [(13, b"old")]

    result = dictation.insert_text(
        "текст для блокнота",
        locked=lambda: False,
        window=NOTEPAD,
        snapshot=lambda: list(saved),
        restore=lambda items: calls.append(("restore", items)) or True,
        put_text=lambda text: calls.append(("put", text)) or True,
        paste=lambda: calls.append(("paste",)),
    )
    assert result["ok"] and result["detail"] == "Текст вставлен."
    assert calls[0] == ("put", "текст для блокнота")
    assert ("paste",) in calls
    assert calls[-1] == ("restore", saved)


def test_insert_refuses_empty_failed_and_protected():
    calls = []
    kwargs = dict(
        locked=lambda: False,
        snapshot=lambda: [],
        restore=lambda items: calls.append("restore") or True,
        put_text=lambda text: calls.append("put") or True,
        paste=lambda: calls.append("paste"),
    )
    empty = dictation.insert_text("   ", window=NOTEPAD, **kwargs)
    blocked = dictation.insert_text("dir", window=TERMINAL, **kwargs)
    locked = dictation.insert_text("привет", window=NOTEPAD, locked=lambda: True, snapshot=lambda: [], restore=lambda items: True, put_text=lambda text: True, paste=lambda: None)
    assert not empty["ok"] and "не распознана" in empty["detail"]
    assert not blocked["ok"] and "терминал" in blocked["detail"].lower()
    assert not locked["ok"]
    assert calls == []


def test_dictation_does_not_use_assistant_command_path():
    intent = parse_utterance("продиктуй открой блокнот")
    assert intent.action == "dictate" and intent.needs_confirm
    # Отдельный режим вставляет уже распознанный текст и не разбирает его как команду.
    spoken = []
    result = dictation.insert_text(
        "открой блокнот",
        locked=lambda: False,
        window=NOTEPAD,
        snapshot=lambda: [],
        restore=lambda items: True,
        put_text=lambda text: spoken.append(text) or True,
        paste=lambda: None,
    )
    assert result["ok"] and spoken == ["открой блокнот"]


def test_clipboard_snapshot_roundtrip_text():
    before = dictation.snapshot_clipboard()
    if before is None:
        return
    try:
        assert dictation.set_clipboard_text("elfin-dictation-probe")
        now = dictation.snapshot_clipboard() or []
        texts = [data.decode("utf-16-le", "ignore").rstrip("\0") for fmt, data in now if fmt == dictation.CF_UNICODETEXT]
        assert "elfin-dictation-probe" in texts
    finally:
        dictation.restore_clipboard(before)
