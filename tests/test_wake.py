import re
import tomllib
from pathlib import Path

import pytest

import jarvis_local
from jarvis_local import duplex, i18n, wake
from jarvis_local.commands import parse_utterance

ROOT = Path(__file__).resolve().parents[1]


@pytest.fixture(autouse=True)
def _reset(monkeypatch):
    monkeypatch.delenv("JARVIS_LOCALES", raising=False)
    yield
    i18n.activate("ru")
    duplex.use_language()


def w(word, start, end, conf=1.0):
    return {"word": word, "start": start, "end": end, "conf": conf}


@pytest.mark.parametrize("lang,heard,want", [
    ("ru", "Элфин, который час?", "Элфин, который час?"),
    ("ru", "Эй, Эльфин, включи музыку.", "Элфин, включи музыку."),
    ("ru", "Эл Фин. Открой блокнот.", "Элфин, открой блокнот."),
    ("ru", "Elfin, открой блокнот.", "Элфин, открой блокнот."),
    ("ru", "Элфим!", "Элфин"),
    ("ru", "Который час, Элфин?", "Элфин, который час?"),
    ("en", "Elphin, what time is it?", "Elfin, what time is it?"),
    ("en", "Hey Elfin, play some music.", "Elfin, play some music."),
    ("en", "What time is it, Elfin?", "Elfin, what time is it?"),
    ("en", "Alphen. Open Notepad.", "Elfin, open Notepad."),
])
def test_variants(lang, heard, want):
    assert wake.load(ROOT, lang).tidy(heard) == want


@pytest.mark.parametrize("text", ["Дельфин выпрыгнул из воды", "Эльф живёт в лесу", "Элвин и бурундуки", "Елфимов пришёл",
                                  "A dolphin jumped", "Alvin and the chipmunks", "Allen went home", "self in the mirror",
                                  "Джарвис, который час?", "Jarvis, what time is it?"])
def test_other_words(text):
    for lang in ("ru", "en"):
        assert not wake.load(ROOT, lang).heard(text)


def test_spotting_and_confirmation():
    ru = wake.load(ROOT, "ru")
    free = [w("у", 0.4, 0.5), w("фин", 0.6, 0.9), w("открой", 1.0, 1.4), w("блокнот", 1.4, 2.0)]
    assert ru.candidate(free, [w("[unk]", 0.4, 2.0)]) == "у фин открой блокнот"
    assert ru.candidate(free, [w("эл", 0.4, 0.6), w("фин", 0.6, 0.9, 0.3)]) == "у фин открой блокнот"
    level, fallback, text, _ = wake.parse(ru.candidate(free, [w("эл", 0.4, 0.6), w("фин", 0.6, 0.9, 0.8)]))
    assert level == "sure" and not ru.heard(fallback) and text == "у фин открой блокнот"
    assert ru.confirm(lambda h: "Элфин, открой блокнот.", level, text) == "Элфин, открой блокнот."
    assert ru.confirm(lambda h: "Элфин, открой блокнот." if h else "Уф, открой блокнот.", level, text) == "Элфин, открой блокнот."
    assert ru.confirm(lambda h: "Элфин чемпионата" if h else "Это финал чемпионата", level, text) == "Это финал чемпионата"
    assert ru.confirm(lambda h: "", level, "стоп") == "стоп"


def test_confirmed_commands_run():
    assert parse_utterance(wake.load(ROOT, "ru").tidy("Эй, Эльфин, открой блокнот")).action == "open_app"
    assert duplex.classify("Эл фин, открой блокнот", strict=True) == "take"
    assert i18n.activate("en")
    assert parse_utterance(wake.load(ROOT, "en").tidy("Hey Elphin, open Notepad.")).action == "open_app"


def test_custom_pack_keeps_plain_matching():
    assert wake.load(ROOT, "de") is None


def test_single_version():
    v = jarvis_local.__version__
    assert v == "0.1.1"
    assert tomllib.loads((ROOT / "gui" / "Cargo.toml").read_text("utf-8"))["package"]["version"] == v
    assert tomllib.loads((ROOT / "pyproject.toml").read_text("utf-8"))["project"]["version"] == v
    for f in ("scripts/language.ps1", "scripts/package/README.txt", "scripts/package/README.en.txt"):
        assert re.search(rf"ELFIN {re.escape(v)}\b", (ROOT / f).read_text("utf-8-sig"))


@pytest.mark.parametrize("script", ["stt_once.py", "stt_worker.py"])
def test_workers_confirm(script, monkeypatch, capsys):
    import io
    import runpy
    import sys
    import types

    class Fake:
        supported_languages = ["ru", "en"]

        def __init__(self, *a, **k):
            pass

        def transcribe(self, path, **k):
            assert path == "clip.wav"
            return [types.SimpleNamespace(text="Эй, Эльфин, открой блокнот.")], None

    monkeypatch.setitem(sys.modules, "faster_whisper", types.SimpleNamespace(WhisperModel=Fake))
    monkeypatch.setenv("JARVIS_ROOT", str(ROOT))
    monkeypatch.setenv("JARVIS_LANG", "ru")
    monkeypatch.setattr(sys, "path", list(sys.path))
    hint = "WAKE\tsure\tфин\tфин"
    if script == "stt_once.py":
        monkeypatch.setattr(sys, "argv", [script, "model", "clip.wav", hint])
    else:
        monkeypatch.setattr(sys, "argv", [script, "model"])
        monkeypatch.setattr(sys, "stdin", io.StringIO(f"{hint}\tclip.wav\nQUIT\n"))
    runpy.run_path(str(ROOT / "gui" / "scripts" / script), run_name="__main__")
    assert capsys.readouterr().out.strip().endswith("Элфин, открой блокнот.")
