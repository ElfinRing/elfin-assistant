"""Установка без языковой модели: выбор в установщике, запуск и доустановка модели."""

import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

import pytest

from jarvis_local import i18n, llm, local_model, paths, skills
from test_skill_runtime import make_session, said

ROOT = Path(__file__).resolve().parents[1]
CYR = re.compile(r"[А-Яа-яЁё]")
windows = pytest.mark.skipif(sys.platform != "win32", reason="скрипты для Windows")


def test_reply_without_model(tmp_path, monkeypatch):
    monkeypatch.setattr(paths, "RUNTIME_DIR", tmp_path)
    plan = tmp_path / "launch-plan.json"
    assert not local_model.not_installed() and local_model.unavailable() == local_model.UNAVAILABLE
    plan.write_text('{"mode": "none"}', encoding="utf-8")
    monkeypatch.setattr(llm.httpx, "get", lambda *a, **k: pytest.fail("сервер модели не запущен"))
    s = make_session(skills.SkillStore(), monkeypatch)
    del s.client.health
    s.ask_model("почему небо голубое?")
    assert said(s) == local_model.NOT_INSTALLED and "«Сервис»" in said(s) and "GGUF" in said(s)
    english = i18n.load("en").table[local_model.NOT_INSTALLED]
    assert "Service" in english and "GGUF" in english and not CYR.search(english)
    plan.write_text('{"mode": "auto"}', encoding="utf-8")
    assert local_model.unavailable() == local_model.UNAVAILABLE


def test_strings_translated():
    table = i18n.load("en").table
    assert table["Будут установлены позднее"] == "Install later"
    src = (ROOT / "gui/src/app/no_model.rs").read_text("utf-8") + (ROOT / "gui/src/model_download.rs").read_text("utf-8")
    ui = (ROOT / "gui/src/setup/ui.rs").read_text("utf-8")
    src += ui[ui.index("const LATER"):ui.index("const STEPS")] + ui[ui.index("fn components"):ui.index("fn no_space")]
    src += ui[ui.index("Screen::Done => {\n                banner"):ui.index("Screen::Remove => {")]
    texts = re.findall(r'"([^"\n]*[А-Яа-яЁё][^"\n]*)"', src)
    for f in ("scripts/Setup.ps1", "scripts/package/Install.ps1"):
        texts += re.findall(r"'([^'\n]*(?:«Сервис»|модель поменьше)[^'\n]*)'", (ROOT / f).read_text("utf-8-sig"))
    assert len(texts) > 30
    assert [t for t in texts if t not in table] == []


def _ps(script, *args, env, ok=True):
    res = subprocess.run(["powershell", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", str(script), *map(str, args)],
                         capture_output=True, timeout=120, env=env)
    out = (res.stdout + res.stderr).decode("oem", "replace")
    assert (res.returncode == 0) == ok, out
    return out


def _read(path):
    return json.loads(path.read_text("utf-8-sig"))


@pytest.fixture
def app(tmp_path):
    root = tmp_path / "app"
    for f in ("scripts/common.ps1", "scripts/hardware.ps1", "scripts/language.ps1", "scripts/Setup.ps1", "scripts/Start.ps1",
              "scripts/Launch.ps1", "config/profiles.json", "config/settings.toml", "config/openjarvis.toml",
              "requirements-voice.lock.txt", "requirements-spk.lock.txt"):
        (root / f).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(ROOT / f, root / f)
    manifest = _read(ROOT / "manifest.json")
    entry = manifest["llm_catalog"][-1]
    for part in ("model", "mmproj"):
        src = tmp_path / f"{part}.bin"
        src.write_bytes(part.encode() * 10)
        entry[part].update(url=src.as_uri(), size=src.stat().st_size, sha256=hashlib.sha256(src.read_bytes()).hexdigest())
    (root / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
    hw = tmp_path / "hw.json"
    hw.write_text(json.dumps({"devices": [], "ram_mib": 16384, "cores": 8, "logical": 16}), encoding="utf-8")
    env = {k: v for k, v in os.environ.items() if not k.startswith("JARVIS_")}
    env.update(JARVIS_ROOT=str(root), JARVIS_LLAMA_PORT="28080", JARVIS_AGENT_PORT="28000", JARVIS_BRIDGE_PORT="28765")
    return root, entry, hw, env


@windows
def test_later_choice_start_and_download(app, tmp_path):
    root, entry, hw, env = app
    setup, start = root / "scripts/Setup.ps1", root / "scripts/Start.ps1"
    code = f". '{root / 'scripts' / 'common.ps1'}'; Save-JarvisModelLater '{root}'"
    subprocess.run(["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", code], check=True, timeout=60, env=env)
    assert _read(root / "config/selected-model.json") == {"later": True}

    out = tmp_path / "plan.json"
    _ps(setup, "-Plan", out, "-SimulateHardware", hw, env=env)
    plan = _read(out)
    assert plan["later"] and plan["no_model"] and not plan["saved_model"]

    _ps(start, "-DryRun", "-NoGui", "-SimulateHardware", hw, env=env, ok=False)
    assert "MODE=none" in _ps(start, "-DryRun", "-NoGui", "-AllowNoModel", "-SimulateHardware", hw, env=env)

    # Запуск из окна поднимает ядро и без модели.
    (root / "vendor/llama.cpp").mkdir(parents=True)
    shutil.copyfile(Path(os.environ["SystemRoot"]) / "System32/whoami.exe", root / "vendor/llama.cpp/llama-server.exe")
    (root / "gui/scripts").mkdir(parents=True)
    (root / "gui/scripts/Start-Bridge.ps1").write_text("Set-Content (Join-Path $env:JARVIS_ROOT 'bridge-up') 1\r\nexit 0\r\n")
    _ps(root / "scripts/Launch.ps1", env=env)
    assert (root / "bridge-up").is_file() and _read(root / "runtime/launch-status.json")["stage"] == "ready"
    assert local_model.not_installed(root / "runtime/launch-plan.json")

    _ps(setup, "-ModelCatalog", out, "-SimulateHardware", hw, env=env)
    models = _read(out)["models"]
    assert sum(m["recommended"] for m in models) == 1 and all(len(m["files"]) == 2 for m in models)

    events = tmp_path / "events.jsonl"
    _ps(setup, "-ModelOnly", "-Model", entry["id"], env={**env, "JARVIS_SETUP_EVENTS": str(events)})
    done = [e["path"] for e in map(json.loads, events.read_text("utf-8").splitlines()) if e.get("state") == "done"]
    assert [Path(p).name for p in done] == [Path(entry[k]["path"]).name for k in ("mmproj", "model")]
    assert _read(root / "config/selected-model.json") == {"path": entry["model"]["path"].replace("/", "\\")}
    assert not (root / "vendor/uv").exists()
