"""Собирает установочный EXE по списку разрешённых файлов и проверяет его на личные данные."""

from __future__ import annotations

import argparse
import ast
import hashlib
import json
import os
import re
import struct
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
HERE = Path(__file__).resolve().parent
VERSION = re.search(r'__version__ = "([^"]+)"', (ROOT / "src" / "jarvis_local" / "__init__.py").read_text("utf-8")).group(1)

CORE = """__init__ __main__ access action_target agent_tools audio_io bridge chat_context chat_memory cloud_models
code_exec commands connectors dictation dispatch docs dpapi duplex embeddings experience gate gemini_race gui_exec
i18n learn llm llm_stream local_model logutil macros mcp memory native_path openai_client paths peer quick safety schedule session skills
speaker speaker_worker stt tasks tts ui_control ui_desktop ui_shapes vision wake webmod web_browse web_policy windows_ops winproc""".split()
EXCLUDED_CORE = {"app", "bench", "confirm"}

SCRIPTS = "common hardware language Setup Start Launch Update-Components Stop Doctor Enable-Autostart Disable-Autostart Verify-Owner".split()
GUI_SCRIPTS = """Start.ps1 Start-Bridge.ps1 Restart-Model.ps1 Restart-Agent.ps1 Install-Shortcut.ps1 volume.ps1
stt_worker.py stt_once.py wake_worker.py duplex_worker.py silero_worker.py piper_worker.py speech_text.py""".split()
NOTICES = "THIRD-PARTY-NOTICES.txt"
LOCKS = ("gui/Cargo.lock", "requirements-voice.lock.txt", "requirements-spk.lock.txt", "uv.lock.openjarvis")
FILES = ["LICENSE", "NOTICE", NOTICES, "manifest.json", "requirements-voice.lock.txt", "requirements-spk.lock.txt", "uv.lock.openjarvis",
         "config/settings.toml", "config/openjarvis.toml", "config/profiles.json", "locales/ru.json", "locales/en.json"]

ALLOW = {f: f for f in FILES}
ALLOW.update({f"src/jarvis_local/{m}.py": f"src/jarvis_local/{m}.py" for m in CORE})
ALLOW.update({f"scripts/{s}.ps1": f"scripts/{s}.ps1" for s in SCRIPTS})
ALLOW.update({f"gui/scripts/{s}": f"gui/scripts/{s}" for s in GUI_SCRIPTS})
ALLOW.update({
    "scripts/Install.ps1": "scripts/package/Install.ps1",
    "scripts/Uninstall.ps1": "scripts/package/Uninstall.ps1",
    "scripts/registration.ps1": "scripts/package/registration.ps1",
    "Прочти меня.txt": "scripts/package/README.txt",
    "README.txt": "scripts/package/README.en.txt",
})
CLIENT = "gui/dist/elfin.exe"
SETUP = "elfin-setup.exe"
# Правообладатель указан намеренно и не считается утечкой личных данных.
HOLDER = "Ilya Ring"
PUBLIC = [s.encode(enc) for s in ("Copyright 2026 " + HOLDER, "$script:ElfinPublisher = '" + HOLDER + "'") for enc in ("utf-8", "utf-16-le")]
PUBLIC_EXE = [("CompanyName\0\0" + HOLDER + "\0").encode("utf-16-le"), ("CompanyName\0" + HOLDER + "\0").encode("utf-16-le")]
# Публичный адрес для сообщений об ошибках. Разрешён только он целиком и в этом написании.
BUG_ADDRESS = "ilya_ring@elfsrv.biz"
_BUG = re.escape(BUG_ADDRESS.encode())
# В exe строковые литералы лежат вплотную, поэтому границы адреса проверяются только в тексте.
BUG_TEXT_RE = re.compile(rb"(?<![\w.+%-])" + _BUG + rb"(?![\w-]|\.[\w-])")
BUG_EXE_RE = re.compile(_BUG + b"|" + re.escape(BUG_ADDRESS.encode("utf-16-le")))

FORBIDDEN = re.compile(r"(^|/)(secure|memory|runtime|logs|reports|chats|models|downloads|skills|documents|openjarvis-home|"
                       r"\.venv[^/]*|__pycache__|tests)/|(cloud-models|ui-prefs|audio-devices|local|ports|selected-\w+|talk-style|"
                       r"silero-accepted|language|owner|local-models|install|updates|update-[a-z]+)\.json$|\.(log|sqlite|db|dpapi|wav|gguf|onnx|pt)$|_qa|probe|debug|bench", re.I)

# Переключатели разработки и тестов не должны попадать в выпуск.
_DEV = rb"dev_ungated|JARVIS_TEST_|JARVIS_SETUP_SANDBOX|ELFIN_UPDATE_API|ELFIN_TEST_"
DEV_SWITCH = re.compile(_DEV, re.I)
DEV_SWITCH_WIDE = re.compile(b"|".join(w.decode().encode("utf-16-le") for w in _DEV.split(b"|")), re.I)

KEY_RE = re.compile(rb"(?<![A-Za-z0-9])(?:AIza[0-9A-Za-z_\-]{30,}|AQ\.[0-9A-Za-z_\-]{30,}|gsk_[0-9A-Za-z]{20,}|xai-[0-9A-Za-z]{30,}"
                    rb"|sk-(?:or-|ant-|proj-)?[0-9A-Za-z_\-]{24,}|hf_[0-9A-Za-z]{30,}|csk-[0-9A-Za-z]{30,}|gh[pousr]_[0-9A-Za-z]{30,}"
                    rb"|github_pat_[0-9A-Za-z_]{30,}|AKIA[0-9A-Z]{16}|-----BEGIN [A-Z ]*PRIVATE KEY-----)")
ASSIGN_RE = re.compile(r"""(?i)\b(api[_-]?key|secret|password|passwd|token)\b["']?\s*[:=]\s*["']([A-Za-z0-9_\-+/=.]{16,})["']""")
USER_PATH_RE = re.compile(r"(?i)[a-z]:[\\/]+users[\\/]+(?!public\b|default\b|%|<|\{|\$|\*|user\b|username\b|name\b|me\b)[^\\/\s\"'<>|]+")
DRIVE_PATH_RE = re.compile(r"(?i)(?<![a-z0-9])([d-z]):(?:\\\\|\\|/)[^\s\"'<>|*?]{2,}")
EMAIL_RE = re.compile(r"[\w.+-]+@[\w-]+\.(?:ru|com|by|org|net|io|kz|ua)\b", re.I)


def load_json(path: Path) -> dict:
    try:
        data = json.loads(path.read_text(encoding="utf-8-sig"))
        return data if isinstance(data, dict) else {}
    except (OSError, ValueError):
        return {}


def personal_terms(extra: list[str]) -> list[str]:
    """Имя пользователя, компьютера, пути и личные настройки этой установки."""
    local = load_json(ROOT / "config" / "local.json")
    owner = load_json(ROOT / "secure" / "owner" / "owner.json")
    terms = [os.environ.get("USERNAME", ""), os.environ.get("COMPUTERNAME", ""), str(Path.home()), str(ROOT),
             owner.get("sid", ""), owner.get("user", ""), *local.get("private_terms", []), *extra,
             *local.get("memory_projects", [])]
    for d in local.get("blocked_dirs", []):
        terms += [d, Path(d).name]
    for parent in (ROOT.parent, *(Path(d).parent for d in local.get("blocked_dirs", []))):
        if len(parent.parts) > 1:
            terms.append(str(parent).rstrip("\\") + "\\")
    models = ROOT / "models"
    if models.exists() and models.resolve() != models:
        terms.append(str(models.resolve().parent))
    return sorted({t.strip() for t in terms if t and len(t.strip()) >= 3})


def known_secrets() -> list[bytes]:
    """Ключи этой установки сравниваются только в памяти и никуда не выводятся."""
    sys.path.insert(0, str(ROOT / "src" / "jarvis_local"))
    sys.dont_write_bytecode = True
    import dpapi

    out = []
    for f in (ROOT / "secure" / "cloud").glob("*.dpapi"):
        try:
            key = str(json.loads(dpapi.unprotect(f.read_bytes()).decode("utf-8")).get("key") or "")
        except Exception:
            continue
        if len(key) >= 8:
            out.append(key.encode())
    return out


def variants(term: str) -> set[str]:
    forms = {term, term.replace("\\", "/"), term.replace("\\", "\\\\")}
    forms |= {json.dumps(f)[1:-1] for f in list(forms)}
    return {f.lower() for f in forms}


def scan(name: str, data: bytes, terms: list[str], secrets: list[bytes]) -> list[str]:
    found = []
    if name not in ("uv.lock.openjarvis", NOTICES) and (DEV_SWITCH.search(data) or DEV_SWITCH_WIDE.search(data)):
        found.append("отладочный переключатель")
    if FORBIDDEN.search(name):
        found.append("запрещённый файл")
    if KEY_RE.search(data):
        found.append("строка, похожая на ключ API")
    if any(s in data for s in secrets):
        found.append("ключ API этой установки")
    binary = name.endswith(".exe")
    for public in PUBLIC + (PUBLIC_EXE if binary else []):
        data = data.replace(public, b" " * len(public))
    data = (BUG_EXE_RE if binary else BUG_TEXT_RE).sub(lambda m: b" " * len(m.group(0)), data)
    text = data.decode("utf-8", "replace")
    low = text.lower()
    raw_low = data.lower() if binary else b""
    for term in terms:
        for form in variants(term):
            if term.isalpha() and not binary:
                hit = re.search(rf"(?<![^\W\d_]){re.escape(form)}(?![^\W\d_])", low) is not None
            elif term.isalpha() and form == term.lower():
                # В exe строки склеены, и на стыке вроде «профильИзменения» возникают ложные совпадения.
                hit = any(v in text for v in (term, form, form.upper(), form.capitalize()))
            else:
                hit = form in low
            if binary and not hit:
                hit = any(v.encode("utf-16-le") in raw_low or v.encode("utf-16-le") in data
                          for v in {form, term, term.replace("\\", "/")})
            if hit:
                found.append(f"личные данные «{term}»")
                break
    for m in set(USER_PATH_RE.findall(text)):
        found.append(f"путь профиля: {m}")
    if not binary:
        if ASSIGN_RE.search(text):
            found.append("присвоенный секрет")
        if name != "uv.lock.openjarvis":
            for m in DRIVE_PATH_RE.finditer(text):
                found.append(f"абсолютный путь: {m.group(0)[:60]}")
        if name not in ("uv.lock.openjarvis", NOTICES):
            # В текстах лицензий указаны адреса авторов сторонних библиотек.
            for m in set(EMAIL_RE.findall(text)):
                found.append(f"адрес почты: {m}")
    return [f"{name}: {f}" for f in found]


def check_notices(data: bytes) -> None:
    """Уведомления о лицензиях должны соответствовать текущим зависимостям."""
    h = hashlib.sha256()
    for name in LOCKS:
        h.update((ROOT / name).read_bytes().replace(b"\r\n", b"\n"))
    if f"Dependency lock digest: {h.hexdigest()}".encode() not in data:
        raise SystemExit(f"{NOTICES} устарел. Обновите его: python scripts\\package\\gen_notices.py")


def check_imports(files: dict[str, bytes]) -> list[str]:
    """Все модули ядра, на которые есть ссылки, должны попасть в пакет."""
    have = set(CORE)
    missing = set()
    for mod in CORE:
        tree = ast.parse(files[f"src/jarvis_local/{mod}.py"])
        for node in ast.walk(tree):
            if isinstance(node, ast.ImportFrom) and node.level == 1:
                names = [node.module.split(".")[0]] if node.module else [a.name for a in node.names]
                missing |= {f"{mod} -> {n}" for n in names if n not in have}
    return sorted(missing)


def normalize(name: str, data: bytes) -> bytes:
    if name == "src/jarvis_local/__main__.py":
        return 'raise SystemExit("Запустите Элфина ярлыком ELFIN или файлом gui\\\\dist\\\\elfin.exe")\n'.encode()
    if name == "scripts/registration.ps1":
        data = re.sub(rb"(\$script:ElfinVersion = ')[^']*'", lambda m: m.group(1) + VERSION.encode() + b"'", data)
    if name == "manifest.json":
        m = json.loads(data.decode("utf-8-sig"))
        for old in ("abliterated_q4km", "mmproj_f16"):
            m["models"].pop(old, None)
        return (json.dumps(m, ensure_ascii=False, indent=2) + "\n").encode()
    if name == "config/settings.toml":
        cfg = tomllib.loads(data.decode("utf-8-sig"))
        if any(cfg.get("apps", {}).values()) or any(cfg.get("audio", {}).get(k) for k in ("input_device", "output_device")):
            raise SystemExit("В config/settings.toml заданы личные приложения или устройства.")
    if name.endswith((".ps1", ".cmd", ".txt")):
        text = data.decode("utf-8-sig").replace("\r\n", "\n").replace("\n", "\r\n")
        # Windows PowerShell 5.1 читает кириллицу только с BOM.
        return (b"\xef\xbb\xbf" if not name.endswith(".cmd") and not name.startswith("requirements") else b"") + text.encode()
    return data


# ---------- Самораспаковывающийся EXE ----------
# Файл: elfin-setup.exe, затем сжатые блоки данных, оглавление в JSON и 64-байтовый хвост.
# Формат читают gui\src\setup\sfx.rs и gui\scripts\Apply-Update.ps1.
SFX_MAGIC = b"ELFINSFX"
SFX_FORMAT = 1
SFX_LZMS = 5  # COMPRESS_ALGORITHM_LZMS из cabinet.dll
SFX_TAIL = struct.Struct("<QQII32s8s")
SFX_LIMIT = 1 << 30


def _lzms(data: bytes, size: int | None = None) -> bytes:
    """Сжимает данные средствами Windows, а с заданным size распаковывает их."""
    import ctypes
    from ctypes import byref, c_size_t, c_uint32, c_void_p

    cab = ctypes.WinDLL("cabinet", use_last_error=True, winmode=0x800)
    kind = "Compressor" if size is None else "Decompressor"
    handle = c_void_p()
    if not getattr(cab, f"Create{kind}")(SFX_LZMS, None, byref(handle)):
        raise OSError(ctypes.get_last_error(), "cabinet.dll")
    try:
        if size is None:
            block = c_uint32(32 << 20)
            cab.SetCompressorInformation(handle, 1, byref(block), c_size_t(4))
        out = ctypes.create_string_buffer(max(1, len(data) + (1 << 20) if size is None else size))
        done = c_size_t()
        run = cab.Compress if size is None else cab.Decompress
        if not run(handle, data, c_size_t(len(data)), out, c_size_t(len(out)), byref(done)):
            raise OSError(ctypes.get_last_error(), "cabinet.dll")
        return ctypes.string_at(out, done.value)
    finally:
        getattr(cab, f"Close{kind}")(handle)


def pack_sfx(stub: bytes, files: dict[str, bytes], version: str = VERSION) -> bytes:
    """Присоединяет файлы пакета к установщику. Языковые пакеты и лицензии лежат в отдельном блоке:
    они нужны первому экрану, до распаковки остального."""
    first = lambda n: n.startswith("locales/") or n in ("LICENSE", "THIRD-PARTY-NOTICES.txt")
    groups = [[n for n in sorted(files) if first(n)], [n for n in sorted(files) if not first(n)]]
    body, blocks, entries = bytearray(), [], []
    for group in groups:
        if not group:
            continue
        raw = bytearray()
        for name in group:
            entries.append([name, len(blocks), len(raw), len(files[name])])
            raw += files[name]
        # Сжатие пустого буфера не поддерживается.
        packed = _lzms(bytes(raw) or b"\0")
        blocks.append([len(body), len(packed), max(1, len(raw))])
        body += packed
    index = json.dumps({"version": version, "blocks": blocks, "files": entries}, ensure_ascii=False, separators=(",", ":")).encode()
    index += b" " * (-(len(stub) + len(body) + len(index)) % 8)
    body += index
    tail = SFX_TAIL.pack(len(stub), len(index), SFX_FORMAT, SFX_LZMS, hashlib.sha256(body).digest(), SFX_MAGIC)
    return stub + bytes(body) + tail


def unpack_sfx(data: bytes) -> dict[str, bytes]:
    start, index_len, fmt, alg, digest, magic = SFX_TAIL.unpack(data[-SFX_TAIL.size:])
    if magic != SFX_MAGIC or fmt != SFX_FORMAT or alg != SFX_LZMS:
        raise ValueError("это не установочный файл ELFIN")
    body = data[start:-SFX_TAIL.size]
    if hashlib.sha256(body).digest() != digest:
        raise ValueError("установочный файл повреждён")
    index = json.loads(body[len(body) - index_len:])
    blocks = []
    for offset, packed, size in index["blocks"]:
        if size > SFX_LIMIT:
            raise ValueError("слишком большой блок")
        blocks.append(_lzms(body[offset:offset + packed], size))
    return {name: blocks[b][offset:offset + size] for name, b, offset, size in index["files"]}


def main() -> int:
    sys.stdout.reconfigure(encoding="utf-8")
    ap = argparse.ArgumentParser()
    ap.add_argument("--client", default=str(ROOT / "dist-package" / "elfin.exe"))
    ap.add_argument("--setup", default=str(ROOT / "dist-package" / SETUP))
    ap.add_argument("--out", default=str(ROOT / "dist-package" / f"Elfin-Setup-{VERSION}.exe"))
    ap.add_argument("--forbid", action="append", default=[], help="дополнительная строка, которой не должно быть в пакете")
    args = ap.parse_args()

    client = Path(args.client)
    if not client.is_file():
        raise SystemExit(f"Нет клиента {client}. Соберите его: scripts\\Build-Client.ps1")
    setup = Path(args.setup)
    if not setup.is_file():
        raise SystemExit(f"Нет установщика {setup}. Соберите его: scripts\\Build-Client.ps1")
    unknown = {p.stem for p in (ROOT / "src" / "jarvis_local").glob("*.py")} - set(CORE) - EXCLUDED_CORE
    if unknown:
        raise SystemExit(f"Новые модули ядра не внесены в список: {', '.join(sorted(unknown))}")

    files = {dst: normalize(dst, (ROOT / src).read_bytes()) for dst, src in ALLOW.items()}
    check_notices(files[NOTICES])
    files[CLIENT] = client.read_bytes()
    files[SETUP] = setup.read_bytes()
    if files[SETUP].endswith(SFX_MAGIC):
        raise SystemExit(f"{setup} уже содержит пакет. Пересоберите установщик: scripts\\Build-Client.ps1")
    missing = check_imports(files)
    if missing:
        raise SystemExit("Не хватает модулей: " + ", ".join(missing))

    terms, secrets = personal_terms(args.forbid), known_secrets()
    problems = []
    for name, data in files.items():
        problems += scan(name, data, terms, secrets)
    if problems:
        print("Пакет не собран, найдены лишние данные:")
        print("\n".join("  " + p for p in problems))
        return 1

    sums = "".join(f"{hashlib.sha256(d).hexdigest()}  {n}\n" for n, d in sorted(files.items()))
    files["SHA256SUMS.txt"] = sums.encode()
    out = Path(args.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    tmp = out.with_suffix(".tmp")
    tmp.write_bytes(pack_sfx(files[SETUP], files))
    # Повторная проверка уже готового файла.
    built = tmp.read_bytes()
    unpacked = unpack_sfx(built)
    if unpacked != files or built[:len(files[SETUP])] != files[SETUP]:
        problems.append("содержимое собранного файла не совпадает с исходным")
    for name, data in unpacked.items():
        problems += scan(name, data, terms, secrets)
    if problems:
        tmp.unlink()
        print("\n".join(problems))
        return 1
    os.replace(tmp, out)
    digest = hashlib.sha256(out.read_bytes()).hexdigest()
    # Этот файл прикладывается к релизу рядом с установщиком: по нему обновление проверяет пакет.
    out.with_name(out.name + ".sha256").write_bytes(f"{digest}  {out.name}\n".encode())
    print(f"Пакет: {out}")
    print(f"Файлов: {len(files)}, размер: {out.stat().st_size / 1048576:.1f} МБ, SHA-256: {digest}")
    print(f"Проверка пройдена: личных строк {len(terms)}, ключей установки {len(secrets)}, совпадений нет.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
