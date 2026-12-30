from __future__ import annotations

import io
import re
import wave
from pathlib import Path

from .paths import MODELS_DIR
from . import i18n

CODE_FENCE = re.compile(r"```.*?```", re.DOTALL)
MD_MARKS = re.compile(r"[*_`#]+")


def clean_for_speech(text: str) -> str:
    text = CODE_FENCE.sub(lambda _m: i18n.tr(" Подробности кода на экране. "), text)
    text = MD_MARKS.sub("", text)
    text = re.sub(r"\s+", " ", text).strip()
    return text


def split_sentences(text: str) -> list[str]:
    parts = re.split(r"(?<=[.!?…])\s+", text)
    return [p.strip() for p in parts if p.strip()]


class PiperTTS:
    def __init__(self) -> None:
        self.voice = None
        self.sample_rate = 22050
        onnx = MODELS_DIR / "piper" / "ru_RU-denis-medium.onnx"
        cfg = MODELS_DIR / "piper" / "ru_RU-denis-medium.onnx.json"
        if i18n.localized():
            voices = i18n.setting("voice", "voices", [])
            models = [v.get("model") for v in voices if isinstance(v, dict) and str(v.get("id", "")).startswith("piper:")] if isinstance(voices, list) else []
            found = [i18n.active().resolve(m) for m in models if isinstance(m, str) and m]
            if not found:
                return
            onnx = next((m for m in found if m.exists()), found[0])
            cfg = Path(str(onnx) + ".json")
        if onnx.exists() and cfg.exists():
            from piper_tts import PiperVoice

            self.voice = PiperVoice.load(str(onnx), config_path=str(cfg))
            self.sample_rate = getattr(self.voice.config, "sample_rate", 22050)

    def available(self) -> bool:
        return self.voice is not None

    def synthesize_wav_bytes(self, text: str) -> bytes:
        if not self.voice:
            raise RuntimeError("голос Piper не загружен")
        buf = io.BytesIO()
        with wave.open(buf, "wb") as wav_file:
            self.voice.synthesize_wav(clean_for_speech(text), wav_file)
        return buf.getvalue()
