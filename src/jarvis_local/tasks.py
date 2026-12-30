from __future__ import annotations

import json
import sqlite3
import threading
import time
import uuid
from pathlib import Path

from .paths import ROOT

DB = ROOT / "runtime" / "tasks.sqlite"

ALLOWED_STATUS = {
    "В очереди",
    "Планируется",
    "Выполняется",
    "Ожидает владельца",
    "На паузе",
    "Требует сверки",
    "Завершена",
    "Частично выполнена",
    "Ошибка",
    "Отменена",
}


class TaskCenter:
    def __init__(self) -> None:
        DB.parent.mkdir(parents=True, exist_ok=True)
        self._lock = threading.RLock()
        self.conn = sqlite3.connect(DB, check_same_thread=False)
        self.conn.row_factory = sqlite3.Row
        self.conn.execute(
            """
            CREATE TABLE IF NOT EXISTS tasks (
              id TEXT PRIMARY KEY,
              num INTEGER,
              title TEXT,
              goal TEXT,
              status TEXT,
              plan TEXT,
              result TEXT,
              created_at REAL
            )
            """
        )
        self.conn.execute(
            """
            CREATE TABLE IF NOT EXISTS task_journal (
              id INTEGER PRIMARY KEY AUTOINCREMENT,
              task_id TEXT,
              at REAL,
              event TEXT,
              detail TEXT
            )
            """
        )
        cols = {row[1] for row in self.conn.execute("PRAGMA table_info(tasks)").fetchall()}
        if "priority" not in cols:
            self.conn.execute("ALTER TABLE tasks ADD COLUMN priority INTEGER DEFAULT 1")
        if "stage" not in cols:
            self.conn.execute("ALTER TABLE tasks ADD COLUMN stage TEXT DEFAULT ''")
        self.conn.commit()

    def _journal(self, task_id: str, event: str, detail: str = "") -> None:
        self.conn.execute(
            "INSERT INTO task_journal(task_id, at, event, detail) VALUES (?,?,?,?)",
            (task_id, time.time(), event, detail),
        )

    def create(self, title: str, goal: str, plan: list[dict], priority: int = 1) -> dict:
        with self._lock:
            num = self.conn.execute("SELECT COALESCE(MAX(num),0)+1 FROM tasks").fetchone()[0]
            tid = str(uuid.uuid4())
            self.conn.execute(
                "INSERT INTO tasks(id, num, title, goal, status, plan, result, created_at, priority, stage) VALUES (?,?,?,?,?,?,?,?,?,?)",
                (tid, num, title, goal, "В очереди", json.dumps(plan, ensure_ascii=False), "", time.time(), int(priority), "ожидание очереди"),
            )
            self._journal(tid, "created", title)
            self.conn.commit()
            return {"id": tid, "num": num, "status": "В очереди"}

    def set_status(self, tid: str, status: str, result: str = "") -> None:
        with self._lock:
            self.conn.execute("UPDATE tasks SET status=?, result=? WHERE id=?", (status, result, tid))
            self._journal(tid, "status", status)
            self.conn.commit()

    def set_stage(self, tid: str, stage: str) -> None:
        with self._lock:
            self.conn.execute("UPDATE tasks SET stage=? WHERE id=?", (stage, tid))
            self._journal(tid, "stage", stage)
            self.conn.commit()

    def set_priority(self, tid: str, priority: int) -> dict:
        with self._lock:
            row = self.conn.execute("SELECT id FROM tasks WHERE id=?", (tid,)).fetchone()
            if not row:
                return {"ok": False, "detail": "задача не найдена"}
            self.conn.execute("UPDATE tasks SET priority=? WHERE id=?", (int(priority), tid))
            self._journal(tid, "priority", str(priority))
            self.conn.commit()
            return {"ok": True, "detail": "приоритет обновлён"}

    def pause(self, tid: str) -> dict:
        with self._lock:
            row = self.conn.execute("SELECT status FROM tasks WHERE id=?", (tid,)).fetchone()
            if not row:
                return {"ok": False, "detail": "задача не найдена"}
            if row["status"] in {"Завершена", "Отменена"}:
                return {"ok": False, "detail": "задачу в этом состоянии нельзя поставить на паузу"}
            self.conn.execute("UPDATE tasks SET status=? WHERE id=?", ("На паузе", tid))
            self._journal(tid, "pause", "")
            self.conn.commit()
            return {"ok": True, "detail": "задача на паузе"}

    def resume(self, tid: str) -> dict:
        with self._lock:
            row = self.conn.execute("SELECT status FROM tasks WHERE id=?", (tid,)).fetchone()
            if not row:
                return {"ok": False, "detail": "задача не найдена"}
            if row["status"] != "На паузе":
                return {"ok": False, "detail": "продолжить можно только задачу на паузе"}
            self.conn.execute("UPDATE tasks SET status=? WHERE id=?", ("В очереди", tid))
            self._journal(tid, "resume", "")
            self.conn.commit()
            return {"ok": True, "detail": "задача возвращена в очередь"}

    def cancel(self, tid: str) -> dict:
        with self._lock:
            row = self.conn.execute("SELECT status FROM tasks WHERE id=?", (tid,)).fetchone()
            if not row:
                return {"ok": False, "detail": "задача не найдена"}
            if row["status"] == "Завершена":
                return {"ok": False, "detail": "завершённую задачу нельзя отменить"}
            self.conn.execute("UPDATE tasks SET status=? WHERE id=?", ("Отменена", tid))
            self._journal(tid, "cancel", "")
            self.conn.commit()
            return {"ok": True, "detail": "задача отменена"}

    def get(self, tid: str) -> dict | None:
        with self._lock:
            row = self.conn.execute("SELECT * FROM tasks WHERE id=?", (tid,)).fetchone()
            return dict(row) if row else None

    def journal(self, tid: str) -> list[dict]:
        with self._lock:
            rows = self.conn.execute(
                "SELECT * FROM task_journal WHERE task_id=? ORDER BY id",
                (tid,),
            ).fetchall()
            return [dict(r) for r in rows]

    def list(self) -> list[dict]:
        with self._lock:
            return [dict(r) for r in self.conn.execute("SELECT * FROM tasks ORDER BY priority DESC, num").fetchall()]

    def next_queued(self) -> dict | None:
        with self._lock:
            row = self.conn.execute(
                "SELECT * FROM tasks WHERE status='В очереди' ORDER BY priority DESC, num LIMIT 1"
            ).fetchone()
            return dict(row) if row else None
