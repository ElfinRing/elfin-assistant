import importlib.util
import re
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def _builder():
    spec = importlib.util.spec_from_file_location("build_package", ROOT / "scripts" / "package" / "build_package.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def test_notices_cover_dependencies():
    b = _builder()
    assert b.NOTICES in b.ALLOW
    raw = (ROOT / b.NOTICES).read_bytes()
    b.check_notices(raw)
    index, body = raw.decode("utf-8").split("6. License texts\n=")
    parts = re.split(r"\n-{78}\n\[(\d+)\] Used by:.*\n-{78}\n\n", body)
    texts = {int(n): t for n, t in zip(parts[1::2], parts[2::2])}
    entries = {}
    for e in index.split("### ")[1:]:
        refs = [int(n) for n in re.findall(r"(?m)^Text: \[(\d+)\]", e)]
        assert refs and all(r in texts for r in refs), e
        assert max(len(texts[r]) for r in refs) > 150, e
        entries[e.split("\n")[0]] = e
    for font in ("Hack Regular", "Noto Emoji", "Ubuntu Light", "emoji-icon-font"):
        assert font in entries
    locked = {f"{p['name']} {p['version']}" for p in tomllib.loads((ROOT / "gui" / "Cargo.lock").read_text("utf-8"))["package"]}
    crates = re.findall(r"(?m)^### (.+)$", index.split("2. Rust libraries built into elfin.exe\n=")[1].split("3. Rust standard library\n=")[0])
    assert len(crates) > 100 and set(crates) <= locked
    for lock in ("requirements-voice.lock.txt", "requirements-spk.lock.txt"):
        for name, ver in re.findall(r"(?m)^([A-Za-z0-9_.-]+)==(\S+)", (ROOT / lock).read_text("utf-8")):
            assert f"{re.sub(r'[-_.]+', '-', name).lower()} {ver}" in entries
