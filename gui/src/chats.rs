//! Хранение диалогов: лента чата и полный контекст модели, по файлу на чат.

use std::path::{Path, PathBuf};

use chrono::{Local, TimeZone};
use serde::{Deserialize, Serialize};

use crate::actions::ActionStep;

pub const NEW_TITLE: &str = "Новый чат";

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatLine {
    pub role: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<ActionStep>,
    /// Сообщение, на которое отвечает эта реплика.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<Quote>,
    /// Строка приватного режима: живёт только в памяти.
    #[serde(skip)]
    pub private: bool,
}

/// Каталог вставленных изображений рядом с каталогом чатов.
pub const ATTACHMENTS: &str = "chat-attachments";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Quote {
    pub text: String,
    pub role: String,
    /// Цитата показывается развёрнуто.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub part: bool,
}

impl ChatLine {
    pub fn new(role: &str, text: &str) -> Self {
        Self { role: role.into(), text: text.into(), step: None, quote: None, private: false }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ContextMessage {
    pub role: String,
    pub content: String,
    /// Вызовы инструментов, их результаты и прямые команды в формате ядра.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
    #[serde(skip)]
    pub private: bool,
}

impl ContextMessage {
    pub fn new(role: &str, content: &str) -> Self {
        Self { role: role.into(), content: content.into(), extra: Default::default(), private: false }
    }

    /// Текст для запроса без моста: вместе с цитатой, на которую отвечает реплика.
    pub fn with_quote(&self) -> String {
        match self.extra.get("quote").and_then(|q| q["text"].as_str()) {
            Some(q) if self.role == "user" => format!("{}\n{}", crate::i18n::fmt("[В ответ на сообщение: «{0}»]", &[q]), self.content),
            _ => self.content.clone(),
        }
    }

    pub fn quoted(text: &str, quote: Option<&Quote>) -> Self {
        let mut m = Self::new("user", text);
        if let Some(q) = quote {
            m.extra.insert("quote".into(), serde_json::json!({"text": q.text, "role": q.role}));
        }
        m
    }

    /// Запись для ядра: признак приватности передаётся только ему.
    pub fn for_core(&self) -> serde_json::Value {
        let mut v = serde_json::json!(self);
        if self.private && self.role == "user" {
            v["private"] = true.into();
        }
        v
    }

    fn same(&self, other: &Self) -> bool {
        self.role == other.role && self.content == other.content && self.extra == other.extra
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Chat {
    pub id: String,
    pub title: String,
    /// Время обновления, миллисекунды Unix.
    pub updated: i64,
    #[serde(default)]
    pub messages: Vec<ChatLine>,
    #[serde(default)]
    pub context: Vec<ContextMessage>,
    /// Сводка ранней части диалога, которую строит ядро.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<serde_json::Value>,
    /// Последняя сводка, которую можно писать на диск.
    #[serde(skip)]
    saved_summary: Option<serde_json::Value>,
    /// Время обновления без приватных реплик.
    #[serde(skip)]
    saved_at: i64,
    /// Чат уже записан на диск.
    #[serde(skip)]
    on_disk: bool,
}

fn is_blank(messages: &[ChatLine]) -> bool {
    messages.iter().enumerate().all(|(i, m)| i == 0 && m.role == "system")
}

fn now() -> i64 {
    Local::now().timestamp_millis()
}

fn title_of(messages: &[ChatLine]) -> String {
    let Some(first) = messages.iter().find(|m| m.role == "user" && !m.text.trim().is_empty()) else {
        return NEW_TITLE.into();
    };
    let line = first.text.trim().lines().next().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() > 80 {
        format!("{}…", line.chars().take(79).collect::<String>().trim_end())
    } else {
        line
    }
}

impl Chat {
    fn new() -> Self {
        Self {
            id: uuid::Uuid::new_v4().simple().to_string(),
            title: NEW_TITLE.into(),
            updated: now(),
            messages: Vec::new(),
            context: Vec::new(),
            summary: None,
            saved_summary: None,
            saved_at: 0,
            on_disk: false,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.context.is_empty() && is_blank(&self.messages)
    }

    /// В контексте есть реплики приватного режима.
    pub fn has_private(&self) -> bool {
        self.context.iter().any(|m| m.private)
    }

    /// Копия для диска без приватных реплик.
    fn public(&self) -> Chat {
        let messages: Vec<ChatLine> = self.messages.iter().filter(|m| !m.private).cloned().collect();
        Chat {
            id: self.id.clone(),
            title: title_of(&messages),
            updated: self.saved_at,
            messages,
            context: self.context.iter().filter(|m| !m.private).cloned().collect(),
            summary: self.saved_summary.clone(),
            saved_summary: None,
            saved_at: self.saved_at,
            on_disk: self.on_disk,
        }
    }

    pub fn updated_label(&self) -> String {
        let Some(at) = Local.timestamp_millis_opt(self.updated).single() else {
            return String::new();
        };
        let days = (Local::now().date_naive() - at.date_naive()).num_days();
        match days {
            0 => crate::i18n::fmt("Сегодня, {0}", &[&at.format("%H:%M").to_string()]),
            1 => crate::i18n::fmt("Вчера, {0}", &[&at.format("%H:%M").to_string()]),
            _ => {
                use std::fmt::Write;
                let pack = crate::i18n::active();
                let mut out = String::new();
                // Неверный формат в пакете не должен ронять окно.
                match pack.text("locale", "datetime_format") {
                    Some(f) if write!(out, "{}", at.format(f)).is_ok() => out,
                    _ => at.format("%d.%m.%Y, %H:%M").to_string(),
                }
            }
        }
    }
}

pub struct ChatStore {
    /// `None` — хранение только в памяти (демо-режим).
    dir: Option<PathBuf>,
    /// Новые сверху.
    pub chats: Vec<Chat>,
    pub active: String,
    pub private: bool,
}

fn write_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data).and_then(|_| std::fs::rename(&tmp, path)).map_err(|e| e.to_string())
}

fn safe_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

impl ChatStore {
    pub fn open(dir: Option<PathBuf>) -> Self {
        Self::open_with(dir, false)
    }

    pub fn open_with(dir: Option<PathBuf>, private: bool) -> Self {
        let mut chats = Vec::new();
        let mut active = String::new();
        if let Some(dir) = &dir {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("json") {
                    continue;
                }
                let Ok(raw) = std::fs::read(&path) else { continue };
                // Нечитаемый файл остаётся на диске нетронутым.
                let Ok(mut chat) = serde_json::from_slice::<Chat>(&raw) else { continue };
                if !safe_id(&chat.id) || path.file_stem().and_then(|s| s.to_str()) != Some(chat.id.as_str()) {
                    continue;
                }
                chat.messages.iter_mut().filter_map(|m| m.step.as_mut()).for_each(ActionStep::interrupt);
                chat.saved_at = chat.updated;
                chat.saved_summary = chat.summary.clone();
                chat.on_disk = true;
                chats.push(chat);
            }
            active = std::fs::read_to_string(dir.join("active")).unwrap_or_default().trim().to_string();
        }
        let mut store = Self { dir, chats, active, private };
        store.sort();
        if store.get(&store.active).is_none() {
            store.active = match store.chats.first() {
                Some(chat) => chat.id.clone(),
                None => store.create(),
            };
        }
        store
    }

    fn sort(&mut self) {
        self.chats.sort_by(|a, b| b.updated.cmp(&a.updated));
    }

    fn save(&mut self, id: &str) -> Result<(), String> {
        let Some(dir) = self.dir.clone() else { return Ok(()) };
        let Some(chat) = self.chats.iter_mut().find(|c| c.id == id) else { return Ok(()) };
        let public = chat.public();
        let hidden = self.private || chat.messages.iter().any(|m| m.private) || chat.context.iter().any(|m| m.private);
        if !chat.on_disk && hidden && public.is_empty() {
            return Ok(());
        }
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let data = serde_json::to_vec_pretty(&public).map_err(|e| e.to_string())?;
        write_atomic(&dir.join(format!("{id}.json")), &data)?;
        let first = !chat.on_disk;
        chat.on_disk = true;
        if first && self.active == id {
            let _ = std::fs::write(dir.join("active"), id);
        }
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<&Chat> {
        self.chats.iter().find(|c| c.id == id)
    }

    pub fn current(&self) -> &Chat {
        self.get(&self.active).unwrap_or(&self.chats[0])
    }

    pub fn create(&mut self) -> String {
        let mut chat = Chat::new();
        if let Some(top) = self.chats.first() {
            chat.updated = chat.updated.max(top.updated + 1);
        }
        chat.saved_at = chat.updated;
        let id = chat.id.clone();
        self.chats.insert(0, chat);
        self.active = id.clone();
        let _ = self.save(&id);
        self.select(&id);
        id
    }

    pub fn select(&mut self, id: &str) -> bool {
        let Some(on_disk) = self.get(id).map(|c| c.on_disk) else {
            return false;
        };
        self.active = id.to_string();
        if let (Some(dir), true) = (&self.dir, on_disk) {
            let _ = std::fs::write(dir.join("active"), id);
        }
        true
    }

    /// Записывает ленту текущего чата, если она изменилась.
    pub fn update(&mut self, messages: &[ChatLine]) -> Result<(), String> {
        let top = self.chats.first().map(|c| c.updated).unwrap_or(0);
        let Some(chat) = self.chats.iter_mut().find(|c| c.id == self.active) else { return Ok(()) };
        if chat.messages == messages {
            return Ok(());
        }
        let was_empty = chat.messages.is_empty();
        let public_changed = !chat.messages.iter().filter(|m| !m.private).eq(messages.iter().filter(|m| !m.private));
        chat.messages = messages.to_vec();
        chat.title = title_of(messages);
        if !(was_empty && chat.is_empty()) {
            chat.updated = now().max(top + 1);
            if public_changed {
                chat.saved_at = chat.updated;
            }
        }
        let id = chat.id.clone();
        self.sort();
        if public_changed {
            self.save(&id)
        } else {
            Ok(())
        }
    }

    /// Принимает контекст от ядра. Новые записи при `private` остаются только в памяти.
    pub fn set_context(&mut self, id: &str, mut context: Vec<ContextMessage>, private: bool) -> Result<(), String> {
        let Some(chat) = self.chats.iter_mut().find(|c| c.id == id) else { return Ok(()) };
        let mut marked = false;
        for item in context.iter_mut() {
            if item.role == "user" {
                marked = item.extra.remove("private").and_then(|v| v.as_bool()) == Some(true);
            }
            item.private = marked;
        }
        let kept = chat.context.iter().zip(&context).take_while(|(a, b)| a.same(b)).count();
        if kept == chat.context.len() && kept == context.len() {
            return Ok(());
        }
        for (i, item) in context.iter_mut().enumerate() {
            item.private = if i < kept { chat.context[i].private } else { private || item.private };
        }
        let last = chat.context.len().saturating_sub(1);
        // Прерванный ответ обрезается до услышанного: это та же реплика.
        let trimmed = kept == last && kept < chat.context.len() && kept < context.len()
            && chat.context[kept].role == "assistant" && context[kept].role == "assistant"
            && context[kept].extra.get("interrupted").and_then(|v| v.as_bool()) == Some(true);
        if trimmed {
            context[kept].private = chat.context[kept].private;
        }
        let mut public_changed = !private || chat.context[kept..].iter().any(|m| !m.private);
        // Сводка относится к прежнему началу диалога.
        if kept < chat.context.len() && !trimmed {
            chat.summary = None;
            public_changed |= chat.saved_summary.take().is_some();
        }
        chat.context = context;
        if public_changed {
            self.save(id)
        } else {
            Ok(())
        }
    }

    /// Принимает сводку от ядра. Приватная сводка и сводка чата с приватными репликами остаются в памяти.
    pub fn set_summary(&mut self, id: &str, summary: serde_json::Value, private: bool) -> Result<(), String> {
        let hidden = private || self.private;
        let Some(chat) = self.chats.iter_mut().find(|c| c.id == id) else { return Ok(()) };
        let until = summary.get("until_turn").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let turns = chat.context.iter().filter(|m| m.role == "user").count();
        if until == 0 || until > turns {
            return Ok(());
        }
        let hidden = hidden || chat.has_private() || summary.get("private").and_then(|v| v.as_bool()).unwrap_or(false);
        chat.summary = Some(summary.clone());
        if hidden || !chat.on_disk || chat.saved_summary.as_ref() == Some(&summary) {
            return Ok(());
        }
        chat.saved_summary = Some(summary);
        self.save(id)
    }

    /// Удаляет чат. Если удалён текущий, выбирается самый свежий из оставшихся.
    pub fn delete(&mut self, id: &str) -> Result<(), String> {
        if let Some(dir) = &self.dir {
            match std::fs::remove_file(dir.join(format!("{id}.json"))) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
                _ => {}
            }
            // Кэш эмбеддингов ядра лежит рядом с каталогом чатов.
            if let Some(root) = dir.parent() {
                let _ = std::fs::remove_file(root.join("chat-embeddings").join(format!("{id}.npz")));
                if safe_id(id) {
                    let _ = std::fs::remove_dir_all(root.join(ATTACHMENTS).join(id));
                }
            }
        }
        self.chats.retain(|c| c.id != id);
        if self.active == id {
            match self.chats.first().map(|c| c.id.clone()) {
                Some(next) => {
                    self.select(&next);
                }
                None => {
                    self.create();
                }
            }
        }
        Ok(())
    }

    /// Наполнение для демонстрационных сцен.
    pub fn seed(&mut self, messages: Vec<ChatLine>, age_minutes: i64) {
        let mut chat = Chat::new();
        chat.title = title_of(&messages);
        chat.messages = messages;
        chat.updated = now() - age_minutes * 60_000;
        self.chats.push(chat);
        self.sort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp() -> PathBuf {
        std::env::temp_dir().join(format!("jarvis-chats-{}", uuid::Uuid::new_v4().simple()))
    }

    fn hidden(text: &str) -> ChatLine {
        ChatLine { private: true, ..ChatLine::new("user", text) }
    }

    #[test]
    fn chats_survive_restart() {
        let dir = temp();
        let mut store = ChatStore::open(Some(dir.clone()));
        let first = store.active.clone();
        assert_eq!(store.current().title, NEW_TITLE);
        let mut step = crate::actions::apply(std::iter::empty(), "fs_read", "исполнение", "a.txt").unwrap_err();
        step.toggle();
        let feed = vec![ChatLine::new("user", "Привет,  мир\nвторая строка"), ChatLine { step: Some(step), ..ChatLine::new("action", "") }];
        store.update(&feed).unwrap();
        let mut context: Vec<ContextMessage> =
            (0..40).map(|i| ContextMessage::new(if i % 2 == 0 { "user" } else { "assistant" }, &i.to_string())).collect();
        let call: ContextMessage = serde_json::from_str(
            r#"{"role":"assistant","content":"","tool_calls":[{"id":"1","type":"function","function":{"name":"fs_read","arguments":"{}"}}]}"#,
        )
        .unwrap();
        context.push(call);
        store.set_context(&first, context.clone(), false).unwrap();
        let second = store.create();
        assert!(store.current().is_empty());
        store.select(&first);

        let mut store = ChatStore::open(Some(dir.clone()));
        assert_eq!(store.chats.len(), 2);
        assert_eq!(store.active, first);
        assert_eq!(store.current().title, "Привет, мир");
        assert_eq!(store.current().context, context);
        assert!(!store.current().messages[1].step.as_ref().unwrap().is_running());

        store.delete(&first).unwrap();
        assert_eq!(store.active, second);
        store.delete(&second).unwrap();
        assert_eq!(store.chats.len(), 1);
        assert_eq!(ChatStore::open(Some(dir.clone())).chats.len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn summary_survives_restart_unless_private() {
        let dir = temp();
        let mut store = ChatStore::open(Some(dir.clone()));
        let id = store.active.clone();
        let file = dir.join(format!("{id}.json"));
        let mut context = vec![ContextMessage::new("user", "раз"), ContextMessage::new("user", "два")];
        store.set_context(&id, context.clone(), false).unwrap();
        let open = serde_json::json!({"text": "открытая сводка", "until_turn": 1});
        store.set_summary(&id, open.clone(), false).unwrap();
        assert_eq!(ChatStore::open(Some(dir.clone())).current().summary, Some(open.clone()));

        store.set_summary(&id, serde_json::json!({"text": "тайна", "until_turn": 2, "private": true}), false).unwrap();
        store.set_summary(&id, serde_json::json!({"text": "тайна", "until_turn": 2}), true).unwrap();
        store.set_summary(&id, serde_json::json!({"text": "чужая", "until_turn": 9}), false).unwrap();
        context.push(ContextMessage::new("user", "три"));
        store.set_context(&id, context.clone(), true).unwrap();
        store.set_summary(&id, serde_json::json!({"text": "тайна", "until_turn": 3}), false).unwrap();
        context.push(ContextMessage::new("user", "четыре"));
        store.set_context(&id, context, false).unwrap();
        let saved = std::fs::read_to_string(&file).unwrap();
        assert!(saved.contains("открытая сводка") && !saved.contains("тайна") && !saved.contains("чужая"));

        store.set_context(&id, Vec::new(), false).unwrap();
        assert!(store.current().summary.is_none());
        assert!(ChatStore::open(Some(dir.clone())).current().summary.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn core_private_mark_round_trips() {
        let mut store = ChatStore::open(None);
        let id = store.active.clone();
        let context: Vec<ContextMessage> = serde_json::from_str(
            r#"[{"role":"user","content":"a","private":true},{"role":"assistant","content":"b"},{"role":"user","content":"c"}]"#,
        )
        .unwrap();
        store.set_context(&id, context.clone(), false).unwrap();
        store.set_context(&id, context, false).unwrap();
        let kept = &store.current().context;
        assert!(kept[0].private && kept[1].private && !kept[2].private);
        assert_eq!(kept[0].for_core()["private"], true);
        assert!(serde_json::json!(kept[0]).get("private").is_none());
    }

    #[test]
    fn private_turns_never_reach_disk() {
        let dir = temp();
        let mut store = ChatStore::open(Some(dir.clone()));
        let id = store.active.clone();
        let file = dir.join(format!("{id}.json"));
        let mut feed = vec![ChatLine::new("system", "intro"), ChatLine::new("user", "открыто")];
        let mut context = vec![ContextMessage::new("user", "открыто")];
        store.update(&feed).unwrap();
        store.set_context(&id, context.clone(), false).unwrap();
        let before = std::fs::read_to_string(&file).unwrap();

        store.private = true;
        feed.push(hidden("тайна"));
        context.push(ContextMessage::new("user", "тайна"));
        store.update(&feed).unwrap();
        store.set_context(&id, context.clone(), true).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
        assert_eq!(store.current().context.len(), 2);

        store.private = false;
        feed.push(ChatLine::new("user", "снова"));
        context.push(ContextMessage::new("user", "снова"));
        store.update(&feed).unwrap();
        store.set_context(&id, context, false).unwrap();
        let after = std::fs::read_to_string(&file).unwrap();
        assert!(after.contains("снова") && after.contains("открыто") && !after.contains("тайна"));

        store.private = true;
        let other = store.create();
        let mut feed = vec![ChatLine::new("system", "intro"), hidden("тайна")];
        store.update(&feed).unwrap();
        let file = dir.join(format!("{other}.json"));
        assert!(!file.exists());
        assert_eq!(ChatStore::open_with(Some(dir.clone()), true).chats.len(), 1);
        store.private = false;
        feed.push(ChatLine::new("user", "явно"));
        store.update(&feed).unwrap();
        let saved = std::fs::read_to_string(&file).unwrap();
        assert!(saved.contains("явно") && !saved.contains("тайна"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
