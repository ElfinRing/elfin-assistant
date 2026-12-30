"""Ярлыки, запись в списке приложений и удаление. Загрузки Setup.ps1 подменены заглушкой."""

import hashlib
import importlib.util
import json
import re
import subprocess
import sys
from pathlib import Path

import pytest
import sandbox

pytestmark = pytest.mark.skipif(sys.platform != "win32", reason="установщик для Windows")
ROOT = Path(__file__).resolve().parents[1]
KEY = sandbox.KEY


def _builder():
    spec = importlib.util.spec_from_file_location("build_package", ROOT / "scripts" / "package" / "build_package.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def _entry():
    import winreg

    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, KEY) as k:
            return {n: winreg.QueryValueEx(k, n)[0] for n in ("DisplayName", "DisplayVersion", "Publisher", "InstallLocation", "UninstallString")}
    except FileNotFoundError:
        return None


def _put(path, data=b"x"):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)


@pytest.fixture
def pkg(tmp_path):
    b = _builder()
    root = tmp_path / "app"
    sums = []
    for dst, src in b.ALLOW.items():
        if dst.endswith(".py") and dst != "src/jarvis_local/__init__.py":
            continue
        data = sandbox.isolate(dst, b.normalize(dst, (ROOT / src).read_bytes()))
        if dst == "scripts/Setup.ps1":
            data = b"exit 0\r\n"
        _put(root / dst, data)
        sums.append(f"{hashlib.sha256(data).hexdigest()}  {dst}\n")
    for exe in (b.CLIENT, b.SETUP):
        _put(root / exe)
        sums.append(f"{hashlib.sha256(b'x').hexdigest()}  {exe}\n")
    (root / "SHA256SUMS.txt").write_text("".join(sums), "utf-8")
    (tmp_path / "tmp").mkdir()
    env = sandbox.env(tmp_path / "box", TEMP=str(tmp_path / "tmp"), TMP=str(tmp_path / "tmp"))
    env.pop("JARVIS_SETUP_EVENTS", None)

    def run(script, *args):
        res = subprocess.run(["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", str(root / "scripts" / script), *args],
                             capture_output=True, timeout=120, env=env, cwd=tmp_path)
        assert res.returncode == 0, res.stdout.decode("oem", "replace") + res.stderr.decode("oem", "replace")

    yield root, tmp_path / "box", run, b.VERSION
    if _entry():
        import winreg

        winreg.DeleteKey(winreg.HKEY_CURRENT_USER, KEY)


def _fill(root):
    for f in ("models/m.gguf", "runtime/chats/1.json", "memory/m.db", "vendor/uv/uv.exe", ".venv-voice/a", "gui/dist/ui-prefs.json"):
        _put(root / f)


def test_install_registers_and_uninstall_keeps_data(pkg):
    root, box, run, version = pkg
    run("Install.ps1", "-Quiet", "-Language", "en")
    links = [box / "Desktop" / "ELFIN.lnk", box / "StartMenu" / "ELFIN.lnk"]
    assert all(p.is_file() for p in links)
    e = _entry()
    assert (e["DisplayName"], e["DisplayVersion"], e["Publisher"]) == ("ELFIN", version, "Ilya Ring")
    assert e["UninstallString"] == f'"{root / "elfin-uninstall.exe"}" --uninstall'
    _fill(root)
    run("Uninstall.ps1", "-DryRun")
    assert _entry() and (root / "vendor").is_dir()
    run("Uninstall.ps1")
    assert _entry() is None and not any(p.exists() for p in links)
    assert not (root / "vendor").exists() and not (root / "gui/dist/elfin.exe").exists() and not (root / "elfin-uninstall.exe").exists()
    for f in ("models/m.gguf", "runtime/chats/1.json", "memory/m.db", "gui/dist/ui-prefs.json", "config/language.json"):
        assert (root / f).is_file(), f


def test_single_shortcut_and_full_removal(pkg):
    root, box, run, _ = pkg
    run("Install.ps1", "-Quiet", "-Language", "ru", "-DesktopShortcut", "no", "-StartMenuShortcut", "yes", "-Autostart", "yes")
    assert not (box / "Desktop" / "ELFIN.lnk").exists()
    assert (box / "StartMenu" / "ELFIN.lnk").is_file() and (box / "Startup" / "Elfin.lnk").is_file()
    _fill(root)
    run("Uninstall.ps1", "-RemoveModels", "-RemoveData")
    assert _entry() is None and not list(box.rglob("*.lnk")) and not root.exists()


def test_later_choice_is_kept(pkg):
    root, _, run, _ = pkg
    _put(root / "scripts/Setup.ps1", b"[IO.File]::WriteAllText((Join-Path $env:JARVIS_ROOT 'args.txt'), ($args -join ' ')); exit 0\r\n")
    _put(root / "config/selected-model.json", b'{"later": true}')
    quiet = ("Install.ps1", "-Quiet", "-Language", "ru", "-DesktopShortcut", "no", "-StartMenuShortcut", "no")
    run(*quiet)
    assert "-SkipModels" in (root / "args.txt").read_text()
    run(*quiet, "-Model", "auto")
    assert "-SkipModels" not in (root / "args.txt").read_text()


def test_self_extracting_format():
    b = _builder()
    files = {"locales/en.json": b"{}", "Прочти меня.txt": b"text" * 100, "empty": b"", b.SETUP: b"MZ stub"}
    built = b.pack_sfx(b"MZ stub", files)
    assert built.startswith(b"MZ stub") and built.endswith(b.SFX_MAGIC) and len(built) % 8 == 0
    assert b.unpack_sfx(built) == files
    assert b.unpack_sfx(b.pack_sfx(b"MZ", {"empty": b""})) == {"empty": b""}
    with pytest.raises(ValueError):
        b.unpack_sfx(built[:30] + bytes([built[30] ^ 1]) + built[31:])


def test_setup_strings_translated():
    from jarvis_local import i18n

    table = i18n.load("en").table
    src = "".join((ROOT / "gui/src/setup" / f).read_text("utf-8").split("#[cfg(test)]")[0] for f in ("sfx.rs", "splash.rs", "main.rs"))
    texts = [re.sub(r"\{[^}]*\}", "{0}", t, count=1) for t in re.findall(r'"([^"\n]*[А-Яа-яЁё][^"\n]*)"', src)]
    assert len(texts) > 20
    assert [t for t in texts if t not in table] == []
    # Запасные переводы для повреждённого файла совпадают с языковым пакетом.
    ru, en = json.loads((ROOT / "gui/src/setup/fallback.json").read_text("utf-8"))
    spare = en["strings"]["setup"]
    assert ru["id"] == "ru" and all(table[k] == v for k, v in spare.items())
    own = "".join((ROOT / "gui/src/setup" / f).read_text("utf-8").split("#[cfg(test)]")[0] for f in ("sfx.rs", "splash.rs"))
    assert [t for t in re.findall(r'"([^"\n]*[А-Яа-яЁё][^"\n]*)"', own) if t not in spare] == []


def _setup_exe():
    for d in ("dist-package", "gui/target/release", "gui/target/debug"):
        exe = ROOT / d / "elfin-setup.exe"
        if exe.is_file() and b"ElfinSetup-" in exe.read_bytes():
            return exe.read_bytes()
    pytest.skip("установщик не собран")


def test_self_extracting_quiet_install(pkg, tmp_path):
    stub = _setup_exe()
    root, box, _, version = pkg
    b = _builder()
    files = {f.relative_to(root).as_posix(): f.read_bytes() for f in root.rglob("*") if f.is_file()}
    exe = tmp_path / "Elfin-Setup.exe"
    exe.write_bytes(b.pack_sfx(stub, files))
    temp = tmp_path / "tmp"
    env = sandbox.env(box, TEMP=str(temp), TMP=str(temp))

    def run(*args, path=exe):
        return subprocess.run([str(path), *map(str, args)], capture_output=True, timeout=120, env=env, cwd=tmp_path).returncode

    assert run("--extract", tmp_path / "out") == 0
    assert (tmp_path / "out" / "Прочти меня.txt").read_bytes() == files["Прочти меня.txt"]
    assert run("--extract", tmp_path / "out") == 2

    target, log = tmp_path / "installed", tmp_path / "install.log"
    assert run("--quiet", "--target", target, "--lang", "ru", "--typo", "--log", log) == 1
    assert "--typo" in log.read_text("utf-8") and not target.exists()
    assert run("/S", f"/D={target}", "--lang", "ru", "--no-desktop-shortcut", "--log", log) == 0, log.read_text("utf-8")
    assert "Готово" in log.read_text("utf-8")
    assert json.loads((target / "config/language.json").read_text("utf-8-sig"))["language"] == "ru"
    assert (target / b.CLIENT).is_file() and _entry()["DisplayVersion"] == version
    assert not (box / "Desktop" / "ELFIN.lnk").exists() and (box / "StartMenu" / "ELFIN.lnk").is_file()
    assert not list(temp.glob("ElfinSetup-*"))

    data = bytearray(exe.read_bytes())
    data[len(stub) + 10] ^= 1
    broken = tmp_path / "broken.exe"
    broken.write_bytes(data)
    assert run("--extract", tmp_path / "out", "--lang", "en", "--log", log) == 2 and "empty or new folder" in log.read_text("utf-8")
    for lang, word in (("en", "damaged"), ("ru", "повреждён")):
        assert run("--check", tmp_path / "r.json", "--lang", lang, path=broken) == 1
        assert word in json.loads((tmp_path / "r.json").read_text("utf-8"))["error"]
