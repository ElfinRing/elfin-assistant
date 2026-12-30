"""Слушает микрофон, пока Элфин думает или говорит, и сообщает о перебивании."""

from __future__ import annotations

import base64
import json
import os
import sys
import tempfile
import uuid
import wave
from pathlib import Path

# Клиент читает и пишет в UTF-8 независимо от кодировки консоли.
for _stream in (sys.stdin, sys.stdout, sys.stderr):
    if _stream is not None and hasattr(_stream, "reconfigure"):
        _stream.reconfigure(encoding="utf-8", errors="replace")

import numpy as np

ROOT = Path(os.environ.get("JARVIS_ROOT") or Path(__file__).resolve().parents[2])
sys.path.insert(0, str(ROOT / "src"))

from jarvis_local.native_path import load_native  # noqa: E402
from jarvis_local import i18n  # noqa: E402
from jarvis_local.duplex import FRAME, RATE, Listener, SileroVad, quick_backchannel, use_language  # noqa: E402


class Recognizer:
    def __init__(self, model) -> None:
        from vosk import KaldiRecognizer

        self.rec = KaldiRecognizer(model, RATE)
        self.done: list[str] = []

    def feed(self, pcm: bytes) -> str:
        if self.rec.AcceptWaveform(pcm):
            self.done.append(json.loads(self.rec.Result()).get("text", ""))
            return " ".join(self.done).strip()
        return " ".join([*self.done, json.loads(self.rec.PartialResult()).get("partial", "")]).strip()

    def final(self) -> str:
        return " ".join([*self.done, json.loads(self.rec.FinalResult()).get("text", "")]).strip()


def send(obj: dict) -> None:
    sys.stdout.buffer.write((json.dumps(obj, ensure_ascii=False) + "\n").encode("utf-8"))
    sys.stdout.buffer.flush()


def decode(raw: str) -> np.ndarray:
    return np.frombuffer(base64.b64decode(raw), dtype="<i2").astype("float32") / 32768.0


def save(audio: np.ndarray) -> str:
    peak = float(np.max(np.abs(audio))) if len(audio) else 0.0
    if 0.002 <= peak < 0.55:
        audio = audio * min(24.0, 0.72 / peak)
    path = os.path.join(tempfile.gettempdir(), f"elfin-rs-listen-{uuid.uuid4()}.wav")
    with wave.open(path, "wb") as fh:
        fh.setnchannels(1)
        fh.setsampwidth(2)
        fh.setframerate(RATE)
        fh.writeframes((np.clip(audio, -1, 1) * 32767).astype("<i2").tobytes())
    return path


def main() -> None:
    from vosk import Model, SetLogLevel

    i18n.activate(os.environ.get("JARVIS_LANG") or i18n.SOURCE)
    use_language()
    SetLogLevel(-1)
    model = load_native(sys.argv[1], Model)
    listener = Listener(SileroVad(), lambda: Recognizer(model))
    armed = False
    mic = np.zeros(0, "float32")
    ref = np.zeros(0, "float32")
    last: dict = {}
    sys.stdout.buffer.write(b"READY\n")
    sys.stdout.buffer.flush()
    for raw in sys.stdin.buffer:
        try:
            msg = json.loads(raw)
        except ValueError:
            continue
        cmd = msg.get("cmd")
        if cmd == "quit":
            break
        if cmd == "arm":
            armed = True
            listener.strict = bool(msg.get("strict"))
            listener.said = ""
            listener.reset()
            mic = ref = np.zeros(0, "float32")
        elif cmd == "disarm":
            armed = False
            listener.reset()
        elif cmd == "said":
            listener.said = str(msg.get("text") or "")
        elif cmd == "classify":
            kind, text = listener.verdict(str(msg.get("text") or ""), last.get("text", ""), bool(last.get("committed")),
                                          bool(last.get("playing")), int(last.get("voiced_ms", 0)))
            send({"event": "verdict", "id": msg.get("id"), "kind": kind, "text": text})
        elif cmd == "audio" and armed:
            m = decode(msg.get("mic", ""))
            r = decode(msg.get("ref", ""))
            r = np.pad(r, (0, max(0, len(m) - len(r))))[: len(m)]
            mic = np.concatenate([mic, m])
            ref = np.concatenate([ref, r])
            while armed and len(mic) >= FRAME:
                events = listener.feed(mic[:FRAME], ref[:FRAME])
                mic, ref = mic[FRAME:], ref[FRAME:]
                for ev in events:
                    if ev["event"] == "end":
                        audio = ev.pop("audio")
                        # Пустой текст сразу возвращает решение по быстрому распознаванию.
                        quick = quick_backchannel(ev["text"], ev["committed"], ev["voiced_ms"])
                        ev["wav"] = "" if quick else save(audio)
                        last = dict(ev)
                        armed = False
                    ev["gen"] = msg.get("gen")
                    send(ev)


if __name__ == "__main__":
    main()
