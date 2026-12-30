"""Перебивание голосом: Silero VAD, защита от эха и разбор реплик поверх ответа."""

from __future__ import annotations

import re
from collections import deque
from dataclasses import dataclass, field

import numpy as np

RATE = 16000
FRAME = 512
FRAME_MS = 32


def rms(x: np.ndarray) -> float:
    return float(np.sqrt(np.mean(np.square(x)))) if len(x) else 0.0


# ---------- Разбор реплики ----------

BACKCHANNEL = set(
    "угу угум ага агась да ну м мхм мгм хм хмм мм ммм эм ээ э а о ого ох ах ух вау ок окей океюшки хорошо ладно ясно понятно "
    "понял поняла поняли верно точно конечно конечно ага так именно слушаю интересно круто класс отлично здорово супер "
    "продолжай дальше говори давай разумеется естественно безусловно согласен согласна логично справедливо неплохо "
    "замечательно прекрасно отлично здорово есть принято принято ясно допустим возможно наверное наверняка пожалуй "
    "yeah yes yep ok okay mhm hmm uh huh right sure cool nice".split()
)
FILLER = set("а ну и э ээ эм м вот это слушай слышь короче блин ой".split())
STOP = {"стоп", "остановись", "останови", "хватит", "замолчи", "замолкни", "прекрати", "отмена", "отбой", "достаточно", "тихо", "помолчи", "stop"}
HOLD = {"стой", "постой", "подожди", "подождите", "погоди", "погоди-ка", "погодите", "секунду", "секундочку", "минуту", "минутку", "момент", "wait", "обожди"}
TAKE = {"нет", "неа", "не", "почему", "зачем", "как", "что", "какой", "какая", "какое", "какие", "где", "когда", "кто", "сколько",
        "куда", "откуда", "можно", "можешь", "расскажи", "скажи", "объясни", "покажи", "уточни", "уточню", "добавь", "лучше",
        "вместо", "короче", "покороче", "подробнее", "повтори", "извини", "прости", "кстати", "слушай", "давай", "нет-нет", "no", "what", "why"}
# С таких слов начинается уточнение, даже когда Элфин ждёт обращения по имени.
CLARIFY = {"нет", "неа", "почему", "зачем", "уточни", "уточню", "уточнение", "покороче", "подробнее", "добавь", "расскажи",
           "объясни", "скажи", "покажи", "повтори", "лучше", "вместо", "можешь", "сколько", "какой", "какая", "какое", "какие",
           "когда", "где", "кто", "куда"}
WAKE = re.compile(r"\b([эе]й?л{1,2}[ьо]?[ -]?ф[иы][нм]н?|[ea]l{1,2}[ -]?(?:f{1,2}|ph)[iye]n{1,2})\b")
HALLUCINATIONS = ("субтитр", "продолжение следует", "спасибо за просмотр", "редактор субтитров", "подписывайтесь", "dimatorzok")


SOFT = {"все", "уже", "пожалуйста", "одну", "один", "на", "минуточку"}
LEAD = {"теперь", "еще", "тогда", "да", "хорошо"}
QUICK = {"угу", "ага", "да", "ну", "мгм", "мхм", "хм", "понятно", "ясно"}
EARLY = {"нет", "неа"}
WORD_RE = r"[a-zа-я0-9]+"
_BUILTIN = {k: set(globals()[k]) for k in ("BACKCHANNEL", "FILLER", "STOP", "HOLD", "TAKE", "CLARIFY", "SOFT", "LEAD", "QUICK", "EARLY")}
_BUILTIN_WAKE, _BUILTIN_HALL = WAKE, HALLUCINATIONS


def use_language() -> None:
    """Добавляет слова перебивания из активного языкового пакета."""
    global WAKE, HALLUCINATIONS, WORD_RE
    from . import i18n

    table = i18n.setting("recognition", "duplex", {}) if i18n.localized() else {}
    table = table if isinstance(table, dict) else {}

    def get(key):
        v = table.get(key)
        return {w.lower() for w in v if isinstance(w, str) and w.strip()} if isinstance(v, list) else set()

    for name, base in _BUILTIN.items():
        globals()[name] = base | get(name.lower())
    WAKE, HALLUCINATIONS, WORD_RE = _BUILTIN_WAKE, _BUILTIN_HALL, r"[a-zа-я0-9]+"
    if i18n.localized():
        STOP.update(w for w in i18n.words("recognition", "stop_words") if " " not in w)
        extra = "|".join(re.escape(w) for w in i18n.wake_words())
        WAKE = re.compile(rf"{_BUILTIN_WAKE.pattern}|(?<!\w)(?:{extra})(?!\w)")
        HALLUCINATIONS = (*_BUILTIN_HALL, *sorted(get("hallucinations")))
        WORD_RE = i18n.word_re(WORD_RE)


def words(text: str) -> list[str]:
    text = (text or "").lower().replace("ё", "е")
    text = re.sub(r"\b(угу|ага|да|ну|м|хм|мм|ок)[- ](?=(угу|ага|да|ну|м|хм|мм|гу|гу)\b)", r"\1 ", text)
    text = text.replace("угу-угу", "угу угу").replace("м-м", "мм").replace("м-гм", "мгм")
    return re.findall(WORD_RE, text)


def _is_backchannel(w: str) -> bool:
    return w in BACKCHANNEL or bool(re.fullmatch(r"(м+|хм+|мхм+|мгм+|у+г+у+|а+г+а+|э+м*|о+|а{2,}|ну+|да+)", w))


def is_echo_text(text: str, said: str) -> bool:
    """Микрофон расслышал слова самого Элфина."""
    heard = words(text)
    if not heard or not said:
        return False
    own = {w[:5] for w in words(said)}
    if len(heard) < 3:
        return all(w[:5] in own and len(w) > 3 and w not in STOP | HOLD | TAKE and not _is_backchannel(w) for w in heard)
    return sum(w[:5] in own for w in heard) / len(heard) >= 0.7


def classify(text: str, said: str = "", strict: bool = False) -> str:
    """Итог реплики поверх ответа: take, stop, hold, backchannel, echo, noise или ignore."""
    low = (text or "").lower()
    if any(h in low for h in HALLUCINATIONS):
        return "noise"
    woke = bool(WAKE.search(low))
    ws = words(WAKE.sub(" ", low))
    if not ws:
        return "hold" if woke else "noise"
    if not woke and is_echo_text(text, said):
        return "echo"
    question = "?" in low
    core = [w for w in ws if w not in FILLER and w not in SOFT] or ws
    if all(w in STOP or w in HOLD for w in core) and len(ws) <= 5:
        return "stop" if any(w in STOP for w in core) else "hold"
    if not woke and len(ws) <= 4 and all(_is_backchannel(w) or w in FILLER for w in ws):
        if not (question and len(ws) > 1 and ws[0] in {"а", "и"} and ws[-1] not in {"да", "ну"}):
            return "backchannel"
    if strict and not woke:
        head = next((w for w in core if w not in LEAD), core[0])
        explicit = ws[0] in STOP | HOLD | CLARIFY or head in STOP | HOLD | CLARIFY
        if not explicit and not (question and len(ws) >= 2):
            return "ignore"
    return "take"


def quick_backchannel(text: str, committed: bool, voiced_ms: int) -> bool:
    """Короткое однозначное поддакивание можно пропустить без точного распознавания."""
    ws = words(text)
    return not committed and voiced_ms <= 1200 and 0 < len(ws) <= 3 and all(
        w in QUICK for w in ws) and ws[-1] != "ну"


def takes_floor_early(text: str, said: str = "", strict: bool = False) -> bool:
    """По промежуточному распознаванию уже ясно, что человек забирает слово."""
    low = (text or "").lower()
    if WAKE.search(low):
        return True
    ws = words(low)
    if not ws or is_echo_text(text, said):
        return False
    core = [w for w in ws if w not in FILLER]
    if not core:
        return False
    own = {w[:5] for w in words(said)}
    if len(ws) < 3 and own and all(w[:5] in own for w in ws):
        return False
    if core[0] in STOP | HOLD or core[0] in EARLY:
        return True
    if strict:
        return len(ws) >= 2 and core[0] in CLARIFY and core[0] not in {"где", "когда", "кто", "куда", "лучше"}
    content = [w for w in core if not _is_backchannel(w)]
    if len(content) >= 2:
        return True
    return len(ws) >= 2 and core[0] in TAKE and len(content) >= 1 and core[0] != "давай"


# ---------- VAD и эхо ----------


class SileroVad:
    """Потоковый Silero VAD на модели из комплекта faster-whisper."""

    def __init__(self) -> None:
        from faster_whisper.vad import get_vad_model

        self.session = get_vad_model().session
        self.reset()

    def reset(self) -> None:
        self.h = np.zeros((1, 1, 128), dtype="float32")
        self.c = np.zeros((1, 1, 128), dtype="float32")
        self.ctx = np.zeros(64, dtype="float32")

    def __call__(self, frame: np.ndarray) -> float:
        x = np.concatenate([self.ctx, frame]).astype("float32")[None, :]
        out, self.h, self.c = self.session.run(None, {"input": x, "h": self.h, "c": self.c})
        self.ctx = frame[-64:].copy()
        return float(np.asarray(out).reshape(-1)[0])


class EchoGate:
    """Объясняется ли звук в микрофоне тем, что только что сыграли колонки."""

    WINDOW = 20   # ~640 мс
    LAG = 22      # задержка до ~700 мс

    def __init__(self, coupling: float = 0.03) -> None:
        self.coupling = coupling
        self.learned = 0
        self.mic: deque[float] = deque(maxlen=self.WINDOW)
        self.ref: deque[float] = deque(maxlen=self.WINDOW + self.LAG)
        self.similarity = 0.0
        self.ratio = 0.0
        # Кадры, в которых колонки играли, а микрофон оставался тихим.
        self.quiet = 0
        self.played = 0

    def reset(self) -> None:
        self.mic.clear()
        self.ref.clear()

    def push(self, mic: float, ref: float) -> None:
        self.mic.append(mic)
        self.ref.append(ref)
        if ref > 0.004:
            self.played += 1

    def recent_ref(self) -> float:
        tail = list(self.ref)[-self.LAG:]
        return max(tail) if tail else 0.0

    def active(self) -> bool:
        return self.recent_ref() > 0.004

    def correlate(self) -> float:
        m = np.asarray(self.mic, dtype="float32")
        r = np.asarray(self.ref, dtype="float32")
        if len(m) < 12 or len(r) < len(m) or m.std() < 1e-6:
            return 0.0
        m = np.log(m + 1e-4)
        r = np.log(r + 1e-3)
        mz = (m - m.mean()) / (m.std() + 1e-6)
        segs = np.lib.stride_tricks.sliding_window_view(r, len(m))
        std = segs.std(axis=1)
        sims = ((segs - segs.mean(axis=1, keepdims=True)) * mz).mean(axis=1) / (std + 1e-6)
        sims[std < 0.05] = 0.0
        return float(max(0.0, sims.max()))

    def excess(self, level: float, noise: float) -> float:
        """Во сколько раз микрофон громче ожидаемого эха. 0 — это эхо."""
        tail = np.asarray(list(self.ref)[-self.LAG:], dtype="float32")
        ref_level = float(np.percentile(tail, 90)) if len(tail) else 0.0
        if ref_level < 0.004:
            return 99.0
        m = np.asarray(self.mic, dtype="float32")
        mic_level = float(np.percentile(m[-8:], 75))
        ratio = max(0.0, mic_level - noise) / ref_level
        self.similarity = sim = self.correlate()
        self.ratio = ratio
        fresh = self.learned < 15
        if self.played > 6 and level <= self.coupling * ref_level * 1.8 and (level < max(noise * 2, 0.0012) or ratio < self.coupling * 0.5):
            self.quiet += 1
            if self.quiet > 30 and self.coupling > 0.03:
                # Эха давно не слышно: завышенная оценка утечки опускается.
                self.coupling = max(0.03, self.coupling * 0.95)
        # По короткому отрезку голос человека легко принять за эхо. Громкое эхо распознаётся
        # по совпадению текста, после чего raise_floor поднимает оценку утечки.
        limit = self.coupling * (3.0 if fresh else 2.2)
        if ratio > limit and level > self.coupling * ref_level * 1.8:
            return ratio / self.coupling
        if mic_level > noise * 2 and len(m) >= 12 and (sim >= 0.45 or ratio <= self.coupling):
            self.coupling = float(np.clip(0.97 * self.coupling + 0.03 * max(ratio, 0.004), 0.004, 1.5))
            self.learned += 1
        return 0.0

    def raise_floor(self) -> None:
        """Ложное срабатывание оказалось эхом: поднимаем оценку утечки."""
        self.coupling = min(1.5, max(self.coupling * 1.6 + 0.01, self.ratio))
        self.quiet = 0


# ---------- Сегментация ----------


@dataclass
class Config:
    idle_threshold: float = 0.6
    idle_min_ms: int = 160
    play_threshold: float = 0.8
    play_min_ms: int = 300
    loud_min_ms: int = 160
    clean_min_ms: int = 128   # эха почти нет, например в наушниках
    keep_threshold: float = 0.35
    end_ms: int = 800
    short_end_ms: int = 550
    preroll_ms: int = 700
    max_s: float = 15.0
    floor: float = 0.0012


@dataclass
class Listener:
    vad: object
    recognizer: object = None   # фабрика: () -> объект с feed(pcm)->str и final()->str
    cfg: Config = field(default_factory=Config)

    def __post_init__(self) -> None:
        self.echo = EchoGate()
        self.noise = 0.0003
        self.gain = 4.0
        self.said = ""
        self.strict = False
        self.reset()

    def reset(self) -> None:
        self.pre: deque[np.ndarray] = deque(maxlen=self.cfg.preroll_ms // FRAME_MS)
        self.run = 0
        self.gap = 0
        self.clip: list[np.ndarray] | None = None
        self.voiced = 0
        self.silence = 0
        self.committed = False
        self.over_play = False
        self.rec = None
        self.partial = ""
        self.peak = 0.0
        self.still = 0
        self.echo.reset()
        if hasattr(self.vad, "reset"):
            self.vad.reset()

    def _pcm(self, x: np.ndarray) -> bytes:
        g = min(20.0, max(1.0, 0.5 / max(self.peak, 1e-3)))
        return (np.clip(x * g, -1, 1) * 32767).astype("<i2").tobytes()

    def feed(self, mic: np.ndarray, ref: np.ndarray | None = None) -> list[dict]:
        level = rms(mic)
        self.echo.push(level, rms(ref) if ref is not None else 0.0)
        playing = self.echo.active()
        # Тихий микрофон подтягиваем до уровня, привычного модели.
        target = float(np.clip(0.05 / max(level, 1e-4), 1.0, 16.0))
        self.gain = target if target < self.gain else self.gain * 0.98 + target * 0.02
        prob = self.vad(np.clip(mic * self.gain, -1, 1).astype("float32"))
        # После долгой тишины состояние VAD «засыпает» и пропускает короткие слова.
        self.still = self.still + 1 if prob < 0.2 and level < max(self.cfg.floor, self.noise * 3.5) else 0
        if self.still >= 30 and self.clip is None:
            self.still = 0
            if hasattr(self.vad, "reset"):
                self.vad.reset()
        if self.clip is None:
            return self._wait(mic, level, prob, playing)
        return self._collect(mic, level, prob)

    def _wait(self, mic, level, prob, playing) -> list[dict]:
        cfg = self.cfg
        self.pre.append(mic)
        base = max(cfg.floor, self.noise * 3.5)
        if playing:
            excess = self.echo.excess(level, self.noise)
            speech = prob >= cfg.play_threshold and level > base * 2.5 and excess > 0
            # Явно громкий голос поверх эха узнаём быстрее, чтобы не терять короткое «нет».
            need = cfg.loud_min_ms if excess > 6 else cfg.play_min_ms
            if excess > 6 and self.echo.quiet >= 30:
                need = cfg.clean_min_ms
        else:
            speech = prob >= cfg.idle_threshold and level > base
            need = cfg.idle_min_ms
            if prob < 0.3:
                self.noise = 0.98 * self.noise + 0.02 * min(level, 0.01)
        if speech:
            self.run += 1
            self.gap = 0
        elif self.run:
            self.gap += 1
            if self.gap > 3:
                self.run = 0
        if self.run * FRAME_MS < need:
            return []
        self.clip = list(self.pre)
        self.voiced, self.silence, self.run = self.run, 0, 0
        self.committed, self.over_play, self.partial = False, playing, ""
        audio = np.concatenate(self.clip)
        self.peak = float(np.max(np.abs(audio)))
        self.rec = self.recognizer() if self.recognizer else None
        events = [{"event": "onset", "playing": playing}]
        events += self._hear(audio)
        return events

    def _hear(self, audio: np.ndarray) -> list[dict]:
        if self.rec is None:
            return []
        self.partial = self.rec.feed(self._pcm(audio)) or self.partial
        if not self.committed and self.partial and takes_floor_early(self.partial, self.said if self.over_play else "", self.strict):
            self.committed = True
            return [{"event": "commit"}]
        return []

    def _collect(self, mic, level, prob) -> list[dict]:
        cfg = self.cfg
        self.clip.append(mic)
        self.peak = max(self.peak, float(np.max(np.abs(mic))))
        keep = max(cfg.floor * 0.6, self.noise * 2)
        if self.echo.active():
            # Озвучка может продолжаться: её эхо не продлевает реплику.
            keep = max(keep, self.echo.coupling * self.echo.recent_ref() * 1.5)
        if prob >= cfg.keep_threshold and level > keep:
            self.voiced += 1
            self.silence = 0
        else:
            self.silence += 1
        events = self._hear(mic)
        end = cfg.end_ms if self.committed or self.voiced * FRAME_MS > 900 else cfg.short_end_ms
        if self.silence * FRAME_MS >= end or len(self.clip) * FRAME_MS >= cfg.max_s * 1000:
            audio = np.concatenate(self.clip)
            text = (self.rec.final() if self.rec is not None else "") or self.partial
            events.append({"event": "end", "audio": audio, "text": text, "committed": self.committed,
                           "voiced_ms": self.voiced * FRAME_MS, "playing": self.over_play})
            self.pre.clear()
            self.clip, self.rec, self.run, self.committed = None, None, 0, False
            self.echo.reset()
        return events

    def verdict(self, text: str, fallback: str, committed: bool, playing: bool, voiced_ms: int) -> tuple[str, str]:
        said = self.said if playing else ""
        kind = classify(text, said, self.strict)
        if kind == "noise" and fallback:
            alt = classify(fallback, said, self.strict)
            if alt != "noise":
                text, kind = fallback, alt
        if kind == "take" and not committed and voiced_ms < 250 and len(words(text)) < 2 and words(text)[0] not in TAKE:
            kind = "noise"
        if kind == "echo":
            self.echo.raise_floor()
        elif kind == "noise" and playing and not committed:
            self.echo.coupling = min(1.5, self.echo.coupling * 1.6)
            self.echo.quiet = 0
        if committed and kind in {"backchannel", "echo", "noise", "ignore"}:
            # Ответ уже остановлен: ждём продолжения.
            kind = "hold"
        return kind, text
