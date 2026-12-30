from __future__ import annotations

import json
import subprocess
import threading
import time
from pathlib import Path

import numpy as np

from .paths import ROOT
from .winproc import hidden_kwargs

SPK_PY = ROOT / ".venv-spk" / "Scripts" / "python.exe"
WORKER = ROOT / "src" / "jarvis_local" / "speaker_worker.py"
MODEL_DIR = ROOT / "models" / "ecapa"
LOG_PATH = ROOT / "logs" / "speaker-worker.err.log"


class SpeakerVerifier:
    def __init__(self) -> None:
        self.available = SPK_PY.exists() and (MODEL_DIR / "embedding_model.ckpt").exists()
        self.last_latency_ms: float | None = None
        self._proc: subprocess.Popen[str] | None = None
        self._lock = threading.Lock()

    def warmup(self) -> bool:
        if not self.available:
            return False
        tone = (0.2 * np.sin(2 * np.pi * 180 * np.arange(32000) / 16000)).astype(np.float32)
        return self.embed(tone) is not None

    def embed(self, audio_f32: np.ndarray, sample_rate: int = 16000) -> list[float] | None:
        if not self.available:
            return None
        t0 = time.perf_counter()
        try:
            with self._lock:
                embedding = self._embed_locked(np.asarray(audio_f32, dtype=np.float32), sample_rate)
        except Exception as exc:
            self._write_log(str(exc))
            self._stop_locked()
            embedding = None
        self.last_latency_ms = (time.perf_counter() - t0) * 1000
        return embedding

    def _embed_locked(self, audio_f32: np.ndarray, sample_rate: int) -> list[float] | None:
        proc = self._ensure_locked()
        if proc is None or proc.stdin is None or proc.stdout is None:
            return None
        payload = {
            "audio": audio_f32.astype(float).tolist(),
            "sr": int(sample_rate),
            "model_dir": str(MODEL_DIR),
        }
        proc.stdin.write(json.dumps(payload) + "\n")
        proc.stdin.flush()
        line = proc.stdout.readline()
        if not line:
            raise RuntimeError("проверка голоса остановилась")
        data = json.loads(line)
        if not data.get("ok"):
            raise RuntimeError(str(data.get("error") or "проверка голоса не удалась"))
        embedding = data.get("embedding")
        return embedding if isinstance(embedding, list) else None

    def _ensure_locked(self) -> subprocess.Popen[str] | None:
        if self._proc is not None and self._proc.poll() is None:
            return self._proc
        LOG_PATH.parent.mkdir(parents=True, exist_ok=True)
        err = open(LOG_PATH, "a", encoding="utf-8")
        proc = subprocess.Popen(
            [str(SPK_PY), str(WORKER), "--serve"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=err,
            text=True,
            encoding="utf-8",
            errors="replace",
            bufsize=1,
            **hidden_kwargs(),
        )
        ready = proc.stdout.readline() if proc.stdout is not None else ""
        if ready.strip() != "READY":
            proc.kill()
            self._write_log(f"speaker worker не готов: {ready!r}")
            return None
        self._proc = proc
        return proc

    def _stop_locked(self) -> None:
        proc = self._proc
        self._proc = None
        if proc is None:
            return
        try:
            proc.kill()
        except Exception:
            pass

    def _write_log(self, text: str) -> None:
        LOG_PATH.parent.mkdir(parents=True, exist_ok=True)
        with LOG_PATH.open("a", encoding="utf-8") as fh:
            fh.write(text.rstrip() + "\n")

    @staticmethod
    def cosine(a: list[float], b: list[float]) -> float:
        va = np.asarray(a, dtype=np.float32)
        vb = np.asarray(b, dtype=np.float32)
        na = np.linalg.norm(va)
        nb = np.linalg.norm(vb)
        if na == 0 or nb == 0:
            return 0.0
        return float(np.dot(va, vb) / (na * nb))

    @staticmethod
    def focus_speech(audio_f32: np.ndarray, sample_rate: int = 16000) -> np.ndarray:
        audio = np.asarray(audio_f32, dtype=np.float32).reshape(-1)
        if audio.size == 0:
            return audio
        frame = max(1, int(0.025 * sample_rate))
        hop = max(1, int(0.010 * sample_rate))
        pad = int(0.08 * sample_rate)
        keep = np.zeros(audio.size, dtype=bool)
        last = max(1, audio.size - frame + 1)
        for start in range(0, last, hop):
            segment = audio[start : start + frame]
            peak = float(np.max(np.abs(segment))) if segment.size else 0.0
            rms = float(np.sqrt(np.mean(np.square(segment)))) if segment.size else 0.0
            if peak >= 0.02 or rms >= 0.008:
                left = max(0, start - pad)
                right = min(audio.size, start + frame + pad)
                keep[left:right] = True
        focused = audio[keep] if np.any(keep) else audio
        if focused.size < sample_rate:
            repeats = int(np.ceil(sample_rate / max(focused.size, 1)))
            focused = np.tile(focused, repeats)[:sample_rate]
        return focused.astype(np.float32)

    def verify(self, audio_f32: np.ndarray, profile: dict) -> dict:
        if not profile.get("embedding") or profile.get("threshold") is None:
            return {"ok": False, "reason": "no_profile"}
        audio = np.asarray(audio_f32, dtype=np.float32).reshape(-1)
        if audio.size < 8000:
            return {"ok": False, "reason": "repeat"}
        peak = float(np.max(np.abs(audio))) if audio.size else 0.0
        if peak > 0.995 or peak < 0.02:
            return {"ok": False, "reason": "repeat"}
        focused = self.focus_speech(audio)
        if focused.size < 8000:
            return {"ok": False, "reason": "repeat"}
        candidates = [focused]
        if audio.size >= 16000:
            candidates.append(audio)
        best_score = None
        best_emb = None
        for clip in candidates:
            emb = self.embed(clip)
            if not emb:
                continue
            score = self.cosine(emb, profile["embedding"])
            if best_score is None or score > best_score:
                best_score = score
                best_emb = emb
        if best_score is None or best_emb is None:
            return {"ok": False, "reason": "verifier_unavailable"}
        # На этом микрофоне обычная речь владельца часто даёт 0.47–0.69, порог 0.55 отсекает живые фразы.
        threshold = min(float(profile["threshold"]), 0.45)
        if best_score < threshold:
            return {"ok": False, "reason": "reject", "score": best_score}
        return {"ok": True, "score": best_score, "embedding": best_emb}
