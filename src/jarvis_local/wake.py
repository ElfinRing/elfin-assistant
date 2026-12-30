"""Слово пробуждения «Элфин» / «Elfin».

В словаре русской модели Vosk этого слова нет, а английская часто слышит его как «el fin» или «fin».
Поэтому Vosk ищет похожее звучание в ограниченном словаре, а Whisper подтверждает обращение.
Модуль не зависит от остального ядра: его подключают служебные процессы распознавания.
"""

from __future__ import annotations

import json
import os
import re
from pathlib import Path

MARK = "WAKE"
WORD = re.compile(r"[^\W_]+(?:['’][^\W_]+)?")

# Написания, которые однозначно означают имя помощника.
STRONG = (
    r"[эе]й?л{1,2}[ьо]?[ -]?ф{1,2}[иы]н{1,2}",
    r"[эе]л{1,2}ь?фим",
    r"лилфин",
    r"аль?фин{1,2}",
    r"[ea]l{1,2}[ -]?(?:f{1,2}|ph)(?:i|y|e)n{1,2}",
    r"elf[ -]fin{1,2}",
)
# Похожие написания: учитываются только на краю фразы и после того, как Vosk услышал обращение.
LOOSE = (
    r"[эеаи]?[эеаи]?й?л{1,2}[ьоа]?[ -]?ф[иые]н{1,2}",
    r"[эе]л{1,2}ь?[ -]?ф[иы][нм]?",
    r"[ea]l{1,2}[ -]?(?:f{1,2}|ph)(?:i|y|e|a|o)n{1,2}",
    r"l[ -]?fin{1,2}",
)
# Обычные слова, которые Whisper не должен превращать в имя даже с подсказкой.
NOT_NAME = re.compile(r"\b(эльф\w*|дельфин\w*|элвин\w*|альфа|фильм\w*|финал\w*|финлянд\w*|финск\w*|фен|"
                      r"elf|elves|dolphin\w*|alvin|elvin|final|finland|helen|ellen|eleven|elephant\w*|alfred|elton|finish\w*)\b", re.I)

LEAD = {"эй", "хей", "хэй", "окей", "ок", "слушай", "привет", "hey", "hi", "ok", "okay", "yo"}

BUILTIN = {
    "ru": {"name": "Элфин", "spot": ["эл фин", "эл финн"], "decoys": ["эльф ин", "эльф фин", "элфи", "элвин"],
           "min_conf": 0.6, "sure_conf": 0.7},
    "en": {"name": "Elfin", "spot": ["elfin"], "weak": ["elvin"], "decoys": ["elf fin"],
           "min_conf": 0.6, "sure_conf": 0.9},
}


def _rx(items) -> re.Pattern:
    return re.compile(r"(?<![\w-])(?:" + "|".join(items) + r")(?!\w)", re.I)


def _strs(value) -> list[str]:
    return [v.strip().lower() for v in value if isinstance(v, str) and v.strip()] if isinstance(value, list) else []


def _num(value, default: float) -> float:
    return float(value) if isinstance(value, (int, float)) and not isinstance(value, bool) else default


def _led(words: list[str]) -> bool:
    return not words or (len(words) == 1 and words[0].lower() in LEAD)


def _soft(rest: str) -> str:
    """После запятой фраза продолжается со строчной буквы."""
    first = WORD.match(rest)
    if first and first.group(0).istitle() and first.group(0).split("'")[0] != "I":
        return rest[0].lower() + rest[1:]
    return rest


class Wake:
    def __init__(self, cfg: dict, stops=()) -> None:
        self.name = str(cfg.get("name") or "Elfin")
        self.spot = [s.split() for s in _strs(cfg.get("spot"))]
        self.weak = [s.split() for s in _strs(cfg.get("weak"))]
        self.decoys = _strs(cfg.get("decoys"))
        self.min_conf = _num(cfg.get("min_conf"), 0.6)
        self.sure_conf = _num(cfg.get("sure_conf"), 0.9)
        self.stops = list(stops)
        self.strong = _rx([re.escape(self.name), *(re.escape(v) for v in _strs(cfg.get("variants"))), *STRONG])
        self.loose = _rx([*(re.escape(v) for v in _strs(cfg.get("loose"))), *LOOSE])

    # ---------- текст ----------

    def normalize(self, text: str) -> str:
        """Приводит известные написания имени к одному виду."""
        return self.strong.sub(self.name, text or "")

    def heard(self, text: str) -> bool:
        return bool(self.strong.search(text or ""))

    def _edge(self, text: str):
        for m in self.loose.finditer(text or ""):
            if _led(WORD.findall(text[: m.start()])) or not WORD.search(text[m.end():]):
                return m
        return None

    def tidy(self, text: str) -> str:
        """Ставит обращение в начало: «Эй, Элфин, …» и «…, Элфин?» становятся «Элфин, …»."""
        m = self.strong.search(text or "")
        if not m:
            return text
        before, after = text[: m.start()], text[m.end():]
        lead = _led(WORD.findall(before))
        rest = after.lstrip(" ,.!:;—-")
        if not WORD.search(rest):
            if lead:
                return self.name
            return f"{self.name}, {_soft(before.rstrip(' ,—-'))}{'?' if '?' in after else ''}"
        if lead:
            return f"{self.name}, {_soft(self.normalize(rest))}"
        return self.normalize(text)

    def is_stop(self, text: str) -> bool:
        low = " ".join(w.lower() for w in WORD.findall(text or ""))
        return any(f" {s} " in f" {low} " for s in self.stops)

    # ---------- Vosk ----------

    def grammar(self, model) -> str | None:
        def known(phrase: str) -> bool:
            try:
                return all(model.vosk_model_find_word(w) >= 0 for w in phrase.split())
            except Exception:  # noqa: BLE001
                return True
        spot = [" ".join(s) for s in self.spot if known(" ".join(s))]
        if not spot:
            return None
        extra = [d for d in [*(" ".join(w) for w in self.weak), *self.decoys] if d not in spot and known(d)]
        return json.dumps([*spot, *dict.fromkeys(extra), "[unk]"], ensure_ascii=False)

    def find(self, words: list[dict]):
        """Лучшее совпадение в ограниченном словаре: (уверенность, начало, конец, слабое)."""
        best = None
        for group, weak in ((self.spot, False), (self.weak, True)):
            for seq in group:
                for i in range(len(words) - len(seq) + 1):
                    part = words[i:i + len(seq)]
                    if [w.get("word") for w in part] != seq:
                        continue
                    if any(b["start"] - a["end"] > 0.25 for a, b in zip(part, part[1:])):
                        continue
                    conf = min(float(w.get("conf", 0)) for w in part)
                    if conf >= self.min_conf and (best is None or (not weak, conf) > (not best[3], best[0])):
                        best = (conf, part[0]["start"], part[-1]["end"], weak)
        return best

    def candidate(self, free: list[dict], spotted: list[dict]) -> str:
        """Ответ быстрого распознавания: обычный текст или запрос на подтверждение."""
        text = " ".join(w["word"] for w in free)
        if self.heard(text):
            return self._mark("sure", self.tidy(text), text)
        hit = self.find(spotted)
        if not hit:
            return text
        conf, start, end, weak = hit
        before = [w for w in free if w["end"] <= start + 0.1]
        after = [w for w in free if w["start"] >= end - 0.1]
        # Обращение обычно стоит в начале или в конце фразы.
        edge = not before or not after or start - free[0]["start"] < 0.6
        sure = not weak and edge and conf >= self.sure_conf
        # Без Whisper одного похожего звучания мало.
        return self._mark("sure" if sure else "maybe", text, text)

    @staticmethod
    def _mark(level: str, fallback: str, text: str) -> str:
        return "\t".join([MARK, level, fallback or "-", text or "-"])

    # ---------- Whisper ----------

    def confirm(self, run, level: str, free: str) -> str:
        """run(подсказка или None) -> текст. Возвращает фразу с именем или текст без него."""
        text = run(None)
        if self.heard(text):
            return self.tidy(text)
        m = self._edge(text) if level == "sure" else None
        if m and not NOT_NAME.search(m.group(0)):
            return self.tidy(text[: m.start()] + self.name + text[m.end():])
        if not NOT_NAME.search(text):
            again = run(self.name)
            if self.heard(again):
                return self.tidy(again)
        return text or (free if self.is_stop(free) else "")


def parse(line: str):
    """Разбирает запрос на подтверждение: (уровень, запасной ответ, текст Vosk, хвост)."""
    parts = line.split("\t", 4)
    if len(parts) < 4 or parts[0] != MARK:
        return None
    level, fallback, free = parts[1:4]
    return level, "" if fallback == "-" else fallback, "" if free == "-" else free, parts[4] if len(parts) > 4 else ""


def load(root: Path | None = None, lang: str | None = None) -> Wake | None:
    root = Path(root or os.environ.get("JARVIS_ROOT") or Path(__file__).resolve().parents[2])
    folder = Path(os.environ.get("JARVIS_LOCALES") or root / "locales")
    lang = lang or os.environ.get("JARVIS_LANG") or os.environ.get("JARVIS_STT_LANG") or "ru"
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_-]{0,31}", lang):
        return None
    rec: dict = {}
    for path in (folder / f"{lang}.json", folder / lang / "pack.json"):
        if path.is_file():
            try:
                data = json.loads(path.read_text(encoding="utf-8-sig"))
                rec = data.get("recognition") if isinstance(data.get("recognition"), dict) else {}
            except (OSError, ValueError, AttributeError):
                rec = {}
            break
    cfg = rec.get("wake_detect")
    if not isinstance(cfg, dict):
        cfg = BUILTIN.get(lang)
    if not cfg:
        return None
    return Wake(cfg, _strs(rec.get("stop_words")))
