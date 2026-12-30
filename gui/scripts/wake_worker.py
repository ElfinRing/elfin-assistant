from __future__ import annotations

import sys
from pathlib import Path

# Клиент читает и пишет в UTF-8 независимо от кодировки консоли.
for _stream in (sys.stdin, sys.stdout, sys.stderr):
    if _stream is not None and hasattr(_stream, "reconfigure"):
        _stream.reconfigure(encoding="utf-8", errors="replace")

sys.path.append(str(Path(__file__).resolve().parents[2] / "src" / "jarvis_local"))
from native_path import load_native  # noqa: E402

from vosk import KaldiRecognizer, Model, SetLogLevel
import json
import wave


import wake as wakeword  # noqa: E402


def recognize(model: Model, rate: int, pcm: bytes, grammar: str | None = None) -> list[dict]:
    rec = KaldiRecognizer(model, rate, grammar) if grammar else KaldiRecognizer(model, rate)
    rec.SetWords(True)
    words: list[dict] = []
    for i in range(0, len(pcm), 8000):
        if rec.AcceptWaveform(pcm[i:i + 8000]):
            words += json.loads(rec.Result()).get("result", [])
    return words + json.loads(rec.FinalResult()).get("result", [])


def transcribe(model: Model, wav: Path, wake=None, grammar: str | None = None) -> str:
    with wave.open(str(wav), "rb") as fh:
        rate, pcm = fh.getframerate(), fh.readframes(fh.getnframes())
    free = recognize(model, rate, pcm)
    if wake is None:
        return " ".join(w["word"] for w in free)
    spotted = recognize(model, rate, pcm, grammar) if grammar and free else []
    return wake.candidate(free, spotted)


def main() -> None:
    if len(sys.argv) < 2:
        raise SystemExit("usage: wake_worker.py MODEL_DIR")
    SetLogLevel(-1)
    model = load_native(sys.argv[1], Model)
    wake = wakeword.load()
    grammar = wake.grammar(model) if wake else None
    sys.stdout.write("READY\n")
    sys.stdout.flush()
    for line in sys.stdin:
        wav = line.strip()
        if not wav or wav == "QUIT":
            break
        try:
            text = transcribe(model, Path(wav), wake, grammar)
            sys.stdout.write(text + "\n")
        except Exception as err:  # noqa: BLE001
            sys.stdout.write("ERR " + str(err).replace("\n", " ") + "\n")
        sys.stdout.flush()


if __name__ == "__main__":
    main()
