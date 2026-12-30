from __future__ import annotations

import json
import sqlite3
import time
import uuid

from .paths import ROOT

DB = ROOT / "runtime" / "macros.sqlite"
ALLOWED_STEPS = {"say", "open", "focus", "click", "type", "keys", "wait", "agent"}


class MacroStore:
    def __init__(self) -> None:
        DB.parent.mkdir(parents=True, exist_ok=True)
        self.conn = sqlite3.connect(DB, check_same_thread=False)
        self.conn.row_factory = sqlite3.Row
        self.conn.execute(
            """
            CREATE TABLE IF NOT EXISTS macros (
              id TEXT PRIMARY KEY,
              name TEXT NOT NULL,
              phrase TEXT NOT NULL,
              steps TEXT NOT NULL,
              status TEXT NOT NULL,
              created_at REAL NOT NULL
            )
            """
        )
        self.conn.commit()

    def list(self) -> list[dict]:
        return [dict(r) for r in self.conn.execute("SELECT * FROM macros ORDER BY created_at DESC").fetchall()]

    def match(self, text: str) -> dict | None:
        lowered = text.strip().lower()
        for item in self.list():
            if item["status"] != "active":
                continue
            phrase = (item["phrase"] or "").strip().lower()
            if phrase and (lowered == phrase or lowered.endswith(phrase) or phrase in lowered):
                item["steps"] = json.loads(item["steps"])
                return item
        return None

    def create_draft(self, name: str, phrase: str, steps: list[dict]) -> dict:
        clean = []
        for step in steps:
            kind = str(step.get("do") or "")
            if kind not in ALLOWED_STEPS:
                return {"ok": False, "detail": f"шаг не разрешён: {kind}"}
            clean.append({"do": kind, "value": str(step.get("value") or ""), "pause_ms": int(step.get("pause_ms") or 0)})
        mid = str(uuid.uuid4())
        self.conn.execute(
            "INSERT INTO macros VALUES (?,?,?,?,?,?)",
            (mid, name.strip(), phrase.strip().lower(), json.dumps(clean, ensure_ascii=False), "draft", time.time()),
        )
        self.conn.commit()
        return {"ok": True, "id": mid, "status": "draft"}

    def activate(self, macro_id: str) -> dict:
        row = self.conn.execute("SELECT id FROM macros WHERE id=?", (macro_id,)).fetchone()
        if not row:
            return {"ok": False, "detail": "команда не найдена"}
        self.conn.execute("UPDATE macros SET status='active' WHERE id=?", (macro_id,))
        self.conn.commit()
        return {"ok": True, "detail": "команда включена"}

    def disable(self, macro_id: str) -> dict:
        self.conn.execute("UPDATE macros SET status='disabled' WHERE id=?", (macro_id,))
        self.conn.commit()
        return {"ok": True, "detail": "команда отключена"}
