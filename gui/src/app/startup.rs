//! Ход запуска серверов, выход из приложения и настройка подтверждения сообщений.

use std::sync::mpsc::{self, Receiver};

use super::*;
use crate::launcher::{self, Launcher, Phase};

pub(super) struct Startup {
    pub(super) launcher: Launcher,
    since: Instant,
    seen: Phase,
    pub(super) stop_on_exit: bool,
    policy_rx: Option<Receiver<Result<serde_json::Value, String>>>,
}

impl Default for Startup {
    fn default() -> Self {
        Self { launcher: Launcher::default(), since: Instant::now(), seen: Phase::Idle, stop_on_exit: true, policy_rx: None }
    }
}

impl JarvisApp {
    pub(super) fn begin_startup(&mut self) {
        self.startup.since = Instant::now();
        self.startup.launcher.start(&self.root);
    }

    /// Серверы ещё поднимаются, отправлять сообщения рано.
    pub(super) fn starting_up(&self) -> bool {
        matches!(self.startup.launcher.progress().phase, Phase::Starting | Phase::Stopping)
    }

    pub(super) fn poll_startup(&mut self, ctx: &egui::Context) {
        if launcher::take_show_request() {
            if self.client_hidden || matches!(self.mode, Mode::Tray | Mode::Compact) {
                self.open_chat_from_tray();
            }
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            if matches!(self.startup.launcher.progress().phase, Phase::Failed(_)) {
                self.begin_startup();
            }
        }
        let phase = self.startup.launcher.progress().phase;
        if phase != self.startup.seen {
            let was = std::mem::replace(&mut self.startup.seen, phase.clone());
            if was == Phase::Starting {
                self.request_server_status();
                self.refresh_chat_models();
                if let Some(backend) = &self.backend {
                    backend.refresh_health();
                }
                if self.status == "Запускаюсь" {
                    self.status = "Готов".into();
                }
                if phase == Phase::Ready {
                    self.toast("Элфин готов");
                }
            }
        }
        if phase == Phase::Starting && !self.busy {
            self.status = "Запускаюсь".into();
        }
        if let Some(rx) = &self.startup.policy_rx {
            if let Ok(result) = rx.try_recv() {
                self.startup.policy_rx = None;
                match result {
                    Ok(v) => {
                        if let Some(flag) = v["confirm_text"].as_bool() {
                            self.health.confirm_text = flag;
                        }
                        if v["ok"].as_bool() == Some(true) {
                            self.toast(if self.health.confirm_text { "Каждое сообщение нужно будет подтверждать" } else { "Сообщения отправляются без подтверждения" });
                        } else {
                            self.toast(v["detail"].as_str().unwrap_or("Не удалось изменить настройку").to_string());
                        }
                    }
                    Err(err) => self.toast(err),
                }
            }
        }
    }

    pub(super) fn quit_app(&mut self) {
        self.close_dialog = false;
        if self.frame.pending() {
            self.save_ui_prefs();
        }
        chat_menu::forget_temp_images();
        self.stop_model_download();
        if self.demo || !self.startup.stop_on_exit || self.startup.launcher.progress().phase == Phase::NotInstalled {
            std::process::exit(0);
        }
        self.startup.launcher.stop_and_exit(&self.root);
    }

    pub(super) fn paint_stopping(&mut self, ui: &mut egui::Ui, rect: Rect) {
        if self.startup.launcher.progress().phase != Phase::Stopping {
            return;
        }
        widgets::dialog(ui, rect, "stopping", 400.0, "Завершаю работу", &[], |ui| {
            row(ui, |ui| {
                ui.add(egui::Spinner::new().size(18.0).color(ACCENT));
                label(ui, "Останавливаю модель и сервисы…", 15.0, BODY);
            });
        });
    }

    /// Карточка запуска над лентой чата. Возвращает `true`, если она показана.
    pub(super) fn paint_startup(&mut self, ui: &mut egui::Ui) -> bool {
        let p = self.startup.launcher.progress();
        match p.phase {
            Phase::Starting => {
                let current = launcher::step_index(&p.stage);
                let secs = self.startup.since.elapsed().as_secs();
                card(ui, |ui| {
                    row(ui, |ui| {
                        ui.add(egui::Spinner::new().size(18.0).color(ACCENT));
                        strong(ui, "Запускаю Элфина", widgets::FONT_SECTION);
                        hint(ui, format!("{}:{:02}", secs / 60, secs % 60));
                    });
                    let (bar, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 6.0), Sense::hover());
                    let n = launcher::STEPS.len() as f32;
                    let seg = (bar.width() - 6.0 * (n - 1.0)) / n;
                    for i in 0..launcher::STEPS.len() {
                        let r = Rect::from_min_size(Pos2::new(bar.left() + i as f32 * (seg + 6.0), bar.top()), Vec2::new(seg, 6.0));
                        let color = if i < current { OK } else if i == current { ACCENT } else { CONTROL_HOVER };
                        ui.painter().rect_filled(r, 3.0, color);
                    }
                    let step = current.min(launcher::STEPS.len() - 1);
                    let text = if p.text.is_empty() { launcher::STEPS[step].1 } else { p.text.as_str() };
                    label(ui, format!("Шаг {} из {}: {text}", step + 1, launcher::STEPS.len()), 15.0, BODY);
                    hint(ui, format!("Профиль «{}». Первая загрузка большой модели может занять несколько минут.", profile_label(&launcher::saved_profile(&self.root))));
                });
                true
            }
            Phase::Failed(err) => {
                card(ui, |ui| {
                    banner(ui, ERR, "Элфин не запустился", &err);
                    wrap_row(ui, |ui| {
                        if primary_button(ui, "Повторить").clicked() {
                            self.begin_startup();
                        }
                        if ghost_button(ui, "Модель и контекст").clicked() {
                            self.sync_local_model();
                            self.local_models.failure = err.clone();
                            self.set_page("service");
                        }
                        if ghost_button(ui, "Открыть журналы").clicked() {
                            if let Err(e) = open_folder(&self.root.join("logs")) {
                                self.toast(e);
                            }
                        }
                        if ghost_button(ui, "Скрыть").clicked() {
                            self.startup.launcher.set(Phase::Idle);
                        }
                    });
                });
                true
            }
            Phase::NotInstalled => {
                card(ui, |ui| {
                    banner(ui, WARN, "Установка не завершена", "Нужно скачать модель и компоненты речи. Для этого понадобится интернет.");
                    wrap_row(ui, |ui| {
                        if launcher::installer(&self.root).is_some() && primary_button(ui, "Установить").clicked() {
                            match launcher::run_installer(&self.root) {
                                Ok(()) => std::process::exit(0),
                                Err(e) => self.toast(format!("Не удалось открыть установщик: {e}")),
                            }
                        }
                        if ghost_button(ui, "Проверить снова").clicked() {
                            self.begin_startup();
                        }
                    });
                });
                true
            }
            _ => {
                if self.health.bridge && !self.health.client_trusted {
                    banner(ui, ERR, "Ядро не принимает команды из этого окна", "Запустите Элфина ярлыком под учётной записью Windows, в которой он был установлен.");
                    return true;
                }
                self.startup.launcher.progress().phase != Phase::Checking && self.paint_no_model(ui)
            }
        }
    }

    pub(super) fn paint_confirm_setting(&mut self, ui: &mut egui::Ui) {
        let mut on = self.health.confirm_text;
        let ready = self.demo || (self.health.bridge && self.health.client_trusted && self.startup.policy_rx.is_none());
        let changed = ui
            .add_enabled_ui(ready, |ui| {
                toggle_row(ui, &mut on, "Подтверждать каждое сообщение", "Спрашивать подтверждение владельца перед выполнением набранного текста. Рискованные действия подтверждаются всегда.")
            })
            .inner;
        if !changed {
            return;
        }
        if self.demo {
            self.health.confirm_text = on;
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.startup.policy_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::backend::bridge_post_timeout("/v1/policy", serde_json::json!({ "confirm_text": on }), 70));
        });
    }
}
