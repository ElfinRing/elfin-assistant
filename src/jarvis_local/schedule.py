from __future__ import annotations

import sqlite3
import threading
import time
import uuid
from datetime import datetime, timedelta, timezone

try:
    from zoneinfo import ZoneInfo
except Exception:  # pragma: no cover
    ZoneInfo = None

from .paths import ROOT

DB = ROOT / "runtime" / "schedule.sqlite"


class Scheduler:
    def __init__(self, tz_name: str = "Europe/Minsk") -> None:
        DB.parent.mkdir(parents=True, exist_ok=True)
        try:
            self.tz = ZoneInfo(tz_name) if ZoneInfo else timezone(timedelta(hours=3))
        except Exception:
            self.tz = timezone(timedelta(hours=3))
        self._lock = threading.RLock()
        self.conn = sqlite3.connect(DB, check_same_thread=False)
        self.conn.row_factory = sqlite3.Row
        self.conn.execute(
            """
            CREATE TABLE IF NOT EXISTS rules (
              id TEXT PRIMARY KEY,
              name TEXT,
              kind TEXT,
              spec TEXT,
              tz TEXT,
              next_utc REAL,
              status TEXT,
              run_when_locked INTEGER,
              revision INTEGER
            )
            """
        )
        self.conn.execute(
            "CREATE TABLE IF NOT EXISTS fires (key TEXT PRIMARY KEY, rule_id TEXT, planned_utc REAL, fired_utc REAL, status TEXT)"
        )
        self.conn.commit()

    def add_once(self, name: str, when_local: datetime, run_when_locked: bool = True) -> dict:
        if when_local.tzinfo is None:
            when_local = when_local.replace(tzinfo=self.tz)
        rid = str(uuid.uuid4())
        nxt = when_local.astimezone(timezone.utc).timestamp()
        with self._lock:
            self.conn.execute(
                "INSERT INTO rules VALUES (?,?,?,?,?,?,?,?,?)",
                (rid, name, "once", when_local.isoformat(), str(self.tz), nxt, "draft", 1 if run_when_locked else 0, 1),
            )
            self.conn.commit()
        return {"id": rid, "next_utc": nxt, "status": "draft"}

    def enable(self, rule_id: str) -> None:
        with self._lock:
            self.conn.execute("UPDATE rules SET status='active' WHERE id=?", (rule_id,))
            self.conn.commit()

    def pause(self, rule_id: str) -> dict:
        with self._lock:
            row = self.conn.execute("SELECT id FROM rules WHERE id=?", (rule_id,)).fetchone()
            if not row:
                return {"ok": False, "detail": "правило не найдено"}
            self.conn.execute("UPDATE rules SET status='paused' WHERE id=?", (rule_id,))
            self.conn.commit()
            return {"ok": True, "detail": "правило на паузе"}

    def disable(self, rule_id: str) -> dict:
        with self._lock:
            row = self.conn.execute("SELECT id FROM rules WHERE id=?", (rule_id,)).fetchone()
            if not row:
                return {"ok": False, "detail": "правило не найдено"}
            self.conn.execute("UPDATE rules SET status='disabled' WHERE id=?", (rule_id,))
            self.conn.commit()
            return {"ok": True, "detail": "правило отключено"}

    def list_rules(self) -> list[dict]:
        with self._lock:
            return [dict(r) for r in self.conn.execute("SELECT * FROM rules ORDER BY next_utc").fetchall()]

    def list_fires(self, limit: int = 50) -> list[dict]:
        with self._lock:
            rows = self.conn.execute("SELECT * FROM fires ORDER BY fired_utc DESC LIMIT ?", (limit,)).fetchall()
            return [dict(r) for r in rows]

    def preview_next(self, rule_id: str, n: int = 5) -> list[str]:
        with self._lock:
            row = self.conn.execute("SELECT * FROM rules WHERE id=?", (rule_id,)).fetchone()
        if not row:
            return []
        if row["kind"] == "once":
            dt = datetime.fromtimestamp(row["next_utc"], timezone.utc).astimezone(self.tz)
            return [dt.isoformat()]
        return []

    def due(self, now: float | None = None) -> list[dict]:
        now = now or time.time()
        with self._lock:
            rows = self.conn.execute("SELECT * FROM rules WHERE status='active' AND next_utc<=?", (now,)).fetchall()
            fired = []
            for row in rows:
                key = f"{row['id']}:{int(row['next_utc'])}"
                exists = self.conn.execute("SELECT key FROM fires WHERE key=?", (key,)).fetchone()
                if exists:
                    continue
                self.conn.execute(
                    "INSERT INTO fires VALUES (?,?,?,?,?)",
                    (key, row["id"], row["next_utc"], now, "queued"),
                )
                if row["kind"] == "once":
                    self.conn.execute("UPDATE rules SET status='done' WHERE id=?", (row["id"],))
                fired.append(dict(row))
            self.conn.commit()
            return fired
