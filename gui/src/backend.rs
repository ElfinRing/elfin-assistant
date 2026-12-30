use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use parking_lot::Mutex;
use serde_json::{json, Value};

use crate::chats::ContextMessage;

fn bridge() -> &'static str {
    static URL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    URL.get_or_init(|| {
        format!("http://127.0.0.1:{}", crate::paths::ports().bridge)
    })
}

#[derive(Clone, Debug)]
pub struct Health {
    pub llama: bool,
    pub openjarvis: bool,
    pub bridge: bool,
    pub llama_detail: String,
    pub openjarvis_detail: String,
    pub bridge_detail: String,
    pub owner_status: String,
    pub watch: bool,
    pub confirm_text: bool,
    pub client_trusted: bool,
    /// Приватный режим в ядре. `None`, если ядро его не сообщило.
    pub private_mode: Option<bool>,
    /// Режим доступа в интернет в ядре.
    pub web_mode: Option<String>,
}

#[derive(Clone, Debug)]
pub enum BackendEvent {
    Health(Health),
    Token(String),
    Done(String),
    Error(String),
    Confirm { id: String, title: String, body: String },
    Action { name: String, stage: String, target: String, note: String, files: Vec<String> },
    Notice(String),
    /// Сработал таймер или напоминание.
    Reminder { text: String, private: bool },
    Watch { active: bool, title: String },
    Clarify(String),
    Idle,
    /// Состояние подключений к моделям или итог операции с ними.
    Models { tag: String, value: Value },
    /// Пояснение в ленте: например, переход на локальную модель.
    ModelNote(String),
    /// Полный контекст модели для чата. `local` — дополнен без моста.
    Context { chat: String, history: Vec<ContextMessage> },
    /// Сводка ранней части чата, построенная ядром в фоне.
    Summary { chat: String, summary: Value },
    /// Событие ленты, относящееся к конкретному чату.
    InChat(String, Box<BackendEvent>),
    /// Событие конкретного запроса.
    InTurn(String, Box<BackendEvent>),
}

/// Как отправить запрос: номер хода и прерывание предыдущего.
#[derive(Clone, Default)]
pub struct TurnOpts {
    pub turn: String,
    pub interrupt: bool,
    pub cut_turn: String,
    pub spoken: Option<String>,
    /// Сообщение, на которое отвечает пользователь.
    pub quote: Option<crate::chats::Quote>,
    /// Приложенные изображения.
    pub images: Vec<String>,
    /// Ответ на приватную реплику тоже остаётся приватным.
    pub private: bool,
    /// Приватный режим окна, который должен действовать в ядре до начала хода.
    pub private_mode: Option<bool>,
}

/// Следит, чтобы режим уходил в ядро только при смене.
struct ModeSync<T> {
    known: Option<T>,
}

impl<T> Default for ModeSync<T> {
    fn default() -> Self {
        Self { known: None }
    }
}

impl<T: PartialEq + Clone> ModeSync<T> {
    /// `reported` — режим, который ядро только что сообщило: после перезапуска он мог сброситься.
    fn sync(&mut self, wanted: T, reported: Option<T>, send: impl FnOnce(&T) -> bool) {
        if reported.is_some() {
            self.known = reported;
        }
        if self.known.as_ref() != Some(&wanted) {
            self.known = send(&wanted).then_some(wanted);
        }
    }
}

/// `quiet` — восстановление уже выбранного режима перед сообщением, без уведомления.
fn post_private(enabled: bool, quiet: bool) -> bool {
    post_json("/v1/private", json!({"enabled": enabled, "quiet": quiet})).is_ok()
}

fn post_web_mode(mode: &str, quiet: bool) -> bool {
    post_json("/v1/web_mode", json!({"mode": mode, "quiet": quiet})).is_ok()
}

/// Контекст текущего чата, который уходит в мост вместе с запросом.
#[derive(Clone, Default)]
struct ChatContext {
    id: String,
    history: Vec<ContextMessage>,
    summary: Option<Value>,
    private: bool,
}

/// Чаты, чей контекст дополнен без моста: его нужно передать мосту заново.
type LocalChats = Arc<Mutex<std::collections::HashSet<String>>>;

impl ChatContext {
    fn attach(&self, mut body: Value, local: &LocalChats) -> Value {
        if !self.id.is_empty() {
            body["chat_id"] = json!(self.id);
            body["history"] = Value::Array(self.history.iter().map(ContextMessage::for_core).collect());
            body["replace"] = json!(local.lock().contains(&self.id));
            body["summary"] = self.summary.clone().unwrap_or(Value::Null);
            body["private"] = json!(self.private);
            body["has_private"] = json!(self.history.iter().any(|m| m.private));
        }
        body
    }

    fn post(&self, path: &str, body: Value, local: &LocalChats) -> Result<Value, String> {
        let out = post_json(path, self.attach(body, local));
        if out.is_ok() {
            local.lock().remove(&self.id);
        }
        out
    }
}

pub struct Backend {
    tx_cmd: Sender<Command>,
    pub rx: Receiver<BackendEvent>,
    stop_flag: Arc<AtomicBool>,
    chat: Mutex<ChatContext>,
}

enum Command {
    Health,
    Ask { text: String, source: String, web_mode: String, wav: String, chat: ChatContext, opts: TurnOpts },
    Stop,
    Confirm { id: String, ok: bool },
    WebMode(String),
    Private(bool),
    Look(String, ChatContext),
    SelectChat(ChatContext),
    JsonPost { path: String, body: Value },
    Models { tag: String, body: Value },
}

impl Backend {
    pub fn start() -> Self {
        let (tx_cmd, rx_cmd) = mpsc::channel::<Command>();
        let (tx_evt, rx_evt) = mpsc::channel::<BackendEvent>();
        let stop_flag = Arc::new(AtomicBool::new(false));
        let worker_stop = stop_flag.clone();
        let event_tx = tx_evt.clone();
        thread::spawn(move || event_loop(event_tx));
        thread::spawn(move || worker(rx_cmd, tx_evt, worker_stop));
        let backend = Self {
            tx_cmd,
            rx: rx_evt,
            stop_flag,
            chat: Mutex::default(),
        };
        backend.refresh_health();
        backend
    }

    /// Запоминает контекст текущего чата. `push` сразу передаёт его мосту.
    pub fn set_chat(&self, id: &str, history: &[ContextMessage], summary: Option<&Value>, private: bool, push: bool) {
        let chat = ChatContext { id: id.into(), history: history.to_vec(), summary: summary.cloned(), private };
        *self.chat.lock() = chat.clone();
        if push {
            let _ = self.tx_cmd.send(Command::SelectChat(chat));
        }
    }

    pub fn refresh_health(&self) {
        let _ = self.tx_cmd.send(Command::Health);
    }

    pub fn ask(&self, text: String, web_mode: String) {
        self.ask_from(text, "text".into(), web_mode);
    }

    pub fn ask_from(&self, text: String, source: String, web_mode: String) {
        self.ask_voice(text, source, web_mode, String::new());
    }

    pub fn ask_voice(&self, text: String, source: String, web_mode: String, wav: String) {
        self.ask_turn(text, source, web_mode, wav, TurnOpts::default());
    }

    /// Обрывает текущий ответ и оставляет в контексте только услышанное.
    pub fn interrupt(&self, turn: &str, spoken: Option<String>) {
        self.post_json("/v1/interrupt", json!({"turn": turn, "spoken": spoken}));
    }

    pub fn ask_turn(&self, text: String, source: String, web_mode: String, wav: String, opts: TurnOpts) {
        self.stop_flag.store(false, Ordering::Relaxed);
        let mut chat = self.chat.lock().clone();
        chat.private |= opts.private;
        let _ = self.tx_cmd.send(Command::Ask {
            text,
            source,
            web_mode,
            wav,
            chat,
            opts,
        });
    }

    pub fn stop(&self) {
        self.stop_flag.store(true, Ordering::Relaxed);
        let _ = self.tx_cmd.send(Command::Stop);
    }

    pub fn confirm(&self, id: String, ok: bool) {
        let _ = self.tx_cmd.send(Command::Confirm { id, ok });
    }

    pub fn set_web_mode(&self, mode: String) {
        let _ = self.tx_cmd.send(Command::WebMode(mode));
    }

    pub fn set_private(&self, enabled: bool) {
        let _ = self.tx_cmd.send(Command::Private(enabled));
    }

    pub fn look(&self, query: String) {
        let _ = self.tx_cmd.send(Command::Look(query, self.chat.lock().clone()));
    }

    /// Операция с моделями. `Null` только читает список.
    pub fn models(&self, tag: &str, body: Value) {
        let _ = self.tx_cmd.send(Command::Models { tag: tag.into(), body });
    }

    pub fn post_json(&self, path: &str, body: Value) {
        let _ = self.tx_cmd.send(Command::JsonPost {
            path: path.to_string(),
            body,
        });
    }
}

fn remember_source(value: &Value) {
    if let (Some(text), Some(source)) = (value["text"].as_str(), value["source_text"].as_str()) {
        crate::i18n::remember_source(text, source);
    }
}

fn worker(rx: Receiver<Command>, tx: Sender<BackendEvent>, stop_flag: Arc<AtomicBool>) {
    let local = LocalChats::default();
    let mut private = ModeSync::<bool>::default();
    let mut web = ModeSync::<String>::default();
    while let Ok(cmd) = rx.recv() {
        match cmd {
            Command::Health => {
                let _ = tx.send(BackendEvent::Health(probe_health()));
            }
            Command::Stop => {
                stop_flag.store(true, Ordering::Relaxed);
                let _ = post_json("/v1/stop", json!({}));
            }
            Command::Confirm { id, ok } => {
                let _ = post_json("/v1/confirm", json!({"id": id, "ok": ok}));
            }
            Command::WebMode(mode) => {
                web.sync(mode, None, |m| post_web_mode(m, false));
            }
            Command::Private(enabled) => {
                private.sync(enabled, None, |v| post_private(*v, false));
            }
            Command::Look(query, chat) => {
                let _ = chat.post("/v1/look", json!({"query": query}), &local);
            }
            Command::SelectChat(chat) => {
                let _ = chat.post("/v1/context", json!({}), &local);
            }
            Command::JsonPost { path, body } => {
                let _ = post_json(&path, body);
            }
            Command::Models { tag, body } => {
                let tx = tx.clone();
                let slow = body.is_null() || body["op"] == "check";
                let run = move || {
                    let out = if body.is_null() { bridge_get("/v1/models") } else { post_json_timeout("/v1/models", body, 90) };
                    let value = out.unwrap_or_else(|e| json!({"ok": false, "detail": e}));
                    let _ = tx.send(BackendEvent::Models { tag, value });
                };
                // Проверка связи долгая, а смена модели должна успеть раньше следующего сообщения.
                if slow {
                    thread::spawn(run);
                } else {
                    run();
                }
            }
            Command::Ask {
                text,
                source,
                web_mode,
                wav,
                chat,
                opts,
            } => {
                stop_flag.store(false, Ordering::Relaxed);
                // При перебивании не тратим время на полную проверку сервисов.
                let quick = opts.interrupt && get_ok(&format!("{}/health", bridge()));
                let health = if quick { None } else { Some(probe_health()) };
                if let Some(health) = &health {
                    let _ = tx.send(BackendEvent::Health(health.clone()));
                }
                let bridge = health.as_ref().map_or(true, |h| h.bridge);
                let model = health.as_ref().is_some_and(|h| h.openjarvis || h.llama);
                if !bridge {
                    private.known = None;
                    web.known = None;
                }
                if bridge {
                    web.sync(web_mode, health.as_ref().and_then(|h| h.web_mode.clone()), |m| post_web_mode(m, true));
                    if let Some(wanted) = opts.private_mode {
                        private.sync(wanted, health.as_ref().and_then(|h| h.private_mode), |v| post_private(*v, true));
                    }
                    let mut payload = json!({"text": text, "source": source, "turn": opts.turn});
                    if opts.interrupt {
                        payload["interrupt"] = json!(true);
                        payload["cut_turn"] = json!(opts.cut_turn);
                        payload["spoken"] = json!(opts.spoken);
                    }
                    if !wav.is_empty() {
                        payload["wav"] = json!(wav);
                    }
                    if let Some(q) = &opts.quote {
                        payload["quote"] = json!({"text": q.text, "role": q.role});
                    }
                    if !opts.images.is_empty() {
                        payload["images"] = json!(opts.images);
                    }
                    if let Err(err) = chat.post("/v1/utterance", payload, &local) {
                        let _ = tx.send(BackendEvent::Error(err));
                    }
                    if !wav.is_empty() {
                        let _ = std::fs::remove_file(&wav);
                    }
                } else if model {
                    let _ = tx.send(BackendEvent::Error(
                        "Мост ядра недоступен. Локальные команды не выполняются в обход ядра.".into(),
                    ));
                    if !opts.images.is_empty() {
                        let _ = tx.send(BackendEvent::ModelNote("Изображение не передано модели: ядро помощника недоступно.".into()));
                    }
                    let asked = ContextMessage::quoted(&text, opts.quote.as_ref());
                    match ask_model_fallback(&asked.with_quote(), &chat.history, &stop_flag, &tx) {
                        Ok(full) => {
                            if !chat.id.is_empty() {
                                let mut history = chat.history.clone();
                                history.push(asked);
                                history.push(ContextMessage::new("assistant", &full));
                                local.lock().insert(chat.id.clone());
                                let _ = tx.send(BackendEvent::Context { chat: chat.id.clone(), history });
                            }
                            let _ = tx.send(BackendEvent::Done(full));
                        }
                        Err(err) => {
                            let _ = tx.send(BackendEvent::Error(err));
                        }
                    }
                } else {
                    let _ = tx.send(BackendEvent::Error("Нет связи с локальным ядром.".into()));
                }
            }
        }
    }
}

fn event_loop(tx: Sender<BackendEvent>) {
    loop {
        match ureq::get(&format!("{}/v1/events", bridge()))
            .timeout(Duration::from_secs(3600))
            .call()
        {
            Ok(resp) => {
                let mut reader = BufReader::new(resp.into_reader());
                let mut line = String::new();
                let mut streamed = String::new();
                loop {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) => break,
                        Ok(_) => handle_event_line(line.trim(), &tx, &mut streamed),
                        Err(_) => break,
                    }
                }
            }
            Err(_) => thread::sleep(Duration::from_millis(700)),
        }
    }
}

fn handle_event_line(line: &str, tx: &Sender<BackendEvent>, streamed: &mut String) {
    if line.is_empty() {
        return;
    }
    let Ok(value) = serde_json::from_str::<Value>(line) else {
        return;
    };
    let chat = value.get("chat_id").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let turn = value.get("turn").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let tagged = |event: BackendEvent| if turn.is_empty() { event } else { BackendEvent::InTurn(turn.clone(), Box::new(event)) };
    let feed = |event: BackendEvent| {
        let event = tagged(event);
        let _ = tx.send(if chat.is_empty() { event } else { BackendEvent::InChat(chat.clone(), Box::new(event)) });
    };
    match value.get("event").and_then(|v| v.as_str()).unwrap_or("") {
        "context" => {
            if let Ok(history) = serde_json::from_value::<Vec<ContextMessage>>(value["history"].clone()) {
                let _ = tx.send(BackendEvent::Context { chat: chat.clone(), history });
            }
        }
        "hello" => {
            let tx = tx.clone();
            thread::spawn(move || {
                let _ = tx.send(BackendEvent::Health(probe_health()));
                if let Ok(value) = bridge_get("/v1/models") {
                    let _ = tx.send(BackendEvent::Models { tag: "load".into(), value });
                }
            });
        }
        "models" => {
            let _ = tx.send(BackendEvent::Models { tag: String::new(), value: value.clone() });
        }
        "model_note" => {
            let text = value.get("text").and_then(|v| v.as_str()).unwrap_or("");
            if !text.is_empty() {
                feed(BackendEvent::ModelNote(text.to_string()));
            }
        }
        "summary" => {
            if value["summary"].is_object() {
                let _ = tx.send(BackendEvent::Summary { chat: chat.clone(), summary: value["summary"].clone() });
            }
        }
        "stream" => {
            let delta = value.get("delta").and_then(|v| v.as_str()).unwrap_or("");
            if value.get("replace").and_then(|v| v.as_bool()).unwrap_or(false) {
                streamed.clear();
            }
            if !delta.is_empty() {
                streamed.push_str(delta);
                feed(BackendEvent::Token(streamed.clone()));
            }
        }
        "stream_done" => {
            remember_source(&value);
            let text = value.get("text").and_then(|v| v.as_str()).unwrap_or("").to_string();
            streamed.clear();
            feed(BackendEvent::Done(text));
        }
        "chat" => {
            remember_source(&value);
            let role = value.get("role").and_then(|v| v.as_str()).unwrap_or("");
            let text = value.get("text").and_then(|v| v.as_str()).unwrap_or("");
            if role == "assistant" && !text.is_empty() {
                let streaming = value.get("streaming").and_then(|v| v.as_bool()).unwrap_or(false);
                if !streaming {
                    feed(BackendEvent::Done(text.to_string()));
                }
            }
        }
        "confirm" => {
            let _ = tx.send(tagged(BackendEvent::Confirm {
                id: value.get("id").and_then(|v| v.as_str()).unwrap_or("").into(),
                title: value.get("title").and_then(|v| v.as_str()).unwrap_or("Подтверждение").into(),
                body: value.get("body").and_then(|v| v.as_str()).unwrap_or("").into(),
            }));
        }
        "action" => {
            feed(BackendEvent::Action {
                name: value.get("name").and_then(|v| v.as_str()).unwrap_or("").into(),
                stage: value.get("stage").and_then(|v| v.as_str()).unwrap_or("").into(),
                target: value.get("target").and_then(|v| v.as_str()).unwrap_or("").into(),
                note: value.get("note").and_then(|v| v.as_str()).unwrap_or("").into(),
                files: value
                    .get("files")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|f| f.as_str()).filter(|f| !f.is_empty()).take(40).map(String::from).collect())
                    .unwrap_or_default(),
            });
        }
        "notice" => {
            remember_source(&value);
            let text = value.get("text").and_then(|v| v.as_str()).unwrap_or("");
            if !text.is_empty() {
                let _ = tx.send(BackendEvent::Notice(text.to_string()));
            }
        }
        "reminder" => {
            let text = value.get("text").and_then(|v| v.as_str()).unwrap_or("");
            if !text.is_empty() {
                let private = value.get("private").and_then(|v| v.as_bool()).unwrap_or(false);
                let _ = tx.send(BackendEvent::Reminder { text: text.to_string(), private });
            }
        }
        "clarify" => {
            remember_source(&value);
            let text = value.get("text").and_then(|v| v.as_str()).unwrap_or("Уточни команду.");
            let _ = tx.send(BackendEvent::Clarify(text.to_string()));
        }
        "watch" => {
            let _ = tx.send(BackendEvent::Watch {
                active: value.get("active").and_then(|v| v.as_bool()).unwrap_or(false),
                title: value.get("title").and_then(|v| v.as_str()).unwrap_or("").into(),
            });
        }
        "idle" => {
            feed(BackendEvent::Idle);
        }
        "state" => {
            let state = value.get("state").and_then(|v| v.as_str()).unwrap_or("");
            // Обычные рабочие состояния уже видны в заголовке и не требуют уведомления.
            let routine = matches!(state, "ожидание" | "выполнение" | "обработка" | "озвучивание" | "запись" | "распознавание");
            if !state.is_empty() && !routine {
                let _ = tx.send(BackendEvent::Notice(state.to_string()));
            }
        }
        _ => {}
    }
}

fn probe_health() -> Health {
    // Опрос закрытого порта в Windows занимает около двух секунд.
    let servers = !crate::paths::no_model(&crate::paths::project_root());
    let llama = servers && get_ok(&crate::paths::llama_url("/health"));
    let openjarvis = servers && get_ok(&crate::paths::agent_url("/health"));
    let mut health = Health {
        llama,
        openjarvis,
        bridge: false,
        llama_detail: if llama { "готов".into() } else { "нет связи".into() },
        openjarvis_detail: if openjarvis {
            "готов".into()
        } else {
            "нет связи".into()
        },
        bridge_detail: "нет связи".into(),
        owner_status: String::new(),
        watch: false,
        confirm_text: false,
        client_trusted: true,
        private_mode: None,
        web_mode: None,
    };
    if let Ok(resp) = ureq::get(&format!("{}/health", bridge()))
        .timeout(Duration::from_secs(2))
        .call()
    {
        if resp.status() == 200 {
            health.bridge = true;
            health.bridge_detail = "готов".into();
            if let Ok(value) = resp.into_json::<Value>() {
                health.owner_status = value
                    .get("owner_status")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .into();
                health.watch = value.get("watch").and_then(|v| v.as_bool()).unwrap_or(false);
                health.confirm_text = value.get("confirm_text").and_then(|v| v.as_bool()).unwrap_or(false);
                health.client_trusted = value.get("client_trusted").and_then(|v| v.as_bool()).unwrap_or(true);
                health.private_mode = value.get("private_mode").and_then(|v| v.as_bool());
                health.web_mode = value.get("web_mode").and_then(|v| v.as_str()).map(String::from);
            }
        }
    }
    health
}

fn get_ok(url: &str) -> bool {
    ureq::get(url)
        .timeout(Duration::from_secs(2))
        .call()
        .map(|r| r.status() == 200)
        .unwrap_or(false)
}

fn post_json(path: &str, body: Value) -> Result<Value, String> {
    post_json_timeout(path, body, 30)
}

fn post_json_timeout(path: &str, body: Value, timeout_secs: u64) -> Result<Value, String> {
    let response = ureq::post(&format!("{}{path}", bridge()))
        .timeout(Duration::from_secs(timeout_secs))
        .send_json(body)
        .map_err(|e| match e {
            ureq::Error::Transport(t) if t.kind() == ureq::ErrorKind::ConnectionFailed => "Ядро помощника недоступно. Проверьте связь в разделе «Сервис».".to_string(),
            ureq::Error::Status(403, _) => "Ядро не принимает команды из этого окна. Запустите Элфина ярлыком под учётной записью владельца.".to_string(),
            e => format!("Мост ядра: {e}"),
        })?;
    response.into_json().map_err(|e| e.to_string())
}

fn ask_model_fallback(
    text: &str,
    history: &[ContextMessage],
    stop: &AtomicBool,
    tx: &Sender<BackendEvent>,
) -> Result<String, String> {
    let url = if get_ok(&crate::paths::agent_url("/health")) {
        crate::paths::agent_url("/v1/chat/completions")
    } else {
        crate::paths::llama_url("/v1/chat/completions")
    };
    if stop.load(Ordering::Relaxed) {
        return Err("Остановлено.".into());
    }
    let mut messages = vec![json!({"role": "system", "content": crate::i18n::prompt("Ты Элфин, локальный помощник. Отвечай по-русски. На приветствие отвечай коротко. На вопрос сначала разберись в условии, затем дай прямой ответ. Мост команд сейчас недоступен.")})];
    // Запасной путь без моста: только реплики, в пределах окна модели.
    let plain: Vec<&ContextMessage> = history
        .iter()
        .filter(|m| matches!(m.role.as_str(), "user" | "assistant") && !m.content.is_empty() && !m.extra.contains_key("tool_calls"))
        .collect();
    let n_ctx = ureq::get(&crate::paths::llama_url("/props"))
        .timeout(Duration::from_secs(2))
        .call()
        .ok()
        .and_then(|r| r.into_json::<Value>().ok())
        .and_then(|v| v["default_generation_settings"]["n_ctx"].as_u64())
        .unwrap_or(14336) as usize;
    let mut room = (n_ctx.saturating_sub(2000) * 2).saturating_sub(text.chars().count());
    let mut start = plain.len();
    while start > 0 {
        let size = plain[start - 1].content.chars().count() + 16;
        if size > room {
            break;
        }
        room -= size;
        start -= 1;
    }
    while start < plain.len() && plain[start].role != "user" {
        start += 1;
    }
    messages.extend(plain[start..].iter().map(|m| json!({"role": m.role, "content": m.with_quote()})));
    messages.push(json!({"role": "user", "content": text}));
    let payload = json!({
        "model": "jarvis35",
        "stream": false,
        "messages": messages
    });
    let response = ureq::post(&url)
        .timeout(Duration::from_secs(180))
        .send_json(payload)
        .map_err(|e| format!("Ошибка запроса: {e}"))?;
    let value: Value = response.into_json().map_err(|e| e.to_string())?;
    let content = value["choices"][0]["message"]["content"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_string();
    if content.is_empty() {
        return Err("Пустой ответ модели.".into());
    }
    let _ = tx.send(BackendEvent::Token(content.clone()));
    Ok(content)
}

pub fn ask_vision(prompt: &str, image_b64: &str) -> Result<String, String> {
    let payload = json!({
        "model": "jarvis35",
        "stream": false,
        "messages": [{
            "role": "user",
            "content": [
                {"type": "text", "text": crate::i18n::prompt(prompt)},
                {"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{image_b64}")}}
            ]
        }]
    });
    let response = ureq::post(&crate::paths::llama_url("/v1/chat/completions"))
        .timeout(Duration::from_secs(180))
        .send_json(payload)
        .map_err(|e| format!("Зрение недоступно: {e}"))?;
    let value: Value = response.into_json().map_err(|e| e.to_string())?;
    let content = value["choices"][0]["message"]["content"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_string();
    if content.is_empty() {
        Err("Пустой ответ зрения.".into())
    } else {
        Ok(content)
    }
}

pub fn bridge_get(path: &str) -> Result<Value, String> {
    let response = ureq::get(&format!("{}{path}", bridge()))
        .timeout(Duration::from_secs(8))
        .call()
        .map_err(|e| e.to_string())?;
    response.into_json().map_err(|e| e.to_string())
}

pub fn bridge_post(path: &str, body: Value) -> Result<Value, String> {
    post_json(path, body)
}

pub fn bridge_post_timeout(path: &str, body: Value, timeout_secs: u64) -> Result<Value, String> {
    post_json_timeout(path, body, timeout_secs)
}

#[cfg(test)]
mod tests {
    use super::ModeSync;

    fn run(sync: &mut ModeSync<bool>, wanted: bool, reported: Option<bool>) -> Option<bool> {
        let mut sent = None;
        sync.sync(wanted, reported, |v| {
            sent = Some(*v);
            true
        });
        sent
    }

    #[test]
    fn private_mode_is_sent_only_on_change() {
        let mut sync = ModeSync::default();
        assert_eq!(run(&mut sync, false, Some(false)), None);
        assert_eq!(run(&mut sync, false, Some(false)), None);
        assert_eq!(run(&mut sync, true, None), Some(true));
        assert_eq!(run(&mut sync, true, Some(true)), None);
        assert_eq!(run(&mut sync, true, None), None);
        assert_eq!(run(&mut sync, false, None), Some(false));
        assert_eq!(run(&mut sync, false, Some(false)), None);
    }

    #[test]
    fn private_mode_is_restored_after_core_restart_or_failure() {
        let mut sync = ModeSync::default();
        assert_eq!(run(&mut sync, true, Some(false)), Some(true));
        assert_eq!(run(&mut sync, true, Some(false)), Some(true));
        sync.sync(false, None, |_| false);
        assert_eq!(run(&mut sync, false, None), Some(false));
    }

    #[test]
    fn web_mode_is_sent_only_on_change() {
        let mut sync = ModeSync::<String>::default();
        let mut sent = Vec::new();
        for (wanted, reported) in [
            ("on_request", Some("on_request")),
            ("on_request", Some("on_request")),
            ("auto", None),
            ("auto", Some("auto")),
            ("auto", None),
            ("auto", Some("on_request")),
        ] {
            sync.sync(wanted.into(), reported.map(String::from), |m| {
                sent.push(m.clone());
                true
            });
        }
        assert_eq!(sent, ["auto", "auto"]);
    }
}
