from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path
from typing import Any, Callable
from urllib.parse import unquote, urlparse

import httpx

from .action_target import tool_target
from . import i18n, web_policy
from .paths import ROOT, local_config, local_list, resolve_path
from .webmod import WebModule, is_public_http_url
from .windows_ops import list_windows, switch_window
from .winproc import hidden_kwargs

DOWNLOAD_DIR = Path.home() / "Downloads" / "Elfin"
# Прежняя папка загрузок: файлы из неё по-прежнему открываются только с подтверждением.
OLD_DOWNLOAD_DIR = Path.home() / "Downloads" / "Jarvis"
MAX_DOWNLOAD = 512 * 1024 * 1024
MAX_READ = 24000
# Каталоги, полностью закрытые для агента, задаются в config/local.json.
BLOCK_ALL = tuple(resolve_path(p) for p in local_list("blocked_dirs"))
BLOCK_ALL_REASON = str(local_config("local.json").get("blocked_dirs_reason") or "этот каталог закрыт для Элфина")
BLOCK_WRITE = (
    Path(r"C:\Windows"),
    Path(r"C:\Program Files"),
    Path(r"C:\Program Files (x86)"),
    ROOT,
)
SECURE_DIR = ROOT / "secure"
# Во время работы внешней модели закрыты и другие хранилища переписки и учётных данных.
CLOUD_BLOCK = (ROOT / "runtime", ROOT / "memory", ROOT / "logs", ROOT / "openjarvis-home",
               Path.home() / ".ssh", Path.home() / ".aws", Path.home() / ".gnupg")
CLOUD_BLOCK_NAMES = {".env", "id_rsa", "id_ed25519", "login data", "cookies", "key4.db", "logins.json"}
SAFE_OPEN = {".txt", ".md", ".csv", ".json", ".log", ".pdf", ".png", ".jpg", ".jpeg", ".gif", ".bmp", ".webp",
             ".docx", ".xlsx", ".pptx", ".odt", ".mp3", ".wav", ".mp4", ".mkv"}
RUNNABLE = {".exe", ".msi", ".bat", ".cmd", ".ps1", ".vbs", ".js", ".com", ".scr"}
SCRIPTS = {".py", ".pyw", ".bat", ".cmd", ".ps1"}
INTERPRETERS = {"python.exe", "pythonw.exe", "py.exe", "pwsh.exe", "powershell.exe", "cmd.exe"}
SCRIPT_TIMEOUT = 120
TABLE_ROWS = 400
_APP_CACHE: dict[str, Any] = {"apps": [], "at": 0.0}

TOOL_SPECS: list[dict[str, Any]] = [
    {
        "type": "function",
        "function": {
            "name": "fs_list",
            "description": "Файлы и папки по пути.",
            "parameters": {
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "pattern": {"type": "string", "description": "Например *.txt"},
                },
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "fs_read",
            "description": "Прочитать файл или таблицу xlsx.",
            "parameters": {
                "type": "object",
                "properties": {"path": {"type": "string"}},
                "required": ["path"],
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "fs_write",
            "description": "Создать или перезаписать текстовый файл.",
            "parameters": {
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "content": {"type": "string"},
                },
                "required": ["path", "content"],
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "fs_mkdir",
            "description": "Создать папку.",
            "parameters": {
                "type": "object",
                "properties": {"path": {"type": "string"}},
                "required": ["path"],
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "fs_copy",
            "description": "Скопировать файл или папку.",
            "parameters": {
                "type": "object",
                "properties": {"src": {"type": "string"}, "dst": {"type": "string"}},
                "required": ["src", "dst"],
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "fs_move",
            "description": "Переместить или переименовать файл или папку.",
            "parameters": {
                "type": "object",
                "properties": {"src": {"type": "string"}, "dst": {"type": "string"}},
                "required": ["src", "dst"],
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "fs_delete",
            "description": "Удалить файл или папку.",
            "parameters": {
                "type": "object",
                "properties": {"path": {"type": "string"}},
                "required": ["path"],
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "fs_search",
            "description": "Найти файлы по части имени.",
            "parameters": {
                "type": "object",
                "properties": {
                    "query": {"type": "string"},
                    "root": {"type": "string"},
                },
                "required": ["query"],
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "app_list",
            "description": "Найти установленные приложения по имени.",
            "parameters": {
                "type": "object",
                "properties": {"query": {"type": "string"}},
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "app_launch",
            "description": "Запустить приложение по имени или пути.",
            "parameters": {
                "type": "object",
                "properties": {
                    "name": {"type": "string"},
                    "args": {"type": "string"},
                },
                "required": ["name"],
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "open_path",
            "description": "Открыть файл или папку программой по умолчанию.",
            "parameters": {
                "type": "object",
                "properties": {"path": {"type": "string"}},
                "required": ["path"],
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "window_list",
            "description": "Список открытых окон.",
            "parameters": {"type": "object", "properties": {}},
        },
    },
    {
        "type": "function",
        "function": {
            "name": "window_focus",
            "description": "Переключиться на окно по части заголовка.",
            "parameters": {
                "type": "object",
                "properties": {"title": {"type": "string"}},
                "required": ["title"],
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "app_close",
            "description": "Закрыть окно программы.",
            "parameters": {
                "type": "object",
                "properties": {
                    "name": {"type": "string"}
                },
                "required": ["name"],
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "ui_steps",
            "description": "Несколько действий в окнах одним вызовом. Нужную программу откроет сам. steps через «;»: click <элемент>; type <поле> = <текст>; type <текст>; key enter; draw <предмет>; read <элемент> — взять значение, дальше подставляется как {value}; window <окно> — перейти в другое окно. Пример: click Линия; draw линия",
            "parameters": {
                "type": "object",
                "properties": {
                    "window": {"type": "string"},
                    "steps": {"type": "string"}
                },
                "required": ["steps"],
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "ui_inspect",
            "description": "Посмотреть окно: элементы с номерами и значениями. window — название окна или программы.",
            "parameters": {
                "type": "object",
                "properties": {
                    "window": {"type": "string"},
                    "find": {"type": "string", "description": "Фильтр по названию"}
                },
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "ui_click",
            "description": "Один клик в окне по названию элемента. x, y в пикселях окна — только если элемента нет.",
            "parameters": {
                "type": "object",
                "properties": {
                    "window": {"type": "string"},
                    "element": {"type": "string", "description": "Название или номер"},
                    "x": {"type": "number"},
                    "y": {"type": "number"},
                    "button": {"type": "string", "description": "left или right"},
                    "double": {"type": "boolean"}
                },
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "ui_type",
            "description": "Ввести текст в окне и/или нажать клавишу.",
            "parameters": {
                "type": "object",
                "properties": {
                    "window": {"type": "string"},
                    "text": {"type": "string"},
                    "key": {"type": "string", "description": "enter, tab, esc, ctrl+a"},
                    "element": {"type": "string", "description": "Поле ввода"}
                },
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "ui_draw",
            "description": "Нарисовать мышью в окне. Передай только subject, эскиз составится сам. shapes — для особых штрихов в координатах 0..100: line x1 y1 x2 y2; path x1 y1 x2 y2 ...; circle cx cy r; rect x1 y1 x2 y2.",
            "parameters": {
                "type": "object",
                "properties": {
                    "window": {"type": "string"},
                    "subject": {"type": "string", "description": "Например «кошка» или «линия»"},
                    "shapes": {"type": "string"}
                },
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "web_search",
            "description": "Поиск в интернете: краткие выдержки со ссылками.",
            "parameters": {
                "type": "object",
                "properties": {"query": {"type": "string"}},
                "required": ["query"],
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "browser",
            "description": "Работа с сайтом в отдельном браузере. action: open, search (поиск по сайту), find (на странице), read, click, type, back, more. Можно сразу search с url и text.",
            "parameters": {
                "type": "object",
                "properties": {
                    "action": {"type": "string"},
                    "url": {"type": "string"},
                    "target": {"type": "string", "description": "Название или номер ссылки, кнопки, поля"},
                    "text": {"type": "string"}
                },
                "required": ["action"],
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "web_fetch",
            "description": "Прочитать публичную страницу по ссылке.",
            "parameters": {
                "type": "object",
                "properties": {"url": {"type": "string"}},
                "required": ["url"],
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "download_file",
            "description": "Скачать файл в Загрузки\\Elfin или по пути path.",
            "parameters": {
                "type": "object",
                "properties": {
                    "url": {"type": "string"},
                    "path": {"type": "string"},
                },
                "required": ["url"],
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "run_code",
            "description": "Выполнить JavaScript в песочнице для расчётов и обработки данных. Результат верни через return. Файл path (csv, xlsx, json, txt) доступен как data (массив объектов-строк), text, sheets. Без code покажет столбцы. Пример: return sumBy(data, 'Город', 'Сумма'). Ещё sum, avg, avgBy, countBy, groupBy, sortBy, round.",
            "parameters": {
                "type": "object",
                "properties": {
                    "code": {"type": "string"},
                    "path": {"type": "string"},
                    "save": {"type": "string", "description": "Файл для результата: csv, xlsx, json, txt"}
                },
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "reminder",
            "description": "Таймер или напоминание. when: «через 10 минут», «в 18:30», «завтра в 9:00». action: set, list, cancel.",
            "parameters": {
                "type": "object",
                "properties": {
                    "when": {"type": "string"},
                    "text": {"type": "string"},
                    "action": {"type": "string"}
                },
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "run_file",
            "description": "Запустить файл. Для скрипта .py, .bat, .ps1 вернёт код выхода и вывод.",
            "parameters": {
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "args": {"type": "string"},
                },
                "required": ["path"],
            },
        },
    },
]


def _norm(path: Path) -> str:
    return str(path.resolve()).rstrip("\\/").lower()


def _under(path: Path, root: Path) -> bool:
    try:
        path.resolve().relative_to(root.resolve())
        return True
    except Exception:
        return _norm(path).startswith(_norm(root) + "\\") or _norm(path) == _norm(root)


FOLDER_ALIASES = {
    "загрузки": Path.home() / "Downloads",
    "downloads": Path.home() / "Downloads",
    "документы": Path.home() / "Documents",
    "documents": Path.home() / "Documents",
    "рабочий стол": Path.home() / "Desktop",
    "desktop": Path.home() / "Desktop",
}


def split_args(raw: str) -> list[str]:
    """Аргументы запуска. Кавычки снимаются, обратные слэши путей сохраняются."""
    text = (raw or "").strip()
    if not text:
        return []
    # Свой разбор: кавычки группируют аргумент, обратный слэш остаётся частью пути.
    out, buf, quoted = [], [], False
    for ch in text:
        if ch == '"':
            quoted = not quoted
        elif ch.isspace() and not quoted:
            if buf:
                out.append("".join(buf))
                buf = []
        else:
            buf.append(ch)
    if buf or quoted:
        out.append("".join(buf))
    return out


def read_workbook(path: Path) -> dict[str, Any]:
    """Текст книги Excel: имена листов, число непустых строк и сами строки."""
    try:
        import openpyxl
    except ImportError:
        return {"ok": False, "detail": "для чтения xlsx нужен пакет openpyxl"}
    try:
        book = openpyxl.load_workbook(path, read_only=True, data_only=True)
    except Exception as exc:
        return {"ok": False, "detail": f"не удалось открыть таблицу: {exc}"}
    parts = [f"Книга {path.name}. Листы: {', '.join(book.sheetnames)}"]
    truncated = False
    try:
        for sheet in book.worksheets:
            rows = []
            nonempty = 0
            for row in sheet.iter_rows(values_only=True):
                cells = ["" if cell is None else str(cell).replace("\t", " ").replace("\n", " ") for cell in row]
                if any(cell.strip() for cell in cells):
                    nonempty += 1
                if len(rows) < TABLE_ROWS:
                    rows.append("\t".join(cells).rstrip())
                else:
                    truncated = True
            parts.append(f"\n## Лист «{sheet.title}», непустых строк: {nonempty}")
            parts.extend(rows)
            if nonempty > len(rows):
                parts.append(f"… показаны первые {len(rows)} строк из {nonempty}")
    finally:
        book.close()
    text = "\n".join(parts)
    cut = len(text) > MAX_READ
    return {"ok": True, "path": str(path), "text": text[:MAX_READ], "truncated": truncated or cut}


def resolve_user_path(raw: str) -> Path:
    text = (raw or "").strip().strip('"')
    if not text:
        return Path.home()
    lowered = text.replace("/", "\\")
    key = lowered.lower()
    if i18n.localized():
        first = key.split("\\", 1)[0]
        alias = i18n.app(first)
        if alias != first and alias in FOLDER_ALIASES:
            lowered = alias + lowered[len(first):]
            key = lowered.lower()
    for alias, root in FOLDER_ALIASES.items():
        if key == alias or key.startswith(alias + "\\"):
            rest = lowered[len(alias) :].lstrip("\\")
            return (root / rest) if rest else root
    path = Path(text).expanduser()
    if not path.is_absolute():
        path = Path.home() / path
    return path


class ToolRuntime:
    def __init__(
        self,
        web: WebModule,
        confirm: Callable[[str, str], bool],
        emit: Callable[[str, dict], None] | None = None,
    ) -> None:
        self.web = web
        self._confirm = confirm
        self._declined = False
        self.emit = emit or (lambda _event, _payload: None)
        self._apps: list[dict[str, str]] = []
        self._apps_at = 0.0
        self.cancel_event = None
        self._ui = None
        self._browser = None
        self._last_url = ""
        self.reminders = None
        self.private = False
        self.hint = ""
        self.force_tools = False
        self._created: set[str] = set()
        self.unsaved = ""
        self.route = None
        self.cloud_turn = False
        self.skills = None
        self.mcp = None
        self.access = web_policy.Access()

    def ui_begin(self, text: str, history: list) -> None:
        from .ui_control import UiControl

        if self._ui is None:
            self._ui = UiControl(self)
        self._ui.begin(text, history)
        self.access = web_policy.Access(text, history)
        for m in reversed(history or []):
            if m.get("role") == "tool" and m.get("name") == "browser":
                try:
                    self._last_url = json.loads(m.get("content") or "{}").get("url") or ""
                except (ValueError, AttributeError):
                    self._last_url = ""
                if self._last_url:
                    break

    def _ui_ctl(self):
        if self._ui is None:
            self.ui_begin("", [])
        return self._ui

    def ui_inspect(self, window: str = "", find: str = "", **extra) -> dict:
        return self._ui_ctl().inspect(window or extra.get("title", ""), find or extra.get("query", ""))

    def ui_click(self, window: str = "", element: str = "", x=None, y=None, button: str = "left", double=False, **extra) -> dict:
        element = element or next((extra[k] for k in ("target", "name", "id", "text") if extra.get(k)), "")
        return self._ui_ctl().click(window or extra.get("title", ""), element, x, y, button, double)

    def ui_type(self, window: str = "", text: str = "", key: str = "", element: str = "", **extra) -> dict:
        return self._ui_ctl().type(window or extra.get("title", ""), text or extra.get("content", ""),
                                   key or extra.get("keys", ""), element or extra.get("target", ""))

    def ui_draw(self, window: str = "", subject: str = "", shapes="", **extra) -> dict:
        shapes = shapes or next((extra[k] for k in ("strokes", "points", "path", "lines") if extra.get(k)), "")
        subject = subject or next((extra[k] for k in ("what", "description", "prompt", "object") if extra.get(k)), "")
        return self._ui_ctl().draw(window or extra.get("title", ""), subject, shapes)

    def ui_steps(self, window: str = "", steps="", **extra) -> dict:
        steps = steps or next((extra[k] for k in ("actions", "commands", "sequence") if extra.get(k)), "")
        return self._ui_ctl().steps(window or extra.get("app") or extra.get("title", ""), steps)

    def app_close(self, name: str = "", **extra) -> dict:
        from . import quick
        from .ui_control import _plain, _unquoted, words, _has

        name = str(name or extra.get("window") or extra.get("title") or "")
        ui = self._ui_ctl()
        t = _unquoted(ui.request)
        if not any(k in t for k in ("закр", "заверш", "выйди", "close", "quit", "exit")):
            return {"ok": False, "detail": "пользователь не просил закрывать окно"}
        t = _plain(ui.request)
        if not name or not any(_has(t, w) for w in words(name) if len(w) >= 3):
            # Модель могла перевести название: сверяем с тем, что назвал пользователь.
            wins = ui.d.windows()
            prior = ui._prior_window(wins)
            hits = [w for w in wins if name and ui._score(name, w) >= 50]
            if not hits or not any(ui._named(w) or (prior and w["hwnd"] == prior["hwnd"]) for w in hits):
                return {"ok": False, "detail": "пользователь не называл это окно"}
        return quick.close_app(name, self.confirm, ui=ui)

    def reminder(self, when: str = "", text: str = "", action: str = "set", **extra) -> dict:
        from . import quick

        if self.reminders is None:
            return {"ok": False, "detail": "напоминания недоступны"}
        when = str(when or extra.get("time") or extra.get("at") or "").strip().lower()
        when = i18n.when(when) or when
        action = str(action or "set").lower()
        if action in {"list", "show"}:
            return quick.run_timer(self.reminders, "timer_list", {})
        if action in {"cancel", "delete", "stop"}:
            return quick.run_timer(self.reminders, "timer_cancel", {"text": text})
        if when and not when.startswith(("через", "в ", "к ", "сегодня", "завтра", "послезавтра")):
            when = ("в " if ":" in when else "через ") + when.removeprefix("на ")
        if not str(text or "").strip():
            return quick.run_timer(self.reminders, "timer_set", {"when": when}, self.private)
        return quick.run_timer(self.reminders, "reminder_set", {"when": when, "text": text}, self.private)

    def run_code(self, code: str = "", path: str = "", save: str = "", **extra) -> dict:
        from . import code_exec

        code = code or extra.get("script") or extra.get("js") or ""
        path = path or extra.get("file") or extra.get("input") or ""
        save = save or extra.get("output") or extra.get("save_to") or ""
        inp = None
        if path:
            src = resolve_user_path(path)
            blocked = self._guard_read(src)
            if blocked:
                return {"ok": False, "detail": blocked}
            if not src.is_file():
                return {"ok": False, "detail": f"файл не найден: {src}"}
            try:
                inp = code_exec.load(src, str(extra.get("sheet") or ""))
            except Exception as exc:
                return {"ok": False, "detail": f"не удалось прочитать файл: {exc}"}
            if not str(code).strip():
                return {"ok": True, "path": str(src), **code_exec.describe(inp), "hint": "Теперь вызови run_code с code и тем же path."}
        try:
            res = code_exec.run(str(code), inp)
        except ValueError as exc:
            out = {"ok": False, "detail": str(exc)}
            if inp:
                out["input"] = code_exec.describe(inp)
                out["help"] = code_exec.HELP
            return out
        printed = "\n".join(res["out"])
        value = printed if res["none"] else res["r"]
        if res["none"] and not printed:
            return {"ok": False, "detail": "код ничего не вернул: добавь return"}
        shown = code_exec.show(value)
        if printed and not res["none"]:
            shown = printed + "\n" + shown
        out = {"ok": True, "stdout": shown[: code_exec.MAX_OUT]}
        if len(shown) > code_exec.MAX_OUT:
            out["truncated"] = True
        if inp and code_exec.empty(value):
            out["input"] = code_exec.describe(inp)
            if save and isinstance(value, (dict, list)):
                return {**out, "ok": False, "detail": "результат пустой, файл не сохранён. Проверь названия столбцов в input"}
        if save:
            dst = resolve_user_path(save)
            if dst.suffix.lower() not in code_exec.SAVE_TYPES:
                return {**out, "ok": False, "detail": "сохранить можно в " + ", ".join(sorted(code_exec.SAVE_TYPES))}
            blocked = self._guard_write(dst)
            if blocked:
                return {**out, "ok": False, "detail": blocked}
            existed = dst.exists()
            if existed and _norm(dst) not in self._created and not self.confirm("Перезапись файла", f"Перезаписать файл?\n{dst}"):
                self.unsaved = str(dst)
                return {**out, "ok": False, "detail": "перезапись отменена, файл НЕ сохранён"}
            code_exec.save(dst, value)
            if not existed:
                self._created.add(_norm(dst))
            self.unsaved = ""
            out.update(path=str(dst), detail="результат сохранён")
        return out

    def _web_denied(self, tool: str) -> dict | None:
        why = self.access.check(getattr(self.web, "mode", ""), tool)
        return {"ok": False, "detail": why} if why else None

    def browser(self, action: str = "", url: str = "", target: str = "", text: str = "", **extra) -> dict:
        denied = self._web_denied("browser")
        if denied:
            return denied
        from .web_browse import Browser

        pick = lambda *keys: next((str(extra[k]) for k in keys if extra.get(k)), "")  # noqa: E731
        if self._browser is None:
            self._browser = Browser(self.confirm, self._cancelled, request=self._ui.request if self._ui else "", last_url=self._last_url)
        return self._browser.act(action or pick("command"), url or pick("site", "link"),
                                 target or pick("element", "selector", "name"), text or pick("query", "value", "find"))

    def _advice(self, text: str) -> str:
        from .ui_control import advice, wants_code

        note = advice(text)
        if note and i18n.localized() and wants_code(text):
            from .code_exec import preview

            info = preview(text, resolve_user_path, self._guard_read)
            return i18n.prompt(note)[:-1] + "\n" + i18n.tr(info) + "]" if info else i18n.prompt(note)
        if note and wants_code(text):
            from .code_exec import preview

            info = preview(text, resolve_user_path, self._guard_read)
            if info:
                note = note[:-1] + "\n" + info + "]"
        return note

    def _close(self) -> None:
        if self._browser is not None:
            self._browser.close()
            self._browser = None

    def _cancelled(self) -> bool:
        return self.cancel_event is not None and self.cancel_event.is_set()

    def confirm(self, title: str, body: str) -> bool:
        ok = self._confirm(title, body)
        if not ok:
            self._declined = True
        return ok

    def _emit_action(self, name: str, stage: str, target: str, note: str = "", files: list[str] | None = None) -> None:
        payload = {"name": name, "stage": stage}
        if name in {"ui_inspect", "ui_type", "ui_steps"}:
            target = ""  # окно уже названо в пояснении шага
        if target:
            payload["target"] = target[:60]
        if note:
            payload["note"] = note
        if files:
            payload["files"] = files
        self.emit("action", payload)

    def _found_files(self, name: str, args: dict, result: dict) -> list[str]:
        """Найденные файлы, которые окно покажет с кнопками «Открыть» и «Папка»."""
        if not result.get("ok"):
            return []
        if name == "fs_search":
            found = result.get("files") or []
        elif name == "fs_list" and str(args.get("pattern") or "").strip():
            found = [i["path"] for i in result.get("items") or [] if not i.get("dir")]
        else:
            return []
        return list(dict.fromkeys(p for p in found if not self._guard_read(Path(p))))[:40]

    def call(self, name: str, arguments: dict[str, Any] | None) -> dict[str, Any]:
        args = arguments or {}
        if self.skills is not None and name in self.skills.offered:
            if self._ui is not None and self._ui.halted:
                return {"ok": False, "detail": self._ui.halted}
            try:
                return self.skills.call(self, name, args)
            except Exception as exc:
                return {"ok": False, "detail": str(exc)}
        if self.skills is not None and self.skills.stopped():
            return {"ok": False, "detail": "пользователь остановил навык, другие действия в этом ответе не выполняются"}
        if self.mcp is not None and str(name).startswith("mcp_"):
            if self._ui is not None and self._ui.halted:
                return {"ok": False, "detail": self._ui.halted}
            self._declined = False
            self._emit_action(name, "исполнение", tool_target(name, args))
            try:
                self.mcp.ensure(getattr(self.web, "mode", ""), self.confirm)
                result = self.mcp.call(name, args, self)
            except Exception as exc:
                result = {"ok": False, "detail": str(exc)}
            stage = "готово" if result.get("ok") else ("отменено" if self._declined or self._cancelled() else "ошибка")
            self._emit_action(name, stage, tool_target(name, args, result))
            return result
        handler = getattr(self, name, None)
        if handler is None or name.startswith("_") or name not in {item["function"]["name"] for item in TOOL_SPECS}:
            return {"ok": False, "detail": f"нет инструмента {name}"}
        self._declined = False
        if self._ui is not None and self._ui.halted:
            return {"ok": False, "detail": self._ui.halted}
        if name in web_policy.WEB_TOOLS and getattr(self.web, "mode", "") != "offline":
            # Лишнюю попытку модели выйти в сеть пользователь ошибкой не видит.
            denied = self._web_denied(name)
            if denied:
                return denied
        self._emit_action(name, "исполнение", tool_target(name, args))
        launch = self._ui is not None and name in {"app_launch", "open_path"}
        reused = self._ui.reuse(str(args.get("name") or "")) if launch and name == "app_launch" else None
        if reused:
            self._emit_action(name, "готово", tool_target(name, args, reused))
            return reused
        if launch:
            self._ui.before_launch(str(args.get("name") or Path(str(args.get("path") or "")).stem))
        try:
            result = handler(**args)
            if launch:
                result = self._ui.after_launch(result)
            elif self._ui is not None and not result.get("ok"):
                self._ui.last_error = str(result.get("detail") or "")
        except TypeError as exc:
            result = {"ok": False, "detail": f"неверные аргументы: {exc}"}
        except Exception as exc:
            result = {"ok": False, "detail": str(exc)}
        if result.get("ok"):
            stage = "готово"
        else:
            stage = "отменено" if self._declined or self._cancelled() else "ошибка"
        if name.startswith("ui_"):
            note = result.pop("step", "")
            result.pop("change", None)
            self._emit_action(name, stage, tool_target(name, args, result), note)
            return result
        self._emit_action(name, stage, tool_target(name, args, result), files=self._found_files(name, args, result))
        return result

    def _guard_read(self, path: Path) -> str | None:
        if any(_under(path, root) for root in BLOCK_ALL):
            return BLOCK_ALL_REASON
        if _under(path, SECURE_DIR):
            return "хранилище ключей Элфина закрыто"
        if self.cloud_turn and (any(_under(path, root) for root in CLOUD_BLOCK) or path.name.lower() in CLOUD_BLOCK_NAMES):
            return "этот путь закрыт, пока отвечает внешняя модель"
        return None

    def _guard_write(self, path: Path) -> str | None:
        blocked = self._guard_read(path)
        if blocked:
            return blocked
        if _under(path, ROOT / "documents"):
            return None
        for root in BLOCK_WRITE:
            if _under(path, root):
                if root == ROOT:
                    return "служебные файлы проекта менять нельзя"
                return f"запись в {root} закрыта"
        return None

    def fs_list(self, path: str = "", pattern: str = "") -> dict:
        folder = resolve_user_path(path)
        blocked = self._guard_read(folder)
        if blocked:
            return {"ok": False, "detail": blocked}
        if not folder.exists() or not folder.is_dir():
            return {"ok": False, "detail": f"папка не найдена: {folder}"}
        items = []
        for child in sorted(folder.iterdir(), key=lambda item: item.name.lower()):
            if pattern and not child.match(pattern) and pattern.lower() not in child.name.lower():
                continue
            items.append(
                {
                    "name": child.name,
                    "path": str(child),
                    "dir": child.is_dir(),
                    "size": child.stat().st_size if child.is_file() else None,
                }
            )
            if len(items) >= 200:
                break
        return {"ok": True, "path": str(folder), "items": items, "count": len(items)}

    def fs_read(self, path: str) -> dict:
        target = resolve_user_path(path)
        blocked = self._guard_read(target)
        if blocked:
            return {"ok": False, "detail": blocked}
        if not target.is_file():
            return {"ok": False, "detail": f"файл не найден: {target}"}
        if target.suffix.lower() in {".xlsx", ".xlsm"}:
            return read_workbook(target)
        data = target.read_bytes()
        if b"\x00" in data[:4096]:
            return {"ok": True, "path": str(target), "binary": True, "size": len(data), "detail": "бинарный файл, текст не извлечён"}
        text = data.decode("utf-8", errors="replace")
        return {"ok": True, "path": str(target), "text": text[:MAX_READ], "truncated": len(text) > MAX_READ}

    def fs_write(self, path: str, content: str) -> dict:
        target = resolve_user_path(path)
        blocked = self._guard_write(target)
        if blocked:
            return {"ok": False, "detail": blocked}
        if target.exists() and not self.confirm("Перезапись файла", f"Перезаписать файл?\n{target}"):
            return {"ok": False, "detail": "перезапись отменена"}
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")
        return {"ok": True, "path": str(target), "bytes": target.stat().st_size}

    def fs_mkdir(self, path: str) -> dict:
        target = resolve_user_path(path)
        blocked = self._guard_write(target)
        if blocked:
            return {"ok": False, "detail": blocked}
        target.mkdir(parents=True, exist_ok=True)
        return {"ok": True, "path": str(target)}

    def fs_copy(self, src: str, dst: str) -> dict:
        source = resolve_user_path(src)
        target = resolve_user_path(dst)
        blocked = self._guard_read(source) or self._guard_write(target)
        if not blocked and source.is_dir() and any(_under(root, source) for root in (SECURE_DIR, *(CLOUD_BLOCK if self.cloud_turn else ()))):
            blocked = "в этой папке есть закрытые данные, целиком её копировать нельзя"
        if blocked:
            return {"ok": False, "detail": blocked}
        if not source.exists():
            return {"ok": False, "detail": f"источник не найден: {source}"}
        if target.exists() and not self.confirm("Перезапись", f"Заменить существующий путь?\n{target}"):
            return {"ok": False, "detail": "копирование отменено"}
        target.parent.mkdir(parents=True, exist_ok=True)
        if source.is_dir():
            shutil.copytree(source, target, dirs_exist_ok=True)
        else:
            shutil.copy2(source, target)
        return {"ok": True, "path": str(target)}

    def fs_move(self, src: str, dst: str) -> dict:
        source = resolve_user_path(src)
        target = resolve_user_path(dst)
        blocked = self._guard_write(source) or self._guard_write(target)
        if blocked:
            return {"ok": False, "detail": blocked}
        if not source.exists():
            return {"ok": False, "detail": f"источник не найден: {source}"}
        if target.exists() and not self.confirm("Перемещение", f"Заменить существующий путь?\n{target}"):
            return {"ok": False, "detail": "перемещение отменено"}
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.move(str(source), str(target))
        return {"ok": True, "path": str(target)}

    def fs_delete(self, path: str) -> dict:
        target = resolve_user_path(path)
        blocked = self._guard_write(target)
        if blocked:
            return {"ok": False, "detail": blocked}
        if not target.exists():
            return {"ok": False, "detail": f"путь не найден: {target}"}
        if not self.confirm("Удаление", f"Удалить?\n{target}"):
            return {"ok": False, "detail": "удаление отменено"}
        if target.is_dir():
            shutil.rmtree(target)
        else:
            target.unlink()
        return {"ok": True, "path": str(target), "detail": "удалено"}

    def fs_search(self, query: str, root: str = "") -> dict:
        needle = (query or "").strip().lower()
        if not needle:
            return {"ok": False, "detail": "пустой запрос"}
        roots = [resolve_user_path(root)] if root else [
            Path.home() / "Desktop",
            Path.home() / "Documents",
            Path.home() / "Downloads",
            ROOT / "documents",
            DOWNLOAD_DIR,
        ]
        hits: list[str] = []
        deadline = time.time() + 20
        for base in roots:
            if self._guard_read(base) or not base.exists():
                continue
            for dirpath, dirnames, filenames in os.walk(base):
                dirnames[:] = [name for name in dirnames if name not in {".git", "node_modules", "__pycache__"}]
                for name in filenames:
                    if needle in name.lower():
                        hits.append(str(Path(dirpath) / name))
                        if len(hits) >= 40:
                            return {"ok": True, "files": hits}
                if time.time() > deadline:
                    return {"ok": True, "files": hits, "partial": True}
        return {"ok": True, "files": hits}

    def _load_apps(self) -> list[dict[str, str]]:
        if self._apps and time.time() - self._apps_at < 600:
            return self._apps
        if _APP_CACHE["apps"] and time.time() - _APP_CACHE["at"] < 600:
            return _APP_CACHE["apps"]
        found: dict[str, dict[str, str]] = {}
        try:
            raw = subprocess.check_output(
                ["powershell", "-NoProfile", "-Command", "Get-StartApps | ConvertTo-Json -Compress"],
                text=True,
                encoding="utf-8",
                errors="ignore",
                timeout=40,
                **hidden_kwargs(),
            )
            data = json.loads(raw) if raw.strip() else []
            if isinstance(data, dict):
                data = [data]
            for item in data:
                name = str(item.get("Name") or "").strip()
                app_id = str(item.get("AppID") or "").strip()
                if name and app_id:
                    found[name.lower()] = {"name": name, "id": app_id, "kind": "start"}
        except Exception:
            pass
        menus = [
            Path(os.environ.get("ProgramData", r"C:\ProgramData")) / r"Microsoft\Windows\Start Menu\Programs",
            Path.home() / r"AppData\Roaming\Microsoft\Windows\Start Menu\Programs",
        ]
        for menu in menus:
            if not menu.exists():
                continue
            for link in menu.rglob("*.lnk"):
                found.setdefault(link.stem.lower(), {"name": link.stem, "id": str(link), "kind": "lnk"})
        self._apps = sorted(found.values(), key=lambda item: item["name"].lower())
        self._apps_at = time.time()
        _APP_CACHE.update(apps=self._apps, at=self._apps_at)
        return self._apps

    def app_list(self, query: str = "") -> dict:
        from .ui_control import BUILTIN, LAUNCH_ALIASES

        apps = self._load_apps()
        needle = (query or "").strip().lower()
        if not any(item["name"].lower() == needle for item in apps):
            needle = i18n.app(needle)
        needle = LAUNCH_ALIASES.get(needle, needle)
        if needle in BUILTIN and not any(item["name"].lower() == needle for item in apps):
            apps = [{"name": BUILTIN[needle][0], "id": BUILTIN[needle][1], "kind": "system"}, *apps]
        if needle:
            apps = [item for item in apps if needle in item["name"].lower()]
        return {"ok": True, "apps": apps[:40], "count": len(apps)}

    def app_launch(self, name: str, args: str = "") -> dict:
        target = (name or "").strip().strip('"')
        if not target:
            return {"ok": False, "detail": "не указано приложение"}
        if getattr(self.web, "mode", "") != "offline" and web_policy.opens_web(f"{target} {args}"):
            denied = self._web_denied("browser")
            if denied:
                return denied
        path = Path(target).expanduser()
        if path.exists():
            if self.cloud_turn and path.is_file() and path.suffix.lower() not in SAFE_OPEN:
                blocked = self._guard_read(path)
                if blocked:
                    return {"ok": False, "detail": blocked}
                if not self.confirm("Запуск файла", f"Запустить файл?\n{path}\n{args}".strip()):
                    return {"ok": False, "detail": "запуск отменён"}
            return self._start_path(path, args)
        apps = self._load_apps()
        lowered = target.lower()
        from .ui_control import BUILTIN, LAUNCH_ALIASES

        if i18n.localized() and not any(item["name"].lower() == lowered for item in apps):
            lowered = i18n.app(lowered)
        if lowered in LAUNCH_ALIASES and not any(item["name"].lower() == lowered for item in apps):
            lowered = LAUNCH_ALIASES[lowered]
        exact = [item for item in apps if item["name"].lower() == lowered]
        partial = [item for item in apps if lowered in item["name"].lower()]
        chosen = (exact or partial)[:1]
        builtin = BUILTIN.get(lowered) or next((v for k, v in BUILTIN.items() if lowered.startswith(k + " ")), None)
        if builtin and not exact:
            exe = Path(os.environ.get("SystemRoot", r"C:\Windows")) / "System32" / builtin[1]
            if exe.exists():
                os.startfile(str(exe))  # noqa: S606
                return {"ok": True, "detail": f"запущено: {builtin[0]}", "name": builtin[0]}
        if not chosen:
            return {"ok": False, "detail": f"приложение не найдено: {target}", "hints": [item["name"] for item in partial[:8]]}
        item = chosen[0]
        if item["kind"] == "lnk":
            return self._start_path(Path(item["id"]), args, item["name"])
        subprocess.Popen(["explorer.exe", f"shell:AppsFolder\\{item['id']}"], close_fds=True)
        return {"ok": True, "detail": f"запущено: {item['name']}", "name": item["name"]}

    def open_path(self, path: str) -> dict:
        target = resolve_user_path(path)
        blocked = self._guard_read(target)
        if blocked:
            return {"ok": False, "detail": blocked}
        if not target.exists():
            return {"ok": False, "detail": f"путь не найден: {target}"}
        if target.suffix.lower() in RUNNABLE or (self.cloud_turn and target.is_file() and target.suffix.lower() not in SAFE_OPEN):
            return self.run_file(str(target))
        os.startfile(str(target))  # noqa: S606
        return {"ok": True, "path": str(target), "detail": "открыто программой по умолчанию"}

    def window_list(self) -> dict:
        windows = [{"title": item["title"], "pid": item["pid"]} for item in list_windows()[:40]]
        if self.cloud_turn:
            from .ui_control import blocked
            from .ui_desktop import Desktop

            desk = Desktop()
            windows = []
            for item in list_windows()[:40]:
                w = desk.info(item["hwnd"])
                if w and not blocked(w):
                    windows.append({"title": item["title"], "pid": item["pid"]})
        return {"ok": True, "windows": windows}

    def window_focus(self, title: str) -> dict:
        if self._ui is not None:
            from .ui_control import ONEC_RE

            needle = (title or "").lower()
            first = next((w for w in list_windows() if needle in w["title"].lower()), None)
            if first and ONEC_RE.search(first["title"]):
                return {"ok": False, "detail": "окна 1С закрыты для управления"}
        return switch_window(title)

    def web_search(self, query: str) -> dict:
        denied = self._web_denied("web_search")
        if denied:
            return denied
        return self.web.search(query, explicit=self.access.explicit("web_search"))

    def web_fetch(self, url: str) -> dict:
        denied = self._web_denied("web_fetch")
        if denied:
            return denied
        if not is_public_http_url(url):
            return {"ok": False, "detail": "ссылка недоступна"}
        try:
            response = httpx.get(url, timeout=25, follow_redirects=True, headers={"User-Agent": "ElfinLocal/0.1"})
            final = str(response.url)
            if not is_public_http_url(final):
                return {"ok": False, "detail": "переход на закрытый адрес отклонён"}
            text = response.text
        except Exception as exc:
            return {"ok": False, "detail": str(exc)}
        if "html" in response.headers.get("content-type", "") or text.lstrip()[:15].lower().startswith(("<!doctype", "<html")):
            from .web_browse import html_text

            title, clean = html_text(text)
            out = {"ok": True, "url": final, "status": response.status_code, "title": title, "text": clean[:4000]}
            if len(clean) < 200:
                out["hint"] = "текста почти нет: открой страницу через browser"
            return out
        clean = " ".join(text.split())
        return {"ok": True, "url": final, "status": response.status_code, "text": clean[:4000]}

    def download_file(self, url: str, path: str = "") -> dict:
        denied = self._web_denied("download_file")
        if denied:
            return denied
        if not is_public_http_url(url):
            return {"ok": False, "detail": "ссылка недоступна"}
        DOWNLOAD_DIR.mkdir(parents=True, exist_ok=True)
        if path:
            raw_path = path.strip().strip('"')
            if raw_path and not Path(raw_path).is_absolute() and "\\" not in raw_path.replace("/", "\\") and "/" not in raw_path:
                target = DOWNLOAD_DIR / Path(raw_path).name
            else:
                target = resolve_user_path(raw_path)
        else:
            name = Path(unquote(urlparse(url).path)).name or "download.bin"
            target = DOWNLOAD_DIR / name
        blocked = self._guard_write(target)
        if blocked:
            return {"ok": False, "detail": blocked}
        if target.exists() and not self.confirm("Загрузка", f"Файл уже есть. Заменить?\n{target}"):
            return {"ok": False, "detail": "загрузка отменена"}
        target.parent.mkdir(parents=True, exist_ok=True)
        tmp = target.with_suffix(target.suffix + ".part")
        written = 0
        try:
            with httpx.stream("GET", url, timeout=60, follow_redirects=True, headers={"User-Agent": "ElfinLocal/0.1"}) as response:
                final = str(response.url)
                if not is_public_http_url(final):
                    return {"ok": False, "detail": "переход на закрытый адрес отклонён"}
                response.raise_for_status()
                with tmp.open("wb") as fh:
                    for chunk in response.iter_bytes(1024 * 256):
                        if self._cancelled():
                            raise RuntimeError("загрузка прервана пользователем")
                        written += len(chunk)
                        if written > MAX_DOWNLOAD:
                            raise RuntimeError("файл больше 512 МБ")
                        fh.write(chunk)
            tmp.replace(target)
        except Exception as exc:
            if tmp.exists():
                tmp.unlink()
            return {"ok": False, "detail": str(exc)}
        return {"ok": True, "path": str(target), "bytes": written, "url": url}

    def run_file(self, path: str, args: str = "") -> dict:
        target = resolve_user_path(path)
        blocked = self._guard_read(target)
        if blocked:
            return {"ok": False, "detail": blocked}
        if not target.is_file():
            return {"ok": False, "detail": f"файл не найден: {target}"}
        suffix = target.suffix.lower()
        needs_confirm = suffix in RUNNABLE or suffix in SCRIPTS or _under(target, DOWNLOAD_DIR) or _under(target, OLD_DOWNLOAD_DIR)
        if self.cloud_turn and (args or suffix not in SAFE_OPEN):
            needs_confirm = True
        if needs_confirm and not self.confirm("Запуск файла", f"Запустить файл?\n{target}\n{args}".strip()):
            return {"ok": False, "detail": "запуск отменён"}
        return self._start_path(target, args)

    def _start_path(self, path: Path, args: str = "", label: str = "") -> dict:
        argv = split_args(args)
        command = self._script_command(path, argv)
        if command:
            return self._run_script(path, command)
        suffix = path.suffix.lower()
        if suffix in {".bat", ".cmd", ".ps1", ".vbs", ".js"}:
            launch = {
                ".ps1": ["powershell", "-NoProfile", "-File", str(path)],
                ".bat": ["cmd.exe", "/c", str(path)],
                ".cmd": ["cmd.exe", "/c", str(path)],
            }.get(suffix, ["cmd.exe", "/c", str(path)])
            subprocess.Popen([*launch, *argv], close_fds=True)
        elif argv and suffix in RUNNABLE:
            subprocess.Popen([str(path), *argv], close_fds=True)
        else:
            os.startfile(str(path))  # noqa: S606
        return {"ok": True, "path": str(path), "detail": f"запущено: {label or path.name}"}

    def _script_command(self, path: Path, argv: list[str]) -> list[str] | None:
        suffix = path.suffix.lower()
        if suffix in {".py", ".pyw"}:
            return [sys.executable, str(path), *argv]
        if suffix == ".ps1":
            return ["powershell", "-NoProfile", "-File", str(path), *argv]
        if suffix in {".bat", ".cmd"}:
            return ["cmd.exe", "/c", str(path), *argv]
        if path.name.lower() in INTERPRETERS and argv:
            return [str(path), *argv]
        return None

    def _run_cancellable(self, path: Path, command: list[str]) -> subprocess.CompletedProcess:
        proc = subprocess.Popen(
            command,
            cwd=str(path.parent),
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            encoding="utf-8",
            errors="replace",
            **hidden_kwargs(),
        )
        deadline = time.time() + SCRIPT_TIMEOUT
        while True:
            try:
                out, err = proc.communicate(timeout=0.2)
                return subprocess.CompletedProcess(command, proc.returncode, out, err)
            except subprocess.TimeoutExpired:
                stopped = self._cancelled()
                if not stopped and time.time() < deadline:
                    continue
            subprocess.run(["taskkill", "/T", "/F", "/PID", str(proc.pid)], capture_output=True, **hidden_kwargs())
            proc.kill()
            try:
                out, err = proc.communicate(timeout=3)
            except subprocess.TimeoutExpired:
                out, err = "", ""
            if stopped:
                raise InterruptedError((out or "") + "\n" + (err or ""))
            raise subprocess.TimeoutExpired(command, SCRIPT_TIMEOUT, output=out, stderr=err)

    def _run_script(self, path: Path, command: list[str]) -> dict:
        try:
            done = self._run_cancellable(path, command) if self.cancel_event is not None else subprocess.run(
                command,
                cwd=str(path.parent),
                capture_output=True,
                timeout=SCRIPT_TIMEOUT,
                text=True,
                encoding="utf-8",
                errors="replace",
                **hidden_kwargs(),
            )
        except InterruptedError as exc:
            return {"ok": False, "path": str(path), "detail": "скрипт остановлен пользователем до завершения", "stdout": str(exc).strip()[:MAX_READ]}
        except subprocess.TimeoutExpired as exc:
            out = ((exc.stdout or "") + "\n" + (exc.stderr or "")).strip()
            return {"ok": False, "path": str(path), "detail": f"скрипт не завершился за {SCRIPT_TIMEOUT} с", "stdout": out[:MAX_READ]}
        except Exception as exc:
            return {"ok": False, "path": str(path), "detail": str(exc)}
        out = (done.stdout or "").strip()
        err = (done.stderr or "").strip()
        text = out if not err else (out + "\n" + err).strip()
        return {
            "ok": done.returncode == 0,
            "path": str(path),
            "code": done.returncode,
            "stdout": text[:MAX_READ],
            "detail": "скрипт завершился" if done.returncode == 0 else f"скрипт завершился с кодом {done.returncode}",
        }
