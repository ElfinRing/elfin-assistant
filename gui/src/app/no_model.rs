//! Работа без локальной модели: пояснение в чате и установка модели из каталога в разделе «Сервис».

use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use super::*;
use crate::i18n;
use crate::model_download::{self, Download, Offer};

pub(super) const TITLE: &str = "Языковая модель не установлена";
const ABOUT: &str = "Модель можно установить позже в разделе «Сервис» или выбрать файл GGUF на диске. Пока работают локальные команды.";

#[derive(Default)]
pub(super) struct NoModel {
    /// Элфин запущен без локальной модели.
    active: bool,
    checked: Option<Instant>,
    asked: bool,
    hidden: bool,
    offers: Vec<Offer>,
    offers_rx: Option<Receiver<Result<Vec<Offer>, String>>>,
    offers_error: String,
    pick: String,
    download: Option<Download>,
    polled: Option<Instant>,
    error: String,
}

fn gb(bytes: u64) -> String {
    super::local_models::gb(bytes >> 20)
}

fn offer_text(o: &Offer) -> String {
    let mut text = format!("{} · {}", o.title, gb(o.size()));
    if o.recommended {
        text = format!("{text} · {}", i18n::tr("Рекомендуется"));
    } else if !o.fits {
        text = format!("{text} · {}", i18n::tr("Слишком тяжёлая"));
    }
    text
}

fn progress(ui: &mut egui::Ui, d: &Download) {
    let total = d.offer.size();
    strong(ui, i18n::fmt("Скачиваю модель {0}", &[&d.offer.title]), widgets::FONT_CONTROL);
    let (bar, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 6.0), Sense::hover());
    ui.painter().rect_filled(bar, 3.0, CONTROL_HOVER);
    let w = bar.width() * (d.have as f32 / total.max(1) as f32).clamp(0.0, 1.0);
    if w > 0.5 {
        ui.painter().rect_filled(Rect::from_min_size(bar.min, Vec2::new(w.max(6.0), 6.0)), 3.0, ACCENT);
    }
    if d.verifying {
        hint(ui, "Проверка SHA-256…");
    } else {
        hint(ui, i18n::fmt("{0} из {1}", &[&gb(d.have), &gb(total)]));
    }
}

impl JarvisApp {
    pub(super) fn without_model(&self) -> bool {
        self.no_model.active
    }

    pub(super) fn stop_model_download(&mut self) {
        self.no_model.download = None;
    }

    pub(super) fn poll_no_model(&mut self, ctx: &egui::Context) {
        if self.demo {
            return;
        }
        let s = &mut self.no_model;
        if s.checked.map_or(true, |t| t.elapsed() > Duration::from_secs(2)) {
            s.checked = Some(Instant::now());
            let was = s.active;
            s.active = crate::paths::no_model(&self.root);
            if s.active && !was {
                self.refresh_chat_models();
            }
        }
        // Облачная модель отвечает и без локальной: тогда пояснение не нужно.
        if self.no_model.active && !self.no_model.asked && self.health.bridge {
            self.no_model.asked = true;
            self.load_models();
        }
        let s = &mut self.no_model;
        if let Some(res) = s.offers_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            s.offers_rx = None;
            match res {
                Ok(list) => {
                    // Начатая загрузка важнее рекомендации.
                    let first = list.iter().find(|o| o.have() > 0).or(list.iter().find(|o| o.recommended)).or(list.first());
                    s.pick = first.map(|o| o.id.clone()).unwrap_or_default();
                    s.offers = list;
                }
                Err(e) => s.offers_error = e,
            }
        }
        let Some(d) = &mut s.download else { return };
        ctx.request_repaint_after(Duration::from_millis(400));
        if s.polled.is_some_and(|t| t.elapsed() < Duration::from_millis(300)) {
            return;
        }
        s.polled = Some(Instant::now());
        let Some(result) = d.poll() else { return };
        s.download = None;
        match result {
            Ok(()) => {
                self.model_choice = selected_model_rel(&self.root);
                self.model_choice_manual = true;
                self.refresh_chat_models();
                self.toast("Модель скачана и проверена");
                self.start_first_model();
            }
            Err(e) => {
                s.error = e;
                s.hidden = false;
                self.toast("Не удалось скачать модель");
            }
        }
    }

    /// Первый запуск модели: останавливать нечего, поэтому ход работы показывает карточка запуска.
    pub(super) fn start_first_model(&mut self) {
        if self.model_choice.is_empty() {
            self.toast("Сначала выберите модель");
            return;
        }
        if self.startup.launcher.busy() {
            self.toast("Запуск уже выполняется");
            return;
        }
        if let Err(e) = save_selected_model(&self.root, &self.model_choice) {
            self.toast(e);
            return;
        }
        self.model_choice_manual = false;
        self.local_models.failure.clear();
        self.no_model.hidden = false;
        self.no_model.error.clear();
        self.begin_startup();
        self.set_page("chat");
    }

    pub(super) fn paint_no_model(&mut self, ui: &mut egui::Ui) -> bool {
        if !self.no_model.active || !self.health.bridge {
            return false;
        }
        if let Some(d) = &self.no_model.download {
            let mut open = false;
            card(ui, |ui| {
                progress(ui, d);
                open = ghost_button(ui, "Открыть сервис").clicked();
            });
            if open {
                self.set_page("service");
            }
            return true;
        }
        let cloud = matches!(self.models.cloud_vision(self.web_mode == "offline"), Some(Some(_)));
        if self.no_model.hidden || cloud {
            return false;
        }
        card(ui, |ui| {
            if !self.no_model.error.is_empty() {
                banner(ui, ERR, "Не удалось скачать модель", &self.no_model.error);
            } else if self.chat_models.is_empty() {
                banner(ui, ACCENT, TITLE, ABOUT);
            } else {
                banner(ui, ACCENT, "Языковая модель не запущена", "Запустите выбранную модель или укажите другую в разделе «Сервис».");
            }
            wrap_row(ui, |ui| {
                if self.chat_models.is_empty() {
                    if primary_button(ui, "Установить в разделе «Сервис»").clicked() {
                        self.set_page("service");
                    }
                    if ghost_button(ui, "Выбрать GGUF на диске…").clicked() && self.pick_local_model() {
                        self.set_page("service");
                    }
                } else {
                    if primary_button(ui, "Запустить модель").clicked() {
                        self.start_first_model();
                    }
                    if ghost_button(ui, "Открыть сервис").clicked() {
                        self.set_page("service");
                    }
                }
                if ghost_button(ui, "Скрыть").clicked() {
                    self.no_model.hidden = true;
                }
            });
        });
        true
    }

    fn load_offers(&mut self, ctx: &egui::Context) {
        let (tx, rx) = mpsc::channel();
        self.no_model.offers_rx = Some(rx);
        self.no_model.offers_error.clear();
        let (root, ctx) = (self.root.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(model_download::catalog(&root));
            ctx.request_repaint();
        });
    }

    /// Установка модели из каталога. Возвращает `true`, пока идёт загрузка.
    pub(super) fn paint_model_download(&mut self, ui: &mut egui::Ui) -> bool {
        if self.demo {
            return false;
        }
        if let Some(d) = &self.no_model.download {
            progress(ui, d);
            hint(ui, "После загрузки модель запустится сама. Если остановить загрузку, скачанная часть сохранится.");
            if ghost_button(ui, "Остановить").clicked() {
                self.stop_model_download();
            }
            return true;
        }
        if !self.chat_models.is_empty() && !self.no_model.active {
            return false;
        }
        if self.chat_models.is_empty() {
            banner(ui, ACCENT, TITLE, "Скачайте модель из каталога или выберите свой файл GGUF.");
        }
        if !self.no_model.error.is_empty() {
            banner(ui, ERR, "Не удалось скачать модель", &self.no_model.error);
        }
        if !model_download::available(&self.root) {
            return false;
        }
        if !self.no_model.offers_error.is_empty() {
            if widgets::banner_with(ui, WARN, "", &self.no_model.offers_error, Some("Повторить")) {
                self.load_offers(ui.ctx());
            }
            return false;
        }
        if self.no_model.offers.is_empty() {
            if self.no_model.offers_rx.is_none() {
                self.load_offers(ui.ctx());
            }
            row(ui, |ui| {
                ui.add(egui::Spinner::new().size(18.0).color(ACCENT));
                hint(ui, "Подбираю модели для этого компьютера…");
            });
            return false;
        }
        let s = &mut self.no_model;
        let Some(chosen) = s.offers.iter().find(|o| o.id == s.pick).cloned() else { return false };
        setting(ui, "Модель из каталога", "Рекомендуемая модель подобрана под этот компьютер.", |ui| {
            combo(ui, "catalog-model", &offer_text(&chosen), |ui| {
                for o in &s.offers {
                    combo_item(ui, &mut s.pick, o.id.clone(), &offer_text(o));
                }
            });
        });
        if !chosen.fits {
            banner(ui, WARN, "", "Выбранная модель тяжелее рекомендуемой для этого компьютера.");
        }
        let have = chosen.have();
        let kind = if self.chat_models.is_empty() { ButtonKind::Primary } else { ButtonKind::Ghost };
        let text = if have > 0 && have < chosen.size() { "Продолжить загрузку" } else { "Скачать и запустить" };
        if button_ex(ui, text, kind, 0.0, true).clicked() {
            self.no_model.error.clear();
            match Download::start(&self.root, &chosen, &i18n::current()) {
                Ok(d) => self.no_model.download = Some(d),
                Err(e) => self.no_model.error = e,
            }
        }
        false
    }
}
