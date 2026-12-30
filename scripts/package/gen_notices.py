"""Собирает THIRD-PARTY-NOTICES.txt: тексты лицензий библиотек и шрифтов.

Запуск после изменения gui\\Cargo.lock или lock-файлов Python:
    .venv-voice\\Scripts\\python.exe scripts\\package\\gen_notices.py

Тексты берутся из исходников crate в кэше cargo и из установленных окружений Python.
Для пакетов, которые поставляются без файла лицензии, тексты из их репозиториев
лежат в scripts\\package\\licenses.
"""

from __future__ import annotations

import hashlib
import html
import importlib.metadata as md
import json
import os
import re
import shutil
import struct
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
EXTRA = Path(__file__).resolve().parent / "licenses"
OUT = ROOT / "THIRD-PARTY-NOTICES.txt"
TARGET = "x86_64-pc-windows-msvc"
LOCKS = ("gui/Cargo.lock", "requirements-voice.lock.txt", "requirements-spk.lock.txt", "uv.lock.openjarvis")
PY_ENVS = (("requirements-voice.lock.txt", ".venv-voice"), ("requirements-spk.lock.txt", ".venv-spk"),
           ("uv.lock.openjarvis", "vendor/OpenJarvis/.venv"))
LIC_RE = re.compile(r"licen[sc]e|copying|copyright|notice|unlicense|patents", re.I)
SKIP_DIRS = {"tests", "test", "benches", "examples", "sqlcipher", "fonts", ".github"}
FONTS = (
    ("Hack Regular", "Hack-Regular.ttf", "Hack-Regular.txt", "MIT AND Bitstream-Vera"),
    ("Noto Emoji", "NotoEmoji-Regular.ttf", "OFL.txt", "OFL-1.1"),
    ("Ubuntu Light", "Ubuntu-Light.ttf", "UFL.txt", "Ubuntu-font-1.0"),
    ("emoji-icon-font", "emoji-icon-font.ttf", "emoji-icon-font-mit-license.txt", "MIT"),
)
SYNTECT = {
    "Packages__LICENSE": ("Sublime Text Packages (syntax definitions)", "https://github.com/sublimehq/Packages"),
    "Packages__Rust__LICENSE.txt": ("Sublime Text Packages: Rust", "https://github.com/sublimehq/Packages/tree/master/Rust"),
    "InspiredGitHub__LICENSE": ("InspiredGitHub theme", "https://github.com/sethlopezme/InspiredGitHub.tmtheme"),
    "Solarized__LICENSE": ("Solarized theme", "https://github.com/braver/Solarized"),
    "spacegray__LICENSE": ("Spacegray theme", "https://github.com/kkga/spacegray"),
}
CLASSIFIERS = {"MIT License": "MIT", "Apache Software License": "Apache-2.0", "BSD License": "BSD-3-Clause",
               "Mozilla Public License 2.0 (MPL 2.0)": "MPL-2.0", "ISC License (ISCL)": "ISC"}
BAR = "=" * 78


def lock_digest() -> str:
    h = hashlib.sha256()
    for name in LOCKS:
        h.update((ROOT / name).read_bytes().replace(b"\r\n", b"\n"))
    return h.hexdigest()


def read(path: Path) -> str:
    raw = path.read_bytes()
    try:
        text = raw.decode("utf-8-sig")
    except UnicodeDecodeError:
        text = raw.decode("cp1252", "replace")
    return clean(text)


def clean(text: str) -> str:
    text = text.replace("\r\n", "\n").replace("\r", "\n").replace("\x0c", "\n")
    return "\n".join(line.rstrip() for line in text.split("\n")).strip("\n")


def tool(name: str) -> str:
    found = shutil.which(name)
    if found:
        return found
    home = Path(os.environ.get("CARGO_HOME") or Path.home() / ".cargo")
    return str(home / "bin" / f"{name}.exe")


def run(*cmd: str) -> str:
    return subprocess.run([tool(cmd[0]), *cmd[1:]], cwd=ROOT / "gui", capture_output=True, check=True).stdout.decode("utf-8")


class Texts:
    """Одинаковые тексты печатаются один раз."""

    def __init__(self):
        self.items: dict[str, dict] = {}

    def add(self, text: str, user: str) -> int:
        key = " ".join(text.split())
        item = self.items.setdefault(key, {"n": len(self.items) + 1, "text": text, "users": []})
        if user not in item["users"]:
            item["users"].append(user)
        return item["n"]


def is_apache_stub(text: str) -> bool:
    return "apache.org/licenses/LICENSE-2.0" in text and "TERMS AND CONDITIONS" not in text.upper() and len(text) < 1500


def spdx(ident: str, holder: str = "") -> str:
    path = EXTRA / "spdx" / f"{ident}.txt"
    if not path.is_file():
        raise SystemExit(f"Нет текста лицензии {ident} в {EXTRA / 'spdx'}")
    text = read(path)
    if holder:
        text = re.sub(r"<year> <[^>]+>", holder, text)
    return text


def with_full_apache(docs: list[tuple[str, str]]) -> list[tuple[str, str]]:
    if any(is_apache_stub(t) for _, t in docs) and not any("TERMS AND CONDITIONS FOR USE" in t.upper() for _, t in docs):
        docs = [*docs, ("Apache-2.0 (full text)", spdx("Apache-2.0"))]
    return docs


def entry(texts: Texts, title: str, fields: list[tuple[str, str]], docs: list[tuple[str, str]]) -> str:
    if not docs:
        raise SystemExit(f"Нет текста лицензии: {title}")
    lines = [f"### {title}"] + [f"{k}: {v}" for k, v in fields if v]
    lines += [f"Text: [{texts.add(t, title)}] {name}" for name, t in docs]
    return "\n".join(lines)


# ---------- Rust ----------

def crates() -> list[dict]:
    meta = json.loads(run("cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", TARGET))
    by_key = {(p["name"], p["version"]): p for p in meta["packages"]}
    tree = run("cargo", "tree", "--locked", "-e", "normal,no-proc-macro", "--target", TARGET, "--prefix", "none", "-f", "{p}")
    keys = sorted({m.groups() for m in re.finditer(r"(?m)^(\S+) v(\S+)", tree)})
    return [by_key[k] for k in keys if by_key[k]["id"] != meta["resolve"]["root"]]


def crate_docs(p: dict) -> tuple[list[tuple[str, str]], str]:
    d = Path(p["manifest_path"]).parent
    found: list[Path] = []
    for f in sorted(d.rglob("*")):
        rel = f.relative_to(d)
        if not f.is_file() or f.suffix in {".rs", ".toml", ".py", ".c", ".h"} or SKIP_DIRS & set(rel.parts[:-1]):
            continue
        if LIC_RE.search(f.name) or any(LIC_RE.fullmatch(x.rstrip("sS")) or x.lower() in {"licenses", "license"} for x in rel.parts[:-1]):
            found.append(f)
    if p.get("license_file") and (d / p["license_file"]).is_file() and d / p["license_file"] not in found:
        found.append(d / p["license_file"])
    docs = [(f.relative_to(d).as_posix(), read(f)) for f in found]
    # Ссылки внутри архива crate иногда распаковываются как строка с путём.
    docs = [(n, t) for n, t in docs if t.strip() and not re.fullmatch(r"\S+", t.strip())]
    origin = ""
    if not docs:
        m = re.match(r"https?://github\.com/([^/]+)/([^/]+)", p.get("repository") or "")
        folder = EXTRA / "crates" / f"{m.group(1)}__{m.group(2).removesuffix('.git')}" if m else None
        if folder and folder.is_dir():
            docs = [(f.name, read(f)) for f in sorted(folder.iterdir())]
            if p.get("license") == "Apache-2.0":
                docs = [(n, t) for n, t in docs if "MIT" not in n.upper()]
            origin = "license text taken from the upstream repository"
    if not docs:
        holder = ", ".join(re.sub(r"\s*<[^>]*>", "", a) for a in p.get("authors") or []) or f"the {p['name']} authors"
        ids = [i for i in re.findall(r"[A-Za-z0-9.+-]+", p.get("license") or "") if i not in {"OR", "AND", "WITH"}]
        docs = [(i, spdx(i, holder)) for i in ids]
        origin = "the project ships no license file; standard text of the declared license"
    return with_full_apache(docs), origin


def font_copyright(path: Path) -> str:
    b = path.read_bytes()
    for i in range(struct.unpack(">H", b[4:6])[0]):
        tag, _, off, _ = struct.unpack(">4sIII", b[12 + 16 * i:28 + 16 * i])
        if tag == b"name":
            _, count, strings = struct.unpack(">HHH", b[off:off + 6])
            for j in range(count):
                pid, _, _, nid, ln, o = struct.unpack(">6H", b[off + 6 + 12 * j:off + 18 + 12 * j])
                if pid == 3 and nid == 0:
                    return b[off + strings + o:off + strings + o + ln].decode("utf-16-be")
    return ""


def std_section(texts: Texts) -> list[str]:
    sysroot = Path(run("rustc", "--print", "sysroot").strip())
    version = run("rustc", "--version").split()[1]
    page = (sysroot / "share" / "doc" / "rust" / "COPYRIGHT-library.html").read_text("utf-8")
    tree, _, deps = page.partition('id="out-of-tree-dependencies"')
    plain = lambda s: " ".join(html.unescape(re.sub(r"<[^>]+>", "", s)).split())
    notes = []
    for block in re.findall(r"<b>File/Directory:</b>(.*?)(?=<b>File/Directory:</b>|$)", tree, re.S):
        lic = re.search(r"<b>License:</b>(.*?)</p>", block, re.S)
        lic = plain(lic.group(1)) if lic else ""
        if lic in {"", "Apache-2.0 OR MIT"}:
            continue
        where = plain(block.split("</p>")[0]) or "compiler-builtins"
        if "fuchsia" in where:
            continue
        owners = "; ".join(plain(c) for c in re.findall(r"<b>Copyright:</b>(.*?)</p>", block, re.S))
        notes.append((where, lic, owners))
    docs = [("MIT", spdx("MIT", "The Rust Project Developers")), ("Apache-2.0", spdx("Apache-2.0"))]
    for ident in sorted({i for _, lic, _ in notes for i in re.findall(r"[A-Za-z0-9.+-]+", lic)} - {"OR", "AND", "WITH", "MIT", "Apache-2.0"}):
        docs.append((ident, spdx(ident)))
    out = [entry(texts, f"Rust standard library {version}", [("License", "MIT OR Apache-2.0"),
                 ("Copyright", "The Rust Project Developers (https://thanks.rust-lang.org)"),
                 ("Source", "https://github.com/rust-lang/rust"),
                 *[("Exception", f"{w}: {lic}" + (f" ({o})" if o else "")) for w, lic, o in notes]], docs)]
    # Из общего списка берутся только библиотеки, собранные для этой платформы.
    built = {re.match(r"lib(.+)-[0-9a-f]+\.rlib", f.name).group(1) for f in (sysroot / "lib" / "rustlib" / TARGET / "lib").glob("*.rlib")} - {"getopts"}
    latest = {}
    for chunk in deps.split("<h3>")[1:]:
        m = re.search(r"([\w.-]+?)-(\d[^<]*)</h3>", chunk)
        if m and m.group(1).replace("-", "_") in built:
            latest[m.group(1)] = (m.group(2), chunk)
    for name, (ver, chunk) in sorted(latest.items()):
        field = lambda k: plain((re.search(rf"<b>{k}:</b>(.*?)</p>", chunk, re.S) or [None, ""])[1])
        docs = [(plain(n), clean(html.unescape(t))) for n, t in re.findall(r"<summary><code>(.*?)</code></summary>\s*<pre>(.*?)</pre>", chunk, re.S)]
        if not docs:
            docs = [(i, spdx(i, field("Authors") or f"the {name} authors")) for i in re.findall(r"[A-Za-z0-9.+-]+", field("License")) if i not in {"OR", "AND", "WITH"}]
        out.append(entry(texts, f"{name} {ver}", [("License", field("License")), ("Source", field("URL"))], with_full_apache(docs)))
    return out


# ---------- Python ----------

def norm(name: str) -> str:
    return re.sub(r"[-_.]+", "-", name).lower()


def py_license(meta) -> str:
    if meta.get("License-Expression"):
        return meta["License-Expression"]
    lic = (meta.get("License") or "").strip()
    classes = [c.split("::")[-1].strip() for c in meta.get_all("Classifier") or [] if c.startswith("License ::")]
    if lic and lic.upper() != "UNKNOWN" and len(lic) <= 120 and "\n" not in lic:
        return lic
    return ", ".join(c for c in classes if c != "OSI Approved") or "see text"


def py_docs(dist, name: str) -> tuple[list[tuple[str, str]], str]:
    extra = EXTRA / "python" / f"{name}.txt"
    if extra.is_file():
        return with_full_apache([("LICENSE", read(extra))]), "license text taken from the upstream project"
    docs, nested = [], 0
    for f in sorted(dist.files or [], key=str):
        parts = Path(str(f)).parts
        path = Path(dist.locate_file(f))
        if not parts or not path.is_file() or path.suffix in {".py", ".pyc", ".pyd"}:
            continue
        if parts[0].endswith(".dist-info"):
            rel = parts[1:]
            if rel and rel[0] in {"licenses", "license"} and len(rel) > 1:
                rel = rel[1:]
            elif not LIC_RE.search(parts[-1]):
                continue
            if re.match(r"authors", parts[-1], re.I):
                continue
            if len(rel) > 1 and rel[0].upper() != "LICENSES":
                nested += 1
                continue
            docs.append(("/".join(rel), read(path)))
        elif len(parts) == 2 and re.fullmatch(r"licen[sc]e(\.txt|\.md)?", parts[1], re.I):
            docs.append(("/".join(parts), read(path)))
    docs = [(n, t) for n, t in docs if t.strip()]
    origin = f"{nested} more license files of bundled dependencies are installed with the package" if nested else ""
    if not docs:
        lic = (dist.metadata.get("License") or "").strip()
        if len(lic) > 300:
            docs = [("LICENSE (from package metadata)", clean(lic))]
        else:
            declared = py_license(dist.metadata)
            ident = CLASSIFIERS.get(declared, declared)
            docs = [(ident, spdx(ident, dist.metadata.get("Author") or f"the {name} authors"))]
            origin = "the package ships no license file; standard text of the declared license"
    return with_full_apache(docs), origin


def py_section(texts: Texts) -> list[str]:
    seen: dict[tuple[str, str], tuple] = {}
    for lock, env in PY_ENVS:
        site = ROOT / env / "Lib" / "site-packages"
        installed = {norm(d.metadata["Name"]): d for d in md.distributions(path=[str(site)])}
        if lock.endswith(".txt"):
            wanted = {norm(m.group(1)): m.group(2) for m in re.finditer(r"(?m)^([A-Za-z0-9_.-]+)==(\S+)", read(ROOT / lock))}
        else:
            # uv.lock перечисляет все дополнения; берутся пакеты, которые ставит установщик.
            locked = {norm(p["name"]) for p in tomllib.loads(read(ROOT / lock))["package"]}
            wanted = {n: d.version for n, d in installed.items() if n in locked}
        if not installed:
            raise SystemExit(f"Нет окружения {env}")
        for name, ver in wanted.items():
            dist = installed.get(name)
            if dist is None or dist.version != ver:
                raise SystemExit(f"В {env} нет {name} {ver}")
            seen.setdefault((name, ver), (dist, []))[1].append(env)
    out = []
    for (name, ver), (dist, envs) in sorted(seen.items()):
        docs, origin = py_docs(dist, name)
        source = "https://github.com/open-jarvis/OpenJarvis" if name == "openjarvis" else "https://pytorch.org" if "+" in ver else f"https://pypi.org/project/{name}/"
        out.append(entry(texts, f"{name} {ver}", [("License", py_license(dist.metadata)), ("Source", source),
                                                  ("Installed in", ", ".join(envs)), ("Note", origin)], docs))
    return out


def section(title: str, intro: str, body: list[str]) -> str:
    return f"{BAR}\n{title}\n{BAR}\n\n{intro}\n\n" + "\n\n".join(body)


def main() -> int:
    sys.stdout.reconfigure(encoding="utf-8")
    texts = Texts()
    pkgs = crates()
    fonts, rust, other = [], [], []
    for p in pkgs:
        if p["name"] == "epaint_default_fonts":
            folder = Path(p["manifest_path"]).parent / "fonts"
            if {f.name for f in folder.glob("*.[ot]tf")} != {f for _, f, _, _ in FONTS}:
                raise SystemExit("Набор встроенных шрифтов изменился, обновите FONTS")
            for name, font, lic, ident in FONTS:
                fonts.append(entry(texts, name, [("File", font), ("License", ident), ("Notice", font_copyright(folder / font)),
                                                 ("Bundled by", f"{p['name']} {p['version']}")], [(lic, read(folder / lic))]))
    for p in pkgs:
        title = f"{p['name']} {p['version']}"
        docs, origin = crate_docs(p)
        fields = [("License", p.get("license") or "see text"), ("Source", p.get("repository") or f"https://crates.io/crates/{p['name']}"), ("Note", origin)]
        if "MPL" in (p.get("license") or ""):
            fields.append(("Source code", f"https://crates.io/crates/{p['name']}/{p['version']}"))
        rust.append(entry(texts, title, fields, docs))
        if p["name"] == "libsqlite3-sys":
            other.append(entry(texts, "SQLite", [("License", "public domain"), ("Source", "https://sqlite.org/copyright.html"), ("Bundled by", title)],
                               [("SQLite dedication", "The author disclaims copyright to this source code.  In place of\na legal notice, here is a blessing:\n\n"
                                 "   May you do good and not evil.\n   May you find forgiveness for yourself and forgive others.\n   May you share freely, never taking more than you give.")]))
        if p["name"] == "syntect":
            for f, (name, url) in SYNTECT.items():
                other.append(entry(texts, name, [("Source", url), ("Bundled by", title)], [("LICENSE", read(EXTRA / "syntect" / f))]))
    other.append(entry(texts, "Natural Earth", [("License", "public domain"), ("Source", "https://www.naturalearthdata.com/about/terms-of-use/"),
                                                ("Used for", "land mask of the globe in elfin.exe")],
                       [("LICENSE-NaturalEarth.txt", read(ROOT / "gui" / "assets" / "LICENSE-NaturalEarth.txt"))]))
    std = std_section(texts)
    py = py_section(texts)

    head = f"""ELFIN third-party notices
{BAR}

ELFIN itself is licensed under the Apache License 2.0 (see LICENSE and NOTICE).
This file lists third-party software and fonts together with their licenses.
Each entry refers to numbered license texts in the last section.

Сторонние компоненты ELFIN. Каждая запись ссылается на пронумерованные тексты
лицензий в последнем разделе.

Contents
1. Fonts built into elfin.exe ({len(fonts)})
2. Rust libraries built into elfin.exe ({len(rust)})
3. Rust standard library ({len(std)})
4. Other components built into elfin.exe ({len(other)})
5. Python libraries ({len(py)})
6. License texts ({len(texts.items)})

Dependency lock digest: {lock_digest()}"""
    body = [
        head,
        section("1. Fonts built into elfin.exe", "System fonts such as Segoe UI and Consolas are read from Windows at run time\nand are not distributed with ELFIN.", fonts),
        section("2. Rust libraries built into elfin.exe", f"Runtime dependencies for {TARGET}. Build-only tools and procedural macros\nare not part of the executable.", rust),
        section("3. Rust standard library", "The Rust standard library is statically linked into elfin.exe.", std),
        section("4. Other components built into elfin.exe", "Data and native code embedded in elfin.exe.", other),
        section("5. Python libraries", "The ELFIN install package contains no Python libraries. Setup downloads the\npackages below from their publishers, as pinned in requirements-voice.lock.txt,\n"
                "requirements-spk.lock.txt and uv.lock.openjarvis. Their own license files are\ninstalled alongside them. Models downloaded by setup are not covered here.", py),
        f"{BAR}\n6. License texts\n{BAR}\n\n" + "\n\n".join(
            f"{'-' * 78}\n[{t['n']}] Used by: {', '.join(t['users'])}\n{'-' * 78}\n\n{t['text']}" for t in texts.items.values()),
    ]
    OUT.write_bytes(("\n\n\n".join(body) + "\n").encode("utf-8"))
    print(f"{OUT.name}: шрифтов {len(fonts)}, crate {len(rust)}, std {len(std)}, прочее {len(other)}, Python {len(py)}, "
          f"текстов {len(texts.items)}, {OUT.stat().st_size // 1024} КБ")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
