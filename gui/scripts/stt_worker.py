from __future__ import annotations

import os
import sys
from pathlib import Path

# Клиент читает и пишет в UTF-8 независимо от кодировки консоли.
for _stream in (sys.stdin, sys.stdout, sys.stderr):
    if _stream is not None and hasattr(_stream, "reconfigure"):
        _stream.reconfigure(encoding="utf-8", errors="replace")

from faster_whisper import WhisperModel

sys.path.append(str(Path(__file__).resolve().parents[2] / "src" / "jarvis_local"))
import wake as wakeword  # noqa: E402

WAKE = wakeword.load()

# Язык задаёт языковой пакет; неизвестный модели код включает автоопределение.
LANGUAGE = os.environ.get("JARVIS_STT_LANG") or "ru"


def pick_language(model: WhisperModel) -> None:
    global LANGUAGE
    if LANGUAGE != "ru" and LANGUAGE not in model.supported_languages:
        LANGUAGE = None


def transcribe(model: WhisperModel, wav: Path, hotword: str | None = None) -> str:
    segments, _info = model.transcribe(str(wav), language=LANGUAGE, vad_filter=True, hotwords=hotword)
    text = " ".join(seg.text.strip() for seg in segments).strip()
    if not text:
        segments, _info = model.transcribe(str(wav), language=LANGUAGE, vad_filter=False, hotwords=hotword)
        text = " ".join(seg.text.strip() for seg in segments).strip()
    return " ".join(text.replace("\n", " ").split())


def recognize(model: WhisperModel, wav: Path, hint: str = "") -> str:
    """Обычное распознавание или подтверждение обращения, которое расслышал Vosk."""
    if WAKE is None:
        return transcribe(model, wav)
    asked = wakeword.parse(hint)
    if asked:
        level, _fallback, free, _rest = asked
        return WAKE.confirm(lambda hot: transcribe(model, wav, hot), level, free)
    return WAKE.normalize(transcribe(model, wav))


def main() -> None:
    if len(sys.argv) < 2:
        raise SystemExit("usage: stt_worker.py MODEL_DIR")
    model = WhisperModel(sys.argv[1], device="cpu", compute_type="int8")
    pick_language(model)
    sys.stdout.write("READY\n")
    sys.stdout.flush()
    for line in sys.stdin:
        wav = line.strip()
        if not wav or wav == "QUIT":
            break
        try:
            asked = wakeword.parse(wav)
            text = recognize(model, Path(asked[3]), wav) if asked else recognize(model, Path(wav))
            sys.stdout.write(text + "\n")
        except Exception as err:  # noqa: BLE001
            sys.stdout.write("ERR " + str(err).replace("\n", " ") + "\n")
        sys.stdout.flush()


if __name__ == "__main__":
    main()
