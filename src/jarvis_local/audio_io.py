from __future__ import annotations

import io
import wave

import numpy as np


def list_devices() -> list[dict]:
    try:
        import sounddevice as sd

        devices = sd.query_devices()
        result = []
        for i, dev in enumerate(devices):
            result.append(
                {
                    "index": i,
                    "name": dev["name"],
                    "inputs": int(dev["max_input_channels"]),
                    "outputs": int(dev["max_output_channels"]),
                }
            )
        return result
    except Exception as exc:
        return [{"error": str(exc)}]


def play_wav_bytes(data: bytes, on_level=None, should_stop=None) -> None:
    import time

    import sounddevice as sd

    with wave.open(io.BytesIO(data), "rb") as wf:
        rate = wf.getframerate()
        frames = wf.readframes(wf.getnframes())
        audio = np.frombuffer(frames, dtype=np.int16).astype(np.float32) / 32768.0
        sd.play(audio, rate)
        if on_level is None and should_stop is None:
            sd.wait()
            return
        hop = max(int(rate * 0.05), 1)
        pos = 0
        while pos < len(audio):
            if should_stop is not None and should_stop():
                sd.stop()
                break
            chunk = audio[pos : pos + hop]
            if on_level is not None and len(chunk):
                rms = float(np.sqrt(np.mean(chunk * chunk)))
                on_level(min(1.0, rms * 4.2))
            pos += hop
            time.sleep(hop / float(rate))
        sd.wait()
        if on_level is not None:
            on_level(0.0)


def record_seconds(seconds: float, samplerate: int = 16000) -> np.ndarray:
    import sounddevice as sd

    frames = int(seconds * samplerate)
    audio = sd.rec(frames, samplerate=samplerate, channels=1, dtype="float32")
    sd.wait()
    return audio.reshape(-1)
