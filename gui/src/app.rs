use std::path::{Path, PathBuf};
use crate::style::{apply_style, install_fonts, window_icon};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Instant;

use parking_lot::Mutex;

use eframe::CreationContext;
use egui::{
    Align2, Color32, FontId, Key, Pos2, Rect, RichText, Sense, Stroke, Vec2, ViewportCommand,
};
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::actions::{self, ActionStep};
use crate::audio::{
    default_input_name, default_output_name, list_input_devices, list_output_devices, list_tts_voices,
    load_prefs, normalize_quiet, peak_level, save_prefs, transcribe_wav, write_wav_mono,
    AudioPrefs, MicMeter, SttWorker,
};
use crate::backend::{ask_vision, Backend, BackendEvent, Health};
use crate::draw::{
    build_points, paint_floor, paint_globe, paint_icon, paint_mark, paint_orb_wave, paint_sparkline,
    paint_wave, paint_wordmark, tray_icon_rgba, GlobePoint, GlobeView, LandMask,
};
use crate::markdown::{attachment_markdown, install as install_markdown, looks_rich, natural_width, paint_rich};
use egui_commonmark::CommonMarkCache;
use crate::server::{
    list_chat_models, probe_status, profile_label, profile_spec, restart_agent, restart_model,
    save_selected_model, selected_model_rel, ChatModel, ServerStatus,
};
use crate::store::{format_next, LessonItem, MemoryItem, RuleItem, Store, TaskItem};
use crate::telemetry::{Metrics, Telemetry};
use crate::tools::{open_file, open_folder};
use crate::theme::*;

mod bug_report;
mod chat_menu;
mod chat_panel;
mod found_files;
mod gallery;
mod help;
mod language;
mod live_turn;
mod local_models;
mod mcp_page;
mod models;
mod no_model;
mod overview;
mod pc_panel;
mod skills_page;
mod dictation;
mod startup;
mod updates;
use crate::chats::{ChatLine, ChatStore};

const HEADER_H: f32 = 52.0;
const SIDE_W: f32 = 232.0;
const SIDE_W_MIN: f32 = 68.0;

const TRAY_SCALE: f32 = 0.8;
const TRAY_MENU_W: f32 = 360.0 * TRAY_SCALE;
const TRAY_PAD: f32 = 12.0 * TRAY_SCALE;
const TRAY_ROW_H: f32 = 42.0 * TRAY_SCALE;
const TRAY_ROW_STEP: f32 = 46.0 * TRAY_SCALE;
const TRAY_ITEMS_TOP: f32 = 88.0 * TRAY_SCALE;
const TRAY_ITEM_COUNT: usize = 10;
const TRAY_MENU_H: f32 =
    TRAY_ITEMS_TOP + (TRAY_ITEM_COUNT as f32 - 1.0) * TRAY_ROW_STEP + TRAY_ROW_H + TRAY_PAD;

const ENROLL_PHRASES: [&str; 8] = [
    "Сегодня ясная погода и спокойный ветер.",
    "Открой, пожалуйста, рабочий блокнот.",
    "Проверь загрузку процессора и памяти.",
    "Мне нужно короткое подтверждение голосом.",
    "Запомни учебный факт для проверки.",
    "Сколько сейчас времени на этом компьютере?",
    "Переключи окно и продолжи разговор.",
    "Это контрольная фраза для профиля.",
];
use crate::widgets::{
    self, TrPaint, TrTip, banner, button_ex, button_width, buttons_width, card, choice, combo, combo_item,
    danger_button, divider, empty_state, field, field_ex, fixed, ghost_button, hint, icon_action,
    item_card, label, meta_row, page, page_header, page_header_with, paint_composer, pill,
    primary_button, row, ru_label, scroll, section, section_with, setting, split_row, status_color,
    strong, submitted, text_fit, toggle_row, two_cols, wrap_row, ButtonKind,
    CONTROL_H, GAP_L, GAP_M, GAP_S, GUTTER, PAGE_PAD,
};

#[derive(Clone)]
pub struct Launch {
    pub demo: bool,
    pub visual: Option<String>,
    /// Поднимать серверы и ядро при открытии окна.
    pub autostart: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Window,
    Command,
    Fullscreen,
    Compact,
    Tray,
}


#[derive(Clone)]
struct Notice {
    text: String,
    read: bool,
}

enum ListenEvent {
    Recognizing,
    Done(String),
    Error(String),
}

pub struct JarvisApp {
    launch: Launch,
    root: PathBuf,
    mode: Mode,
    page: String,
    demo: bool,
    visual: String,
    store: Store,
    backend: Option<Backend>,
    telemetry: Telemetry,
    metrics: Metrics,
    display_cpu: f32,
    display_ram: f32,
    display_gpu: f32,
    display_vram: f32,
    mic: MicMeter,
    input_level: f32,
    output_level: f32,
    wave_particle: f32,
    wave_phase: f32,
    ring_phase: f32,
    output_bits: Arc<AtomicU32>,
    live: live_turn::LiveTurn,
    models: models::Models,
    token_saved: Instant,
    health: Health,
    connected: bool,
    confirm_id: String,
    confirm_title: String,
    confirm_body: String,
    watch_active: bool,
    watch_title: String,
    wake_enabled: bool,
    pending_source: String,
    pending_wav: String,
    enroll_step: usize,
    enroll_busy: bool,
    enroll_rx: Option<std::sync::mpsc::Receiver<Result<serde_json::Value, String>>>,
    status: String,
    draft: String,
    last_phrase: String,
    messages: Vec<ChatLine>,
    chats: ChatStore,
    chats_open: bool,
    chat_delete: Option<String>,
    nav_collapsed: bool,
    /// Текущий ход начат или шёл в приватном режиме.
    private_turn: bool,
    tasks: Vec<TaskItem>,
    rules: Vec<RuleItem>,
    memory: Vec<MemoryItem>,
    lessons: Vec<LessonItem>,
    skills: skills_page::SkillsPage,
    mcp: mcp_page::McpPage,
    notices: Vec<Notice>,
    attachments: Vec<String>,
    chat_menu: chat_menu::ChatMenu,
    gallery: gallery::Gallery,
    frame: crate::window_frame::WindowFrame,
    chats_w: f32,
    web_mode: String,
    private_mode: bool,
    mic_enabled: bool,
    voice_live: bool,
    listening: bool,
    listen_stop: Arc<AtomicBool>,
    listen_rx: Option<std::sync::mpsc::Receiver<ListenEvent>>,
    listen_started: Instant,
    listen_heard: bool,
    listen_quiet_since: Option<Instant>,
    listen_voice_since: Option<Instant>,
    listen_noise: f32,
    stt: Option<Arc<SttWorker>>,
    stt_rx: Option<std::sync::mpsc::Receiver<Result<SttWorker, String>>>,
    stt_fallback: bool,
    wake: Option<Arc<SttWorker>>,
    wake_rx: Option<std::sync::mpsc::Receiver<Result<SttWorker, String>>>,
    audio_prefs: AudioPrefs,
    audio_inputs: Vec<String>,
    audio_outputs: Vec<String>,
    default_input: String,
    default_output: String,
    tts_voices: Vec<String>,
    tts_voice: String,
    language: language::LanguageUi,
    pc_probe: crate::pcinfo::PcProbe,
    tts_rate: i32,
    talk_preset: String,
    talk_address: String,
    talk_emotion: String,
    talk_profanity: String,
    server_status: ServerStatus,
    server_choice: String,
    server_choice_manual: bool,
    chat_models: Vec<ChatModel>,
    model_choice: String,
    model_choice_manual: bool,
    server_busy: bool,
    server_rx: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
    server_status_rx: Option<std::sync::mpsc::Receiver<ServerStatus>>,
    last_server: Instant,
    restart_dialog: bool,
    agent_busy: bool,
    agent_rx: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
    run_confirm: Option<PathBuf>,
    close_to_tray: bool,
    busy: bool,
    palette_open: bool,
    palette: String,
    close_dialog: bool,
    vision_started: Instant,
    vision_png: Option<Vec<u8>>,
    vision_tex: Option<egui::TextureHandle>,
    md_cache: CommonMarkCache,
    toast: String,
    toast_until: Instant,
    task_title: String,
    task_goal: String,
    rule_name: String,
    rule_minutes: String,
    memory_query: String,
    memory_draft: String,
    memory_paused: bool,
    vision_text: String,
    vision_rx: Option<std::sync::mpsc::Receiver<(Option<Vec<u8>>, String)>>,
    land: LandMask,
    points_cmd: Vec<GlobePoint>,
    points_mini: Vec<GlobePoint>,
    started: Instant,
    last_tick: Instant,
    last_health: Instant,
    tray: Option<TrayIcon>,
    tray_menu: bool,
    tray_anchor: Option<(f64, f64, f64, f64)>,
    tray_return_mode: Mode,
    tray_return_page: String,
    tray_return_pos: Option<(i32, i32)>,
    tray_opened_at: Instant,
    client_hidden: bool,
    restore_client_pos: bool,
    hotkeys: Option<GlobalHotKeyManager>,
    clock: String,
    applied_mode: Option<Mode>,
    mode_hold: u8,
    orb_expanded: bool,
    orb_drag: Option<(i32, i32)>,
    startup: startup::Startup,
    local_models: local_models::LocalModels,
    no_model: no_model::NoModel,
    updates: updates::Updates,
    dictation: dictation::DictationUi,
}

static TRAY_QUEUE: Mutex<Vec<TrayIconEvent>> = Mutex::new(Vec::new());

impl JarvisApp {
    pub fn new(cc: &CreationContext<'_>, launch: Launch) -> Self {
        apply_style(&cc.egui_ctx);
        install_markdown(&cc.egui_ctx);
        let root = find_root();
        let demo = launch.demo;
        let visual = launch.visual.clone().unwrap_or_default();
        let mut store = Store::open(root.clone(), demo);
        let _ = &mut store;
        let land = LandMask::load();
        let points_cmd = build_points(&land, 2.3);
        let points_mini = build_points(&land, 3.4);
        let audio_prefs = load_prefs();
        let mut app = Self {
            launch: launch.clone(),
            root: root.clone(),
            mode: Mode::Window,
            page: "chat".into(),
            demo,
            visual: visual.clone(),
            store: Store::open(root.clone(), demo),
            backend: if demo { None } else { Some(Backend::start()) },
            telemetry: Telemetry::new(),
            metrics: Metrics::default(),
            display_cpu: 0.0,
            display_ram: 0.0,
            display_gpu: 0.0,
            display_vram: 0.0,
            mic: MicMeter::start_with(audio_prefs.input.clone()),
            input_level: 0.0,
            output_level: 0.0,
            wave_particle: 0.0,
            wave_phase: 0.0,
            ring_phase: 0.0,
            output_bits: Arc::new(AtomicU32::new(0)),
            live: Default::default(),
            models: Default::default(),
            token_saved: Instant::now(),
            health: Health {
                llama: false,
                openjarvis: false,
                bridge: false,
                llama_detail: "проверка".into(),
                openjarvis_detail: "проверка".into(),
                bridge_detail: "проверка".into(),
                owner_status: String::new(),
                watch: false,
                confirm_text: false,
                client_trusted: true,
                private_mode: None,
                web_mode: None,
            },
            connected: demo,
            confirm_id: String::new(),
            confirm_title: String::new(),
            confirm_body: String::new(),
            watch_active: false,
            watch_title: String::new(),
            wake_enabled: false,
            pending_source: "text".into(),
            pending_wav: String::new(),
            enroll_step: 0,
            enroll_busy: false,
            enroll_rx: None,
            status: if demo { "Готов".into() } else { "Проверяю связь".into() },
            draft: String::new(),
            last_phrase: String::new(),
            messages: Vec::new(),
            chats: ChatStore::open(None),
            chats_open: false,
            chat_delete: None,
            nav_collapsed: false,
            private_turn: false,
            tasks: Vec::new(),
            rules: Vec::new(),
            memory: Vec::new(),
            lessons: Vec::new(),
            skills: Default::default(),
            mcp: Default::default(),
            notices: Vec::new(),
            attachments: Vec::new(),
            chat_menu: Default::default(),
            gallery: Default::default(),
            frame: Default::default(),
            chats_w: chat_panel::CHATS_W,
            web_mode: if demo { "offline".into() } else { "on_request".into() },
            private_mode: false,
            mic_enabled: true,
            voice_live: false,
            listening: false,
            listen_stop: Arc::new(AtomicBool::new(false)),
            listen_rx: None,
            listen_started: Instant::now(),
            listen_heard: false,
            listen_quiet_since: None,
            listen_voice_since: None,
            listen_noise: 0.002,
            stt: None,
            stt_rx: None,
            stt_fallback: false,
            wake: None,
            wake_rx: None,
            audio_prefs,
            audio_inputs: Vec::new(),
            audio_outputs: Vec::new(),
            default_input: String::new(),
            default_output: String::new(),
            tts_voices: Vec::new(),
            tts_voice: String::new(),
            language: Default::default(),
            pc_probe: Default::default(),
            tts_rate: 0,
            talk_preset: "jarvis".into(),
            talk_address: "ty".into(),
            talk_emotion: "normal".into(),
            talk_profanity: "off".into(),
            server_status: ServerStatus::default(),
            server_choice: if demo { "vision".into() } else { crate::launcher::saved_profile(&root) },
            server_choice_manual: false,
            chat_models: Vec::new(),
            model_choice: String::new(),
            model_choice_manual: false,
            server_busy: false,
            server_rx: None,
            server_status_rx: None,
            last_server: Instant::now() - std::time::Duration::from_secs(8),
            restart_dialog: false,
            agent_busy: false,
            agent_rx: None,
            run_confirm: None,
            close_to_tray: true,
            busy: false,
            palette_open: false,
            palette: String::new(),
            close_dialog: false,
            vision_started: Instant::now(),
            vision_png: None,
            vision_tex: None,
            md_cache: CommonMarkCache::default(),
            toast: String::new(),
            toast_until: Instant::now(),
            task_title: String::new(),
            task_goal: String::new(),
            rule_name: String::new(),
            rule_minutes: "30".into(),
            memory_query: String::new(),
            memory_draft: String::new(),
            memory_paused: false,
            vision_text: String::new(),
            vision_rx: None,
            land,
            points_cmd,
            points_mini,
            started: Instant::now(),
            last_tick: Instant::now() - std::time::Duration::from_secs(2),
            last_health: Instant::now() - std::time::Duration::from_secs(5),
            tray: None,
            tray_menu: visual == "tray",
            tray_anchor: None,
            tray_return_mode: Mode::Window,
            tray_return_page: "chat".into(),
            tray_return_pos: None,
            tray_opened_at: Instant::now(),
            client_hidden: false,
            restore_client_pos: false,
            hotkeys: None,
            clock: String::new(),
            applied_mode: None,
            mode_hold: 0,
            orb_expanded: true,
            orb_drag: None,
            startup: Default::default(),
            local_models: Default::default(),
            no_model: Default::default(),
            updates: Default::default(),
            dictation: Default::default(),
        };
        app.apply_visual();
        app.load_ui_prefs();
        app.init_language();
        app.refresh_chat_models();
        app.refresh_lists();
        app.refresh_audio_devices();
        app.refresh_tts_voices();
        app.save_ui_prefs();
        app.reconcile_audio_devices();
        app.push_language();
        app.push_talk_style();
        app.request_server_status();
        if demo {
            app.messages.push(ChatLine {
                step: None,
                quote: None,
                private: false,
                role: "system".into(),
                text: "Демонстрационный режим. Внешние действия, сеть и модель отключены.".into(),
            });
            if matches!(visual.as_str(), "chat" | "chats" | "collapsed" | "private") || visual.is_empty() && demo {
                app.messages.push(ChatLine {
                    step: None,
                    quote: None,
                    private: false,
                    role: "user".into(),
                    text: "Сравни заказы за ноябрь и декабрь.".into(),
                });
                app.messages.push(ChatLine {
                    step: None,
                    quote: None,
                    private: false,
                    role: "assistant".into(),
                    text: "В декабре закрыто на 124 заказа больше.".into(),
                });
                app.messages.push(ChatLine {
                    step: None,
                    quote: None,
                    private: false,
                    role: "assistant".into(),
                    text: "## Сводка\n\n**Декабрь** выше ноября. Подробности: [отчёт](https://example.com).\n\n| Месяц | Заказы |\n| --- | --- |\n| Ноябрь | 310 |\n| Декабрь | 434 |\n\n```chart\nbar\ntitle: Заказы\nНоябрь: 310\nДекабрь: 434\n```\n\n![знак](assets/elfin-256.png)".into(),
                });
            }
            if visual == "actions" {
                app.fill_actions_fixture();
            }
            app.notices.push(Notice {
                text: "Демо: уведомления не уходят наружу.".into(),
                read: false,
            });
        }
        app.init_chats();
        if !demo {
            crate::audio::warm_up_voice(app.voice_option());
            if launch.autostart {
                app.begin_startup();
                app.init_updates(&cc.egui_ctx);
            }
            let ctx = cc.egui_ctx.clone();
            crate::launcher::watch_instance(move || {
                wake_jarvis_window();
                ctx.request_repaint();
            });
        }
        app.tray = build_tray();
        app.hotkeys = register_hotkeys();
        app.bind_dictation_hotkey();
        install_tray_wake(&cc.egui_ctx);
        crate::orb_alpha::remember_hwnd_from_handle(cc);
        app
    }

    fn apply_visual(&mut self) {
        match self.visual.as_str() {
            "command" => {
                self.frame.size = Vec2::new(1672.0, 941.0);
                self.mode = Mode::Command;
                self.page = "overview".into();
                self.status = "Слушаю".into();
                self.last_phrase = "Элфин, покажи задачи на сегодня".into();
                self.input_level = 0.62;
                self.web_mode = "auto".into();
                self.clock = "16:49".into();
            }
            "chat" | "actions" | "chats" | "collapsed" | "private" => {
                self.mode = Mode::Window;
                self.page = "chat".into();
                self.status = "Готов".into();
                self.connected = true;
            }
            "orb" => {
                self.mode = Mode::Compact;
                self.orb_expanded = true;
                self.status = "Готов".into();
                self.last_phrase = "Отчёт за декабрь готов.".into();
            }
            "tray" => {
                self.mode = Mode::Tray;
                self.status = "Готовлю ответ".into();
                self.tray_menu = true;
            }
            _ => {
                if !self.demo {
                    self.page = "chat".into();
                    self.mode = Mode::Window;
                }
            }
        }
    }

    fn refresh_lists(&mut self) {
        self.tasks = self.store.list_tasks();
        self.rules = self.store.list_rules();
        self.memory = self.store.list_memory(&self.memory_query);
        self.memory_paused = self.store.memory_paused();
        self.lessons = self.store.list_lessons();
    }

    fn refresh_chat_models(&mut self) {
        self.chat_models = list_chat_models(&self.root);
        let exists = self
            .chat_models
            .iter()
            .any(|item| item.rel.eq_ignore_ascii_case(&self.model_choice));
        if !exists {
            self.model_choice = selected_model_rel(&self.root);
            if !self
                .chat_models
                .iter()
                .any(|item| item.rel.eq_ignore_ascii_case(&self.model_choice))
            {
                if let Some(first) = self.chat_models.first() {
                    self.model_choice = first.rel.clone();
                }
            }
        }
    }

    fn selected_model_label(&self) -> String {
        self.chat_models
            .iter()
            .find(|item| item.rel.eq_ignore_ascii_case(&self.model_choice))
            .map(|item| item.label.clone())
            .unwrap_or_else(|| {
                Path::new(&self.model_choice)
                    .file_stem()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "не выбрана".into())
            })
    }

    fn rel_from_loaded_model(&self, loaded: &str) -> Option<String> {
        if loaded.is_empty() {
            return None;
        }
        let loaded_norm = loaded.replace('/', "\\").to_lowercase();
        let loaded_name = Path::new(loaded)
            .file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        // Сначала точное совпадение пути: одноимённые файлы могут лежать в разных папках.
        let exact = self.chat_models.iter().find(|item| {
            self.root.join(&item.rel).to_string_lossy().replace('/', "\\").to_lowercase() == loaded_norm
        });
        if let Some(item) = exact {
            return Some(item.rel.clone());
        }
        self.chat_models.iter().find_map(|item| {
            let rel = item.rel.to_lowercase();
            let name = Path::new(&item.rel)
                .file_name()
                .map(|value| value.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if loaded_norm.ends_with(&rel) || (!loaded_name.is_empty() && loaded_name == name) {
                Some(item.rel.clone())
            } else {
                None
            }
        })
    }

    fn refresh_audio_devices(&mut self) {
        self.audio_inputs = list_input_devices();
        self.audio_outputs = list_output_devices();
        self.default_input = default_input_name().unwrap_or_default();
        self.default_output = default_output_name().unwrap_or_default();
    }

    fn refresh_tts_voices(&mut self) {
        self.tts_voices = list_tts_voices();
        if self.tts_voice.is_empty()
            || !self.tts_voices.iter().any(|name| name == &self.tts_voice)
        {
            let pack = crate::i18n::active();
            let mut prefer: Vec<String> = pack.list("voice", "preferred").iter().map(|v| v.to_lowercase()).collect();
            if prefer.is_empty() && pack.source {
                prefer = vec!["aidar".into(), "irina".into(), "ru-ru".into()];
            }
            self.tts_voice = self
                .tts_voices
                .iter()
                .find(|name| prefer.iter().any(|v| name.to_lowercase().contains(v.as_str())))
                .cloned()
                .or_else(|| self.tts_voices.first().cloned())
                .unwrap_or_default();
        }
    }

    fn voice_option(&self) -> Option<String> {
        if self.tts_voice.is_empty() {
            None
        } else {
            Some(self.tts_voice.clone())
        }
    }

    fn push_talk_style(&self) {
        if self.demo {
            return;
        }
        if let Some(backend) = &self.backend {
            backend.post_json(
                "/v1/style",
                serde_json::json!({
                    "preset": self.talk_preset,
                    "address": self.talk_address,
                    "emotion": self.talk_emotion,
                    "profanity": self.talk_profanity,
                }),
            );
        }
    }

    fn reconcile_audio_devices(&mut self) {
        if let Some(name) = self.audio_prefs.input.clone() {
            if !self.audio_inputs.iter().any(|item| item == &name) {
                self.audio_prefs.input = None;
                let _ = self.mic.switch_device(None);
                save_prefs(&self.audio_prefs);
            }
        }
        if let Some(name) = self.audio_prefs.output.clone() {
            if !self.audio_outputs.iter().any(|item| item == &name) {
                self.audio_prefs.output = None;
                save_prefs(&self.audio_prefs);
            }
        }
        if self.mic.device() != self.audio_prefs.input.as_deref() {
            let _ = self.mic.switch_device(self.audio_prefs.input.clone());
        }
    }

    fn apply_input_device(&mut self, device: Option<String>) {
        match self.mic.switch_device(device.clone()) {
            Ok(()) => {
                self.audio_prefs.input = device;
                save_prefs(&self.audio_prefs);
                self.toast(match self.audio_prefs.input.as_deref() {
                    Some(name) => format!("Запись: {name}"),
                    None => "Запись: как в системе".into(),
                });
            }
            Err(err) => {
                let _ = self.mic.switch_device(self.audio_prefs.input.clone());
                self.toast(err);
            }
        }
    }

    fn apply_output_device(&mut self, device: Option<String>) {
        self.audio_prefs.output = device;
        save_prefs(&self.audio_prefs);
        self.toast(match self.audio_prefs.output.as_deref() {
            Some(name) => format!("Вывод: {name}"),
            None => "Вывод: как в системе".into(),
        });
    }

    fn request_server_status(&mut self) {
        if self.server_status_rx.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.server_status_rx = Some(rx);
        self.last_server = Instant::now();
        std::thread::spawn(move || {
            let _ = tx.send(probe_status());
        });
    }

    fn load_ui_prefs(&mut self) {
        if self.demo {
            return;
        }
        let Ok(text) = std::fs::read_to_string(ui_prefs_path()) else {
            return;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
            return;
        };
        if let Some(mode) = value.get("web_mode").and_then(|v| v.as_str()) {
            if matches!(mode, "offline" | "on_request" | "auto") {
                self.web_mode = mode.into();
            }
        }
        if let Some(flag) = value.get("private_mode").and_then(|v| v.as_bool()) {
            self.private_mode = flag;
        }
        if let Some(flag) = value.get("mic_enabled").and_then(|v| v.as_bool()) {
            self.mic_enabled = flag;
            self.mic.set_enabled(flag);
        }
        if let Some(flag) = value.get("close_to_tray").and_then(|v| v.as_bool()) {
            self.close_to_tray = flag;
        }
        if let Some(flag) = value.get("stop_on_exit").and_then(|v| v.as_bool()) {
            self.startup.stop_on_exit = flag;
        }
        self.frame = crate::window_frame::WindowFrame::read(&value);
        if let Some(flag) = value.get("nav_collapsed").and_then(|v| v.as_bool()) {
            self.nav_collapsed = flag;
        }
        if let Some(flag) = value.get("wake_enabled").and_then(|v| v.as_bool()) {
            self.wake_enabled = flag;
        }
        if let Some(name) = value.get("tts_voice").and_then(|v| v.as_str()) {
            self.tts_voice = name.to_string();
        }
        if let Some(rate) = value.get("tts_rate").and_then(|v| v.as_i64()) {
            self.tts_rate = (rate as i32).clamp(-10, 10);
        }
        if let Some(preset) = value.get("talk_preset").and_then(|v| v.as_str()) {
            if matches!(preset, "jarvis" | "brief" | "detailed" | "formal" | "friendly") {
                self.talk_preset = preset.into();
            }
        }
        if let Some(address) = value.get("talk_address").and_then(|v| v.as_str()) {
            if matches!(address, "ty" | "vy") {
                self.talk_address = address.into();
            }
        }
        if let Some(emotion) = value.get("talk_emotion").and_then(|v| v.as_str()) {
            if matches!(emotion, "calm" | "normal" | "lively" | "vivid") {
                self.talk_emotion = emotion.into();
            }
        }
        if let Some(profanity) = value.get("talk_profanity").and_then(|v| v.as_str()) {
            if matches!(profanity, "off" | "rare" | "sometimes" | "often") {
                self.talk_profanity = profanity.into();
            }
        }
        self.load_dictation_prefs(&value);
    }

    fn save_ui_prefs(&self) {
        if self.demo {
            return;
        }
        let voice = if crate::i18n::localized() {
            if !self.tts_voice.is_empty() && crate::i18n::saved_voice().as_deref() != Some(self.tts_voice.as_str()) {
                crate::i18n::save_voice(&self.tts_voice);
            }
            &self.language.source_voice
        } else {
            &self.tts_voice
        };
        let value = serde_json::json!({
            "web_mode": self.web_mode,
            "private_mode": self.private_mode,
            "mic_enabled": self.mic_enabled,
            "close_to_tray": self.close_to_tray,
            "stop_on_exit": self.startup.stop_on_exit,
            "wake_enabled": self.wake_enabled,
            "nav_collapsed": self.nav_collapsed,
            "window_width": self.frame.size.x.round() as i64,
            "window_height": self.frame.size.y.round() as i64,
            "window_maximized": self.frame.maximized,
            "tts_voice": voice,
            "tts_rate": self.tts_rate,
            "talk_preset": self.talk_preset,
            "talk_address": self.talk_address,
            "talk_emotion": self.talk_emotion,
            "talk_profanity": self.talk_profanity,
        });
        let mut value = value;
        if let (Some(base), Some(extra)) = (value.as_object_mut(), self.dictation_prefs().as_object()) {
            for (key, item) in extra {
                base.insert(key.clone(), item.clone());
            }
        }
        let _ = std::fs::write(ui_prefs_path(), value.to_string());
    }

    fn start_server_restart(&mut self) {
        if self.demo {
            self.toast("В демо-режиме сервер не перезапускается");
            return;
        }
        if self.server_busy || self.agent_busy {
            self.toast("Перезапуск уже выполняется");
            return;
        }
        if self.starting_up() {
            self.toast("Запуск уже выполняется");
            return;
        }
        if self.without_model() {
            self.start_first_model();
            return;
        }
        self.sync_local_model();
        self.restart_dialog = true;
    }

    fn confirm_server_restart(&mut self) {
        self.restart_dialog = false;
        if self.server_busy || self.agent_busy {
            return;
        }
        let profile = self.server_choice.clone();
        let model = self.model_choice.clone();
        let root = self.root.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.server_rx = Some(rx);
        self.server_busy = true;
        self.local_models.failure.clear();
        self.status = "Перезапускаю модель".into();
        self.toast(format!(
            "Перезапуск модели: {}. Это может занять несколько минут.",
            profile_label(&profile)
        ));
        std::thread::spawn(move || {
            let _ = tx.send(restart_model(&root, &profile, &model));
        });
    }

    fn start_agent_restart(&mut self) {
        if self.demo {
            self.toast("В демо-режиме сервер не перезапускается");
            return;
        }
        if self.server_busy || self.agent_busy {
            self.toast("Перезапуск уже выполняется");
            return;
        }
        if self.starting_up() {
            self.toast("Запуск уже выполняется");
            return;
        }
        let profile = if self.server_status.profile.is_empty() {
            self.server_choice.clone()
        } else if self.server_status.profile == "custom" {
            self.server_choice.clone()
        } else {
            self.server_status.profile.clone()
        };
        let root = self.root.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.agent_rx = Some(rx);
        self.agent_busy = true;
        self.status = "Перезапускаю Elfin Agent".into();
        self.toast("Перезапускаю Elfin Agent. Модель не останавливается.");
        std::thread::spawn(move || {
            let _ = tx.send(restart_agent(&root, &profile));
        });
    }

    fn poll_server(&mut self) {
        if let Some(rx) = &self.server_rx {
            if let Ok(result) = rx.try_recv() {
                self.server_busy = false;
                self.server_rx = None;
                match result {
                    Ok(text) => {
                        self.toast(text);
                        self.status = "Готов".into();
                        self.server_choice_manual = false;
                        self.model_choice_manual = false;
                    }
                    Err(err) => {
                        self.local_models.failure = err.chars().take(600).collect();
                        self.toast(err);
                        self.status = "Ошибка сервера".into();
                    }
                }
                self.request_server_status();
                if let Some(backend) = &self.backend {
                    backend.refresh_health();
                }
            }
        }
        if let Some(rx) = &self.agent_rx {
            if let Ok(result) = rx.try_recv() {
                self.agent_busy = false;
                self.agent_rx = None;
                match result {
                    Ok(text) => {
                        self.toast(text);
                        self.status = "Готов".into();
                    }
                    Err(err) => {
                        self.toast(err);
                        self.status = "Ошибка сервера".into();
                    }
                }
                self.request_server_status();
                if let Some(backend) = &self.backend {
                    backend.refresh_health();
                }
            }
        }
        if let Some(rx) = &self.server_status_rx {
            if let Ok(status) = rx.try_recv() {
                self.server_status_rx = None;
                if !self.server_choice_manual
                    && !self.demo
                    && !self.server_busy
                    && crate::launcher::chosen_profile(&self.root).is_some()
                {
                    self.server_choice = crate::launcher::saved_profile(&self.root);
                } else if !self.server_choice_manual
                    && !status.profile.is_empty()
                    && status.profile != "custom"
                    && !self.server_busy
                {
                    self.server_choice = status.profile.clone();
                }
                if !self.model_choice_manual && !self.server_busy && self.model_choice.is_empty() {
                    if let Some(rel) = self.rel_from_loaded_model(&status.model_path) {
                        self.model_choice = rel;
                    }
                }
                self.server_status = status;
            }
        } else if self.last_server.elapsed().as_secs() >= 6 {
            self.request_server_status();
        }
    }

    fn toast(&mut self, text: impl Into<String>) {
        self.toast = text.into();
        let ms = if widgets::toast_is_error(&self.toast) { 6000 } else { 3200 };
        self.toast_until = Instant::now() + std::time::Duration::from_millis(ms);
    }

    fn set_page(&mut self, page: &str) {
        if self.page != page {
            self.models.leave();
            self.chat_menu.close();
        }
        self.page = page.into();
        if page == "overview" {
            if self.mode != Mode::Fullscreen {
                self.mode = Mode::Command;
            }
        } else if self.mode == Mode::Fullscreen || self.mode == Mode::Command {
            self.mode = Mode::Window;
        }
        if page == "settings" {
            self.refresh_languages();
            self.load_models();
            self.refresh_audio_devices();
            self.reconcile_audio_devices();
        }
        if page == "service" || page == "vision" {
            self.refresh_chat_models();
            self.request_server_status();
        }
        self.tray_menu = false;
    }

    fn cycle_web(&mut self) {
        self.web_mode = match self.web_mode.as_str() {
            "offline" => "on_request".into(),
            "on_request" => "auto".into(),
            _ => "offline".into(),
        };
        if let Some(backend) = &self.backend {
            backend.set_web_mode(self.web_mode.clone());
        }
        self.save_ui_prefs();
        self.toast(format!("Веб: {}", web_label(&self.web_mode)));
    }

    fn send_draft(&mut self) {
        let mut text = self.draft.trim().to_string();
        if text.is_empty() && self.attachments.iter().any(|a| crate::markdown::is_image(a)) {
            text = crate::i18n::tr("Что на этом изображении?");
        }
        if text.is_empty() {
            return;
        }
        if self.starting_up() {
            self.toast("Нужно дождаться запуска Элфина");
            return;
        }
        self.draft.clear();
        self.chat_menu.own_send = true;
        self.chat_menu.to_end = true;
        self.submit_text(text);
    }

    fn submit_text(&mut self, text: String) {
        let text = text.trim().to_string();
        if text.is_empty() || self.starting_up() || models::looks_like_key(&text) {
            self.chat_menu.own_send = false;
            // Отклонённая голосовая реплика не должна передаться следующему сообщению.
            self.pending_source = "text".into();
            if !self.pending_wav.is_empty() {
                let _ = std::fs::remove_file(std::mem::take(&mut self.pending_wav));
            }
        }
        if text.is_empty() {
            return;
        }
        if self.starting_up() {
            self.toast("Нужно дождаться запуска Элфина");
            return;
        }
        if models::looks_like_key(&text) {
            self.toast("Похоже на ключ API. Сообщение не отправлено: вставьте ключ в «Настройки» → «Модели»");
            self.toast_until = Instant::now() + std::time::Duration::from_secs(8);
            return;
        }
        self.last_phrase = text.clone();
        let was_busy = self.busy;
        let mut turn = if self.demo || self.backend.is_none() { Default::default() } else { self.begin_turn() };
        let (quote, hidden) = self.chat_menu.take_reply().map_or((None, false), |(q, h)| (Some(q), h));
        turn.quote = quote.clone();
        turn.private = hidden;
        let private_turn = self.private_mode || hidden || ((self.busy || was_busy) && self.private_turn);
        let attach_note = self.keep_pictures(private_turn);
        turn.images = self.attachments.iter().filter(|a| crate::markdown::is_image(a)).cloned().collect();
        self.messages.push(ChatLine {
            step: None,
            quote,
            private: false,
            role: "user".into(),
            text: text.clone(),
        });
        // Изображения уходят модели отдельно, без пути к файлу в тексте.
        let sent_note: String = self.attachments.iter().filter(|a| !crate::markdown::is_image(a)).map(|a| format!("\n{}", attachment_markdown(a))).collect();
        if let Some(last) = self.messages.last_mut() {
            if last.role == "user" && !attach_note.is_empty() {
                last.text.push_str(&attach_note);
            }
        }
        self.attachments.clear();
        self.private_turn = private_turn;
        self.save_chat();
        if self.demo {
            self.busy = true;
            self.status = "Готовлю ответ".into();
            self.messages.push(ChatLine {
                step: None,
                quote: None,
                private: false,
                role: "assistant".into(),
                text: format!(
                    "Это демонстрационный ответ. Сервер модели не вызывался.{sent_note}\nРежим: ДЕМО."
                ),
            });
            self.busy = false;
            self.status = "Готов".into();
            self.save_chat();
            return;
        }
        if let Some(backend) = &self.backend {
            self.busy = true;
            self.status = "Готовлю ответ".into();
            turn.private_mode = Some(self.private_mode);
            backend.ask_turn(
                format!("{text}{sent_note}"),
                self.pending_source.clone(),
                self.web_mode.clone(),
                self.pending_wav.clone(),
                turn,
            );
            self.pending_wav.clear();
            self.pending_source = "text".into();
        } else {
            self.messages.push(ChatLine {
                step: None,
                quote: None,
                private: false,
                role: "error".into(),
                text: "Мост ядра недоступен. Локальные команды не выполняются в обход ядра.".into(),
            });
        }
    }

    fn steps_mut(&mut self) -> impl DoubleEndedIterator<Item = &mut ActionStep> {
        self.messages.iter_mut().filter_map(|m| m.step.as_mut())
    }

    fn running_step(&self) -> Option<&ActionStep> {
        self.messages.iter().rev().filter_map(|m| m.step.as_ref()).find(|s| s.is_running())
    }

    fn on_action(&mut self, name: &str, stage: &str, target: &str) {
        self.on_noted_action(name, stage, target, "");
    }

    fn on_noted_action(&mut self, name: &str, stage: &str, target: &str, note: &str) {
        self.on_found_action(name, stage, target, note, &[]);
    }

    fn on_found_action(&mut self, name: &str, stage: &str, target: &str, note: &str, files: &[String]) {
        self.status = match actions::apply_found(self.steps_mut(), name, stage, target, note, files) {
            Ok(label) => label,
            Err(step) => {
                let label = step.label();
                self.messages.push(ChatLine { step: Some(step), ..ChatLine::new("action", "") });
                label
            }
        };
    }

    fn fill_actions_fixture(&mut self) {
        let turns: [(&str, &[(&str, &str, &str)], &str); 3] = [
            (
                "Прочитай черновик и найди в интернете про Алана Тьюринга.",
                &[("fs_read", "готово", "draft.txt"), ("web_search", "готово", "Алан Тьюринг"), ("app_launch", "готово", "Paint")],
                "Нашёл биографию **Алана Тьюринга** и запустил Paint.",
            ),
            (
                "Скачай инструкцию и установи программу.",
                &[("download_file", "ошибка", "manual.pdf"), ("run_file", "отменено", "setup.exe")],
                "Инструкция не скачалась, установку не запускал.",
            ),
            ("Посмотри, что в загрузках, и найди свежую версию.", &[("fs_list", "готово", "Downloads")], ""),
        ];
        for (ask, steps, answer) in turns {
            self.messages.push(ChatLine::new("user", ask));
            for (name, stage, target) in steps {
                self.on_action(name, "исполнение", target);
                self.on_action(name, stage, target);
            }
            if !answer.is_empty() {
                self.steps_mut().for_each(|step| step.on_reply(answer));
                self.messages.push(ChatLine::new("assistant", answer));
            }
        }
        self.busy = true;
        self.on_action("web_search", "исполнение", "последняя версия 7-Zip");
    }

    fn stop_all(&mut self) {
        self.halt_turn();
        self.busy = false;
        self.steps_mut().for_each(ActionStep::interrupt);
        self.pause_listen();
        if let Some(backend) = &self.backend {
            backend.stop();
        }
        if !self.confirm_id.is_empty() {
            if let Some(backend) = &self.backend {
                backend.confirm(self.confirm_id.clone(), false);
            }
            self.confirm_id.clear();
        }
        self.status = if self.voice_live { "Слушаю".into() } else { "Готов".into() };
        self.output_level = 0.0;
        self.save_chat();
        self.toast("Остановлено.");
    }

    fn pause_listen(&mut self) {
        if self.mic.capturing() {
            let _ = self.mic.stop_capture();
        }
        self.listening = false;
        self.listen_heard = false;
        self.listen_quiet_since = None;
        self.listen_voice_since = None;
    }

    fn speech_threshold(&self) -> f32 {
        (self.listen_noise * 3.2).clamp(0.0016, 0.02)
    }

    fn stop_voice_session(&mut self) {
        self.voice_live = false;
        self.drop_barge();
        self.listen_stop.store(true, Ordering::Relaxed);
        self.pause_listen();
        self.listen_rx = None;
        self.status = "Готов".into();
        self.toast("Микрофон выключен.");
    }

    fn set_mic_enabled(&mut self, on: bool) {
        self.mic_enabled = on;
        self.mic.set_enabled(on);
        if !on && self.voice_live {
            self.stop_voice_session();
        }
        self.save_ui_prefs();
    }

    fn ensure_stt_worker(&mut self) {
        if self.stt.is_some() || self.stt_rx.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.stt_rx = Some(rx);
        let root = self.root.clone();
        std::thread::spawn(move || {
            let _ = tx.send(SttWorker::start(&root));
        });
        self.status = "Готовлю распознавание".into();
    }

    fn ensure_wake_worker(&mut self) {
        if self.wake.is_some() || self.wake_rx.is_some() || self.language.wake_failed {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.wake_rx = Some(rx);
        let root = self.root.clone();
        std::thread::spawn(move || {
            let _ = tx.send(SttWorker::start_wake(&root));
        });
    }

    fn toggle_listen(&mut self) {
        if self.demo {
            self.toast("В демо-режиме запись голоса отключена");
            return;
        }
        if self.voice_live {
            self.stop_voice_session();
            return;
        }
        if !self.mic_enabled {
            self.set_mic_enabled(true);
        }
        self.voice_live = true;
        self.listen_stop.store(false, Ordering::Relaxed);
        self.ensure_stt_worker();
        self.toast("Микрофон включён. Говорите, я слушаю.");
        self.begin_listen_turn();
    }

    fn listen_session_active(&self) -> bool {
        self.voice_live || self.wake_enabled || self.enroll_step > 0
    }

    fn enroll_phrase(&self) -> String {
        let index = self.enroll_step.saturating_sub(1).min(ENROLL_PHRASES.len() - 1);
        let phrases = crate::i18n::active().list("voice", "enroll_phrases");
        if phrases.is_empty() {
            crate::i18n::tr(ENROLL_PHRASES[index])
        } else {
            phrases[index % phrases.len()].clone()
        }
    }

    fn start_enroll(&mut self) {
        if self.demo {
            self.toast("В демо-режиме регистрация голоса отключена");
            return;
        }
        if !self.mic_enabled {
            self.set_mic_enabled(true);
        }
        self.enroll_busy = true;
        self.enroll_step = 1;
        self.status = "Готовлю проверку голоса".into();
        self.toast("Готовлю проверку голоса. Затем произнесите 8 разных фраз.");
        let (tx, rx) = std::sync::mpsc::channel();
        self.enroll_rx = Some(rx);
        std::thread::spawn(move || {
            let result = crate::backend::bridge_post_timeout(
                "/v1/enroll",
                serde_json::json!({"op": "start"}),
                120,
            );
            let _ = tx.send(result);
        });
    }

    fn cancel_enroll(&mut self) {
        self.enroll_step = 0;
        self.enroll_busy = false;
        self.enroll_rx = None;
        let _ = crate::backend::bridge_post("/v1/enroll", serde_json::json!({"op": "cancel"}));
        if !self.voice_live && !self.wake_enabled {
            self.pause_listen();
        }
        self.status = if self.voice_live || self.wake_enabled {
            "Слушаю".into()
        } else {
            "Готов".into()
        };
        self.toast("Регистрация голоса отменена.");
    }

    fn submit_enroll_wav(&mut self, wav: String) {
        self.enroll_busy = true;
        self.status = "Проверяю фразу".into();
        let (tx, rx) = std::sync::mpsc::channel();
        self.enroll_rx = Some(rx);
        std::thread::spawn(move || {
            let result = crate::backend::bridge_post_timeout(
                "/v1/enroll",
                serde_json::json!({"op": "chunk", "wav": wav}),
                120,
            );
            let _ = std::fs::remove_file(&wav);
            let _ = tx.send(result);
        });
    }

    fn finish_enroll_async(&mut self) {
        self.enroll_busy = true;
        self.status = "Сохраняю профиль голоса".into();
        let (tx, rx) = std::sync::mpsc::channel();
        self.enroll_rx = Some(rx);
        std::thread::spawn(move || {
            let result = crate::backend::bridge_post_timeout(
                "/v1/enroll",
                serde_json::json!({"op": "finish"}),
                60,
            );
            let _ = tx.send(result);
        });
    }

    fn poll_enroll(&mut self) {
        let Some(rx) = &self.enroll_rx else {
            return;
        };
        let Ok(result) = rx.try_recv() else {
            return;
        };
        self.enroll_rx = None;
        self.enroll_busy = false;
        match result {
            Ok(value) if value.get("ok").and_then(|v| v.as_bool()) == Some(false) => {
                let detail = value
                    .get("detail")
                    .and_then(|v| v.as_str())
                    .unwrap_or("фраза не принята");
                self.toast(detail.to_string());
                if self.enroll_step > 0 {
                    self.status = "Слушаю".into();
                    self.begin_listen_turn();
                }
            }
            Ok(value) => {
                let op = value.get("op").and_then(|v| v.as_str()).unwrap_or("");
                let detail = value
                    .get("detail")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if op == "finish" {
                    if value.get("ok").and_then(|v| v.as_bool()) == Some(true) {
                        self.enroll_step = 0;
                        self.health.owner_status = "ожидание".into();
                        self.toast("Голос владельца зарегистрирован.");
                        self.status = if self.voice_live || self.wake_enabled {
                            "Слушаю".into()
                        } else {
                            "Готов".into()
                        };
                    } else {
                        self.toast(if detail.is_empty() {
                            "Профиль голоса не сохранён.".into()
                        } else {
                            detail
                        });
                    }
                    return;
                }
                let count = value.get("count").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                if op == "start" {
                    self.enroll_step = 1;
                    self.status = "Слушаю".into();
                    self.toast(format!("Фраза 1 из 8. Произнесите: {}", self.enroll_phrase()));
                    self.begin_listen_turn();
                    return;
                }
                if count >= 8 {
                    self.enroll_step = 8;
                    self.toast("Все 8 фраз приняты. Сохраняю профиль.");
                    self.finish_enroll_async();
                    return;
                }
                if count > 0 {
                    self.enroll_step = count + 1;
                    self.toast(format!(
                        "Фраза {count} принята. Дальше {} из 8: {}",
                        self.enroll_step,
                        self.enroll_phrase()
                    ));
                    self.status = "Слушаю".into();
                    self.begin_listen_turn();
                }
            }
            Err(err) => {
                self.toast(err);
                if self.enroll_step > 0 {
                    self.status = "Слушаю".into();
                    self.begin_listen_turn();
                }
            }
        }
    }

    fn begin_listen_turn(&mut self) {
        if !self.listen_session_active() || self.demo || !self.mic_enabled {
            return;
        }
        if self.listening || self.listen_rx.is_some() || self.busy || self.enroll_busy || self.dictation_busy() {
            return;
        }
        if self.is_speaking() || self.duplex_holds_mic() {
            return;
        }
        self.listen_stop.store(false, Ordering::Relaxed);
        self.mic.start_capture();
        self.listening = true;
        self.listen_started = Instant::now();
        self.listen_heard = false;
        self.listen_quiet_since = None;
        self.listen_voice_since = None;
        self.status = "Слушаю".into();
    }

    fn maybe_resume_voice(&mut self) {
        if !self.listen_session_active() {
            return;
        }
        if self.busy || self.listen_rx.is_some() || self.listening || self.enroll_busy || self.starting_up() {
            return;
        }
        if self.is_speaking() {
            if self.status != "Отвечаю" && !self.busy {
                self.status = "Отвечаю".into();
            }
            return;
        }
        if self.duplex_holds_mic() {
            return;
        }
        if self.stt.is_none() && !self.stt_fallback {
            self.ensure_stt_worker();
        }
        if self.wake_enabled && self.wake.is_none() {
            self.ensure_wake_worker();
        }
        self.begin_listen_turn();
    }

    fn watch_listen(&mut self) {
        if !self.listening || self.listen_rx.is_some() || self.dictation_busy() {
            return;
        }
        if !self.listen_session_active() || self.listen_stop.load(Ordering::Relaxed) {
            self.pause_listen();
            return;
        }
        if self.busy || self.is_speaking() || self.duplex_holds_mic() {
            self.pause_listen();
            return;
        }
        let level = self.mic.level();
        if !self.listen_heard && level < self.speech_threshold() {
            self.listen_noise = follow(self.listen_noise, level.min(0.008), 0.05, 1.2, 0.8);
        }
        let start_at = self.speech_threshold();
        let keep_at = (start_at * 0.72).max(0.0012);
        if level > if self.listen_heard { keep_at } else { start_at } {
            if self.listen_voice_since.is_none() {
                self.listen_voice_since = Some(Instant::now());
            }
            if self
                .listen_voice_since
                .map(|t| t.elapsed().as_millis() >= 140)
                .unwrap_or(false)
            {
                self.listen_heard = true;
            }
            self.listen_quiet_since = None;
        } else {
            self.listen_voice_since = None;
            if self.listen_heard && self.listen_quiet_since.is_none() {
                self.listen_quiet_since = Some(Instant::now());
            }
        }
        if !self.listen_heard {
            let keep = (self.mic.sample_rate() as usize).saturating_mul(2) / 5;
            if self.mic.captured_len() > self.mic.sample_rate() as usize * 2 {
                self.mic.keep_capture_tail(keep.max(1));
                self.listen_started = Instant::now();
            }
            return;
        }
        let ended = self
            .listen_quiet_since
            .map(|t| t.elapsed().as_millis() >= 1100)
            .unwrap_or(false)
            && self.listen_started.elapsed().as_millis() >= 900;
        let too_long = self.listen_started.elapsed().as_secs_f32() >= 20.0;
        if ended || too_long {
            self.finish_listen();
        }
    }

    fn finish_listen(&mut self) {
        let (samples, sample_rate) = self.mic.stop_capture();
        self.listening = false;
        if peak_level(&samples) < 0.003 {
            if self.enroll_step > 0 {
                self.toast("Фраза не услышана. Повторите её ближе к микрофону.");
                self.status = "Слушаю".into();
            } else if !self.voice_live {
                self.status = "Готов".into();
            }
            return;
        }
        self.status = "Распознаю".into();
        let (tx, rx) = std::sync::mpsc::channel();
        self.listen_rx = Some(rx);
        let root = self.root.clone();
        let stt = self.stt.clone();
        let wake = self.wake.clone();
        let wake_only = self.wake_enabled && !self.voice_live && self.enroll_step == 0 && !self.voice_followup();
        let enroll_now = self.enroll_step > 0;
        std::thread::spawn(move || {
            let samples = normalize_quiet(&samples);
            let wav = std::env::temp_dir().join(format!(
                "elfin-rs-listen-{}.wav",
                uuid::Uuid::new_v4()
            ));
            let written = write_wav_mono(&wav, &samples, sample_rate);
            if enroll_now {
                match written {
                    Ok(()) => {
                        let _ = tx.send(ListenEvent::Done(format!("\n{}", wav.display())));
                    }
                    Err(err) => {
                        let _ = std::fs::remove_file(&wav);
                        let _ = tx.send(ListenEvent::Error(err));
                    }
                }
                return;
            }
            let result = written.and_then(|_| {
                if wake_only {
                    if let Some(worker) = wake {
                        return worker.transcribe(&wav).map(|heard| {
                            language::confirm_wake(heard, |hint| {
                                stt.as_ref()
                                    .and_then(|w| w.confirm_wake(hint, &wav).ok())
                                    .or_else(|| crate::audio::transcribe_once(&root, &wav, Some(hint)).ok())
                            })
                            .unwrap_or_else(|heard| language::refine_wake(heard, || stt.as_ref().and_then(|w| w.transcribe(&wav).ok())))
                        });
                    }
                }
                if let Some(worker) = stt {
                    worker.transcribe(&wav).or_else(|_| transcribe_wav(&root, &wav))
                } else {
                    transcribe_wav(&root, &wav)
                }
            });
            match result {
                Ok(text) => {
                    let _ = tx.send(ListenEvent::Done(format!("{text}\n{}", wav.display())));
                }
                Err(err) => {
                    let _ = std::fs::remove_file(&wav);
                    let _ = tx.send(ListenEvent::Error(err));
                }
            }
        });
    }

    fn poll_listen(&mut self) {
        if let Some(rx) = &self.wake_rx {
            if let Ok(result) = rx.try_recv() {
                self.wake_rx = None;
                match result {
                    Ok(worker) => self.wake = Some(Arc::new(worker)),
                    Err(_) => self.language.wake_failed = crate::i18n::localized(),
                }
            }
        }
        if let Some(rx) = &self.stt_rx {
            if let Ok(result) = rx.try_recv() {
                self.stt_rx = None;
                match result {
                    Ok(worker) => {
                        self.stt = Some(Arc::new(worker));
                    }
                    Err(err) => {
                        self.stt_fallback = true;
                        if self.voice_live {
                            self.toast(format!("{err}. Распознаю запасным способом."));
                            self.begin_listen_turn();
                        }
                    }
                }
            }
        }
        self.poll_enroll();
        self.watch_listen();
        if let Some(rx) = &self.listen_rx {
            let mut events = Vec::new();
            while let Ok(event) = rx.try_recv() {
                events.push(event);
            }
            for event in events {
                match event {
                    ListenEvent::Recognizing => {
                        self.status = "Распознаю".into();
                    }
                    ListenEvent::Done(payload) => {
                        self.listening = false;
                        self.listen_rx = None;
                        let mut parts = payload.splitn(2, '\n');
                        let text = parts.next().unwrap_or("").trim().to_string();
                        let wav = parts.next().unwrap_or("").trim().to_string();
                        if self.enroll_step > 0 && !wav.is_empty() {
                            self.submit_enroll_wav(wav);
                            continue;
                        }
                        if text.trim().is_empty() {
                            if !wav.is_empty() {
                                let _ = std::fs::remove_file(&wav);
                            }
                            self.status = if self.voice_live || self.wake_enabled { "Слушаю".into() } else { "Готов".into() };
                        } else {
                            if self.wake_enabled && !self.voice_live && !self.voice_followup() {
                                if !language::wakes(&text) {
                                    if !wav.is_empty() {
                                        let _ = std::fs::remove_file(&wav);
                                    }
                                    self.status = "Жду «Элфин»".into();
                                    continue;
                                }
                            }
                            self.pending_source = "voice".into();
                            self.pending_wav = wav;
                            self.chat_menu.own_send = true;
                            self.chat_menu.to_end = true;
                            self.submit_text(text);
                        }
                    }
                    ListenEvent::Error(err) => {
                        self.listening = false;
                        self.listen_rx = None;
                        self.status = if self.voice_live { "Слушаю".into() } else { "Готов".into() };
                        self.toast(err);
                    }
                }
            }
        }
        self.maybe_resume_voice();
    }

    fn pick_attachment(&mut self) {
        if let Some(path) = rfd::FileDialog::new().pick_file() {
            self.attachments.push(path.display().to_string());
            self.toast("Файл прикреплён.");
            self.show_attachments();
            if !self.demo {
                self.load_models();
                self.request_server_status();
            }
        }
    }

    fn poll_backend(&mut self) {
        let mut events = Vec::new();
        if let Some(backend) = &self.backend {
            while let Ok(event) = backend.rx.try_recv() {
                events.push(event);
            }
        }
        let mut changed = false;
        for event in events {
            let event = match event {
                BackendEvent::InChat(chat, inner) => {
                    // Запоздавший ответ остановленного запроса из другого чата.
                    if chat != self.chats.active {
                        continue;
                    }
                    *inner
                }
                other => other,
            };
            let (event, tagged) = match event {
                BackendEvent::InTurn(turn, inner) => match self.route_turn(&turn, *inner) {
                    Some(inner) => (inner, true),
                    None => continue,
                },
                other => (other, false),
            };
            // Поток ответа пишем на диск не чаще раза в секунду.
            let token_due = matches!(event, BackendEvent::Token(_)) && self.token_saved.elapsed().as_millis() > 1000;
            if token_due {
                self.token_saved = Instant::now();
            }
            changed |= token_due || matches!(event, BackendEvent::Action { .. } | BackendEvent::ModelNote(_) | BackendEvent::Idle | BackendEvent::Done(_) | BackendEvent::Error(_));
            match event {
                BackendEvent::InChat(..) | BackendEvent::InTurn(..) => {}
                BackendEvent::Context { chat, history } => self.store_context(&chat, history),
                BackendEvent::Summary { chat, summary } => self.store_summary(&chat, summary),
                BackendEvent::Health(health) => {
                    let bridge_up = health.bridge && !self.health.bridge;
                    self.connected = health.bridge || health.llama || health.openjarvis;
                    self.watch_active = health.watch;
                    self.health = health;
                    if bridge_up {
                        self.push_language();
                        self.push_talk_style();
                        self.sync_context(true);
                    }
                    if !self.busy {
                        self.status = if self.health.bridge {
                            "Готов".into()
                        } else if self.connected {
                            "Нет моста ядра".into()
                        } else {
                            "Нет связи".into()
                        };
                    }
                }
                BackendEvent::Confirm { id, title, body } => {
                    self.confirm_id = id;
                    self.confirm_title = title;
                    self.confirm_body = body;
                    if !tagged && (self.client_hidden || self.mode == Mode::Tray) {
                        // Запрос пришёл не из окна: показываем его пользователю.
                        wake_jarvis_window();
                        self.open_chat_from_tray();
                    }
                }
                BackendEvent::Action { name, stage, target, note, files } => {
                    self.on_found_action(&name, &stage, &target, &note, &files);
                }
                BackendEvent::Notice(text) => {
                    self.toast(text);
                }
                BackendEvent::Models { tag, value } => self.on_models(&tag, value),
                BackendEvent::ModelNote(text) => self.on_model_note(text),
                BackendEvent::Reminder { text, private } => {
                    self.on_reminder(text, private);
                }
                BackendEvent::Clarify(text) => {
                    self.page = "chat".into();
                    self.toast(text);
                    if self.wake_enabled || self.voice_live {
                        self.begin_listen_turn();
                    }
                }
                BackendEvent::Watch { active, title } => {
                    self.watch_active = active;
                    self.watch_title = title;
                }
                BackendEvent::Idle => {
                    if self.page == "skills" {
                        self.load_skills();
                    }
                    self.on_turn_idle(tagged);
                    self.save_chat();
                    self.private_turn = false;
                    self.steps_mut().for_each(ActionStep::on_idle);
                    if tagged || self.status != "Отвечаю" {
                        self.busy = false;
                    }
                    if !self.busy {
                        self.status = if self.voice_live { "Слушаю".into() } else { "Готов".into() };
                    }
                }
                BackendEvent::Token(text) => self.on_turn_token(text, tagged),
                BackendEvent::Done(text) => self.on_turn_done(text, tagged),
                BackendEvent::Error(err) => {
                    self.on_turn_error();
                    self.steps_mut().for_each(ActionStep::interrupt);
                    self.busy = false;
                    self.status = "Ошибка связи".into();
                    self.messages.push(ChatLine {
                        step: None,
                        quote: None,
                        private: false,
                        role: "error".into(),
                        text: err,
                    });
                }
            }
        }
        if changed {
            self.save_chat();
        }
    }

    fn tick(&mut self, dt: f32) {
        self.poll_skills();
        let t = self.started.elapsed().as_secs_f32();
        if self.visual == "command" {
            self.input_level = follow(self.input_level, 0.62, dt, 5.0, 3.0);
        } else if self.mic_enabled {
            let level = self.mic.level();
            let raw = if level < 0.0014 {
                0.0
            } else {
                ((level - 0.0014) * 5.5).clamp(0.0, 1.0).powf(0.72)
            };
            self.input_level = follow(self.input_level, raw, dt, 7.0, 2.4);
        } else {
            self.input_level = follow(self.input_level, 0.0, dt, 4.0, 3.0);
        }
        let out = f32::from_bits(self.output_bits.load(Ordering::Relaxed));
        self.output_level = follow(self.output_level, out, dt, 6.5, 2.6);
        let voice = self.input_level.max(self.output_level);
        self.wave_phase = (self.wave_phase + dt * (1.15 + voice * 0.55)).rem_euclid(std::f32::consts::TAU * 24.0);
        self.wave_particle = follow(self.wave_particle, voice, dt, 2.3, 1.15);
        let working = self.busy
            || self.server_busy
            || self.agent_busy
            || self.listen_rx.is_some()
            || self.is_speaking()
            || self.status.contains("Думаю")
            || self.status.contains("Готовлю")
            || self.status.contains("Распозна")
            || self.status.contains("Отвечаю");
        let ring_speed = if working { 1.85 } else { 0.32 };
        self.ring_phase = (self.ring_phase + dt * ring_speed).rem_euclid(std::f32::consts::TAU * 32.0);
        if self.visual.is_empty() {
            self.clock = chrono::Local::now().format("%H:%M").to_string();
        }
        if self.demo || !self.visual.is_empty() {
            if self.last_tick.elapsed().as_millis() > 900 {
                self.last_tick = Instant::now();
                self.metrics = demo_metrics(t);
                self.refresh_lists();
            }
        } else {
            self.metrics = self.telemetry.sample();
            if self.last_tick.elapsed().as_millis() > 900 {
                self.last_tick = Instant::now();
                self.refresh_lists();
            }
        }
        if let Some(rx) = &self.vision_rx {
            if let Ok((png, text)) = rx.try_recv() {
                self.vision_png = png;
                self.vision_tex = None;
                self.vision_text = text;
                self.vision_rx = None;
            }
        }
        if !self.demo && self.last_health.elapsed().as_secs() >= 4 {
            self.last_health = Instant::now();
            if let Some(backend) = &self.backend {
                backend.refresh_health();
            }
        }
        let cpu_t = self.metrics.cpu.unwrap_or(0.0);
        let ram_t = match (self.metrics.ram_used_gb, self.metrics.ram_total_gb) {
            (Some(u), Some(t)) if t > 0.0 => u / t * 100.0,
            _ => 0.0,
        };
        let gpu_t = self.metrics.gpu.unwrap_or(0.0);
        let vram_t = match (self.metrics.vram_used_mib, self.metrics.vram_total_mib) {
            (Some(u), Some(t)) if t > 0.0 => u / t * 100.0,
            _ => 0.0,
        };
        self.display_cpu = smooth(self.display_cpu, cpu_t, dt, 4.0);
        self.display_ram = smooth(self.display_ram, ram_t, dt, 4.0);
        self.display_gpu = smooth(self.display_gpu, gpu_t, dt, 4.0);
        self.display_vram = smooth(self.display_vram, vram_t, dt, 4.0);
    }

    fn apply_mode(&mut self, ctx: &egui::Context) {
        if self.client_hidden && self.mode != Mode::Tray {
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            self.applied_mode = Some(self.mode);
            return;
        }
        let windowed = |m: Mode| matches!(m, Mode::Window | Mode::Command);
        if self.applied_mode == Some(self.mode) {
            if (self.mode == Mode::Tray || self.mode == Mode::Compact) && self.mode_hold > 0 {
                self.mode_hold -= 1;
            } else {
                return;
            }
        } else {
            let before = self.applied_mode.replace(self.mode);
            self.mode_hold = if self.mode == Mode::Tray || self.mode == Mode::Compact { 16 } else { 0 };
            // Чат и обзор живут в одном окне: переход между ними размер не меняет.
            if before.is_some_and(windowed) && windowed(self.mode) && !self.restore_client_pos {
                return;
            }
        }
        match self.mode {
            Mode::Fullscreen => {
                ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(true));
                ctx.send_viewport_cmd(ViewportCommand::Transparent(true));
                ctx.send_viewport_cmd(ViewportCommand::MousePassthrough(false));
                ctx.send_viewport_cmd(ViewportCommand::WindowLevel(egui::WindowLevel::Normal));
            }
            Mode::Command | Mode::Window => {
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
                ctx.send_viewport_cmd(ViewportCommand::Transparent(true));
                ctx.send_viewport_cmd(ViewportCommand::MousePassthrough(false));
                ctx.send_viewport_cmd(ViewportCommand::WindowLevel(egui::WindowLevel::Normal));
                if self.restore_client_pos {
                    self.restore_client_pos = false;
                    restore_client_window(self.tray_return_pos);
                }
                self.frame.apply(ctx);
            }
            Mode::Compact => {
                let size = Vec2::new(440.0, 454.0);
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
                ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
                ctx.send_viewport_cmd(ViewportCommand::Decorations(false));
                ctx.send_viewport_cmd(ViewportCommand::Transparent(true));
                ctx.send_viewport_cmd(ViewportCommand::MousePassthrough(false));
                ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(Vec2::new(240.0, 240.0)));
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
                ctx.send_viewport_cmd(ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop));
                enable_window_transparency();
            }
            Mode::Tray => {
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
                ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
                ctx.send_viewport_cmd(ViewportCommand::Transparent(true));
                ctx.send_viewport_cmd(ViewportCommand::MousePassthrough(false));
                ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(Vec2::new(240.0, 240.0)));
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(TRAY_MENU_W, TRAY_MENU_H)));
                ctx.send_viewport_cmd(ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop));
                ctx.send_viewport_cmd(ViewportCommand::Focus);
                place_tray_menu(ctx, self.tray_anchor);
            }
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let (f11, esc, ctrl_k, compact, close) = ctx.input(|i| {
            (
                i.key_pressed(Key::F11),
                i.key_pressed(Key::Escape),
                i.modifiers.ctrl && i.key_pressed(Key::K),
                i.modifiers.ctrl && i.modifiers.shift && i.key_pressed(Key::Space),
                i.viewport().close_requested(),
            )
        });
        if f11 {
            if self.mode == Mode::Fullscreen {
                self.mode = Mode::Command;
                self.page = "overview".into();
            } else {
                self.mode = Mode::Fullscreen;
                self.page = "overview".into();
            }
        }
        if esc {
            if self.chat_menu.escape(ctx) {
            } else if self.palette_open {
                self.palette_open = false;
            } else if self.close_dialog {
                self.close_dialog = false;
            } else if self.restart_dialog {
                self.restart_dialog = false;
            } else if self.updates.close_top() {
            } else if self.run_confirm.is_some() {
                self.run_confirm = None;
            } else if self.models.close_top() {
            } else if self.chat_delete.is_some() {
                self.chat_delete = None;
            } else if self.mode == Mode::Fullscreen {
                self.mode = Mode::Command;
                self.page = "overview".into();
            } else if self.mode == Mode::Command {
                self.mode = Mode::Window;
                self.page = "chat".into();
            } else if self.mode == Mode::Tray || self.tray_menu {
                self.dismiss_tray_menu();
            }
        }
        if ctrl_k {
            self.palette_open = !self.palette_open;
        }
        if compact {
            self.mode = Mode::Compact;
        }
        if close {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            if self.close_to_tray {
                self.close_dialog = true;
            } else {
                self.quit_app();
            }
        }
        while let Ok(event) = GlobalHotKeyEvent::receiver().try_recv() {
            if self.dictation.hotkey_id == Some(event.id) {
                self.on_dictation_hotkey(event.state);
                continue;
            }
            if event.state != HotKeyState::Pressed {
                continue;
            }
            // id mapping is best-effort: any hotkey opens chat or stops
            if self.mode == Mode::Tray || self.mode == Mode::Compact || self.client_hidden {
                self.open_chat_from_tray();
            }
        }
        let mut tray_events = TRAY_QUEUE.lock().drain(..).collect::<Vec<_>>();
        if tray_events.is_empty() {
            while let Ok(event) = TrayIconEvent::receiver().try_recv() {
                tray_events.push(event);
            }
        }
        for event in tray_events {
            match event {
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } => self.open_chat_from_tray(),
                TrayIconEvent::Click {
                    button: MouseButton::Right,
                    button_state: MouseButtonState::Up,
                    rect,
                    position,
                    ..
                } => {
                    let anchor = if rect.size.width > 0 && rect.size.height > 0 {
                        (
                            rect.position.x,
                            rect.position.y,
                            rect.position.x + rect.size.width as f64,
                            rect.position.y + rect.size.height as f64,
                        )
                    } else {
                        (
                            position.x - 16.0,
                            position.y - 16.0,
                            position.x + 16.0,
                            position.y + 16.0,
                        )
                    };
                    self.enter_tray_menu(Some(anchor));
                }
                _ => {}
            }
        }
    }

    fn enter_tray_menu(&mut self, anchor: Option<(f64, f64, f64, f64)>) {
        if self.mode != Mode::Tray {
            self.tray_return_mode = if self.mode == Mode::Fullscreen {
                Mode::Command
            } else {
                self.mode
            };
            self.tray_return_page = self.page.clone();
            self.tray_return_pos = current_window_pos().or(self.tray_return_pos);
            if window_is_iconic() {
                self.client_hidden = true;
            }
        }
        self.mode = Mode::Tray;
        self.tray_menu = true;
        if anchor.is_some() {
            self.tray_anchor = anchor;
        }
        self.tray_opened_at = Instant::now();
        self.applied_mode = None;
        self.mode_hold = 16;
    }

    fn dismiss_tray_menu(&mut self) {
        self.tray_menu = false;
        self.mode = self.tray_return_mode;
        self.page = self.tray_return_page.clone();
        self.restore_client_pos = !self.client_hidden;
        self.applied_mode = None;
    }

    fn open_chat_from_tray(&mut self) {
        self.client_hidden = false;
        self.tray_menu = false;
        self.mode = Mode::Window;
        self.page = "chat".into();
        self.restore_client_pos = self.tray_return_pos.is_some();
        self.applied_mode = None;
    }

    fn hide_client_to_tray(&mut self) {
        self.tray_return_mode = if self.mode == Mode::Tray {
            self.tray_return_mode
        } else if self.mode == Mode::Fullscreen {
            Mode::Command
        } else {
            self.mode
        };
        self.tray_return_page = self.page.clone();
        self.tray_return_pos = current_window_pos().or(self.tray_return_pos);
        self.client_hidden = true;
        self.tray_menu = false;
        self.applied_mode = None;
    }
}

impl eframe::App for JarvisApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        if self.mode == Mode::Compact {
            [1.0, 0.0, 1.0, 1.0]
        } else if self.command_scene() {
            BG_COMMAND.to_normalized_gamma_f32()
        } else {
            BG_CHAT.to_normalized_gamma_f32()
        }
    }

    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        crate::orb_alpha::remember_hwnd_from_handle(frame);
        let dt = ctx.input(|i| i.stable_dt).clamp(0.001, 0.05);
        self.poll_backend();
        self.poll_startup(ctx);
        self.poll_no_model(ctx);
        self.poll_updates();
        self.poll_duplex();
        self.poll_listen();
        self.poll_dictation(ctx);
        self.poll_server();
        self.tick(dt);
        self.handle_shortcuts(ctx);
        self.apply_mode(ctx);
        let resizable = matches!(self.mode, Mode::Window | Mode::Command) && !self.client_hidden;
        if resizable && self.frame.track(ctx) {
            self.save_ui_prefs();
        }
        let edge = if resizable { crate::window_frame::grab(ctx) } else { None };
        crate::orb_alpha::set_orb_alpha(self.mode == Mode::Compact);
        if self.mode == Mode::Compact {
            ctx.style_mut(|style| {
                style.visuals.panel_fill = Color32::TRANSPARENT;
                style.visuals.window_fill = Color32::TRANSPARENT;
            });
        } else {
            ctx.style_mut(|style| {
                style.visuals.panel_fill = BG_CHAT;
                style.visuals.window_fill = POPUP;
            });
        }
        ctx.request_repaint();

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(if self.mode == Mode::Compact {
                Color32::TRANSPARENT
            } else if self.command_scene() {
                BG_COMMAND
            } else {
                BG_CHAT
            }))
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                match self.mode {
                    Mode::Compact => self.paint_orb(ui, rect),
                    Mode::Tray => self.paint_tray(ui, rect),
                    _ if self.command_scene() => self.paint_command(ui, rect),
                    _ => self.paint_window(ui, rect),
                }
                self.paint_chat_menu(ctx);
                self.paint_overlays(ui, rect);
            });
        crate::window_frame::show_cursor(ctx, edge);
        self.paint_viewer(ctx);
    }
}

impl JarvisApp {
    fn command_scene(&self) -> bool {
        matches!(self.mode, Mode::Command | Mode::Fullscreen)
            || self.visual == "command"
            || self.page == "overview" && self.mode != Mode::Compact && self.mode != Mode::Tray
    }

    fn command_working(&self) -> bool {
        self.busy
            || self.server_busy
            || self.agent_busy
            || self.listen_rx.is_some()
            || self.is_speaking()
            || self.status.contains("Думаю")
            || self.status.contains("Готовлю")
            || self.status.contains("Распозна")
            || self.status.contains("Отвечаю")
    }

    fn paint_command(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let painter = ui.painter().clone();
        painter.rect_filled(rect, 0.0, BG_COMMAND);
        // Первые кадры после выхода из сферы или трея окно ещё маленькое.
        let rect = Rect::from_min_size(rect.min, rect.size().max(crate::window_frame::MIN));
        let o = overview::Overview::new(rect);
        let s = o.s;
        let font = |size: f32| (size * s).max(size.min(16.0).max(13.0));
        let floor = Rect::from_min_max(Pos2::new(rect.left(), rect.center().y), rect.max);
        paint_floor(&painter, floor, self.started.elapsed().as_secs_f32());

        // header
        let header = o.header;
        let mid = header.center().y;
        painter.rect_filled(header, 0.0, BG_COMMAND);
        let drag = Rect::from_min_max(header.min, Pos2::new(header.right() - 150.0 * s, header.bottom()));
        if ui.interact(drag, ui.id().with("drag-cmd"), Sense::drag()).drag_started() {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }
        paint_mark(&painter, Pos2::new(rect.left() + 49.0 * s, mid), 42.0 * s);
        paint_wordmark(&painter, Pos2::new(rect.left() + 96.0 * s, mid), semibold(font(18.0)), TEXT, true);
        let (server, dot) = if self.demo {
            ("Демо-режим", OK)
        } else if self.connected {
            ("Локальный сервер", OK)
        } else {
            ("Нет связи", ERR)
        };
        let dot_x = rect.left() + (214.0 * s).max(96.0 * s + 100.0);
        painter.circle_filled(Pos2::new(dot_x, mid), 4.0, dot);
        let server_r = painter.tr_text(Pos2::new(dot_x + 12.0, mid), Align2::LEFT_CENTER, server, FontId::proportional(font(16.0)), MUTED);

        let web_text = format!("Веб: {}", crate::i18n::tr(web_label(&self.web_mode)).to_lowercase());
        let web_font = FontId::proportional(font(15.0));
        let web_w = widgets::text_width(ui, &web_text, web_font.clone()) + 58.0;
        let right = o.bar.right();
        let slot = |i: f32| Rect::from_center_size(Pos2::new(right - 16.0 * s - i * 40.0 * s, mid), Vec2::splat(34.0 * s));
        let clock = painter.tr_text(Pos2::new(slot(2.0).left() - 16.0 * s, mid), Align2::RIGHT_CENTER, &self.clock, FontId::proportional(font(22.0)), TEXT);
        let lo = server_r.right() + 16.0 + web_w * 0.5;
        let hi = (clock.left() - 16.0 - web_w * 0.5).max(lo);
        let web_rect = Rect::from_center_size(Pos2::new(o.center.center().x.clamp(lo, hi), mid), Vec2::new(web_w, 34.0));
        let web_hit = ui.interact(web_rect, ui.id().with("web"), Sense::click()).tr_tip("Сменить режим доступа в интернет");
        if web_hit.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        painter.rect(
            web_rect,
            17.0,
            if web_hit.hovered() { HOVER } else { PANEL },
            Stroke::new(1.0_f32, if web_hit.hovered() { BORDER_ACTIVE } else { BORDER }),
            egui::StrokeKind::Inside,
        );
        paint_icon(&painter, Rect::from_center_size(web_rect.left_center() + Vec2::new(22.0, 0.0), Vec2::splat(17.0)), "globe", ACCENT);
        painter.tr_text(web_rect.left_center() + Vec2::new(40.0, 0.0), Align2::LEFT_CENTER, web_text, web_font, ACCENT_SOFT);
        if web_hit.clicked() {
            self.cycle_web();
        }

        self.icon_button(ui, slot(2.0), "bell", "notify", "События");
        self.icon_button(ui, slot(1.0), "gear", "settings", "Настройки");
        let expand = slot(0.0);
        let tip = if self.mode == Mode::Fullscreen { "Выйти из полноэкранного режима (F11)" } else { "Во весь экран (F11)" };
        let expand_hit = ui.interact(expand, ui.id().with("expand"), Sense::click()).tr_tip(tip);
        paint_cmd_icon(ui, expand, &expand_hit, "expand");
        if expand_hit.clicked() {
            self.mode = if self.mode == Mode::Fullscreen { Mode::Command } else { Mode::Fullscreen };
            self.page = "overview".into();
        }

        // nav
        let pages = [
            ("home", "overview", "Обзор"),
            ("chat", "chat", "Чат"),
            ("tasks", "tasks", "Задачи"),
            ("memory", "memory", "Память"),
            ("calendar", "schedule", "Расписание"),
            ("chart", "perf", "Система"),
            ("cube", "skills", "Навыки"),
            ("cpu", "service", "Сервис"),
        ];
        for (i, (icon, page, title)) in pages.iter().enumerate() {
            let btn = Rect::from_min_size(Pos2::new(o.nav_left, o.nav_top + i as f32 * o.nav_step), Vec2::splat(o.nav_size));
            let active = self.page == *page;
            let nav_hit = ui.interact(btn, ui.id().with(("cmd-nav", *page)), Sense::click()).tr_tip(*title);
            if nav_hit.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            painter.rect(
                btn,
                12.0 * s,
                if active || nav_hit.hovered() { HOVER } else { Color32::TRANSPARENT },
                Stroke::new(1.4_f32, if active { BORDER_ACTIVE } else if nav_hit.hovered() { BORDER } else { Color32::TRANSPARENT }),
                egui::StrokeKind::Middle,
            );
            paint_icon(&painter, btn.shrink(o.nav_size * 0.3), icon, if active { TEXT } else { MUTED });
            if nav_hit.clicked() {
                self.set_page(page);
            }
        }

        // system panel
        let sys = o.sys;
        painter.rect(sys, 16.0 * s, PANEL, Stroke::new(1.0_f32, BORDER), egui::StrokeKind::Middle);
        let head = (68.0 * s).min(sys.height() * 0.11);
        painter.tr_text(Pos2::new(sys.left() + 24.0 * s, sys.top() + head * 0.47), Align2::LEFT_CENTER, "Система", semibold(font(22.0)), TEXT);
        let cards = self.metric_cards();
        let pitch = (sys.height() - head - 4.0 * s) / 4.0;
        for (i, card) in cards.iter().enumerate() {
            let card_rect = Rect::from_min_size(
                Pos2::new(sys.left() + 12.0 * s, sys.top() + head + i as f32 * pitch),
                Vec2::new(sys.width() - 24.0 * s, pitch - 10.0 * s),
            );
            painter.rect(card_rect, 12.0 * s, PANEL2, Stroke::new(1.0_f32, Color32::from_rgb(0x1E, 0x3E, 0x56)), egui::StrokeKind::Middle);
            let x = card_rect.left() + 16.0 * s;
            let h = card_rect.height();
            let k = (h / (132.0 * s)).min(1.0);
            let spark_w = (card_rect.width() - 32.0 * s) * 0.41;
            let room = card_rect.width() - 32.0 * s - spark_w - 12.0 * s;
            text_fit(&painter, Pos2::new(x, card_rect.top() + h * 0.212), Align2::LEFT_CENTER, card.0, FontId::proportional(font(16.0)), MUTED, room);
            text_fit(&painter, Pos2::new(x, card_rect.top() + h * 0.485), Align2::LEFT_CENTER, &card.1, semibold((font(28.0) * k).max(18.0)), TEXT, room);
            text_fit(&painter, Pos2::new(x, card_rect.top() + h * 0.773), Align2::LEFT_CENTER, &card.2, FontId::proportional(font(14.0)), DIM, room);
            let spark = Rect::from_min_size(Pos2::new(card_rect.right() - 16.0 * s - spark_w, card_rect.center().y - h * 0.258), Vec2::new(spark_w, h * 0.515));
            paint_sparkline(&painter, spark, &card.3, card.4, with_alpha(card.4, 80), card.5);
        }

        // globe
        let c = o.center;
        let g = (c.height() / 750.0).min(c.width() / 680.0).min(s * 1.25);
        let t = (c.height() / 750.0).max(0.72);
        let phrase_y = c.bottom() - 80.0 * t;
        let wave_y = phrase_y - 52.0 * t;
        let status_y = wave_y - 56.0 * t;
        let globe_c = Pos2::new(c.center().x, c.top() + (status_y - c.top()) * 0.473);
        let globe_rect = Rect::from_center_size(globe_c, Vec2::splat(700.0 * g));
        let text_w = (c.width() - 48.0).min(760.0 * s.max(1.0));
        let voice = self.input_level.max(self.output_level);
        let time = self.started.elapsed().as_secs_f32();
        paint_globe(
            &painter,
            globe_rect,
            &self.points_cmd,
            &GlobeView {
                yaw: 0.0,
                tilt: 0.24,
                radius_factor: 0.228,
                glow: 1.0,
                level: voice,
                show_bars: true,
                mini: false,
                facing_americas: false,
                busy: self.command_working(),
                ring_phase: self.ring_phase,
                ticks: true,
            },
            time,
        );
        text_fit(&painter, Pos2::new(globe_c.x, status_y), Align2::CENTER_CENTER, &self.status, FontId::proportional(font(32.0).min(40.0 * t)), TEXT, text_w);
        let wave = Rect::from_center_size(Pos2::new(globe_c.x, wave_y), Vec2::new((330.0 * s).min(text_w), 64.0 * t.min(s)));
        paint_wave(
            &painter,
            wave,
            self.wave_phase * 1.35,
            voice,
            self.wave_particle,
            self.mic_enabled || self.voice_live || self.listening || self.visual == "command",
        );
        let phrase = if self.last_phrase.is_empty() {
            if self.wake_enabled { "Скажите «Элфин» или напишите команду".to_string() } else { "Напишите команду или включите микрофон".to_string() }
        } else {
            crate::i18n::quote(&truncate_title(&crate::i18n::user_data(!self.demo, || crate::i18n::tr(&self.last_phrase)), 60))
        };
        crate::i18n::user_data(!self.last_phrase.is_empty(), || text_fit(&painter, Pos2::new(globe_c.x, phrase_y), Align2::CENTER_CENTER, &phrase, FontId::proportional(font(19.0)), Color32::from_rgb(0xD7, 0xE6, 0xF2), text_w));

        if let Some(lists) = o.lists {
            self.paint_side_lists(ui, lists, s);
        }
        self.paint_input_bar(ui, o.bar, "cmd", (44.0 * s).round(), font(18.0));
    }

    fn paint_side_lists(&mut self, ui: &mut egui::Ui, rect: Rect, s: f32) {
        let font = |size: f32| (size * s).max(size.min(16.0).max(13.0));
        let painter = ui.painter().clone();
        let (left, width) = (rect.left(), rect.width());
        let half = Vec2::new(width, (rect.height() - 16.0 * s) * 0.5);
        let tasks_r = Rect::from_min_size(rect.min, half);
        let sched = Rect::from_min_size(Pos2::new(left, rect.bottom() - half.y), half);
        let rows = (((half.y - 70.0 * s) / (76.0 * s) + 0.1) as usize).clamp(1, 8);
        for (r, id, title, page) in [(tasks_r, "open-tasks", "Активные задачи", "tasks"), (sched, "open-sched", "Расписание", "schedule")] {
            let hit = ui.interact(r, ui.id().with(id), Sense::click());
            if hit.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            painter.rect(r, 16.0 * s, PANEL, Stroke::new(1.0_f32, if hit.hovered() { BORDER_HOVER } else { BORDER }), egui::StrokeKind::Middle);
            painter.tr_text(Pos2::new(r.left() + 24.0 * s, r.top() + 32.0 * s), Align2::LEFT_CENTER, title, semibold(font(22.0)), TEXT);
            painter.tr_text(
                Pos2::new(r.right() - 24.0 * s, r.top() + 32.0 * s),
                Align2::RIGHT_CENTER,
                "Все →",
                FontId::proportional(font(14.0)),
                if hit.hovered() { ACCENT_SOFT } else { DIM },
            );
            if hit.clicked() {
                self.set_page(page);
            }
        }
        let empty = |r: Rect, icon: &str, text: &str| {
            let c = r.center() + Vec2::new(0.0, 14.0 * s);
            paint_icon(&painter, Rect::from_center_size(c - Vec2::new(0.0, 18.0 * s), Vec2::splat(26.0)), icon, DIM);
            painter.tr_text(c + Vec2::new(0.0, 18.0 * s), Align2::CENTER_CENTER, text, FontId::proportional(font(16.0)), MUTED);
        };
        let x0 = left + 24.0 * s;
        let x1 = left + width - 24.0 * s;

        let active_tasks: Vec<_> = self.tasks.iter().filter(|task| !task_closed(&task.status)).take(if self.demo { 3 } else { rows }).cloned().collect();
        if active_tasks.is_empty() {
            empty(tasks_r, "tasks", "Активных задач нет");
        }
        for (i, task) in active_tasks.iter().enumerate() {
            let y = tasks_r.top() + (88.0 + i as f32 * 76.0) * s;
            let color = if task.status == "Выполняется" { OK } else { status_color(&task.status) };
            painter.circle_filled(Pos2::new(x0 + 4.0 * s, y), 4.0 * s, color);
            let stage = if task.stage.is_empty() { &task.status } else { &task.stage };
            let st = text_fit(&painter, Pos2::new(x1, y), Align2::RIGHT_CENTER, stage, FontId::proportional(font(14.0)), MUTED, 160.0 * s);
            let tx = x0 + 20.0 * s;
            text_fit(&painter, Pos2::new(tx, y), Align2::LEFT_CENTER, &task.title, FontId::proportional(font(16.0)), TEXT, st.left() - tx - 12.0);
            if !self.demo {
                let detail = if task.goal.is_empty() || task.goal == task.title { format!("Задача №{} · приоритет {}", task.num, task.priority) } else { task.goal.clone() };
                text_fit(&painter, Pos2::new(tx, y + 26.0 * s), Align2::LEFT_CENTER, &detail, FontId::proportional(font(14.0)), DIM, x1 - tx);
                continue;
            }
            let ratio = [0.68, 0.42, 0.25][i];
            let track = Rect::from_min_size(Pos2::new(x0, y + 24.0 * s), Vec2::new(x1 - x0, 6.0 * s));
            painter.rect_filled(track, 3.0, Color32::from_rgb(0x0A, 0x24, 0x36));
            let mut fill = track;
            fill.set_width(track.width() * ratio);
            painter.rect_filled(fill, 3.0, color);
        }

        let upcoming: Vec<_> = self.rules.iter().filter(|r| r.status == "active").take(rows).collect();
        if upcoming.is_empty() {
            empty(sched, "calendar", "Ближайших событий нет");
        }
        for (i, rule) in upcoming.iter().enumerate() {
            let y = sched.top() + (100.0 + i as f32 * 76.0) * s;
            painter.rect_filled(Rect::from_center_size(Pos2::new(x0 + 1.5, y), Vec2::new(3.0, 48.0 * s)), 1.5, ACCENT);
            let tx = x0 + 18.0 * s;
            painter.tr_text(Pos2::new(tx, y - 12.0 * s), Align2::LEFT_CENTER, format_next(rule.next_utc), semibold(font(20.0)), TEXT);
            text_fit(&painter, Pos2::new(tx, y + 14.0 * s), Align2::LEFT_CENTER, &rule.name, FontId::proportional(font(16.0)), MUTED, x1 - tx);
        }
    }

    fn metric_cards(&self) -> Vec<(&'static str, String, String, Vec<f32>, Color32, bool)> {
        let cpu = format!("{:.0}%", self.display_cpu);
        let ram = match (self.metrics.ram_used_gb, self.metrics.ram_total_gb) {
            (Some(u), Some(t)) => format!("{:.0} / {:.0} ГБ", u, t),
            _ => "Нет данных".into(),
        };
        let gpu = if self.metrics.gpu.is_some() || self.demo {
            format!("{:.0}%", self.display_gpu)
        } else {
            "Нет данных".into()
        };
        let vram = match self.metrics.vram_used_mib {
            Some(v) => match self.metrics.vram_total_mib {
                Some(t) if t > 0.0 => crate::i18n::decimal(format!("{:.1} / {:.0} ГБ", v / 1024.0, t / 1024.0)),
                _ => crate::i18n::decimal(format!("{:.1} ГБ", v / 1024.0)),
            },
            None if self.demo => crate::i18n::decimal(format!("{:.1} / 16 ГБ", self.display_vram / 100.0 * 16.0)),
            None => "Нет данных".into(),
        };
        vec![
            ("Процессор", cpu, "Текущая нагрузка".into(), self.metrics.cpu_hist.clone(), Color32::from_rgb(0x3E, 0xE0, 0xFF), false),
            ("Память", ram, format!("Занято {:.0}%", self.display_ram), self.metrics.ram_hist.clone(), OK, false),
            ("Видеокарта", gpu, self.metrics.gpu_name.clone(), self.metrics.gpu_hist.clone(), ACCENT, false),
            ("Видеопамять", vram, format!("Занято {:.0}%", self.display_vram), self.metrics.vram_hist.clone(), Color32::from_rgb(0x8B, 0x7C, 0xFF), true),
        ]
    }

    fn icon_button(&mut self, ui: &mut egui::Ui, rect: Rect, icon: &str, page: &str, tip: &str) {
        let hit = ui.interact(rect, ui.id().with(("icon", page, icon)), Sense::click()).tr_tip(tip);
        paint_cmd_icon(ui, rect, &hit, icon);
        if hit.clicked() {
            self.set_page(page);
        }
    }

    fn paint_caption_buttons(&mut self, ui: &mut egui::Ui, rect: Rect) {
        // Windows 11 at 96 DPI: caption buttons are 46×32, flush to the top-right corner.
        const BTN_W: f32 = 46.0;
        const BTN_H: f32 = 32.0;
        let painter = ui.painter().clone();
        for (i, name) in ["min", "max", "close"].iter().enumerate() {
            let left = rect.right() - BTN_W * (3 - i) as f32;
            let button = Rect::from_min_size(Pos2::new(left, rect.top()), Vec2::new(BTN_W, BTN_H));
            let hit = ui.interact(button, ui.id().with(("win", *name)), Sense::click());
            let close = *name == "close";
            if hit.hovered() {
                let fill = if close {
                    Color32::from_rgb(0xC4, 0x2B, 0x1C)
                } else {
                    Color32::from_rgba_unmultiplied(255, 255, 255, 22)
                };
                painter.rect_filled(button, 0.0, fill);
            }
            let glyph = Rect::from_center_size(button.center(), Vec2::splat(12.0));
            let color = if hit.hovered() {
                if close {
                    Color32::WHITE
                } else {
                    TEXT
                }
            } else {
                MUTED
            };
            paint_icon(&painter, glyph, if *name == "max" && self.frame.maximized { "restore" } else { name }, color);
            if hit.clicked() {
                match *name {
                    "min" => ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true)),
                    "max" => self.frame.toggle_maximized(ui.ctx()),
                    _ => {
                        if self.close_to_tray {
                            self.close_dialog = true;
                        } else {
                            self.quit_app();
                        }
                    }
                }
            }
        }
    }

    fn owner_badge(&self) -> Option<(String, Color32)> {
        let status = self.health.owner_status.trim();
        if status.is_empty() {
            return None;
        }
        let lower = status.to_lowercase();
        Some(if lower == "ожидание" {
            ("Голос владельца зарегистрирован".into(), OK)
        } else if lower == "голос не записан" {
            ("Голос не записан".into(), DIM)
        } else if lower.contains("регистрац") {
            ("Нужна регистрация голоса".into(), WARN)
        } else if lower.contains("заблок") {
            ("Доступ заблокирован".into(), ERR)
        } else {
            (format!("Владелец: {status}"), DIM)
        })
    }

    fn paint_window(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let painter = ui.painter().clone();
        // Первые кадры после выхода из сферы или трея окно ещё маленькое.
        let rect = Rect::from_min_size(rect.min, rect.size().max(crate::window_frame::MIN - Vec2::splat(4.0)));
        let header_h = HEADER_H;
        let collapsed = self.nav_collapsed;
        let open_k = ui.ctx().animate_bool_with_time(egui::Id::new("nav-open"), !collapsed, 0.14);
        let side_w = lerp_f(SIDE_W_MIN, SIDE_W, open_k).round();
        let mid = rect.top() + header_h * 0.5;
        painter.rect_filled(rect, 0.0, SIDEBAR);

        paint_mark(&painter, Pos2::new(rect.left() + 34.0, mid), 38.0);
        if !collapsed {
            let brand = painter.with_clip_rect(Rect::from_min_size(rect.min, Vec2::new(side_w, header_h)));
            paint_wordmark(&brand, Pos2::new(rect.left() + 62.0, mid), semibold(18.0), TEXT, true);
        }
        let on_chat = self.page == "chat";

        let action_status = self.running_step().map(ActionStep::label);
        let (status_text, status_dot, status_color) = if self.enroll_busy || self.enroll_step > 0 {
            ("Регистрация голоса", ACCENT, ACCENT_SOFT)
        } else if let Some(heard) = self.barge_status() {
            (heard, ACCENT, ACCENT_SOFT)
        } else if self.listen_rx.is_some() {
            ("Распознаю", ACCENT, ACCENT_SOFT)
        } else if self.listening || (self.voice_live && !self.busy && !self.is_speaking()) {
            ("Слушаю", ACCENT, ACCENT_SOFT)
        } else if let Some(action) = action_status.as_deref() {
            (action, ACCENT, ACCENT_SOFT)
        } else if self.busy && !self.is_speaking() {
            ("Думаю", ACCENT, ACCENT_SOFT)
        } else if self.is_speaking() {
            ("Отвечаю", ACCENT, ACCENT_SOFT)
        } else if self.demo {
            ("Демо-режим", OK, MUTED)
        } else if self.server_busy || self.agent_busy {
            ("Перезапуск сервера", WARN, WARN)
        } else if self.connected && !self.health.bridge {
            ("Нет связи с ядром", WARN, WARN)
        } else if self.connected {
            ("В сети", OK, MUTED)
        } else if self.health.bridge_detail == "проверка" {
            ("Проверяю связь", DIM, MUTED)
        } else {
            ("Нет связи", ERR, ERR)
        };
        let status_x = rect.left() + side_w + PAGE_PAD;
        painter.circle_filled(Pos2::new(status_x + 4.0, mid), 4.0, status_dot);
        let reserve = if on_chat { chat_panel::CHATS_BTN_W + GAP_M } else { 0.0 };
        let room = (rect.right() - 138.0 - reserve - status_x - 32.0).min(560.0);
        text_fit(&painter, Pos2::new(status_x + 16.0, mid), Align2::LEFT_CENTER, status_text, FontId::proportional(14.0), status_color, room);

        self.paint_caption_buttons(ui, rect);
        let drag = Rect::from_min_max(rect.min, Pos2::new(rect.right() - 138.0, rect.top() + header_h));
        let drag_hit = ui.interact(drag, ui.id().with("drag-win"), Sense::click_and_drag());
        if drag_hit.double_clicked() {
            self.frame.toggle_maximized(ui.ctx());
        } else if drag_hit.drag_started() {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }
        if on_chat {
            self.paint_chats_toggle(ui, rect, mid);
        }

        let nav = [
            ("group", "", "Работа", ""),
            ("page", "chat", "Чат", "chat"),
            ("page", "overview", "Обзор", "home"),
            ("page", "tasks", "Задачи", "tasks"),
            ("page", "schedule", "Расписание", "calendar"),
            ("page", "memory", "Память", "memory"),
            ("page", "skills", "Навыки", "cube"),
            ("page", "learn", "Обучение", "learn"),
            ("group", "", "Наблюдение", ""),
            ("page", "vision", "Экран", "vision"),
            ("page", "perf", "Система", "chart"),
            ("page", "notify", "События", "bell"),
            ("group", "", "Обслуживание", ""),
            ("page", "service", "Сервис", "cpu"),
            ("group", "", "Клиент", ""),
            ("page", "settings", "Настройки", "gear"),
        ];
        let unread = self.notices.iter().filter(|n| !n.read).count();
        let fold_h = 52.0;
        let nav_rect = Rect::from_min_max(Pos2::new(rect.left(), rect.top() + header_h), Pos2::new(rect.left() + side_w, rect.bottom() - fold_h));
        let mut nav_ui = ui.new_child(egui::UiBuilder::new().id_salt("nav").max_rect(nav_rect));
        nav_ui.set_clip_rect(nav_rect);
        let mut go: Option<&str> = None;
        // В невысоком окне пункты меню сжимаются, чтобы все разделы были видны без прокрутки.
        let tight = ((610.0 - nav_rect.height()) / 74.0).clamp(0.0, 1.0);
        let squeeze = |full: f32, short: f32| lerp_f(full, short, tight).round();
        egui::ScrollArea::vertical()
            .id_salt("nav-scroll")
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(&mut nav_ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (i, (kind, id, title, icon)) in nav.iter().enumerate() {
                    if *kind == "group" {
                        let h = if i == 0 { squeeze(28.0, 24.0) } else { squeeze(38.0, 28.0) };
                        let (r, _) = ui.allocate_exact_size(Vec2::new(side_w, h), Sense::hover());
                        if !collapsed {
                            ui.painter().tr_text(Pos2::new(r.left() + 26.0, r.bottom() - squeeze(14.0, 11.0)), Align2::LEFT_CENTER, *title, semibold(12.0), DIM);
                        } else if i > 0 {
                            let x = r.left() + 34.0;
                            ui.painter().hline((x - 12.0)..=(x + 12.0), r.center().y, Stroke::new(1.0_f32, BORDER));
                        }
                        continue;
                    }
                    let (slot, _) = ui.allocate_exact_size(Vec2::new(side_w, squeeze(38.0, 35.0)), Sense::hover());
                    let row = Rect::from_min_max(Pos2::new(slot.left() + 12.0, slot.top() + 1.0), Pos2::new(slot.right() - 12.0, slot.bottom() - 1.0));
                    let active = self.page == *id;
                    let hit = ui.interact(row, ui.id().with(("nav", *id)), Sense::click());
                    if collapsed {
                        chat_panel::nav_tip(ui, &hit, title);
                    }
                    if hit.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    let p = ui.painter();
                    if active {
                        p.rect_filled(row, 6.0, NAV_SELECTED);
                        p.rect_filled(Rect::from_center_size(Pos2::new(row.left() + 1.5, row.center().y), Vec2::new(3.0, 16.0)), 1.5, ACCENT);
                    } else if hit.hovered() {
                        p.rect_filled(row, 6.0, CARD);
                    }
                    paint_icon(
                        p,
                        Rect::from_center_size(Pos2::new(row.left() + 22.0, row.center().y), Vec2::splat(18.0)),
                        icon,
                        if active { ACCENT } else { MUTED },
                    );
                    if collapsed {
                        if *id == "notify" && unread > 0 {
                            p.circle_filled(Pos2::new(row.left() + 31.0, row.center().y - 8.0), 4.0, ACCENT);
                        }
                    } else {
                        p.tr_text(
                            Pos2::new(row.left() + 44.0, row.center().y),
                            Align2::LEFT_CENTER,
                            *title,
                            if active { semibold(15.0) } else { FontId::proportional(15.0) },
                            if active || hit.hovered() { TEXT } else { BODY },
                        );
                    }
                    if !collapsed && *id == "notify" && unread > 0 {
                        let c = Pos2::new(row.right() - 20.0, row.center().y);
                        p.circle_filled(c, 10.0, ACCENT);
                        p.tr_text(c, Align2::CENTER_CENTER, unread.min(9).to_string(), semibold(12.0), ON_ACCENT);
                    }
                    if hit.clicked() {
                        go = Some(*id);
                    }
                }
                ui.add_space(squeeze(12.0, 4.0));
            });
        if let Some(id) = go {
            self.set_page(id);
        }
        let fold = Rect::from_min_max(Pos2::new(rect.left() + 12.0, rect.bottom() - fold_h + 4.0), Pos2::new(rect.left() + side_w - 12.0, rect.bottom() - fold_h + 40.0));
        let hit = ui.interact(fold, ui.id().with("nav-fold"), Sense::click());
        if collapsed {
            chat_panel::nav_tip(ui, &hit, "Развернуть меню");
        }
        let fold_p = painter.with_clip_rect(Rect::from_min_max(Pos2::new(rect.left(), nav_rect.bottom()), Pos2::new(rect.left() + side_w, rect.bottom())));
        if hit.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            fold_p.rect_filled(fold, 6.0, CARD);
        }
        let tone = if hit.hovered() { TEXT } else { MUTED };
        paint_icon(&fold_p, Rect::from_center_size(Pos2::new(fold.left() + 22.0, fold.center().y), Vec2::splat(16.0)), if collapsed { "nav_expand" } else { "nav_collapse" }, tone);
        if !collapsed {
            fold_p.tr_text(Pos2::new(fold.left() + 44.0, fold.center().y), Align2::LEFT_CENTER, "Свернуть меню", FontId::proportional(14.0), tone);
        }
        if hit.clicked() {
            self.nav_collapsed = !collapsed;
            self.save_ui_prefs();
        }

        let body = Rect::from_min_max(Pos2::new(rect.left() + side_w, rect.top() + header_h), rect.max);
        let corner = egui::CornerRadius { nw: 10, ne: 0, sw: 0, se: 0 };
        painter.rect(
            Rect::from_min_max(body.min, body.max + Vec2::splat(2.0)),
            corner,
            BG_CHAT,
            Stroke::new(1.0_f32, CARD_BORDER),
            egui::StrokeKind::Inside,
        );
        let mut body = body;
        self.chats_w = chat_panel::chats_width(body.width());
        if self.chats_open && self.page == "chat" {
            let panel = Rect::from_min_max(Pos2::new(body.right() - self.chats_w, body.top()), body.max);
            self.paint_chats_panel(ui, panel);
            body.max.x = panel.left();
        }
        let mut content = ui.new_child(egui::UiBuilder::new().id_salt(("page", self.page.clone())).max_rect(body));
        content.set_clip_rect(body);
        let ui = &mut content;
        match self.page.as_str() {
            "chat" => self.paint_chat(ui, body),
            "tasks" => self.paint_tasks(ui, body),
            "schedule" => self.paint_schedule(ui, body),
            "memory" => self.paint_memory(ui, body),
            "skills" => self.paint_skills(ui, body),
            "learn" => self.paint_learn(ui, body),
            "vision" => self.paint_vision(ui, body),
            "perf" => self.paint_perf(ui, body),
            "service" => self.paint_service(ui, body),
            "notify" => self.paint_notify(ui, body),
            "settings" => self.paint_settings(ui, body),
            _ => self.paint_chat(ui, body),
        }
    }

    fn composer_hint(&self) -> &'static str {
        if self.busy {
            "Модель отвечает… Напишите, чтобы уточнить"
        } else if self.is_speaking() {
            "Напишите, чтобы перебить и уточнить…"
        } else if self.listen_rx.is_some() {
            "Распознаю речь…"
        } else if self.voice_live {
            "Говорите, я слушаю…"
        } else {
            "Введите сообщение или команду…"
        }
    }

    /// Поле ввода с кнопками вложения, микрофона, остановки и отправки.
    fn paint_input_bar(&mut self, ui: &mut egui::Ui, bar: Rect, salt: &str, btn: f32, font: f32) {
        let id = egui::Id::new((salt, "field"));
        let focused = ui.memory(|memory| memory.has_focus(id));
        paint_composer(ui, bar, focused);
        let pad = ((bar.height() - btn) * 0.5).round();
        let slot = |x: f32| Rect::from_min_size(Pos2::new(x, bar.top() + pad), Vec2::splat(btn));
        let attach = slot(bar.left() + pad);
        let send = slot(bar.right() - pad - btn);
        let stop = slot(send.left() - GAP_S - btn);
        let mic = slot(stop.left() - GAP_S - btn);

        if icon_action(ui, attach, &format!("{salt}-attach"), "attach", ButtonKind::Ghost, "Прикрепить файл") {
            self.pick_attachment();
        }
        let field = Rect::from_min_max(Pos2::new(attach.right() + GAP_M, bar.top() + pad), Pos2::new(mic.left() - GAP_M, bar.bottom() - pad));
        let hit = ui.interact(Rect::from_x_y_ranges(field.x_range(), bar.y_range()), id.with("hit"), Sense::click());
        let hint_text = self.composer_hint();
        self.chat_menu_shown();
        let response = self.chat_input(ui, field, Rect::from_x_y_ranges(field.x_range(), bar.y_range()), id, hint_text, font);
        if hit.clicked() {
            response.request_focus();
        }
        if ui.input(|i| i.key_pressed(Key::Enter)) && (response.lost_focus() || response.has_focus()) {
            self.send_draft();
            response.request_focus();
        }
        let (mic_icon, mic_kind, mic_tip) = if self.voice_live {
            ("mic", ButtonKind::Choice, "Выключить разговор")
        } else if self.mic_enabled {
            ("mic", ButtonKind::Ghost, "Включить разговор голосом")
        } else {
            ("mic_off", ButtonKind::Ghost, "Микрофон отключён. Нажмите, чтобы включить")
        };
        if icon_action(ui, mic, &format!("{salt}-mic"), mic_icon, mic_kind, mic_tip) {
            self.toggle_listen();
        }
        let stop_kind = if self.busy || self.is_speaking() { ButtonKind::Danger } else { ButtonKind::Ghost };
        if icon_action(ui, stop, &format!("{salt}-stop"), "stop", stop_kind, "Остановить") {
            self.stop_all();
        }
        if icon_action(ui, send, &format!("{salt}-send"), "send", ButtonKind::Primary, "Отправить (Enter)") {
            self.send_draft();
        }
    }

    fn paint_chat(&mut self, ui: &mut egui::Ui, body: Rect) {
        let painter = ui.painter().clone();
        let inner = body.shrink2(Vec2::new(PAGE_PAD, 0.0));
        let head_h = 104.0;
        let head_mid = body.top() + 20.0 + 36.0;

        let title = painter.tr_text(Pos2::new(inner.left(), head_mid - 18.0), Align2::LEFT_CENTER, "Чат", semibold(widgets::FONT_TITLE), TEXT);
        let globe_r = 34.0;
        let globe_c = Pos2::new(inner.right() - globe_r * 1.3, head_mid);
        let wave_w = (inner.width() - 600.0).clamp(0.0, 360.0);
        let text_room = (globe_c.x - globe_r * 1.4 - wave_w - inner.left() - GAP_L).max(120.0);
        if let Some((text, color)) = self.owner_badge() {
            let size = widgets::pill_size(&painter, &text);
            let w = size.x.min((text_room - title.width() - GAP_M).max(60.0));
            let r = Rect::from_min_size(Pos2::new(title.right() + GAP_M, (title.center().y - size.y * 0.5).round()), Vec2::new(w, size.y));
            widgets::paint_pill(&painter, r, &text, color);
        }
        let subtitle = self.model_subtitle();
        let row_y = head_mid + 24.0;
        let used = self.paint_model_switch(ui, Pos2::new(inner.left(), row_y), text_room);
        let rest = text_room - used - GAP_M;
        if rest > 60.0 {
            let tone = if self.private_mode { WARN } else { MUTED };
            text_fit(&painter, Pos2::new(inner.left() + used + GAP_M, row_y), Align2::LEFT_CENTER, &subtitle, FontId::proportional(14.0), tone, rest);
        }

        let voice = self.input_level.max(self.output_level);
        if wave_w > 80.0 {
            let wave = Rect::from_min_size(Pos2::new(globe_c.x - globe_r * 1.3 - GAP_M - wave_w, head_mid - 32.0), Vec2::new(wave_w, 64.0));
            let mut soft = painter.clone();
            soft.set_opacity(0.45 + voice.min(1.0) * 0.5);
            paint_wave(&soft, wave, self.wave_phase, voice, self.wave_particle, self.mic_enabled || self.voice_live || self.listening);
        }
        painter.circle_filled(globe_c, globe_r, Color32::from_rgb(0x03, 0x14, 0x22));
        paint_globe(
            &painter,
            Rect::from_center_size(globe_c, Vec2::splat(globe_r / 0.36)),
            &self.points_mini,
            &GlobeView {
                yaw: 0.0,
                tilt: 0.0,
                radius_factor: 0.36,
                glow: 0.9,
                level: voice,
                show_bars: false,
                mini: true,
                facing_americas: true,
                busy: self.command_working(),
                ring_phase: self.ring_phase,
                ticks: false,
            },
            self.started.elapsed().as_secs_f32(),
        );

        let bar = Rect::from_min_max(Pos2::new(inner.left(), body.bottom() - PAGE_PAD - 56.0), Pos2::new(inner.right(), body.bottom() - PAGE_PAD));
        let attach_h = if self.attachments.is_empty() { 0.0 } else { 40.0 };
        let reply_h = self.reply_height(&painter, bar.width());
        let above = attach_h + if reply_h > 0.0 { reply_h + GAP_S } else { 0.0 };
        let mut list_top = body.top() + head_h + GAP_S;

        let mut shown = false;
        if !self.demo {
            let r = Rect::from_min_size(Pos2::new(inner.left(), list_top), Vec2::new(inner.width(), 320.0));
            let mut b = ui.new_child(egui::UiBuilder::new().id_salt("startup").max_rect(r));
            shown = self.paint_startup(&mut b);
            if shown {
                list_top = b.min_rect().bottom() + GAP_M;
            }
        }
        let checking = self.startup.launcher.progress().phase == crate::launcher::Phase::Checking;
        let offline = !shown && !checking && !self.demo && self.health.bridge_detail != "проверка" && !self.health.bridge;
        if offline {
            let r = Rect::from_min_size(Pos2::new(inner.left(), list_top), Vec2::new(inner.width(), 300.0));
            let mut b = ui.new_child(egui::UiBuilder::new().id_salt("offline").max_rect(r));
            let (color, title, text) = if self.connected {
                (WARN, "Ядро помощника недоступно", "Команды не выполняются, на вопросы отвечает только модель.")
            } else {
                (ERR, "Нет связи с локальным ядром", "Проверьте, запущены ли модель и сервисы помощника.")
            };
            if widgets::banner_with(&mut b, color, title, text, Some("Открыть сервис")) {
                self.set_page("service");
            }
            list_top = b.min_rect().bottom() + GAP_M;
        }
        if !self.demo {
            let room = bar.top() - list_top;
            let r = Rect::from_min_size(Pos2::new(inner.left(), list_top), Vec2::new(inner.width(), 360.0));
            let mut b = ui.new_child(egui::UiBuilder::new().id_salt("update-notice").max_rect(r));
            if self.paint_update_notice(&mut b, room) {
                list_top = b.min_rect().bottom() + GAP_M;
            }
        }

        let list = Rect::from_min_max(Pos2::new(inner.left(), list_top), Pos2::new(inner.right() + GUTTER, bar.top() - GAP_M - above));
        let empty = !self.busy && self.messages.iter().enumerate().all(|(i, m)| i == 0 && m.role == "system");
        if empty {
            let c = list.center() - Vec2::new(GUTTER * 0.5, 0.0);
            if list.height() > 160.0 {
                let icon_c = c - Vec2::new(0.0, 56.0);
                painter.circle_filled(icon_c, 32.0, CARD);
                painter.circle_stroke(icon_c, 32.0, Stroke::new(1.0_f32, CARD_BORDER));
                paint_icon(&painter, Rect::from_center_size(icon_c, Vec2::splat(28.0)), "chat", ACCENT);
                painter.tr_text(c + Vec2::new(0.0, 4.0), Align2::CENTER_CENTER, "Чем помочь?", semibold(20.0), TEXT);
                let how = if self.wake_enabled && self.mic_enabled {
                    "Напишите сообщение или скажите «Элфин» и команду."
                } else {
                    "Напишите сообщение или включите микрофон, чтобы говорить голосом."
                };
                text_fit(&painter, c + Vec2::new(0.0, 34.0), Align2::CENTER_CENTER, how, FontId::proportional(15.0), MUTED, inner.width());
                text_fit(&painter, c + Vec2::new(0.0, 58.0), Align2::CENTER_CENTER, "Ctrl+K — быстрый переход к разделу", FontId::proportional(13.0), DIM, inner.width());
            }
        } else {
            let mut l = ui.new_child(egui::UiBuilder::new().id_salt("chat-list").max_rect(list));
            l.set_clip_rect(list);
            let blocked = self.chat_blocked();
            self.chat_menu.begin_list(&l, list, blocked);
            let salt = egui::Id::new(("chat-scroll", &self.chats.active));
            if std::mem::take(&mut self.chat_menu.to_end) {
                egui::scroll_area::State::default().store(l.ctx(), l.make_persistent_id(egui::Id::new(salt)));
            }
            egui::ScrollArea::vertical()
                .id_salt(salt)
                .drag_to_scroll(false)
                .auto_shrink([false, false])
                .stick_to_bottom(true)
                .show(&mut l, |ui| {
                    let avail = inner.width().max(120.0);
                    ui.set_width(avail);
                    ui.spacing_mut().item_spacing = Vec2::new(GAP_S, GAP_M);
                    // Картинки из сети грузятся сами только в автопоиске.
                    let allow_remote = self.web_mode == "auto";
                    let time = self.started.elapsed().as_secs_f32();
                    let mut snapshot = self.messages.clone();
                    if self.demo && crate::i18n::localized() {
                        snapshot.iter_mut().for_each(|m| m.text = crate::i18n::tr(&m.text));
                    }
                    for (i, ChatLine { role, text, step, quote, .. }) in snapshot.iter().enumerate() {
                        if step.is_some() {
                            // Подряд идущие шаги рисуются одной группой.
                            if i == 0 || snapshot[i - 1].step.is_none() {
                                let steps: Vec<ActionStep> = snapshot[i..].iter().map_while(|m| m.step.clone()).collect();
                                if actions::paint_steps(ui, i, &steps, avail * 0.8, time) {
                                    if let Some(first) = self.messages[i].step.as_mut() {
                                        first.toggle();
                                    }
                                }
                                self.paint_found_files(ui, &snapshot, i, avail * 0.92);
                            }
                            continue;
                        }
                        if i == 0 && role == "system" {
                            continue;
                        }
                        let area = ui.push_id(i, |ui| match role.as_str() {
                            "system" => paint_chat_note(ui, text),
                            live_turn::CUT_ROLE => live_turn::paint_cut_note(ui, text),
                            models::NOTE_ROLE => models::paint_note(ui, text, avail * 0.8),
                            "error" => paint_chat_error(ui, text, avail * 0.8),
                            _ => {
                                let (text, pics) = crate::markdown::split_pictures(text, allow_remote);
                                let wrap_w = if looks_rich(&text) { avail * 0.92 } else { avail * 0.8 };
                                let rect = paint_chat_bubble(ui, &mut self.md_cache, &mut self.chat_menu, &mut self.gallery, &pics, i, &text, quote.as_ref(), role == "user", (wrap_w - 34.0).max(96.0), allow_remote);
                                self.chat_menu.place(i, rect);
                            }
                        }).response.rect;
                        if matches!(role.as_str(), "system" | "error" | live_turn::CUT_ROLE | models::NOTE_ROLE) {
                            self.chat_menu.place(i, area);
                        }
                        self.paint_found_files(ui, &snapshot, i, avail * 0.92);
                    }
                    let acting = self.messages.last().and_then(|m| m.step.as_ref()).is_some_and(ActionStep::is_running);
                    let waiting = self.busy && !acting && self.messages.last().map(|m| m.role.as_str()) != Some("assistant");
                    if waiting {
                        paint_chat_waiting(ui, time);
                    }
                    ui.add_space(2.0);
                    self.chat_menu.end_list(ui, &snapshot);
                });
        }
        if reply_h > 0.0 {
            self.paint_reply_bar(ui, Rect::from_min_size(Pos2::new(bar.left(), bar.top() - above), Vec2::new(bar.width(), reply_h)));
        }

        if !self.attachments.is_empty() {
            let names = self
                .attachments
                .iter()
                .map(|path| Path::new(path).file_name().and_then(|name| name.to_str()).unwrap_or(path))
                .collect::<Vec<_>>()
                .join(", ");
            let blind = self.blind_hint();
            let room = if blind.is_some() { (inner.width() * 0.4 - 80.0).max(60.0) } else { inner.width() - 80.0 };
            let galley = widgets::text_galley(&painter, &names, FontId::proportional(13.0), TEXT, room, 1);
            let chip = Rect::from_min_size(Pos2::new(bar.left(), bar.top() - 38.0), Vec2::new((galley.size().x + 72.0).ceil(), 30.0));
            painter.rect(chip, 6.0, CONTROL, Stroke::new(1.0_f32, BORDER), egui::StrokeKind::Inside);
            match self.attachments.iter().find(|a| crate::markdown::is_image(a)) {
                Some(path) => self.gallery.paint_small(ui, Rect::from_center_size(Pos2::new(chip.left() + 16.0, chip.center().y), Vec2::splat(22.0)), path),
                None => paint_icon(&painter, Rect::from_center_size(Pos2::new(chip.left() + 17.0, chip.center().y), Vec2::splat(15.0)), "file", ACCENT),
            }
            painter.galley(Pos2::new(chip.left() + 32.0, chip.center().y - galley.size().y * 0.5), galley, TEXT);
            if let Some(hint) = blind {
                let x = chip.right() + GAP_M;
                paint_icon(&painter, Rect::from_center_size(Pos2::new(x + 8.0, chip.center().y), Vec2::splat(15.0)), "warning", WARN);
                let r = text_fit(&painter, Pos2::new(x + 22.0, chip.center().y), Align2::LEFT_CENTER, hint, FontId::proportional(13.0), WARN, bar.right() - x - 22.0);
                ui.interact(r, ui.id().with("blind-hint"), Sense::hover()).tr_tip(hint);
            }
            let drop = Rect::from_center_size(Pos2::new(chip.right() - 16.0, chip.center().y), Vec2::splat(22.0));
            if icon_action(ui, drop, "attach-drop", "close", ButtonKind::Ghost, "Убрать вложения") {
                self.drop_attachments();
            }
        }
        self.paint_input_bar(ui, bar, "chat", CONTROL_H, 16.0);
    }

    fn paint_tasks(&mut self, ui: &mut egui::Ui, body: Rect) {
        page(ui, body, |ui| {
            page_header(ui, "Задачи", "Очередь локальных задач: создание, пауза и отмена.");
            fixed(ui, |ui| {
                card(ui, |ui| {
                    row(ui, |ui| {
                        let btn = button_width(ui, "Создать");
                        let field_w = ((ui.available_width() - btn - GAP_S * 2.0) * 0.5).floor();
                        let a = field(ui, "task-title", &mut self.task_title, "Название задачи", field_w);
                        let b = field(ui, "task-goal", &mut self.task_goal, "Цель (необязательно)", field_w);
                        let ready = !self.task_title.trim().is_empty();
                        let enter = submitted(ui, &a) || submitted(ui, &b);
                        if (button_ex(ui, "Создать", ButtonKind::Primary, 0.0, ready).clicked() || enter) && ready {
                            let created = crate::backend::bridge_post(
                                "/v1/task",
                                serde_json::json!({"op":"create","title": self.task_title, "goal": self.task_goal}),
                            );
                            match created.or_else(|_| self.store.create_task(&self.task_title, &self.task_goal).map(|_| serde_json::json!({"ok":true}))) {
                                Ok(_) => {
                                    self.task_title.clear();
                                    self.task_goal.clear();
                                    self.refresh_lists();
                                    self.toast("Задача создана.");
                                }
                                Err(err) => self.toast(err),
                            }
                        }
                    });
                });
            });
            scroll(ui, "tasks-scroll", |ui| {
                let tasks = self.tasks.clone();
                if tasks.is_empty() {
                    empty_state(ui, "tasks", "Очередь пуста", "Введите название в форме выше, чтобы создать первую задачу.");
                }
                for task in tasks {
                    ui.push_id(&task.id, |ui| {
                        item_card(ui, |ui| {
                            let closed = task_closed(&task.status);
                            let paused = task.status.to_lowercase().contains("пауз");
                            let toggle = if paused { "Продолжить" } else { "Пауза" };
                            let actions_w = if closed { 0.0 } else { buttons_width(ui, &[toggle, "Приоритет +1", "Отменить"]) };
                            let picked = split_row(
                                ui,
                                actions_w,
                                |ui| {
                                    strong(ui, format!("№{} · {}", task.num, task.title), 16.0);
                                    if !task.goal.is_empty() && task.goal != task.title {
                                        label(ui, &task.goal, 14.0, MUTED);
                                    }
                                    ui.add_space(2.0);
                                    meta_row(ui, |ui| {
                                        pill(ui, &ru_label(&task.status), status_color(&task.status));
                                        let mut meta = format!("Приоритет {}", task.priority);
                                        if !task.stage.is_empty() && task.stage != task.status && !closed {
                                            meta.push_str(&format!(" · этап: {}", task.stage));
                                        }
                                        hint(ui, meta);
                                    });
                                },
                                |ui| {
                                    if closed {
                                        return 0;
                                    }
                                    let mut picked = 0;
                                    if ghost_button(ui, toggle).clicked() {
                                        picked = if toggle == "Пауза" { 1 } else { 2 };
                                    }
                                    if ghost_button(ui, "Приоритет +1").clicked() {
                                        picked = 3;
                                    }
                                    if danger_button(ui, "Отменить").clicked() {
                                        picked = 4;
                                    }
                                    picked
                                },
                            );
                            match picked {
                                1 => {
                                    let _ = crate::backend::bridge_post("/v1/task", serde_json::json!({"op":"pause","id": task.id}));
                                    let _ = self.store.set_task_status(&task.id, "На паузе");
                                }
                                2 => {
                                    let _ = crate::backend::bridge_post("/v1/task", serde_json::json!({"op":"resume","id": task.id}));
                                    let _ = self.store.set_task_status(&task.id, "В очереди");
                                }
                                3 => {
                                    let _ = crate::backend::bridge_post("/v1/task", serde_json::json!({"op":"priority","id": task.id, "priority": task.priority + 1}));
                                    let _ = self.store.bump_priority(&task.id);
                                }
                                4 => {
                                    let _ = crate::backend::bridge_post("/v1/task", serde_json::json!({"op":"cancel","id": task.id}));
                                    let _ = self.store.set_task_status(&task.id, "Отменена");
                                }
                                _ => return,
                            }
                            self.refresh_lists();
                        });
                    });
                }
            });
        });
    }

    fn paint_schedule(&mut self, ui: &mut egui::Ui, body: Rect) {
        page(ui, body, |ui| {
            page_header(ui, "Расписание", "Разовые и повторные события по местному времени.");
            fixed(ui, |ui| {
                card(ui, |ui| {
                    row(ui, |ui| {
                        let font = FontId::proportional(14.0);
                        let pre = widgets::text_width(ui, "через", font.clone()).ceil();
                        let post = widgets::text_width(ui, "мин", font).ceil();
                        let used = pre + 72.0 + post + button_width(ui, "Добавить") + GAP_S * 4.0 + 8.0;
                        let w = ui.available_width() - used;
                        let a = field(ui, "rule-name", &mut self.rule_name, "Название события", w);
                        ui.add_space(4.0);
                        ui.add(egui::Label::new(RichText::new(crate::i18n::tr("через")).size(14.0).color(MUTED)).selectable(false));
                        let b = field(ui, "rule-min", &mut self.rule_minutes, "30", 72.0);
                        ui.add(egui::Label::new(RichText::new(crate::i18n::tr("мин")).size(14.0).color(MUTED)).selectable(false));
                        ui.add_space(4.0);
                        let minutes = self.rule_minutes.trim().parse::<i64>().ok().filter(|m| *m > 0);
                        let ready = !self.rule_name.trim().is_empty() && minutes.is_some();
                        let enter = submitted(ui, &a) || submitted(ui, &b);
                        if (button_ex(ui, "Добавить", ButtonKind::Primary, 0.0, ready).clicked() || enter) && ready {
                            let minutes = minutes.unwrap_or(30);
                            let added = crate::backend::bridge_post(
                                "/v1/schedule",
                                serde_json::json!({"op":"add","name": self.rule_name, "minutes": minutes}),
                            );
                            match added.or_else(|_| self.store.add_rule(&self.rule_name, minutes).map(|_| serde_json::json!({"ok":true}))) {
                                Ok(_) => {
                                    self.rule_name.clear();
                                    self.refresh_lists();
                                    self.toast("Событие добавлено.");
                                }
                                Err(err) => self.toast(err),
                            }
                        }
                    });
                    if !self.rule_minutes.trim().parse::<i64>().is_ok_and(|m| m > 0) {
                        label(ui, "Укажите целое число минут больше нуля.", 13.0, WARN);
                    }
                });
            });
            scroll(ui, "schedule-scroll", |ui| {
                let rules = self.rules.clone();
                if rules.is_empty() {
                    empty_state(ui, "calendar", "Событий пока нет", "Добавьте событие и укажите, через сколько минут оно наступит.");
                }
                for rule in rules {
                    ui.push_id(&rule.id, |ui| {
                        item_card(ui, |ui| {
                            let actions: Vec<(&str, &str, &str)> = match rule.status.as_str() {
                                "done" => vec![],
                                "active" => vec![("Пауза", "pause", "paused"), ("Отключить", "disable", "disabled")],
                                "disabled" => vec![("Включить", "enable", "active")],
                                _ => vec![("Включить", "enable", "active"), ("Отключить", "disable", "disabled")],
                            };
                            let names: Vec<&str> = actions.iter().map(|a| a.0).collect();
                            let w = buttons_width(ui, &names);
                            let picked = split_row(
                                ui,
                                w,
                                |ui| {
                                    strong(ui, &rule.name, 16.0);
                                    ui.add_space(2.0);
                                    meta_row(ui, |ui| {
                                        pill(ui, &ru_label(&rule.status), status_color(&rule.status));
                                        let when = if rule.status == "active" { "далее в" } else { "время" };
                                        hint(ui, format!("{} · {}", widgets::capitalize(&ru_label(&rule.kind)), crate::i18n::fmt(&format!("{when} {{0}}"), &[&format_next(rule.next_utc)])));
                                    });
                                },
                                |ui| {
                                    let mut picked = None;
                                    for (name, op, next) in &actions {
                                        let kind = if *op == "disable" { ButtonKind::Danger } else { ButtonKind::Ghost };
                                        if widgets::button(ui, name, kind).clicked() {
                                            picked = Some((*op, *next));
                                        }
                                    }
                                    picked
                                },
                            );
                            if let Some((op, next)) = picked {
                                let _ = crate::backend::bridge_post("/v1/schedule", serde_json::json!({"op": op, "id": rule.id}));
                                let _ = self.store.set_rule_status(&rule.id, next);
                                self.refresh_lists();
                            }
                        });
                    });
                }
            });
        });
    }

    fn paint_memory(&mut self, ui: &mut egui::Ui, body: Rect) {
        page(ui, body, |ui| {
            let pause_label = if self.memory_paused { "Продолжить запись" } else { "Пауза записи" };
            if page_header_with(
                ui,
                "Память",
                "Факты, которые Элфин помнит между разговорами и учитывает в ответах.",
                Some((pause_label, ButtonKind::Ghost, true)),
            ) {
                let next = !self.memory_paused;
                match crate::backend::bridge_post("/v1/memory", serde_json::json!({"op":"pause","paused": next})) {
                    Ok(_) => {
                        self.memory_paused = next;
                        self.toast(if next { "Запись в память на паузе." } else { "Память снова записывает факты." });
                    }
                    Err(err) => self.toast(err),
                }
            }
            fixed(ui, |ui| {
                if self.memory_paused {
                    banner(ui, WARN, "Запись на паузе", "Новые факты не сохраняются. Поиск по сохранённым работает.");
                }
                card(ui, |ui| {
                    row(ui, |ui| {
                        let w = ui.available_width() - button_width(ui, "Запомнить") - GAP_S;
                        let r = field(ui, "memory-draft", &mut self.memory_draft, "Новый факт, например: встречи назначаю после 10:00", w);
                        let ready = !self.memory_draft.trim().is_empty();
                        if (button_ex(ui, "Запомнить", ButtonKind::Primary, 0.0, ready).clicked() || submitted(ui, &r)) && ready {
                            match crate::backend::bridge_post("/v1/memory", serde_json::json!({"op":"remember","text": self.memory_draft})) {
                                Ok(value) => {
                                    if value.get("ok").and_then(|v| v.as_bool()).unwrap_or(true) {
                                        self.memory_draft.clear();
                                        self.refresh_lists();
                                        self.toast("Факт сохранён.");
                                    } else {
                                        self.toast(value.get("detail").and_then(|v| v.as_str()).unwrap_or("Факт не сохранён").to_string());
                                    }
                                }
                                Err(err) => self.toast(err),
                            }
                        }
                    });
                });
                if (!self.memory.is_empty() || !self.memory_query.is_empty())
                    && field_ex(ui, "memory-query", &mut self.memory_query, "Поиск по фактам", 0.0, Some("search")).changed() {
                    self.memory = self.store.list_memory(&self.memory_query);
                }
            });
            scroll(ui, "memory-scroll", |ui| {
                let items = self.memory.clone();
                if items.is_empty() {
                    if self.memory_query.trim().is_empty() {
                        empty_state(ui, "memory", "Фактов пока нет", "Добавьте факт в форме выше или скажите Элфину «запомни…».");
                    } else {
                        empty_state(ui, "search", "Ничего не найдено", "Попробуйте изменить запрос или очистить поиск.");
                    }
                }
                for item in items {
                    ui.push_id(&item.id, |ui| {
                        item_card(ui, |ui| {
                            let w = button_width(ui, "Забыть");
                            let forget = split_row(
                                ui,
                                w,
                                |ui| {
                                    ui.add(egui::Label::new(RichText::new(&item.text).color(TEXT).size(15.0)).wrap());
                                    let meta: Vec<String> = [&item.project, &item.category, &item.source]
                                        .iter()
                                        .filter(|v| !v.is_empty())
                                        .map(|v| ru_label(v))
                                        .collect();
                                    if !meta.is_empty() {
                                        hint(ui, widgets::capitalize(&meta.join(" · ")));
                                    }
                                },
                                |ui| danger_button(ui, "Забыть").clicked(),
                            );
                            if forget {
                                let _ = crate::backend::bridge_post("/v1/memory", serde_json::json!({"op":"forget","id": item.id}));
                                let _ = self.store.forget(&item.id);
                                self.refresh_lists();
                            }
                        });
                    });
                }
            });
        });
    }

    fn paint_learn(&mut self, ui: &mut egui::Ui, body: Rect) {
        page(ui, body, |ui| {
            help::header_with_help(ui, "learn", "Обучение", "Сохранённые правила поведения. Отключённый урок больше не применяется.");
            scroll(ui, "learn-scroll", |ui| {
                let lessons = self.lessons.clone();
                if lessons.is_empty() {
                    empty_state(ui, "learn", "Уроков пока нет", "Здесь появятся правила, которым вы научите Элфина в разговоре.");
                }
                for lesson in lessons {
                    ui.push_id(&lesson.id, |ui| {
                        item_card(ui, |ui| {
                            let on = lesson.status != "disabled";
                            let w = if on { button_width(ui, "Отключить") } else { 0.0 };
                            let off = split_row(
                                ui,
                                w,
                                |ui| {
                                    strong(ui, &lesson.condition, 16.0);
                                    if lesson.expected != lesson.condition && !lesson.expected.is_empty() {
                                        label(ui, &lesson.expected, 14.0, MUTED);
                                    }
                                    ui.add_space(2.0);
                                    meta_row(ui, |ui| {
                                        pill(ui, &ru_label(&lesson.status), status_color(&lesson.status));
                                        if !lesson.project.is_empty() {
                                            hint(ui, format!("Проект: {}", ru_label(&lesson.project)));
                                        }
                                    });
                                },
                                |ui| on && danger_button(ui, "Отключить").clicked(),
                            );
                            if off {
                                let _ = crate::backend::bridge_post("/v1/lesson", serde_json::json!({"op":"disable","id": lesson.id}));
                                let _ = self.store.disable_lesson(&lesson.id);
                                self.refresh_lists();
                            }
                        });
                    });
                }
            });
        });
    }

    fn paint_vision(&mut self, ui: &mut egui::Ui, body: Rect) {
        page(ui, body, |ui| {
            page_header(ui, "Экран и браузер", "Снимок делается только по кнопке и обрабатывается локальной моделью.");
            scroll(ui, "vision-scroll", |ui| {
                let loading = self.server_status.detail.is_empty();
                let vision = self.server_status.vision;
                if !vision && !loading && self.server_status.pid.is_some()
                    && widgets::banner_with(
                        ui,
                        WARN,
                        "Модель запущена без зрения",
                        "Чтобы описывать экран, перезапустите модель в профиле «Зрение».",
                        Some("Открыть сервис"),
                    )
                {
                    self.server_choice = "vision".into();
                    self.server_choice_manual = true;
                    self.set_page("service");
                }
                card(ui, |ui| {
                    section(ui, "Разовый анализ экрана", "Клиент снимает экран и передаёт кадр модели.");
                    let running = self.vision_rx.is_some();
                    let allowed = !running && (vision || self.demo);
                    row(ui, |ui| {
                        if button_ex(ui, if running { "Анализ идёт…" } else { "Снять экран и описать" }, ButtonKind::Primary, 0.0, allowed).clicked() {
                            if self.demo {
                                self.vision_text = "Демо: захват экрана не выполнялся.".into();
                            } else if let Some(backend) = &self.backend {
                                self.vision_text = "Смотрю активное окно через ядро.".into();
                                self.private_turn = self.private_mode;
                                backend.look("Посмотри на экран и кратко опиши, что видно.".into());
                                self.page = "chat".into();
                            } else {
                                let (tx, rx) = std::sync::mpsc::channel();
                                self.vision_rx = Some(rx);
                                self.vision_started = Instant::now();
                                self.vision_text = "Снимаю экран и описываю кадр.".into();
                                std::thread::spawn(move || {
                                    let result = match capture_primary_png() {
                                        Ok(bytes) => {
                                            let b64 = base64_encode(&bytes);
                                            let text = ask_vision("Опиши, что видно на экране, по-русски и кратко.", &b64)
                                                .unwrap_or_else(|err| err);
                                            (Some(bytes), text)
                                        }
                                        Err(err) => (None, err),
                                    };
                                    let _ = tx.send(result);
                                });
                            }
                        }
                        if running {
                            ui.add(egui::Spinner::new().size(18.0).color(ACCENT));
                        }
                    });
                    if running {
                        hint(ui, format!("Ожидание ответа: {} с. Обычно это занимает около двух минут.", self.vision_started.elapsed().as_secs()));
                    }
                });
                if self.vision_tex.is_none() {
                    if let Some(png) = &self.vision_png {
                        if let Ok(img) = image::load_from_memory(png) {
                            let rgba = img.to_rgba8();
                            let size = [rgba.width() as usize, rgba.height() as usize];
                            self.vision_tex = Some(ui.ctx().load_texture(
                                "vision-shot",
                                egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()),
                                egui::TextureOptions::LINEAR,
                            ));
                        }
                    }
                }
                if self.vision_tex.is_some() || !self.vision_text.is_empty() {
                    card(ui, |ui| {
                        section(ui, "Результат", "");
                        if let Some(tex) = &self.vision_tex {
                            ui.add(egui::Image::new((tex.id(), tex.size_vec2())).max_height(260.0).corner_radius(8.0));
                        }
                        if !self.vision_text.is_empty() {
                            ui.add(egui::Label::new(RichText::new(crate::i18n::tr(&self.vision_text)).color(TEXT).size(15.0)).wrap());
                        }
                    });
                }
                card(ui, |ui| {
                    meta_row(ui, |ui| {
                        strong(ui, "Профиль модели", widgets::FONT_SECTION);
                        if loading {
                            pill(ui, "Проверка", DIM);
                        } else {
                            pill(ui, if vision { "Зрение включено" } else { "Зрение выключено" }, if vision { OK } else { WARN });
                        }
                    });
                    self.paint_server_summary(ui);
                    if !self.demo && !(self.health.llama && self.health.openjarvis && self.health.bridge) && !(self.without_model() && self.health.bridge) {
                        let idle = !self.startup.launcher.busy() && !self.server_busy && !self.agent_busy;
                        if button_ex(ui, if idle { "Запустить все сервисы" } else { "Запускаю…" }, ButtonKind::Primary, 0.0, idle).clicked() {
                            self.begin_startup();
                            self.set_page("chat");
                        }
                    }
                });
            });
        });
    }

    fn paint_perf(&mut self, ui: &mut egui::Ui, body: Rect) {
        page(ui, body, |ui| {
            page_header(ui, "Система", "Нагрузка на процессор, память и видеокарту в реальном времени.");
            let cards = self.metric_cards();
            let values = [self.display_cpu, self.display_ram, self.display_gpu, self.display_vram];
            let avail_h = ui.available_height();
            scroll(ui, "perf-scroll", |ui| {
                let full = ui.available_width();
                let (width, side) = pc_panel::split(full);
                let cols = if width >= 640.0 || (side.is_some() && width >= 560.0) { 2 } else { 1 };
                let rows = 4 / cols;
                let cw = ((width - GAP_M * (cols - 1) as f32) / cols as f32).floor();
                let ch = if cols == 2 { ((avail_h - GAP_M - 24.0) / 2.0).clamp(220.0, 300.0).floor() } else { 220.0 };
                let grid_h = ch * rows as f32 + GAP_M * (rows - 1) as f32;
                let area = match side {
                    Some(side) => {
                        let origin = ui.cursor().min;
                        let h = self.paint_pc_panel(ui, origin + Vec2::new(width + GAP_M, 0.0), side, grid_h);
                        ui.allocate_exact_size(Vec2::new(full, h), Sense::hover()).0
                    }
                    None => ui.allocate_exact_size(Vec2::new(width, grid_h), Sense::hover()).0,
                };
                let p = ui.painter().clone();
                for (i, metric) in cards.iter().enumerate() {
                    let (cx, cy) = ((i % cols) as f32, (i / cols) as f32);
                    let r = Rect::from_min_size(area.min + Vec2::new(cx * (cw + GAP_M), cy * (ch + GAP_M)), Vec2::new(cw, ch));
                    p.rect(r, widgets::CARD_RADIUS, CARD, Stroke::new(1.0_f32, CARD_BORDER), egui::StrokeKind::Inside);
                    let c = r.shrink(20.0);
                    let missing = metric.1 == "Нет данных";
                    let room = c.width() - 80.0;
                    text_fit(&p, c.left_top() + Vec2::new(0.0, 10.0), Align2::LEFT_CENTER, metric.0, semibold(15.0), MUTED, room);
                    text_fit(&p, c.left_top() + Vec2::new(0.0, 44.0), Align2::LEFT_CENTER, &metric.1, semibold(30.0), if missing { DIM } else { TEXT }, room);
                    text_fit(&p, c.left_top() + Vec2::new(0.0, 74.0), Align2::LEFT_CENTER, &metric.2, FontId::proportional(13.0), DIM, room);

                    let value = if missing { 0.0 } else { (values[i] / 100.0).clamp(0.0, 1.0) };
                    let g = Pos2::new(c.right() - 32.0, c.top() + 40.0);
                    p.circle_stroke(g, 29.0, Stroke::new(5.0_f32, CONTROL_HOVER));
                    if value > 0.005 {
                        let steps = 64;
                        let pts: Vec<Pos2> = (0..=steps)
                            .map(|s| {
                                let a = -std::f32::consts::FRAC_PI_2 + value * std::f32::consts::TAU * s as f32 / steps as f32;
                                g + Vec2::angled(a) * 29.0
                            })
                            .collect();
                        p.add(egui::Shape::line(pts, Stroke::new(5.0_f32, metric.4)));
                    }
                    let icon = ["cpu", "layers", "chart", "grid"][i];
                    paint_icon(&p, Rect::from_center_size(g, Vec2::splat(20.0)), icon, metric.4);

                    let spark = Rect::from_min_max(Pos2::new(c.left(), c.top() + 104.0), c.max);
                    for k in 0..3 {
                        let y = spark.top() + spark.height() * k as f32 / 2.0;
                        p.hline(spark.x_range(), y, Stroke::new(1.0_f32, CARD_BORDER));
                    }
                    paint_sparkline(&p, spark, &metric.3, metric.4, metric.4, metric.5);
                }
                if side.is_none() {
                    let origin = ui.cursor().min;
                    let h = self.paint_pc_panel(ui, origin, full, 0.0);
                    ui.allocate_exact_size(Vec2::new(full, h), Sense::hover());
                }
            });
        });
    }

    fn paint_service(&mut self, ui: &mut egui::Ui, body: Rect) {
        page(ui, body, |ui| {
            page_header(ui, "Сервис", "Состояние серверов, выбор модели и журналы.");
            scroll(ui, "service-scroll", |ui| {
                // Без модели её установка важнее остального.
                let first = self.without_model();
                if first {
                    self.paint_server_card(ui);
                }
                card(ui, |ui| {
                    if section_with(ui, "Связь", "", "Проверить связь") {
                        if let Some(backend) = &self.backend {
                            backend.refresh_health();
                        }
                        self.request_server_status();
                        self.toast("Проверка связи запущена.");
                    }
                    let checking = self.health.bridge_detail == "проверка";
                    let ports = crate::paths::ports();
                    let services = [
                        ("Модель (llama.cpp)", format!("127.0.0.1:{}", ports.llama), self.health.llama),
                        ("Elfin Agent", format!("127.0.0.1:{}", ports.agent), self.health.openjarvis),
                        ("Elfin Core", format!("127.0.0.1:{}", ports.bridge), self.health.bridge),
                    ];
                    let width = ui.available_width();
                    let cols = if width >= 600.0 { 3 } else { 1 };
                    let tw = ((width - GAP_M * (cols - 1) as f32) / cols as f32).floor();
                    let th = 60.0;
                    let rows = 3 / cols;
                    let (area, _) = ui.allocate_exact_size(Vec2::new(width, th * rows as f32 + GAP_M * (rows - 1) as f32), Sense::hover());
                    for (i, (name, addr, up)) in services.iter().enumerate() {
                        let r = Rect::from_min_size(
                            area.min + Vec2::new((i % cols) as f32 * (tw + GAP_M), (i / cols) as f32 * (th + GAP_M)),
                            Vec2::new(tw, th),
                        );
                        let (state, color) = if self.demo {
                            ("Демо-режим", DIM)
                        } else if checking {
                            ("Проверка…", DIM)
                        } else if *up {
                            ("Работает", OK)
                        } else if first && i < 2 {
                            ("Ждёт модель", DIM)
                        } else {
                            ("Нет связи", ERR)
                        };
                        let p = ui.painter();
                        p.rect(r, 8.0, FIELD, Stroke::new(1.0_f32, if color == ERR { mix(CARD, ERR, 0.5) } else { CARD_BORDER }), egui::StrokeKind::Inside);
                        p.circle_filled(Pos2::new(r.left() + 18.0, r.top() + 21.0), 4.5, color);
                        text_fit(p, Pos2::new(r.left() + 32.0, r.top() + 21.0), Align2::LEFT_CENTER, name, semibold(14.0), TEXT, tw - 44.0);
                        let s = text_fit(p, Pos2::new(r.left() + 32.0, r.top() + 41.0), Align2::LEFT_CENTER, state, FontId::proportional(13.0), color, tw - 44.0);
                        text_fit(p, Pos2::new(s.right() + 6.0, r.top() + 41.0), Align2::LEFT_CENTER, &format!("· {addr}"), FontId::proportional(13.0), DIM, r.right() - s.right() - 16.0);
                    }
                    self.paint_server_summary(ui);
                    if !self.demo && !(self.health.llama && self.health.openjarvis && self.health.bridge) && !(self.without_model() && self.health.bridge) {
                        let idle = !self.startup.launcher.busy() && !self.server_busy && !self.agent_busy;
                        if button_ex(ui, if idle { "Запустить все сервисы" } else { "Запускаю…" }, ButtonKind::Primary, 0.0, idle).clicked() {
                            self.begin_startup();
                            self.set_page("chat");
                        }
                    }
                    
                });
                self.paint_updates_card(ui);
                self.paint_bug_report(ui);
                if !first {
                    self.paint_server_card(ui);
                }
                card(ui, |ui| {
                    ui.scope(|ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        widgets::strong(ui, "О программе ELFIN", widgets::FONT_SECTION);
                        widgets::hint(ui, format!("Версия {}", crate::draw::VERSION));
                        widgets::body(ui, "Executive Local Framework for Intelligent Navigation");
                        if !crate::i18n::localized() {
                            widgets::body(ui, "Исполнительная локальная система интеллектуальной навигации");
                        }
                        widgets::hint(ui, "Elfin AI. Автономный интеллект рабочего стола. Локально. Приватно. Умно. Автономно.");
                        widgets::hint(ui, "Copyright 2026 Ilya Ring");
                        widgets::hint(ui, "Лицензия Apache 2.0");
                        widgets::hint(ui, "Сторонние компоненты и модели распространяются на условиях своих лицензий.");
                    });
                    ui.scope(|ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        widgets::kv(ui, "Elfin Core", "Ядро: команды, задачи и расписание");
                        widgets::kv(ui, "Elfin Agent", "Работа с инструментами, окнами и сайтами");
                        widgets::kv(ui, "Elfin Voice", "Распознавание и синтез речи");
                        widgets::kv(ui, "Elfin Vision", "Анализ экрана и изображений");
                        widgets::kv(ui, "Elfin Memory", "Факты, история чатов и выученные способы");
                        widgets::kv(ui, "Elfin Skills", "Навыки помощника");
                        widgets::kv(ui, "Elfin Guard", "Проверка владельца, подтверждения и защита окон");
                        widgets::kv(ui, "Elfin HUD", "Окно, обзор и плавающая сфера");
                    });
                });
                card(ui, |ui| {
                    let root = self.root.display().to_string();
                    let w = buttons_width(ui, &["Данные ELFIN", "Открыть журналы"]);
                    let picked = split_row(
                        ui,
                        w,
                        |ui| section(ui, "Диагностика", &format!("Папка данных: {root}")),
                        |ui| {
                            if ghost_button(ui, "Данные ELFIN").clicked() {
                                Some(self.root.clone())
                            } else if ghost_button(ui, "Открыть журналы").clicked() {
                                Some(self.root.join("logs"))
                            } else {
                                None
                            }
                        },
                    );
                    if let Some(path) = picked {
                        self.report(open_folder(&path));
                    }
                });
            });
        });
    }

    fn paint_server_summary(&self, ui: &mut egui::Ui) {
        let s = &self.server_status;
        if self.without_model() {
            if self.page != "service" {
                banner(ui, ACCENT, no_model::TITLE, "Установить модель можно в разделе «Сервис».");
            }
            return;
        }
        if s.detail.is_empty() {
            row(ui, |ui| {
                ui.add(egui::Spinner::new().size(18.0).color(ACCENT));
                hint(ui, "Читаю состояние сервера…");
            });
            return;
        }
        if s.pid.is_none() {
            if s.detail.contains("не найден") {
                banner(ui, ERR, "Сервер модели не запущен", if self.page == "service" { "Выберите модель и профиль ниже и запустите сервер." } else { "Запустить его можно в разделе «Сервис»." });
            } else {
                hint(ui, widgets::capitalize(&s.detail));
            }
            return;
        }
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            if !s.model_name.is_empty() {
                widgets::kv(ui, "Загружена модель", s.model_name.trim_end_matches(".gguf"));
            }
            let mut params = vec![if s.profile == "custom" { "Свой профиль".to_string() } else { profile_label(&s.profile).to_string() }];
            if s.ctx > 0 {
                params.push(format!("контекст {}", s.ctx));
            }
            if let Some(v) = s.ngl {
                params.push(format!("слоёв на GPU {v}"));
            }
            if let Some(v) = s.n_cpu_moe {
                params.push(format!("MoE на CPU {v}"));
            }
            if let Some(v) = s.threads {
                params.push(format!("потоков {v}"));
            }
            params.push(if s.vision { "зрение включено".into() } else { "зрение выключено".into() });
            widgets::kv(ui, "Параметры", &params.join(" · "));
            if let (Some(pid), "service") = (s.pid, self.page.as_str()) {
                widgets::kv(ui, "Процесс модели", &format!("PID {pid}"));
            }
        });
    }

    fn paint_notify(&mut self, ui: &mut egui::Ui, body: Rect) {
        page(ui, body, |ui| {
            let unread = self.notices.iter().any(|n| !n.read);
            if page_header_with(ui, "События", "Локальные уведомления клиента.", Some(("Прочитать все", ButtonKind::Ghost, unread))) {
                for notice in &mut self.notices {
                    notice.read = true;
                }
            }
            scroll(ui, "notify-scroll", |ui| {
                if self.notices.is_empty() {
                    empty_state(ui, "bell", "Новых уведомлений нет", "Здесь будут появляться события клиента.");
                }
                for notice in &self.notices {
                    item_card(ui, |ui| {
                        meta_row(ui, |ui| {
                            pill(ui, if notice.read { "Прочитано" } else { "Новое" }, if notice.read { DIM } else { ACCENT });
                            widgets::body(ui, &notice.text);
                        });
                    });
                }
            });
        });
    }

    fn speak(&mut self, text: &str) {
        self.say_now(text);
    }

    fn paint_enroll(&mut self, ui: &mut egui::Ui) {
        card(ui, |ui| {
            let badge = self.owner_badge();
            let enrolling = self.enroll_step > 0;
            let registered = self.health.owner_status.trim().to_lowercase() == "ожидание";
            let action = if registered { "Записать заново" } else { "Зарегистрировать голос" };
            let w = if enrolling { 0.0 } else { button_width(ui, action) };
            let about = if self.health.owner_status.trim().to_lowercase() == "голос не записан" {
                "Запись необязательна. Сейчас Элфин отвечает на любой голос, а после записи 8 фраз будет выполнять только ваши команды."
            } else {
                "Элфин узнаёт владельца по голосу. Для записи нужно произнести 8 фраз."
            };
            let start = split_row(
                ui,
                w,
                |ui| {
                    meta_row(ui, |ui| {
                        strong(ui, "Голос владельца", widgets::FONT_SECTION);
                        match &badge {
                            Some((text, color)) => pill(ui, if registered { "Зарегистрирован" } else { text }, *color),
                            None => pill(ui, "Нет данных", DIM),
                        }
                    });
                    hint(ui, about);
                },
                |ui| !enrolling && widgets::button(ui, action, if registered { ButtonKind::Ghost } else { ButtonKind::Primary }).clicked(),
            );
            if start {
                self.start_enroll();
            }
            if !enrolling {
                return;
            }
            widgets::inset(ui, FIELD, mix(CARD, ACCENT, 0.4), |ui| {
                ui.spacing_mut().item_spacing.y = GAP_M;
                let total = ENROLL_PHRASES.len();
                let step = self.enroll_step.clamp(1, total);
                let saving = self.status == "Сохраняю профиль голоса";
                let state = if self.enroll_busy {
                    format!("{}…", self.status)
                } else if self.listen_heard && self.listening {
                    "Записываю…".to_string()
                } else {
                    "Слушаю вас".to_string()
                };
                let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::hover());
                let p = ui.painter();
                p.tr_text(r.left_center(), Align2::LEFT_CENTER, format!("Фраза {step} из {total}"), semibold(14.0), ACCENT_SOFT);
                let s = p.tr_text(r.right_center(), Align2::RIGHT_CENTER, &state, FontId::proportional(14.0), MUTED);
                let dot = Pos2::new(s.left() - 12.0, r.center().y);
                if self.enroll_busy {
                    egui::Spinner::new().size(14.0).color(ACCENT).paint_at(ui, Rect::from_center_size(dot, Vec2::splat(14.0)));
                } else {
                    let pulse = 3.5 + (self.started.elapsed().as_secs_f32() * 4.0).sin().abs() * 1.5;
                    p.circle_filled(dot, pulse, if self.listen_heard && self.listening { ERR } else { OK });
                }
                let (bar, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 6.0), Sense::hover());
                let seg = (bar.width() - 6.0 * (total - 1) as f32) / total as f32;
                for i in 0..total {
                    let seg_r = Rect::from_min_size(Pos2::new(bar.left() + i as f32 * (seg + 6.0), bar.top()), Vec2::new(seg, 6.0));
                    let color = if i + 1 < step || saving { OK } else if i + 1 == step { ACCENT } else { CONTROL_HOVER };
                    ui.painter().rect_filled(seg_r, 3.0, color);
                }
                ui.add_space(4.0);
                ui.vertical_centered(|ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    hint(ui, "Произнесите вслух");
                    strong(ui, crate::i18n::quote(&self.enroll_phrase()), 22.0);
                });
                ui.add_space(4.0);
                let w = button_width(ui, "Отменить регистрацию");
                if split_row(
                    ui,
                    w,
                    |ui| {
                        hint(ui, "Говорите обычным голосом. После паузы фраза запишется сама.");
                    },
                    |ui| ghost_button(ui, "Отменить регистрацию").clicked(),
                ) {
                    self.cancel_enroll();
                }
            });
        });
    }

    fn paint_settings(&mut self, ui: &mut egui::Ui, body: Rect) {
        page(ui, body, |ui| {
            page_header(ui, "Настройки", "Модели, MCP, голос, звук, стиль общения, сеть и поведение окна.");
            scroll(ui, "settings-scroll", |ui| {
                self.paint_language_card(ui);
                self.paint_models_card(ui);
                let ctx = ui.ctx().clone();
                self.mcp.paint(ui, self.demo, &ctx);
                card(ui, |ui| {
                    section(ui, "Общение", "");
                    ui.scope(|ui| {
                        ui.spacing_mut().item_spacing.y = GAP_S;
                        if toggle_row(ui, &mut self.private_mode, "Приватный режим", "Ответы не озвучиваются, новые реплики не сохраняются, облачная модель получает запрос без истории чата") {
                            self.private_turn |= self.private_mode && self.busy;
                            self.chats.private = self.private_mode;
                            if let Some(backend) = &self.backend {
                                backend.set_private(self.private_mode);
                            }
                            self.sync_context(true);
                            self.save_ui_prefs();
                            self.toast(if self.private_mode { "Приватный режим включён" } else { "Приватный режим выключен" });
                        }
                        divider(ui);
                        self.paint_confirm_setting(ui);
                        divider(ui);
                        let mut mic = self.mic_enabled;
                        if toggle_row(ui, &mut mic, "Микрофон", "Кнопка микрофона в чате держит разговор включённым, пока вы её не выключите") {
                            self.set_mic_enabled(mic);
                        }
                        divider(ui);
                        let mut wake = self.wake_enabled;
                        if toggle_row(ui, &mut wake, "Слово «Элфин»", "Фоновое ожидание обращения по имени") {
                            self.wake_enabled = wake;
                            self.save_ui_prefs();
                            if wake {
                                self.ensure_wake_worker();
                                self.ensure_stt_worker();
                                self.begin_listen_turn();
                            }
                        }
                    });
                });

                self.paint_dictation_settings(ui);

                self.paint_enroll(ui);

                card(ui, |ui| {
                    if section_with(ui, "Звук", "По умолчанию используются системные устройства.", "Обновить список") {
                        self.refresh_audio_devices();
                        self.reconcile_audio_devices();
                        self.toast("Список устройств обновлён.");
                    }
                    two_cols(
                        ui,
                        self,
                        |ui, app| {
                            let current = device_choice_label(app.audio_prefs.input.as_deref(), &app.default_input);
                            let mut next = app.audio_prefs.input.clone();
                            setting(ui, "Микрофон", "", |ui| {
                                combo(ui, "audio-input", &current, |ui| {
                                    combo_item(ui, &mut next, None, &system_device_label(&app.default_input));
                                    for name in &app.audio_inputs {
                                        combo_item(ui, &mut next, Some(name.clone()), name);
                                    }
                                });
                            });
                            if next != app.audio_prefs.input {
                                app.apply_input_device(next);
                            }
                        },
                        |ui, app| {
                            let current = device_choice_label(app.audio_prefs.output.as_deref(), &app.default_output);
                            let mut next = app.audio_prefs.output.clone();
                            setting(ui, "Динамики или наушники", "", |ui| {
                                combo(ui, "audio-output", &current, |ui| {
                                    combo_item(ui, &mut next, None, &system_device_label(&app.default_output));
                                    for name in &app.audio_outputs {
                                        combo_item(ui, &mut next, Some(name.clone()), name);
                                    }
                                });
                            });
                            if next != app.audio_prefs.output {
                                app.apply_output_device(next);
                            }
                        },
                    );
                    if self.audio_inputs.is_empty() {
                        banner(ui, WARN, "", "Микрофоны не найдены. Подключите устройство и обновите список.");
                    }
                    if ghost_button(ui, "Проверить вывод").clicked() {
                        self.speak("Проверка вывода звука.");
                        self.toast("Проигрываю проверочную фразу.");
                    }
                });

                card(ui, |ui| {
                    if section_with(ui, "Голос помощника", "Этим голосом Элфин озвучивает ответы. Голоса Silero звучат естественнее.", "Обновить голоса") {
                        self.refresh_tts_voices();
                        self.save_ui_prefs();
                        self.toast("Список голосов обновлён.");
                    }
                    if self.tts_voices.is_empty() {
                        banner(ui, WARN, "", "Установленные голоса синтеза не найдены. Будет использован системный голос.");
                    }
                    two_cols(
                        ui,
                        self,
                        |ui, app| {
                            let current = if app.tts_voice.is_empty() { "Системный голос".to_string() } else { pretty_voice(&app.tts_voice) };
                            let mut next = app.tts_voice.clone();
                            setting(ui, "Голос", "", |ui| {
                                combo(ui, "tts-voice", &current, |ui| {
                                    for name in &app.tts_voices {
                                        combo_item(ui, &mut next, name.clone(), &pretty_voice(name));
                                    }
                                });
                            });
                            if next != app.tts_voice {
                                app.tts_voice = next;
                                app.save_ui_prefs();
                                app.toast(format!("Голос: {}", pretty_voice(&app.tts_voice)));
                            }
                        },
                        |ui, app| {
                            setting(ui, "Темп речи", "", |ui| {
                                row(ui, |ui| {
                                    let w = ui.available_width() - 120.0 - GAP_S;
                                    let mut rate = app.tts_rate;
                                    if widgets::slider(ui, &mut rate, -5, 5, w, true) {
                                        app.tts_rate = rate;
                                        app.save_ui_prefs();
                                    }
                                    let text = match app.tts_rate {
                                        0 => "Обычный".to_string(),
                                        r if r > 0 => format!("Быстрее +{r}"),
                                        r => format!("Медленнее {r}"),
                                    };
                                    let (r, _) = ui.allocate_exact_size(Vec2::new(120.0, CONTROL_H), Sense::hover());
                                    ui.painter().tr_text(r.right_center(), Align2::RIGHT_CENTER, text, FontId::proportional(14.0), ACCENT_SOFT);
                                });
                            });
                        },
                    );
                    if ghost_button(ui, "Проверить голос").clicked() {
                        let pack = crate::i18n::active();
                        self.speak(pack.text("voice", "sample").unwrap_or("Привет. Так звучит выбранный голос."));
                        self.toast("Проигрываю выбранный голос.");
                    }
                });

                card(ui, |ui| {
                    section(ui, "Стиль общения", "Меняет тон следующих ответов. Приветствие остаётся коротким.");
                    ui.spacing_mut().item_spacing.y = GAP_L;
                    let mut changed: Option<String> = None;
                    let groups: [(&str, &str, &str, &mut String, &[(&str, &str)]); 4] = [
                        ("Манера", "", "Стиль", &mut self.talk_preset, &[("jarvis", "Элфин"), ("brief", "Кратко"), ("detailed", "Подробно"), ("formal", "Деловой"), ("friendly", "Дружеский")]),
                        ("Обращение", "Как Элфин обращается к вам.", "Обращение", &mut self.talk_address, &[("ty", "На ты"), ("vy", "На вы")]),
                        ("Эмоциональность", "Насколько выразительно звучат ответы.", "Эмоции", &mut self.talk_emotion, &[("calm", "Сдержанно"), ("normal", "Обычно"), ("lively", "Живо"), ("vivid", "Ярко")]),
                        ("Нецензурная лексика", "Работает, только если выбранная модель это допускает.", "Нецензурная лексика", &mut self.talk_profanity, &[("off", "Нельзя"), ("rare", "Редко"), ("sometimes", "Иногда"), ("often", "Часто")]),
                    ];
                    for (title, about, prefix, value, options) in groups {
                        if let Some((id, name)) = widgets::choice_setting(ui, title, about, value, options) {
                            *value = id.into();
                            changed = Some(format!("{}: {}", crate::i18n::tr(prefix), crate::i18n::tr(name).to_lowercase()));
                        }
                    }
                    if let Some(text) = changed {
                        self.save_ui_prefs();
                        self.push_talk_style();
                        self.toast(text);
                    }
                });

                card(ui, |ui| {
                    section(ui, "Сеть", "");
                    let about = match self.web_mode.as_str() {
                        "offline" => "Чат работает только локально, без выхода в интернет.",
                        "auto" => "Элфин сам добавляет источники из интернета, когда это нужно.",
                        _ => "Поиск в интернете выполняется, только когда вы об этом просите.",
                    };
                    if let Some((id, _)) = widgets::choice_setting(ui, "Доступ в интернет", about, &self.web_mode, &[("offline", "Без сети"), ("on_request", "По запросу"), ("auto", "Автопоиск")]) {
                        self.web_mode = id.into();
                        if let Some(backend) = &self.backend {
                            backend.set_web_mode(self.web_mode.clone());
                        }
                        self.save_ui_prefs();
                        self.toast(format!("Веб: {}", web_label(&self.web_mode)));
                    }
                });

                card(ui, |ui| {
                    section(ui, "Окно", "");
                    ui.spacing_mut().item_spacing.y = GAP_L;
                    let current = if self.close_to_tray { "tray" } else { "exit" };
                    if let Some((id, _)) = widgets::choice_setting(ui, "При закрытии окна", "Что происходит при нажатии на крестик.", current, &[("tray", "Сворачивать в трей"), ("exit", "Завершать программу")]) {
                        self.close_to_tray = id == "tray";
                        self.save_ui_prefs();
                        self.toast(if self.close_to_tray { "Закрытие сворачивает окно в трей" } else { "Закрытие завершает программу" });
                    }
                    if toggle_row(ui, &mut self.startup.stop_on_exit, "Останавливать серверы при выходе", "Полное завершение программы выгружает модель и освобождает память") {
                        self.save_ui_prefs();
                    }
                    setting(ui, "Перейти в режим", "", |ui| {
                        wrap_row(ui, |ui| {
                            if ghost_button(ui, "Окно чата").clicked() {
                                self.mode = Mode::Window;
                                self.page = "chat".into();
                            }
                            if ghost_button(ui, "Командный центр").clicked() {
                                self.page = "overview".into();
                                self.mode = Mode::Command;
                            }
                            if ghost_button(ui, "Плавающая сфера").clicked() {
                                self.mode = Mode::Compact;
                            }
                            if ghost_button(ui, "Меню трея").clicked() {
                                self.enter_tray_menu(None);
                            }
                        });
                    });
                    setting(ui, "Горячие клавиши", "", |ui| {
                        meta_row(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = GAP_S;
                            widgets::keycap(ui, "F11", "полный экран");
                            widgets::keycap(ui, "Ctrl+K", "переход к разделу");
                            widgets::keycap(ui, "Ctrl+Shift+Space", "сфера");
                            widgets::keycap(ui, "Esc", "назад");
                        });
                    });
                });
            });
        });
    }

    fn paint_server_card(&mut self, ui: &mut egui::Ui) {
        card(ui, |ui| {
            let about = if self.without_model() { "Выберите языковую модель для работы на этом компьютере." } else { "Изменения применяются после перезапуска сервера модели." };
            if section_with(ui, "Модель и профиль", about, "Модели") {
                let folder = self.root.join("models");
                if !self.demo {
                    let _ = std::fs::create_dir_all(&folder);
                }
                self.report(open_folder(&folder));
            }
            let gb = |bytes: u64| crate::i18n::decimal(format!("{:.1} ГБ", bytes as f64 / 1024.0 / 1024.0 / 1024.0));
            if self.paint_model_download(ui) {
                return;
            }
            if self.chat_models.is_empty() {
                if self.demo {
                    banner(ui, WARN, "Модели не найдены", "Положите языковые GGUF-файлы в папку models.");
                }
                self.paint_local_pick(ui);
                if !self.demo {
                    return;
                }
            } else {
                let selected = self
                    .chat_models
                    .iter()
                    .find(|item| item.rel.eq_ignore_ascii_case(&self.model_choice))
                    .map(|item| format!("{} · {}", item.label, gb(item.bytes)))
                    .unwrap_or_else(|| "Выберите модель".into());
                let about = if self.chat_models.len() > 1 {
                    format!("Доступно моделей: {}", self.chat_models.len())
                } else {
                    "Доступна одна языковая модель.".to_string()
                };
                let mut next_model = self.model_choice.clone();
                setting(ui, "Файл модели", &about, |ui| {
                    combo(ui, "chat-model", &selected, |ui| {
                        for item in &self.chat_models {
                            let mut text = format!("{} · {}", item.label, gb(item.bytes));
                            if item.external {
                                let dir = Path::new(&item.rel).parent().map(|d| d.display().to_string()).unwrap_or_default();
                                text = format!("{} · {}", crate::i18n::tr(&text), dir);
                                crate::i18n::raw(|| combo_item(ui, &mut next_model, item.rel.clone(), &text));
                            } else {
                                combo_item(ui, &mut next_model, item.rel.clone(), &text);
                            }
                        }
                    });
                });
                if next_model != self.model_choice {
                    self.model_choice = next_model;
                    self.model_choice_manual = true;
                    if let Err(err) = save_selected_model(&self.root, &self.model_choice) {
                        self.toast(err);
                    } else if self.without_model() {
                        self.toast("Модель выбрана. Её можно запускать.");
                    } else {
                        self.toast("Модель выбрана. Перезапуск применит этот файл.");
                    }
                }
                self.paint_local_pick(ui);
                if let Some(loaded) = self.rel_from_loaded_model(&self.server_status.model_path) {
                    if !loaded.eq_ignore_ascii_case(&self.model_choice) {
                        banner(ui, WARN, "", &format!("Сейчас загружена «{}». Перезапуск применит выбранный файл.", self.server_status.model_name.trim_end_matches(".gguf")));
                    }
                }
            }
            ui.add_space(4.0);
            setting(ui, "Профиль запуска", "", |ui| {
                if let Some((id, _)) = choice(ui, &self.server_choice, &[("voice", "Голос"), ("code", "Код"), ("vision", "Зрение"), ("fit", "Автоподбор")]) {
                    self.server_choice = id.into();
                    self.server_choice_manual = true;
                    if !self.demo {
                        if let Err(err) = crate::launcher::save_profile(&self.root, id) {
                            self.toast(format!("Профиль не сохранён: {err}"));
                        }
                    }
                }
                hint(ui, profile_spec(&self.server_choice));
            });
            if !self.server_status.profile.is_empty() && self.server_status.profile != self.server_choice && (self.server_status.profile != "custom" || self.server_choice_manual) {
                banner(ui, WARN, "", &format!("Сейчас запущен профиль «{}». Перезапуск применит выбранный.", profile_label(&self.server_status.profile)));
            }
            self.paint_local_details(ui);
            divider(ui);
            let idle = !self.server_busy && !self.agent_busy && !self.starting_up();
            let stopped = self.server_status.detail.contains("не найден");
            wrap_row(ui, |ui| {
                let model_text = if self.server_busy { "Перезапуск…" } else if stopped { "Запустить модель" } else { "Перезапустить модель" };
                if button_ex(ui, model_text, ButtonKind::Primary, 0.0, idle).clicked() {
                    self.start_server_restart();
                }
                if !self.without_model() && button_ex(ui, if self.agent_busy { "Перезапуск…" } else { "Перезапустить Elfin Agent" }, ButtonKind::Ghost, 0.0, idle).clicked() {
                    self.start_agent_restart();
                }
                if !idle {
                    ui.add(egui::Spinner::new().size(18.0).color(ACCENT));
                    hint(ui, "Это может занять несколько минут");
                }
            });
        });
    }

    fn report(&mut self, result: Result<String, String>) {
        match result {
            Ok(text) => self.toast(text),
            Err(err) => self.toast(err),
        }
    }

    fn paint_orb(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let painter = ui.painter().clone();
        let globe_d = if self.visual == "orb" { 180.0 } else { 112.0 };
        let globe_box = globe_d / (2.0 * 0.32);
        let globe_c = Pos2::new(rect.center().x, rect.top() + 123.0);
        let globe = Rect::from_center_size(globe_c, Vec2::splat(globe_box));
        let voice = self.input_level.max(self.output_level);
        let globe_radius = globe_box * 0.32;
        painter.circle_filled(
            globe_c,
            globe_radius * 1.01,
            Color32::from_rgb(0x03, 0x14, 0x22),
        );
        paint_globe(
            &painter,
            globe,
            &self.points_mini,
            &GlobeView {
                yaw: 0.0,
                tilt: 0.18,
                radius_factor: 0.32,
                glow: 1.0,
                level: voice,
                show_bars: false,
                mini: true,
                facing_americas: true,
                busy: self.command_working(),
                ring_phase: self.ring_phase,
                ticks: true,
            },
            self.started.elapsed().as_secs_f32(),
        );

        let badge_n = self.tasks.iter().filter(|task| !task_closed(&task.status)).count();
        if badge_n > 0 {
            let k = globe_radius / 90.0;
            let badge = Pos2::new(globe_c.x + 75.0 * k, globe_c.y - 85.0 * k);
            let r = if k < 1.0 { 11.0 } else { 13.0 };
            painter.circle_filled(badge, r, Color32::from_rgb(0x07, 0x2A, 0x3C));
            painter.circle_stroke(badge, r, Stroke::new(1.4_f32, ACCENT));
            painter.tr_text(badge, Align2::CENTER_CENTER, badge_n.min(9).to_string(), semibold(13.0), TEXT);
        }

        let mut hit = globe;
        if self.orb_expanded {
            let panel = Rect::from_min_size(
                Pos2::new(rect.left() + 1.0, rect.top() + 253.0),
                Vec2::new(rect.width() - 2.0, 196.0),
            );
            hit = hit.union(panel);
            // Непрозрачная заливка: полупрозрачная смешивается с цветовым ключом сферы.
            painter.rect(panel, 24.0, SURFACE2, Stroke::new(1.2_f32, Color32::from_rgb(0x3A, 0x7A, 0x96)), egui::StrokeKind::Inside);
            let pad = 24.0;
            let head = panel.top() + 28.0;
            paint_mark(&painter, Pos2::new(panel.left() + pad + 12.0, head), 28.0);
            let mut letter_x = panel.left() + pad + 36.0;
            for ch in ["E", "L", "F", "I", "N"] {
                painter.tr_text(Pos2::new(letter_x, head), Align2::LEFT_CENTER, ch, FontId::proportional(17.0), TEXT);
                letter_x += 22.0;
            }
            let sep = letter_x + 6.0;
            painter.vline(sep, (head - 11.0)..=(head + 11.0), Stroke::new(1.0_f32, BORDER));
            let dot = if self.command_working() {
                ACCENT
            } else if self.status.contains("Ошибка") || self.status == "Нет связи" {
                ERR
            } else if self.status == "Нет моста ядра" {
                WARN
            } else {
                OK
            };
            painter.circle_filled(Pos2::new(sep + 20.0, head), 4.5, dot);
            let status = if self.status.is_empty() { "Готов" } else { self.status.as_str() };
            text_fit(&painter, Pos2::new(sep + 32.0, head), Align2::LEFT_CENTER, status, FontId::proportional(15.0), TEXT, panel.right() - pad - sep - 32.0);
            painter.hline((panel.left() + pad)..=(panel.right() - pad), panel.top() + 52.0, Stroke::new(1.0_f32, mix(SURFACE2, BORDER, 0.8)));
            let (phrase, phrase_color) = if self.last_phrase.is_empty() {
                ("Сфера Элфина", MUTED)
            } else {
                (self.last_phrase.as_str(), TEXT)
            };
            let room = panel.width() - pad * 2.0;
            let keep = !self.demo && !self.last_phrase.is_empty();
            let big = crate::i18n::user_data(keep, || widgets::text_galley(&painter, phrase, FontId::proportional(22.0), phrase_color, room, 2));
            let galley = if big.rows.len() > 1 {
                crate::i18n::user_data(keep, || widgets::text_galley(&painter, phrase, FontId::proportional(17.0), phrase_color, room, 2))
            } else {
                big
            };
            painter.galley(Pos2::new(panel.left() + pad, (panel.top() + 86.0 - galley.size().y * 0.5).round()), galley, phrase_color);
            let panel_drag = ui.interact(panel, ui.id().with("orb-panel-drag"), Sense::drag());
            if panel_drag.drag_started() {
                self.orb_drag = begin_orb_drag();
            }

            let row_y = panel.bottom() - 44.0;
            let slot = |i: f32| Rect::from_center_size(Pos2::new(panel.left() + pad + 24.0 + i * 60.0, row_y), Vec2::splat(48.0));
            let open = Rect::from_min_max(Pos2::new(panel.right() - pad - 152.0, row_y - 20.0), Pos2::new(panel.right() - pad, row_y + 20.0));
            let fixture_hover = self.visual == "orb";
            for (id, button, icon, primary) in [
                (
                    "orb-mic",
                    slot(0.0),
                    if self.mic_enabled || self.voice_live || fixture_hover { "mic" } else { "mic_off" },
                    self.voice_live || fixture_hover,
                ),
                ("orb-wave", slot(1.0), "wave", self.listening),
                ("orb-stop", slot(2.0), "stop", false),
            ] {
                let hover = ui.interact(button, ui.id().with(id), Sense::click());
                let (fill, border, glyph) = if primary {
                    (if hover.hovered() { ACCENT_SOFT } else { ACCENT }, ACCENT_SOFT, ON_ACCENT)
                } else if hover.hovered() && icon == "stop" {
                    (mix(SURFACE2, ERR, 0.2), ERR, ERR)
                } else if hover.hovered() {
                    (CHOICE, BORDER_ACTIVE, ACCENT_SOFT)
                } else {
                    (Color32::from_rgb(0x0A, 0x22, 0x34), BORDER, TEXT)
                };
                painter.circle(button.center(), 24.0, fill, Stroke::new(1.2_f32, border));
                if icon == "wave" {
                    paint_orb_wave(&painter, button.center(), glyph);
                } else if icon == "stop" {
                    painter.rect_filled(Rect::from_center_size(button.center(), Vec2::splat(12.0)), 2.0, glyph);
                } else {
                    paint_icon(&painter, button.shrink(13.0), icon, glyph);
                }
                if hover.clicked() {
                    match id {
                        "orb-stop" => self.stop_all(),
                        _ => self.toggle_listen(),
                    }
                }
            }
            let open_hit = ui.interact(open, ui.id().with("orb-open-chat"), Sense::click());
            painter.rect(
                open,
                20.0,
                if open_hit.hovered() { CHOICE } else { Color32::from_rgb(0x0A, 0x22, 0x34) },
                Stroke::new(1.2_f32, BORDER_ACTIVE),
                egui::StrokeKind::Inside,
            );
            painter.tr_text(open.center(), Align2::CENTER_CENTER, "Открыть чат  →", FontId::proportional(14.0), TEXT);
            if open_hit.clicked() {
                self.mode = Mode::Window;
                self.page = "chat".into();
            }
        }
        if !self.confirm_id.is_empty() || self.palette_open || self.close_dialog || self.restart_dialog || self.run_confirm.is_some() {
            hit = rect;
        }

        let globe_hit = ui.interact(globe, ui.id().with("orb-globe"), Sense::click_and_drag());
        if globe_hit.drag_started() {
            self.orb_drag = begin_orb_drag();
        }
        if self.orb_drag.is_some() {
            if ui.input(|i| i.pointer.primary_down()) {
                if let Some(grab) = self.orb_drag {
                    step_orb_drag(grab);
                }
            } else {
                self.orb_drag = None;
            }
        }
        if globe_hit.double_clicked() {
            self.mode = Mode::Window;
            self.page = "chat".into();
        } else if globe_hit.clicked() && self.orb_drag.is_none() {
            self.orb_expanded = !self.orb_expanded;
        }
        let secondary = ui.input(|i| i.pointer.button_clicked(egui::PointerButton::Secondary));
        let pointer = ui.input(|i| i.pointer.interact_pos());
        if secondary && pointer.map(|pos| hit.contains(pos)).unwrap_or(false) {
            self.enter_tray_menu(cursor_anchor());
        }

        let over = self.orb_drag.is_some() || compact_pointer_over(ui.ctx(), hit);
        ui.ctx()
            .send_viewport_cmd(ViewportCommand::MousePassthrough(!over));
    }

    fn paint_tray(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let painter = ui.painter().clone();
        painter.rect(rect, 0.0, TRAY, Stroke::new(1.0_f32, BORDER), egui::StrokeKind::Inside);
        let head = rect.top() + TRAY_ITEMS_TOP * 0.5 - 2.0;
        paint_mark(&painter, Pos2::new(rect.left() + 36.0 * TRAY_SCALE, head), 32.0 * TRAY_SCALE);
        let tx = rect.left() + TRAY_PAD + 40.0;
        paint_wordmark(&painter, Pos2::new(tx, head - 9.0), semibold(18.0 * TRAY_SCALE), TEXT, false);
        let active = self.tasks.iter().filter(|task| !task_closed(&task.status)).count();
        text_fit(
            &painter,
            Pos2::new(tx, head + 10.0),
            Align2::LEFT_CENTER,
            &format!("{} · задач {active}", self.status),
            FontId::proportional(13.0 * TRAY_SCALE),
            MUTED,
            rect.right() - TRAY_PAD - tx,
        );
        painter.hline((rect.left() + TRAY_PAD)..=(rect.right() - TRAY_PAD), rect.top() + TRAY_ITEMS_TOP - 5.0, Stroke::new(1.0_f32, CARD_BORDER));
        let mic_on = self.voice_live || self.mic_enabled;
        let items = [
            ("chat", "Открыть чат", "chat"),
            ("command", "Командный центр", "home"),
            ("orb", "Плавающая сфера", "globe"),
            ("tasks", "Задачи", "tasks"),
            ("schedule", "Расписание", "calendar"),
            ("notify", "Уведомления", "bell"),
            ("mic", if mic_on { "Отключить микрофон" } else { "Включить микрофон" }, if mic_on { "mic_off" } else { "mic" }),
            ("stop", "Остановить всё", "stop"),
            ("settings", "Настройки", "gear"),
            ("exit", "Выход", "power"),
        ];
        for (i, (id, title, icon)) in items.iter().enumerate() {
            let row = Rect::from_min_size(
                Pos2::new(rect.left() + TRAY_PAD, rect.top() + TRAY_ITEMS_TOP + i as f32 * TRAY_ROW_STEP),
                Vec2::new(rect.width() - TRAY_PAD * 2.0, TRAY_ROW_H),
            );
            let hit = ui.interact(row, ui.id().with(("tray", *id)), Sense::click());
            let exit = *id == "exit";
            if exit {
                painter.hline(row.x_range(), row.top() - (TRAY_ROW_STEP - TRAY_ROW_H) * 0.5, Stroke::new(1.0_f32, CARD_BORDER));
            }
            if hit.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                painter.rect_filled(row, 6.0, if exit { mix(TRAY, ERR, 0.16) } else { TRAY_HOVER });
            }
            let color = if exit { ERR } else { TEXT };
            let glyph = if exit { ERR } else if hit.hovered() { TEXT } else { MUTED };
            paint_icon(&painter, Rect::from_center_size(Pos2::new(row.left() + 19.0, row.center().y), Vec2::splat(15.0)), icon, glyph);
            painter.tr_text(Pos2::new(row.left() + 40.0, row.center().y), Align2::LEFT_CENTER, *title, FontId::proportional(16.0 * TRAY_SCALE), color);
            if hit.clicked() {
                match *id {
                    "chat" => self.open_chat_from_tray(),
                    "command" => {
                        self.client_hidden = false;
                        self.tray_menu = false;
                        self.mode = Mode::Command;
                        self.page = "overview".into();
                        self.applied_mode = None;
                    }
                    "orb" => {
                        self.client_hidden = false;
                        self.tray_menu = false;
                        self.mode = Mode::Compact;
                        self.applied_mode = None;
                    }
                    "tasks" | "schedule" | "notify" | "settings" => {
                        self.client_hidden = false;
                        self.tray_menu = false;
                        self.mode = Mode::Window;
                        self.page = (*id).into();
                        self.restore_client_pos = self.tray_return_pos.is_some();
                        self.applied_mode = None;
                    }
                    "mic" => {
                        self.set_mic_enabled(!self.mic_enabled);
                    }
                    "stop" => self.stop_all(),
                    "exit" => {
                        if self.close_to_tray {
                            self.open_chat_from_tray();
                            self.close_dialog = true;
                        } else {
                            ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn paint_overlays(&mut self, ui: &mut egui::Ui, rect: Rect) {
        if self.watch_active && self.mode != Mode::Tray {
            self.paint_hud(ui, rect);
        }
        if self.palette_open {
            self.paint_palette(ui, rect);
        }
        if self.close_dialog {
            self.paint_close(ui, rect);
        }
        if self.restart_dialog {
            self.paint_restart(ui, rect);
        }
        if let Some(path) = crate::markdown::take_clicked_file(ui.ctx()) {
            self.open_found(&path);
        }
        self.paint_run_confirm(ui, rect);
        if self.chat_delete.is_some() && self.mode == Mode::Window {
            self.paint_chat_delete(ui, rect);
        }
        if self.mode == Mode::Window {
            self.paint_model_dialogs(ui, rect);
            self.paint_update_dialog(ui, rect);
        }
        if !self.confirm_id.is_empty() {
            self.paint_confirm(ui, rect);
        }
        self.paint_stopping(ui, rect);
        if !self.toast.is_empty() && Instant::now() < self.toast_until {
            let (top, centered) = match self.mode {
                Mode::Compact => (8.0, true),
                Mode::Tray => (8.0, true),
                _ if self.command_scene() => (76.0, false),
                _ if self.page == "chat" => (HEADER_H + 112.0 + GAP_M, false),
                _ => (HEADER_H + GAP_M, false),
            };
            let mut area = rect;
            if self.chats_open && self.mode == Mode::Window && self.page == "chat" {
                area.max.x -= self.chats_w;
            }
            widgets::toast(ui, area, &self.toast, top, centered);
        }
    }

    fn paint_palette(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let mut go = false;
        let out = widgets::dialog(ui, rect, "palette", 520.0, "Переход к разделу", &[], |ui| {
            let response = field_ex(ui, "palette-field", &mut self.palette, "Например: задачи, память, модель", 0.0, Some("search"));
            if !response.has_focus() {
                response.request_focus();
            }
            let q = self.palette.trim().to_lowercase();
            if !q.is_empty() {
                match palette_target(&q) {
                    Some((_, title)) => label(ui, format!("Откроется раздел «{title}»"), 14.0, ACCENT_SOFT),
                    None => label(ui, "Раздел не найден. Enter откроет чат.", 14.0, WARN),
                };
            }
            meta_row(ui, |ui| {
                widgets::keycap(ui, "Enter", "открыть");
                widgets::keycap(ui, "Esc", "закрыть");
            });
            go = ui.input(|i| i.key_pressed(Key::Enter));
        });
        if go {
            let q = self.palette.trim().to_lowercase();
            let page = palette_target(&q).map(|(id, _)| id).unwrap_or("chat");
            if self.mode == Mode::Compact || self.mode == Mode::Tray {
                self.open_chat_from_tray();
            }
            self.set_page(page);
            self.palette_open = false;
            self.palette.clear();
        } else if out.outside {
            self.palette_open = false;
        }
    }

    fn paint_restart(&mut self, ui: &mut egui::Ui, rect: Rect) {
        self.sync_local_model();
        let model = self.selected_model_label();
        let profile = self.server_choice.clone();
        let notes = self.local_restart_notes();
        let fit = self.local_fit();
        let tight = fit.as_ref().filter(|f| !f.ok());
        let smaller = tight.and_then(|f| f.smaller).map(|(c, _)| c);
        let lower = smaller.map(|c| crate::i18n::fmt("Запустить с {0}", &[&c.to_string()])).unwrap_or_default();
        let actions: Vec<(&str, ButtonKind)> = if smaller.is_some() {
            vec![(lower.as_str(), ButtonKind::Primary), ("Всё равно запустить", ButtonKind::Ghost), ("Отмена", ButtonKind::Ghost)]
        } else if tight.is_some() {
            vec![("Всё равно запустить", ButtonKind::Primary), ("Отмена", ButtonKind::Ghost)]
        } else {
            vec![("Перезапустить", ButtonKind::Primary), ("Отмена", ButtonKind::Ghost)]
        };
        let out = widgets::dialog(
            ui,
            rect,
            "restart",
            if smaller.is_some() { 640.0 } else { 520.0 },
            "Перезапустить модель?",
            &actions,
            |ui| {
                label(ui, "Модель и Elfin Agent будут остановлены и запущены заново. Это может занять несколько минут, окно клиента останется открытым.", 15.0, BODY);
                widgets::inset(ui, FIELD, CARD_BORDER, |ui| {
                    widgets::kv(ui, "Модель", &model);
                    widgets::kv(ui, "Профиль", profile_label(&profile));
                    let spec = profile_spec(&profile);
                    match (&fit, spec.split_once(" · ")) {
                        (Some(fit), Some((head, _))) if head.starts_with("Контекст ") => {
                            let shown = crate::i18n::tr(spec).replacen(head.trim_start_matches("Контекст "), &fit.ctx.to_string(), 1);
                            widgets::kv(ui, "Параметры", &shown);
                        }
                        (Some(fit), _) => {
                            widgets::kv(ui, "Параметры", spec);
                            widgets::kv(ui, "Контекст", &fit.ctx.to_string());
                        }
                        _ => widgets::kv(ui, "Параметры", spec),
                    }
                });
                for (color, title, text) in &notes {
                    banner(ui, *color, title, text);
                }
            },
        );
        match (out.action, smaller) {
            (Some(0), Some(ctx)) => {
                self.set_local_ctx(ctx);
                self.confirm_server_restart();
            }
            (Some(0), None) | (Some(1), Some(_)) => self.confirm_server_restart(),
            (Some(_), _) => self.restart_dialog = false,
            (None, _) => {}
        }
    }

    fn paint_close(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let out = widgets::dialog(
            ui,
            rect,
            "close",
            520.0,
            "Закрыть окно?",
            &[("Свернуть в трей", ButtonKind::Primary), ("Завершить", ButtonKind::Danger), ("Отмена", ButtonKind::Ghost)],
            |ui| {
                label(ui, "В трее Элфин продолжит работать в фоне. Завершение полностью закроет приложение.", 15.0, BODY);
                if toggle_row(ui, &mut self.startup.stop_on_exit, "Остановить серверы при завершении", "Модель выгрузится и освободит память") {
                    self.save_ui_prefs();
                }
            },
        );
        match out.action {
            Some(0) => {
                self.close_dialog = false;
                self.hide_client_to_tray();
            }
            Some(1) => self.quit_app(),
            Some(_) => self.close_dialog = false,
            None => {}
        }
    }

    fn paint_confirm(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let title = if self.confirm_title.trim().is_empty() { "Подтверждение".to_string() } else { self.confirm_title.clone() };
        let text = self.confirm_body.trim().to_string();
        let out = widgets::dialog(
            ui,
            rect,
            "confirm",
            520.0,
            &title,
            &[("Подтвердить", ButtonKind::Primary), ("Отмена", ButtonKind::Ghost)],
            |ui| {
                if text.is_empty() {
                    label(ui, "Элфин ждёт вашего подтверждения.", 15.0, BODY);
                } else if let Some((lead, rest)) = text.split_once("\n\n") {
                    label(ui, lead.trim(), 15.0, BODY);
                    widgets::inset(ui, FIELD, CARD_BORDER, |ui| {
                        ui.add(egui::Label::new(RichText::new(rest.trim()).size(14.0).color(BODY)).wrap());
                    });
                } else {
                    ui.add(egui::Label::new(RichText::new(crate::i18n::tr(&text)).size(15.0).color(BODY)).wrap());
                }
            },
        );
        if let Some(action) = out.action {
            if let Some(backend) = &self.backend {
                backend.confirm(self.confirm_id.clone(), action == 0);
            }
            self.confirm_id.clear();
        }
    }

    fn paint_hud(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let mut size = Vec2::new(380.0_f32.min(rect.width() - 16.0), 36.0);
        let hud = if self.mode == Mode::Compact {
            Rect::from_min_size(Pos2::new(rect.center().x - size.x * 0.5, rect.top() + 4.0), size)
        } else if self.command_scene() {
            let o = overview::Overview::new(rect);
            size.x = size.x.min(o.center.width() - 32.0);
            Rect::from_min_size(Pos2::new(o.center.center().x - size.x * 0.5, o.center.top()), size)
        } else {
            let reserve = if self.page == "chat" { chat_panel::CHATS_BTN_W + GAP_M } else { 0.0 };
            let side = if self.nav_collapsed { SIDE_W_MIN } else { SIDE_W };
            size.x = size.x.min((rect.width() - side - 138.0 - reserve - 200.0).max(200.0));
            Rect::from_min_size(Pos2::new(rect.right() - 138.0 - reserve - GAP_L - size.x, rect.top() + (HEADER_H - size.y) * 0.5), size)
        };
        let p = ui.painter().clone();
        p.rect(hud, 8.0, mix(CARD, ACCENT, 0.08), Stroke::new(1.0_f32, mix(CARD, ACCENT, 0.5)), egui::StrokeKind::Inside);
        paint_icon(&p, Rect::from_center_size(Pos2::new(hud.left() + 20.0, hud.center().y), Vec2::splat(16.0)), "vision", ACCENT);
        let stop = Rect::from_min_size(Pos2::new(hud.right() - 70.0, hud.top() + 5.0), Vec2::new(64.0, 26.0));
        let title = crate::i18n::fmt("Смотрю: {0}", &[&if self.watch_title.is_empty() { crate::i18n::tr("экран") } else { self.watch_title.clone() }]);
        text_fit(&p, Pos2::new(hud.left() + 38.0, hud.center().y), Align2::LEFT_CENTER, &title, FontId::proportional(14.0), TEXT, stop.left() - hud.left() - 48.0);
        let hit = ui.interact(stop, ui.id().with("hud-stop"), Sense::click());
        widgets::paint_button(ui, stop, &hit, "Стоп", ButtonKind::Danger, true);
        if hit.clicked() {
            self.submit_text(crate::i18n::tr("перестань смотреть"));
        }
    }
}

fn palette_target(q: &str) -> Option<(&'static str, &'static str)> {
    const TARGETS: [(&str, &str, &str); 14] = [
        ("задач", "tasks", "Задачи"),
        ("расписан", "schedule", "Расписание"),
        ("памят", "memory", "Память"),
        ("навык", "skills", "Навыки"),
        ("обучен", "learn", "Обучение"),
        ("обзор", "overview", "Обзор"),
        ("сервис", "service", "Сервис"),
        ("сервер", "service", "Сервис"),
        ("модел", "service", "Сервис"),
        ("экран", "vision", "Экран"),
        ("систем", "perf", "Система"),
        ("событ", "notify", "События"),
        ("настрой", "settings", "Настройки"),
        ("чат", "chat", "Чат"),
    ];
    if crate::i18n::localized() {
        let pack = crate::i18n::active();
        let n = q.chars().count();
        let extra = pack.get("locale", "palette");
        let keys = |id: &str, title: &str| -> Vec<String> {
            let mut keys = vec![pack.tr(title).to_lowercase()];
            if let Some(list) = extra[id].as_array() {
                keys.extend(list.iter().filter_map(|v| v.as_str()).filter(|v| !v.is_empty()).map(str::to_lowercase));
            }
            keys
        };
        let hit = TARGETS.iter().find(|(_, id, title)| keys(id, title).iter().any(|k| q.contains(k.as_str())))
            .or_else(|| TARGETS.iter().find(|(_, id, title)| n >= 2 && keys(id, title).iter().any(|k| k.starts_with(q))));
        if let Some((_, id, title)) = hit {
            return Some((*id, *title));
        }
    }
    TARGETS
        .iter()
        .find(|(key, _, _)| q.contains(key))
        .or_else(|| {
            let n = q.chars().count();
            TARGETS.iter().find(|(key, _, _)| n >= 2 && key.starts_with(q))
        })
        .map(|(_, id, title)| (*id, *title))
}

fn task_closed(status: &str) -> bool {
    status.contains("Отмен") || matches!(status, "Выполнена" | "Завершена" | "cancelled" | "done")
}

fn paint_cmd_icon(ui: &egui::Ui, rect: Rect, hit: &egui::Response, icon: &str) {
    if hit.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter().rect_filled(rect, 8.0, HOVER);
    }
    paint_icon(ui.painter(), rect.shrink(rect.width() * 0.2), icon, if hit.hovered() { TEXT } else { MUTED });
}

fn bubble_frame(fill: Color32, border: Color32, mine: bool) -> egui::Frame {
    let corner = if mine {
        egui::CornerRadius { nw: 12, ne: 12, sw: 12, se: 4 }
    } else {
        egui::CornerRadius { nw: 12, ne: 12, sw: 4, se: 12 }
    };
    egui::Frame::NONE
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(corner)
        .inner_margin(egui::Margin::symmetric(16, 10))
}

#[allow(clippy::too_many_arguments)]
fn paint_chat_bubble(
    ui: &mut egui::Ui,
    cache: &mut CommonMarkCache,
    menu: &mut chat_menu::ChatMenu,
    gallery: &mut gallery::Gallery,
    pics: &[crate::markdown::Picture],
    index: usize,
    text: &str,
    quote: Option<&crate::chats::Quote>,
    mine: bool,
    wrap_w: f32,
    allow_remote: bool,
) -> Rect {
    let mut width = natural_width(ui, text, wrap_w).map(|w| w.min(wrap_w)).unwrap_or(wrap_w);
    let (places, total) = if pics.is_empty() { (Vec::new(), Vec2::ZERO) } else { gallery.layout(ui.ctx(), pics, wrap_w) };
    if !pics.is_empty() {
        width = if text.trim().is_empty() { total.x } else { width.max(total.x) };
    }
    if let Some(q) = quote {
        width = width.max(chat_menu::quote_width(ui, q, wrap_w));
    }
    let (fill, border) = if mine { (USER_BUBBLE, mix(USER_BUBBLE, ACCENT, 0.18)) } else { (CARD, CARD_BORDER) };
    let avail = ui.available_width();
    let origin = ui.cursor().min;
    let outer = width + 34.0;
    let x = if mine { origin.x + (avail - outer).max(0.0) } else { origin.x };
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_size(Pos2::new(x, origin.y), Vec2::new(outer, 100_000.0)))
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    let used = bubble_frame(fill, border, mine)
        .show(&mut child, |ui| {
            ui.set_width(width);
            if let Some(q) = quote {
                chat_menu::paint_quote(ui, q, width);
            }
            // Свои вложения стоят над подписью, изображения в ответе — после текста.
            let mut thumbs = |ui: &mut egui::Ui| {
                if !pics.is_empty() {
                    ui.add_space(4.0);
                    gallery.paint_thumbs(ui, index, pics, &places, total);
                    ui.add_space(4.0);
                }
            };
            if mine {
                thumbs(ui);
            }
            if pics.is_empty() || !text.trim().is_empty() {
                menu.body(ui, index, |ui| paint_rich(ui, cache, text, width, allow_remote));
            }
            if !mine {
                thumbs(ui);
            }
        })
        .response
        .rect;
    ui.advance_cursor_after_rect(Rect::from_min_size(origin, Vec2::new(avail, used.height())));
    used
}

fn paint_chat_note(ui: &mut egui::Ui, text: &str) {
    ui.vertical_centered(|ui| {
        let w = ui.available_width().min(640.0);
        ui.set_max_width(w);
        label(ui, text, 13.0, DIM);
    });
}

fn paint_chat_error(ui: &mut egui::Ui, text: &str, width: f32) {
    let fit = widgets::text_width(ui, text, FontId::proportional(13.0)).max(230.0) + 72.0;
    ui.allocate_ui_with_layout(Vec2::new(fit.min(width).max(200.0), 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
        banner(ui, ERR, "Не удалось выполнить запрос", &widgets::capitalize(text));
    });
}

fn paint_chat_waiting(ui: &mut egui::Ui, time: f32) {
    bubble_frame(CARD, CARD_BORDER, false).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let (r, _) = ui.allocate_exact_size(Vec2::new(34.0, 22.0), Sense::hover());
            for i in 0..3 {
                let k = ((time * 5.0 - i as f32 * 0.8).sin() * 0.5 + 0.5).powf(1.5);
                let c = Pos2::new(r.left() + 5.0 + i as f32 * 12.0, r.center().y - k * 2.0);
                ui.painter().circle_filled(c, 3.5, mix(CARD, ACCENT, 0.35 + k * 0.65));
            }
            label(ui, "Думаю", 15.0, MUTED);
        });
    });
}

fn truncate_title(title: &str, max_chars: usize) -> String {
    let chars: Vec<char> = title.chars().collect();
    if chars.len() <= max_chars {
        title.to_string()
    } else {
        format!("{}…", chars[..max_chars.saturating_sub(1)].iter().collect::<String>())
    }
}

fn ui_prefs_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            return dir.join("ui-prefs.json");
        }
    }
    PathBuf::from("ui-prefs.json")
}

fn find_root() -> PathBuf {
    crate::paths::project_root()
}

fn system_device_label(default_name: &str) -> String {
    if default_name.is_empty() {
        "Как в системе".into()
    } else {
        format!("Как в системе ({default_name})")
    }
}

fn device_choice_label(selected: Option<&str>, default_name: &str) -> String {
    match selected {
        Some(name) if !name.is_empty() => name.to_string(),
        _ => system_device_label(default_name),
    }
}

fn pretty_voice(name: &str) -> String {
    if let Some(voice) = crate::audio::pack_voices().into_iter().find(|v| v.id == name) {
        return voice.label;
    }
    match name {
        "silero:aidar" => "Айдар, мужской".into(),
        "silero:eugene" => "Евгений, мужской".into(),
        "silero:baya" => "Байя, женский".into(),
        "silero:kseniya" => "Ксения, женский".into(),
        "silero:xenia" => "Ксения мягкая, женский".into(),
        _ if name.contains("Irina") => "Ирина".into(),
        _ if name.contains("Zira") => "Zira, английский".into(),
        _ => name.to_string(),
    }
}

fn web_label(mode: &str) -> &'static str {
    match mode {
        "offline" => "Без сети",
        "auto" => "Автопоиск",
        _ => "По запросу",
    }
}

#[allow(dead_code)]
fn local_command(text: &str) -> Option<String> {
    let t = text.to_lowercase();
    if t.contains("который час")
        || t.contains("которые час")
        || t == "время"
        || t.contains("сколько времени")
    {
        return Some(format!("Сейчас {}.", chrono::Local::now().format("%H:%M")));
    }
    if t.contains("статус") && t.len() < 24 {
        return Some("Клиент на связи. Страницы открываются из боковой панели.".into());
    }
    None
}

fn demo_metrics(t: f32) -> Metrics {
    let wave = |shift: f32, base: f32, amp: f32| base + (t * 0.7 + shift).sin() * amp;
    let mut cpu_hist = Vec::new();
    let mut ram_hist = Vec::new();
    let mut gpu_hist = Vec::new();
    let mut vram_hist = Vec::new();
    for i in 0..24 {
        let x = t + i as f32 * 0.15;
        cpu_hist.push(wave(x, 42.0, 18.0).clamp(8.0, 92.0));
        ram_hist.push((38.0 + i as f32 * 0.8).clamp(10.0, 90.0));
        gpu_hist.push(wave(x * 1.1, 55.0, 16.0).clamp(10.0, 95.0));
        vram_hist.push((30.0 + (i / 3) as f32 * 8.0).clamp(10.0, 95.0));
    }
    Metrics {
        cpu: Some(*cpu_hist.last().unwrap()),
        ram_used_gb: Some(26.0),
        ram_total_gb: Some(64.0),
        gpu: Some(*gpu_hist.last().unwrap()),
        gpu_name: "RX 9070 XT".into(),
        vram_used_mib: Some(13.4 * 1024.0),
        vram_total_mib: Some(16.0 * 1024.0),
        cpu_hist,
        ram_hist,
        gpu_hist,
        vram_hist,
    }
}

fn install_tray_wake(ctx: &egui::Context) {
    let ctx = ctx.clone();
    TrayIconEvent::set_event_handler(Some(move |event| {
        let actionable = matches!(
            event,
            TrayIconEvent::Click {
                button_state: MouseButtonState::Up,
                ..
            } | TrayIconEvent::DoubleClick { .. }
        );
        if !actionable {
            return;
        }
        wake_jarvis_window();
        TRAY_QUEUE.lock().push(event);
        ctx.request_repaint();
    }));
}

fn wake_jarvis_window() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW,
        };
        let Some(hwnd) = jarvis_hwnd() else {
            return;
        };
        unsafe {
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            }
            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd);
        }
    }
}

fn window_is_iconic() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::IsIconic;
        jarvis_hwnd()
            .map(|hwnd| unsafe { IsIconic(hwnd) != 0 })
            .unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn current_window_pos() -> Option<(i32, i32)> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::RECT;
        use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect;
        let hwnd = jarvis_hwnd()?;
        unsafe {
            let mut window = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            if GetWindowRect(hwnd, &mut window) != 0 && window.left > -10000 {
                return Some((window.left, window.top));
            }
        }
    }
    None
}

fn cursor_anchor() -> Option<(f64, f64, f64, f64)> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::POINT;
        use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;
        unsafe {
            let mut cursor = POINT { x: 0, y: 0 };
            if GetCursorPos(&mut cursor) != 0 {
                return Some((
                    cursor.x as f64 - 16.0,
                    cursor.y as f64 - 16.0,
                    cursor.x as f64 + 16.0,
                    cursor.y as f64 + 16.0,
                ));
            }
        }
    }
    None
}

fn restore_client_window(pos: Option<(i32, i32)>) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SetWindowPos, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
        };
        let Some((x, y)) = pos else {
            return;
        };
        let Some(hwnd) = jarvis_hwnd() else {
            return;
        };
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_SHOWWINDOW,
            );
        }
    }
    #[cfg(not(windows))]
    {
        let _ = pos;
    }
}

fn place_tray_menu(ctx: &egui::Context, anchor: Option<(f64, f64, f64, f64)>) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::RECT;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SetWindowPos, SystemParametersInfoW, HWND_TOPMOST, SPI_GETWORKAREA, SWP_SHOWWINDOW,
        };
        let Some(hwnd) = jarvis_hwnd() else {
            return;
        };
        let ppp = ctx.pixels_per_point().max(0.1) as f64;
        let menu_w = (TRAY_MENU_W as f64 * ppp).round() as i32;
        let menu_h = (TRAY_MENU_H as f64 * ppp).round() as i32;
        let mut work = RECT {
            left: 0,
            top: 0,
            right: 2560,
            bottom: 1392,
        };
        unsafe {
            let _ = SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                &mut work as *mut RECT as *mut core::ffi::c_void,
                0,
            );
        }
        let (left, top, right, bottom) = anchor.unwrap_or((
            (work.right - 48) as f64,
            (work.bottom - 8) as f64,
            (work.right - 16) as f64,
            work.bottom as f64,
        ));
        let mut x = right.round() as i32 - menu_w;
        let mut y = top.round() as i32 - menu_h - 8;
        if y < work.top {
            y = bottom.round() as i32 + 8;
        }
        let max_x = (work.right - menu_w).max(work.left);
        let max_y = (work.bottom - menu_h).max(work.top);
        x = x.clamp(work.left, max_x);
        y = y.clamp(work.top, max_y);
        let _ = left;
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                x,
                y,
                menu_w,
                menu_h,
                SWP_SHOWWINDOW,
            );
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (ctx, anchor);
    }
}

fn build_tray() -> Option<TrayIcon> {
    let rgba = tray_icon_rgba(32);
    let icon = tray_icon::Icon::from_rgba(rgba, 32, 32).ok()?;
    TrayIconBuilder::new()
        .with_tooltip(concat!("Elfin AI ", env!("CARGO_PKG_VERSION")))
        .with_icon(icon)
        .build()
        .ok()
}

fn register_hotkeys() -> Option<GlobalHotKeyManager> {
    let manager = GlobalHotKeyManager::new().ok()?;
    let _ = manager.register(HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyJ));
    let _ = manager.register(HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyS));
    let _ = manager.register(HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::Space));
    Some(manager)
}

fn capture_primary_png() -> Result<Vec<u8>, String> {
    // Захват через PowerShell/.NET без окна консоли: сохраняем PNG во временный файл.
    let path = std::env::temp_dir().join("elfin-rs-screen.png");
    let script = format!(
        "Add-Type -AssemblyName System.Windows.Forms,System.Drawing; $b=[System.Windows.Forms.Screen]::PrimaryScreen.Bounds; $bmp=New-Object System.Drawing.Bitmap $b.Width,$b.Height; $g=[System.Drawing.Graphics]::FromImage($bmp); $g.CopyFromScreen($b.Location,[System.Drawing.Point]::Empty,$b.Size); $bmp.Save('{}');",
        path.display()
    );
    let mut cmd = std::process::Command::new("powershell");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let status = cmd
        .args(["-NoProfile", "-Command", &script])
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err("Не удалось снять экран.".into());
    }
    std::fs::read(&path).map_err(|e| e.to_string())
}

fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    let mut i = 0;
    while i < data.len() {
        let b0 = data[i];
        let b1 = if i + 1 < data.len() { data[i + 1] } else { 0 };
        let b2 = if i + 2 < data.len() { data[i + 2] } else { 0 };
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if i + 1 < data.len() {
            out.push(TABLE[(((b1 & 0x0F) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if i + 2 < data.len() {
            out.push(TABLE[(b2 & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        i += 3;
    }
    out
}

fn enable_window_transparency() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Graphics::Dwm::DwmExtendFrameIntoClientArea;
        use windows_sys::Win32::UI::Controls::MARGINS;
        let Some(hwnd) = jarvis_hwnd() else {
            return;
        };
        let margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        unsafe {
            let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
        }
    }
}

fn jarvis_hwnd() -> Option<windows_sys::Win32::Foundation::HWND> {
    crate::orb_alpha::jarvis_hwnd()
}

fn begin_orb_drag() -> Option<(i32, i32)> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{POINT, RECT};
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetWindowRect};
        let hwnd = jarvis_hwnd()?;
        unsafe {
            let mut cursor = POINT { x: 0, y: 0 };
            let mut window = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            if GetCursorPos(&mut cursor) != 0 && GetWindowRect(hwnd, &mut window) != 0 {
                return Some((cursor.x - window.left, cursor.y - window.top));
            }
        }
    }
    None
}

fn step_orb_drag(grab: (i32, i32)) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::POINT;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetCursorPos, SetWindowPos, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
        };
        let Some(hwnd) = jarvis_hwnd() else {
            return;
        };
        unsafe {
            let mut cursor = POINT { x: 0, y: 0 };
            if GetCursorPos(&mut cursor) != 0 {
                let _ = SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    cursor.x - grab.0,
                    cursor.y - grab.1,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = grab;
    }
}

fn compact_pointer_over(ctx: &egui::Context, hit: Rect) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{POINT, RECT};
        use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, GetCursorPos, GetWindowRect};
        unsafe {
            let title: Vec<u16> = crate::draw::WINDOW_TITLE.encode_utf16().chain(std::iter::once(0)).collect();
            let hwnd = FindWindowW(std::ptr::null(), title.as_ptr());
            if !hwnd.is_null() {
                let mut cursor = POINT { x: 0, y: 0 };
                let mut window = RECT {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                };
                if GetCursorPos(&mut cursor) != 0 && GetWindowRect(hwnd, &mut window) != 0 {
                    let ppp = ctx.pixels_per_point().max(0.1);
                    let local = Pos2::new(
                        (cursor.x - window.left) as f32 / ppp,
                        (cursor.y - window.top) as f32 / ppp,
                    );
                    return hit.contains(local);
                }
            }
        }
    }
    ctx.input(|i| i.pointer.hover_pos())
        .map(|pos| hit.contains(pos))
        .unwrap_or(false)
}
