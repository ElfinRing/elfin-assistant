import json
import os
import re
import subprocess
import time
from pathlib import Path

import pytest

from jarvis_local import chat_context, i18n, llm, llm_stream, local_model, skills
from test_skill_runtime import make_session, said, tools

ROOT = Path(__file__).resolve().parents[1]
CYR = re.compile(r"[А-Яа-яЁё]")


class LiveWindow(chat_context.FixedWindow):
    def __init__(self, n_ctx=12000, supported=True, name="plain-7b"):
        super().__init__(n_ctx)
        self.learn(props(n_ctx, supported, name))
        self._at = time.time()

    def fixed(self, system, tools):
        return 2800 if tools else 400


def props(n_ctx=12000, supported=True, name="plain-7b"):
    return {"default_generation_settings": {"n_ctx": n_ctx}, "model_path": rf"D:\llm\{name}.gguf",
            "chat_template_caps": {"supports_tools": supported, "supports_tool_calls": supported}}


@pytest.fixture(autouse=True)
def _quiet(monkeypatch, tmp_path):
    monkeypatch.delenv("JARVIS_LOCALES", raising=False)
    monkeypatch.setattr(llm, "LOGS_DIR", tmp_path)
    i18n.activate("ru")
    yield
    i18n.activate("ru")


def session(monkeypatch, window, replies=("Ответ.",) * 4):
    s = make_session(skills.SkillStore(), monkeypatch, replies)
    s.client.window = window
    return s


def notes(s):
    return [p["text"] for e, p in s.events if e == "model_note"]


def test_detection():
    assert local_model.tools_supported(props())
    assert not local_model.tools_supported(props(supported=False))
    assert not local_model.tools_supported({"chat_template_caps": {"supports_tools": True, "supports_tool_calls": False}})
    assert local_model.tools_supported({"chat_template": "{% if tools %}x{% endif %}"})
    assert not local_model.tools_supported({"chat_template": "{{ messages }} toolset"})
    assert local_model.tools_supported({"chat_template": "x", "chat_template_tool_use": "y"})
    assert local_model.tools_supported({})


def test_chat_only_without_tools(monkeypatch):
    s = session(monkeypatch, LiveWindow(supported=False))
    s.client.load_history([{"role": "user", "content": "привет"}, {"role": "assistant", "content": "здравствуй"}])
    s.ask_model("почему небо голубое?")
    assert said(s) == "Ответ." and "tools" not in s.sent[0]
    system = s.sent[0]["messages"][0]["content"]
    assert llm.LOCAL_TEXT_ONLY.strip() in system and "run_code" not in system
    assert notes(s) == ["Модель plain-7b не поддерживает инструменты и ответит только текстом."]
    s.ask_model("а закат?")
    assert len(notes(s)) == 1
    s.ask_model("создай файл отчёт.txt")
    assert len(notes(s)) == 2 and "tools" not in s.sent[-1]


def test_tools_kept_and_model_switch(monkeypatch):
    w = LiveWindow(supported=False)
    s = session(monkeypatch, w)
    w.learn(props(supported=True, name="agent-8b"))
    s.ask_model("почему небо голубое?")
    assert tools(s.sent[0]) and not notes(s)


def test_small_context(monkeypatch):
    s = session(monkeypatch, LiveWindow(4096))
    s.ask_model("почему небо голубое?")
    assert "tools" not in s.sent[0] and "слишком мало" in notes(s)[0]
    s = session(monkeypatch, LiveWindow(8192))
    s.ask_model("почему небо голубое?")
    assert tools(s.sent[0])


def test_rejected_tools_fall_back(monkeypatch):
    w = LiveWindow()
    s = session(monkeypatch, w, [llm_stream.StreamError("llama ответил 500: Failed to apply chat template"), "Ответ."])
    s.ask_model("почему небо голубое?")
    assert said(s) == "Ответ." and "tools" not in s.sent[1] and not w.tools()
    assert not local_model.rejects_tools(RuntimeError("connection refused"))


def test_english(monkeypatch):
    i18n.activate("en")
    assert not CYR.search(llm.localize_prompt(llm.local_text_prompt(llm.build_system_prompt())))
    for window in (LiveWindow(supported=False), LiveWindow(4096), LiveWindow(supported=False, name="")):
        s = session(monkeypatch, window)
        s.ask_model("why is the sky blue?")
        assert not CYR.search(i18n.event("model_note", {"text": notes(s)[0]})["text"])
    table = i18n.active().table
    source = (ROOT / "gui" / "src" / "app" / "local_models.rs").read_text(encoding="utf-8")
    source += (ROOT / "gui" / "src" / "server.rs").read_text(encoding="utf-8")
    for text in re.findall(r'"([^"\n]*[А-Яа-яЁё][^"\n]*)"', source):
        if "{}" not in text and "{" not in text.replace("{0}", "").replace("{1}", "").replace("{2}", ""):
            assert not CYR.search(i18n.tr(text)) or text in table, text


@pytest.mark.skipif(os.name != "nt", reason="Windows only")
def test_scripts_accept_external_model(tmp_path):
    root, other = tmp_path / "app", tmp_path / "other dir"
    (root / "models").mkdir(parents=True)
    other.mkdir()
    inside, outside = root / "models" / "a.gguf", other / "b.gguf"
    inside.write_bytes(b"GGUF")
    outside.write_bytes(b"GGUF")
    (root / "config").mkdir()
    (root / "config" / "selected-model.json").write_text(json.dumps({"path": str(outside), "ctx": 4096}), encoding="utf-8")
    code = (f". '{ROOT / 'scripts' / 'common.ps1'}'; $r='{root}';"
            f"Test-JarvisChatModel $r '{outside}'; Test-JarvisChatModel $r '..\\other dir\\b.gguf';"
            f"Save-JarvisModelChoice $r '{outside}'; Resolve-JarvisModel $r; Get-JarvisSavedContext $r '{outside}';"
            f"Get-JarvisSavedContext $r '{inside}'; Save-JarvisModelChoice $r '{inside}'; Get-JarvisSavedModel $r")
    out = subprocess.run(["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", code],
                         capture_output=True, text=True, timeout=60).stdout.split("\n")
    out = [line.strip() for line in out if line.strip()]
    assert out == ["True", "False", str(outside), "4096", "0", "models\\a.gguf"]
