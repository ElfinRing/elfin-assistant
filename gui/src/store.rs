use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection};
use uuid::Uuid;

#[derive(Clone, Debug)]
pub struct TaskItem {
    pub id: String,
    pub num: i64,
    pub title: String,
    pub goal: String,
    pub status: String,
    pub stage: String,
    pub priority: i64,
}

#[derive(Clone, Debug)]
pub struct RuleItem {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub status: String,
    pub next_utc: f64,
}

#[derive(Clone, Debug)]
pub struct MemoryItem {
    pub id: String,
    pub project: String,
    pub text: String,
    pub source: String,
    pub category: String,
}

#[derive(Clone, Debug)]
pub struct LessonItem {
    pub id: String,
    pub project: String,
    pub condition: String,
    pub expected: String,
    pub status: String,
}

pub struct Store {
    pub root: PathBuf,
    demo: bool,
    demo_tasks: Vec<TaskItem>,
    demo_rules: Vec<RuleItem>,
    demo_memory: Vec<MemoryItem>,
    demo_lessons: Vec<LessonItem>,
}

impl Store {
    pub fn open(root: PathBuf, demo: bool) -> Self {
        let mut store = Self {
            root,
            demo,
            demo_tasks: Vec::new(),
            demo_rules: Vec::new(),
            demo_memory: Vec::new(),
            demo_lessons: Vec::new(),
        };
        if demo {
            let now = now();
            store.demo_tasks = vec![
                TaskItem {
                    id: "demo-task-1".into(),
                    num: 1,
                    title: "Анализ выгрузки 1С".into(),
                    goal: "Показать очередь без исполнения".into(),
                    status: "Выполняется".into(),
                    stage: "чтение файлов".into(),
                    priority: 1,
                },
                TaskItem {
                    id: "demo-task-2".into(),
                    num: 2,
                    title: "Индексация документов".into(),
                    goal: "Показать вторую фоновую задачу".into(),
                    status: "Выполняется".into(),
                    stage: "обход каталога".into(),
                    priority: 1,
                },
            ];
            store.demo_rules = vec![
                RuleItem {
                    id: "demo-rule-1".into(),
                    name: "Сводка заказов".into(),
                    kind: "once".into(),
                    status: "active".into(),
                    next_utc: now + 3600.0,
                },
                RuleItem {
                    id: "demo-rule-2".into(),
                    name: "Проверка резервных копий".into(),
                    kind: "once".into(),
                    status: "active".into(),
                    next_utc: now + 7200.0,
                },
            ];
            store.demo_memory = vec![MemoryItem {
                id: "demo-fact-1".into(),
                project: "общее".into(),
                text: "Демонстрационный факт: интерфейс проверяется без модели.".into(),
                source: "демо".into(),
                category: "факт".into(),
            }];
            store.demo_lessons = vec![LessonItem {
                id: "demo-lesson-1".into(),
                project: "общее".into(),
                condition: "если просят статус".into(),
                expected: "кратко сообщить состояние".into(),
                status: "active".into(),
            }];
        } else {
            store.ensure_live_schema();
        }
        store
    }

    fn ensure_live_schema(&self) {
        if let Ok(conn) = self.tasks_conn() {
            let _ = conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS tasks (
                    id TEXT PRIMARY KEY, num INTEGER, title TEXT, goal TEXT, status TEXT,
                    plan TEXT, result TEXT, created_at REAL, priority INTEGER, stage TEXT
                );
                CREATE TABLE IF NOT EXISTS task_journal (
                    id INTEGER PRIMARY KEY AUTOINCREMENT, task_id TEXT, at REAL, event TEXT, detail TEXT
                );",
            );
        }
        if let Ok(conn) = self.schedule_conn() {
            let _ = conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS rules (
                    id TEXT PRIMARY KEY, name TEXT, kind TEXT, spec TEXT, tz TEXT,
                    next_utc REAL, status TEXT, run_when_locked INTEGER, revision INTEGER
                );",
            );
        }
        if let Ok(conn) = self.memory_conn() {
            let _ = conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS facts (
                    id TEXT PRIMARY KEY, owner TEXT NOT NULL, project TEXT NOT NULL, category TEXT NOT NULL,
                    text TEXT NOT NULL, source TEXT NOT NULL, created_at REAL NOT NULL, updated_at REAL NOT NULL,
                    expires_at REAL, status TEXT NOT NULL
                );",
            );
        }
    }

    fn tasks_conn(&self) -> rusqlite::Result<Connection> {
        open_db(&self.root.join("runtime").join("tasks.sqlite"))
    }
    fn schedule_conn(&self) -> rusqlite::Result<Connection> {
        open_db(&self.root.join("runtime").join("schedule.sqlite"))
    }
    fn memory_conn(&self) -> rusqlite::Result<Connection> {
        open_db(&self.root.join("memory").join("memory.sqlite"))
    }
    fn learn_conn(&self) -> rusqlite::Result<Connection> {
        open_db(&self.root.join("memory").join("learning.sqlite"))
    }

    pub fn list_tasks(&self) -> Vec<TaskItem> {
        if self.demo {
            return self.demo_tasks.clone();
        }
        let Ok(conn) = self.tasks_conn() else {
            return Vec::new();
        };
        let mut stmt = match conn.prepare(
            "SELECT id, COALESCE(num,0), COALESCE(title,''), COALESCE(goal,''), COALESCE(status,''), COALESCE(stage,''), COALESCE(priority,1)
             FROM tasks ORDER BY COALESCE(priority,1) DESC, COALESCE(num,0) DESC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        stmt.query_map([], |row| {
            Ok(TaskItem {
                id: row.get(0)?,
                num: row.get(1)?,
                title: row.get(2)?,
                goal: row.get(3)?,
                status: row.get(4)?,
                stage: row.get(5)?,
                priority: row.get(6)?,
            })
        })
        .ok()
        .map(|rows| rows.filter_map(|r| r.ok()).collect())
        .unwrap_or_default()
    }

    pub fn create_task(&mut self, title: &str, goal: &str) -> Result<(), String> {
        if title.trim().is_empty() {
            return Err("Нужно название задачи".into());
        }
        if self.demo {
            let num = self.demo_tasks.len() as i64 + 1;
            self.demo_tasks.insert(
                0,
                TaskItem {
                    id: format!("demo-task-{num}"),
                    num,
                    title: title.trim().into(),
                    goal: goal.trim().into(),
                    status: "В очереди".into(),
                    stage: "ожидание".into(),
                    priority: 1,
                },
            );
            return Ok(());
        }
        let conn = self.tasks_conn().map_err(|e| e.to_string())?;
        let num: i64 = conn
            .query_row("SELECT COALESCE(MAX(num),0)+1 FROM tasks", [], |r| r.get(0))
            .unwrap_or(1);
        let id = Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO tasks (id, num, title, goal, status, plan, result, created_at, priority, stage)
             VALUES (?1, ?2, ?3, ?4, 'В очереди', '[]', '', ?5, 1, 'ожидание')",
            params![id, num, title.trim(), goal.trim(), now()],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn set_task_status(&mut self, id: &str, status: &str) -> Result<(), String> {
        if self.demo {
            if let Some(task) = self.demo_tasks.iter_mut().find(|t| t.id == id) {
                task.status = status.into();
                task.stage = status.into();
            }
            return Ok(());
        }
        let conn = self.tasks_conn().map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE tasks SET status=?1, stage=?1 WHERE id=?2",
            params![status, id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn bump_priority(&mut self, id: &str) -> Result<(), String> {
        if self.demo {
            if let Some(task) = self.demo_tasks.iter_mut().find(|t| t.id == id) {
                task.priority += 1;
            }
            return Ok(());
        }
        let conn = self.tasks_conn().map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE tasks SET priority=COALESCE(priority,1)+1 WHERE id=?1",
            params![id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn list_rules(&self) -> Vec<RuleItem> {
        if self.demo {
            return self.demo_rules.clone();
        }
        let Ok(conn) = self.schedule_conn() else {
            return Vec::new();
        };
        let mut stmt = match conn.prepare(
            "SELECT id, COALESCE(name,''), COALESCE(kind,''), COALESCE(status,''), COALESCE(next_utc,0)
             FROM rules ORDER BY next_utc ASC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        stmt.query_map([], |row| {
            Ok(RuleItem {
                id: row.get(0)?,
                name: row.get(1)?,
                kind: row.get(2)?,
                status: row.get(3)?,
                next_utc: row.get(4)?,
            })
        })
        .ok()
        .map(|rows| rows.filter_map(|r| r.ok()).collect())
        .unwrap_or_default()
    }

    pub fn add_rule(&mut self, name: &str, minutes: i64) -> Result<(), String> {
        if name.trim().is_empty() {
            return Err("Нужно название события".into());
        }
        let when = now() + (minutes.max(1) as f64) * 60.0;
        if self.demo {
            self.demo_rules.push(RuleItem {
                id: format!("demo-rule-{}", self.demo_rules.len() + 1),
                name: name.trim().into(),
                kind: "once".into(),
                status: "active".into(),
                next_utc: when,
            });
            return Ok(());
        }
        let conn = self.schedule_conn().map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO rules (id, name, kind, spec, tz, next_utc, status, run_when_locked, revision)
             VALUES (?1, ?2, 'once', '{}', 'Europe/Minsk', ?3, 'active', 1, 1)",
            params![Uuid::new_v4().to_string(), name.trim(), when],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn set_rule_status(&mut self, id: &str, status: &str) -> Result<(), String> {
        if self.demo {
            if let Some(rule) = self.demo_rules.iter_mut().find(|r| r.id == id) {
                rule.status = status.into();
            }
            return Ok(());
        }
        let conn = self.schedule_conn().map_err(|e| e.to_string())?;
        conn.execute("UPDATE rules SET status=?1 WHERE id=?2", params![status, id])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn memory_paused(&self) -> bool {
        if self.demo {
            return false;
        }
        let Ok(conn) = self.memory_conn() else {
            return false;
        };
        conn.query_row("SELECT value FROM meta WHERE key='paused'", [], |row| {
            row.get::<_, String>(0)
        })
        .map(|value| value == "1")
        .unwrap_or(false)
    }

    pub fn list_memory(&self, query: &str) -> Vec<MemoryItem> {
        if self.demo {
            return self
                .demo_memory
                .iter()
                .filter(|m| query.is_empty() || m.text.to_lowercase().contains(&query.to_lowercase()))
                .cloned()
                .collect();
        }
        let Ok(conn) = self.memory_conn() else {
            return Vec::new();
        };
        let sql = if query.trim().is_empty() {
            "SELECT id, COALESCE(project,''), COALESCE(text,''), COALESCE(source,''), COALESCE(category,'')
             FROM facts WHERE status='active' ORDER BY updated_at DESC LIMIT 80"
        } else {
            "SELECT id, COALESCE(project,''), COALESCE(text,''), COALESCE(source,''), COALESCE(category,'')
             FROM facts WHERE status='active' AND text LIKE ?1 ORDER BY updated_at DESC LIMIT 80"
        };
        let mut stmt = match conn.prepare(sql) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let map = |row: &rusqlite::Row| {
            Ok(MemoryItem {
                id: row.get(0)?,
                project: row.get(1)?,
                text: row.get(2)?,
                source: row.get(3)?,
                category: row.get(4)?,
            })
        };
        if query.trim().is_empty() {
            stmt.query_map([], map)
                .ok()
                .map(|rows| rows.filter_map(|r| r.ok()).collect())
                .unwrap_or_default()
        } else {
            let like = format!("%{}%", query.trim());
            stmt.query_map(params![like], map)
                .ok()
                .map(|rows| rows.filter_map(|r| r.ok()).collect())
                .unwrap_or_default()
        }
    }

    pub fn remember(&mut self, text: &str) -> Result<(), String> {
        let text = text.trim();
        if text.is_empty() {
            return Err("Пустой факт не сохраняется".into());
        }
        if self.demo {
            self.demo_memory.insert(
                0,
                MemoryItem {
                    id: format!("demo-fact-{}", self.demo_memory.len() + 1),
                    project: "общее".into(),
                    text: text.into(),
                    source: "демо".into(),
                    category: "факт".into(),
                },
            );
            return Ok(());
        }
        let conn = self.memory_conn().map_err(|e| e.to_string())?;
        let ts = now();
        conn.execute(
            "INSERT INTO facts (id, owner, project, category, text, source, created_at, updated_at, status)
             VALUES (?1, 'owner', 'общее', 'факт', ?2, 'окно', ?3, ?3, 'active')",
            params![Uuid::new_v4().to_string(), text, ts],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn forget(&mut self, id: &str) -> Result<(), String> {
        if self.demo {
            self.demo_memory.retain(|m| m.id != id);
            return Ok(());
        }
        let conn = self.memory_conn().map_err(|e| e.to_string())?;
        conn.execute("UPDATE facts SET status='forgotten' WHERE id=?1", params![id])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn list_lessons(&self) -> Vec<LessonItem> {
        if self.demo {
            return self.demo_lessons.clone();
        }
        let Ok(conn) = self.learn_conn() else {
            return Vec::new();
        };
        let mut stmt = match conn.prepare(
            "SELECT id, COALESCE(project,''), COALESCE(condition,''), COALESCE(expected,''), COALESCE(status,'')
             FROM lessons ORDER BY rowid DESC LIMIT 80",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        stmt.query_map([], |row| {
            Ok(LessonItem {
                id: row.get(0)?,
                project: row.get(1)?,
                condition: row.get(2)?,
                expected: row.get(3)?,
                status: row.get(4)?,
            })
        })
        .ok()
        .map(|rows| rows.filter_map(|r| r.ok()).collect())
        .unwrap_or_default()
    }

    pub fn disable_lesson(&mut self, id: &str) -> Result<(), String> {
        if self.demo {
            if let Some(item) = self.demo_lessons.iter_mut().find(|l| l.id == id) {
                item.status = "disabled".into();
            }
            return Ok(());
        }
        let conn = self.learn_conn().map_err(|e| e.to_string())?;
        conn.execute("UPDATE lessons SET status='disabled' WHERE id=?1", params![id])
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

fn open_db(path: &Path) -> rusqlite::Result<Connection> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    Connection::open(path)
}

pub fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub fn format_next(ts: f64) -> String {
    if ts <= 0.0 {
        return "—".into();
    }
    let secs = ts as i64;
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|dt| {
            dt.with_timezone(&chrono::Local)
                .format("%H:%M")
                .to_string()
        })
        .unwrap_or_else(|| "—".into())
}
