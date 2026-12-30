"""Память об удачных способах выполнения задач. Хранится среди уроков и видна в разделе «Обучение»."""

from __future__ import annotations

import json
import re

from . import chat_context, i18n

PROJECT = "опыт"
SOURCE = "опыт"
MAX_STEPS = 10
# Опасные действия в подсказки не попадают.
SKIP = {"fs_delete", "run_file", "download_file"}
SECRET_RE = re.compile(r"парол|password|token|api[_ -]?key|секрет|код подтверждения", re.I)
STOP = set("сделай сделать пожалуйста элфин elfin мне меня мой мою мое это этот как обычно прошлый раз снова опять еще "
           "для что чтобы или так же теперь давай нужно надо можешь можно the and please".split())

SAVE_RE = re.compile(r"(?:запомни|сохрани|запиши)\s+(?:это\s+|этот\s+|эти\s+|такой\s+)?(?:способ|порядок|последовательность|шаги|как\s+(?:ты\s+)?(?:это\s+)?(?:сделал|делать|выполнял|выполнять))"
                     r"(?:\s+(?:выполнения|действий|решения))?(?:[\s,:]+(?:как|под названием|под именем|для)\s+(.+))?|"
                     r"(?:в следующий раз|впредь|всегда)\s+делай\s+(?:это\s+)?так\s+же")
LIST_RE = re.compile(r"(?:покажи|какие)\s+(?:мои\s+|все\s+)?(?:сохраненные\s+|запомненные\s+)?способ\w*(?:\s+ты\s+(?:помнишь|знаешь|запомнил))?")
FORGET_RE = re.compile(r"(?:забудь|удали)\s+(?:сохраненный\s+)?способ(?:\s+(.+))?")


def _norm(s: str) -> str:
    return " ".join((s or "").lower().replace("ё", "е").split())


def parse(raw: str) -> tuple[str, dict] | None:
    t = re.sub(r"^(элфин|elfin)[\s,!.]*", "", _norm(raw)).strip(" .!?")
    t = re.sub(r"^(отлично|хорошо|супер|молодец|класс|спасибо|да)[\s,!.]+", "", t)
    m = SAVE_RE.fullmatch(t)
    if m:
        return "save_way", {"name": (m.group(1) or "").strip(" «»\"'")}
    if LIST_RE.fullmatch(t):
        return "list_ways", {}
    m = FORGET_RE.fullmatch(t)
    if m:
        return "forget_way", {"name": (m.group(1) or "").strip(" «»\"'")}
    return None


def stems(text: str) -> set[str]:
    out = set()
    extra = i18n.common()
    for w in re.findall(i18n.word_re(r"[a-zа-я0-9]+"), _norm(text)):
        if w in STOP or w in extra or (len(w) < 3 and not w.isdigit()):
            continue
        out.add(w[: max(4, min(6, len(w) - 2))] if len(w) > 4 and re.search("[а-я]", w) else w)
    return out


def _load(raw) -> dict:
    try:
        data = json.loads(raw or "{}")
    except (TypeError, ValueError):
        return {}
    return data if isinstance(data, dict) else {}


def _line(name: str, args: dict, res: dict) -> str:
    args = dict(args)
    if name == "ui_click" and res.get("element"):
        args = {"window": args.get("window") or res.get("window", ""), "element": res["element"]}
    if name.startswith("ui_") and not args.get("window") and res.get("window"):
        args["window"] = res["window"]
    if name == "ui_inspect":
        args.pop("find", None)
    shown = ", ".join(f"{k}={json.dumps(chat_context.clip(v, 700) if isinstance(v, str) else v, ensure_ascii=False)}"
                      for k, v in args.items() if v not in ("", None))
    return f"{name}({shown})"


def extract(history: list[dict]) -> tuple[str, list[str], str]:
    """Последняя задача с действиями: (просьба, удачные шаги, причина отказа)."""
    for turn in reversed(chat_context.split_turns(history or [])[-6:]):
        calls = chat_context.turn_calls(turn)
        if not calls:
            continue
        pairs = [(c["function"]["name"], _load(c["function"].get("arguments")), _load(r.get("content"))) for c, r in calls]
        if chat_context.turn_interrupted(turn) or not pairs[-1][2].get("ok"):
            return "", [], "Последняя задача не завершилась успешно, запоминать её как образец не буду."
        if any(n.startswith("skill_") for n, _, _ in pairs):
            return "", [], "Эта задача выполнена навыком, он уже сохранён в разделе «Навыки»."
        if any(n in SKIP for n, _, _ in pairs):
            return "", [], "Задачи с удалением, скачиванием или запуском файлов я как образец не запоминаю."
        good = [(n, a, r) for n, a, r in pairs if r.get("ok")]
        # Осмотр окна перед действиями по названию в следующий раз не нужен.
        acting = [p for p in good if p[0] not in {"ui_inspect", "window_list", "app_list"}]
        good = acting or good
        # Из пробных запусков кода по одному файлу оставляем последний.
        good = [p for n, p in enumerate(good) if not (p[0] == "run_code" and not p[1].get("save") and any(
            q[0] == "run_code" and q[1].get("path") == p[1].get("path") for q in good[n + 1:]))]
        steps = [_line(*p) for p in good][-MAX_STEPS:]
        request = " ".join(turn[0]["content"].split())
        if SECRET_RE.search(request + " ".join(steps)) or i18n.mentions(request + " ".join(steps), "secret_words"):
            return "", [], "Задачи с паролями и секретами я не запоминаю."
        return request, steps, ""
    return "", [], "В этом диалоге пока нет выполненной задачи, которую можно запомнить."


def ways(store) -> list[dict]:
    return [r for r in store.list_lessons() if r.get("source") == SOURCE and r.get("status") == "active"]


def save(store, history: list[dict], name: str = "") -> dict:
    request, steps, why = extract(history)
    if why:
        return {"ok": False, "detail": why}
    title = name or chat_context.clip(request, 200)
    for old in ways(store):
        if _norm(old["condition"]) == _norm(title):
            store.disable(old["id"])
    store.confirm_rule({"project": PROJECT, "condition": title, "expected": "\n".join(steps),
                        "exceptions": request if name else ""}, source=SOURCE)
    return {"ok": True, "detail": f"Запомнил способ для «{title}» (шагов: {len(steps)}). В похожей задаче пойду этим путём."}


def _overlap(a: set, b: set) -> float:
    return len(a & b) / max(1, min(len(a), len(b)))


def find(store, text: str) -> dict | None:
    q = stems(text)
    usual = bool(re.search(r"как обычно|как в прошлый раз|как раньше|тем же способом", _norm(i18n.gloss(text))))
    if not q or ("?" in text and not usual):
        return None
    best, top = None, 0.0
    for r in ways(store):
        for key in filter(None, (r["condition"], r.get("exceptions"))):
            k = stems(key)
            common = len(q & k)
            if not common:
                continue
            score = _overlap(q, k)
            # Короткое название должно совпасть целиком, длинная просьба — большей частью.
            enough = common >= min(2, len(k)) and score >= (0.5 if usual else 0.6) and (len(k) > 1 or usual or len(q) <= 3)
            if enough and score + common / 100 > top:
                best, top = r, score + common / 100
    return best


def hint(way: dict) -> str:
    return ("[Служебная пометка, не упоминай её. Похожую задачу пользователь раньше одобрил: "
            f"«{way['condition']}». Тогда сработали такие вызовы:\n{way['expected']}\n"
            "Если текущая просьба о том же, сразу повтори эти вызовы с теми же аргументами, без поиска и проверок. "
            "Меняй только то, что в новой просьбе отличается. Если просьба о другом, не обращай внимания.]")


def listing(store) -> str:
    rows = ways(store)
    if not rows:
        return "Сохранённых способов пока нет. После удачной задачи скажи «запомни этот способ»."
    return "Сохранённые способы:\n" + "\n".join(f"- {r['condition']}" for r in rows[:20])


def forget(store, name: str) -> dict:
    rows = ways(store)
    if not rows:
        return {"ok": False, "detail": "Сохранённых способов нет."}
    if name:
        q = stems(name)
        rows = sorted(rows, key=lambda r: -_overlap(q, stems(r["condition"])))
        if not _overlap(q, stems(rows[0]["condition"])):
            return {"ok": False, "detail": f"Способ «{name}» не нашёл."}
    store.disable(rows[0]["id"])
    return {"ok": True, "detail": f"Забыл способ «{rows[0]['condition']}»."}
