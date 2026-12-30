import importlib.util
import re
import sys
import xml.etree.ElementTree as ET
from pathlib import Path
from types import SimpleNamespace

import numpy as np
import pytest

SCRIPTS = Path(__file__).resolve().parents[1] / "gui" / "scripts"


def load(name):
    spec = importlib.util.spec_from_file_location(name, SCRIPTS / f"{name}.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


st = load("speech_text")


def marked(text, **style):
    out = st.plan(st.normalize(text), style)
    return " ".join(" ".join(ET.fromstring(out["ssml"]).itertext()).split()), out


@pytest.mark.parametrize("text,expected", [
    ("Ты уже сохранил изменения?", "Ты уже *сохранил* изменения?"),
    ("Хочешь, чтобы я напомнил об этом завтра?", "*Хочешь*, чтобы я напомнил об этом завтра?"),
    ("Открыть файл сейчас?", "*Открыть* файл сейчас?"),
    ("Нужно ли продолжать?", "*Нужно* ли продолжать?"),
    ("Ты знаешь, что он пришёл?", "Ты *знаешь*, что он пришёл?"),
    ("Продолжить?!", "*Продолжить*?"),
    ("Ты готов (точно)?", "Ты *готов*, точно?"),
])
def test_general_question_focus(text, expected):
    out, plan = marked(text)
    assert out == expected
    assert plan["types"] == "general_q"


@pytest.mark.parametrize("text,kind", [
    ("Когда тебе удобнее созвониться?", "wh_q"),
    ("Чай или кофе?", "alternative_q"),
    ("Файл сохранён, верно?", "tag_q"),
])
def test_other_questions_need_no_mark(text, kind):
    out, plan = marked(text)
    assert out == text and plan["types"] == kind


def test_question_mark_survives_url():
    assert st.normalize("Открыть https://habr.com/ru/articles/1/?").endswith("?")


def test_emphasis_is_moderate():
    out, plan = marked("Это важно. Никогда так не делай.")
    assert out.count("**") == 2 and plan["marks"]["emph"] == 1
    assert "*" not in marked("Это важно.", emph=False)[0]
    assert "*" not in marked("Это важно.", emotion="calm")[0]
    assert marked("Купи молоко сегодня.", hint="молоко")[0] == "Купи **молоко** сегодня."
    assert "*" not in marked("Первое, важно проверить почту.", kind="item")[0]


def test_exclamations_are_limited():
    assert marked("Ура! Мы победили!")[1]["types"] == "exclam|st"
    assert marked("Мы победили!", excl=False)[0] == "Мы победили."
    assert marked("Отлично.", emotion="lively", emph=False)[0] == "Отлично!"
    assert marked("Отлично.", emotion="normal")[0] == "Отлично."


def test_ssml_rate_pitch_and_pauses():
    _, plan = marked("Да. Файл уже лежит в папке загрузок.", rate=2, emotion="lively", gap=True)
    root = ET.fromstring(plan["ssml"])
    prosody = root.findall("prosody")
    assert len(prosody) == 2 and root.find(".//break") is not None
    assert int(prosody[1].get("rate")[:-1]) == 118
    assert re.fullmatch(r"[+-]\d+%", prosody[1].get("pitch"))
    assert plan["before"] > 0 and plan["after"] > 0
    assert st.plan("Фраза.", {"last": True})["after"] < st.plan("Фраза.", {})["after"]


@pytest.mark.parametrize("emotion", ["calm", "normal", "lively", "vivid", "unknown"])
def test_styles_stay_in_model_limits(emotion):
    for rate in (-5, 0, 5):
        for kind in ("text", "item", "row", "heading", "lead", "cut"):
            plan = st.plan("Ты готов? Это очень важно!", {"emotion": emotion, "rate": rate, "kind": kind, "gap": True})
            assert 1 <= plan["intensity"] <= 3
            assert plan["after"] + plan["before"] < 800


@pytest.mark.parametrize("text,expected", [
    (r"Файл C:\Users\user\Documents\report.pdf готов.", "Файл репорт точка пи ди эф готов."),
    (r"Лежит в C:\Program Files\Google\Chrome", "Лежит в хром"),
    ("Смотри https://www.github.com/snakers4/silero-models.", "Смотри гитхаб точка ком."),
    ("Открой /home/user/projects/main.py", "Открой мейн точка пай"),
    ("Это т. е. пример, и т. д.", "Это то есть пример, и так далее."),
    ("Встреча 30.12.2026", "Встреча тридцатого декабря две тысячи двадцать шестого года"),
    ("Это было в 2023 году", "Это было в две тысячи двадцать третьем году"),
    ("Ждать 2 мин", "Ждать две минуты"),
    ("Нажми getUserName", "Нажми гет юзер нейм"),
    ("Цена (примерно) 5-10", "Цена, примерно, пять — десять"),
])
def test_text_for_listening(text, expected):
    assert st.normalize(text) == expected


def test_bad_markup_is_rejected():
    with pytest.raises(ValueError):
        st.check_markup("<speak>**два слова**</speak>")
    with pytest.raises(ET.ParseError):
        st.check_markup("<speak><prosody></speak>")


@pytest.fixture
def worker(monkeypatch):
    written = {}
    monkeypatch.setitem(sys.modules, "torch", SimpleNamespace())
    monkeypatch.setitem(sys.modules, "soundfile", SimpleNamespace(write=lambda p, w, r: written.update(wav=w)))
    monkeypatch.setitem(sys.modules, "speech_text", st)
    mod = load("silero_worker")
    mod.written = written
    return mod


class FakeModel:
    def __init__(self, fail=False):
        self.calls, self.fail = [], fail
        self.packages = [SimpleNamespace(parse_focus_from_text=None, accentor=None)]

    def apply_tts(self, **kw):
        self.calls.append(kw)
        if self.fail and "ssml_text" in kw:
            raise ValueError("Некорректная разметка")
        return np.full(24000, 0.3, dtype="float32")


def test_worker_uses_markup(worker, tmp_path):
    model = FakeModel()
    reply = worker.synthesize(model, "Ты готов?", "eugene", tmp_path / "a.wav", {"emotion": "lively"})
    assert reply.startswith("OK styled") and "q=1" in reply
    assert "*готов*?" in model.calls[0]["ssml_text"]


def test_worker_falls_back_to_plain(worker, tmp_path, monkeypatch):
    model = FakeModel(fail=True)
    assert worker.synthesize(model, "Ты готов?", "eugene", tmp_path / "a.wav", {}) == "OK plain"
    assert model.calls[-1]["text"] == "Ты готов?" and len(worker.written["wav"]) == 24000

    monkeypatch.setattr(worker, "plan", lambda *a: 1 / 0)
    model = FakeModel()
    assert worker.synthesize(model, "Ты готов?", "eugene", tmp_path / "a.wav", {}) == "OK plain"
    assert model.calls[0]["text"] == "Ты готов?"


def test_worker_without_style_is_unchanged(worker, tmp_path):
    model = FakeModel()
    assert worker.synthesize(model, "Привет.", "aidar", tmp_path / "a.wav") == "OK"
    assert "ssml_text" not in model.calls[0]
