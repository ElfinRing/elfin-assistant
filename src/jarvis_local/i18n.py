"""Языковые пакеты: locales/<id>.json или locales/<id>/pack.json.

Исходный язык кода — русский. Пакет переводит готовые строки на границе вывода
и приводит команды пользователя к каноническим русским фразам.
Пока язык не выбран явно, всё остаётся на исходном языке.
"""

from __future__ import annotations

import json
import os
import re
import threading
from pathlib import Path

from .paths import CONFIG_DIR, ROOT

SOURCE = "ru"
SECTIONS = ("ui", "notifications", "core", "prompts", "setup")
ID_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9_-]{0,31}$")
CYR = re.compile(r"[А-Яа-яЁё]")
TOKEN = re.compile(r"\{\{|\}\}|\{(\d+)(?:\|([^{}]*))?\}")
MAX_PACK = 8 * 1024 * 1024
QUOTED = re.compile(r"(«[^»]*»|\"[^\"]*\"|“[^”]*”)")
SEPARATORS = ("\n", " · ", " — ", "; ", " | ")
SENTENCE = re.compile(r"(?<=[.!?…])( +)")
UNITS = {"день": "дней", "дня": "дней", "дней": "дней", "час": "часов", "часа": "часов", "часов": "часов",
         "минуту": "минут", "минуты": "минут", "минут": "минут", "секунду": "секунд", "секунды": "секунд", "секунд": "секунд"}
_SPAN = r"\d+ (?:" + "|".join(UNITS) + r")(?![а-я])"
SPAN_RE = re.compile(rf"(?<![\d\w]){_SPAN}(?: {_SPAN})*")


def locales_dir() -> Path:
    return Path(os.environ.get("JARVIS_LOCALES") or ROOT / "locales")


def settings_path() -> Path:
    return CONFIG_DIR / "language.json"


# ---------- шаблоны ----------

def _parse(text: str) -> list:
    """Строка -> список из кусков текста и (номер, формы числа)."""
    out, buf, pos = [], [], 0
    for m in TOKEN.finditer(text):
        buf.append(text[pos:m.start()])
        pos = m.end()
        tok = m.group(0)
        if tok in ("{{", "}}"):
            buf.append(tok[0])
            continue
        out.append("".join(buf))
        buf = []
        out.append((int(m.group(1)), m.group(2).split("|") if m.group(2) is not None else None))
    buf.append(text[pos:])
    out.append("".join(buf))
    return out


def _plain(text: str) -> str:
    return text.replace("{{", "{").replace("}}", "}")


def plural_form(value: str, forms: list[str]) -> str:
    m = re.search(r"\d+(?:[.,]\d+)?", value)
    if not m:
        return forms[-1]
    raw = m.group(0)
    if not raw.isdigit():
        return forms[1] if len(forms) > 1 else forms[0]
    n = int(raw)
    if len(forms) == 1:
        return forms[0]
    if len(forms) == 2:
        return forms[0] if n == 1 else forms[1]
    if n % 10 == 1 and n % 100 != 11:
        return forms[0]
    return forms[1] if 2 <= n % 10 <= 4 and not 12 <= n % 100 <= 14 else forms[2]


def _fill(parts: list, args: dict) -> str:
    out = []
    for p in parts:
        if isinstance(p, str):
            out.append(p)
        else:
            v = args.get(p[0], "")
            out.append(plural_form(v, p[1]) if p[1] else v)
    return "".join(out)


def _letters(s: str) -> int:
    return sum(1 for c in s if c.isalpha())


class _Template:
    def __init__(self, key: str, value: str):
        src = _parse(key)
        self.lits = [p for p in src if isinstance(p, str)]
        self.slots = [p[0] for p in src if not isinstance(p, str)]
        self.out = _parse(value)
        self.weight = sum(_letters(x) for x in self.lits)
        self.anchor = max(self.lits, key=len)
        self.multiline = any("\n" in x for x in self.lits)
        # Слишком общий шаблон («{0} в {1}») принимает только короткие значения без кириллицы.
        self.edge = not self.lits[0] or not self.lits[-1]
        self.weak = self.edge and self.weight < 4

    def match(self, text: str):
        if self.anchor not in text:
            return None
        first, last = self.lits[0], self.lits[-1]
        if not text.startswith(first) or not text.endswith(last) or len(text) < len(first) + len(last):
            return None
        pos, end = len(first), len(text) - len(last)
        args = {}
        for i, slot in enumerate(self.slots):
            if i == len(self.slots) - 1:
                stop = end
            else:
                lit = self.lits[i + 1]
                if not lit:
                    return None
                stop = text.find(lit, pos, end)
                if stop < 0:
                    return None
            val = text[pos:stop]
            if self.weak and (len(val) > 24 or CYR.search(val)):
                return None
            args[slot] = val
            pos = stop + (len(self.lits[i + 1]) if i < len(self.slots) - 1 else 0)
        return args


def _recase(src: str, out: str) -> str:
    if not src or not out:
        return out
    if len(src) > 1 and src.isupper():
        return out.upper()
    if src[0].isupper() and out[0].islower():
        return out[0].upper() + out[1:]
    return out


class Catalog:
    def __init__(self, table: dict[str, str]):
        self.exact: dict[str, str] = {}
        self.folded: dict[str, str] = {}
        self.templates: list[_Template] = []
        self.prefixes: list[tuple[str, str]] = []
        self.suffixes: list[tuple[str, str]] = []
        self.cache: dict[str, str] = {}
        self.units: dict[str, list] = {}
        for key, value in table.items():
            key, value = key.strip(), value.strip()
            if not key or not value:
                continue
            if key.startswith("{0} ") and key[4:] in UNITS.values():
                self.units[key[4:]] = _parse(value)
            t = _Template(key, value)
            if t.slots:
                if t.weight:
                    self.templates.append(t)
                continue
            k, v = _plain(key), _plain(value)
            self.exact[k] = v
            self.folded.setdefault(k.lower(), v)
            if k[-1] in ":—-=(«" and _letters(k) >= 3:
                self.prefixes.append((k, v))
            elif k[0] in ".:,;)»—·" and _letters(k) >= 3:
                self.suffixes.append((k, v))
        self.templates.sort(key=lambda t: -t.weight)
        self.prefixes.sort(key=lambda p: -len(p[0]))
        self.suffixes.sort(key=lambda p: -len(p[0]))

    def lookup(self, text: str) -> str | None:
        hit = self.exact.get(text)
        if hit is not None:
            return hit
        hit = self.folded.get(text.lower())
        return None if hit is None else _recase(text, hit)

    def tr(self, text: str) -> str:
        if not isinstance(text, str) or not text or not CYR.search(text):
            return text
        hit = self.cache.get(text)
        if hit is None:
            src = SPAN_RE.sub(self._span, text) if self.units and text.strip() not in self.exact else text
            hit = self._tr(src, 0)
            if len(self.cache) > 4000:
                self.cache.clear()
            self.cache[text] = hit
        return hit

    def _span(self, m) -> str:
        """Длительности «1 час 20 минут» переводятся до разбора шаблонов."""
        def one(x):
            n, unit = x.group(0).split()
            parts = self.units.get(UNITS[unit])
            return _fill(parts, {0: n}) if parts else x.group(0)
        return re.sub(_SPAN, one, m.group(0))

    def _tr(self, text: str, depth: int) -> str:
        core = text.strip()
        if not core or not CYR.search(core) or depth > 6:
            return text
        lead = text[: len(text) - len(text.lstrip())]
        tail = text[len(text.rstrip()):]
        return lead + self._core(core, depth) + tail

    def _template(self, t: _Template, args: dict, depth: int) -> str:
        return _fill(t.out, {k: self._tr(v, depth + 1) for k, v in args.items()})

    def _core(self, core: str, depth: int) -> str:
        hit = self.lookup(core)
        if hit is not None:
            return hit
        if len(core) < 6000:
            for t in self.templates:
                args = t.match(core)
                if args is None and t.lits[0][:1].islower() and core[0].isupper():
                    args = t.match(core[0].lower() + core[1:])
                    if args is not None:
                        done = self._template(t, args, depth)
                        if not any("\n" in v for v in args.values()) or t.multiline:
                            return done[:1].upper() + done[1:]
                        args = None
                if args is None:
                    continue
                if not t.multiline and any("\n" in v for v in args.values()):
                    continue
                done = self._template(t, args, depth)
                # Открытый шаблон мог захватить соседние предложения: тогда лучше перевести по частям.
                if t.edge and any(SENTENCE.search(v) and CYR.search(v) for v in args.values()):
                    split = self._split(core, depth)
                    if split is not None and len(CYR.findall(split)) < len(CYR.findall(done)):
                        return split
                return done
        if core.endswith("…"):
            hit = self.lookup(core[:-1])
            if hit is not None:
                return hit + "…"
        key, sep, value = core.partition(": ")
        if sep and "\n" not in core:
            hit = self.lookup(key)
            if hit is not None:
                return f"{hit}: {self._tr(value, depth + 1)}"
        if core[-1] in ".:" and core[:-1].strip():
            hit = self.lookup(core[:-1].rstrip())
            if hit is not None:
                return hit.rstrip(".:") + core[-1]
            if core[0].isupper():
                for t in self.templates:
                    args = t.match(core[:-1]) if t.lits[0] == "" and not t.multiline else None
                    if args is not None:
                        return self._template(t, args, depth) + core[-1]
        hit = self.lookup(core + ".")
        if hit is not None and core[-1].isalnum():
            return hit[:-1] if hit.endswith(".") else hit
        for k, v in self.prefixes:
            if core.startswith(k) and "\n" not in core[len(k):]:
                return v + self._tr(core[len(k):], depth + 1)
        split = self._split(core, depth)
        if split is not None:
            return split
        for k, v in self.suffixes:
            if core.endswith(k):
                return self._tr(core[: -len(k)], depth + 1) + v
        m = re.match(r"^([-•*·]\s+|\d+[.)]\s+)(.+)$", core, re.S)
        if m:
            return m.group(1) + self._tr(m.group(2), depth + 1)
        return core

    def _split(self, core: str, depth: int) -> str | None:
        for sep in SEPARATORS:
            if sep in core:
                parts = core.split(sep)
                out = [self._tr(p, depth + 1) for p in parts]
                if out != parts:
                    return sep.join(out)
                if sep == "\n":
                    return None
        parts = SENTENCE.split(core)
        if len(parts) > 1:
            out = [self._tr(p, depth + 1) for p in parts]
            if out != parts:
                return "".join(out)
        return None


# ---------- пакет ----------

def _dict(v) -> dict:
    return v if isinstance(v, dict) else {}


def _list(v) -> list[str]:
    return [x for x in v if isinstance(x, str) and x.strip()] if isinstance(v, list) else []


def _regex(pattern, flags=re.I):
    if not isinstance(pattern, str) or not pattern or len(pattern) > 2000:
        return None
    try:
        return re.compile(pattern, flags)
    except re.error:
        return None


def _any(patterns) -> re.Pattern | None:
    good = [f"(?:{p})" for p in _list(patterns) if _regex(p)]
    return re.compile("|".join(good), re.I) if good else None


def _rules(items) -> list[tuple[re.Pattern, str]]:
    out = []
    for item in items if isinstance(items, list) else []:
        if isinstance(item, dict) and isinstance(item.get("to"), str):
            rx = _regex(item.get("match"))
            if rx:
                out.append((rx, item["to"]))
    return out


def _expand(m: re.Match, template: str, conv=None) -> str:
    def one(t):
        idx, kind = int(t.group(1)), t.group(2)
        val = (m.group(idx) or "") if idx <= (m.re.groups or 0) else ""
        if kind and conv:
            val = conv(kind, val)
        return val
    return re.sub(r"\{(\d+)(?::(\w+))?\}", one, template)


def _merge(base: dict, over: dict) -> dict:
    out = dict(base)
    for k, v in over.items():
        out[k] = _merge(out[k], v) if isinstance(v, dict) and isinstance(out.get(k), dict) else v
    return out


class Pack:
    def __init__(self, data: dict, path: Path | None = None):
        self.data = data
        self.path = path
        self.id = str(data.get("id") or SOURCE)
        self.name = str(data.get("name") or self.id)
        self.source = bool(data.get("source")) or self.id == SOURCE
        table = {}
        for sec in SECTIONS:
            for k, v in _dict(_dict(data.get("strings")).get(sec)).items():
                if isinstance(v, str) and v.strip():
                    table[k] = v
        self.table = table
        self.catalog = Catalog({} if self.source else table)
        self.model = _dict(data.get("model"))
        self.locale = _dict(data.get("locale"))
        self.voice = _dict(data.get("voice"))
        self.recognition = _dict(data.get("recognition"))
        cmd = {} if self.source else _dict(data.get("commands"))
        self.cmd = cmd
        # Команды звука и треков задаются в каждом пакете, включая исходный.
        media = _dict(_dict(data.get("commands")).get("media"))
        self.media = [(action, rx) for action, pats in media.items() if (rx := _any(pats))]
        self.rules = _rules(cmd.get("rules"))
        self.time_rules = _rules(cmd.get("time"))
        self.time_words = {k.lower(): str(v) for k, v in _dict(cmd.get("time_words")).items()}
        self.time_words_re = self._words_re(self.time_words)
        self.glossary = {k.lower(): str(v) for k, v in _dict(cmd.get("glossary")).items()}
        self.gloss_re = self._words_re(self.glossary)
        self.apps = {k.lower(): str(v) for k, v in _dict(cmd.get("apps")).items()}
        self.negation = _any(cmd.get("negation"))
        self.question = _any(cmd.get("question"))
        self.injection = _any(cmd.get("injection"))
        self.chat_only = _any(cmd.get("chat_only"))
        self.topic_strip = _any(cmd.get("topic_strip"))
        self.filler = _any(cmd.get("filler"))
        self.stop = {s.lower() for s in _list(cmd.get("stop"))}
        self.wake = [w.lower() for w in _list(self.recognition.get("wake_words"))]
        self.extra: dict = {}
        self.risky = _any(cmd.get("risky"))
        self.claims = _any(cmd.get("claims"))
        self.synonyms = {k.lower(): str(v) for k, v in _dict(cmd.get("synonyms")).items()}
        self.common = set(w.lower() for w in _list(cmd.get("common_words")))

    @staticmethod
    def _words_re(table: dict):
        if not table:
            return None
        alts = []
        for k in sorted(table, key=len, reverse=True):
            alts.append(re.escape(k[:-1]) + r"\w*" if k.endswith("*") else re.escape(k))
        return re.compile(r"(?<!\w)(?:" + "|".join(alts) + r")(?!\w)", re.I)

    @staticmethod
    def _swap(table: dict, word: str) -> str:
        low = word.lower()
        if low in table:
            return table[low]
        for k in sorted(table, key=len, reverse=True):
            if k.endswith("*") and low.startswith(k[:-1]):
                return table[k]
        return word

    def resolve(self, value: str) -> Path:
        """Путь к модели: от папки пакета, затем от корня проекта."""
        p = Path(os.path.expandvars(value))
        if p.is_absolute():
            return p
        if self.path is not None and self.path.name == "pack.json" and (self.path.parent / p).exists():
            return self.path.parent / p
        return ROOT / p


def _read(path: Path) -> dict | None:
    try:
        if path.stat().st_size > MAX_PACK:
            return None
        data = json.loads(path.read_text(encoding="utf-8-sig"))
    except (OSError, ValueError):
        return None
    if not isinstance(data, dict):
        return None
    pid = data.get("id") or (path.parent.name if path.name == "pack.json" else path.stem)
    if not isinstance(pid, str) or not ID_RE.match(pid):
        return None
    return {**data, "id": pid}


def discover(folder: Path | None = None) -> dict[str, tuple[dict, Path]]:
    folder = folder or locales_dir()
    found: dict[str, tuple[dict, Path]] = {}
    if not folder.is_dir():
        return found
    for entry in sorted(folder.iterdir(), key=lambda p: p.name.lower()):
        path = entry / "pack.json" if entry.is_dir() else entry
        if path.suffix.lower() != ".json" or not path.is_file():
            continue
        data = _read(path)
        if data and data["id"] not in found:
            found[data["id"]] = (data, path)
    return found


def load(pid: str, folder: Path | None = None) -> Pack | None:
    found = discover(folder)
    if pid not in found:
        return None
    data, path = found[pid]
    seen = {pid}
    chain = [data]
    while isinstance(chain[-1].get("fallback"), str) and chain[-1]["fallback"] in found and chain[-1]["fallback"] not in seen:
        seen.add(chain[-1]["fallback"])
        chain.append(found[chain[-1]["fallback"]][0])
    merged: dict = {}
    for layer in reversed(chain):
        merged = _merge(merged, layer)
    merged = {**merged, "id": pid, "name": data.get("name") or pid, "source": data.get("source", False)}
    return Pack(merged, path)


_lock = threading.Lock()
_active = Pack({"id": SOURCE, "source": True})


def active() -> Pack:
    return _active


def current() -> str:
    return _active.id


def localized() -> bool:
    return not _active.source


def activate(pid: str, folder: Path | None = None) -> bool:
    global _active
    pack = load(pid, folder)
    if pack is None:
        if pid != SOURCE:
            return False
        pack = Pack({"id": SOURCE, "source": True})
    with _lock:
        _active = pack
    return True


def available() -> list[dict]:
    found = discover()
    items = [{"id": pid, "name": str(d.get("name") or pid)} for pid, (d, _) in found.items()]
    items.sort(key=lambda i: (i["id"] != SOURCE, i["id"]))
    return items or [{"id": SOURCE, "name": "Русский"}]


def _settings() -> dict:
    try:
        return _dict(json.loads(settings_path().read_text(encoding="utf-8-sig")))
    except (OSError, ValueError):
        return {}


def activate_saved() -> str:
    pid = os.environ.get("JARVIS_LANG") or str(_settings().get("language") or SOURCE)
    if not activate(pid):
        activate(SOURCE)
    return current()


def select(pid: str) -> dict:
    """Выбирает язык и запоминает его. Остальные поля файла (голоса) сохраняются."""
    if not isinstance(pid, str) or not activate(pid):
        return {"ok": False, "language": current(), "detail": "языковой пакет не найден"}
    data = _settings()
    data["language"] = pid
    path = settings_path()
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(".tmp")
    tmp.write_text(json.dumps(data, ensure_ascii=False, indent=2), encoding="utf-8")
    os.replace(tmp, path)
    return {"ok": True, "language": pid}


# ---------- вывод ----------

def tr(text):
    return _active.catalog.tr(text) if not _active.source and isinstance(text, str) else text


def fmt(template: str, *args) -> str:
    """Перевод самого шаблона с подстановкой нетронутых значений."""
    value = template if _active.source else _active.table.get(template.strip(), template)
    if "@@" in template:
        template = template.split("@@")[0]
        if "@@" in value:
            value = template if _active.source else _active.table.get(template.strip(), template)
    if value != template:
        value = template[: len(template) - len(template.lstrip())] + value.strip() + template[len(template.rstrip()):]
    return _fill(_parse(value), {i: str(a) for i, a in enumerate(args)})


def setting(section: str, key: str, default=None):
    value = _dict(_active.data.get(section)).get(key)
    return default if value in (None, "", []) else value


def words(section: str, key: str) -> list[str]:
    return [] if _active.source else [w.lower() for w in _list(_dict(_active.data.get(section)).get(key))]


def common() -> set[str]:
    return _active.common


def risky(text: str) -> bool:
    """Слова пакета только расширяют список рискованных действий."""
    return bool(_active.risky and _active.risky.search(text or ""))


def claims(text: str) -> bool:
    return bool(_active.claims and _active.claims.search(text or ""))


def app(name: str) -> str:
    return _active.apps.get((name or "").strip().lower(), name)


def synonym(name: str) -> str | None:
    return _active.synonyms.get(name)


def mentions(text: str, key: str) -> bool:
    low = (text or "").lower()
    return any(w in low for w in words("commands", key))


def word_re(default: str) -> str:
    """Для других письменностей слова выделяются по любым буквам."""
    return default if _active.source else r"[^\W_]+"


def web_locale(key: str, default: str) -> str:
    if _active.source:
        return default
    value = str(setting("locale", key, _active.id.split("-")[0].lower() if key == "wikipedia" else _active.id))
    return value if re.fullmatch(r"[A-Za-z]{2,8}(-[A-Za-z0-9]{2,8})?", value) else default


def model_path(section: str, key: str, default: Path) -> Path:
    value = _dict(_active.data.get(section)).get(key)
    if isinstance(value, str) and value:
        return _active.resolve(value)
    return default


def stt_language() -> str | None:
    code = str(setting("recognition", "whisper_language", "ru" if _active.source else _active.id.split("-")[0]))
    return None if code == "auto" else code


def wake_words() -> list[str]:
    base = ["элфин", "elfin"]
    return base + [w for w in _active.wake if w not in base]


def reply_instruction() -> str:
    if _active.source:
        return ""
    text = _active.model.get("reply_instruction")
    return text if isinstance(text, str) and text.strip() else f"Always reply in {_active.name} (language code: {_active.id})."


def prompt(text: str) -> str:
    """Служебная подсказка модели на языке пакета."""
    if _active.source or not text:
        return text
    out = tr(text)
    if out == text and text.endswith("]"):
        out = tr(text[:-1]) + "]"
    return out


def instructed(text: str) -> str:
    """Подсказка с обязательным указанием языка ответа."""
    return text if _active.source else f"{prompt(text)} {reply_instruction()}".strip()


def fields(data, keys=("detail", "error", "message", "reason", "note", "hint", "next", "help", "spoken", "warning", "notice")):
    """Переводит служебные поля вложенного ответа, не трогая данные пользователя."""
    if _active.source:
        return data
    if isinstance(data, dict):
        return {k: (tr(v) if k in keys and isinstance(v, str) else
                    [tr(x) if isinstance(x, str) else fields(x, keys) for x in v] if k in keys and isinstance(v, list) else
                    fields(v, keys) if isinstance(v, (dict, list)) else v) for k, v in data.items()}
    if isinstance(data, list):
        return [fields(x, keys) for x in data]
    return data


def tool_specs(specs: list) -> list:
    if _active.source:
        return specs
    cached = _active.extra.get("tools")
    if cached is None or cached[0] is not specs:
        cached = _active.extra["tools"] = (specs, fields(specs, ("description",)))
    return cached[1]


def event(name: str, payload: dict) -> dict:
    if _active.source or not isinstance(payload, dict):
        return payload
    keys = {"notice": ("text",), "clarify": ("text",), "model_note": ("text",), "reminder": ("text",),
            "confirm": ("title", "body"), "action": ("note",), "stream_done": ("text",), "stream": ("delta",)}.get(name)
    if name == "chat" and payload.get("role") != "user" and payload.get("kind") != "sources":
        keys = ("text",)
    if name == "watch" and payload.get("title") == "разовый снимок":
        keys = ("title",)
    if name == "models":
        return fields(payload)
    if name == "action" and payload.get("name") == "open_app":
        keys = ("note", "target")
    if not keys:
        return payload
    out = {k: (tr(v) if k in keys and isinstance(v, str) else v) for k, v in payload.items()}
    if name == "confirm" and isinstance(payload.get("body"), str):
        out["body"] = confirm_body(payload["body"])
    if name in ("chat", "stream_done", "notice", "clarify") and out.get("text") != payload.get("text"):
        # По исходной строке окно определяет итог шага и цвет уведомления.
        out["source_text"] = payload["text"]
    return out


def confirm_body(body: str) -> str:
    """В подтверждении переводится вопрос; показанные после пустой строки данные остаются как есть."""
    lead, sep, rest = body.partition("\n\n")
    return tr(lead) + sep + (_active.catalog.exact.get(rest.strip()) or rest)


# ---------- ввод ----------

def is_stop(text: str) -> bool:
    if _active.source:
        return False
    t = " ".join(re.sub(r"[,.!]", " ", (text or "").lower()).split())
    return t in _active.stop or any(t == f"{w} {s}" for w in wake_words() for s in _active.stop)


def _clean(text: str) -> str:
    t = " ".join((text or "").replace("’", "'").split()).strip(" .!")
    for w in sorted(wake_words(), key=len, reverse=True):
        m = re.match(rf"(?:(?:hey|ok|okay)\s+)?{re.escape(w)}(?!\w)[\s,!.:]*", t, re.I)
        if m:
            t = t[m.end():]
            break
    if _active.filler:
        bare = _active.filler.sub("", t)
        # Вежливая просьба «could you open …?» — это команда.
        if bare != t and not t.lower().startswith(bare[:8].lower()):
            bare = bare.rstrip("?")
        t = bare.strip(" ,.!")
    return t


_source_media: dict[str, list] = {}


def _source_media_rules() -> list:
    if _active.source and _active.path is not None:
        return _active.media
    key = str(locales_dir())
    if key not in _source_media:
        pack = load(SOURCE)
        _source_media[key] = pack.media if pack else []
    return _source_media[key]


def media_command(text: str) -> str | None:
    """Действие из `commands.media` активного пакета. Русские фразы работают и при другом языке."""
    raw = (text or "").strip()
    if not raw or len(raw) > 120 or "\n" in raw:
        return None
    tables = [(_clean(raw), _active.media)] if not _active.source else []
    t = " ".join(re.sub(r"[!.,;:]+", " ", raw.lower().replace("ё", "е")).split())
    for w in sorted(wake_words(), key=len, reverse=True):
        if t.startswith(w + " "):
            t = t[len(w) + 1:]
            break
    tables.append((t, _source_media_rules()))
    for phrase, table in tables:
        for action, rx in table:
            if phrase and rx.fullmatch(phrase):
                return action
    return None


def strip_wake(text: str) -> str:
    """Убирает обращение по имени перед передачей модели."""
    if _active.source:
        return text
    for w in sorted(wake_words(), key=len, reverse=True):
        m = re.match(rf"\s*(?:(?:hey|ok|okay)[\s,]+)?{re.escape(w)}(?!\w)[\s,!.:]*", text, re.I)
        if m and text[m.end():].strip():
            return text[m.end():]
    return text


def gloss(text: str, keep=None) -> str:
    """Подменяет ключевые слова русскими только для распознавания намерения."""
    p = _active
    if p.source or not p.gloss_re or not text:
        return text
    text = text.replace("’", "'")
    parts = QUOTED.split(text)

    def swap(m):
        out = p._swap(p.glossary, m.group(0))
        return out if keep is None or keep(out) else m.group(0)
    return "".join(part if i % 2 else p.gloss_re.sub(swap, part) for i, part in enumerate(parts))


def _time_words(text: str) -> str:
    p = _active
    t = " ".join(text.lower().replace("-", " ").split()).strip(" ,.")
    t = re.sub(r"(\d)(?=[^\W\d_])", r"\1 ", t)
    if p.time_words_re:
        t = p.time_words_re.sub(lambda m: p._swap(p.time_words, m.group(0)), t)
    # «20 5» -> 25
    t = re.sub(r"\b([2-9]0) ([1-9])\b", lambda m: str(int(m.group(1)) + int(m.group(2))), t)
    return " ".join(t.split())


class _NoMatch(Exception):
    pass


def when(text: str) -> str | None:
    """Выражение времени на языке пакета -> каноническая русская фраза."""
    from . import quick

    if _active.source or not text:
        return None
    raw = " ".join(text.lower().split()).strip(" ,.")
    for rx, to in _active.time_rules:
        m = rx.fullmatch(raw)
        if not m:
            continue
        out = _expand(m, to, lambda kind, v: _time_words(v) if kind == "time" else v)
        out = " ".join(out.split())
        if quick.duration(out.removeprefix("через ")) or quick.when(out):
            return out
    return None


def _find_when(text: str):
    """Самое длинное выражение времени в начале или в конце фразы."""
    ws = text.split()
    for n in range(min(len(ws), 8), 0, -1):
        for head in (True, False):
            if n >= len(ws):
                break
            part = " ".join(ws[:n] if head else ws[-n:])
            rest = " ".join(ws[n:] if head else ws[:-n])
            got = when(part)
            if got:
                return got, rest
    return None


def _conv(kind: str, val: str) -> str:
    val = val.strip()
    if kind == "when":
        got = when(val)
        if not got:
            raise _NoMatch
        return got
    if kind == "dur":
        got = when(val)
        if not got or not got.startswith("через "):
            raise _NoMatch
        return got[len("через "):]
    if kind == "num":
        got = _time_words(val)
        if not got.isdigit():
            raise _NoMatch
        return got
    if kind == "app":
        return _active.apps.get(val.lower(), val)
    if kind == "gloss":
        return gloss(val)
    if kind == "topic":
        return _topic(val)
    if kind == "reminder":
        found = _find_when(val)
        if not found or not _topic(found[1]):
            raise _NoMatch
        return f"{found[0]} {_topic(found[1])}"
    return val


def _topic(val: str) -> str:
    val = val.strip(" ,.:;")
    if _active.topic_strip:
        m = _active.topic_strip.match(val)
        if m and m.end():
            val = val[m.end():]
    return val.strip(" ,.:;")


def command(text: str) -> tuple[str | None, str | None]:
    """(каноническая команда или None, признак injection/negation/question/chat)."""
    p = _active
    if p.source or not text:
        return None, None
    if p.injection and p.injection.search(text):
        return None, "injection"
    t = _clean(text)
    if not t:
        return None, None
    if len(t) > 600 or "\n" in text.strip():
        return None, "chat"
    if p.chat_only and p.chat_only.search(t):
        return None, "chat"
    for rx, to in p.rules:
        # Правила с «\??» в конце шаблона допускают вопросительную форму.
        if t.endswith("?") and not rx.pattern.endswith(r"\??"):
            continue
        m = rx.fullmatch(t)
        if not m:
            continue
        try:
            out = _expand(m, to, _conv)
        except _NoMatch:
            continue
        out = " ".join(out.split())
        return (None, "chat") if not out else (out, None)
    if p.question and p.question.search(t):
        return None, "question"
    if p.negation and p.negation.search(t):
        return None, "negation"
    return None, None
