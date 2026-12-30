from __future__ import annotations

import json
import os
import sys
import warnings
from pathlib import Path

# Клиент читает и пишет в UTF-8 независимо от кодировки консоли.
for _stream in (sys.stdin, sys.stdout, sys.stderr):
    if _stream is not None and hasattr(_stream, "reconfigure"):
        _stream.reconfigure(encoding="utf-8", errors="replace")

import numpy as np
import soundfile as sf
import torch

from speech_text import normalize, plan, speakable

SPEAKERS = ("aidar", "baya", "kseniya", "xenia", "eugene")
RATE = 48000


def root_dir() -> Path:
    env = os.environ.get("JARVIS_ROOT")
    if env:
        return Path(env)
    return Path(__file__).resolve().parents[2]


def model_path() -> Path:
    chosen = os.environ.get("JARVIS_TTS_MODEL")
    if chosen and Path(chosen).is_file():
        return Path(chosen)
    folder = root_dir() / "models" / "silero"
    for name in ("v5_6_ru.pt", "v5_ru.pt", "v4_ru.pt"):
        path = folder / name
        if path.exists():
            return path
    raise FileNotFoundError("не найдена модель Silero")


def load_model():
    torch.set_num_threads(4)
    # Файловый объект обходит ограничение torch на нелатинские пути.
    importer = torch.package.PackageImporter(open(model_path(), "rb"))
    model = importer.load_pickle("tts_models", "model")
    model.to(torch.device("cpu"))
    return model


def _numpy(audio):
    return audio.detach().cpu().numpy() if hasattr(audio, "detach") else audio


def plain(model, text: str, speaker: str):
    kwargs = {
        "text": text,
        "speaker": speaker,
        "sample_rate": RATE,
    }
    try:
        audio = model.apply_tts(**kwargs, put_accent=True, put_yo=True)
    except TypeError:
        audio = model.apply_tts(**kwargs)
    return _numpy(audio)


def supports_style(model) -> bool:
    """Разметку звёздочками понимает только v5_6_ru."""
    packages = getattr(model, "packages", None) or []
    return bool(packages) and hasattr(packages[0], "parse_focus_from_text")


def yo_fixer(model):
    """Возвращает «ё» заранее: иначе модель теряет выделение на таком слове."""
    accentor = getattr(model.packages[0], "accentor", None)
    if accentor is None:
        return None

    def fix(text: str) -> str:
        low = text.lower()
        out = accentor(low, put_stress=True, put_stress_homo=True, put_yo=True, put_yo_homo=True,
                       stress_single_vowel=True).replace("+", "")
        return out if out.replace("ё", "е") == low.replace("ё", "е") else text

    return fix


def trim(wav, keep_ms: int = 60):
    """Убирает лишнюю тишину модели в конце фразы: паузу задаёт разметка."""
    loud = np.flatnonzero(np.abs(wav) > 0.004)
    if not len(loud):
        return wav
    end = min(len(wav), int(loud[-1]) + RATE * keep_ms // 1000)
    out = np.array(wav[:end], dtype="float32")
    fade = min(len(out), RATE // 100)
    out[len(out) - fade:] *= np.linspace(1.0, 0.0, fade, dtype="float32")
    return out


def styled(model, text: str, speaker: str, style: dict):
    markup = plan(text, style, yo_fixer(model))
    with warnings.catch_warnings():
        warnings.simplefilter("ignore")
        audio = model.apply_tts(ssml_text=markup["ssml"], speaker=speaker, sample_rate=RATE, put_accent=True,
                                put_yo=True, type_str=markup["types"], intensity=markup["intensity"])
    wav = _numpy(audio)
    if len(wav) < RATE // 20 or not np.isfinite(wav).all() or float(np.abs(wav).max()) < 0.01:
        raise ValueError("пустой звук по разметке")
    return trim(wav), markup


def synthesize(model, text: str, speaker: str, out: Path, style: dict | None = None) -> str:
    """Пишет фразу в файл и возвращает ответ окну.

    Без `style` — прежний синтез. С ним — интонация; при любой ошибке разметки
    фраза звучит обычным текстом, а ответ «OK plain» оставляет темп проигрывателю.
    """
    if os.environ.get("JARVIS_LANG", "ru") != "ru":
        # Нерусская модель Silero из языкового пакета: русская нормализация к ней не применяется.
        if not any(c.isalnum() for c in text):
            raise ValueError("нечего озвучивать")
        out.parent.mkdir(parents=True, exist_ok=True)
        sf.write(str(out), plain(model, text, speaker), RATE)
        return "OK plain" if style is not None else "OK"
    speaker = speaker if speaker in SPEAKERS else "aidar"
    text = normalize(text)
    if not speakable(text):
        raise ValueError("нечего озвучивать")
    wav, reply = None, "OK"
    if style is not None:
        reply = "OK plain"
        if isinstance(style, dict) and supports_style(model):
            try:
                wav, markup = styled(model, text, speaker, style)
                m = markup["marks"]
                reply = (f"OK styled {markup['before']} {markup['after']} "
                         f"q={m['focus']} e={m['emph']} x={m['excl']} t={markup['types']}")
            except Exception:
                wav = None
    if wav is None:
        wav = plain(model, text, speaker)
    out.parent.mkdir(parents=True, exist_ok=True)
    sf.write(str(out), wav, RATE)
    return reply


def main() -> None:
    model = load_model()
    try:
        # Первый синтез медленный: прогреваем модель заранее.
        model.apply_tts(text="Привет.", speaker="aidar", sample_rate=RATE)
        if supports_style(model):
            styled(model, "Да. Ты готов?", "aidar", {})
            styled(model, "Это важно.", "aidar", {})
    except Exception:
        pass
    print("READY", flush=True)
    for data in sys.stdin.buffer:
        line = data.decode("utf-8", "replace").strip()
        if not line:
            continue
        if line == "QUIT":
            break
        try:
            payload = json.loads(line)
            text = str(payload.get("text") or "").strip()
            speaker = str(payload.get("speaker") or "aidar")
            out = Path(str(payload.get("out") or ""))
            if not text or not out:
                raise ValueError("пустой текст или путь")
            reply = synthesize(model, text, speaker, out, payload.get("style"))
            print(reply, flush=True)
        except Exception as exc:
            message = " ".join(str(exc).split()) or type(exc).__name__
            sys.stdout.buffer.write(f"ERR {message}\n".encode("utf-8"))
            sys.stdout.buffer.flush()


if __name__ == "__main__":
    main()
