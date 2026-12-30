from __future__ import annotations

import os
import sys
from pathlib import Path


def project_root() -> Path:
    env = os.environ.get("JARVIS_ROOT")
    if env:
        return Path(env)
    if getattr(sys, "frozen", False):
        exe_dir = Path(sys.executable).resolve().parent
        for folder in (exe_dir, *exe_dir.parents):
            if (folder / "manifest.json").is_file() and (folder / "config").is_dir():
                return folder
        return exe_dir
    return Path(__file__).resolve().parents[2]


ROOT = project_root()


def resolve_path(value: str) -> Path:
    """Относительные пути из настроек считаются от корня проекта."""
    path = Path(os.path.expandvars(os.path.expanduser(str(value))))
    return path if path.is_absolute() else ROOT / path

CONFIG_DIR = ROOT / "config"
MODELS_DIR = ROOT / "models"
LOGS_DIR = ROOT / "logs"
RUNTIME_DIR = ROOT / "runtime"


def local_config(name: str) -> dict:
    """Личные настройки этой установки из config. Отсутствующий или повреждённый файл даёт пустой словарь."""
    import json

    try:
        data = json.loads((CONFIG_DIR / name).read_text(encoding="utf-8-sig"))
    except Exception:
        return {}
    return data if isinstance(data, dict) else {}


def _port(key: str, env: str, default: int) -> int:
    """Порты меняются только для второй, изолированной установки: config/ports.json или переменная окружения."""
    try:
        value = int(os.environ.get(env) or local_config("ports.json").get(key) or default)
    except (TypeError, ValueError):
        return default
    return value if 1024 <= value <= 65535 else default


BRIDGE_HOST = "127.0.0.1"
BRIDGE_PORT = _port("bridge", "JARVIS_BRIDGE_PORT", 8765)
LLAMA_PORT = _port("llama", "JARVIS_LLAMA_PORT", 8080)
LLAMA_URL = f"http://127.0.0.1:{LLAMA_PORT}"
REPORTS_DIR = ROOT / "reports"
MEMORY_DIR = ROOT / "memory"
VENDOR_DIR = ROOT / "vendor"
LLAMA_DIR = VENDOR_DIR / "llama.cpp"
OPENJARVIS_DIR = VENDOR_DIR / "OpenJarvis"
OPENJARVIS_HOME = ROOT / "openjarvis-home"
VOICE_VENV = ROOT / ".venv-voice"
SETTINGS_PATH = CONFIG_DIR / "settings.toml"
MANIFEST_PATH = ROOT / "manifest.json"
PID_PATH = RUNTIME_DIR / "pids.json"


def local_list(key: str) -> list[str]:
    value = local_config("local.json").get(key)
    return [str(v) for v in value if isinstance(v, str) and v.strip()] if isinstance(value, list) else []


def memory_project(text: str) -> str:
    """Проект для новой записи памяти, если в тексте назван проект из config/local.json."""
    low = (text or "").lower()
    return next((name for name in local_list("memory_projects") if name.lower() in low), "общее")
