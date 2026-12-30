"""В выпуск не попадают переключатели, отключающие проверки."""

import importlib.util
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def _builder():
    spec = importlib.util.spec_from_file_location("build_package", ROOT / "scripts" / "package" / "build_package.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def test_shipped_sources_have_no_dev_switches():
    b = _builder()
    sources = [ROOT / s for s in b.ALLOW.values()] + list((ROOT / "gui" / "src").rglob("*.rs")) + [ROOT / "gui" / "scripts" / "Apply-Update.ps1"]
    assert not (ROOT / "src" / "jarvis_local" / "devmode.py").exists()
    assert not any(s.startswith("tests/") for s in b.ALLOW.values())
    for path in sources:
        assert not b.DEV_SWITCH.search(path.read_bytes()), path


def test_scan_rejects_dev_switches():
    b = _builder()
    assert b.scan("src/x.py", b"os.environ['JARVIS_DEV_UNGATED']", [], [])
    assert b.scan("gui/dist/elfin.exe", "JARVIS_TEST_MIC".encode("utf-16-le"), [], [])


def test_scan_allows_only_the_exact_bug_address():
    b = _builder()
    addr = b.BUG_ADDRESS
    user, domain = addr.split("@")
    terms = [user]
    assert f'"{addr}"' in (ROOT / "gui" / "src" / "app" / "bug_report.rs").read_text("utf-8")
    for text in (addr, f"<{addr}>", f"mailto:{addr}?subject=x", f"Пишите на {addr}.", f"[{addr}](mailto:{addr})"):
        assert not b.scan("README.txt", text.encode(), terms, []), text
    assert not b.scan("gui/dist/elfin.exe", b"abc" + addr.encode() + b"def", terms, [])
    assert not b.scan("gui/dist/elfin.exe", addr.encode("utf-16-le"), terms, [])
    for text in (user, f"C:/home/{user}", f"{user}@other.org", f"x{addr}", f"x.{addr}", f"{addr}.evil", f"{addr}x", addr.upper()):
        assert b.scan("README.txt", text.encode(), terms, []), text
    assert b.scan("gui/dist/elfin.exe", f"{addr} {user}".encode(), terms, [])
    assert b.scan("gui/dist/elfin.exe", f"{user}@other.org".encode(), terms, [])


def test_environment_switches_are_known():
    """Новая переменная окружения в ядре и клиенте должна быть внесена сюда осознанно."""
    known = {"JARVIS_ROOT", "JARVIS_LANG", "JARVIS_LOCALES", "JARVIS_STT_LANG", "JARVIS_TTS_MODEL",
             "JARVIS_BRIDGE_PORT", "JARVIS_LLAMA_PORT", "JARVIS_AGENT_PORT", "JARVIS_HWND", "JARVIS_SETUP_EVENTS", "JARVIS_ORB_OVERLAY"}
    b = _builder()
    sources = [ROOT / s for s in b.ALLOW.values() if s.endswith(".py")] + list((ROOT / "gui" / "src").rglob("*.rs"))
    found = {m for p in sources for m in re.findall(r"\b(?:JARVIS|ELFIN)_[A-Z0-9_]+\b", p.read_text("utf-8-sig"))}
    assert found <= known, found - known
