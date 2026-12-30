from __future__ import annotations

import json
import sqlite3
import time
import uuid

from .paths import MEMORY_DIR


class LearningStore:
    def __init__(self) -> None:
        MEMORY_DIR.mkdir(parents=True, exist_ok=True)
        self.conn = sqlite3.connect(MEMORY_DIR / "learning.sqlite", check_same_thread=False)
        self.conn.row_factory = sqlite3.Row
        self.conn.executescript(
            """
            CREATE TABLE IF NOT EXISTS lessons (
              id TEXT PRIMARY KEY,
              project TEXT,
              condition TEXT,
              expected TEXT,
              exceptions TEXT,
              source TEXT,
              version INTEGER,
              status TEXT,
              created_at REAL
            );
            CREATE TABLE IF NOT EXISTS skills (
              id TEXT PRIMARY KEY,
              name TEXT,
              version INTEGER,
              status TEXT,
              manifest TEXT,
              sha256 TEXT
            );
            """
        )
        self.conn.commit()

    def preview_rule(self, text: str, project: str) -> dict:
        return {
            "project": project,
            "condition": text,
            "expected": text,
            "exceptions": "",
            "scope": project or "общее",
        }

    def confirm_rule(self, preview: dict, source: str = "владелец") -> str:
        lid = str(uuid.uuid4())
        self.conn.execute(
            "INSERT INTO lessons VALUES (?,?,?,?,?,?,?,?,?)",
            (lid, preview["project"], preview["condition"], preview["expected"], preview.get("exceptions", ""), source, 1, "active", time.time()),
        )
        self.conn.commit()
        return lid

    def relevant(self, query: str, project: str) -> list[dict]:
        rows = self.conn.execute(
            "SELECT * FROM lessons WHERE status='active' AND project IN (?, 'общее') AND COALESCE(source, '') != 'опыт'",
            (project,),
        ).fetchall()
        q = query.lower()
        return [dict(r) for r in rows if any(tok in (r["condition"] or "").lower() for tok in q.split() if len(tok) > 3)][:5]

    def disable(self, lesson_id: str) -> None:
        self.conn.execute("UPDATE lessons SET status='disabled' WHERE id=?", (lesson_id,))
        self.conn.commit()

    def list_lessons(self) -> list[dict]:
        rows = self.conn.execute("SELECT * FROM lessons ORDER BY created_at DESC").fetchall()
        return [dict(r) for r in rows]
