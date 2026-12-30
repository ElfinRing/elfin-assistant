from __future__ import annotations

import json
import sys

# Клиент читает и пишет в UTF-8 независимо от кодировки консоли.
for _stream in (sys.stdin, sys.stdout, sys.stderr):
    if _stream is not None and hasattr(_stream, "reconfigure"):
        _stream.reconfigure(encoding="utf-8", errors="replace")

import numpy as np


def load_classifier(model_dir: str):
    from pathlib import Path

    from speechbrain.inference.speaker import EncoderClassifier
    from speechbrain.utils.fetching import LocalStrategy

    model_path = Path(model_dir)
    hyper = model_path / "hyperparams.yaml"
    text = hyper.read_text(encoding="utf-8")
    local_yaml = model_path / "hyperparams.local.yaml"
    local_yaml.write_text(
        text.replace("pretrained_path: speechbrain/spkrec-ecapa-voxceleb", f"pretrained_path: {json.dumps(model_path.as_posix(), ensure_ascii=False)}"),
        encoding="utf-8",
    )
    return EncoderClassifier.from_hparams(
        source=str(model_path),
        savedir=str(model_path),
        hparams_file="hyperparams.local.yaml",
        run_opts={"device": "cpu"},
        local_strategy=LocalStrategy.COPY,
    )


def embed_audio(classifier, audio: np.ndarray, sr: int) -> list[float]:
    import torch

    wav = torch.tensor(audio, dtype=torch.float32).unsqueeze(0)
    if sr != 16000:
        import torchaudio

        wav = torchaudio.functional.resample(wav, sr, 16000)
    if wav.shape[-1] < 16000:
        wav = torch.nn.functional.pad(wav, (0, 16000 - int(wav.shape[-1])))
    with torch.no_grad():
        emb = classifier.encode_batch(wav).squeeze().cpu().numpy()
    emb = emb / (np.linalg.norm(emb) + 1e-9)
    return emb.astype(float).tolist()


def serve() -> None:
    model_dir = ""
    classifier = None
    sys.stdout.write("READY\n")
    sys.stdout.flush()
    for raw in sys.stdin:
        line = raw.strip()
        if not line:
            continue
        try:
            payload = json.loads(line)
            model_dir = str(payload.get("model_dir") or model_dir)
            if classifier is None:
                classifier = load_classifier(model_dir)
            audio = np.asarray(payload["audio"], dtype=np.float32)
            sr = int(payload.get("sr") or 16000)
            embedding = embed_audio(classifier, audio, sr)
            sys.stdout.write(json.dumps({"ok": True, "embedding": embedding}) + "\n")
        except Exception as exc:
            sys.stdout.write(json.dumps({"ok": False, "error": str(exc)}) + "\n")
        sys.stdout.flush()


def main() -> None:
    if len(sys.argv) > 1 and sys.argv[1] == "--serve":
        serve()
        return
    payload = json.loads(sys.stdin.read())
    audio = np.asarray(payload["audio"], dtype=np.float32)
    sr = int(payload["sr"])
    classifier = load_classifier(payload["model_dir"])
    sys.stdout.write(json.dumps({"embedding": embed_audio(classifier, audio, sr)}))


if __name__ == "__main__":
    main()
