"""Короткий объект действия для события action: только имя, запрос или домен."""

from __future__ import annotations

import re
from pathlib import PureWindowsPath
from urllib.parse import unquote, urlparse

MAX_TARGET = 60

_URL_RE = re.compile(r"\b[a-z][a-z0-9+.-]*://\S+", re.I)
_BARE_QUERY_RE = re.compile(r"(\S*?)[?#&]\S*=\S*")
_RUNNABLE_RE = re.compile(r"^(.+?\.(?:exe|lnk|msi|bat|cmd|com|ps1))(?:[\"']?\s+.*)?$", re.I)
_FLAGS_RE = re.compile(r"\s+(?:--?\w|/\w).*$")

APP_TITLES = {
    "notepad": "Блокнот",
    "calc": "Калькулятор",
    "explorer": "Проводник",
    "taskmgr": "Диспетчер задач",
    "settings": "Параметры",
    "browser": "браузер",
    "cursor": "Cursor",
    "onec": "1С",
}


def _text(value) -> str:
    return value.strip() if isinstance(value, str) else ""


def short(value, limit: int = MAX_TARGET) -> str:
    text = " ".join("".join(ch if ch.isprintable() else " " for ch in _text(value)).split())
    if len(text) > limit:
        text = text[: limit - 1].rstrip() + "…"
    return text


def _parse(url: str):
    try:
        parsed = urlparse(url)
        return parsed, (parsed.hostname or "")
    except ValueError:
        return None, ""


def domain(value) -> str:
    text = _text(value).strip("\"'")
    if not text:
        return ""
    _, host = _parse(text if "://" in text else "//" + text)
    host = host.lower()
    return short(host[4:] if host.startswith("www.") else host)


def query(value) -> str:
    """Свободный текст запроса без путей и параметров ссылок."""
    text = _URL_RE.sub(lambda m: domain(m.group(0)), _text(value))
    text = _BARE_QUERY_RE.sub(lambda m: m.group(1), text)
    return short(text)


def basename(value) -> str:
    text = _text(value).strip("\"'")
    if not text:
        return ""
    if "://" in text:
        return url_file(text) or domain(text)
    text = text.split("?", 1)[0]
    path = PureWindowsPath(text)
    return short(path.name or path.drive)


def url_file(value) -> str:
    parsed, _ = _parse(_text(value))
    if parsed is None:
        return ""
    name = PureWindowsPath(unquote(parsed.path)).name
    name = re.split(r"[?#;&]", name, maxsplit=1)[0]
    # Сегмент без расширения обычно служебный, для него лучше показать домен.
    return short(name) if PureWindowsPath(name).suffix else ""


def app_name(value) -> str:
    text = _text(value).strip("\"'")
    if not text:
        return ""
    if "://" in text:
        return domain(text)
    match = _RUNNABLE_RE.match(text)
    if match:
        return short(PureWindowsPath(match.group(1).strip("\"'")).stem)
    text = _FLAGS_RE.sub("", text)
    if "\\" in text or "/" in text:
        return basename(text)
    return query(text)


def tool_target(name: str, args: dict, result: dict | None = None) -> str:
    result = result or {}
    if name in {"fs_list", "fs_read", "fs_write", "fs_mkdir", "fs_delete", "open_path", "run_file"}:
        return basename(args.get("path"))
    if name in {"fs_copy", "fs_move"}:
        return basename(args.get("src"))
    if name in {"fs_search", "app_list", "web_search"}:
        return query(args.get("query"))
    if name == "app_launch":
        return app_name(result.get("name")) or app_name(args.get("name"))
    if name == "ui_draw":
        return query(args.get("subject"))
    if name == "ui_click":
        element = str(args.get("element") or "").strip()
        listed = re.match(r"\d+\.\s+[A-Za-z]+ «(.+?)»", element)
        element = query(listed.group(1) if listed else element)
        return query(result.get("element")) or ("" if element.strip("#. ").isdigit() else element)
    if name == "run_code":
        return basename(args.get("path")) or basename(args.get("save"))
    if name == "browser":
        return domain(result.get("url")) or domain(args.get("url")) or query(args.get("target")) or query(args.get("text"))
    if name == "app_close":
        return query(result.get("window")) or app_name(args.get("name"))
    if name == "reminder":
        return query(args.get("text"))
    if name in {"ui_inspect", "ui_type", "ui_steps"}:
        return query(result.get("window")) or query(args.get("window"))
    if name == "window_focus":
        return query(args.get("title"))
    if name == "web_fetch":
        return domain(args.get("url"))
    if name == "download_file":
        return basename(args.get("path")) or url_file(args.get("url")) or domain(args.get("url"))
    return ""


def command_target(action: str, args: dict) -> str:
    if action == "open_app":
        return APP_TITLES.get(_text(args.get("app")), "")
    if action == "set_volume":
        percent = args.get("percent")
        return f"{percent}%" if isinstance(percent, int) else ""
    if action == "close_app":
        return query(args.get("name"))
    if action == "reminder_set":
        return query(args.get("text"))
    if action == "switch_window":
        return query(args.get("title"))
    if action in {"search_files", "list_local_files", "web_search", "github_search"}:
        return query(args.get("query"))
    if action == "read_document":
        return basename(args.get("path"))
    if action == "find_click":
        text = _text(args.get("query"))
        if "кнопку" in text:
            return query(text.split("кнопку", 1)[-1].replace("и нажми", "").strip(" «»\""))
    return ""
