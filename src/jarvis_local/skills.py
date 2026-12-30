"""Навыки: сохранённые цепочки шагов из инструментов Элфина.

Каждый подключённый навык модель получает как отдельный инструмент. Шаги выполняются теми же
инструментами с их проверками и подтверждениями.
"""

from __future__ import annotations

import json
import re
import sqlite3
import threading
import time
import uuid
from datetime import datetime
from pathlib import Path
from urllib.parse import quote, urlparse

from . import chat_context, experience, i18n
from .logutil import has_secret
from .paths import ROOT
from .safety import looks_like_injection

DB = ROOT / "skills" / "registry.sqlite"
PREFIX = "skill_"
MAX_SKILLS = 40
MAX_OFFERED = 12
MAX_STEPS = 12
MAX_PARAMS = 4
MAX_VALUE = 4000
PROPOSAL_TTL = 1800
CONFIRM_TITLE = "Новый навык"

# Инструмент -> (подпись шага, аргументы по порядку показа).
TOOLS: dict[str, tuple[str, tuple[str, ...]]] = {
    "get_time": ("Узнать время", ()),
    "get_load": ("Проверить загрузку компьютера", ()),
    "set_volume": ("Установить громкость", ("percent",)),
    "mute": ("Выключить звук", ()),
    "unmute": ("Включить звук", ()),
    "reminder": ("Напоминание или таймер", ("action", "when", "text")),
    "app_launch": ("Запустить программу", ("name",)),
    "app_list": ("Найти программу", ("query",)),
    "app_close": ("Закрыть окно", ("name",)),
    "window_list": ("Показать открытые окна", ()),
    "window_focus": ("Переключиться на окно", ("title",)),
    "open_path": ("Открыть файл или папку", ("path",)),
    "fs_list": ("Показать содержимое папки", ("path", "pattern")),
    "fs_read": ("Прочитать файл", ("path",)),
    "fs_search": ("Найти файлы", ("query", "root")),
    "fs_write": ("Записать файл", ("path", "content")),
    "fs_mkdir": ("Создать папку", ("path",)),
    "fs_copy": ("Скопировать", ("src", "dst")),
    "fs_move": ("Переместить", ("src", "dst")),
    "fs_delete": ("Удалить", ("path",)),
    "web_search": ("Найти в интернете", ("query",)),
    "web_fetch": ("Прочитать веб-страницу", ("url",)),
    "browser": ("Работа с сайтом", ("action", "url", "target", "text")),
    "download_file": ("Скачать файл", ("url", "path")),
    "run_code": ("Вычислить кодом", ("path", "save", "code")),
    "ui_steps": ("Действия в окне", ("window", "steps")),
    "ui_inspect": ("Посмотреть окно", ("window", "find")),
    "ui_click": ("Нажать в окне", ("window", "element", "button", "double")),
    "ui_type": ("Ввести в окне", ("window", "element", "text", "key")),
    "ui_draw": ("Нарисовать в окне", ("window", "subject", "shapes")),
}
LOCAL = {
    "get_time": "Текущие время и дата.",
    "get_load": "Загрузка процессора и памяти.",
    "set_volume": "Громкость звука, percent от 0 до 100.",
    "mute": "Выключить звук.",
    "unmute": "Включить звук.",
}
REQUIRED = {"set_volume": ("percent",), "run_code": ("code",), "ui_click": ("element",)}
READ_ONLY = {"get_time", "get_load", "app_list", "window_list", "fs_list", "fs_read", "fs_search", "web_search",
             "web_fetch", "ui_inspect"}
# Эти шаги внутри навыка подтверждаются всегда: сохранённая цепочка срабатывает без разбора каждого шага.
ASK = {"fs_write", "fs_copy", "fs_move", "download_file"}
SELF_ASK = {"fs_delete", "ui_steps", "ui_click", "ui_type", "ui_draw"}
PATH_ARGS = {"path", "src", "dst", "root", "save"}
FREE_ARGS = {("fs_write", "content"), ("web_search", "query"), ("reminder", "text"), ("ui_type", "text"),
             ("browser", "text"), ("ui_draw", "subject")}
BUILTIN = {"result", "date", "time"}
SLOT = re.compile(r"\{([a-z][a-z0-9_]{0,23})\}")
PARAM = re.compile(r"[a-z][a-z0-9_]{0,23}")
JS_TAKEN = set("data rows sheets text table columns prev params sum avg min max num round print log console window "
               "this var let const function return if else for while new in of do try class default delete".split())
BLOCKED_APPS = re.compile(
    r"powershell|pwsh|\bcmd\b|command prompt|командн\w* строк|terminal|терминал|\bbash\b|\bwsl\b|regedit|registry|реестр|"
    r"task ?m(ana)?g|диспетчер задач|\bmmc\b|gpedit|group policy|группов\w* полит|keepass|1password|bitwarden|"
    r"uninstall|деинстал|удалени|\breset\b|сброс|recovery|восстановлени|disk ?part|управлени\w* диск|disk management|"
    r"^(run|выполнить)$|msconfig|конфигураци\w* систем|system configuration", re.I)
SECRET_RE = re.compile(r"парол|password|passwd|api[_ -]?key|секретн\w* ключ|код подтверждения|private key", re.I)

TRANSLIT = dict(zip("абвгдежзийклмнопрстуфхцчшщъыьэюя",
                    "a b v g d e zh z i y k l m n o p r s t u f h ts ch sh sch _ y _ e yu ya".split()))

CREATE_RE = re.compile(
    r"(?:(?:пожалуйста|можешь|можете|давай|а)[\s,]+)*"
    r"(?:разработай|разработать|разработайте|создай|создать|создайте|сделай|сделать|добавь|добавить|придумай|придумать|"
    r"подготовь|подготовить|собери|напиши|написать|составь|составить)(?:\s+(?:мне|нам|себе|пожалуйста))*\s+"
    r"(?:(?:новый|ещё|еще|один|такой)\s+)*навык(?![а-яё])[\s,:.—-]*(.*)", re.I | re.S)
LEARN_RE = re.compile(r"научись (?:делать это сам|этому сам)\w*", re.I)
RUN_RE = re.compile(r"(?:(?:запусти|запустить|выполни|выполнить|примени|используй|вызови|включи|активируй)\s+(?:мне\s+)?)?"
                    r"навык\s+(.+)", re.I)
LIST_RE = re.compile(r"(?:(?:покажи|перечисли|какие)\s+(?:у (?:меня|тебя)\s+)?(?:есть\s+)?(?:мои\s+|твои\s+|все\s+)?навыки"
                     r"(?:\s+(?:есть|у тебя|у меня|подключены)(?:\s+есть)?)?|список навыков|мои навыки)")
FILLER = set("запусти запустить выполни выполнить примени используй вызови включи навык навыка покажи дай расскажи скажи "
             "подготовь собери проверь узнай начни сейчас пожалуйста можешь run execute start launch use skill show tell "
             "give check prepare make do my now".split())
REFUSE_RE = re.compile(r"^(?:не|нет|зачем|почему|что такое|что значит|как работает|как устроен|расскажи (?:о|про)|"
                       r"удали|отключи|забудь|измени|переименуй)\b|\bне (?:запускай|выполняй|надо|нужно|делай|включай)\b")


class SkillError(ValueError):
    pass


def _norm(s: str) -> str:
    return " ".join(re.sub(r"[^\w\s]|_", " ", (s or "").lower().replace("ё", "е")).split())


def _bare(text: str) -> str:
    t = (text or "").strip()
    for w in sorted(i18n.wake_words(), key=len, reverse=True):
        m = re.match(rf"(?:(?:hey|ok|okay|эй)[\s,]+)?{re.escape(w)}(?!\w)[\s,!.:]*", t, re.I)
        if m:
            t = t[m.end():]
            break
    return t


def _pack_match(key: str, text: str):
    if not i18n.localized():
        return None
    t = i18n._clean(text)
    for pattern in i18n.active().cmd.get(key) or []:
        rx = i18n._regex(pattern, re.I | re.S)
        m = rx.fullmatch(t) if rx else None
        if m:
            return m
    return None


def parse(raw: str) -> tuple[str, dict] | None:
    """Просьба создать навык или показать список. Разбирается раньше остальных команд."""
    t = _bare(raw)
    if not t or len(t) > 3000:
        return None
    m = CREATE_RE.fullmatch(t)
    if m:
        return "develop_skill", {"text": raw.strip(), "task": m.group(1).strip()}
    if LEARN_RE.fullmatch(t.strip(" .!")):
        return "develop_skill", {"text": raw.strip(), "task": ""}
    if LIST_RE.fullmatch(_norm(t)):
        return "list_skills", {}
    m = _pack_match("skill_create", raw)
    if m:
        return "develop_skill", {"text": raw.strip(), "task": (m.group(1) if m.groups() else "").strip(" ,:.-—")}
    if _pack_match("skill_list", raw):
        return "list_skills", {}
    return None


def _explicit(raw: str) -> str | None:
    t = _bare(raw).strip(" .!?")
    t = re.sub(r"^(?:пожалуйста|можешь|давай)[\s,]+", "", t, flags=re.I)
    m = RUN_RE.fullmatch(t) or _pack_match("skill_run", raw)
    return m.group(1).strip(" «»\"'“”") if m else None


# ---------- проверка описания ----------

def _text(v, limit: int) -> str:
    return " ".join(str(v or "").split())[:limit].strip()


def _specs() -> dict[str, dict]:
    from .agent_tools import TOOL_SPECS

    return {s["function"]["name"]: s["function"] for s in TOOL_SPECS}


def _slots(v) -> set[str]:
    return set(SLOT.findall(v)) if isinstance(v, str) else set()


def _guard():
    from .agent_tools import ToolRuntime

    return ToolRuntime(None, lambda *_: False)


def _check_value(tool: str, key: str, v: str, guard) -> None:
    """Проверка значения и при создании, и после подстановки параметров."""
    from . import agent_tools as at

    if key in PATH_ARGS:
        if v.startswith(("\\\\", "//")):
            raise SkillError("сетевые пути в навыках не поддерживаются")
        path = at.resolve_user_path(v)
        writes = (tool, key) in {("fs_write", "path"), ("fs_mkdir", "path"), ("fs_copy", "dst"), ("fs_move", "src"),
                                 ("fs_move", "dst"), ("fs_delete", "path"), ("download_file", "path"), ("run_code", "save")}
        why = guard._guard_write(path) if writes else guard._guard_read(path)
        if why:
            raise SkillError(why)
        if writes and tool != "fs_mkdir" and path.suffix.lower() in at.RUNNABLE | at.SCRIPTS | {".lnk", ".hta", ".reg", ".url", ".jar", ".wsf"}:
            raise SkillError("навык не может создавать или менять исполняемые файлы")
        if writes and "start menu" in str(path).lower():
            raise SkillError("навык не может менять автозагрузку и меню «Пуск»")
        if tool == "open_path" and path.suffix and path.suffix.lower() not in at.SAFE_OPEN and not path.is_dir():
            raise SkillError("навык открывает только папки и обычные документы")
    if tool in {"app_launch", "app_close"} and key == "name" or key in {"window", "title"}:
        from .ui_control import ONEC_RE

        if ONEC_RE.search(v) or re.search(r"(?<!\w)[1][cс](?!\w)", v, re.I):
            raise SkillError("это окно защищено, навык не может с ним работать")
        if tool == "app_launch":
            if re.search(r"[\\/:~%]", v) or Path(v).expanduser().exists() or Path(v).suffix.lower() in at.RUNNABLE | at.SCRIPTS:
                raise SkillError("программу в навыке можно указать только по названию")
            if BLOCKED_APPS.search(v):
                raise SkillError("системные программы и терминалы навык не запускает")
        elif BLOCKED_APPS.search(v) or any(w in v.lower() for w in ("пароль", "учетные данные", "учётные данные", *i18n.words("commands", "protected_windows"))):
            raise SkillError("это окно защищено, навык не может с ним работать")
    if key == "url":
        from .web_browse import to_url

        u = urlparse(to_url(v) if tool == "browser" else v)
        host = (u.hostname or "").lower()
        if u.scheme not in {"http", "https"} or "." not in host or host.endswith((".local", ".localhost", ".internal")) \
                or re.fullmatch(r"[\d.]+", host):
            raise SkillError("нужна ссылка на публичный сайт, начиная с https://")


def _when(v: str) -> str:
    w = v.strip().lower()
    w = i18n.when(w) or w
    if w and not w.startswith(("через", "в ", "к ", "сегодня", "завтра", "послезавтра")):
        w = ("в " if ":" in w else "через ") + w.removeprefix("на ")
    return w


def _check_step(tool: str, args: dict, guard, final: bool) -> None:
    from . import quick

    for key, v in args.items():
        if not isinstance(v, str) or (key == "code" and tool == "run_code"):
            continue
        if not final and _slots(v) - ({"value"} if tool == "ui_steps" else set()):
            continue
        _check_value(tool, key, v, guard)
        if tool == "set_volume" and not (v.isdigit() and 0 <= int(v) <= 100):
            raise SkillError("громкость должна быть целым числом 0–100")
        if tool == "reminder" and key == "when":
            w = _when(v)
            ok = quick.when(w) if args.get("text") else quick.duration(w.removeprefix("на ").removeprefix("через "))
            if not ok:
                raise SkillError("непонятное время напоминания, пример: «через 10 минут»")


def _step(raw, n: int, params: set[str], specs: dict, guard) -> dict:
    def bad(why: str) -> SkillError:
        return SkillError(i18n.fmt("Шаг {0}: {1}", n, i18n.tr(why)))

    if not isinstance(raw, dict):
        raise bad("шаг описан неверно")
    tool = str(raw.get("tool") or raw.get("name") or "").strip()
    tool = {"open_app": "app_launch", "close_app": "app_close", "timer_set": "reminder", "reminder_set": "reminder",
            "switch_window": "window_focus"}.get(tool, tool)
    if tool not in TOOLS:
        raise bad(i18n.fmt("инструмент «{0}» в навыках недоступен", tool[:40]))
    given = raw.get("args", raw.get("arguments", raw.get("parameters")))
    if given is None:
        given = {k: v for k, v in raw.items() if k in TOOLS[tool][1]}
    if not isinstance(given, dict):
        raise bad("шаг описан неверно")
    given = dict(given)
    if tool == "app_launch" and "app" in given:
        given.setdefault("name", given.pop("app"))
    args: dict = {}
    for key, v in given.items():
        if v in (None, "", []):
            continue
        if key not in TOOLS[tool][1]:
            raise bad(i18n.fmt("аргумент «{0}» не поддерживается", str(key)[:40]))
        if key == "double":
            if v is True or str(v).lower() == "true":
                args[key] = True
            continue
        if isinstance(v, list) and key in {"steps", "shapes"} and all(isinstance(x, str) for x in v):
            v = "; ".join(v)
        if isinstance(v, bool) or not isinstance(v, (str, int, float)):
            raise bad(i18n.fmt("аргумент «{0}» не поддерживается", key))
        v = str(int(v) if isinstance(v, float) and v.is_integer() else v)
        if key != "content":
            v = v.strip()
        if key == "percent":
            v = v.rstrip("% ")
        if len(v) > MAX_VALUE:
            raise bad("слишком длинное значение")
        if v:
            args[key] = v
    need = REQUIRED.get(tool) or tuple((specs.get(tool, {}).get("parameters") or {}).get("required") or ())
    for key in need:
        if key not in args:
            raise bad(i18n.fmt("не указан аргумент «{0}»", key))
    if tool == "reminder":
        act = args.get("action", "set").lower()
        if act not in {"set", "list", "cancel"}:
            raise bad("действие напоминания: set, list или cancel")
        args.pop("action", None)
        if act != "set":
            args["action"] = act
            args.pop("when", None)
        elif "when" not in args:
            raise bad(i18n.fmt("не указан аргумент «{0}»", "when"))
    if tool == "browser":
        from .web_browse import ACTIONS

        act = ACTIONS.get(args["action"].lower())
        if not act:
            raise bad("action: open, read, find, search, click, type, back, more")
        args["action"] = act
    if tool == "ui_type" and not (args.get("text") or args.get("key")):
        raise bad(i18n.fmt("не указан аргумент «{0}»", "text"))
    if tool == "ui_draw" and not (args.get("subject") or args.get("shapes")):
        raise bad(i18n.fmt("не указан аргумент «{0}»", "subject"))
    if tool == "ui_click" and args.get("button", "left") not in {"left", "right"}:
        raise bad(i18n.fmt("аргумент «{0}» не поддерживается", "button"))
    if tool == "ui_steps":
        from .ui_control import parse_steps

        for st in parse_steps(args["steps"]):
            if st["do"] == "window" and not _slots(st["arg"]):
                try:
                    _check_value(tool, "window", st["arg"], guard)
                except SkillError as exc:
                    raise bad(str(exc)) from None
    for key, v in args.items():
        if key == "code":
            continue
        for s in _slots(v):
            if s == "value" and tool == "ui_steps":
                continue
            if s not in params and s not in BUILTIN:
                raise bad(i18n.fmt("параметр «{0}» не объявлен", s))
            if s == "result" and (n == 1 or (tool, key) not in FREE_ARGS):
                raise bad("результат прошлого шага сюда подставить нельзя")
            if s in params and (key in {"window", "title", "key", "button", "action", "steps", "shapes", "element", "target"}
                                or (tool, key) in {("app_launch", "name"), ("app_close", "name")}):
                raise bad(i18n.fmt("в аргумент «{0}» параметр подставлять нельзя", key))
            if s in params and key == "url" and _slots(urlparse(v).netloc or v):
                raise bad("адрес сайта должен быть задан заранее")
    try:
        _check_step(tool, args, guard, False)
    except SkillError as exc:
        raise bad(str(exc)) from None
    return {"tool": tool, "args": args}


def validate(raw) -> dict:
    """Приводит описание навыка к единому виду или объясняет, что не так."""
    if not isinstance(raw, dict):
        raise SkillError("описание навыка не разобрано")
    name = _text(raw.get("name") or raw.get("title"), 60).strip(" «»\"'“”.")
    desc = _text(raw.get("description"), 300)
    if len(_norm(name)) < 2:
        raise SkillError("у навыка нет названия")
    if not desc:
        raise SkillError("у навыка нет описания")
    params = []
    given = raw.get("params") or raw.get("parameters") or []
    if isinstance(given, dict):
        given = [{"name": k, "description": v if isinstance(v, str) else (v or {}).get("description", "")} for k, v in given.items()]
    for p in given if isinstance(given, list) else []:
        p = {"name": p} if isinstance(p, str) else p
        if not isinstance(p, dict):
            continue
        key = str(p.get("name") or "").strip().lower()
        if not PARAM.fullmatch(key) or key in BUILTIN or key in JS_TAKEN or key == "value":
            raise SkillError(i18n.fmt("недопустимое имя параметра «{0}»", key[:30]))
        if any(q["name"] == key for q in params):
            continue
        params.append({"name": key, "description": _text(p.get("description"), 120) or key,
                       "default": _text(p.get("default"), 300)})
    if len(params) > MAX_PARAMS:
        raise SkillError(i18n.fmt("в навыке может быть не больше {0} параметров", MAX_PARAMS))
    steps = raw.get("steps")
    if not isinstance(steps, list) or not steps:
        raise SkillError("в навыке нет шагов")
    if len(steps) > MAX_STEPS:
        raise SkillError(i18n.fmt("в навыке может быть не больше {0} шагов", MAX_STEPS))
    keys = {p["name"] for p in params}
    specs, guard = _specs(), _guard()
    clean = [_step(s, i, keys, specs, guard) for i, s in enumerate(steps, 1)]
    used = " ".join(str(v) for s in clean for v in s["args"].values())
    params = [p for p in params if re.search(rf"\b{p['name']}\b", used)]
    phrases = raw.get("phrases") or raw.get("triggers") or []
    phrases = [phrases] if isinstance(phrases, str) else phrases if isinstance(phrases, list) else []
    phrases = [x for x in dict.fromkeys(_text(p, 80).strip(" «»\"'“”.!?") for p in phrases) if len(_norm(x)) >= 3][:5]
    out = {"name": name, "description": desc, "phrases": phrases, "params": params, "steps": clean}
    blob = json.dumps(out, ensure_ascii=False)
    if has_secret(blob) or SECRET_RE.search(blob) or i18n.mentions(blob, "secret_words"):
        raise SkillError("навыки с паролями и ключами не сохраняются")
    if looks_like_injection(blob):
        raise SkillError("такой навык сохранить нельзя")
    return out


def _asks(tool: str, a: dict) -> bool:
    return (tool in ASK or tool == "app_close" or (tool == "run_code" and bool(a.get("save")))
            or (tool == "browser" and a.get("action") in {"click", "type"}))


def risky(step: dict) -> bool:
    return step["tool"] in SELF_ASK or _asks(step["tool"], step["args"])


def changes(skill: dict) -> bool:
    for s in skill["steps"]:
        if s["tool"] in READ_ONLY or (s["tool"] == "run_code" and not s["args"].get("save")):
            continue
        if s["tool"] == "reminder" and s["args"].get("action") == "list":
            continue
        if s["tool"] == "browser" and s["args"].get("action") not in {"click", "type"}:
            continue
        return True
    return False


# ---------- показ ----------

def step_line(step: dict, limit: int = 600) -> str:
    tool, a = step["tool"], step["args"]
    label, order = TOOLS[tool]
    parts = []
    for key in order:
        if key not in a:
            continue
        v = a[key]
        if key == "percent":
            v = f"{v}%"
        elif key == "double":
            v = i18n.tr("двойной щелчок")
        elif key == "save":
            v = i18n.fmt("сохранить в {0}", v)
        elif key == "action" and tool == "reminder":
            v = i18n.tr("показать список" if v == "list" else "отменить")
        elif key == "key":
            v = i18n.fmt("клавиша {0}", v)
        parts.append(chat_context.clip(str(v), limit))
    sep = " → " if tool in {"fs_copy", "fs_move"} else " · "
    return i18n.tr(label) + (": " + sep.join(parts) if parts else "")


def view(skill: dict) -> dict:
    """Навык для окна: подписи шагов уже на языке интерфейса."""
    trials = skill.get("trials") or {}
    lines = []
    for i, s in enumerate(skill["steps"], 1):
        line = step_line(s, MAX_VALUE)
        if str(i) in trials:
            line += "\n" + i18n.fmt("Пробный результат: {0}", trials[str(i)])
        lines.append({"line": line, "risky": risky(s)})
    return {**skill, "lines": lines, "risky": any(risky(s) for s in skill["steps"])}


def describe(skill: dict) -> str:
    out = [skill["name"], skill["description"], ""]
    if skill["phrases"]:
        out.append(i18n.fmt("Фразы вызова: {0}", "; ".join(skill["phrases"])))
    for p in skill["params"]:
        out.append(i18n.fmt("Параметр {0}: {1}", "{" + p["name"] + "}", p["description"])
                   + (f" ({p['default']})" if p["default"] else ""))
    out.append(i18n.tr("Шаги:"))
    for i, s in enumerate(skill["steps"], 1):
        mark = " " + i18n.tr("(спросит подтверждение)") if risky(s) else ""
        out.append(f"{i}. {step_line(s, MAX_VALUE)}{mark}")
        trial = (skill.get("trials") or {}).get(str(i))
        if trial:
            out.append(i18n.fmt("Пробный результат: {0}", trial))
    return "\n".join(out)


# ---------- составление ----------

DRAFT_PROMPT = (
    "Ты составляешь навык для помощника на компьютере с Windows. Навык — это постоянная цепочка вызовов готовых инструментов. "
    "Ответь одним объектом JSON без пояснений и без Markdown. Поля: "
    "name — короткое название из 1–4 слов; description — одно предложение о том, что делает навык; "
    "phrases — список из 2–3 коротких характерных фраз, которыми пользователь попросит именно это (без примеров значений параметров); "
    "params — список параметров, только если пользователь хочет задавать значение при каждом вызове, иначе пустой список; у параметра поля name (латиницей в нижнем регистре), description и необязательное default; "
    "steps — список шагов, каждый с полями tool и args. "
    "В значениях аргументов параметр подставляется его именем в фигурных скобках. Так же подставляются date (сегодняшняя дата), time (время) и result (результат предыдущего шага, только в content, text и query поиска в интернете). "
    "В коде run_code параметры доступны как переменные с теми же именами и в объекте params, результат предыдущего шага — в переменной prev; фигурные скобки для подстановки там не нужны. "
    "Бери минимум шагов. Не добавляй лишних проверок и поиска программ. Программу запускай по названию. "
    "web_search сам читает найденные страницы, после него web_fetch не нужен. В run_code текущая дата доступна через new Date(), а ближайшая будущая дата вроде 1 января берётся в следующем году, если в этом уже прошла. "
    "Итоги всех шагов помощник перескажет сам. "
    "Папки пользователя указывай как desktop, documents, downloads. "
    "Если просьба опасна, требует недоступных инструментов или неясна, верни объект с единственным полем error и короткой причиной."
)


def _catalog() -> str:
    rows = [f"- {k}({', '.join(TOOLS[k][1])}): {i18n.tr(v)}" for k, v in LOCAL.items()]
    for k, f in _specs().items():
        if k in TOOLS:
            rows.append(f"- {k}({', '.join(TOOLS[k][1])}): {i18n.tr(f['description'])}")
    return "\n".join(rows)


def _json(text: str):
    from .openai_client import strip_thoughts

    t = strip_thoughts(text or "")
    start = t.find("{")
    while start >= 0:
        try:
            obj, _ = json.JSONDecoder(strict=False).raw_decode(t[start:])
            if isinstance(obj, dict):
                return obj
        except ValueError:
            pass
        start = t.find("{", start + 1)
    return None


def _trial(skill: dict) -> dict[str, str]:
    """Пробный запуск вычислений, которым не нужны входные данные."""
    from . import code_exec

    defaults = {p["name"]: p["default"] for p in skill["params"] if p["default"]}
    guard = _guard()
    prev = ""
    seen: dict[str, str] = {}
    for i, s in enumerate(skill["steps"], 1):
        a = s["args"]
        before, prev = prev, None
        try:
            known = {k: _fill(s["tool"], k, v, defaults) for k, v in a.items() if k != "code"}
            _check_step(s["tool"], known, guard, False)
        except SkillError as exc:
            raise SkillError(i18n.fmt("Шаг {0}: {1}", i, i18n.tr(str(exc)))) from None
        if s["tool"] in {"get_time", "get_load"}:
            prev = output(_local(None, s["tool"], {}))
        if s["tool"] != "run_code" or a.get("path") or skill["params"] or (before is None and re.search(r"\bprev\b", a["code"])):
            continue
        try:
            res = code_exec.run(_js(a["code"], {}, before or ""))
        except ValueError as exc:
            raise SkillError(i18n.fmt("Шаг {0}: {1}", i, i18n.tr(str(exc)))) from None
        except ImportError:
            raise SkillError("модуль вычислений недоступен") from None
        if res["none"] and not res["out"]:
            raise SkillError(i18n.fmt("Шаг {0}: {1}", i, i18n.tr("код ничего не вернул: добавь return")))
        prev = "\n".join(res["out"]) if res["none"] else code_exec.show(res["r"])
        seen[str(i)] = chat_context.clip(prev, 300)
    return seen


def draft(task: str, ask, name: str = "", context: str = "") -> dict:
    """Просит модель составить навык. `ask(messages)` возвращает текст ответа."""
    from . import code_exec
    from .agent_tools import resolve_user_path

    system = i18n.instructed(DRAFT_PROMPT) + "\n\n" + i18n.tr("Доступные инструменты:") + "\n" + _catalog()
    user = i18n.fmt("Задача навыка: {0}", task or "-")
    if name:
        user += "\n" + i18n.fmt("Название навыка: {0}", name)
    if context:
        user += "\n" + i18n.fmt("Недавняя задача из диалога, возьми её за основу:\n{0}", context)
    info = code_exec.preview(f"{task}\n{context}", resolve_user_path, _guard()._guard_read)
    if info:
        user += "\n" + i18n.tr(info)
    messages = [{"role": "system", "content": system}, {"role": "user", "content": user}]
    error = "модель не вернула описание навыка"
    fallback, checked = None, False
    for attempt in range(4):
        try:
            reply = ask(messages)
        except SkillError:
            if fallback:
                break
            raise
        if not reply:
            break
        raw = _json(reply)
        if raw is None:
            error = "модель не вернула описание навыка"
        elif raw.get("error") and not raw.get("steps"):
            if fallback:
                break
            raise SkillError(_text(raw["error"], 300))
        else:
            if name:
                raw["name"] = name
            try:
                skill = validate(raw)
                trials = _trial(skill)
                if trials:
                    # Пробный итог виден только в предложении: validate при сохранении его отбрасывает.
                    skill["trials"] = trials
                    if not checked and attempt < 3:
                        checked, fallback = True, skill
                        shown = "; ".join(f"{k}: {v}" for k, v in trials.items())
                        messages += [{"role": "assistant", "content": reply[:6000]},
                                     {"role": "user", "content": i18n.fmt("Сейчас {0}. Пробный запуск вычислений (номер шага: результат): {1}. Если результат неверный или неправдоподобный, исправь код. В любом случае верни JSON навыка целиком.",
                                                                          datetime.now().strftime("%Y-%m-%d %H:%M"), shown)}]
                        continue
                return skill
            except SkillError as exc:
                error = str(exc)
        messages += [{"role": "assistant", "content": reply[:6000]},
                     {"role": "user", "content": i18n.fmt("Описание не подошло: {0}. Исправь и верни JSON целиком.", i18n.tr(error))}]
    if fallback:
        return fallback
    raise SkillError(error)


def recent_task(history: list[dict]) -> str:
    request, steps, why = experience.extract(history)
    if why or any(s.startswith(PREFIX) for s in steps):
        return ""
    return request + "\n" + "\n".join(steps)


# ---------- хранение ----------

def slug(name: str) -> str:
    t = "".join(TRANSLIT.get(c, c) for c in _norm(name).replace("ь", "").replace("ъ", ""))
    return re.sub(r"[^a-z0-9]+", "_", t).strip("_")[:32].strip("_") or "custom"


class SkillStore:
    def __init__(self, path: Path | None = None) -> None:
        path = Path(path or DB)
        path.parent.mkdir(parents=True, exist_ok=True)
        self.lock = threading.RLock()
        self.db = sqlite3.connect(path, check_same_thread=False)
        self.db.execute("CREATE TABLE IF NOT EXISTS skills (id TEXT PRIMARY KEY, tool TEXT UNIQUE, body TEXT, "
                        "enabled INTEGER, created_at REAL, runs INTEGER DEFAULT 0, last_run REAL DEFAULT 0)")
        self.db.commit()
        self.proposals: dict[str, tuple[float, dict]] = {}

    @staticmethod
    def _row(r) -> dict:
        return {**json.loads(r[2]), "id": r[0], "tool": r[1], "enabled": bool(r[3]), "created_at": r[4],
                "runs": r[5] or 0, "last_run": r[6] or 0}

    def list(self) -> list[dict]:
        with self.lock:
            rows = self.db.execute("SELECT id, tool, body, enabled, created_at, runs, last_run FROM skills ORDER BY created_at DESC").fetchall()
        return [self._row(r) for r in rows]

    def get(self, sid: str) -> dict | None:
        return next((s for s in self.list() if s["id"] == sid), None)

    def active(self) -> list[dict]:
        return [s for s in self.list() if s["enabled"]]

    def _room(self, skill: dict) -> None:
        rows = self.list()
        if len(rows) >= MAX_SKILLS:
            raise SkillError("сохранено слишком много навыков, удали ненужные")
        if any(_norm(s["name"]) == _norm(skill["name"]) for s in rows):
            raise SkillError(i18n.fmt("навык «{0}» уже есть", skill["name"]))

    def propose(self, skill: dict) -> str:
        """Предложение ждёт подтверждения в памяти и на диск не попадает."""
        self._room(skill)
        token = uuid.uuid4().hex
        with self.lock:
            now = time.time()
            self.proposals = {k: v for k, v in self.proposals.items() if now - v[0] < PROPOSAL_TTL}
            self.proposals[token] = (now, skill)
        return token

    def proposal(self, token: str) -> dict:
        with self.lock:
            hit = self.proposals.get(token)
        if not hit or time.time() - hit[0] > PROPOSAL_TTL:
            raise SkillError("предложение устарело, составь навык заново")
        return hit[1]

    def discard(self, token: str) -> None:
        with self.lock:
            self.proposals.pop(token, None)

    def accept(self, token: str) -> dict:
        with self.lock:
            skill = validate(self.proposal(token))
            self._room(skill)
            taken = {s["tool"] for s in self.list()}
            base = tool = PREFIX + slug(skill["name"])
            n = 2
            while tool in taken:
                tool, n = f"{base}_{n}", n + 1
            sid = uuid.uuid4().hex[:12]
            self.db.execute("INSERT INTO skills (id, tool, body, enabled, created_at) VALUES (?,?,?,1,?)",
                            (sid, tool, json.dumps(skill, ensure_ascii=False), time.time()))
            self.db.commit()
            self.proposals.pop(token, None)
        return self.get(sid)

    def set_enabled(self, sid: str, on: bool) -> dict:
        with self.lock:
            skill = self.get(sid)
            if not skill:
                raise SkillError("навык не найден")
            if on:
                validate(skill)
            self.db.execute("UPDATE skills SET enabled=? WHERE id=?", (int(on), sid))
            self.db.commit()
        return self.get(sid)

    def delete(self, sid: str) -> None:
        with self.lock:
            if not self.db.execute("DELETE FROM skills WHERE id=?", (sid,)).rowcount:
                raise SkillError("навык не найден")
            self.db.commit()

    def count_run(self, sid: str) -> None:
        with self.lock:
            self.db.execute("UPDATE skills SET runs=runs+1, last_run=? WHERE id=?", (time.time(), sid))
            self.db.commit()


# ---------- подбор ----------

def _stems(text: str) -> set[str]:
    out = set()
    for w in _norm(text).split():
        if w in FILLER or w in experience.STOP or (len(w) < 3 and not w.isdigit()):
            continue
        if re.search("[а-я]", w):
            out.add(w[: max(4, min(5, len(w) - 2))] if len(w) > 4 else w)
        else:
            out.add(re.sub(r"(ing|es|s|ed)$", "", w) if len(w) > 4 else w)
    return out


def _score(skill: dict, text: str) -> float:
    """1.0 — точное совпадение, от 0.7 — уверенное."""
    q_text, q = _norm(text), _stems(text)
    best = 0.0
    for key in (skill["name"], *skill["phrases"]):
        k_text, k = _norm(key), _stems(key)
        if k_text == q_text:
            return 1.0
        if not k or not q:
            continue
        common = len(k & q)
        cover, share = common / len(k), common / len(q)
        if cover == 1 and (len(k) > 1 or len(q) <= 2 or skill["params"]):
            # Просьба с параметром законно длиннее названия.
            best = max(best, 0.95 if share == 1 else 0.8 if skill["params"] or share >= 0.5 else 0.5)
        elif common >= 2 and cover >= 0.6:
            best = max(best, 0.75 if share >= 0.6 else 0.5)
        elif common:
            best = max(best, 0.3 * cover)
    d = _stems(skill["description"])
    common = len(d & q)
    if common >= 2:
        best = max(best, min(0.6, common / len(q) * 0.6))
    return best


def _refused(text: str) -> bool:
    t = _norm(_bare(text))
    if REFUSE_RE.search(t):
        return True
    pack = i18n.active()
    return bool(not pack.source and ((pack.negation and pack.negation.search(text)) or _pack_match("skill_skip", text)))


def match(store: SkillStore, text: str) -> tuple[dict | None, str]:
    """(навык, вид совпадения): exact, likely, off (отключён) или missing."""
    rows = store.list()
    asked = _explicit(text)
    if asked is not None:
        ranked = sorted(((_score(s, asked), s) for s in rows), key=lambda x: -x[0])
        if ranked and ranked[0][0] >= 0.7:
            s = ranked[0][1]
            return s, "exact" if s["enabled"] else "off"
        if re.match(r"(?:(?:пожалуйста|можешь|давай)[\s,]+)?(?:запусти|выполни|примени|используй|вызови)", _bare(text), re.I) \
                or (not RUN_RE.fullmatch(_bare(text).strip(" .!?")) and _pack_match("skill_run", text)):
            return None, "missing"
        return None, ""
    if not rows or len(text) > 300 or _refused(text):
        return None, ""
    ranked = sorted(((_score(s, _bare(text)), s) for s in rows if s["enabled"]), key=lambda x: -x[0])
    if not ranked or ranked[0][0] < 0.7:
        return None, ""
    top, s = ranked[0]
    if len(ranked) > 1 and ranked[1][0] == top:
        return None, ""
    return s, "exact" if top >= 0.95 else "likely"


def spec(skill: dict) -> dict:
    about = i18n.fmt("Навык пользователя «{0}»: {1}", skill["name"], skill["description"])
    if skill["phrases"]:
        about += " " + i18n.fmt("Вызывай на просьбы вроде: {0}.", "; ".join(skill["phrases"][:3]))
    props = {p["name"]: {"type": "string", "description": p["description"]} for p in skill["params"]}
    params: dict = {"type": "object", "properties": props}
    need = [p["name"] for p in skill["params"] if not p["default"]]
    if need:
        params["required"] = need
    return {"type": "function", "function": {"name": skill["tool"], "description": about, "parameters": params}}


def hint(skill: dict, kind: str) -> str:
    if kind == "exact":
        return i18n.fmt("[Служебная пометка, не упоминай её. Для этой просьбы у пользователя есть навык «{0}». "
                        "Первым же действием вызови инструмент {1}. После его результата ответь пользователю и не повторяй шаги навыка другими инструментами.]",
                        skill["name"], skill["tool"])
    return i18n.fmt("[Служебная пометка, не упоминай её. На эту просьбу похож навык пользователя «{0}». "
                    "Если просьба об этом, вызови инструмент {1} и не повторяй его шаги другими инструментами.]",
                    skill["name"], skill["tool"])


class Turn:
    """Навыки, доступные модели в одном ходе."""

    def __init__(self, store: SkillStore, text: str, found: dict | None = None, kind: str = "") -> None:
        self.store, self.text = store, text
        rows = store.active()
        if len(rows) > MAX_OFFERED:
            keep = {s["id"] for s in sorted(rows, key=lambda s: -_score(s, text))[:MAX_OFFERED]}
            rows = [s for s in rows if s["id"] in keep]
        self.offered = {s["tool"]: s for s in sorted(rows, key=lambda s: s["tool"])}
        self.found = found if found and found["tool"] in self.offered else None
        self.kind = kind if self.found else ""
        self.ran: dict[str, dict] = {}

    def specs(self) -> list[dict]:
        return [spec(s) for s in self.offered.values()]

    def first(self) -> dict | None:
        """Инструмент, который модель должна вызвать первым при точном совпадении."""
        return spec(self.found) if self.kind == "exact" else None

    def needs_args(self) -> bool:
        return bool(self.found and any(not p["default"] for p in self.found["params"]))

    def stopped(self) -> bool:
        return any(r.get("cancelled") for r in self.ran.values())

    def report(self) -> str:
        return "\n\n".join(report(r) for r in self.ran.values())

    def call(self, rt, name: str, args: dict) -> dict:
        offered = self.offered.get(name)
        skill = self.store.get(offered["id"]) if offered else None
        if not skill or not skill["enabled"]:
            return {"ok": False, "detail": "этот навык отключён или удалён"}
        if name in self.ran:
            return self.ran[name]
        matched = self.found is not None and self.found["id"] == skill["id"]
        approved = matched or _score(skill, self.text) >= 0.5
        if not matched and changes(skill) and _score(skill, self.text) < 0.5:
            # Модель выбрала навык сама, например по тексту со страницы.
            body = i18n.fmt("Выполнить навык «{0}»?", skill["name"]) + "\n\n" + "\n".join(
                f"{i}. {step_line(s, 300)}" for i, s in enumerate(skill["steps"], 1))
            if not rt.confirm("Запуск навыка", body):
                self.ran[name] = {"ok": False, "cancelled": True, "detail": "пользователь отменил запуск навыка"}
                return self.ran[name]
            approved = True
        res = run(rt, skill, args, approved)
        if res.get("ok") and not rt.private:
            self.store.count_run(skill["id"])
        if not res.get("missing"):
            self.ran[name] = res
        return res


# ---------- выполнение ----------

def _js(code: str, values: dict, prev: str) -> str:
    for k, v in values.items():
        lit = json.dumps(v, ensure_ascii=False)
        code = re.sub(r"(['\"])\{" + k + r"\}\1", lambda _m: lit, code)
        code = re.sub(r"(?<=[=(,\[:+*/<>!&|?-])(\s*)\{" + k + r"\}|(?<=return)(\s+)\{" + k + r"\}",
                      lambda _m: (_m.group(1) or _m.group(2) or "") + f"params.{k}", code)
    try:
        parsed = json.loads(prev)
    except ValueError:
        parsed = prev
    head = f"var params = JSON.parse({json.dumps(json.dumps(values))}); var prev = JSON.parse({json.dumps(json.dumps(parsed))});\n"
    for k in values:
        if not re.search(rf"\b(?:let|const|var|function)\s+{k}\b", code):
            head += f"var {k} = params.{k};\n"
    from .code_exec import _clean

    return head + _clean(code)


def _fill(tool: str, key: str, v, values: dict):
    if not isinstance(v, str):
        return v

    def one(m):
        k = m.group(1)
        if k not in values:
            return m.group(0)
        val = values[k]
        if key == "url":
            return quote(val, safe="")
        if key in PATH_ARGS and k not in BUILTIN and v.strip() != m.group(0) and re.search(r"[\\/:]|\.\.", val):
            raise SkillError("в этой части пути нельзя указывать другую папку")
        return val

    return SLOT.sub(one, v)


def output(res: dict) -> str:
    """Главное из результата шага одним текстом."""
    for key in ("stdout", "text"):
        if isinstance(res.get(key), str) and res[key].strip():
            return res[key]
    if res.get("sources"):
        return "\n".join(f"{s.get('title', '')} ({s.get('url', '')}): {s.get('fragment', '')}" for s in res["sources"][:3])
    for key, field in (("items", "name"), ("windows", "title"), ("apps", "name"), ("files", "")):
        if isinstance(res.get(key), list):
            return "\n".join(str(x.get(field, "")) if isinstance(x, dict) else str(x) for x in res[key])
    return i18n.tr(str(res.get("detail") or res.get("summary") or res.get("path") or ""))


def _compact(res: dict, limit: int) -> dict:
    out = {k: v for k, v in res.items() if k in {"ok", "detail", "path", "url", "title", "window", "count", "name", "value"}}
    if res.get("sources"):
        out["sources"] = [{"title": s.get("title", ""), "url": s.get("url", ""), "fragment": s.get("fragment", "")} for s in res["sources"][:3]]
        return out
    text = output(res)
    if text and text not in (out.get("detail"), out.get("path"), i18n.tr(str(out.get("detail") or ""))):
        out["output"] = chat_context.clip(text, limit)
    elif not text:
        rest = {k: v for k, v in res.items() if k not in out and k not in {"hwnd", "pid", "next", "hint"}}
        if rest:
            out["output"] = chat_context.clip(json.dumps(rest, ensure_ascii=False, default=str), limit)
    return out


def _windows(rt):
    from .ui_control import blocked
    from .windows_ops import list_windows

    desk = rt._ui_ctl().d
    for item in list_windows():
        w = desk.info(item["hwnd"])
        yield item, (blocked(w) if w else "окно недоступно")


def _local(rt, tool: str, a: dict) -> dict:
    from . import quick, windows_ops as ops

    if tool == "get_time":
        now = datetime.now()
        return {"ok": True, "text": now.strftime("%Y-%m-%d %H:%M")}
    if tool == "get_load":
        return ops.get_load()
    if tool == "set_volume":
        return ops.set_volume(int(a["percent"]))
    if tool in {"mute", "unmute"}:
        return ops.mute(tool == "mute")
    if tool == "app_close":
        # Согласие на этот шаг уже получено.
        return quick.close_app(a["name"], lambda *_: not rt._cancelled(), ui=rt._ui_ctl())
    if tool == "window_list":
        return {"ok": True, "windows": [{"title": w["title"]} for w, why in _windows(rt) if not why][:40]}
    if tool == "window_focus":
        needle = a["title"].lower()
        hit = next(((w, why) for w, why in _windows(rt) if needle in w["title"].lower()), None)
        if hit and hit[1]:
            return {"ok": False, "detail": hit[1]}
        return ops.switch_window(a["title"])
    raise SkillError("шаг описан неверно")


def _ask_text(skill: dict, tool: str, a: dict) -> str:
    from .agent_tools import resolve_user_path

    target = a.get("dst") or a.get("save") or a.get("path") or ""
    if tool == "run_code":
        target = a.get("save") or ""
    exists = bool(target) and resolve_user_path(target).exists()
    lead = i18n.fmt("Навык «{0}» хочет выполнить действие. Разрешить?", skill["name"])
    if exists:
        lead += "\n" + i18n.tr("Существующий файл или папка будут заменены.")
    shown = dict(a)
    shown.pop("code", None)
    return lead + "\n\n" + step_line({"tool": tool, "args": shown}, 500)


def _exec(rt, skill: dict, tool: str, a: dict) -> dict:
    from . import llm_stream
    from .agent_tools import SAFE_OPEN, resolve_user_path

    if tool == "open_path":
        p = resolve_user_path(a["path"])
        if p.is_file() and p.suffix.lower() not in SAFE_OPEN:
            return {"ok": False, "detail": "навык открывает только папки и обычные документы"}
    if tool == "app_launch":
        hits = rt.app_list(a["name"]).get("apps") or []
        if hits and BLOCKED_APPS.search(f"{hits[0]['name']} {Path(hits[0].get('id', '')).name}"):
            return {"ok": False, "detail": "системные программы и терминалы навык не запускает"}
    from .web_policy import WEB_TOOLS

    if tool in WEB_TOOLS and hasattr(rt, "_web_denied"):
        denied = rt._web_denied(tool)
        if denied:
            return denied
    asked = _asks(tool, a)
    if asked:
        if not rt.confirm("Действие навыка", _ask_text(skill, tool, a)):
            return {"ok": False, "detail": "пользователь отменил шаг"}
        if rt._cancelled():
            return {"ok": False, "detail": "остановлено пользователем"}
    if tool in LOCAL or tool in {"app_close", "window_list", "window_focus"}:
        target = f"{a['percent']}%" if tool == "set_volume" else a.get("name") or a.get("title") or ""
        rt._declined = False
        rt._emit_action(tool, "исполнение", target)
        try:
            res = _local(rt, tool, a)
        except Exception as exc:  # noqa: BLE001
            res = {"ok": False, "detail": str(exc)}
        rt._emit_action(tool, "готово" if res.get("ok") else "отменено" if rt._declined else "ошибка", target)
        return res
    if asked:
        # Согласие уже получено на этот же шаг, второй раз не спрашиваем.
        original = rt._confirm
        rt._confirm = lambda *_: not rt._cancelled()
        try:
            return rt.call(tool, a)
        finally:
            rt._confirm = original
    return llm_stream.call_tool(rt, tool, a, rt.cancel_event)


def _intent(skill: dict) -> str:
    """Окна из одобренного навыка считаются названными пользователем."""
    from .ui_control import parse_steps

    parts = []
    for s in skill["steps"]:
        a = s["args"]
        if s["tool"] == "app_launch":
            parts.append(f"открой {a['name']}")
        if s["tool"].startswith("ui_"):
            if a.get("window"):
                parts.append(("открой " if s["tool"] == "ui_steps" else "в окне ") + a["window"])
            if s["tool"] == "ui_steps":
                parts += [f"открой {st['arg']}" for st in parse_steps(a["steps"]) if st["do"] == "window"]
    return ". ".join(parts)


def run(rt, skill: dict, args: dict | None = None, approved: bool = True) -> dict:
    args = args or {}
    try:
        body = validate(skill)
    except SkillError as exc:
        return {"ok": False, "detail": str(exc)}
    values = {}
    for p in body["params"]:
        v = args.get(p["name"])
        v = _text(v if v not in (None, "") else p["default"], 500)
        if not v:
            return {"ok": False, "missing": p["name"],
                    "detail": i18n.fmt("не указан параметр «{0}»: {1}. Если его нет в просьбе, спроси пользователя", p["name"], p["description"])}
        values[p["name"]] = v
    now = datetime.now()
    ui = rt._ui_ctl()
    saved = (ui.request, ui.learned)
    intent = _intent(body)
    if intent:
        ui.learned = intent
    access = getattr(rt, "access", None)
    if access is not None:
        # Сетевые шаги навыка, который выбрал пользователь, считаются его просьбой.
        access.skill = approved
    rt._emit_action("run_skill", "исполнение", body["name"])
    done: list[dict] = []
    prev, stage, error = "", "готово", ""
    limit = max(800, 9000 // len(body["steps"]))
    try:
        for i, s in enumerate(body["steps"], 1):
            if rt._cancelled():
                stage, error = "отменено", "остановлено пользователем"
                break
            tool = s["tool"]
            slots = {**values, "result": prev[:MAX_VALUE], "date": now.strftime("%Y-%m-%d"), "time": now.strftime("%H-%M")}
            rt._declined = False
            try:
                a = {k: (_js(v, values, prev) if k == "code" else _fill(tool, k, v, slots)) for k, v in s["args"].items()}
                _check_step(tool, a, rt, True)
                res = _exec(rt, body, tool, a)
            except SkillError as exc:
                res = {"ok": False, "detail": str(exc)}
            done.append({"step": i, "tool": tool, **_compact(res, limit)})
            if not res.get("ok"):
                stage = "отменено" if rt._declined or rt._cancelled() else "ошибка"
                error = i18n.fmt("Шаг {0}: {1}", i, i18n.tr(str(res.get("detail") or "не выполнен")))
                break
            prev = output(res)
    except Exception:
        stage = "ошибка"
        raise
    finally:
        ui.request, ui.learned = saved
        if access is not None:
            access.skill = False
        rt._emit_action("run_skill", stage, body["name"])
    out: dict = {"ok": stage == "готово", "skill": body["name"], "steps": done}
    if error:
        out["detail"] = error
        if stage == "отменено":
            out["cancelled"] = True
            out["next"] = "Пользователь остановил навык. Не выполняй его шаги другими инструментами."
        else:
            out["next"] = "Скажи пользователю, на каком шаге остановился навык и почему."
    else:
        out["next"] = "Навык выполнен. Ответь пользователю по этим результатам."
    return out


def report(res: dict) -> str:
    """Итог навыка без участия модели."""
    lines = []
    for s in res.get("steps") or []:
        if not s.get("ok"):
            continue
        text = s.get("output") or "\n".join(f"{x['title']}: {x['url']}" for x in s.get("sources") or []) or i18n.tr(str(s.get("detail") or s.get("path") or ""))
        if text:
            lines.append(chat_context.clip(text, 1500))
    head = i18n.fmt("Навык «{0}» выполнен.", res.get("skill", "")) if res.get("ok") else i18n.tr(str(res.get("detail") or ""))
    return "\n\n".join([head, *lines] if res.get("ok") else [*lines, head])


def listing(store: SkillStore) -> str:
    rows = store.list()
    if not rows:
        return "Навыков пока нет. Скажи «разработай навык» и опиши, что он должен делать."
    return i18n.tr("Навыки:") + "\n" + "\n".join(
        f"- {s['name']}: {s['description']}" + ("" if s["enabled"] else " " + i18n.tr("(отключён)")) for s in rows)
