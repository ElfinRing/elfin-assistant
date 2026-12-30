"""Управление окнами по просьбе пользователя: выбор окна, подтверждение, действия и проверка."""

from __future__ import annotations

import json
import re
import threading
import time
import tomllib
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

from . import chat_context, i18n, llm_stream, ui_shapes
from .paths import LLAMA_URL, RUNTIME_DIR, SETTINGS_PATH, local_list

UI_TOOLS = ("ui_inspect", "ui_click", "ui_type", "ui_draw", "ui_steps")
UI_ACTIONS = ("ui_click", "ui_type", "ui_draw", "ui_steps")
MAX_WINDOWS = 4
MAX_CHAIN = 30
SHOTS_DIR = RUNTIME_DIR / "ui-shots"

# Окна, которые Элфин сам открыл за время работы моста: hwnd -> pid.
OWNED: dict[int, int] = {}

# (процесс, как его называют в просьбе)
APPS: list[tuple[tuple[str, ...], tuple[str, ...]]] = [
    (("mspaint",), ("paint", "mspaint", "пэйнт", "пейнт", "паинт", "пэинт")),
    (("notepad",), ("notepad", "блокнот")),
    (("calculatorapp", "calc", "win32calc"), ("калькулятор", "calculator", "calc")),
    (("winword",), ("word", "ворд", "уорд")),
    (("excel",), ("excel", "эксель", "ексель", "эксел")),
    (("powerpnt",), ("powerpoint", "пауэрпоинт", "поверпоинт")),
    (("chrome",), ("chrome", "хром", "браузер", "browser")),
    (("msedge",), ("edge", "эдж", "браузер", "browser")),
    (("firefox",), ("firefox", "файрфокс", "браузер", "browser")),
    (("browser",), ("яндекс", "yandex", "браузер", "browser")),
    (("opera",), ("opera", "браузер", "browser")),
    (("explorer",), ("проводник", "explorer")),
    (("telegram",), ("telegram", "телеграм", "телега")),
    (("viber",), ("viber", "вайбер")),
    (("cursor",), ("cursor",)),
    (("code",), ("vscode", "vs code")),
    (("systemsettings",), ("параметры", "настройки", "settings")),
    (("outlook", "olk"), ("outlook", "аутлук")),
    (("photos",), ("фотографии", "photos")),
    (("snippingtool",), ("ножницы",)),
    (("acrobat", "acrord32"), ("acrobat", "акробат")),
    (("charmap",), ("charmap", "character map", "таблица символов", "таблицу символов", "таблице символов", "таблицы символов")),
]
LAUNCH_ALIASES = {
    "пэйнт": "paint", "пейнт": "paint", "паинт": "paint", "mspaint": "paint", "mspaint.exe": "paint",
    "notepad": "блокнот", "notepad.exe": "блокнот", "calc": "калькулятор", "calc.exe": "калькулятор",
    "calculator": "калькулятор", "explorer": "проводник", "explorer.exe": "проводник", "ворд": "word",
    "эксель": "excel", "хром": "chrome", "телеграм": "telegram", "калькуляторе": "калькулятор",
    "блокноте": "блокнот", "charmap": "таблица символов", "таблицу символов": "таблица символов", "таблице символов": "таблица символов", "charmap.exe": "таблица символов",
}
# Встроенные программы Windows, которых может не быть в меню «Пуск».
BUILTIN = {"калькулятор": ("Калькулятор", "calc.exe"), "блокнот": ("Блокнот", "notepad.exe"),
           "таблица символов": ("Таблица символов", "charmap.exe"), "character map": ("Таблица символов", "charmap.exe"),
           "paint": ("Paint", "mspaint.exe")}
GENERIC = {"microsoft", "google", "windows", "документ", "файл", "без", "имени", "untitled", "новая", "вкладка", "new",
           "tab", "окно", "окне", "окна", "программа", "программу", "приложение", "docx", "xlsx", "txt", "pdf", "png",
           "jpg", "режим", "пользователем", "последнее", "сохранение", "автоматически", "восстановлен", "для", "the",
           "and", "app", "application", "manager", "agents", "нажми", "открой", "напиши", "текст", "кнопку"}

def _onec_re() -> re.Pattern:
    parts = [r"1cv8|1c[: ]?enterprise|1с[: ]?предприят|конфигуратор"]
    for extra in local_list("blocked_windows"):
        try:
            re.compile(extra)
            parts.append(f"(?:{extra})")
        except re.error:
            parts.append(re.escape(extra))
    return re.compile("|".join(parts), re.I)


ONEC_RE = _onec_re()
SHELL_EXE = {"cmd.exe", "powershell.exe", "pwsh.exe", "windowsterminal.exe", "conhost.exe", "openconsole.exe",
             "mintty.exe", "putty.exe", "wt.exe", "bash.exe", "wsl.exe"}
SYSTEM_EXE = {"regedit.exe", "taskmgr.exe", "mmc.exe", "consent.exe", "credentialuibroker.exe", "logonui.exe",
              "lockapp.exe", "sechealthui.exe", "keepass.exe", "keepassxc.exe", "1password.exe", "bitwarden.exe"}
NOTEPAD_EXE = {"notepad.exe", "notepad++.exe"}

HERE_RE = re.compile(r"\b(здесь|тут|сюда|в (этом|текущем|активном|открытом|данном) окне|(это|текущее|активное|открытое) окно|"
                     r"(этого|текущего|активного) окна|в (этой|текущей|активной) программе|на экране|here)\b")
DRAW_RE = re.compile(r"\b(нарисуй|нарисовать|дорисуй|порисуй|рисуй|изобрази|draw)\b")
ACT_RE = re.compile(r"\b(нажми|нажать|кликни|кликнуть|щ[её]лкни|ткни|введи|ввести|напечатай|впиши|набери|напиши|"
                    r"нарисуй|нарисовать|дорисуй|рисуй|проведи|посчитай|выбери|отметь|click|type|draw|press)\b")
OPEN_RE = re.compile(r"\b(открой|открыть|запусти|запустить|open|launch)\b")
CLAIM_RE = re.compile(r"(нарисовал|нарисован|нарисовано|изобразил|рисунок (готов|создан|выполнен)|готово|сделано|выполнил|drew|drawn)")
SIMPLE_RE = re.compile(r"^(прост\w+ |прям\w+ |одн\w+ |a |an )?(лини|штрих|круг|окружност|овал|эллипс|квадрат|прямоугольник|"
                       r"треугольник|зигзаг|крив|дуг|точк|стрелк|волн|line|stroke|circle|oval|square|rect|triangle|zigzag|arc)")


CLICKABLE = {"Button", "SplitButton", "MenuItem", "CheckBox", "RadioButton", "TabItem", "Hyperlink", "ComboBox",
             "ListItem", "TreeItem", "Edit"}
RISKY_RE = re.compile(r"удал|отправ|оплат|купи|заказ|очист|сброс|delete|remove|send|submit|pay|buy|purchase|order|erase|reset")
SYNONYMS = {"pencil": "карандаш", "brush": "кисти", "brushes": "кисти", "eraser": "ластик", "line": "линия",
            "fill": "заливка", "text": "текст", "save": "сохранить", "file": "файл", "edit": "изменить", "view": "вид",
            "undo": "отменить", "redo": "повторить", "cancel": "отмена", "close": "закрыть", "open": "открыть",
            "кисть": "кисти", "карандашом": "карандаш", "линию": "линия", "ластиком": "ластик"}
CALC_KEYS = {**{str(n): f"num{n}Button" for n in range(10)},
             "+": "plusButton", "плюс": "plusButton", "plus": "plusButton", "add": "plusButton",
             "-": "minusButton", "−": "minusButton", "минус": "minusButton", "minus": "minusButton",
             "*": "multiplyButton", "x": "multiplyButton", "×": "multiplyButton", "х": "multiplyButton",
             "умножить": "multiplyButton", "multiply": "multiplyButton",
             "/": "divideButton", "÷": "divideButton", ":": "divideButton", "разделить": "divideButton", "divide": "divideButton",
             "=": "equalButton", "равно": "equalButton", "equals": "equalButton", "equal": "equalButton",
             ",": "decimalSeparatorButton", ".": "decimalSeparatorButton", "%": "percentButton"}
SIMPLE_SHAPES = [(r"лини|\bline", "line 10 50 90 50"), (r"круг|окружност|circle", "circle 50 50 35"),
                 (r"овал|эллипс|oval", "ellipse 50 50 40 25"), (r"квадрат|square", "rect 20 20 80 80"),
                 (r"прямоугольник|rect", "rect 10 30 90 70"), (r"треугольник|triangle", "poly 50 15 85 80 15 80")]


def _short(s, n: int = 60) -> str:
    s = " ".join(str(s or "").split())
    return s if len(s) <= n else s[: n - 1].rstrip() + "…"


def norm(s) -> str:
    return " ".join(str(s or "").lower().replace("ё", "е").split())


def words(s) -> list[str]:
    return re.findall(i18n.word_re(r"[a-zа-я0-9]+"), norm(s))


def _generic(w: str) -> bool:
    return w in GENERIC or w in i18n.common()


def _apps():
    """Известные программы вместе с названиями из языкового пакета."""
    pack = i18n.active()
    if pack.source or not pack.apps:
        return APPS
    if "apps" not in pack.extra:
        pack.extra["apps"] = [(procs, keys + tuple(a for a, k in pack.apps.items() if k in keys and a not in keys)) for procs, keys in APPS]
    return pack.extra["apps"]


def _synonym(name: str):
    return i18n.synonym(name) or SYNONYMS.get(name)


def _stem(w: str) -> str:
    if re.search(r"[а-я]", w) and len(w) >= 5:
        return w[: max(4, len(w) - 2)]
    return w


def _has(text: str, key: str) -> bool:
    key = norm(key)
    if not key:
        return False
    if re.search(r"[а-я]", key):
        return re.search(rf"(?<![a-zа-я0-9]){re.escape(_stem(key))}[а-я]{{0,4}}(?![a-zа-я0-9])", text) is not None
    return re.search(rf"(?<![a-zа-я0-9]){re.escape(key)}(?![a-zа-я0-9])", text) is not None


def _exe(w: dict) -> str:
    return (w.get("exe") or "").lower().removesuffix(".exe")


def app_keys(w: dict) -> tuple[str, ...]:
    exe = _exe(w)
    for procs, keys in _apps():
        if exe in procs:
            return keys
    return ()


def _settings() -> dict:
    try:
        return tomllib.loads(Path(SETTINGS_PATH).read_text(encoding="utf-8"))
    except Exception:
        return {}


def _plain(text: str) -> str:
    return norm(re.sub(r"«[^»]*»|\"[^\"]*\"|“[^”]*”", " ", text or ""))


def _unquoted(text: str) -> str:
    """Текст просьбы для распознавания намерения. Названия окон сверяются по `_plain`."""
    return norm(i18n.gloss(_plain(text))) if i18n.localized() else _plain(text)


WEB_RE = re.compile(r"https?://|\b[a-z0-9-]+\.(com|org|net|ru|by|io|dev|info|edu)\b|\b(на|в|с) сайт|\bсайт[аеу]?\b|википеди|wikipedia|"
                    r"веб-?страниц|на странице|по ссылке")
FILE_RE = re.compile(r"[a-z]:[\\/]|\.(csv|tsv|xlsx|xlsm|json|txt|md|docx|log)\b")
CALC_RE = re.compile(r"посчита|подсчита|рассчита|вычисл|сумм|средн|сгруппир|группир|отсортир|сортир|отфильтр|фильтр|"
                     r"итог|статистик|конверт|преобраз|сводн|сколько|максим|миним|топ")


def wants_web(text: str) -> bool:
    """Просьба поработать с сайтом, а не с окном на экране."""
    t = _unquoted(text)
    if not WEB_RE.search(t) or re.search(r"в браузер|в окне|вкладк|chrome|хром|\bedge\b|здесь|тут", t):
        return False
    return bool(re.search(r"зайди|перейди|открой|найди|поищи|прочитай|прочти|посмотри|нажми|кликни|узнай|проверь|покажи|что ", t))


def wants_code(text: str) -> bool:
    t = norm(i18n.gloss(text))
    return bool(FILE_RE.search(t) and CALC_RE.search(t) and not OPEN_RE.search(t[:12]) and not DRAW_RE.search(t)
                and not re.search(r"\b(нажми|кликни|введи|впиши|напечатай)\b", t))


def advice(text: str) -> str:
    """Короткая подсказка о выборе инструмента. Идёт только к просьбам-действиям и не сбивает кэш начала запроса."""
    t = _unquoted(text)
    if wants_web(text):
        if re.search(r"скачай|загрузи файл", t):
            return ""
        how = " Если нужно что-то найти на сайте, первым же вызовом передай action=search, url и text." if re.search(r"найди|поищи|поиск", t) else ""
        return f"[Служебная пометка, не упоминай её. Для этой просьбы используй инструмент browser.{how}]"
    if wants_code(text):
        return "[Служебная пометка, не упоминай её. Для этой просьбы используй run_code и обращайся к столбцам по их точным именам.]"
    if not (wants_ui(text) or wants_drawing(text)):
        return ""
    apps = sum(any(_has(t, k) for k in keys if i18n.app(k) not in {"браузер", "browser", "настройки", "параметры", "settings"}) for _, keys in _apps())
    transfer = re.search(r"перенеси|перенести|скопируй|вставь|возьми", t) and (apps >= 2 or re.search(r"окн", t))
    if transfer:
        return ("[Служебная пометка, не упоминай её. Выполни всё одним вызовом ui_steps без app_launch и app_list. "
                "Данные между окнами переносятся так: «…; read <элемент>; window <другое окно>; type <поле> = {value}». "
                "Буфер обмена и кнопки копирования не используй.]")
    if apps and (len(ACT_RE.findall(t)) >= 2 or OPEN_RE.search(t) or "калькулятор" in t):
        return ("[Служебная пометка, не упоминай её. Сразу вызови ui_steps с названием программы в window, "
                "без app_list, app_launch, ui_inspect и run_code.]")
    return ""


def wants_ui(text: str) -> bool:
    t = _unquoted(text)
    if wants_web(text) or wants_code(text):
        return False
    if DRAW_RE.search(t):
        return True
    if re.search(r"\b(нажми|кликни|щелкни|напечатай|впиши)\b|\bвыбери (инструмент|вкладк|пункт|кнопк)", t):
        return True
    if re.search(r"\b(перенеси|скопируй|возьми)\b.*\bиз\b.*\bв\b", t) and sum(any(_has(t, k) for k in keys if i18n.app(k) not in {"браузер", "browser"}) for _, keys in _apps()) >= 2:
        return True
    if re.search(r"\b(в|на) калькулятор\w*\b.*\b(посчитай|вычисли|умножь|сложи|набери|введи)|\b(посчитай|вычисли)\b.*\b(в|на) калькулятор", t):
        return True
    return bool(OPEN_RE.search(t) and re.search(r"(\bи\b|,|затем|потом).*\b(введи|набери|напиши|проведи|посчитай|вычисли|выбери|отметь|перенеси)\b", t))


def wants_drawing(text: str) -> bool:
    t = _unquoted(text)
    if not DRAW_RE.search(t) or re.search(r"\bне (рисуй|надо|нужно)\b", t):
        return False
    if re.search(r"график|диаграмм|схем|таблиц|mermaid|ascii|chart", t):
        return False
    return bool(OPEN_RE.search(t) or any(_has(t, k) for k in _apps()[0][1]) or re.search(r"холст|мыш|в окне|дорисуй", t))


def _hollow(w: dict) -> bool:
    """Рамка приложения из Store, в которую само приложение ещё не встроилось."""
    return w.get("cls") == "ApplicationFrameWindow" and w.get("host") == w.get("pid")


def _same(cur: dict | None, old: dict) -> bool:
    if not cur:
        return False
    if cur["pid"] == old["pid"]:
        return True
    # Пока приложение из Store запускается, pid рамки сменяется на pid самого приложения.
    if cur.get("cls") == "ApplicationFrameWindow" and cur.get("host") == old.get("host") and (_hollow(old) or _hollow(cur)):
        if OWNED.get(old["hwnd"]) == old["pid"]:
            OWNED[old["hwnd"]] = cur["pid"]
        return True
    return False


def blocked(w: dict) -> str:
    from .ui_desktop import is_assistant

    exe = (w.get("exe") or "").lower()
    title = norm(w.get("title"))
    cmd = norm(w.get("cmd"))
    if is_assistant(w):
        return "окном самого Элфина управлять нельзя"
    if exe.startswith("1cv") or ONEC_RE.search(title) or ONEC_RE.search(cmd):
        return "окна 1С закрыты для управления"
    if exe in NOTEPAD_EXE and OWNED.get(w.get("hwnd")) != w.get("pid"):
        return "этот Блокнот открыт не мной, чужие окна Блокнота я не трогаю"
    if exe in SHELL_EXE or w.get("cls") in {"ConsoleWindowClass", "CASCADIA_HOSTING_WINDOW_CLASS"}:
        return "окна терминала закрыты для управления"
    if exe in SYSTEM_EXE:
        return "системные окна и хранилища паролей закрыты для управления"
    excluded = (_settings().get("vision") or {}).get("exclude_windows") or []
    if any(norm(x) and norm(x) in title for x in [*excluded, "пароль", "учетные данные", "безопасность windows", *i18n.words("commands", "protected_windows")]):
        return "окно с паролями закрыто для управления"
    return ""


# ---------- сравнение снимков ----------

def _arr(img: Image.Image) -> np.ndarray:
    return np.asarray(img.convert("RGB"), dtype=np.int16)


def diff_mask(a: Image.Image, b: Image.Image, thr: int = 28) -> np.ndarray | None:
    if a is None or b is None or a.size != b.size:
        return None
    return np.abs(_arr(a) - _arr(b)).max(axis=2) > thr


def stroke_coverage(before, after, strokes) -> tuple[float, int]:
    """Доля точек задуманных штрихов, рядом с которыми снимок изменился."""
    mask = diff_mask(before, after)
    if mask is None:
        return 0.0, 0
    changed = int(mask.sum())
    if not changed:
        return 0.0, 0
    near = np.asarray(Image.fromarray((mask * 255).astype(np.uint8)).filter(ImageFilter.MaxFilter(11))) > 0
    plan = Image.new("L", before.size, 0)
    d = ImageDraw.Draw(plan)
    for s in strokes:
        d.line([tuple(p) for p in s] if len(s) > 1 else [tuple(s[0])] * 2, fill=255, width=1)
    planned = np.asarray(plan) > 0
    total = int(planned.sum())
    return (float((planned & near).sum()) / total if total else 0.0), changed


def _covered(near: np.ndarray, stroke) -> float:
    h, w = near.shape
    pts = [(min(w - 1, max(0, int(x))), min(h - 1, max(0, int(y)))) for x, y in ui_shapes._dense(list(stroke), 3)]
    return sum(bool(near[y, x]) for x, y in pts) / len(pts)


def _sig(item: dict) -> tuple:
    return (item.get("type"), item.get("name"), item.get("value"), item.get("state"), bool(item.get("disabled")), bool(item.get("popup")))


def tree_diff(before: list[dict], after: list[dict]) -> list[str]:
    a, b = {_sig(i) for i in before if i.get("name") or i.get("value")}, {_sig(i) for i in after if i.get("name") or i.get("value")}
    out = []
    was = {(s[0], s[1]): s for s in a - b}
    for kind, name, value, state, dis, _ in [s for s in map(_sig, after) if s in b - a]:
        label = name or kind
        prev = was.get((kind, name))
        if prev and not state and prev[3]:
            state = "не выбран" if prev[3] == "выбран" else "свёрнут" if prev[3] == "раскрыт" else ""
        avail = "недоступен" if dis else "доступен" if prev and prev[4] else ""
        extra = " ".join(x for x in (f"«{value[:80]}»" if value else "", state or "", avail) if x)
        line = f"{label}: {extra}" if extra else label
        if line not in out:
            out.append(line)
    if not out and a - b:
        out = [f"исчезло: {s[1] or s[0]}" for s in list(a - b)[:5]]
    return out[:10]


def _flat(s: str) -> str:
    return " ".join((s or "").replace("\r", "\n").split()).lower()


# ---------- модель для составления рисунка и проверки снимка ----------

def vision_ready() -> bool:
    import httpx

    try:
        props = httpx.get(f"{LLAMA_URL}/props", timeout=3).json()
        return bool((props.get("modalities") or {}).get("vision"))
    except Exception:
        return False


# Внешняя модель текущего хода для вспомогательных запросов.
_ROUTE = threading.local()


def _ask(messages, cancel=None, max_tokens=600, temperature=0.3) -> str:
    route = getattr(_ROUTE, "value", None)
    if route is not None:
        answer = route.helper(messages, cancel)
        if answer is not None:
            return answer
    msg = llm_stream.stream_chat({"model": "jarvis35", "messages": messages, "temperature": temperature,
                                  "max_tokens": max_tokens, "cache_prompt": True}, cancel, None, timeout=120)
    return "" if msg.get("cancelled") else (msg.get("content") or "").strip()


def _image_msg(text: str, img: Image.Image) -> list[dict]:
    from .vision import image_to_b64

    return [{"role": "user", "content": [
        {"type": "text", "text": text},
        {"type": "image_url", "image_url": {"url": "data:image/png;base64," + image_to_b64(img, 768)}}]}]


def compose(subject: str, cancel=None) -> str:
    return _ask([{"role": "system", "content": ui_shapes.COMPOSER}, {"role": "user", "content": subject}], cancel, 700, 0.2)


def judge(subject: str, img: Image.Image, cancel=None) -> tuple[bool | None, str]:
    text = _ask(_image_msg(i18n.instructed(
        f"На картинке должен быть простой контурный рисунок: {subject}. Сначала одной короткой фразой по-русски скажи, "
        "что на ней видно. Затем с новой строки ответь YES, если рисунок похож на задуманное, или NO, если холст пуст "
        "или нарисовано явно другое."), img), cancel, 120, 0.1)
    m = re.search(r"\b(YES|NO)\b", text)
    seen = re.sub(r"\b(YES|NO)\b[.!]?", "", text).strip(" \n.:-")
    return (None if not m else m.group(1) == "YES"), seen[:200]


STEP_VERBS = {
    "click": "click", "нажми": "click", "нажать": "click", "клик": "click", "кликни": "click", "выбери": "click",
    "выбрать": "click", "select": "click", "tap": "click",
    "type": "type", "введи": "type", "ввести": "type", "ввод": "type", "напиши": "type", "input": "type", "write": "type",
    "key": "key", "press": "key", "клавиша": "key", "keys": "key", "hotkey": "key",
    "draw": "draw", "нарисуй": "draw", "нарисовать": "draw", "рисуй": "draw",
    "read": "read", "прочитай": "read", "прочитать": "read", "запомни": "read", "copy": "read", "get": "read",
    "скопируй": "read", "возьми": "read", "копировать": "read",
    "paste": "paste", "вставь": "paste", "вставить": "paste",
    "window": "window", "окно": "window", "open": "window", "открой": "window", "switch": "window", "focus": "window",
    "переключись": "window", "launch": "window",
    "wait": "wait", "жди": "wait", "подожди": "wait",
}
SLOT_RE = re.compile(r"\{(value|значение|read|result|результат)\}")


def _unq(s: str) -> str:
    s = s.strip()
    if len(s) >= 2 and (s[0], s[-1]) in {("«", "»"), ('"', '"'), ("'", "'"), ("“", "”")}:
        return s[1:-1]
    return s


def parse_steps(raw) -> list[dict]:
    """Цепочка шагов: «click Линия; draw линия», «type Имя = Анна», «window Блокнот»."""
    if isinstance(raw, str) and raw.strip().startswith("["):
        try:
            raw = json.loads(raw)
        except ValueError:
            pass
    if isinstance(raw, dict):
        raw = [raw]
    out = []
    if isinstance(raw, list):
        for item in raw:
            if isinstance(item, str):
                out += parse_steps(item)
                continue
            if not isinstance(item, dict):
                continue
            verb = norm(item.get("action") or item.get("do") or item.get("type") or item.get("step") or "").removeprefix("ui_")
            el = str(item.get("element") or item.get("target") or "")
            text = str(item.get("text") or item.get("value") or item.get("subject") or "")
            key = str(item.get("key") or "")
            verb = STEP_VERBS.get(verb) or ("type" if text else "key" if key else "click")
            if item.get("window") and verb != "window":
                out.append({"do": "window", "arg": str(item["window"])})
            arg = {"click": el or text, "key": key or text or el, "draw": text or el or str(item.get("shapes") or ""),
                   "read": el or text, "window": str(item.get("window") or el or text), "wait": text or el}.get(verb, text)
            step = {"do": verb, "arg": arg}
            if verb == "type":
                step.update(element=el, key=key)
            out.append(step)
        return out
    # Разделитель — точка с запятой или перевод строки вне кавычек.
    parts, buf, close = [], "", ""
    for ch in str(raw or ""):
        if close:
            close = "" if ch == close else close
        elif ch in "«\"":
            close = "»" if ch == "«" else '"'
        elif ch in ";\n|":
            parts.append(buf)
            buf = ""
            continue
        buf += ch
    parts.append(buf)
    for part in parts:
        part = re.sub(r"^\s*(\d+[.)]|[-*])\s+", "", part).strip()
        if not part:
            continue
        m = re.match(r"([a-z_а-яё]+)\s*(?:[:(]\s*|\s+|$)(.*)$", part, re.I | re.S)
        verb = STEP_VERBS.get(norm(m.group(1)).removeprefix("ui_")) if m else None
        if not verb:
            out.append({"do": "click", "arg": _unq(part)})
            continue
        arg = m.group(2).strip()
        if "(" in part[: m.start(2)] and arg.endswith(")"):
            arg = arg[:-1].strip()
        if verb == "window":
            arg = re.sub(r"^(на|в)\s+", "", arg)
        step = {"do": verb, "arg": _unq(arg)}
        if verb == "type":
            f = re.match(r"([^«\"'{=]{1,60}?)\s*(?:=|=>|->)\s*(.+)$", arg, re.S) or re.match(r"([«\"][^»\"]+[»\"])\s*(?:=|=>|->|:)\s*(.+)$", arg, re.S)
            if f:
                step.update(element=_unq(f.group(1)), arg=_unq(f.group(2)))
        out.append(step)
    return out


def _step_text(st: dict) -> str:
    a = st["arg"]
    return {"click": f"нажать «{a}»", "type": f"ввести «{_short(a, 60)}»" + (f" в «{st['element']}»" if st.get("element") else ""),
            "key": f"клавиша {a}", "draw": f"нарисовать «{a}»", "read": f"прочитать «{a or 'поле'}»",
            "window": f"окно «{a}»", "wait": "подождать", "paste": "вставить"}[st["do"]]


def _as_transfer(plan: list[dict]) -> list[dict]:
    """«Копировать» и «вставить» в цепочке между окнами заменяем переносом значения без буфера обмена."""
    if not any(st["do"] == "window" for st in plan[1:]):
        return [st if st["do"] != "paste" else {"do": "type", "arg": "{value}", "element": st["arg"]} for st in plan]
    out = []
    for st in plan:
        a = norm(st["arg"]).replace(" ", "")
        if (st["do"] == "click" and a in {"копировать", "скопировать", "copy"}) or (st["do"] == "key" and a in {"ctrl+c", "control+c"}):
            st = {"do": "read", "arg": ""}
        elif (st["do"] == "click" and a in {"вставить", "paste"}) or (st["do"] == "key" and a in {"ctrl+v", "control+v"}):
            st = {"do": "type", "arg": "{value}"}
        elif st["do"] == "paste":
            st = {"do": "type", "arg": "{value}", "element": st["arg"]}
        out.append(st)
    return out


def _calc_value(i: dict) -> str:
    name = i.get("name") or ""
    if i.get("aid") == "CalculatorResults":
        m = re.search(r"-?[\d].*$", name)
        return re.sub(r"(?<=\d)[\s\u00a0\u202f](?=\d{3})", "", m.group(0)) if m else name
    return i.get("value") if i.get("value") is not None else name


class Refused(Exception):
    def __init__(self, detail: str, **extra):
        super().__init__(detail)
        self.result = {"ok": False, "detail": detail, **extra}


class UiControl:
    """Состояние управления окном в пределах одного хода."""

    def __init__(self, runtime, desktop=None) -> None:
        self.rt = runtime
        self._desktop = desktop
        self.request = ""
        self.learned = ""
        self.prior: list[dict] = []
        self.initial = 0
        self.target: dict | None = None
        self.allowed = False
        self.granted: dict[int, dict] = {}   # окна, управление которыми разрешено в этом ходе
        self.chain = ""
        self.chain_depth = 0
        self.stalls = 0
        self.seen_states: dict[tuple, int] = {}
        self.listed_at = 0
        self.halted = ""
        self.launches: list[dict] = []
        self.actions = 0
        self.spent = 0.0
        self.drawings: list[dict] = []
        self.failed = False
        self.tool = ""
        self.step_target = ""
        self.step_window = ""
        self.image: str | None = None
        self.listed: dict[str, dict] = {}
        self.nudged = False
        self.last_error = ""
        self.private = False
        safety = _settings().get("safety") or {}
        self.max_steps = int(safety.get("max_gui_steps") or 60)
        self.max_seconds = float(safety.get("max_gui_seconds") or 600)
        self.max_stalls = int(safety.get("max_gui_stalls") or 4)
        self.dry_run = bool(safety.get("dry_run"))

    @property
    def d(self):
        if self._desktop is None:
            from .ui_desktop import Desktop

            self._desktop = Desktop()
        return self._desktop

    def cancelled(self) -> bool:
        return self.rt._cancelled()

    # ---------- контекст хода ----------

    def begin(self, text: str, history: list[dict]) -> None:
        self.request = text or ""
        try:
            self.initial = self.d.foreground()
        except Exception:
            self.initial = 0
        for turn in reversed(chat_context.split_turns(history or [])[-3:]):
            found = []
            for call, res in chat_context.turn_calls(turn):
                name = (call.get("function") or {}).get("name", "")
                try:
                    data = json.loads(res.get("content") or "{}")
                except ValueError:
                    continue
                if not isinstance(data, dict):
                    continue
                if name in UI_TOOLS and data.get("hwnd"):
                    found.append({"hwnd": data["hwnd"], "pid": data.get("pid")})
                elif name == "app_launch" and data.get("ok"):
                    found.append({"name": data.get("name") or ""})
            cmd = chat_context.turn_command(turn) or {}
            if cmd.get("action") == "open_app":
                found.append({"name": str((cmd.get("arguments") or {}).get("app") or "")})
            if found:
                self.prior = found[::-1]
                break

    def reuse(self, name: str) -> dict | None:
        """Если открыть программу не просили, а её окно уже есть, работаем в нём."""
        t = _unquoted(self.request)
        if not name or OPEN_RE.search(t) or not (wants_ui(self.request) or ACT_RE.search(t)):
            return None
        try:
            hits = [w for w in self.d.windows() if self._score(name, w) >= 60 and self._named(w) and not blocked(w)]
            if not hits:
                return None
            wins = self.d.windows()
            w = self._pick(hits, self._prior_window(wins), self._initial_window(wins))
        except Exception:
            return None
        self.launches.append({"name": name, "label": name, "before": set(), "at": time.time(), "hwnd": w["hwnd"], "settled": True, "reused": True})
        return {"ok": True, "name": name, "window": w["title"], "detail": "окно уже открыто",
                "next": "Продолжай просьбу через ui_steps или ui_click, ui_type, ui_draw."}

    def before_launch(self, name: str) -> None:
        try:
            self.launches.append({"name": name, "before": {w["hwnd"] for w in self.d.windows()}, "at": time.time(), "hwnd": 0})
        except Exception:
            pass

    def after_launch(self, result: dict) -> dict:
        if not self.launches:
            return result
        launch = self.launches[-1]
        if not result.get("ok") or "code" in result:
            self.launches.pop()
            return result
        launch["label"] = result.get("name") or Path(result.get("path") or "").stem
        launch["at"] = time.time()
        if wants_ui(self.request) or ACT_RE.search(_unquoted(self.request)):
            w = self._launched(launch, 12)
            launch["settled"] = True
            if w:
                result = {**result, "window": w["title"]}
                if wants_drawing(self.request) and re.search(r"\b(выбери|выбрать|возьми|нажми|кликни)\b", _unquoted(self.request)):
                    result["next"] = "Окно открыто. Вызови ui_steps: «click <элемент>; draw <предмет>»."
                elif wants_drawing(self.request):
                    result["next"] = "Окно открыто. Теперь вызови ui_draw с этим окном и предметом рисунка."
                elif wants_ui(self.request):
                    result["next"] = "Окно открыто. Продолжай через ui_steps (несколько действий сразу) или ui_inspect, ui_click, ui_type."
        return result

    def _launched(self, launch: dict, wait: float) -> dict | None:
        if launch["hwnd"]:
            return self.d.info(launch["hwnd"])
        if launch.get("settled"):
            return None
        end = time.time() + wait
        names = [n for n in (launch.get("label"), launch["name"]) if n]
        while True:
            wins = self.d.windows()
            fresh = [w for w in wins if w["hwnd"] not in launch["before"] and not self._is_assistant(w)]
            named = [w for w in fresh if any(self._score(n, w) for n in names)]
            if not named and fresh and time.time() - launch["at"] > 1.5:
                # Заголовок может не совпадать с именем программы: берём новое активное окно.
                fg = self.d.foreground()
                named = [w for w in fresh if w["hwnd"] == fg] or (fresh if len(fresh) == 1 else [])
            if named:
                w = named[0]
                launch["hwnd"] = w["hwnd"]
                OWNED[w["hwnd"]] = w["pid"]
                if time.time() - launch["at"] < 25:
                    time.sleep(1.5)  # приложение достраивает интерфейс
                    w = self._settle(launch, w, names)
                return w
            if time.time() >= end or self.cancelled():
                launch["settled"] = True
                return None
            # Программа могла показать уже открытое окно.
            if time.time() - launch["at"] > 4 and any(self._score(n, w) >= 60 for n in names for w in wins):
                launch["settled"] = True
                return None
            time.sleep(0.3)

    def _settle(self, launch: dict, w: dict, names: list[str]) -> dict:
        """Ждёт, пока у только что запущенного приложения появится содержимое окна."""
        end = time.time() + 12
        while True:
            cur = self.d.info(w["hwnd"])
            if not cur:
                # Заставку сменило настоящее окно.
                cur = next((x for x in self.d.windows() if x["hwnd"] not in launch["before"]
                            and not self._is_assistant(x) and any(self._score(n, x) for n in names)), None)
                if cur:
                    OWNED.pop(w["hwnd"], None)
                    launch["hwnd"] = cur["hwnd"]
            if cur:
                w = cur
                OWNED[w["hwnd"]] = w["pid"]
                if not _hollow(w) and (w.get("cls") != "ApplicationFrameWindow" or len(self.d.tree(w["hwnd"])) > 8):
                    return w
            if time.time() >= end or self.cancelled():
                return w
            time.sleep(0.4)

    @staticmethod
    def _is_assistant(w):
        from .ui_desktop import is_assistant

        return is_assistant(w)

    # ---------- выбор окна ----------

    def _score(self, query: str, w: dict) -> int:
        q = norm(query).strip(" «»\"'")
        q = re.sub(r"^(окно|окне|приложение|программа)\s+", "", q)
        if not q:
            return 0
        title, exe = norm(w.get("title")), _exe(w)
        if q == title:
            return 100
        if q in (exe, exe + ".exe") or any(q == k or (len(q) >= 4 and _has(q, k) and len(words(q)) <= 2) for k in app_keys(w)):
            return 80
        if len(q) >= 3 and q in title:
            return 70
        if len(q) >= 4 and q in exe:
            return 60
        qw = [x for x in words(q) if len(x) >= 3 and not _generic(x)]
        if qw and all(_has(title, x) or x == exe for x in qw):
            return 50
        return 0

    def _named(self, w: dict) -> bool:
        return self._named_in(w, self.request) or bool(self.learned and self._named_in(w, self.learned))

    @staticmethod
    def _named_in(w: dict, request: str) -> bool:
        t = norm(request)
        if any(_has(t, k) for k in app_keys(w)):
            return True
        exe = _exe(w)
        if len(exe) >= 4 and not _generic(exe) and exe != "applicationframehost" and _has(t, exe):
            return True
        title = norm(w.get("title"))
        if len(title) >= 4 and title in t:
            return True
        tw = [x for x in words(title) if len(x) >= 4 and not _generic(x) and not x.isdigit()]
        hits = [x for x in tw if _has(_plain(request), x)]
        return len(hits) >= 2 or (len(hits) == 1 and len(tw) <= 2)

    def _names_other_app(self, w: dict) -> bool:
        t = _plain(self.request)
        mine = set(app_keys(w))
        return any(_has(t, k) for _, keys in _apps() for k in keys if k not in mine and i18n.app(k) not in {"настройки", "параметры", "settings"})

    def _prior_window(self, wins: list[dict]) -> dict | None:
        for p in self.prior:
            if p.get("hwnd"):
                w = next((w for w in wins if w["hwnd"] == p["hwnd"] and w["pid"] == p.get("pid")), None)
                if w:
                    return w
            elif p.get("name"):
                hits = [w for w in wins if self._score(p["name"], w) >= 60]
                if len(hits) == 1:
                    return hits[0]
        return None

    def _initial_window(self, wins: list[dict]) -> dict | None:
        w = next((w for w in wins if w["hwnd"] == self.initial), None)
        if w and not self._is_assistant(w):
            return w
        # Пока пользователь пишет в Элфине, «активным» считается окно сразу под ним.
        return next((w for w in wins if not self._is_assistant(w) and not w.get("minimized")), None)

    def _resolve(self, query: str, act: bool) -> dict:
        wins = self.d.windows()
        q = norm(query)
        if q in {"active", "активное", "активное окно", "текущее", "текущее окно", "current", "это окно", "here", "окно"}:
            q = ""
        launched = [w for w in (self._launched(l, 10 if not l["hwnd"] else 0) for l in reversed(self.launches)) if w]

        switching = False
        if self.target:
            cur = self.d.info(self.target["hwnd"])
            alive = _same(cur, self.target)
            if not alive and q and any(l["hwnd"] != self.target["hwnd"] and l.get("reused") for l in self.launches) and any(
                    self._score(q, x) for x in launched):
                self.target = None
                return self._resolve(query, act)
            if not q or self._matches(q, cur if alive else self.target) or self._matches(q, self.target):
                if not alive:
                    raise Refused("окно, с которым шла работа, закрылось")
                if cur["pid"] != self.target["pid"]:
                    reason = blocked(cur)
                    if reason:
                        raise Refused(reason)
                    self.target = cur
                    if cur["hwnd"] in self.granted:
                        self.granted[cur["hwnd"]] = cur
                return cur
            for old in self.granted.values():
                other = self.d.info(old["hwnd"])
                if _same(other, old) and (self._matches(q, other) or self._matches(q, old)):
                    return other
            switching = True

        prior = self._prior_window(wins)
        initial = self._initial_window(wins)
        t = _unquoted(self.request)

        def permitted(w: dict) -> bool:
            if any(w["hwnd"] == l["hwnd"] for l in launched):
                return True
            if self._named(w):
                return True
            if switching:
                return False
            if launched or self._names_other_app(w) or OPEN_RE.search(t):
                return False
            if prior and w["hwnd"] == prior["hwnd"]:
                return True
            if initial and w["hwnd"] == initial["hwnd"]:
                return bool(HERE_RE.search(t)) or (not act and not prior)
            return False

        chosen = None
        if not q:
            named = [w for w in wins if self._named(w)]
            if launched:
                chosen = launched[0]
            elif len(named) == 1:
                chosen = named[0]
            elif named:
                chosen = self._pick(named, prior, initial)
            elif prior and permitted(prior):
                chosen = prior
            elif initial and permitted(initial):
                chosen = initial
        else:
            for l in reversed(self.launches):
                w = next((w for w in launched if w["hwnd"] == l["hwnd"]), None)
                if w and (self._score(q, w) or q in norm(f"{l['name']} {l.get('label', '')}") or norm(l["name"]) in q):
                    chosen = w
                    break
            if not chosen:
                scored = [(self._score(q, w), w) for w in wins]
                best = max((s for s, _ in scored), default=0)
                hits = [w for s, w in scored if s and s == best]
                if not hits:
                    raise Refused(f"окно «{query}» не найдено. Если его нужно открыть, вызови app_launch", missing=True)
                ok = [w for w in hits if permitted(w)]
                if not ok:
                    if switching and not blocked(hits[0]):
                        raise Refused(f"в этом запросе работа идёт с окном «{self.target['title']}», "
                                      f"а про «{hits[0]['title']}» пользователь не просил")
                    raise Refused(blocked(hits[0]) or f"пользователь не просил работать с окном «{hits[0]['title']}»")
                chosen = self._pick(ok, prior, initial)
        if switching and act and len(self.granted) >= MAX_WINDOWS:
            raise Refused(f"за один запрос работаю не больше чем с {MAX_WINDOWS} окнами")
        if not chosen:
            raise Refused("непонятно, в каком окне действовать. Попроси пользователя назвать окно")
        reason = blocked(chosen)
        if reason:
            raise Refused(reason)
        return chosen

    def _matches(self, q: str, w: dict) -> bool:
        return bool(self._score(q, w)) or any(
            l["hwnd"] == w["hwnd"] and q in norm(l["name"] + " " + l.get("label", "")) for l in self.launches)

    def _pick(self, hits, prior, initial) -> dict:
        if len(hits) == 1:
            return hits[0]
        t = norm(self.request)
        # Уточнение по словам заголовка из просьбы.
        def extra(w):
            return sum(1 for x in set(words(w["title"])) if len(x) >= 3 and not _generic(x) and x not in app_keys(w) and _has(t, x))
        top = max(extra(w) for w in hits)
        if top:
            best = [w for w in hits if extra(w) == top]
            if len(best) == 1:
                return best[0]
            hits = best
        for cand in (prior, initial):
            if cand and any(w["hwnd"] == cand["hwnd"] for w in hits):
                return cand
        raise Refused("подходит несколько окон, попроси пользователя уточнить", windows=[w["title"][:80] for w in hits[:6]])

    # ---------- общий порядок действия ----------

    def _run(self, fn, *a) -> dict:
        if self.halted:
            return {"ok": False, "detail": self.halted}
        if not self.chain_depth:
            self.tool = "ui_" + fn.__name__.strip("_")
        self.step_target = self.step_window = ""
        _ROUTE.value = getattr(self.rt, "route", None)
        try:
            res = fn(*a)
        except Refused as exc:
            self.last_error = exc.result["detail"]
            res = exc.result
        except Exception as exc:
            from .ui_desktop import Interrupted

            if isinstance(exc, Interrupted):
                self.halted = f"Остановился: {exc}."
                res = {"ok": False, "verified": False, "detail": str(exc)}
            else:
                res = {"ok": False, "verified": False, "detail": f"ошибка управления окном: {exc}"}
        finally:
            _ROUTE.value = None
        if fn.__name__ in {"_click", "_type", "_draw"} and not self.halted:
            self._progress(res)
        res.pop("missing", None)
        window = res.get("window") or self.step_window
        change = res.get("change") or ("" if res.get("ok") else res.get("detail", ""))
        res["step"] = _short(" · ".join(s for s in (_short(window, 40), change) if s), 160)
        return res

    def _progress(self, res: dict) -> None:
        """Останавливает работу, когда действия перестают двигать задачу."""
        why = ""
        if not res.get("ok"):
            self.stalls += 1
            why = res.get("detail", "")
        else:
            change = res.get("change", "")
            if change in {"уже выбран", "уже включён", "курсор уже в поле"} and not self.chain_depth:
                self.stalls += 1
                why = "повторные действия ничего не меняют"
            else:
                self.stalls = 0
                if res.get("changes") and not self.chain_depth:
                    key = (res.get("hwnd"), res.get("element"), tuple(res["changes"]))
                    self.seen_states[key] = self.seen_states.get(key, 0) + 1
                    if self.seen_states[key] >= self.max_stalls:
                        self.stalls, why = self.max_stalls, "действия ходят по кругу и приводят к одному и тому же"
        if self.stalls >= self.max_stalls and not self.halted:
            self.failed = True
            self.halted = f"Остановился: работа в окне застопорилась ({why.rstrip('. ')})."
            res["detail"] = f"{res.get('detail', '')}; остановлено из-за застоя"

    def _prepare(self, query: str, what: str) -> dict:
        if self.actions >= self.max_steps:
            raise Refused(f"достигнут предел {self.max_steps} действий в окне за один запрос")
        if self.spent > self.max_seconds:
            raise Refused("истекло время на действия в окне")
        if self.dry_run:
            raise Refused("включён пробный режим dry_run, действия в окнах отключены")
        w = self._resolve(query, True)
        self.target = self.granted.get(w["hwnd"]) or w
        self.allowed = w["hwnd"] in self.granted
        self.step_window = w["title"]
        self._note(w, what if self.allowed else "жду подтверждения")
        if not self.allowed:
            try:
                self.d.show_assistant()
            except Exception:
                pass
            plan = f"Действия: {self.chain}" if self.chain else f"Первое действие: {what}"
            if not self.rt.confirm("Управление окном", f"Разрешить Элфину управлять мышью и клавиатурой в окне «{w['title']}»?\n{plan}"):
                self.halted = f"Хорошо, остановился. В окне «{w['title']}» я ничего не делал."
                raise Refused("пользователь не разрешил управлять окном")
            self.allowed = True
            self.granted[w["hwnd"]] = w
        if self.cancelled():
            raise Refused("действие остановлено пользователем")
        cur = self.d.info(w["hwnd"])
        if not _same(cur, w):
            raise Refused("окно закрылось")
        if cur["pid"] != w["pid"]:
            reason = blocked(cur)
            if reason:
                raise Refused(reason)
            self.target = self.granted[w["hwnd"]] = cur
        if not self.d.focus(w["hwnd"]):
            raise Refused(f"не удалось вывести окно «{w['title']}» на передний план")
        time.sleep(0.1 if self.chain_depth else 0.3)
        self.actions += 1
        self._note(w, "смотрю окно")
        return self.d.info(w["hwnd"]) or cur

    @staticmethod
    def _ref(w: dict) -> dict:
        return {"window": w["title"], "hwnd": w["hwnd"], "pid": w["pid"]}

    # ---------- элементы ----------

    def _elements(self, w: dict, tree: list[dict]) -> list[dict]:
        L, T, R, B = w["rect"]
        out, seen = [], []
        for i in tree:
            l, t, r, b = i["rect"]
            cx, cy = (l + r) // 2, (t + b) // 2
            if not (L <= cx < R and T <= cy < B):
                continue
            kind = i["type"]
            if not i.get("name") and kind not in {"Edit", "Document", "ComboBox", "CheckBox"}:
                continue
            if kind in {"TitleBar", "MenuBar", "Thumb", "ToolBar", "StatusBar", "Header"}:
                continue
            if any(n == i.get("name") and a <= cx <= c and bb <= cy <= dd for n, (a, bb, c, dd) in seen[-4:]):
                continue
            if kind in {"Group", "Pane", "Custom", "List", "Tree", "Table"} and not self._is_canvas(i):
                continue
            seen.append((i.get("name"), i["rect"]))
            out.append(i)
        return out

    @staticmethod
    def _is_canvas(i: dict) -> bool:
        s = norm(f"{i.get('aid')} {i.get('name')} {i.get('cls')}")
        return i.get("aid") == "image" or bool(re.search(r"canvas|холст", s))

    def _line(self, idx: int, i: dict, w: dict) -> str:
        l, t, r, b = i["rect"]
        s = f"{idx}. {i['type']} «{i.get('name', '')[:70]}»"
        if i.get("password"):
            s += " (пароль)"
        elif i.get("value"):
            s += f" = «{' '.join(i['value'].split())[:120]}»"
        if i.get("state"):
            s += f" [{i['state']}]"
        if i.get("disabled"):
            s += " [недоступен]"
        return s + f" @{(l + r) // 2 - w['rect'][0]},{(t + b) // 2 - w['rect'][1]}"

    def _find(self, w: dict, tree: list[dict], target: str) -> dict:
        raw = str(target).strip()
        m = re.fullmatch(r"#?(\d+)[.)]?", raw) or re.match(r"(\d+)\.\s+[A-Za-z]+ «", raw)
        elems = self._elements(w, tree)
        if m and m.group(1) in self.listed and self.listed_at in (0, w["hwnd"]) and not any(norm(i.get("name")) == raw for i in elems):
            old = self.listed[m.group(1)]
            same = [i for i in tree if i.get("name") == old.get("name") and i["type"] == old["type"] and i.get("aid") == old.get("aid")]
            if same:
                return min(same, key=lambda i: abs(i["rect"][0] - old["rect"][0]) + abs(i["rect"][1] - old["rect"][1]))
            if old["type"] == "OCR":
                return old
        q = norm(raw).strip(" «»\"'")
        q2 = re.sub(r"^(кнопк\w*|button|поле|вкладк\w*|пункт|меню|элемент|инструмент\w*|tool)\s+", "", q).strip(" «»\"'")
        q2 = re.sub(r"\s+(tool|button)$", "", q2)
        if _exe(w) in {"calculatorapp", "calc"}:
            aid = CALC_KEYS.get(q2)
            hit = next((i for i in tree if aid and i.get("aid") == aid), None)
            if hit:
                return hit
        if _synonym(q2) and not any(norm(i.get("name")) == q2 for i in elems):
            q2 = _synonym(q2)

        def rank(i):
            order = {"Button": 0, "SplitButton": 0, "MenuItem": 0, "Edit": 0, "CheckBox": 0, "RadioButton": 0, "TabItem": 0,
                     "Hyperlink": 0, "ComboBox": 0, "ListItem": 1, "TreeItem": 1, "Document": 1, "Text": 3}
            return (0 if i.get("popup") else 1, order.get(i["type"], 2))

        for test in (lambda n: n in (q, q2), lambda n: n.startswith(q2), lambda n: q2 in n):
            hits = [i for i in elems if i.get("name") and q2 and test(norm(i["name"]))]
            hits = hits or [i for i in tree if i.get("aid") and test(norm(i["aid"])) and q2]
            if hits:
                hits.sort(key=rank)
                top = [i for i in hits if rank(i) == rank(hits[0])]
                if len({norm(i["name"]) for i in top}) > 1:
                    raise Refused("подходит несколько элементов", variants=[i["name"] for i in top[:8]])
                return top[0]
        qw = [x for x in words(q2) if len(x) >= 3]
        if qw:
            hits = [i for i in elems if all(_has(norm(i.get("name")), x) for x in qw)]
            if hits and len({norm(i["name"]) for i in hits}) == 1:
                return sorted(hits, key=rank)[0]
            if hits:
                raise Refused("подходит несколько элементов", variants=list(dict.fromkeys(i["name"] for i in hits))[:8])
        if len(elems) < 8:
            for i in self._ocr(w):
                if q2 and q2 in norm(i["name"]):
                    return i
        raise Refused(f"элемент «{raw}» в окне не найден", elements=[i["name"] for i in elems if i.get("name")][:40])

    def _ocr(self, w: dict, img=None) -> list[dict]:
        from .vision import ocr_image

        img = img or self.d.capture(w["hwnd"])
        if img is None:
            return []
        L, T = w["rect"][:2]
        return [{"type": "OCR", "name": o["text"], "aid": "", "rect": (int(o["bbox"][0]) + L, int(o["bbox"][1]) + T,
                int(o["bbox"][2]) + L, int(o["bbox"][3]) + T)} for o in ocr_image(img)[:60]]

    def _point(self, w, x, y):
        try:
            x, y = float(x), float(y)
        except (TypeError, ValueError):
            raise Refused("координаты x и y должны быть числами")
        L, T, R, B = w["rect"]
        if not (0 <= x < R - L and 0 <= y < B - T):
            raise Refused(f"точка вне окна: размер окна {R - L}x{B - T}")
        return int(L + x), int(T + y)

    # ---------- ui_inspect ----------

    def inspect(self, window="", find=""):
        return self._run(self._inspect, window, find)

    def _inspect(self, window, find):
        w = self._resolve(window, False)
        self.step_window = w["title"]
        if w.get("minimized"):
            self.d.restore(w["hwnd"])
            w = self.d.info(w["hwnd"]) or w
            if w.get("minimized"):
                raise Refused(f"окно «{w['title']}» свёрнуто")
        tree = self.d.tree(w["hwnd"])
        elems = self._elements(w, tree)
        img = None
        route = getattr(self.rt, "route", None)
        vision = (route.vision and not blocked(w)) if route is not None else vision_ready()
        if vision or len(elems) < 5:
            img = self.d.capture(w["hwnd"])
        if len(elems) < 5 and img is not None:
            elems = elems + self._ocr(w, img)
        if find:
            f = norm(find)
            f = (_synonym(f) or f) if not any(f in norm(i.get("name")) for i in elems) else f
            elems = [i for i in elems if f in norm(i.get("name")) or f in norm(i.get("value"))] or elems
        if len(elems) > 70:
            # В перегруженном окне сначала оставляем важное: поля, холст и кнопки.
            keep = sorted(range(len(elems)), key=lambda n: (0 if elems[n]["type"] in {"Edit", "Document", "TabItem", "MenuItem", "ComboBox"}
                                                            or self._is_canvas(elems[n]) or elems[n].get("popup") else
                                                            2 if elems[n]["type"] in {"ListItem", "TreeItem", "DataItem"} else 1, n))
            total = len(elems)
            elems = [elems[n] for n in sorted(keep[:70])]
        else:
            total = len(elems)
        self.listed = {str(n): i for n, i in enumerate(elems[:70], 1)}
        self.listed_at = w["hwnd"]
        L, T, R, B = w["rect"]
        res = {"ok": True, **self._ref(w), "size": f"{R - L}x{B - T}",
               "elements": "\n".join(self._line(n, i, w) for n, i in enumerate(elems[:70], 1)) or "элементы не найдены",
               "change": f"элементов: {total}" + (f", первый «{_short(elems[0].get('name') or elems[0]['type'], 30)}»" if find and elems else "")}
        if elems and (wants_ui(self.request) or ACT_RE.search(_unquoted(self.request))):
            res["hint"] = "Дальше действие по названию из списка: несколько подряд — одним ui_steps, одно — ui_click или ui_type."
        if total > 70:
            res["more"] = f"ещё {total - 70}; уточни через find"
        docs = [i["value"] for i in tree if i["type"] in {"Document", "Edit"} and len(i.get("value") or "") > 120]
        if docs:
            res["content"] = docs[0][:1500]
        if vision and img is not None:
            from .vision import image_to_b64

            self.image = image_to_b64(img, 1024)
            res["image"] = "снимок окна приложен следующим сообщением"
        elif not vision:
            res["image"] = "снимка нет: модель зрения не подключена, доступно только дерево элементов"
        return res

    def take_image(self) -> str | None:
        img, self.image = self.image, None
        return img

    # ---------- ui_click ----------

    def click(self, window="", element="", x=None, y=None, button="left", double=False):
        return self._run(self._click, window, element, x, y, button, double)

    def _snapshot(self, w):
        return self.d.tree(w["hwnd"]), self.d.capture(w["hwnd"])

    def _note(self, w, text: str, target: str = "") -> None:
        """Обновляет тот же шаг в чате, пока действие идёт."""
        emit = getattr(self.rt, "_emit_action", None)
        if emit and self.tool:
            emit(self.tool, "исполнение", target or self.step_target, _short(f"{_short(w['title'], 40)} · {text}", 160))

    def _cycle(self, w, first, second, check, retry_name: str):
        """Одно действие и проверка. При неудаче один повтор другим способом, затем остановка.

        first() и second() выполняют действие; second() возвращает название способа или пустую строку.
        check() возвращает (получилось, итог, причина неудачи).
        """
        first()
        ok, res, why = check()
        if ok:
            return res
        if self.cancelled():
            raise Refused("действие остановлено пользователем")
        if not self.d.focus(w["hwnd"]):
            return self._stop(w, res, f"{why}; окно потеряло фокус, повторить не удалось")
        ok, res, why = check()  # программа могла ответить с задержкой
        if ok:
            return res
        if second is None:
            return self._stop(w, res, f"{why}; {retry_name}")
        self._note(w, f"проверка не прошла, повторяю {retry_name}")
        how = second()
        if not how:
            return self._stop(w, res, f"{why}; повтор мог бы задвоить ввод")
        ok, res, why2 = check()
        res["retry"] = how
        if ok:
            res["detail"] += f" (со второй попытки: {how})"
            res["change"] = f"{res.get('change', '')} (со второй попытки)".strip()
            return res
        return self._stop(w, res, f"{why2}. Повтор другим способом ({how}) тоже не помог")

    def _stop(self, w, res: dict, why: str) -> dict:
        why = why.rstrip(". ")
        self.halted = f"Остановился в окне «{w['title']}»: {why}. Результат не подтверждён."
        self.failed = True
        return {**res, "ok": False, "verified": False, "detail": f"остановлено: {why}", "change": f"не подтверждено: {why}"}

    def _check(self, w, before, shot, done: str, extra: dict | None = None, item: dict | None = None, at=None):
        time.sleep(0.3 if self.chain_depth else 0.6)
        cur = self.d.info(w["hwnd"])
        base = {**self._ref(w), **(extra or {})}

        def good(detail, change, **more):
            return True, {"ok": True, "verified": True, **base, "detail": f"{done}; проверка{detail}", "change": change, **more}, ""

        if not cur:
            return good(": окно закрылось", "окно закрылось")
        after = self.d.tree(w["hwnd"])
        changes = tree_diff(before, after)
        if cur["title"] != w["title"]:
            changes.insert(0, f"заголовок окна: {cur['title']}")
        if cur.get("minimized"):
            changes.insert(0, "окно свёрнуто")
        if changes:
            mine = [c for c in changes if item and item.get("name") and c.startswith(item["name"])]
            changes = mine + [c for c in changes if c not in mine]
            return good(" по дереву элементов подтвердила изменения", (mine[0] if mine else "; ".join(changes[:2])), changes=changes)
        focus = [i for i in after if i.get("focus")]
        if focus and not any(i.get("focus") and i.get("name") == focus[0].get("name") and i["rect"] == focus[0]["rect"] for i in before):
            where = f"курсор ввода в поле «{focus[0].get('name') or focus[0]['type']}»"
            return good(f": {where}", where)
        mask = diff_mask(shot, self.d.capture(w["hwnd"]))
        near = 0
        if mask is not None and at is not None:
            ax, ay = at[0] - w["rect"][0], at[1] - w["rect"][1]
            near = int(mask[max(0, ay - 12):ay + 12, max(0, ax - 12):ax + 12].sum())
        if mask is not None and (int(mask.sum()) > 150 or (item is None and near > 4)):
            return good(" по снимку: содержимое окна изменилось", "содержимое окна изменилось")
        return False, base, "ни дерево элементов, ни снимок окна не изменились"

    def _at(self, w, tree, px, py) -> dict | None:
        """Компактный элемент управления под точкой."""
        L, T, R, B = w["rect"]
        limit = 0.08 * (R - L) * (B - T)
        hits = []
        for i in self._elements(w, tree):
            l, t, r, b = i["rect"]
            area = (r - l) * (b - t)
            if i["type"] in CLICKABLE and l <= px < r and t <= py < b and area <= limit and not self._is_canvas(i):
                hits.append((0 if i.get("popup") else 1, area, len(hits), i))
        return min(hits, key=lambda h: h[:3])[3] if hits else None

    def _click(self, window, element, x, y, button, double):
        has_xy = x is not None and y is not None and x != "" and y != ""
        if not element and not has_xy:
            raise Refused("нужен element или координаты x и y")
        button = "right" if norm(button) in {"right", "правая", "правой", "пкм"} else "left"
        double = double is True or norm(double) in {"true", "1", "да"}
        num = re.match(r"(\d+)\.\s+[A-Za-z]+ «", str(element).strip())
        shown = (self.listed.get(num.group(1) if num else str(element).strip("#. ")) or {}).get("name") or element
        what = f"нажать «{shown}»" if element else f"нажать в точке {x}, {y}"
        w = self._prepare(window, what)
        t0 = time.time()
        try:
            before, shot = self._snapshot(w)
            item, via = None, "element"
            if element:
                try:
                    item = self._find(w, before, element)
                except Refused as exc:
                    if not has_xy or "variants" in exc.result:
                        raise
            if item is None:
                px, py = self._point(w, x, y)
                item = self._at(w, before, px, py)
                via = "element" if item else "point"
            elif item["type"] == "OCR":
                via = "ocr"
            if item is not None:
                if item.get("disabled"):
                    raise Refused(f"элемент «{item['name']}» сейчас недоступен")
                px, py = self._center(item)
                name = item.get("name") or item["type"]
                label, extra = f"по «{name}»", {"element": name, "via": via}
                self.step_target = name
            else:
                name = ""
                label, extra = f"в точке {x}, {y}", {"via": via}
            self._note(w, "проверяю результат")
            plain = button == "left" and not double
            if item is not None and plain and (item.get("state") == "выбран" or (
                    item["type"] in {"Edit", "Document"} and item.get("focus"))):
                state = "уже выбран" if item.get("state") == "выбран" else "курсор уже в поле"
                return {"ok": True, "verified": True, **self._ref(w), **extra, "detail": f"«{name}»: {state}", "change": state}
            done = f"клик {label} выполнен"
            tree_item = item is not None and via == "element" and plain

            def check():
                ok, res, why = self._check(w, before, shot, done, extra, item, (px, py))
                if not ok and tree_item and item.get("state") == "вкл" and item["type"] != "CheckBox":
                    # Повторное нажатие на уже включённый инструмент ничего не меняет.
                    return True, {"ok": True, "verified": True, **res, "detail": f"«{name}» уже включён", "change": "уже включён"}, ""
                return ok, res, why

            def again():
                if tree_item and self.d.activate(w["hwnd"], item, self.cancelled):
                    return "через дерево элементов"
                self.d.click(w["hwnd"], px, py, button, double, self.cancelled, slow=True)
                return "медленное нажатие мышью"

            if item is not None and item["type"] == "Text" and plain:
                self.d.click(w["hwnd"], px, py, button, double, self.cancelled)
                ok, res, _ = check()
                if ok:
                    return res
                raise Refused(f"«{name}» — просто надпись, нажатие ничего не меняет. Чтобы взять её текст, используй ui_steps с шагом read")
            if RISKY_RE.search(norm(name)) or i18n.risky(norm(name)):
                again, how = None, "необратимое действие автоматически не повторяю"
            else:
                how = "через дерево элементов" if tree_item else "медленным нажатием"
            return self._cycle(w, lambda: self.d.click(w["hwnd"], px, py, button, double, self.cancelled), again,
                               check, how)
        finally:
            self.spent += time.time() - t0

    @staticmethod
    def _center(item):
        l, t, r, b = item["rect"]
        if "SplitButton" in (item.get("cls") or ""):
            return (l + r) // 2, t + (b - t) // 3
        return (l + r) // 2, (t + b) // 2

    # ---------- ui_type ----------

    def type(self, window="", text="", key="", element=""):
        return self._run(self._type, window, text, key, element)

    def _press(self, w, codes, key, before, shot, done):
        def again():
            self.d.press(w["hwnd"], codes, self.cancelled, slow=True)
            return "медленное нажатие клавиши"

        how = "медленным нажатием"
        if codes[-1] in (0x0D, 0x2E, 0x73):
            again, how = None, f"клавишу {key} автоматически не повторяю"
        return self._cycle(w, lambda: self.d.press(w["hwnd"], codes, self.cancelled), again,
                           lambda: self._check(w, before, shot, done), how)

    def _type(self, window, text, key, element):
        from .ui_desktop import parse_keys

        text = "" if text is None else str(text)
        if not text and not key:
            raise Refused("нужен text или key")
        if len(text) > 2000:
            raise Refused("текст длиннее 2000 символов")
        try:
            codes = parse_keys(str(key)) if key else []
        except ValueError as exc:
            raise Refused(str(exc))
        what = f"ввести текст «{text[:120]}»" if text else f"нажать клавишу {key}"
        if text and key:
            what += f" и нажать {key}"
        w = self._prepare(window, what)
        t0 = time.time()
        try:
            before, shot = self._snapshot(w)
            item = None
            if element:
                item = self._find(w, before, element)
                if item.get("password"):
                    raise Refused("в поля паролей я не печатаю")
                self.d.click(w["hwnd"], *self._center(item), "left", False, self.cancelled)
                time.sleep(0.3)
            field = self.d.focused_field(w["hwnd"]) or {}
            if text and not element and field.get("type") not in {"Edit", "Document", "ComboBox"} and "value" not in field:
                fields = [i for i in before if i["type"] in {"Edit", "Document"} and not i.get("password")]
                docs = [i for i in fields if i["type"] == "Document"] or fields
                if len(docs) == 1 and _exe(w) not in {"calculatorapp", "calc"}:
                    item = docs[0]
                    self.d.click(w["hwnd"], *self._center(item), "left", False, self.cancelled)
                    time.sleep(0.3)
                    field = self.d.focused_field(w["hwnd"]) or {}
            if field.get("password"):
                raise Refused("в поля паролей я не печатаю")
            self._note(w, "проверяю результат")
            if not text:
                return self._press(w, codes, key, before, shot, f"клавиша {key} нажата")

            old = _flat(field.get("value") or "")
            want = _flat(text)
            letters = lambda s: "".join(ch for ch in s if ch.isalnum())  # noqa: E731
            seen = {"value": None, "readable": False}

            def check():
                time.sleep(0.4)
                now = self.d.focused_field(w["hwnd"]) or {}
                value = now.get("value")
                seen["value"] = value
                if value is not None:
                    new = _flat(value)
                    if want and new != old and (new.count(want) > old.count(want) or want in new or (
                            letters(want) and letters(new).count(letters(want)) > letters(old).count(letters(want)))):
                        return True, {"ok": True, "verified": True, **self._ref(w), "detail": "текст введён; проверка: он есть в поле ввода",
                                      "field": value[-300:], "change": f"в поле появилось {len(text)} симв."}, ""
                    if now.get("type") in {"Edit", "Document"}:
                        seen["readable"] = True
                        why = "поле ввода не изменилось" if new == old else "в поле оказался другой текст"
                        return False, {**self._ref(w), "field": value[-300:]}, why
                if codes:
                    # Поле не читается: судим по итогу после клавиши.
                    return True, {"ok": True, "verified": True, **self._ref(w), "detail": "", "change": "", "blind": True}, ""
                return self._check(w, before, shot, "ввод выполнен")

            def again():
                if seen["readable"] and _flat(seen["value"] or "") != old:
                    return ""  # часть текста уже введена, повтор её задвоит
                if item is not None and item["type"] != "OCR":
                    self.d.focus_field(w["hwnd"], item)
                if seen["readable"] and self.d.set_value(w["hwnd"], text, self.cancelled):
                    return "запись через дерево элементов"
                if item is not None:
                    self.d.click(w["hwnd"], *self._center(item), "left", False, self.cancelled, slow=True)
                    time.sleep(0.3)
                self.d.type(w["hwnd"], text, self.cancelled, slow=True)
                return "повторный фокус и медленный ввод"

            res = self._cycle(w, lambda: self.d.type(w["hwnd"], text, self.cancelled), again, check, "другим способом")
            if not res.get("ok") or not codes:
                return res
            blind = res.pop("blind", False)
            b2, s2 = (before, shot) if blind else self._snapshot(w)
            out = self._press(w, codes, key, b2, s2, f"текст введён, клавиша {key} нажата")
            if out.get("ok") and not blind:
                out["change"] = f"{res['change']}; {out['change']}"
            if res.get("retry") and "retry" not in out:
                out["retry"] = res["retry"]
            return out
        finally:
            self.spent += time.time() - t0

    # ---------- ui_draw ----------

    def draw(self, window="", subject="", shapes=""):
        res = self._run(self._draw, window, subject, shapes)
        self.drawings.append(res)
        return res

    def _canvas(self, w, tree, shot):
        L, T, R, B = w["rect"]
        found = [i for i in tree if self._is_canvas(i) and (i["rect"][2] - i["rect"][0]) > 150]
        if found:
            l, t, r, b = max(found, key=lambda i: (i["rect"][2] - i["rect"][0]) * (i["rect"][3] - i["rect"][1]))["rect"]
        else:
            big = [i for i in tree if i["type"] in {"Document", "Image", "Custom", "Pane"} and not i.get("popup")]
            area = (R - L) * (B - T)
            big = [i for i in big if 0.15 * area < (i["rect"][2] - i["rect"][0]) * (i["rect"][3] - i["rect"][1]) < 0.85 * area]
            if big:
                l, t, r, b = max(big, key=lambda i: (i["rect"][2] - i["rect"][0]) * (i["rect"][3] - i["rect"][1]))["rect"]
            else:
                l, t, r, b = L + (R - L) // 10, T + (B - T) // 4, R - (R - L) // 10, B - (B - T) // 10
        l, t, r, b = max(l, L, 0) + 12, max(t, T, 0) + 12, min(r, R) - 12, min(b, B) - 12
        if r - l < 80 or b - t < 80:
            raise Refused("в окне не найдена область для рисования")
        return l, t, r, b

    def _free_box(self, w, box, shot):
        """Квадрат в свободной части холста."""
        l, t, r, b = box
        side = min(r - l, b - t)
        L, T = w["rect"][:2]
        options = [(l + (r - l - side) // 2, t + (b - t - side) // 2), (l, t), (r - side, t), (l, b - side), (r - side, b - side)]

        def busy(o):
            crop = _arr(shot.crop((o[0] - L, o[1] - T, o[0] - L + side, o[1] - T + side)))[::4, ::4]
            return float((np.abs(crop - np.median(crop.reshape(-1, 3), axis=0)).max(axis=2) > 28).mean())

        scores = [busy(o) for o in options]
        o = options[0] if scores[0] < 0.002 else options[int(np.argmin(scores))]
        return o[0], o[1], side

    def _plan(self, subject: str, shapes):
        subject = " ".join(str(subject or "").split())[:120]
        given, bad = ui_shapes.parse(shapes) if shapes else ([], [])
        about = norm(i18n.gloss(subject))
        simple = bool(SIMPLE_RE.search(about)) and len(words(subject)) <= 4
        if given and (not subject or simple or re.search(r"лини|штрих|\bline|stroke", about)):
            return given, bad, False
        if not subject:
            raise Refused("не понял, что рисовать. " + ui_shapes.HELP, bad=bad[:5])
        if simple:
            for pattern, shape in SIMPLE_SHAPES:
                if re.search(pattern, about):
                    if "вертикал" in about and shape.startswith("line"):
                        shape = "line 50 10 50 90"
                    elif "диагонал" in about and shape.startswith("line"):
                        shape = "line 15 85 85 15"
                    return ui_shapes.parse(shape)[0], [], False
        ready = ui_shapes.sketch(subject) or (ui_shapes.sketch(about) if i18n.localized() else "")
        if ready:
            return ui_shapes.parse(ready, compose=True)[0], [], True
        for _ in range(2):
            if self.cancelled():
                raise Refused("действие остановлено пользователем")
            try:
                strokes, _bad = ui_shapes.parse(compose(subject, getattr(self.rt, "cancel_event", None)), compose=True)
            except Exception:
                strokes = []
            if len(strokes) >= (1 if simple else 3):
                return strokes, [], True
        if given:
            return ui_shapes.parse(shapes, compose=True)[0], bad, True
        raise Refused("не удалось составить рисунок")

    def _draw(self, window, subject, shapes):
        if not subject and not shapes:
            raise Refused("укажи subject (что нарисовать) или shapes (штрихи)")
        for r in self.drawings:
            if subject and norm(r.get("subject")) == norm(subject) and "coverage" in r:
                return r
        w = self._prepare(window, f"нарисовать мышью: {subject or 'штрихи'}")
        strokes, bad, composed = self._plan(subject, shapes)
        self._note(w, "смотрю холст")
        if self.cancelled():
            raise Refused("действие остановлено пользователем")
        if not self.d.focus(w["hwnd"]):
            raise Refused("окно потеряло фокус")
        t0 = time.time()
        try:
            tree = self.d.tree(w["hwnd"])
            canvas = next((i for i in tree if self._is_canvas(i)), None)
            paint = bool(canvas) and _exe(w) == "mspaint"
            tool = norm(canvas.get("name")) if canvas else ""
            single_line = len(strokes) == 1 and len(strokes[0]) == 2
            # Инструмент, выбранный пользователем, сохраняем, если им можно выполнить рисунок.
            usable = re.search(r"кист|карандаш|brush|pencil", tool) or (single_line and re.search(r"лини|line", tool))
            if paint and not usable:
                brush = next((i for i in tree if i.get("aid") in {"BrushesSplitButton", "PencilTool"}), None)
                if brush:
                    self.d.click(w["hwnd"], *self._center(brush), "left", False, self.cancelled)
                    time.sleep(0.4)
                    tree = self.d.tree(w["hwnd"])
                    tool = "кисть"
            L, T, R, B = w["rect"]
            self.d.move(L + (R - L) // 2, B - 15)
            time.sleep(0.2)
            before = self.d.capture(w["hwnd"])
            if before is None:
                raise Refused("не удалось снять окно до рисования, проверить результат будет нечем")
            box = self._canvas(w, tree, before)
            ox, oy, side = self._free_box(w, box, before)
            if not composed:
                l, t, r, b = box
                side = min(r - l, b - t)
                ox, oy = l + (r - l - side) // 2, t + (b - t - side) // 2
            screen = [[(ox + x / 100 * side, oy + y / 100 * side) for x, y in s] for s in strokes]
            for s in (screen[0][0], (ox, oy), (ox + side, oy + side), (ox + side, oy), (ox, oy + side)):
                if not self.d.point_ok(w["hwnd"], int(s[0]), int(s[1])):
                    raise Refused("холст перекрыт другим окном")
            local = [[(x - L, y - T) for x, y in s] for s in screen]
            st = {"done": 0, "after": None}

            def park():
                self.d.move(L + (R - L) // 2, B - 15)
                time.sleep(0.6)
                st["after"] = self.d.capture(w["hwnd"])

            def first():
                self._note(w, "рисую")
                self.d.move(ox + side // 2, oy + side // 2)
                time.sleep(0.3)
                for s in screen:
                    if self.spent + time.time() - t0 > self.max_seconds:
                        break
                    self.d.stroke(w["hwnd"], s, self.cancelled)
                    st["done"] += 1
                park()

            def lost():
                mask = diff_mask(before, st["after"])
                if mask is None or not mask.any():
                    return list(screen)
                near = np.asarray(Image.fromarray((mask * 255).astype(np.uint8)).filter(ImageFilter.MaxFilter(11))) > 0
                return [s for s, loc in zip(screen, local) if _covered(near, loc) < 0.5]

            def again():
                how = "медленные штрихи"
                todo = lost() or list(screen)
                if paint:
                    alt = "PencilTool" if re.search(r"кист|brush", tool) else "BrushesSplitButton"
                    other = next((i for i in tree if i.get("aid") == alt), None)
                    if other:
                        self.d.click(w["hwnd"], *self._center(other), "left", False, self.cancelled)
                        time.sleep(0.4)
                        how = f"инструмент «{other.get('name')}» и медленные штрихи"
                for s in todo:
                    if self.spent + time.time() - t0 > self.max_seconds:
                        break
                    self.d.stroke(w["hwnd"], s, self.cancelled, slow=True)
                park()
                return how

            def check():
                cover, _ = stroke_coverage(before, st["after"], local)
                pct = round(cover * 100)
                res = {**self._ref(w), "subject": subject or "", "strokes": st["done"], "coverage": round(cover, 2)}
                if bad:
                    res["skipped"] = bad[:5]
                if cover < 0.6 or st["done"] < len(screen):
                    why = "холст не изменился" if cover < 0.05 else f"на холсте видно только {pct}% штрихов"
                    if st["done"] < len(screen):
                        why = "не хватило времени на все штрихи"
                    return False, res, why
                what = "линия появилась на холсте" if single_line else f"на холсте {pct}% штрихов"
                return True, {"ok": True, "verified": True, **res, "change": what,
                              "detail": f"рисунок проверен по снимку окна: на холсте появилось {pct}% задуманных штрихов"}, ""

            def attempt():
                first()
                if st["done"] == len(screen) and len(screen) > 6:
                    # Программа иногда теряет отдельный штрих составного рисунка.
                    missing = lost()
                    if 0 < len(missing) <= 3:
                        for s in missing:
                            self.d.stroke(w["hwnd"], s, self.cancelled)
                        park()

            res = self._cycle(w, attempt, again, check, "медленнее")
            after = st["after"]
        finally:
            self.spent += time.time() - t0
        if after is not None and not self.private:
            try:
                SHOTS_DIR.mkdir(parents=True, exist_ok=True)
                for old in sorted(SHOTS_DIR.glob("draw-*.png"))[:-9]:
                    old.unlink(missing_ok=True)
                path = SHOTS_DIR / f"draw-{time.strftime('%Y%m%d-%H%M%S')}.png"
                after.save(path)
                res["screenshot"] = str(path)
            except OSError:
                pass
        route = getattr(self.rt, "route", None)
        if res.get("ok") and subject and composed and (route.vision if route is not None else vision_ready()):
            try:
                pad = 10
                crop = after.crop((max(0, ox - L - pad), max(0, oy - T - pad), min(after.width, ox - L + side + pad), min(after.height, oy - T + side + pad)))
                ok, seen = judge(subject, crop, getattr(self.rt, "cancel_event", None))
            except Exception:
                ok, seen = None, ""
            if seen:
                res["seen"] = seen
            if ok is False:
                return self._stop(w, res, f"штрихи на холсте есть, но проверка по картинке не узнала «{subject}»")
            if ok:
                res["detail"] += "; модель зрения узнала рисунок"
        return res

    # ---------- ui_steps ----------

    def steps(self, window="", steps=""):
        return self._run(self._steps, window, steps)

    def _reach(self, query: str, act: bool) -> dict:
        """Окно для цепочки. Если пользователь просил открыть программу, запускаем её сами."""
        t = _unquoted(f"{self.request}. {self.learned}")
        q = str(query or "").strip()
        asked_open = bool(OPEN_RE.search(t))
        known = any(norm(q) in norm(f"{l['name']} {l.get('label', '')}") for l in self.launches)
        if q and asked_open and not known and not self.target and self._asked_to_open(q) and not any(
                l["hwnd"] and (w := self.d.info(l["hwnd"])) and self._score(q, w) for l in self.launches):
            if not OPEN_RE.search(_unquoted(self.request)):
                # Повтор по образцу: если такое окно уже открыто нами, работаем в нём.
                mine = [w for w in self.d.windows() if OWNED.get(w["hwnd"]) == w["pid"] and self._score(q, w)]
                if mine:
                    return mine[0]
            return self._launch(q)
        try:
            return self._resolve(q, act)
        except Refused as exc:
            if q and "windows" not in exc.result and not known and (
                    (asked_open and self._asked_to_open(q)) or (exc.result.get("missing") and self._implied(q))):
                return self._launch(q)
            raise

    def _implied(self, q: str) -> bool:
        """Вторую программу из просьбы, которая не запущена, открываем сами."""
        t = _unquoted(f"{self.request}. {self.learned}")
        if not (self.launches or self.granted or self.chain_depth) or re.search(r"[\\/:]", q):
            return False
        t = _plain(f"{self.request}. {self.learned}")
        return any(any(_has(norm(q), k) for k in keys) and any(_has(t, k) for k in keys)
                   for procs, keys in _apps() if procs[0] in {"mspaint", "notepad", "calculatorapp", "charmap"})

    def _asked_to_open(self, q: str) -> bool:
        t = _unquoted(f"{self.request}. {self.learned}")
        qw = [x for x in words(q) if len(x) >= 3 and not _generic(x)]
        if not qw or re.search(r"[\\/:]", q):
            return False
        names = set(qw)
        for _, keys in _apps():
            if any(_has(norm(q), k) for k in keys):
                names |= set(keys)
        if i18n.localized():
            # Переводим только глаголы открытия и союзы: название программы остаётся в исходных словах.
            t = i18n.gloss(_plain(f"{self.request}. {self.learned}"), keep=lambda v: bool(OPEN_RE.search(v)) or v in {"и", "затем", "потом"})
        for m in OPEN_RE.finditer(t):
            tail = re.split(r"[,.;]|\b(и|затем|потом)\b", t[m.end():])[0]
            if any(_has(tail, k) for k in names):
                return True
        return False

    def _launch(self, q: str) -> dict:
        if self.dry_run:
            raise Refused("включён пробный режим dry_run, действия в окнах отключены")
        name = LAUNCH_ALIASES.get(norm(q), q)
        if name == q:
            name = next((LAUNCH_ALIASES.get(k, k) for _, keys in APPS for k in keys
                         if len(words(q)) <= 3 and _has(norm(q), k) and k not in {"браузер", "browser"}), q)
        if name == q and i18n.localized():
            alias = i18n.app(q)
            if alias == q and len(words(q)) <= 3:
                alias = next((k for a, k in i18n.active().apps.items() if _has(norm(q), a) and k not in {"браузер", "browser"}), q)
            name = LAUNCH_ALIASES.get(norm(alias), alias)
        self.before_launch(q)
        res = self.rt.app_launch(name)
        if not res.get("ok"):
            self.launches.pop()
            raise Refused(res.get("detail") or f"не удалось открыть «{q}»")
        launch = self.launches[-1]
        launch["label"] = res.get("name") or q
        launch["at"] = time.time()
        w = self._launched(launch, 20)
        launch["settled"] = True
        if not w:
            return self._resolve(q, True)
        reason = blocked(w)
        if reason:
            raise Refused(reason)
        return w

    def _read(self, w: dict, target: str) -> str:
        w = self.d.info(w["hwnd"]) or w
        tree = self.d.tree(w["hwnd"])
        item = None
        target = SLOT_RE.sub("", target).strip()
        if _exe(w) in {"calculatorapp", "calc"} and (not target or not any(norm(i.get("name")) == norm(target) for i in tree)):
            item = next((i for i in tree if i.get("aid") == "CalculatorResults"), None)
        if item is None and target:
            try:
                item = self._find(w, tree, target)
            except Refused as exc:
                if "variants" in exc.result:
                    raise
        if item is None:
            fields = [i for i in tree if i["type"] in {"Document", "Edit"} and i.get("value") and not i.get("password")]
            fields.sort(key=lambda i: (not i.get("focus"), i["type"] != "Document"))
            if target and len(fields) != 1:
                raise Refused(f"элемент «{target}» в окне не найден",
                              elements=[i["name"] for i in self._elements(w, tree) if i.get("name")][:40])
            if not fields:
                raise Refused("в окне нет поля с текстом; укажи, что прочитать")
            item = fields[0]
        if item.get("password"):
            raise Refused("поля паролей я не читаю")
        value = _calc_value(item).strip()
        if not value:
            raise Refused(f"в «{item.get('name') or item['type']}» пусто")
        return value[:1500]

    def _steps(self, window, steps):
        plan = _as_transfer(parse_steps(steps))
        if not plan:
            raise Refused("нужен список шагов steps, например «click Файл; click Сохранить»")
        if len(plan) > MAX_CHAIN:
            raise Refused(f"в одной цепочке не больше {MAX_CHAIN} шагов")
        acts = {"click", "type", "key", "draw"}
        done: list[str] = []
        value = ""
        w = None
        last: dict = {}
        used: list[str] = []

        def enter(query, start):
            ahead = []
            for st in plan[start:]:
                if st["do"] == "window":
                    break
                ahead.append(st)
            win = self._reach(query, any(st["do"] in acts for st in ahead))
            self.chain = _short("; ".join(_step_text({**st, "arg": SLOT_RE.sub(lambda _m: value or "прочитанное значение", st["arg"])})
                                          for st in ahead if st["do"] in acts), 300)
            if win["title"] not in used:
                used.append(win["title"])
            return win

        def stop(i, res):
            why = res.get("detail", "шаг не выполнен")
            out = {k: v for k, v in res.items() if k in {"variants", "elements", "windows", "verified"}}
            out.update({"ok": False, **(self._ref(w) if w else {}), "done": done,
                        "detail": f"выполнено {len(done)} из {len(plan)}; шаг «{_step_text(plan[i])}» не выполнен: {why}",
                        "change": f"{len(done)} из {len(plan)}: {why}"})
            if value:
                out["value"] = value
            if not self.halted:
                out["left"] = "; ".join(f"{st['do']} {st.get('element') + ' = ' if st.get('element') else ''}{st['arg']}" for st in plan[i:])
                out["hint"] = "Сделанное не повторяй. Продолжи с оставшихся шагов; если элемент не найден, посмотри окно через ui_inspect."
            elif done:
                self.halted += f" До этого выполнено: {'; '.join(done[-5:])}."
            return out

        self.chain_depth += 1
        try:
            if plan[0]["do"] != "window":
                try:
                    w = enter(window, 0)
                except Refused as exc:
                    exc.result.pop("missing", None)
                    self._progress(exc.result)
                    raise
            elif window and not plan[0]["arg"]:
                plan[0]["arg"] = window
            i = 0
            while i < len(plan):
                st = plan[i]
                do, arg = st["do"], st["arg"]
                if self.cancelled():
                    return stop(i, {"detail": "действие остановлено пользователем"})
                try:
                    if do == "window":
                        w = enter(arg, i + 1)
                        self.step_window = w["title"]
                        done.append(f"окно «{_short(w['title'], 40)}»")
                        i += 1
                        continue
                    if do == "wait":
                        try:
                            time.sleep(min(5.0, max(0.2, float(re.sub(r"[^\d.]", "", arg) or 1))))
                        except ValueError:
                            time.sleep(1)
                        done.append("пауза")
                        i += 1
                        continue
                    if do == "read":
                        value = self._read(w, arg)
                        done.append(f"прочитано «{_short(value, 80)}»")
                        i += 1
                        continue
                except Refused as exc:
                    self._progress(exc.result)
                    return stop(i, exc.result)
                if SLOT_RE.search(arg):
                    if not value:
                        return stop(i, {"detail": "нечего подставить: сначала нужен шаг read"})
                    arg = SLOT_RE.sub(lambda _m: value, arg)
                cur = self.d.info(w["hwnd"])
                if not _same(cur, w):
                    return stop(i, {"detail": "окно закрылось"})
                if cur["pid"] != w["pid"]:
                    reason = blocked(cur)
                    if reason:
                        return stop(i, {"detail": reason})
                    w = cur
                    if cur["hwnd"] in self.granted:
                        self.granted[cur["hwnd"]] = cur
                if _exe(w) in {"calculatorapp", "calc"}:
                    # В калькуляторе выражение надёжнее набрать кнопками.
                    expr = arg.replace(" ", "")
                    if do == "type" and re.fullmatch(r"[\d+\-*/×÷=.,:%]+", expr):
                        keys = [{"do": "click", "arg": ch} for ch in expr]
                        if norm(st.get("key")) in {"enter", "return"}:
                            keys.append({"do": "click", "arg": "="})
                        plan[i:i + 1] = keys
                        continue
                    if do == "key" and norm(arg) in {"enter", "return"}:
                        plan[i] = {"do": "click", "arg": "="}
                        continue
                    if do == "click" and re.fullmatch(r"[\d+\-*/×÷=.,:]{2,}", expr):
                        plan[i:i + 1] = [{"do": "click", "arg": ch} for ch in expr]
                        continue
                self.target = self.granted.get(w["hwnd"]) or cur
                target = ""
                self._note(w, f"{i + 1}/{len(plan)}: {_step_text(st)}")
                if do == "click":
                    if (RISKY_RE.search(norm(arg)) or i18n.risky(norm(arg))) and done and any(not d.startswith("окно") for d in done):
                        return stop(i, {"detail": "необратимое действие в середине цепочки не выполняю вслепую, вызови его отдельно через ui_click"})
                    res = self.click(target, arg)
                elif do == "type":
                    res = self.type(target, arg, st.get("key", ""), st.get("element", ""))
                elif do == "key":
                    res = self.type(target, "", arg)
                else:
                    shape = bool(re.match(r"(line|path|curve|circle|ellipse|rect|poly)\s+\d", arg))
                    res = self.draw(target, "" if shape else arg, arg if shape else "")
                if not res.get("ok"):
                    return stop(i, res)
                last = res
                done.append(_step_text({**st, "arg": res.get("element") or arg}) + (f" ({_short(res['change'], 60)})" if res.get("change") else ""))
                i += 1
        finally:
            self.chain_depth -= 1
            self.chain = ""
        if w is None:
            raise Refused("непонятно, в каком окне действовать")
        out = {"ok": True, "verified": True, **self._ref(w), "done": done,
               "detail": f"выполнено и проверено шагов: {len(done)}", "change": f"шагов: {len(done)}" + (f" · {last['change']}" if last.get("change") else "")}
        if len(used) > 1:
            out["windows"] = used
        if not value and _exe(w) == "calculatorapp" and self.d.info(w["hwnd"]):
            try:
                value = self._read(w, "")
            except Refused:
                pass
        if value:
            out["value"] = value
        for k in ("changes", "field", "coverage", "subject", "seen"):
            if k in last:
                out[k] = last[k][:5] if k == "changes" else last[k]
        return out

    # ---------- итог хода ----------

    def nudge(self) -> str:
        """Один раз напоминает модели дорисовать, если она остановилась после запуска программы."""
        if self.nudged or self.halted or self.drawings or not self.launches or not wants_drawing(self.request):
            return ""
        self.nudged = True
        return "Рисунок ещё не сделан. Вызови ui_draw, указав окно и что нарисовать."

    def guarded(self) -> bool:
        return bool(self.halted or any(not r.get("verified") for r in self.drawings[-1:])
                    or (wants_drawing(self.request) and not self.drawings))

    def final(self, answer: str) -> str:
        if self.halted:
            return self.halted
        if self.drawings:
            last = self.drawings[-1]
            if not last.get("verified"):
                why = re.sub(r"\.?\s*(Не говори|Скажи об этом).*$", "", last.get("detail", "")).strip()
                return f"Не могу подтвердить, что рисунок получился: {why}."
        elif wants_drawing(self.request):
            if not answer or CLAIM_RE.search(norm(answer)) or i18n.claims(norm(answer)) or "?" not in answer:
                why = f" Причина: {self.last_error}." if self.last_error else ""
                return "Рисунок не сделан: рисование в окне не выполнялось." + why
        return answer
