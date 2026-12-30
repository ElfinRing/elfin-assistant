"""Подготовка текста для русского голоса Silero: числа, знаки и латиница словами,
а также разметка интонации (звёздочки и SSML)."""

from __future__ import annotations

import re
import xml.etree.ElementTree as ET

ONES = "ноль один два три четыре пять шесть семь восемь девять десять одиннадцать двенадцать тринадцать четырнадцать пятнадцать шестнадцать семнадцать восемнадцать девятнадцать".split()
TENS = "_ _ двадцать тридцать сорок пятьдесят шестьдесят семьдесят восемьдесят девяносто".split()
HUNDREDS = "_ сто двести триста четыреста пятьсот шестьсот семьсот восемьсот девятьсот".split()
SCALES = [(10**9, ("миллиард", "миллиарда", "миллиардов"), False), (10**6, ("миллион", "миллиона", "миллионов"), False), (1000, ("тысяча", "тысячи", "тысяч"), True)]


def plural(n: int, forms) -> str:
    n = abs(n) % 100
    if 11 <= n <= 19:
        return forms[2]
    n %= 10
    return forms[0] if n == 1 else forms[1] if 2 <= n <= 4 else forms[2]


def _triple(n: int, female: bool = False) -> list[str]:
    out = [HUNDREDS[n // 100]] if n >= 100 else []
    n %= 100
    if n >= 20:
        out.append(TENS[n // 10])
        n %= 10
    if n:
        out.append({1: "одна", 2: "две"}.get(n, ONES[n]) if female else ONES[n])
    return out


def number(n: int) -> str:
    if n == 0:
        return "ноль"
    if n >= 10**12:
        return " ".join(ONES[int(d)] for d in str(n))
    out: list[str] = []
    for size, forms, female in SCALES:
        part, n = divmod(n, size)
        if part:
            out += _triple(part, female) + [plural(part, forms)]
    return " ".join(out + _triple(n))


def digits(raw: str) -> str:
    if len(raw) > 1 and raw.startswith("0") or len(raw) > 12:
        return " ".join(ONES[int(d)] for d in raw)
    return number(int(raw))


LETTERS = dict(zip("abcdefghijklmnopqrstuvwxyz", "эй би си ди и эф джи эйч ай джей кей эл эм эн оу пи кью ар эс ти ю ви дабл-ю экс уай зед".split()))
WORDS = {"python": "пайтон", "windows": "виндоус", "github": "гитхаб", "google": "гугл", "jarvis": "джарвис", "elfin": "элфин", "linux": "линукс",
         "excel": "эксель", "word": "ворд", "chrome": "хром", "youtube": "ютуб", "wifi": "вайфай", "wi-fi": "вайфай", "ok": "окей",
         "okay": "окей", "file": "файл", "online": "онлайн", "iphone": "айфон", "android": "андроид", "microsoft": "майкрософт",
         "telegram": "телеграм", "java": "джава", "javascript": "джаваскрипт", "code": "код", "update": "апдейт", "server": "сервер",
         "habr": "хабр", "wikipedia": "википедия", "yandex": "яндекс", "gmail": "джимейл", "mail": "мейл", "email": "имейл",
         "e-mail": "имейл", "outlook": "аутлук", "teams": "тимс", "zoom": "зум", "steam": "стим", "discord": "дискорд",
         "whatsapp": "вотсап", "firefox": "файрфокс", "edge": "эдж", "browser": "браузер", "users": "юзерс", "user": "юзер",
         "desktop": "десктоп", "documents": "документы", "downloads": "загрузки", "report": "репорт", "readme": "ридми",
         "config": "конфиг", "settings": "сеттингс", "data": "дата", "test": "тест", "main": "мейн", "app": "апп",
         "git": "гит", "rust": "раст", "docker": "докер", "chatgpt": "чат джи пи ти", "openai": "оупен эй ай", "claude": "клод",
         "cursor": "курсор", "silero": "силеро", "whisper": "виспер", "llama": "лама", "ollama": "оллама", "nvidia": "энвидиа",
         "intel": "интел", "apple": "эппл", "macos": "мак о эс", "ios": "ай о эс", "stackoverflow": "стек оверфлоу",
         "reddit": "реддит", "vk": "вэ ка", "com": "ком", "ru": "ру", "org": "орг", "net": "нет", "io": "ай оу", "dev": "дев",
         "by": "бай", "ai": "эй ай", "info": "инфо", "localhost": "локалхост", "web": "веб", "site": "сайт",
         "home": "хоум", "work": "ворк", "project": "проджект", "projects": "проджектс", "docs": "докс", "src": "сорс",
         "scripts": "скриптс", "logs": "логи", "log": "лог", "temp": "темп", "program": "програм", "files": "файлс",
         "start": "старт", "stop": "стоп", "enter": "энтер", "ctrl": "контрол", "alt": "альт", "shift": "шифт", "esc": "эскейп",
         "tab": "таб", "win": "вин", "delete": "делит", "space": "спейс", "backspace": "бэкспейс", "true": "тру", "false": "фолс",
         "null": "нал", "none": "нан", "error": "эррор", "install": "инсталл", "run": "ран", "build": "билд", "help": "хелп",
         "new": "нью", "open": "оупен", "save": "сейв", "close": "клоуз", "name": "нейм", "time": "тайм", "type": "тайп",
         "list": "лист", "get": "гет", "set": "сет", "make": "мейк", "the": "зе", "and": "энд", "of": "оф", "to": "ту",
         "is": "из", "you": "ю", "one": "уан", "two": "ту", "hello": "хэллоу", "world": "ворлд", "game": "гейм", "video": "видео",
         "audio": "аудио", "music": "мьюзик", "photo": "фото", "image": "имидж", "text": "текст", "table": "тейбл",
         "bluetooth": "блютус", "office": "офис", "powerpoint": "пауэрпоинт", "notepad": "ноутпад", "powershell": "пауэршелл",
         "typescript": "тайпскрипт", "react": "реакт", "node": "ноуд", "nodejs": "ноуд джей эс", "api": "эй пи ай",
         "json": "джейсон", "yaml": "ямл", "sql": "эс кью эл", "sqlite": "эс кью эл лайт", "gui": "джи ю ай", "ui": "ю ай",
         "os": "о эс", "id": "ай ди", "ip": "ай пи", "url": "ю ар эл", "usb": "ю эс би", "ssd": "эс эс ди",
         "ram": "рам", "bios": "биос", "nasa": "наса", "vs": "против", "etc": "и так далее"}
EXTS = {"txt": "тэ икс тэ", "pdf": "пи ди эф", "doc": "док", "docx": "док икс", "xls": "икс эл эс", "xlsx": "икс эл эс икс",
        "csv": "си эс ви", "ppt": "пи пи ти", "pptx": "пи пи ти икс", "py": "пай", "js": "джей эс", "ts": "ти эс", "rs": "ар эс",
        "json": "джейсон", "xml": "икс эм эл", "yaml": "ямл", "yml": "ямл", "toml": "томл", "ini": "ини", "cfg": "си эф джи",
        "md": "эм ди", "html": "эйч ти эм эл", "htm": "эйч ти эм", "css": "си эс эс", "exe": "экзе", "bat": "бат", "cmd": "си эм ди",
        "ps1": "пи эс один", "sh": "эс эйч", "msi": "эм эс ай", "dll": "ди эл эл", "zip": "зип", "rar": "рар", "7z": "семь зи",
        "tar": "тар", "gz": "джи зи", "png": "пи эн джи", "jpg": "джей пег", "jpeg": "джей пег", "gif": "гиф", "svg": "эс ви джи",
        "webp": "веб пи", "bmp": "би эм пи", "mp3": "эм пэ три", "mp4": "эм пэ четыре", "wav": "вав", "ogg": "огг", "mkv": "эм ка ви",
        "avi": "ави", "mov": "мов", "log": "лог", "db": "ди би", "sqlite": "эс кью эл лайт", "sql": "эс кью эл", "cpp": "си пи пи",
        "java": "джава", "go": "гоу", "php": "пи эйч пи", "pt": "пи ти", "gguf": "джи джи ю эф", "env": "энв", "rtf": "ар тэ эф"}
TLDS = "com|ru|org|net|io|dev|by|ai|info|me|app|gov|edu|ua|kz|de|uk|рф|tv|co|pro|xyz|tech|cloud|site|online"
PAIRS = [("tion", "шн"), ("sch", "ш"), ("sh", "ш"), ("ch", "ч"), ("th", "т"), ("ph", "ф"), ("kh", "х"), ("zh", "ж"), ("ts", "ц"),
         ("oo", "у"), ("ee", "и"), ("ea", "и"), ("ck", "к"), ("qu", "кв"), ("ya", "я"), ("yu", "ю"), ("yo", "ё"), ("ou", "ау")]
SINGLE = dict(zip("abcdefghijklmnopqrstuvwxyz", "а б к д е ф г х и дж к л м н о п к р с т у в в кс й з".split()))


def latin(word: str) -> str:
    low = word.lower()
    if low in WORDS:
        return WORDS[low]
    parts = re.findall(r"[A-Z]+(?![a-z])|[A-Z]?[a-z]+", word)
    if len(parts) > 1 and not word.isupper() and "".join(parts) == word:
        # camelCase и PascalCase читаются по словам.
        return " ".join(latin(p) for p in parts)
    if (word.isupper() and len(word) <= 4) or len(word) == 1 or not re.search(r"[aeiouy]", low):
        return " ".join(LETTERS[c] for c in low)
    low = re.sub(r"c(?=[eiy])", "s", low)
    for a, b in PAIRS:
        low = low.replace(a, b)
    return "".join(SINGLE.get(c, c) for c in low)


UNITS = [
    (r"%", ("процент", "процента", "процентов")),
    (r"°\s*[CСc]?", ("градус", "градуса", "градусов")),
    (r"₽|руб\.?(?![а-я])", ("рубль", "рубля", "рублей")),
    (r"\$", ("доллар", "доллара", "долларов")),
    (r"€", ("евро", "евро", "евро")),
    (r"(?:ГБ|Гб|GB)(?![а-яa-zA-Z])", ("гигабайт", "гигабайта", "гигабайт")),
    (r"(?:МБ|Мб|MB)(?![а-яa-zA-Z])", ("мегабайт", "мегабайта", "мегабайт")),
    (r"(?:КБ|Кб|KB)(?![а-яa-zA-Z])", ("килобайт", "килобайта", "килобайт")),
    (r"км/ч", ("километр в час", "километра в час", "километров в час")),
    (r"км(?![а-я])", ("километр", "километра", "километров")),
    (r"кг(?![а-я])", ("килограмм", "килограмма", "килограммов")),
    (r"(?:ТБ|Тб|TB)(?![а-яa-zA-Z])", ("терабайт", "терабайта", "терабайт")),
    (r"(?:мс|ms)(?![а-яa-zA-Z])", ("миллисекунда", "миллисекунды", "миллисекунд")),
    (r"(?:сек|sec)\.?(?![а-яa-zA-Z])", ("секунда", "секунды", "секунд")),
    (r"мин\.?(?![а-я])", ("минута", "минуты", "минут")),
    (r"(?:ГГц|GHz)(?![а-яa-zA-Z])", ("гигагерц", "гигагерца", "гигагерц")),
    (r"(?:МГц|MHz)(?![а-яa-zA-Z])", ("мегагерц", "мегагерца", "мегагерц")),
    (r"(?:Гц|Hz)(?![а-яa-zA-Z])", ("герц", "герца", "герц")),
    (r"мм(?![а-я])", ("миллиметр", "миллиметра", "миллиметров")),
    (r"см(?![а-я])", ("сантиметр", "сантиметра", "сантиметров")),
    (r"мл(?![а-я])", ("миллилитр", "миллилитра", "миллилитров")),
    (r"Вт(?![а-я])", ("ватт", "ватта", "ватт")),
    (r"тыс\.?(?![а-я])", ("тысяча", "тысячи", "тысяч")),
    (r"млн\.?(?![а-я])", ("миллион", "миллиона", "миллионов")),
    (r"млрд\.?(?![а-я])", ("миллиард", "миллиарда", "миллиардов")),
]
FEMALE_UNITS = {"минута", "секунда", "миллисекунда", "тысяча"}


def _decimal(whole: str, frac: str) -> str:
    return f"{digits(whole)} и {digits(frac)}"


def _counted(raw: str, forms) -> str:
    words = digits(raw)
    if forms[0] in FEMALE_UNITS and len(raw) <= 12:
        words = re.sub(r"\bодин$", "одна", re.sub(r"\bдва$", "две", words))
    return f"{words} {plural(int(raw[-3:]), forms)}"


MONTHS = "января февраля марта апреля мая июня июля августа сентября октября ноября декабря".split()
ORD_GEN = ("_ первого второго третьего четвёртого пятого шестого седьмого восьмого девятого десятого одиннадцатого "
           "двенадцатого тринадцатого четырнадцатого пятнадцатого шестнадцатого семнадцатого восемнадцатого девятнадцатого").split()
ORD_GEN_TENS = {20: "двадцатого", 30: "тридцатого", 40: "сорокового", 50: "пятидесятого", 60: "шестидесятого",
                70: "семидесятого", 80: "восьмидесятого", 90: "девяностого"}
ORD_GEN_HUNDREDS = "_ сотого двухсотого трёхсотого четырёхсотого пятисотого шестисотого семисотого восьмисотого девятисотого".split()


def ordinal_gen(n: int, ending: str = "ого") -> str:
    """Порядковое числительное: «двадцать третьего», с ending='ом' — «двадцать третьем»."""
    def tail(word: str) -> str:
        if ending == "ого":
            return word
        if word == "третьего":
            return {"ом": "третьем", "ый": "третий", "ое": "третье"}[ending]
        stem = word[:-3]
        if ending == "ый":
            return stem + ("ой" if stem in ("втор", "шест", "седьм", "восьм", "сороков") else "ый")
        return stem + ending

    if n <= 0 or n >= 10000:
        return number(n)
    if n % 1000 == 0:
        return tail({1: "тысячного", 2: "двухтысячного", 3: "трёхтысячного"}.get(n // 1000, "тысячного")) if n < 4000 else number(n)
    low = n % 100
    if low == 0:
        head, word = n - n % 1000, ORD_GEN_HUNDREDS[n % 1000 // 100]
    elif low < 20:
        head, word = n - low, ORD_GEN[low]
    elif low % 10 == 0:
        head, word = n - low, ORD_GEN_TENS[low]
    else:
        head, word = n - low % 10, ORD_GEN[low % 10]
    prefix = number(head).replace("одна тысяча", "тысяча") + " " if head else ""
    return prefix + tail(word)


def _date(day: str, month: str, year: str | None) -> str | None:
    d, m = int(day), int(month)
    if not (1 <= d <= 31 and 1 <= m <= 12):
        return None
    out = f"{ordinal_gen(d)} {MONTHS[m - 1]}"
    if year:
        out += f" {ordinal_gen(int(year))} года"
    return out


def _date_sub(m: re.Match) -> str:
    return _date(m[1], m[2], m[3]) or m[0]


ABBREVIATIONS = [
    (r"(?<![а-яё])т\.\s?е\.", "то есть"),
    (r"(?<![а-яё])т\.\s?к\.", "так как"),
    (r"(?<![а-яё])т\.\s?н\.", "так называемый"),
    (r"(?<![а-яё])в\s+т\.\s?ч\.", "в том числе"),
    (r"(?<![а-яё])и\s+т\.\s?д\.", "и так далее."),
    (r"(?<![а-яё])и\s+т\.\s?п\.", "и тому подобное."),
    (r"(?<![а-яё])и\s+др\.", "и другие."),
    (r"(?<![а-яё])и\s+пр\.", "и прочее."),
    (r"(?<![а-яё])напр\.", "например,"),
    (r"(?<![а-яё])см\.(?=\s)", "смотри"),
    (r"(?<![а-яё])стр\.(?=\s*\d)", "страница"),
    (r"(?<![а-яё])рис\.(?=\s*\d)", "рисунок"),
    (r"(?<![а-яё])ул\.(?=\s)", "улица"),
    (r"(?<![а-яё])г\.(?=\s*[А-ЯЁ])", "город"),
    (r"\be\.g\.", "например,"),
    (r"\bi\.e\.", "то есть"),
    (r"\betc\.", "и так далее."),
]


def _expand_abbr(text: str) -> str:
    for pattern, repl in ABBREVIATIONS:
        if repl.endswith("."):
            # Точка сокращения остаётся только в конце предложения.
            text = re.sub(pattern + r"(?=\s*[a-zа-яё,;:)!?.]|\s*$)", lambda m, r=repl: r if m.end() == len(m.string.rstrip()) else r[:-1], text, flags=re.I)
        text = re.sub(pattern, repl, text, flags=re.I if "[А-ЯЁ]" not in pattern else 0)
    return text


# ---------- Ссылки, пути, имена файлов ----------

_TAIL = ".,;:!?)]}»\"'…"


def _split_tail(raw: str) -> tuple[str, str]:
    body = raw.rstrip(_TAIL)
    return body, raw[len(body):]


def _name_words(name: str) -> str:
    """Имя файла или папки без хешей и служебных знаков."""
    name = re.sub(r"(?i)\b[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}\b", " ", name)
    parts = [p for p in re.split(r"[\s_.\-+%]+", name) if p]
    parts = [p for p in parts if not (len(p) >= 8 and re.fullmatch(r"(?i)[0-9a-f]+", p) and re.search(r"\d", p))]
    parts = [p for p in parts if not (p.isdigit() and len(p) > 6)]
    return " ".join(parts[:4])


def _file_words(name: str) -> str:
    stem, dot, ext = name.rpartition(".")
    if dot and ext.lower() in EXTS:
        words = _name_words(stem)
        return f"{words} точка {EXTS[ext.lower()]}" if words else f"файл {EXTS[ext.lower()]}"
    return _name_words(name)


def _site_words(host: str) -> str:
    host = host.rsplit("@", 1)[-1]
    host = re.sub(r":\d+$", "", host).lower()
    host = re.sub(r"^(?:www|m|ru|en)\.(?=[^.]+\.)", "", host)
    if host == "localhost" or re.fullmatch(r"[\d.]+", host):
        return "локальный адрес" if host.startswith(("localhost", "127.", "192.168.", "10.")) else "ай пи адрес"
    labels = [x for x in host.split(".") if x]
    if len(labels) > 2:
        labels = labels[-2:]
    return " точка ".join(_name_words(x) or x for x in labels)


def _url_sub(m: re.Match) -> str:
    body, tail = _split_tail(m[0])
    if body.lower().startswith("file:"):
        return _path_words(body[5:]) + tail
    host = re.sub(r"(?i)^[a-z]+://", "", body)
    host = re.split(r"[/?#]", host, 1)[0]
    return _site_words(host) + tail


def _path_words(path: str) -> str:
    path = path.replace("%20", " ")
    parts = [p for p in re.split(r"[\\/]+", path) if p and p not in (".", "..", "~")]
    drive = parts[0][0] if parts and re.fullmatch(r"[A-Za-z]:", parts[0]) else ""
    if drive:
        parts = parts[1:]
    if not parts:
        return f"диск {drive.upper()}" if drive else ""
    last = parts[-1]
    if last in ("*", "*.*"):
        last = parts[-2] if len(parts) > 1 else ""
    return _file_words(last) or "файл"


def _path_sub(m: re.Match) -> str:
    body, tail = _split_tail(m[0])
    return _path_words(body) + tail


_EXT = "|".join(sorted(EXTS, key=len, reverse=True))
_SEG = r"[^\s\\/\"'«»<>|,;()]+"


def _paths(text: str) -> str:
    text = re.sub(r"(?i)\b(?:https?|ftp|file)://[^\s<>«»\"]+", _url_sub, text)
    text = re.sub(r"(?i)\bwww\.[^\s<>«»\"]+", _url_sub, text)
    text = re.sub(r"\b([\w.+-]+)@([\w-]+(?:\.[\w-]+)+)\b", lambda m: f"{_name_words(m[1])} собака {_site_words(m[2])}", text)
    # Пути с пробелами в именах папок: C:\Program Files\App\app.exe
    seg = r"[\w.\-$]+(?: [\w.\-$]+){0,3}(?: \(x86\))?"
    text = re.sub(rf"(?<!\w)[A-Za-z]:\\(?:{seg}\\)+[^\s\\/\"<>|,;()]*", _path_sub, text)
    text = re.sub(r"(?<!\w)[A-Za-z]:[\\/][^\s\"'«»<>|,;()]*", _path_sub, text)
    text = re.sub(r"(?<!\w)%\w+%[\\/][^\s\"'«»<>|,;()]*", _path_sub, text)
    text = re.sub(rf"\\\\{_SEG}(?:\\{_SEG})+", _path_sub, text)
    text = re.sub(rf"(?<![\w/])(?:~|\.{{1,2}})?[\\/]{_SEG}(?:[\\/]{_SEG})+[\\/]?", _path_sub, text)
    text = re.sub(rf"(?<![\w/])(?:~|\.{{1,2}})[\\/]{_SEG}", _path_sub, text)
    # Относительный путь: gui\scripts\speech_text.py или src/app/main.py
    text = re.sub(rf"(?<![\w/\\])[\w.\-]+(?:[\\/][\w.\-]+)+\.(?i:{_EXT})\b", _path_sub, text)
    text = re.sub(r"(?<![\w/\\])[A-Za-z_][\w.\-]*\\[\w.\-]+(?:\\[\w.\-]+)*", _path_sub, text)
    text = re.sub(r"(?<![\w/\\])[a-z_][\w\-]*(?:/[a-z_][\w\-]*){2,}/?", _path_sub, text)
    text = re.sub(rf"(?<![\w.\-])[\w\-]+(?:\.[\w\-]+)*\.(?i:{_EXT})\b(?!\.\w)", lambda m: _file_words(m[0]), text)
    text = re.sub(rf"(?<![\w.@\-])(?:[a-z0-9\-]+\.)+(?:{TLDS})\b(?:/[^\s<>«»\"]*)?", _url_sub, text)
    return text


def _prepare(text: str) -> str:
    text = _paths(text)
    text = re.sub(r"\b(\d{4})-(\d{2})-(\d{2})(?:[T ](\d{2}:\d{2})(?::\d{2}(?:\.\d+)?)?Z?)?\b",
                  lambda m: ((_date(m[3], m[2], m[1]) or m[0]) + (f", {m[4]}" if m[4] and _date(m[3], m[2], m[1]) else "")), text)
    text = re.sub(r"\b(\d{1,2})\.(\d{2})\.((?:19|20)\d{2})(?:\s*г(?:\.|ода\b))?", _date_sub, text)
    text = re.sub(rf"\b(\d{{1,2}})\s+({'|'.join(MONTHS)})\b",
                  lambda m: f"{ordinal_gen(int(m[1]))} {m[2]}" if 1 <= int(m[1]) <= 31 else m[0], text)
    text = re.sub(r"\b((?:1[1-9]|20)\d{2})\s*(?:года\b|г\.)", lambda m: f"{ordinal_gen(int(m[1]))} года" + ("." if m[0].endswith(".") and not m.string[m.end():].strip() else ""), text)
    text = re.sub(r"\b((?:1[1-9]|20)\d{2})\s+году\b", lambda m: f"{ordinal_gen(int(m[1]), 'ом')} году", text)
    text = re.sub(r"\b((?:1[1-9]|20)\d{2})\s+год\b", lambda m: f"{ordinal_gen(int(m[1]), 'ый')} год", text)
    text = _expand_abbr(text)
    text = re.sub(r"(?i)\be-mail\b", "имейл", text)
    text = re.sub(r"(?<!\w)C\+\+", "си плюс плюс", text)
    text = re.sub(r"(?<!\w)C#", "си шарп", text)
    text = re.sub(r"(?<!\w)\.NET\b", "дот нет", text)
    text = re.sub(r"(?i)\b(и|или)/(или|и)\b", r"\1 \2", text)
    text = re.sub(r"\b24/7\b", "круглосуточно", text)
    text = re.sub(r"(?<=\d)\s*[x×х]\s*(?=\d)", " на ", text)
    text = re.sub(r"\s*(?:->|=>|→|⟶|➔|➜)\s*", " — ", text)
    text = re.sub(r"\s*(?:>=|≥)\s*", " не меньше ", text)
    text = re.sub(r"\s*(?:<=|≤)\s*", " не больше ", text)
    text = re.sub(r"(?<=\s)>\s*(?=[\d−-])", "больше ", text)
    text = re.sub(r"(?<=\s)<\s*(?=[\d−-])", "меньше ", text)
    text = re.sub(r"\s*(?:!=|≠)\s*", " не равно ", text)
    text = re.sub(r"[~≈]\s*(?=\d)", "примерно ", text)
    text = re.sub(r"±\s*", "плюс-минус ", text)
    text = re.sub(r"€\s*(\d+(?:[.,]\d+)?)", r"\1€", text)
    text = re.sub(r"(\d)\s*(?:USD|долл\.)", r"\1$", text)
    text = re.sub(r"(\d)\s*EUR\b", r"\1€", text)
    text = re.sub(r"(\d)\s*(?:RUB|BYN)\b", r"\1₽", text)
    text = re.sub(r"(\d)\s*р\.(?=\s|$)", r"\1₽", text)
    text = re.sub(r"(?<=\d)\s*ч\.(?=\s|$)", " ч", text)
    text = re.sub(r"\b(\d+)\s*ч\b(?!\.)", lambda m: _counted(m[1], ("час", "часа", "часов")), text)
    text = re.sub(r"\b(\d+)\s+с\.(?=\s|$)", lambda m: _counted(m[1], ("секунда", "секунды", "секунд")), text)
    # Вставка в скобках звучит как вводная.
    text = re.sub(r"\s*[(\[]([^()\[\]]{1,120})[)\]]", lambda m: f", {m[1].strip()}," if m[1].strip() else " ", text)
    return text


def _tidy(text: str) -> str:
    text = re.sub(r"\.{3,}|…+", "…", text)
    text = re.sub(r"\.{2}", ".", text)
    text = re.sub(r"[!.]*\?[?!.…]*", "?", text)
    text = re.sub(r"![!.…]*", "!", text)
    text = re.sub(r"(?<!\S)-{1,3}(?!\S)|-{2,}|—+", "—", text)
    text = text.replace("—", " — ")
    text = re.sub(r"(?<![а-яА-ЯёЁ])-|-(?![а-яА-ЯёЁ])", " ", text)
    text = re.sub(r"\s+([.,!?:;…])", r"\1", text)
    text = re.sub(r"[,;:]+(?:\s*[,;:])+", ",", text)
    text = re.sub(r"[,;:]+\s*([.!?…])", r"\1", text)
    text = re.sub(r"([.!?…])\s*[,;:]+", r"\1", text)
    text = re.sub(r"[,:;]\s*—|—\s*[,:;]", " —", text)
    text = re.sub(r"—\s*([.!?…])", r"\1", text)
    text = re.sub(r"([.!?])\s*—\s*", r"\1 ", text)
    text = re.sub(r"(?:—\s*){2,}", "— ", text)
    text = re.sub(r"([.,!?:;])(?=[а-яА-ЯёЁ])", r"\1 ", text)
    text = " ".join(text.split())
    return text.lstrip(".,!?:;—… ").rstrip(" —")


def normalize(text: str) -> str:
    text = _prepare(text)
    text = re.sub(r"(?<=\d)[ \u00a0\u202f](?=\d{3}(?!\d))", "", text)
    text = re.sub(r"\$\s*(\d+(?:[.,]\d+)?)", r"\1$", text)
    text = re.sub(r"(?<![\w.])[-−](?=\d)", "минус ", text)
    for pattern, forms in UNITS:
        text = re.sub(rf"(\d+)[.,](\d+)\s*(?:{pattern})", lambda m: f"{_decimal(m[1], m[2])} {forms[1]}", text)
        text = re.sub(rf"(\d+)\s*(?:{pattern})", lambda m: _counted(m[1], forms) + ("." if m[0].endswith(".") and not m.string[m.end():].strip() else ""), text)
    text = re.sub(r"\b(\d{1,2}):(\d{2})\b", lambda m: f"{number(int(m[1]))} {digits(m[2]) if m[2] != '00' else 'ноль ноль'}", text)
    text = re.sub(r"(\d+)\.(\d+)\.(\d+)", lambda m: " точка ".join(digits(g) for g in m.groups()), text)
    text = re.sub(r"(\d+)[.,](\d+)", lambda m: _decimal(m[1], m[2]), text)
    text = re.sub(r"(?<![\d\-])(\d+)\s*[-–—]\s*(\d+)(?![\d\-])", r"\1–\2", text)
    text = re.sub(r"(\d+)-?(?:ый|ий|ой|ая|ое|ые|го|му|ом|ых|ми|й|я|е|м|х|ю)(?![а-я])", r"\1", text)
    text = re.sub(r"\d+", lambda m: f" {digits(m[0])} ", text)
    text = text.replace("–", " — ")
    text = re.sub(r"(?i)wi-fi", "вайфай", text)
    text = re.sub(r"[A-Za-z]+", lambda m: latin(m[0]), text)
    for a, b in (("+", " плюс "), ("=", " равно "), ("%", " процентов "), ("№", " номер "), ("&", " и "), ("/", " "), ("\\", " "), ("_", " ")):
        text = text.replace(a, b)
    text = re.sub(r"[^а-яА-ЯёЁ\s.,!?:;\-—…]", " ", text)
    return _tidy(text)


def speakable(text: str) -> bool:
    return bool(re.search(r"[а-яА-ЯёЁ]", text))


# ---------- Интонация ----------

WH_FORMS = set(
    "кто кого кому кем ком что чего чему чем че чо где куда откуда когда почему зачем как почем отчего насколько "
    "сколько скольких скольким сколькими какой какая какое какие какого каких какому каким какими каком какую "
    "чей чья чье чьи чьего чьей чьих чьему чьим чьими чьем чью который которая которое которые которого которой "
    "которых которому которым которыми котором которую каков какова каково каковы".split())
LEADING_FILLERS = set("а ну и так вот слышь слушай скажите скажи пожалуйста вобще вообще типа короче".split())
TAG_RE = re.compile(r"[,\s]+(?:правда|верно|да|не так ли|не правда ли|разве не так|ведь так|ведь|а)\s*\?$")
# После этих слов придаточное с «что», «как», «где» не делает вопрос специальным.
KNOWS = re.compile(r"^(?:хоч|хот|зна|помн|дума|счита|уверен|верн|правда|правильн|кажется|вид|слыш|понял|понима|мож|нужн|надо|стоит|есть|интерес|провер|уточн|посмотр|узна|сказ|показ|объясн|рассказ|выясн|определ|реш)")

STOP_WORDS = set(
    "я ты он она оно мы вы они меня тебя его ее нас вас их мне тебе ему ей нам вам им мной тобой нами вами ними "
    "мой моя мое мои мою моего моей твой твоя твое твои твою твоего твоей ваш ваша ваше ваши вашу вашего вашей вашем "
    "наш наша наше наши свой своя свое свои свою своего своей себя себе этот эта это эти эту этого этой этом этих этим "
    "тот та то те ту того той том тех тем такой такая такое такие такую весь вся все всех всем всю всего "
    "в во на с со к ко у о об обо от до из за по под над при про для без через между перед после около "
    "и а но или либо да нет не ни же ли бы б то что чтобы как если когда где тоже также еще уже только лишь даже "
    "вот тут там здесь ну ведь разве неужели пожалуйста может быть был была было были будет будут есть "
    "сейчас теперь тогда потом просто очень можно нужно надо".split())
# Глаголы и слова, на которые в общем вопросе обычно падает центр интонации.
ASK_VERBS = set(
    "хочешь хотите хотел хотела хотели можешь можете могу можем знаешь знаете помнишь помните уверен уверена уверены "
    "готов готова готовы согласен согласна согласны нужно нужен нужна нужны надо стоит можно есть будем будешь будете "
    "получилось удалось сработало работает помогло нравится нравятся подходит подходят устраивает интересно понятно ясно "
    "правильно верно правда любишь любите видишь видите слышишь слышите понимаешь понимаете думаешь думаете считаешь считаете "
    "желаешь желаете требуется планируешь планируете собираешься собираетесь успел успела успели".split())
WEAK_ASK = set("можно нужно надо стоит есть будем будешь будете могу можем".split())
EMPH_STRONG = set("никогда обязательно нельзя именно только сразу точно абсолютно полностью категорически действительно "
                  "непременно исключительно срочно запрещено критично опасно важно главное единственный единственная единственное".split())
EMPH_SOFT = set("очень всегда особенно наконец отлично прекрасно замечательно здорово великолепно потрясающе невероятно "
                "огромный огромное огромная лучший лучшая лучшее впервые совсем гораздо намного идеально превосходно "
                "потрясающий удивительно конечно".split())
EXCLAIM = re.compile(r"^(?:отлично|здорово|ура|супер|класс|прекрасно|замечательно|великолепно|поздравляю|вау|ого|браво|получилось|сработало|наконец-то|круто|потрясающе)\b")

# intensity у этой модели работает только в пределах 1–3.
STYLES = {
    "calm":   {"intensity": 2, "rate": -3, "pitch": 0, "swing": 0, "pause": 1.15, "lexicon": set(), "exclaim": False},
    "normal": {"intensity": 3, "rate": 0, "pitch": 0, "swing": 1, "pause": 1.0, "lexicon": EMPH_STRONG, "exclaim": False},
    "lively": {"intensity": 3, "rate": 2, "pitch": 1, "swing": 2, "pause": 0.95, "lexicon": EMPH_STRONG | EMPH_SOFT, "exclaim": True},
    "vivid":  {"intensity": 3, "rate": 4, "pitch": 2, "swing": 3, "pause": 0.9, "lexicon": EMPH_STRONG | EMPH_SOFT, "exclaim": True},
}
# Пауза после фразы в миллисекундах. Держим её короче окна защиты от эха (~700 мс).
PAUSES = {"sentence": 300, "question": 380, "exclaim": 340, "item": 260, "row": 300, "heading": 340,
          "lead": 260, "cut": 120, "last": 150}
PARAGRAPH_GAP = 260
SWINGS = (0, 1, 0, -1, 1, -1)


def _key(word: str) -> str:
    return re.sub(r"[^а-я\-]", "", word.lower().replace("ё", "е")).strip("-")


def _words(sentence: str) -> list[str]:
    return re.findall(r"[а-я]+", sentence.lower().replace("ё", "е"))


def classify(sentence: str) -> str:
    s = sentence.strip()
    low = s.lower().replace("ё", "е")
    if low.endswith("?"):
        if TAG_RE.search(low):
            return "tag_q"
        head = low.split(",")[0]
        content = [w for w in _words(low)[:8] if w not in LEADING_FILLERS][:4]
        if any(w in WH_FORMS for w in content):
            first = _words(head)
            subordinate = "," in low and not any(w in WH_FORMS for w in first) and any(KNOWS.match(w) for w in first)
            if not subordinate:
                return "wh_q"
        # Вопрос, где вопросительное слово стоит позже: «Встречу переносим на когда?»
        tail = _words(low)
        if tail and tail[-1] in {"когда", "где", "куда", "зачем", "почему", "сколько", "кто", "кого", "кому", "что"} and "," not in low:
            return "wh_q"
        if re.search(r"\bили\b", low):
            return "alternative_q"
        return "general_q"
    return "exclam" if s.endswith("!") else "st"


def _markable(tokens: list[str], i: int) -> bool:
    core = tokens[i].strip(".,!?:;…")
    if not re.fullmatch(r"[а-яА-ЯёЁ]{2,}", core) or not re.search(r"[аеиоуыэюяё]", core.lower()):
        return False
    # Модель отмечает первое такое же слово во фразе.
    return all(_key(t) != _key(core) for t in tokens[:i])


def _wrap(tokens: list[str], i: int, stars: str) -> str:
    out = list(tokens)
    out[i] = re.sub(r"[а-яА-ЯёЁ]+", lambda m: f"{stars}{m[0]}{stars}", out[i], count=1)
    return " ".join(out)


def _hint_index(tokens: list[str], hint: str, limit: int | None = None) -> int | None:
    wanted = [w for w in (_key(t) for t in hint.split()) if w]
    if not wanted:
        return None
    keys = [_key(t) for t in tokens]
    for i in range(len(keys) - len(wanted) + 1):
        if keys[i:i + len(wanted)] == wanted:
            span = [j for j in range(i, i + len(wanted)) if (limit is None or j < limit) and _markable(tokens, j)]
            content = [j for j in span if keys[j] not in STOP_WORDS] or span
            if content:
                return max(content, key=lambda j: len(keys[j]))
            return None
    return None


def _infinitive(w: str) -> bool:
    return len(w) > 3 and bool(re.search(r"(?:[аеиоуыя]ть|ти|чь)(?:ся)?$", w)) and w not in {"почти", "пути", "сети", "части", "памяти", "новости", "области", "скорости", "пяти", "шести", "девяти", "десяти", "опять", "мать", "путь", "суть", "ночь", "речь", "дочь", "помощь", "вещь", "треть", "четверть", "власть", "часть", "гость", "смерть", "нефть", "печать", "кровать", "нить", "знать"} and not w.endswith(("ость", "есть"))


def _past_or_present(w: str) -> bool:
    if len(w) < 4:
        return False
    return bool(re.search(r"(?:ешь|ишь|ете|ите|ался|ился|алась|илась|алось|илось|ались|ились|[аеиуыя]л|[аеиуыя]ла|[аеиуыя]ли|[аеиуыя]ло)$", w)) and w not in {
        "стол", "канал", "сигнал", "журнал", "файл", "материал", "интервал", "портал", "терминал", "финал", "оригинал", "потенциал",
        "правило", "правила", "числа", "число", "дело", "дела", "начало", "начала", "мало", "около", "сначала", "немало", "детали",
        "модели", "недели", "цели", "панели", "школа", "школе", "сила", "силы", "пол", "угол", "отдел", "предел", "раздел", "пробел",
        "вместе", "сайте", "свете", "ответе", "совете", "билете", "пакете", "интернете", "бюджете",
        "кредите", "лимите", "визите", "защите", "анкете", "газете", "ракете", "планете", "кабинете", "комитете",
        "факультете", "университете", "приоритете", "макете", "секрете", "запрете", "предмете", "рассвете", "цвете", "лете"}


def question_focus(tokens: list[str], hint: str = "") -> int | None:
    """Интонационный центр общего вопроса."""
    keys = [_key(t) for t in tokens]
    # Центр ищем в главной части, до придаточного.
    limit = len(tokens)
    for i, t in enumerate(tokens[:-1]):
        if t.endswith((",", ":")) or tokens[i + 1] == "—":
            nxt = keys[i + 1] if tokens[i + 1] != "—" else (keys[i + 2] if i + 2 < len(keys) else "")
            if nxt in WH_FORMS | {"чтобы", "если", "потому", "который", "чтоб", "пока", "хотя"} and any(k and k not in STOP_WORDS - WEAK_ASK for k in keys[:i + 1]):
                limit = i + 1
                break
    found = _hint_index(tokens, hint, limit) if hint else None
    if found is not None:
        return found
    ok = [i for i in range(limit) if _markable(tokens, i)]
    if not ok:
        return None
    for i in ok:
        if i + 1 < limit and keys[i + 1] == "ли":
            return i
    content = [i for i in ok if keys[i] not in STOP_WORDS]
    strong = [i for i in ok if keys[i] in ASK_VERBS and keys[i] not in WEAK_ASK]
    if strong:
        return strong[0]
    weak = [i for i in ok if keys[i] in WEAK_ASK]
    if weak:
        i = weak[0]
        # «Нужно ли», «Есть обновления?» — центр на самом слове; «Можно открыть файл?» — на действии.
        if keys[i] in {"можно", "нужно", "надо", "стоит", "будем", "будешь", "будете", "могу", "можем"}:
            action = next((j for j in content if j > i and _infinitive(keys[j])), None)
            if action is not None and keys[i] in {"будем", "будешь", "будете"}:
                return action
        return i
    verbs = [i for i in content if _infinitive(keys[i]) or _past_or_present(keys[i])]
    if verbs:
        return verbs[0]
    if content:
        return content[-1]
    return ok[-1]


def emphasis_focus(tokens: list[str], hint: str, lexicon: set, kind: str) -> int | None:
    if hint:
        found = _hint_index(tokens, hint)
        if found is not None:
            return found
    if not lexicon:
        return None
    keys = [_key(t) for t in tokens]
    for i, k in enumerate(keys):
        if k in lexicon and _markable(tokens, i):
            if i > 0 and keys[i - 1] in {"не", "ни"}:
                continue
            return i
    if kind == "exclam" and lexicon is not EMPH_STRONG:
        content = [i for i, k in enumerate(keys) if k not in STOP_WORDS and len(k) > 3 and _markable(tokens, i)]
        if content and len(tokens) <= 8:
            return content[0] if len(content) == 1 else max(content, key=lambda j: len(keys[j]))
    return None


def split_sentences(text: str) -> list[str]:
    parts: list[str] = []
    for part in re.split(r"(?<=[.!?])\s+", text.strip()):
        if not part:
            continue
        if parts and not speakable(part):
            parts[-1] += part
        elif parts and not speakable(parts[-1]):
            parts[-1] = part
        else:
            parts.append(part)
    return parts


def _close(sentence: str, kind: str) -> str:
    """Завершает фразу знаком, подходящим её роли."""
    if sentence[-1] in ".!?…":
        return sentence
    if kind == "cut":
        return sentence
    body = sentence.rstrip(",;: ")
    if kind == "lead":
        return body + ":"
    return body + "."


def _int(value, default: int, low: int, high: int) -> int:
    try:
        return max(low, min(high, int(value)))
    except (TypeError, ValueError):
        return default


def plan(text: str, style: dict | None = None, fix=None) -> dict:
    """Разметка одной фразы ответа.

    `text` — уже нормализованный текст. `style` приходит из окна: emotion, rate (-5..5), kind
    (text, item, row, heading, lead, cut), gap (перед фразой новый абзац), hint (выделенное слово),
    emph и excl (можно ли в этой фразе эмфазу и восклицание), index (номер фразы), last.
    `fix` приводит слова к написанию модели (например, возвращает «ё»).
    """
    style = style or {}
    cfg = STYLES.get(str(style.get("emotion") or "normal"), STYLES["normal"])
    kind = str(style.get("kind") or "text")
    index = _int(style.get("index"), 0, 0, 10**6)
    user_rate = _int(style.get("rate"), 0, -5, 5)
    allow_emph = bool(style.get("emph", True)) and kind in ("text", "lead", "item")
    allow_excl = bool(style.get("excl", True))
    hint = normalize(str(style.get("hint") or "")) if style.get("hint") else ""

    if kind == "row":
        # Двоеточия и точки с запятой в каждой ячейке дробят строку таблицы.
        text = re.sub(r":\s+", " ", text).replace(";", ",")
    sentences = split_sentences(text)
    if not sentences:
        raise ValueError("нечего размечать")
    sentences[-1] = _close(sentences[-1], kind)
    if fix:
        fixed = [fix(s) for s in sentences]
        if all(len(a.split()) == len(b.split()) for a, b in zip(sentences, fixed)):
            sentences = fixed
            hint = fix(hint) if hint else hint

    base_rate = 100 + user_rate * 8 + cfg["rate"]
    swing = SWINGS[index % len(SWINGS)]
    segments, types = [], []
    marks = {"focus": 0, "emph": 0, "excl": 0}
    last_type = "st"
    for n, sentence in enumerate(sentences):
        stype = classify(sentence)
        low = sentence.lower()
        if stype == "exclam":
            if allow_excl and not marks["excl"]:
                marks["excl"] += 1
            else:
                sentence, stype = sentence[:-1] + ".", "st"
        elif (stype == "st" and cfg["exclaim"] and allow_excl and not marks["excl"] and kind == "text"
              and sentence.endswith(".") and len(sentence.split()) <= 6 and EXCLAIM.match(low)):
            sentence, stype = sentence[:-1] + "!", "exclam"
            marks["excl"] += 1
        tokens = sentence.split()
        marked = sentence
        if stype == "general_q":
            i = question_focus(tokens, hint)
            if i is not None:
                marked = _wrap(tokens, i, "*")
                marks["focus"] += 1
        elif stype in ("st", "exclam") and allow_emph and not marks["emph"]:
            lexicon = cfg["lexicon"] if kind == "text" else set()
            i = emphasis_focus(tokens, hint, lexicon, stype)
            if i is not None:
                marked = _wrap(tokens, i, "**")
                marks["emph"] += 1
        rate, pitch = base_rate, cfg["pitch"]
        if kind == "heading":
            rate, pitch = rate - 4, pitch + 1
        elif kind in ("item", "row"):
            rate += 2
        elif stype == "exclam":
            rate, pitch = rate + 2, pitch + cfg["swing"]
        elif stype == "st":
            pitch += swing * cfg["swing"]
            if len(tokens) > 22:
                rate += 3
            elif len(tokens) <= 3:
                rate -= 2
        rate = max(55, min(150, rate))
        pitch = max(-6, min(8, pitch))
        body = marked
        if n == len(sentences) - 1 and kind == "text" and len(tokens) > 12 and "*" not in marked:
            # Короткая пауза после двоеточия или точки с запятой в длинной фразе.
            cut = next((j for j in range(2, len(tokens) - 4) if tokens[j].endswith((":", ";"))), None)
            if cut is not None:
                body = " ".join(tokens[:cut + 1]) + f'<break time="{int(220 * cfg["pause"])}ms"/> ' + " ".join(tokens[cut + 1:])
        pause = "" if n == len(sentences) - 1 else f'<break time="{int(260 * cfg["pause"])}ms"/>'
        segments.append(f'<prosody rate="{rate}%" pitch="{pitch:+d}%">{body}{pause}</prosody>')
        types.append(stype)
        last_type = stype

    ssml = "<speak>" + " ".join(segments) + "</speak>"
    check_markup(ssml)
    if style.get("last"):
        after = PAUSES["last"]
    elif kind in PAUSES:
        after = PAUSES[kind]
    elif last_type.endswith("_q"):
        after = PAUSES["question"]
    elif last_type == "exclam":
        after = PAUSES["exclaim"]
    else:
        after = PAUSES["sentence"]
    scale = cfg["pause"] * (100 / max(70, min(130, 100 + user_rate * 8)))
    return {
        "ssml": ssml,
        "types": "|".join(types),
        "intensity": cfg["intensity"],
        "before": int(min(300, PARAGRAPH_GAP * scale)) if style.get("gap") else 0,
        "after": int(min(420, after * scale)),
        "marks": marks,
    }


def check_markup(ssml: str) -> None:
    """Проверяет разметку до передачи в модель."""
    root = ET.fromstring(ssml)
    if root.tag != "speak":
        raise ValueError("нет тега speak")
    plain = re.sub(r"<[^>]+>", " ", ssml)
    rest = re.sub(r"(?<!\*)\*\*[а-яА-ЯёЁ]+\*\*(?!\*)", "", plain)
    rest = re.sub(r"(?<!\*)\*[а-яА-ЯёЁ]+\*(?!\*)", "", rest)
    if "*" in rest:
        raise ValueError("неверная разметка звёздочками")
