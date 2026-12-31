//! Диктовка в активное окно: отдельный режим, не команда ассистента.

use std::time::Instant;

use eframe::egui::{self, Align2, FontId, Sense};
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::HotKeyState;

use super::JarvisApp;
use crate::audio::{normalize_quiet, peak_level, transcribe_wav, write_wav_mono};
use crate::theme::*;

pub const MAX_SECONDS: f32 = 60.0;
const MIN_SECONDS: f32 = 0.28;

pub struct DictationUi {
    pub enabled: bool,
    pub hotkey: String,
    pub mode: String,
    pub hotkey_id: Option<u32>,
    registered: Option<HotKey>,
    pub recording: bool,
    pub recognizing: bool,
    started: Instant,
    ignore_until_release: bool,
    resume_listen: bool,
    rx: Option<std::sync::mpsc::Receiver<DictationEvent>>,
}

enum DictationEvent {
    Heard(String),
    Failed(String),
    Pasted(Result<String, String>),
}

impl Default for DictationUi {
    fn default() -> Self {
        Self {
            enabled: true,
            hotkey: "ctrl_shift_d".into(),
            mode: "hold".into(),
            hotkey_id: None,
            registered: None,
            recording: false,
            recognizing: false,
            started: Instant::now(),
            ignore_until_release: false,
            resume_listen: false,
            rx: None,
        }
    }
}

pub fn hotkey_label(id: &str) -> &'static str {
    match id {
        "f8" => "F8",
        "ctrl_shift_f8" => "Ctrl+Shift+F8",
        "right_ctrl" => "Правый Ctrl",
        _ => "Ctrl+Shift+D",
    }
}

fn parse_hotkey(id: &str) -> HotKey {
    match id {
        "f8" => HotKey::new(None, Code::F8),
        "ctrl_shift_f8" => HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::F8),
        "right_ctrl" => HotKey::new(None, Code::ControlRight),
        _ => HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyD),
    }
}

fn valid_hotkey(id: &str) -> bool {
    matches!(id, "ctrl_shift_d" | "f8" | "ctrl_shift_f8" | "right_ctrl")
}

fn valid_mode(id: &str) -> bool {
    matches!(id, "hold" | "toggle")
}

#[cfg(windows)]
fn key_down(vk: i32) -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    unsafe { GetAsyncKeyState(vk) as u16 & 0x8000 != 0 }
}

#[cfg(not(windows))]
fn key_down(_vk: i32) -> bool {
    false
}

fn chord_down(id: &str) -> bool {
    match id {
        "f8" => key_down(0x77),
        "ctrl_shift_f8" => key_down(0x11) && key_down(0x10) && key_down(0x77),
        "right_ctrl" => key_down(0xA3),
        _ => key_down(0x11) && key_down(0x10) && key_down(0x44),
    }
}

impl JarvisApp {
    pub(super) fn load_dictation_prefs(&mut self, value: &serde_json::Value) {
        if let Some(flag) = value.get("dictation_enabled").and_then(|v| v.as_bool()) {
            self.dictation.enabled = flag;
        }
        if let Some(id) = value.get("dictation_hotkey").and_then(|v| v.as_str()) {
            if valid_hotkey(id) {
                self.dictation.hotkey = id.into();
            }
        }
        if let Some(mode) = value.get("dictation_mode").and_then(|v| v.as_str()) {
            if valid_mode(mode) {
                self.dictation.mode = mode.into();
            }
        }
    }

    pub(super) fn dictation_prefs(&self) -> serde_json::Value {
        serde_json::json!({
            "dictation_enabled": self.dictation.enabled,
            "dictation_hotkey": self.dictation.hotkey,
            "dictation_mode": self.dictation.mode,
        })
    }

    pub(super) fn bind_dictation_hotkey(&mut self) {
        let Some(manager) = self.hotkeys.as_ref() else {
            return;
        };
        if let Some(old) = self.dictation.registered.take() {
            let _ = manager.unregister(old);
        }
        self.dictation.hotkey_id = None;
        if !self.dictation.enabled || self.demo {
            return;
        }
        let hotkey = parse_hotkey(&self.dictation.hotkey);
        if manager.register(hotkey).is_ok() {
            self.dictation.hotkey_id = Some(hotkey.id());
            self.dictation.registered = Some(hotkey);
        }
    }

    pub(super) fn dictation_busy(&self) -> bool {
        self.dictation.recording || self.dictation.recognizing || self.dictation.rx.is_some()
    }

    pub(super) fn on_dictation_hotkey(&mut self, state: HotKeyState) {
        if !self.dictation.enabled || self.demo {
            return;
        }
        if self.dictation.mode == "toggle" {
            if state == HotKeyState::Pressed {
                if self.dictation.recording {
                    self.finish_dictation();
                } else {
                    self.start_dictation();
                }
            }
            return;
        }
        match state {
            HotKeyState::Pressed => self.start_dictation(),
            HotKeyState::Released => {
                self.dictation.ignore_until_release = false;
                if self.dictation.recording {
                    self.finish_dictation();
                }
            }
        }
    }

    pub(super) fn poll_dictation(&mut self, ctx: &egui::Context) {
        if self.dictation.ignore_until_release && !chord_down(&self.dictation.hotkey) {
            self.dictation.ignore_until_release = false;
        }
        if self.dictation.recording {
            if self.dictation.mode == "hold" && !chord_down(&self.dictation.hotkey) {
                self.finish_dictation();
            } else if self.dictation.started.elapsed().as_secs_f32() >= MAX_SECONDS {
                self.dictation.ignore_until_release = self.dictation.mode == "hold";
                self.finish_dictation();
                self.toast("Диктовка остановлена: достигнута максимальная длина записи.");
            } else {
                self.status = "Диктовка: слушаю".into();
                ctx.request_repaint();
            }
        }
        if let Some(rx) = &self.dictation.rx {
            if let Ok(event) = rx.try_recv() {
                self.dictation.rx = None;
                match event {
                    DictationEvent::Heard(text) if !text.trim().is_empty() => self.paste_dictation(text),
                    DictationEvent::Heard(_) => {
                        self.toast("Речь не распознана, текст не вставлен.");
                        self.resume_after_dictation();
                    }
                    DictationEvent::Failed(err) => {
                        self.toast(if err.trim().is_empty() {
                            "Распознавание не удалось, текст не вставлен.".into()
                        } else {
                            err
                        });
                        self.resume_after_dictation();
                    }
                    DictationEvent::Pasted(Ok(detail)) => {
                        self.toast(detail);
                        self.resume_after_dictation();
                    }
                    DictationEvent::Pasted(Err(err)) => {
                        self.toast(err);
                        self.resume_after_dictation();
                    }
                }
            }
        }
        self.paint_dictation_hud(ctx);
    }

    fn start_dictation(&mut self) {
        if self.dictation.recording || self.dictation.recognizing || self.dictation.rx.is_some() {
            return;
        }
        if self.dictation.ignore_until_release {
            return;
        }
        if self.enroll_step > 0 {
            self.toast("Сначала закончите запись голоса.");
            return;
        }
        if !self.mic.ready() {
            self.toast("Микрофон не найден.");
            return;
        }
        if !self.mic.enabled() {
            self.mic.set_enabled(true);
        }
        self.dictation.resume_listen = self.listen_session_active();
        self.pause_listen();
        self.ensure_stt_worker();
        self.mic.start_capture();
        self.dictation.recording = true;
        self.dictation.started = Instant::now();
        self.status = "Диктовка: слушаю".into();
        self.toast("Диктовка: слушаю. Говорите в активное окно.");
    }

    fn finish_dictation(&mut self) {
        if !self.dictation.recording {
            return;
        }
        let elapsed = self.dictation.started.elapsed().as_secs_f32();
        let (samples, sample_rate) = self.mic.stop_capture();
        self.dictation.recording = false;
        if elapsed < MIN_SECONDS || peak_level(&samples) < 0.003 {
            self.toast("Речь не распознана, текст не вставлен.");
            self.resume_after_dictation();
            return;
        }
        self.dictation.recognizing = true;
        self.status = "Диктовка: распознаю".into();
        let (tx, rx) = std::sync::mpsc::channel();
        self.dictation.rx = Some(rx);
        let root = self.root.clone();
        let stt = self.stt.clone();
        std::thread::spawn(move || {
            let samples = normalize_quiet(&samples);
            let wav = std::env::temp_dir().join(format!("elfin-dictation-{}.wav", uuid::Uuid::new_v4()));
            let result = write_wav_mono(&wav, &samples, sample_rate).and_then(|_| {
                if let Some(worker) = stt {
                    worker.transcribe(&wav).or_else(|_| transcribe_wav(&root, &wav))
                } else {
                    transcribe_wav(&root, &wav)
                }
            });
            let _ = std::fs::remove_file(&wav);
            let _ = tx.send(match result {
                Ok(text) => DictationEvent::Heard(text),
                Err(err) => DictationEvent::Failed(err),
            });
        });
    }

    fn paste_dictation(&mut self, text: String) {
        let confirm_open = !self.confirm_id.is_empty();
        let (tx, rx) = std::sync::mpsc::channel();
        self.dictation.rx = Some(rx);
        self.dictation.recognizing = true;
        std::thread::spawn(move || {
            let result = crate::backend::bridge_post_timeout(
                "/v1/dictation",
                serde_json::json!({ "text": text, "confirm_open": confirm_open }),
                8,
            )
            .and_then(|value| {
                if value.get("ok").and_then(|v| v.as_bool()) == Some(true) {
                    Ok(value.get("detail").and_then(|v| v.as_str()).unwrap_or("Текст вставлен.").to_string())
                } else {
                    Err(value
                        .get("detail")
                        .and_then(|v| v.as_str())
                        .unwrap_or("Не удалось вставить текст в активное окно.")
                        .to_string())
                }
            });
            let _ = tx.send(DictationEvent::Pasted(result));
        });
    }

    fn resume_after_dictation(&mut self) {
        self.dictation.recognizing = false;
        if self.dictation.resume_listen {
            self.dictation.resume_listen = false;
            self.begin_listen_turn();
        } else if !self.voice_live && !self.wake_enabled {
            self.status = "Готов".into();
        }
    }

    fn paint_dictation_hud(&self, ctx: &egui::Context) {
        if !self.dictation.recording && !self.dictation.recognizing {
            return;
        }
        let label = if self.dictation.recording {
            "Диктовка: слушаю"
        } else {
            "Диктовка: распознаю"
        };
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("elfin-dictation"),
            egui::ViewportBuilder::default()
                .with_title("ELFIN")
                .with_inner_size([340.0, 58.0])
                .with_decorations(false)
                .with_always_on_top()
                .with_resizable(false)
                .with_taskbar(false),
            |ctx, _| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE.fill(PANEL))
                    .show(ctx, |ui| {
                        let rect = ui.max_rect();
                        ui.painter().rect_stroke(rect, 0.0, egui::Stroke::new(1.0_f32, ACCENT), egui::StrokeKind::Inside);
                        ui.painter().text(
                            rect.center(),
                            Align2::CENTER_CENTER,
                            crate::i18n::tr(label),
                            FontId::proportional(16.0),
                            ACCENT_SOFT,
                        );
                        let _ = ui.interact(rect, ui.id().with("dictation-hud"), Sense::hover());
                    });
            },
        );
    }

    pub(super) fn paint_dictation_settings(&mut self, ui: &mut egui::Ui) {
        crate::widgets::card(ui, |ui| {
            crate::widgets::section(ui, "Диктовка", "Текст вставляется в окно, которое сейчас в фокусе. Команды ассистента этот режим не выполняет.");
            ui.spacing_mut().item_spacing.y = crate::widgets::GAP_S;
            let mut enabled = self.dictation.enabled;
            if crate::widgets::toggle_row(ui, &mut enabled, "Диктовка в активное окно", "Удерживайте горячую клавишу и говорите. Текст не попадает в чат и память.") {
                self.dictation.enabled = enabled;
                if !enabled && self.dictation.recording {
                    let _ = self.mic.stop_capture();
                    self.dictation.recording = false;
                    self.resume_after_dictation();
                }
                self.bind_dictation_hotkey();
                self.save_ui_prefs();
            }
            crate::widgets::divider(ui);
            let current = hotkey_label(&self.dictation.hotkey).to_string();
            let mut next = self.dictation.hotkey.clone();
            crate::widgets::setting(ui, "Горячая клавиша", "По умолчанию клавишу нужно удерживать.", |ui| {
                crate::widgets::combo(ui, "dictation-hotkey", &crate::i18n::tr(&current), |ui| {
                    for id in ["ctrl_shift_d", "f8", "ctrl_shift_f8", "right_ctrl"] {
                        crate::widgets::combo_item(ui, &mut next, id.to_string(), &crate::i18n::tr(hotkey_label(id)));
                    }
                });
            });
            if next != self.dictation.hotkey {
                self.dictation.hotkey = next;
                self.bind_dictation_hotkey();
                self.save_ui_prefs();
                self.toast(hotkey_label(&self.dictation.hotkey));
            }
            let mode = self.dictation.mode.clone();
            if let Some((id, _)) = crate::widgets::choice_setting(
                ui,
                "Как включать запись",
                "Удержание останавливает запись, когда клавишу отпускают.",
                &mode,
                &[("hold", "Удерживать"), ("toggle", "Нажать для старта и остановки")],
            ) {
                self.dictation.mode = id.into();
                self.save_ui_prefs();
            }
        });
    }
}
