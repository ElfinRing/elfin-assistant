"""Быстрые бытовые команды без обращения к модели: таймеры, напоминания, закрытие окна."""

from __future__ import annotations

import re
import threading
import time
import uuid
from datetime import datetime, timedelta
from . import i18n

TIMER = "Таймер: "
REMINDER = "Напоминание: "

ACTIONS = {"timer_set", "reminder_set", "timer_list", "timer_cancel", "close_app"}

_NUMS = {
    "ноль": 0, "один": 1, "одну": 1, "одна": 1, "два": 2, "две": 2, "пару": 2, "три": 3, "четыре": 4, "пять": 5,
    "шесть": 6, "семь": 7, "восемь": 8, "девять": 9, "десять": 10, "одиннадцать": 11, "двенадцать": 12,
    "тринадцать": 13, "четырнадцать": 14, "пятнадцать": 15, "шестнадцать": 16, "семнадцать": 17,
    "восемнадцать": 18, "девятнадцать": 19, "двадцать": 20, "тридцать": 30, "сорок": 40, "пятьдесят": 50,
    "шестьдесят": 60, "девяносто": 90,
}
_NUM = r"(?:\d+(?:[.,]\d+)?|(?:двадцать|тридцать|сорок|пятьдесят)\s+(?:один|одну|два|две|три|четыре|пять|шесть|семь|восемь|девять)|" + \
       "|".join(sorted(_NUMS, key=len, reverse=True)) + ")"
_UNIT = r"(?:секунд[уы]?|сек|минут[уы]?|мин|час(?:а|ов)?|ч|дн(?:я|ей)|день|сут(?:ки|ок))"
_PART = rf"(?:{_NUM}\s*{_UNIT}|полчаса|полтора\s+часа|полторы\s+минуты|четверть\s+часа|час|минуту|минутку|секунду|день)"
_DUR = rf"(?:{_PART})(?:\s+(?:и\s+)?{_PART})*"
_CLOCK = r"(?:в|к)\s+(\d{1,2})(?:[:.](\d{2}))?(?:\s*час(?:а|ов)?)?(?:\s+(\d{1,2})\s*минут[уы]?)?(?:\s+(утра|дня|вечера|ночи))?(?![\dа-я])"


def _norm(s: str) -> str:
    return " ".join((s or "").lower().replace("ё", "е").split())


def _plural(n: int, one: str, few: str, many: str) -> str:
    if n % 10 == 1 and n % 100 != 11:
        return one
    return few if 2 <= n % 10 <= 4 and not 12 <= n % 100 <= 14 else many


def human(seconds: float) -> str:
    s = max(0, int(round(seconds)))
    d, rest = divmod(s, 86400)
    h, rest = divmod(rest, 3600)
    m, sec = divmod(rest, 60)
    out = []
    if d:
        out.append(f"{d} {_plural(d, 'день', 'дня', 'дней')}")
    if h:
        out.append(f"{h} {_plural(h, 'час', 'часа', 'часов')}")
    if m:
        out.append(f"{m} {_plural(m, 'минуту', 'минуты', 'минут')}")
    if sec and not (d or h) or not out:
        out.append(f"{sec} {_plural(sec, 'секунду', 'секунды', 'секунд')}")
    return " ".join(out)


def _number(raw: str) -> float:
    raw = raw.strip()
    if raw[0].isdigit():
        return float(raw.replace(",", "."))
    return float(sum(_NUMS[w] for w in raw.split()))


def duration(raw: str) -> int | None:
    t = _norm(raw)
    if not re.fullmatch(_DUR, t):
        return None
    total = 0.0
    fixed = {"полчаса": 1800, "четверть часа": 900, "час": 3600, "минуту": 60, "минутку": 60, "секунду": 1, "день": 86400}
    for m in re.finditer(_PART, t):
        p = m.group(0)
        if p in fixed:
            total += fixed[p]
        elif p.startswith("полтора"):
            total += 5400
        elif p.startswith("полторы"):
            total += 90
        else:
            g = re.fullmatch(rf"({_NUM})\s*({_UNIT})", p)
            unit = g.group(2)
            mult = 1 if unit.startswith("сек") else 60 if unit.startswith("мин") else 3600 if unit.startswith("ч") else 86400
            total += _number(g.group(1)) * mult
    return int(total) if 0 < total <= 30 * 86400 else None


_WHEN = rf"(?:через\s+(?P<dur>{_DUR})|(?:(?P<day>сегодня|завтра|послезавтра)\s+)?{_CLOCK}(?:\s+(?P<day2>сегодня|завтра|послезавтра))?)"


def when(raw: str, now: datetime | None = None) -> datetime | None:
    """Момент из фразы «через 10 минут», «в 18:30», «завтра в 9 утра»."""
    now = now or datetime.now()
    t = _norm(raw).strip(" ,.")
    m = re.fullmatch(_WHEN, t)
    if not m:
        secs = duration(t)
        return now + timedelta(seconds=secs) if secs else None
    if m.group("dur"):
        secs = duration(m.group("dur"))
        return now + timedelta(seconds=secs) if secs else None
    h, mi, mi2, part = m.group(3), m.group(4), m.group(5), m.group(6)
    hour, minute = int(h), int(mi or mi2 or 0)
    if part in {"дня", "вечера"} and hour < 12:
        hour += 12
    if part == "ночи" and hour == 12:
        hour = 0
    if hour > 23 or minute > 59:
        return None
    day = m.group("day") or m.group("day2") or ""
    shift = {"завтра": 1, "послезавтра": 2}.get(day, 0)
    at = (now + timedelta(days=shift)).replace(hour=hour, minute=minute, second=0, microsecond=0)
    if at <= now and not day:
        at += timedelta(days=1)
    return at if at > now else None


def _strip(raw: str) -> str:
    t = " ".join((raw or "").split()).strip(" .!")
    t = re.sub(r"^(элфин|elfin)[\s,!.]*", "", t, flags=re.I)
    t = re.sub(r"^пожалуйста[\s,]*|[\s,]*пожалуйста$", "", t, flags=re.I)
    return t.strip(" ,.!")


def _topic(s: str) -> str:
    s = s.strip(" ,.:;-—")
    s = re.sub(r"^(о том,?\s*что|о том,?\s*чтобы|что|чтобы|про|об|о)\s+", "", s, flags=re.I)
    return s.strip(" ,.:;")


def _reminder(t: str) -> tuple[str, dict] | None:
    m = re.match(r"(?:напомни|напомнить)(?:\s+мне)?[\s,]+(.+)$", t, re.I) or \
        re.match(r"(?:поставь|создай|сделай|добавь|установи)\s+(?:мне\s+)?напоминание[\s,:]+(.+)$", t, re.I)
    if m:
        body = m.group(1)
    else:
        m = re.match(rf"({_WHEN})[\s,]+напомни(?:\s+мне)?[\s,]+(.+)$", t, re.I)
        if not m:
            return None
        body = f"{m.group(1)} {m.groups()[-1]}"
    low = body.lower().replace("ё", "е")
    if len(low) != len(body):
        low = body = _norm(body)
    hits = [h for h in re.finditer(rf"(?<![а-яa-z]){_WHEN}", low) if when(h.group(0))]
    if not hits:
        return None
    # Время в начале или в конце фразы важнее случайного «в 2» посередине.
    h = next((h for h in hits if h.start() == 0 or not low[h.end():].strip(" ,.")), hits[0])
    topic = _topic((body[:h.start()] + " " + body[h.end():]).strip())
    topic = " ".join(topic.split())
    if not topic:
        return None
    return "reminder_set", {"when": h.group(0), "text": topic[:300]}


def parse(raw: str) -> tuple[str, dict] | None:
    t = _strip(raw)
    low = _norm(t).rstrip("?")
    if not low:
        return None
    kind = "таймер" if "таймер" in low else "напоминани" if "напоминани" in low else ""
    if kind:
        if re.fullmatch(r"(?:покажи|какие|список|мои|есть ли|сколько)(?:\s+\S+){0,5}\s+(?:таймер|напоминани)\S*(?:\s+\S+){0,3}", low) or \
                re.fullmatch(r"(?:мои\s+)?(?:таймеры|напоминания)|сколько (?:времени )?осталось(?: на таймере| до конца таймера)?", low):
            if not re.search(r"\bкак\b|в python|в коде", low):
                return "timer_list", {"kind": kind}
        m = re.fullmatch(r"(?:отмени|останови|выключи|удали|убери|сбрось|отключи|сними)\s+(?:мне\s+)?(?:(все|всё)\s+)?(?:мои\s+|мой\s+|мое\s+)?"
                         r"(?:таймер|напоминани)\S*(?:\s+(.+))?", low)
        if m:
            return "timer_cancel", {"kind": kind, "all": bool(m.group(1)) or low.endswith(("таймеры", "напоминания")),
                                    "text": _topic(m.group(2) or "")}
    if "?" in t:
        return None
    if kind == "напоминани" or "напомни" in low:
        return _reminder(t)
    if re.search(r"\bне\b", low):
        return None
    m = re.fullmatch(rf"(?:(?:поставь|запусти|заведи|установи|включи|сделай|засеки|создай)\s+)?(?:мне\s+)?таймер(?:\s+на)?\s+({_DUR})(?:[\s,:]+(.+))?", low) or \
        re.fullmatch(rf"(?:засеки|отсчитай)\s+({_DUR})()", low) or \
        re.fullmatch(rf"(?:поставь|запусти|заведи)\s+на\s+({_DUR})\s+таймер()", low)
    if m:
        secs = duration(m.group(1))
        if secs:
            return "timer_set", {"seconds": secs, "text": (m.group(2) or "").strip()}
        return None
    m = re.fullmatch(r"(?:закрой|закрыть|заверши)\s+(?:мне\s+)?(?:(окно|приложение|программу)\s+)?(.+)", low)
    if m:
        target = m.group(2).strip(" «»\"'")
        if re.search(r"\b(и|затем|потом|все|вкладк\w*|сделку|тему|вопрос|глаза|гештальт|счет|долг|задач\w*|проект)\b", target) or len(target.split()) > 5:
            return None
        if target in {"это", "это окно", "текущее", "текущее окно", "активное", "активное окно", "окно"}:
            return "close_app", {"name": ""}
        if m.group(1) or _known_app(target):
            return "close_app", {"name": target}
    return None


def _known_app(target: str) -> bool:
    from .ui_control import APPS, _has

    return len(target.split()) <= 2 and any(_has(target, k) for _, keys in APPS for k in keys)


# ---------- таймеры ----------

class Reminders:
    """Таймеры и напоминания поверх общего расписания. Приватные живут только в памяти."""

    def __init__(self, scheduler):
        self.s = scheduler
        self.mem: dict[str, dict] = {}
        self.lock = threading.Lock()

    def add(self, name: str, at: datetime, private: bool = False) -> dict:
        if private:
            rid = "p-" + uuid.uuid4().hex
            with self.lock:
                self.mem[rid] = {"id": rid, "name": name, "next_utc": at.timestamp(), "status": "active", "private": True}
                return self.mem[rid]
        rule = self.s.add_once(name, datetime.fromtimestamp(at.timestamp(), self.s.tz))
        self.s.enable(rule["id"])
        return rule

    def active(self, prefix: str = "") -> list[dict]:
        with self.lock:
            rows = list(self.mem.values())
        rows += [r for r in self.s.list_rules() if r["status"] == "active" and (r["name"] or "").startswith((TIMER, REMINDER))]
        return sorted((r for r in rows if r["name"].startswith(prefix)), key=lambda r: r["next_utc"])

    def cancel(self, rid: str) -> None:
        with self.lock:
            if self.mem.pop(rid, None):
                return
        self.s.disable(rid)

    def due_private(self, now: float | None = None) -> list[dict]:
        now = now or time.time()
        with self.lock:
            out = [r for r in self.mem.values() if r["next_utc"] <= now]
            for r in out:
                del self.mem[r["id"]]
        return out


def fired_text(rule: dict, now: float | None = None) -> str:
    name = rule.get("name") or ""
    late = (now or time.time()) - float(rule.get("next_utc") or 0)
    if name.startswith(TIMER):
        text = f"Время вышло. Таймер на {name[len(TIMER):]}."
    elif name.startswith(REMINDER):
        text = f"Напоминаю: {name[len(REMINDER):]}"
        text += "" if text.endswith((".", "!", "?")) else "."
    else:
        return ""
    text = i18n.tr(text)
    if late > 120:
        text += i18n.tr(f" Это должно было прозвучать в {datetime.fromtimestamp(rule['next_utc']):%H:%M}.")
    return text


def _at(ts: float) -> str:
    at, now = datetime.fromtimestamp(ts), datetime.now()
    days = (at.date() - now.date()).days
    return f"{at:%H:%M}" if days == 0 else f"завтра в {at:%H:%M}" if days == 1 else f"{at:%d.%m} в {at:%H:%M}"


def run_timer(store: Reminders, action: str, args: dict, private: bool = False) -> dict:
    out = _run_timer(store, action, args, private)
    if i18n.localized() and isinstance(out.get("detail"), str):
        out = {**out, "detail": i18n.tr(out["detail"])}
    return out


def _run_timer(store: Reminders, action: str, args: dict, private: bool = False) -> dict:
    now = datetime.now()
    if action == "timer_set":
        secs = int(args.get("seconds") or 0) or duration(str(args.get("when") or "").removeprefix("на ").removeprefix("через "))
        if not secs:
            return {"ok": False, "detail": "Не понял, на сколько ставить таймер."}
        label = human(secs) + (f", {args['text']}" if args.get("text") else "")
        store.add(TIMER + label, now + timedelta(seconds=secs), private)
        return {"ok": True, "detail": f"Таймер на {human(secs)} запущен."}
    if action == "reminder_set":
        at = when(str(args.get("when") or ""), now)
        text = str(args.get("text") or "").strip()
        if not at:
            return {"ok": False, "detail": "Не понял время. Скажи, например, «через 10 минут» или «завтра в 9:00»."}
        if not text:
            return {"ok": False, "detail": "О чём напомнить?"}
        store.add(REMINDER + text[:300], at, private)
        left = (at - now).total_seconds()
        moment = f"через {human(left)}" if str(args.get("when")).startswith("через") or left < 3600 else \
            ("в " if at.date() == now.date() else "") + _at(at.timestamp())
        if i18n.localized():
            return {"ok": True, "detail": i18n.fmt("Напомню {0}: {1}.", i18n.tr(moment), text)}
        return {"ok": True, "detail": f"Напомню {moment}: {text}."}
    prefix = TIMER if args.get("kind") == "таймер" else REMINDER if args.get("kind") == "напоминани" else ""
    rows = store.active(prefix)
    if not rows:
        return {"ok": action == "timer_list", "detail": "Активных таймеров нет." if prefix == TIMER else
                "Активных напоминаний нет." if prefix else "Активных таймеров и напоминаний нет."}
    if action == "timer_list":
        lines = [f"- {r['name']} — {_at(r['next_utc'])}, осталось {human(r['next_utc'] - time.time())}" for r in rows[:15]]
        return {"ok": True, "detail": "\n".join(lines)}
    needle = _norm(args.get("text"))
    if needle:
        stems = [w[:5] for w in re.findall(r"\w+", needle) if len(w) > 2]
        rows = [r for r in rows if any(s in _norm(r["name"]) for s in stems)]
        if not rows:
            return {"ok": False, "detail": "Такого не нашёл."}
    elif not args.get("all"):
        rows = rows[:1]
    for r in rows:
        store.cancel(r["id"])
    if i18n.localized() and len(rows) == 1:
        return {"ok": True, "detail": i18n.fmt("Отменил. {0}.", i18n.tr(rows[0]["name"]))}
    return {"ok": True, "detail": f"Отменил. {rows[0]['name']}." if len(rows) == 1 else f"Отменил: {len(rows)}."}


# ---------- закрытие окна ----------

def close_app(name: str, confirm, request: str = "", desktop=None, ui=None) -> dict:
    """Закрывает одно окно обычным способом. Чужие окна — только после подтверждения."""
    from . import ui_control as uc

    if ui is None:
        class _Rt:
            def _cancelled(self):
                return False
        ui = uc.UiControl(_Rt(), desktop)
        ui.begin(request or name, [])
    if ui.dry_run:
        return {"ok": False, "detail": "Включён пробный режим dry_run, окна не закрываю."}
    d = ui.d
    wins = d.windows()
    q = uc.norm(name).strip(" «»\"'")
    if q in {"", "это", "это окно", "текущее", "текущее окно", "активное", "активное окно", "окно", "active", "current"}:
        w = ui._initial_window(wins)
        if not w:
            return {"ok": False, "detail": "Нет окна, которое можно закрыть."}
    else:
        scored = [(ui._score(q, w), w) for w in wins]
        best = max((s for s, _ in scored), default=0)
        hits = [w for s, w in scored if s and s == best]
        if not hits:
            return {"ok": False, "detail": f"Открытого окна «{name}» не нашёл."}
        if len(hits) > 1:
            mine = [w for w in hits if uc.OWNED.get(w["hwnd"]) == w["pid"]]
            front = [w for w in hits if w["hwnd"] == ui.initial]
            if len(mine) == 1:
                hits = mine
            elif front:
                hits = front
            else:
                return {"ok": False, "detail": "Подходит несколько окон: " + "; ".join(f"«{w['title'][:60]}»" for w in hits[:5]) + ". Назови нужное."}
        w = hits[0]
    reason = uc.blocked(w)
    if reason:
        return {"ok": False, "detail": reason[0].upper() + reason[1:] + "."}
    if uc.OWNED.get(w["hwnd"]) != w["pid"] and w["hwnd"] not in ui.granted:
        if not confirm("Закрыть окно", f"Закрыть окно «{w['title']}»?"):
            return {"ok": False, "cancelled": True, "detail": "Окно не закрыл."}
    if not d.close(w["hwnd"]):
        return {"ok": False, "detail": f"Не удалось закрыть «{w['title']}»."}
    end = time.time() + 4
    while time.time() < end:
        if not d.alive(w["hwnd"]):
            uc.OWNED.pop(w["hwnd"], None)
            return {"ok": True, "window": w["title"], "detail": f"Закрыл «{w['title']}»."}
        time.sleep(0.2)
    return {"ok": False, "window": w["title"], "detail": f"Окно «{w['title']}» пока открыто: возможно, программа спрашивает о сохранении."}
