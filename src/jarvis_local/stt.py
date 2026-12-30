from __future__ import annotations

import json
from pathlib import Path

import numpy as np

from .native_path import load_native
from .paths import MODELS_DIR
from . import i18n, wake


class VoskWake:
    def __init__(self) -> None:
        self.model = None
        self.recognizer = None
        model_dir = MODELS_DIR / "vosk" / "vosk-model-small-ru-0.22"
        if i18n.localized():
            if not i18n.setting("recognition", "vosk_model"):
                return
            model_dir = i18n.model_path("recognition", "vosk_model", model_dir)
        try:
            from vosk import KaldiRecognizer, Model, SetLogLevel

            SetLogLevel(-1)
            self.model = load_native(model_dir, Model)
            self.recognizer = KaldiRecognizer(self.model, 16000)
            self.recognizer.SetWords(True)
        except Exception:
            self.model = None

    def available(self) -> bool:
        return self.recognizer is not None

    def vocab_has_jarvis(self) -> bool:
        if self.model is not None and hasattr(self.model, "vosk_model_find_word"):
            return any(self.model.vosk_model_find_word(w) >= 0 for w in i18n.wake_words())
        graph = MODELS_DIR / "vosk" / "vosk-model-small-ru-0.22" / "graph" / "words.txt"
        if graph.exists():
            text = graph.read_text(encoding="utf-8", errors="ignore").lower()
            return "элфин" in text or "elfin" in text
        # У small-ru нет words.txt: проверяем фактическое распознавание позже отдельным тестом.
        return False

    def accept(self, pcm16: bytes) -> str:
        if not self.recognizer:
            return ""
        if self.recognizer.AcceptWaveform(pcm16):
            data = json.loads(self.recognizer.Result())
            return (data.get("text") or "").strip()
        data = json.loads(self.recognizer.PartialResult())
        return (data.get("partial") or "").strip()


class WhisperSTT:
    def __init__(self) -> None:
        self.model = None
        model_dir = i18n.model_path("recognition", "whisper_model", MODELS_DIR / "whisper" / "faster-whisper-small")
        try:
            from faster_whisper import WhisperModel

            path = str(model_dir if model_dir.exists() else "small")
            self.model = WhisperModel(path, device="cpu", compute_type="int8")
        except Exception:
            self.model = None

    def available(self) -> bool:
        return self.model is not None

    def transcribe(self, audio_f32: np.ndarray, language: str = "ru") -> str:
        if not self.model:
            return ""
        segments, _info = self.model.transcribe(audio_f32, language=language, vad_filter=True)
        text = " ".join(seg.text.strip() for seg in segments).strip()
        name = wake.load(lang=i18n.current())
        return name.normalize(text) if name else text
