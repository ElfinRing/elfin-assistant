"""Локальные эмбеддинги на CPU для поиска ранних ходов диалога по смыслу."""

from __future__ import annotations

import hashlib
import os
import re
import threading
from pathlib import Path

import numpy as np

from .paths import MODELS_DIR

MODEL_NAME = "multilingual-e5-small"
MODEL_DIR = MODELS_DIR / "embeddings" / MODEL_NAME
# Симметричная приставка e5 лучше ловит перефраз в коротких репликах.
PREFIX = "query: "
MAX_TOKENS = 192
CHUNK = 450
MAX_CHUNKS = 12
# Шкала близости e5 сжата: несвязанные реплики дают около 0.77, связанные 0.80–0.90.
FLOOR = 0.78
SPREAD = 0.05


class Embedder:
    """intfloat/multilingual-e5-small в формате ONNX (int8), только CPU."""

    name = MODEL_NAME + ":int8:1"

    def __init__(self, folder: Path = MODEL_DIR) -> None:
        self.folder = Path(folder)
        self._lock = threading.Lock()
        self._session = None
        self._tokenizer = None
        self._inputs: list[str] = []
        self.failed = False

    def present(self) -> bool:
        return not self.failed and (self.folder / "model.onnx").is_file() and (self.folder / "tokenizer.json").is_file()

    @property
    def ready(self) -> bool:
        return self._session is not None

    def load(self) -> bool:
        with self._lock:
            if self._session is not None:
                return True
            if not self.present():
                return False
            try:
                import onnxruntime as ort
                from tokenizers import Tokenizer

                tok = Tokenizer.from_file(str(self.folder / "tokenizer.json"))
                tok.enable_truncation(MAX_TOKENS)
                tok.enable_padding(pad_id=tok.token_to_id("<pad>") or 1, pad_token="<pad>")
                opts = ort.SessionOptions()
                opts.intra_op_num_threads = 4
                opts.inter_op_num_threads = 1
                opts.log_severity_level = 3
                session = ort.InferenceSession(str(self.folder / "model.onnx"), opts, providers=["CPUExecutionProvider"])
                self._inputs = [i.name for i in session.get_inputs()]
                self._tokenizer = tok
                self._session = session
            except Exception:
                self.failed = True
                return False
        try:
            self.encode(["привет"])  # первый прогон заметно медленнее следующих
        except Exception:
            self._session, self.failed = None, True
            return False
        return True

    def encode(self, texts: list[str]) -> np.ndarray:
        if not self.load():
            raise RuntimeError("модель эмбеддингов недоступна")
        out = []
        for i in range(0, len(texts), 8):
            batch = self._tokenizer.encode_batch([PREFIX + t for t in texts[i:i + 8]])
            ids = np.array([e.ids for e in batch], dtype=np.int64)
            mask = np.array([e.attention_mask for e in batch], dtype=np.int64)
            feed = {"input_ids": ids, "attention_mask": mask, "token_type_ids": np.zeros_like(ids)}
            hidden = self._session.run(None, {k: feed[k] for k in self._inputs})[0]
            weight = mask[..., None].astype(np.float32)
            vec = (hidden * weight).sum(axis=1) / np.maximum(weight.sum(axis=1), 1.0)
            out.append(vec / np.maximum(np.linalg.norm(vec, axis=1, keepdims=True), 1e-9))
        return np.concatenate(out).astype(np.float32) if out else np.zeros((0, 384), np.float32)


def chunks(text: str, size: int = CHUNK) -> list[str]:
    """Режет текст по границам предложений на куски, которые помещаются в модель."""
    out, cur = [], ""
    for piece in re.split(r"(?<=[.!?])\s+|\n+", text or ""):
        piece = " ".join(piece.split())
        while len(piece) > size:
            cut = piece.rfind(" ", 0, size)
            cut = cut if cut > size // 2 else size
            if cur:
                out.append(cur)
                cur = ""
            out.append(piece[:cut])
            piece = piece[cut:].strip()
        if not piece:
            continue
        if cur and len(cur) + len(piece) + 1 > size:
            out.append(cur)
            cur = piece
        else:
            cur = f"{cur} {piece}".strip()
    if cur:
        out.append(cur)
    return out


def key(text: str) -> str:
    return hashlib.sha1(text.encode("utf-8")).hexdigest()[:20]


def save_cache(path: Path, model: str, vectors: dict[str, np.ndarray]) -> None:
    if not vectors:
        path.unlink(missing_ok=True)
        return
    path.parent.mkdir(parents=True, exist_ok=True)
    keys = list(vectors)
    tmp = path.with_suffix(".tmp")
    with tmp.open("wb") as fh:
        np.savez(fh, model=np.array(model), keys=np.array(keys), vecs=np.stack([vectors[k] for k in keys]).astype(np.float16))
    os.replace(tmp, path)


def load_cache(path: Path, model: str) -> dict[str, np.ndarray]:
    try:
        with np.load(path, allow_pickle=False) as data:
            if str(data["model"]) != model:
                return {}
            return {str(k): v for k, v in zip(data["keys"], data["vecs"].astype(np.float32))}
    except Exception:
        return {}
