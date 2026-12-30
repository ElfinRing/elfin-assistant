"""Установка обновления: замена файлов программы, сохранность данных и откат."""

import hashlib
import importlib.util
import json
import re
import subprocess
import sys
from pathlib import Path

import pytest
import sandbox

pytestmark = pytest.mark.skipif(sys.platform != "win32", reason="обновление для Windows")
ROOT = Path(__file__).resolve().parents[1]
HELPER = ROOT / "gui" / "scripts" / "Apply-Update.ps1"
KEY = sandbox.KEY
DATA = ["models/m.gguf", "runtime/chats/1.json", "memory/m.db", "secure/k.dpapi", "skills/s.json", "documents/d.txt",
        "vendor/uv/uv.exe", ".venv-voice/a", "gui/dist/ui-prefs.json", "config/selected-model.json", "config/updates.json", "my-notes.txt"]


def _builder():
    spec = importlib.util.spec_from_file_location("build_package", ROOT / "scripts" / "package" / "build_package.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def _files(version, **extra):
    b = _builder()
    files = {n: sandbox.isolate(n, b.normalize(n, (ROOT / b.ALLOW[n]).read_bytes())) for n in ("scripts/common.ps1", "scripts/registration.ps1", "scripts/Update-Components.ps1")}
    files.update({
        "gui/dist/elfin.exe": f"exe {version}".encode(),
        "elfin-setup.exe": f"setup {version}".encode(),
        "src/jarvis_local/__init__.py": f'__version__ = "{version}"\n'.encode(),
        "manifest.json": json.dumps({"uv": {"sha256": "a"}, "llama_cpp": {"sha256": "b"}, "openjarvis": {"commit": "c"}, "models": {}}).encode(),
        "requirements-voice.lock.txt": b"a==1\n",
        "config/settings.toml": f"# {version}\n".encode(),
        "config/profiles.json": f'{{"v": "{version}"}}'.encode(),
        "scripts/Stop.ps1": b"exit 0\r\n",
        "Прочти меня.txt": version.encode(),
    })
    files.update({k.replace("__", "/"): v for k, v in extra.items()})
    return files


def _sums(files):
    return "".join(f"{hashlib.sha256(d).hexdigest()}  {n}\n" for n, d in sorted(files.items())).encode()


def _put(path, data=b"mine"):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)


def _ps(script, *args, env=None):
    return subprocess.run(["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", str(script), *map(str, args)],
                          capture_output=True, timeout=120, env=env).returncode


def _json(path):
    return json.loads(path.read_text("utf-8-sig"))


class App:
    def __init__(self, tmp):
        self.root = tmp / "app dir"
        self.work = self.root / "downloads" / "update"
        self.env = sandbox.env(tmp / "box", JARVIS_ROOT=str(self.root))
        files = _files("0.1.0", **{"src__jarvis_local__old.py": b"old", "src__jarvis_local__edited.py": b"old"})
        for n, d in files.items():
            _put(self.root / n, d)
        _put(self.root / "SHA256SUMS.txt", _sums(files))
        for n in DATA:
            _put(self.root / n)
        _put(self.root / "config/settings.toml", b"# edited by user\n")
        _put(self.root / "src/jarvis_local/edited.py", b"mine")

    def prepare(self, files, version="0.2.0", sums=None, extra=None):
        self.work.mkdir(parents=True, exist_ok=True)
        content = {**files, "SHA256SUMS.txt": sums if sums is not None else _sums(files), **(extra or {})}
        return self.run_prepare(_builder().pack_sfx(b"MZ stub", content, version), version)

    def run_prepare(self, data, version="0.2.0"):
        self.work.mkdir(parents=True, exist_ok=True)
        package = self.work / "package.exe"
        package.write_bytes(data)
        return _ps(HELPER, "-Prepare", "-Root", self.root, "-Package", package, "-Version", version, env=self.env)

    def apply(self, version="0.2.0"):
        return _ps(HELPER, "-Apply", "-Root", self.root, "-Version", version, "-NoLaunch", env=self.env)

    def read(self, n):
        return (self.root / n).read_bytes()


@pytest.fixture
def app(tmp_path):
    yield App(tmp_path)
    import winreg

    try:
        winreg.DeleteKey(winreg.HKEY_CURRENT_USER, KEY)
    except FileNotFoundError:
        pass


def test_update_keeps_user_data(app):
    import winreg

    new = _files("0.2.0", **{"src__jarvis_local__new.py": b"new", "config__new.json": b"{}", "locales__en.json": b"{}", "empty.txt": b""})
    assert app.prepare(new) == 0
    assert app.read("gui/dist/elfin.exe") == b"exe 0.1.0" and _json(app.work / "ready.json")["version"] == "0.2.0"
    assert app.apply() == 0, (app.root / "logs/update.log").read_text("utf-8", "replace")
    assert app.read("gui/dist/elfin.exe") == b"exe 0.2.0" and app.read("elfin-uninstall.exe") == b"setup 0.2.0"
    assert app.read("src/jarvis_local/new.py") == b"new" and app.read("config/new.json") == b"{}"
    assert app.read("Прочти меня.txt") == b"0.2.0" and app.read("SHA256SUMS.txt") == _sums(new)
    assert not (app.root / "src/jarvis_local/old.py").exists() and app.read("src/jarvis_local/edited.py") == b"mine"
    assert app.read("config/settings.toml") == b"# edited by user\n"
    assert app.read("config/profiles.json") == b'{"v": "0.2.0"}'
    assert all(app.read(n) == b"mine" for n in DATA)
    assert _json(app.root / "config/update-result.json") == {"ok": True, "version": "0.2.0", "components": False}
    assert not (app.work / "stage").exists() and not (app.work / "backup").exists() and not (app.work / "package.exe").exists()
    with winreg.OpenKey(winreg.HKEY_CURRENT_USER, KEY) as k:
        assert winreg.QueryValueEx(k, "DisplayVersion")[0] == "0.2.0"


def test_bad_packages_are_rejected(app):
    good = _files("0.2.0")
    cases = [
        (dict(files=good, sums=_sums({**good, "gui/dist/elfin.exe": b"other"})), "hash"),
        (dict(files=good, version="0.3.0"), "version"),
        (dict(files={**good, "models/m.gguf": b"x"}), "path"),
        (dict(files=good, extra={"../evil.txt": b"x"}), "path"),
        (dict(files=good, extra={"unlisted.dll": b"x"}), "package"),
        (dict(files={k: v for k, v in good.items() if k != "gui/dist/elfin.exe"}), "package"),
    ]
    for kwargs, code in cases:
        assert app.prepare(**kwargs) == 1
        assert _json(app.work / "error.json")["code"] == code
        assert not (app.work / "ready.json").exists() and not (app.work / "stage").exists()
    assert not (app.work / "evil.txt").exists()
    built = _builder().pack_sfx(b"MZ stub", {**good, "SHA256SUMS.txt": _sums(good)}, "0.2.0")
    broken = built[:20] + bytes([built[20] ^ 1]) + built[21:]
    for data, code in ((b"PK" + bytes(200), "package"), (built[:-1], "package"), (broken, "hash")):
        assert app.run_prepare(data) == 1
        assert _json(app.work / "error.json")["code"] == code


def test_failed_update_rolls_back(app):
    # Папка на месте нового файла не даёт его записать.
    _put(app.root / "zz/blocked/inner", b"mine")
    before = app.read("SHA256SUMS.txt")
    assert app.prepare(_files("0.2.0", **{"zz__blocked": b"x"})) == 0
    assert app.apply() == 1
    assert _json(app.root / "config/update-result.json")["ok"] is False
    assert app.read("gui/dist/elfin.exe") == b"exe 0.1.0" and app.read("SHA256SUMS.txt") == before
    assert app.read("src/jarvis_local/old.py") == b"old" and not (app.work / "backup").exists()


def test_source_checkout_is_refused(app):
    _put(app.root / "gui/Cargo.toml")
    assert app.prepare(_files("0.2.0")) == 1 and app.apply() == 2
    assert not (app.root / "config/update-result.json").exists()


def test_changed_components(app):
    _put(app.root / "vendor/llama.cpp/llama-server.exe", b"old")
    manifest = json.loads(app.read("manifest.json"))
    manifest["llama_cpp"]["sha256"] = "changed"
    fail = b"New-Item -ItemType Directory -Force (Join-Path $env:JARVIS_ROOT 'vendor\\llama.cpp') | Out-Null; exit 1\r\n"
    new = _files("0.2.0", **{"manifest.json": json.dumps(manifest).encode(), "scripts__Setup.ps1": fail})
    assert app.prepare(new) == 0 and app.apply() == 0
    marker = app.root / "config/update-components.json"
    assert _json(marker)["replace"] == ["llama.cpp"]
    script = app.root / "scripts/Update-Components.ps1"
    assert _ps(script, env=app.env) == 1
    assert marker.exists() and app.read("vendor/llama.cpp/llama-server.exe") == b"old"
    _put(app.root / "scripts/Setup.ps1", b"$d = Join-Path $env:JARVIS_ROOT 'vendor\\llama.cpp'; New-Item -ItemType Directory -Force $d | Out-Null; [IO.File]::WriteAllText(\"$d\\llama-server.exe\", 'new'); exit 0\r\n")
    assert _ps(script, env=app.env) == 0
    assert not marker.exists() and app.read("vendor/llama.cpp/llama-server.exe") == b"new"
    assert not (app.root / "vendor/llama.cpp.prev").exists() and app.read("vendor/uv/uv.exe") == b"mine"


def test_update_strings_translated():
    from jarvis_local import i18n

    b = _builder()
    assert all(b.FORBIDDEN.search(f"config/{n}.json") for n in ("updates", "update-result", "update-components"))
    table = i18n.load("en").table
    src = (ROOT / "gui/src/app/updates.rs").read_text("utf-8") + (ROOT / "gui/src/update.rs").read_text("utf-8").split("#[cfg(test)]")[0]
    texts = re.findall(r'"([^"\n]*[А-Яа-яЁё][^"\n]*)"', src)
    texts += re.findall(r"'([^'\n]*компоненты[^'\n]*)'", (ROOT / "scripts/Launch.ps1").read_text("utf-8-sig"))
    assert len(texts) > 50
    assert [t for t in texts if t not in table] == []
