from __future__ import annotations

import json
import os
import re
import sqlite3
import time
import uuid
from pathlib import Path

from .paths import MEMORY_DIR
from . import i18n

SCHEMA = """
CREATE TABLE IF NOT EXISTS facts (
  id TEXT PRIMARY KEY,
  owner TEXT NOT NULL,
  project TEXT NOT NULL,
  category TEXT NOT NULL,
  text TEXT NOT NULL,
  source TEXT NOT NULL,
  created_at REAL NOT NULL,
  updated_at REAL NOT NULL,
  expires_at REAL,
  status TEXT NOT NULL
);
CREATE VIRTUAL TABLE IF NOT EXISTS facts_fts USING fts5(id, text, project, category);
CREATE TABLE IF NOT EXISTS vectors (
  id TEXT PRIMARY KEY,
  dim INTEGER NOT NULL,
  blob BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS meta (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
"""


def _dpapi_protect(data: bytes) -> bytes:
    import ctypes
    from ctypes import wintypes

    class DATA_BLOB(ctypes.Structure):
        _fields_ = [("cbData", wintypes.DWORD), ("pbData", ctypes.POINTER(ctypes.c_char))]

    crypt32 = ctypes.windll.crypt32
    kernel32 = ctypes.windll.kernel32
    in_blob = DATA_BLOB(len(data), ctypes.cast(ctypes.create_string_buffer(data, len(data)), ctypes.POINTER(ctypes.c_char)))
    out_blob = DATA_BLOB()
    if not crypt32.CryptProtectData(ctypes.byref(in_blob), None, None, None, None, 0, ctypes.byref(out_blob)):
        raise OSError("CryptProtectData failed")
    try:
        return ctypes.string_at(out_blob.pbData, out_blob.cbData)
    finally:
        kernel32.LocalFree(out_blob.pbData)


def _dpapi_unprotect(data: bytes) -> bytes:
    import ctypes
    from ctypes import wintypes

    class DATA_BLOB(ctypes.Structure):
        _fields_ = [("cbData", wintypes.DWORD), ("pbData", ctypes.POINTER(ctypes.c_char))]

    crypt32 = ctypes.windll.crypt32
    kernel32 = ctypes.windll.kernel32
    in_blob = DATA_BLOB(len(data), ctypes.cast(ctypes.create_string_buffer(data, len(data)), ctypes.POINTER(ctypes.c_char)))
    out_blob = DATA_BLOB()
    if not crypt32.CryptUnprotectData(ctypes.byref(in_blob), None, None, None, None, 0, ctypes.byref(out_blob)):
        raise OSError("CryptUnprotectData failed")
    try:
        return ctypes.string_at(out_blob.pbData, out_blob.cbData)
    finally:
        kernel32.LocalFree(out_blob.pbData)


class MemoryStore:
    def __init__(self, owner: str | None = None, private_mode: bool = False) -> None:
        MEMORY_DIR.mkdir(parents=True, exist_ok=True)
        self.owner = owner or os.environ.get("USERNAME", "user")
        self.private_mode = private_mode
        self.db_path = MEMORY_DIR / "memory.sqlite"
        self.key_path = MEMORY_DIR / "memory.key.dpapi"
        self._embedder = None
        self._ensure_key()
        self.conn = sqlite3.connect(self.db_path, check_same_thread=False)
        self._lock = __import__("threading").RLock()
        self.conn.row_factory = sqlite3.Row
        self.conn.executescript(SCHEMA)
        self.conn.execute("INSERT OR IGNORE INTO meta(key, value) VALUES('schema', '1')")
        self.conn.execute("INSERT OR IGNORE INTO meta(key, value) VALUES('paused', '0')")
        self.conn.commit()
        self.paused = self._paused_flag()

    def _ensure_key(self) -> None:
        if self.key_path.exists():
            _dpapi_unprotect(self.key_path.read_bytes())
            return
        secret = os.urandom(32)
        self.key_path.write_bytes(_dpapi_protect(secret))

    def _embed(self, text: str) -> list[float] | None:
        if self._embedder is False:
            return None
        if self._embedder is None:
            try:
                from fastembed import TextEmbedding

                self._embedder = TextEmbedding(model_name="sentence-transformers/paraphrase-multilingual-MiniLM-L12-v2")
            except Exception:
                self._embedder = False
                return None
        vec = list(self._embedder.embed([text]))[0]
        return [float(x) for x in vec]

    def _paused_flag(self) -> bool:
        row = self.conn.execute("SELECT value FROM meta WHERE key='paused'").fetchone()
        return bool(row and str(row[0]) == "1")

    def set_paused(self, paused: bool) -> dict:
        self.paused = bool(paused)
        self.conn.execute("INSERT OR REPLACE INTO meta(key, value) VALUES('paused', ?)", ("1" if self.paused else "0",))
        self.conn.commit()
        return {"ok": True, "paused": self.paused, "detail": "память на паузе" if self.paused else "память снова пишется"}

    def remember(self, text: str, project: str = "общее", category: str = "факт", source: str = "команда") -> dict:
        if self.private_mode:
            return {"ok": False, "detail": "приватный режим: запись отключена"}
        if self.paused:
            return {"ok": False, "detail": "память на паузе"}
        text = text.strip()
        if not text:
            return {"ok": False, "detail": "пустой факт"}
        lowered = text.lower()
        if any(x in lowered for x in ("пароль", "token", "api key", "код подтверждения")) or i18n.mentions(lowered, "secret_words"):
            return {"ok": False, "detail": "секреты в память не сохраняются"}
        existing = self.search(text, project=project, limit=3)
        for item in existing:
            if item["text"].strip().lower() == lowered:
                return {"ok": True, "detail": "такой факт уже есть", "id": item["id"], "duplicate": True}
        fact_id = str(uuid.uuid4())
        now = time.time()
        self.conn.execute(
            "INSERT INTO facts(id, owner, project, category, text, source, created_at, updated_at, expires_at, status) VALUES (?,?,?,?,?,?,?,?,?,?)",
            (fact_id, self.owner, project, category, text, source, now, now, None, "active"),
        )
        self.conn.execute("INSERT INTO facts_fts(id, text, project, category) VALUES (?,?,?,?)", (fact_id, text, project, category))
        vec = self._embed(text)
        if vec:
            self.conn.execute("INSERT INTO vectors(id, dim, blob) VALUES (?,?,?)", (fact_id, len(vec), json.dumps(vec).encode("utf-8")))
        self.conn.commit()
        return {"ok": True, "detail": "запомнил", "id": fact_id}

    def _fts_query(self, query: str) -> str:
        tokens = re.findall(i18n.word_re(r"[0-9A-Za-zА-Яа-яЁё]+"), query)
        stop = {"какую", "какой", "какие", "мы", "для", "что", "это", "как", "ли", "в", "на", "и", "с", "по"} | i18n.common()
        kept = [t for t in tokens if t.lower() not in stop and len(t) > 1]
        if not kept:
            kept = tokens or ["факт"]
        return " OR ".join(kept)

    def search(self, query: str, project: str | None = None, limit: int = 5) -> list[dict]:
        if self.private_mode or self.paused:
            return []
        items: list[dict] = []
        try:
            rows = self.conn.execute(
                "SELECT f.* FROM facts_fts fts JOIN facts f ON f.id = fts.id WHERE facts_fts MATCH ? AND f.status='active' AND f.owner=?",
                (self._fts_query(query), self.owner),
            ).fetchall()
            items = [dict(r) for r in rows]
        except sqlite3.OperationalError:
            items = []
        if project:
            items = [i for i in items if i["project"] in {project, "общее"}]
        if len(items) < limit:
            like = f"%{query}%"
            extra = self.conn.execute(
                "SELECT * FROM facts WHERE status='active' AND owner=? AND text LIKE ?",
                (self.owner, like),
            ).fetchall()
            seen = {i["id"] for i in items}
            for row in extra:
                if row["id"] in seen:
                    continue
                if project and row["project"] not in {project, "общее"}:
                    continue
                items.append(dict(row))
        vec = self._embed(query)
        if vec:
            scored = []
            for item in items:
                scored.append((self._cosine_for(item["id"], vec), item))
            # also scan remaining active facts of this owner for semantic hits
            all_rows = self.conn.execute(
                "SELECT * FROM facts WHERE status='active' AND owner=?",
                (self.owner,),
            ).fetchall()
            known = {i["id"] for i in items}
            for row in all_rows:
                if row["id"] in known:
                    continue
                if project and row["project"] not in {project, "общее"}:
                    continue
                score = self._cosine_for(row["id"], vec)
                if score >= 0.45:
                    scored.append((score, dict(row)))
            scored.sort(key=lambda x: x[0], reverse=True)
            items = [item for _score, item in scored]
        return items[:limit]

    def _cosine_for(self, fact_id: str, query_vec: list[float]) -> float:
        row = self.conn.execute("SELECT blob FROM vectors WHERE id=?", (fact_id,)).fetchone()
        if not row:
            return 0.0
        vec = json.loads(row["blob"].decode("utf-8"))
        dot = sum(a * b for a, b in zip(query_vec, vec))
        na = sum(a * a for a in query_vec) ** 0.5
        nb = sum(b * b for b in vec) ** 0.5
        if na == 0 or nb == 0:
            return 0.0
        return dot / (na * nb)

    def forget(self, fact_id: str) -> dict:
        self.conn.execute("UPDATE facts SET status='deleted', updated_at=? WHERE id=? AND owner=?", (time.time(), fact_id, self.owner))
        self.conn.execute("DELETE FROM facts_fts WHERE id=?", (fact_id,))
        self.conn.execute("DELETE FROM vectors WHERE id=?", (fact_id,))
        self.conn.commit()
        return {"ok": True, "detail": "факт удалён"}

    def update(self, fact_id: str, text: str) -> dict:
        self.conn.execute("UPDATE facts SET text=?, updated_at=? WHERE id=? AND owner=?", (text, time.time(), fact_id, self.owner))
        self.conn.execute("DELETE FROM facts_fts WHERE id=?", (fact_id,))
        row = self.conn.execute("SELECT project, category FROM facts WHERE id=?", (fact_id,)).fetchone()
        if row:
            self.conn.execute("INSERT INTO facts_fts(id, text, project, category) VALUES (?,?,?,?)", (fact_id, text, row["project"], row["category"]))
        vec = self._embed(text)
        self.conn.execute("DELETE FROM vectors WHERE id=?", (fact_id,))
        if vec:
            self.conn.execute("INSERT INTO vectors(id, dim, blob) VALUES (?,?,?)", (fact_id, len(vec), json.dumps(vec).encode("utf-8")))
        self.conn.commit()
        return {"ok": True, "detail": "факт обновлён"}

    def list_facts(self, project: str | None = None) -> list[dict]:
        if project:
            rows = self.conn.execute(
                "SELECT * FROM facts WHERE owner=? AND status='active' AND project=? ORDER BY updated_at DESC",
                (self.owner, project),
            ).fetchall()
        else:
            rows = self.conn.execute(
                "SELECT * FROM facts WHERE owner=? AND status='active' ORDER BY updated_at DESC",
                (self.owner,),
            ).fetchall()
        return [dict(r) for r in rows]
