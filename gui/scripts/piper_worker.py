"""Синтез речи голосом Piper из языкового пакета. Протокол тот же, что у silero_worker.py."""

from __future__ import annotations

import io
import json
import os
import re
import sys
import wave
from pathlib import Path

for _stream in (sys.stdin, sys.stdout, sys.stderr):
    if _stream is not None and hasattr(_stream, "reconfigure"):
        _stream.reconfigure(encoding="utf-8", errors="replace")

ROOT = Path(os.environ.get("JARVIS_ROOT") or Path(__file__).resolve().parents[2])
sys.path.insert(0, str(ROOT / "src"))

from jarvis_local import i18n  # noqa: E402

URL = re.compile(r"https?://([^/\s]+)\S*")
# Выразительность: (разброс шума, разброс длительностей, множитель длительности).
MOOD = {"calm": (0.55, 0.6, 1.04), "normal": (0.667, 0.8, 1.0), "lively": (0.75, 0.9, 0.97), "vivid": (0.85, 1.0, 0.95)}


def prepare(text: str, table: dict) -> str:
    text = URL.sub(lambda m: m.group(1), text)
    text = text.replace("’", "'").replace("—", ", ").replace("–", ", ").replace("→", ", ").replace("_", " ")
    for key in sorted(table, key=len, reverse=True):
        if not key or not isinstance(table[key], str):
            continue
        left = r"(?<!\w)" if key[0].isalnum() else ""
        right = r"(?!\w)" if key[-1].isalnum() else ""
        text = re.sub(left + re.escape(key) + right, lambda _m, v=table[key]: f" {v} ", text, flags=re.I)
    return " ".join(text.split())


def config(style: dict, base: float, speaker_id):
    from piper_tts import SynthesisConfig

    try:
        rate = max(-10, min(10, int(style.get("rate") or 0)))
    except (TypeError, ValueError):
        rate = 0
    noise, width, mood = MOOD.get(str(style.get("emotion")), MOOD["normal"])
    speed = max(0.6, min(1.6, 1.0 + rate * 0.08))
    return SynthesisConfig(speaker_id=speaker_id, length_scale=base * mood / speed, noise_scale=noise, noise_w_scale=width)


def synthesize(voice, text: str, out: Path, cfg) -> None:
    if not any(c.isalnum() for c in text):
        raise ValueError("nothing to speak")
    buf = io.BytesIO()
    with wave.open(buf, "wb") as fh:
        voice.synthesize_wav(text, fh, syn_config=cfg)
    data = buf.getvalue()
    if len(data) < 1000:
        raise ValueError("empty audio")
    out.write_bytes(data)


def main() -> None:
    from piper_tts import PiperVoice

    i18n.activate(os.environ.get("JARVIS_LANG") or i18n.SOURCE)
    pack = i18n.active()
    model = Path(os.environ["JARVIS_TTS_MODEL"])
    table = pack.voice.get("pronunciation") if isinstance(pack.voice.get("pronunciation"), dict) else {}
    entry = next((v for v in pack.voice.get("voices") or [] if isinstance(v, dict) and v.get("model")
                  and pack.resolve(v["model"]) == model), {})
    base = float(entry.get("length_scale") or 1.0)
    speaker_id = entry.get("speaker_id") if isinstance(entry.get("speaker_id"), int) else None
    voice = PiperVoice.load(str(model), config_path=str(model) + ".json")
    print("READY", flush=True)
    for data in sys.stdin.buffer:
        line = data.decode("utf-8", "replace").strip()
        if not line:
            continue
        if line == "QUIT":
            break
        try:
            payload = json.loads(line)
            style = payload.get("style") if isinstance(payload.get("style"), dict) else {}
            text = prepare(str(payload.get("text") or ""), table)
            synthesize(voice, text, Path(str(payload.get("out") or "")), config(style, base, speaker_id))
            before = 200 if style.get("gap") else 0
            after = 0 if style.get("last") else 180
            print(f"OK styled {before} {after} q=0 e=0 x=0 t=piper", flush=True)
        except Exception as exc:  # noqa: BLE001
            message = " ".join(str(exc).split()) or type(exc).__name__
            sys.stdout.buffer.write(f"ERR {message}\n".encode("utf-8"))
            sys.stdout.buffer.flush()


if __name__ == "__main__":
    main()
