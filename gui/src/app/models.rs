//! Выбор модели в шапке чата и настройка облачных подключений.

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::{json, Value};

use super::*;

const LOCAL: &str = "local";
pub(super) const NOTE_ROLE: &str = "model_note";
const SWITCH_H: f32 = 32.0;

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
struct ModelInfo {
    id: String,
    title: String,
    context: u64,
    tools: bool,
    vision: bool,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
struct Provider {
    id: String,
    title: String,
    base_url: String,
    preset: bool,
    key_url: String,
    models: Vec<ModelInfo>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
struct Conn {
    id: String,
    provider: String,
    name: String,
    base_url: String,
    model: String,
    context: u64,
    tools: bool,
    vision: bool,
    label: String,
    has_key: bool,
    ready: bool,
    preset: bool,
    consented: bool,
    consent_text: String,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
struct Snapshot {
    selected: String,
    connections: Vec<Conn>,
    providers: Vec<Provider>,
}

#[derive(Clone, Default)]
struct Form {
    id: String,
    provider: String,
    name: String,
    base_url: String,
    model: String,
    context: String,
    key: String,
    tools: bool,
    vision: bool,
    has_key: bool,
    error: String,
}

#[derive(Default)]
pub(super) struct Models {
    data: Option<Snapshot>,
    menu: bool,
    /// Подключение и модель, ожидающие согласия.
    consent: Option<(String, String)>,
    remove: Option<String>,
    keys: HashMap<String, String>,
    status: HashMap<String, (bool, String)>,
    checking: Vec<String>,
    form: Option<Form>,
    saving: bool,
}

impl Models {
    fn conn(&self, id: &str) -> Option<&Conn> {
        self.data.as_ref()?.connections.iter().find(|c| c.id == id)
    }

    fn provider(&self, id: &str) -> Provider {
        self.data.as_ref().and_then(|d| d.providers.iter().find(|p| p.id == id)).cloned().unwrap_or_default()
    }

    fn current(&self) -> Option<&Conn> {
        let id = self.data.as_ref()?.selected.as_str();
        self.conn(id)
    }

    /// Видит ли изображения выбранная внешняя модель. `Some(None)` — отвечает локальная.
    pub(super) fn cloud_vision(&self, offline: bool) -> Option<Option<bool>> {
        self.data.as_ref()?;
        let local = |c: &Conn| ["127.0.0.1", "localhost", "[::1]"].iter().any(|h| host(&c.base_url).starts_with(h));
        Some(self.current().filter(|c| c.ready && (!offline || local(c))).map(|c| c.vision))
    }

    pub(super) fn covered(&self) -> bool {
        self.consent.is_some() || self.remove.is_some() || self.menu
    }

    pub(super) fn close_top(&mut self) -> bool {
        if self.consent.take().is_some() || self.remove.take().is_some() {
            return true;
        }
        std::mem::take(&mut self.menu)
    }

    pub(super) fn leave(&mut self) {
        self.menu = false;
        self.keys.clear();
        if let Some(form) = self.form.as_mut() {
            form.key.clear();
        }
    }
}

impl Form {
    fn apply(&mut self, p: &Provider) {
        self.provider = p.id.clone();
        self.base_url = p.base_url.clone();
        self.name.clear();
        self.key.clear();
        self.model.clear();
        self.context = "32768".into();
        self.tools = true;
        self.vision = false;
        if let Some(m) = p.models.first() {
            self.pick(m);
        }
    }

    fn pick(&mut self, m: &ModelInfo) {
        self.model = m.id.clone();
        self.context = m.context.to_string();
        self.tools = m.tools;
        self.vision = m.vision;
    }
}

fn tokens(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{} млн токенов", n / 1_000_000)
    } else {
        format!("{} тыс. токенов", (n + 500) / 1000)
    }
}

fn host(url: &str) -> &str {
    url.split("://").nth(1).unwrap_or(url).split('/').next().unwrap_or(url)
}

fn about(c: &Conn) -> String {
    format!("{} · {}", tokens(c.context), if c.tools { "с инструментами" } else { "только текст" })
}

/// Похоже ли сообщение на ключ API, вставленный в чат по ошибке.
pub(super) fn looks_like_key(text: &str) -> bool {
    const KINDS: [(&str, usize); 7] = [("AIza", 30), ("AQ.", 30), ("gsk_", 20), ("xai-", 30), ("sk-", 24), ("hf_", 30), ("csk-", 30)];
    text.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))).any(|word| {
        KINDS.iter().any(|(prefix, min)| {
            word.strip_prefix(prefix).is_some_and(|rest| rest.chars().take_while(|c| *c != '.').count() >= *min)
        })
    })
}

pub(super) fn paint_note(ui: &mut egui::Ui, text: &str, width: f32) {
    let fit = widgets::text_width(ui, text, FontId::proportional(14.0)) + 72.0;
    ui.allocate_ui_with_layout(Vec2::new(fit.min(width).max(200.0), 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
        banner(ui, WARN, "", text);
    });
}

fn menu_row(ui: &mut egui::Ui, id: &str, icon: &str, title: &str, sub: &str, active: bool) -> bool {
    let h = if sub.is_empty() { 36.0 } else { 48.0 };
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), h), Sense::hover());
    let hit = ui.interact(r, ui.id().with(id), Sense::click());
    if hit.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let p = ui.painter();
    if active {
        p.rect_filled(r, 6.0, NAV_SELECTED);
    } else if hit.hovered() {
        p.rect_filled(r, 6.0, CONTROL_HOVER);
    }
    paint_icon(p, Rect::from_center_size(Pos2::new(r.left() + 20.0, r.center().y), Vec2::splat(16.0)), icon, if active { ACCENT } else { MUTED });
    let room = r.width() - 76.0;
    let x = r.left() + 40.0;
    let font = if active { semibold(14.0) } else { FontId::proportional(14.0) };
    if sub.is_empty() {
        text_fit(p, Pos2::new(x, r.center().y), Align2::LEFT_CENTER, title, font, TEXT, room);
    } else {
        text_fit(p, Pos2::new(x, r.center().y - 9.0), Align2::LEFT_CENTER, title, font, TEXT, room);
        text_fit(p, Pos2::new(x, r.center().y + 10.0), Align2::LEFT_CENTER, sub, FontId::proportional(12.5), DIM, room);
    }
    if active {
        paint_icon(p, Rect::from_center_size(Pos2::new(r.right() - 18.0, r.center().y), Vec2::splat(15.0)), "check", ACCENT);
    }
    hit.clicked()
}

impl JarvisApp {
    fn models_call(&self, tag: &str, body: Value) {
        if let Some(backend) = &self.backend {
            backend.models(tag, body);
        }
    }

    pub(super) fn load_models(&self) {
        self.models_call("load", Value::Null);
    }

    pub(super) fn on_models(&mut self, tag: &str, value: Value) {
        let before = self.models.data.as_ref().map(|d| d.selected.clone());
        if value.get("connections").is_some() {
            if let Ok(data) = serde_json::from_value::<Snapshot>(value.clone()) {
                self.models.data = Some(data);
            }
        }
        let (op, id) = tag.split_once(':').unwrap_or((tag, ""));
        let ok = value["ok"].as_bool().unwrap_or(false);
        let detail = value["detail"].as_str().unwrap_or("").to_string();
        match op {
            "load" | "" => {}
            "check" => {
                self.models.checking.retain(|c| c != id);
                self.models.status.insert(id.into(), (ok, detail));
            }
            "form" => {
                self.models.saving = false;
                if ok {
                    self.models.form = None;
                    let saved = value["id"].as_str().unwrap_or("").to_string();
                    self.models.status.remove(&saved);
                    self.toast("Подключение сохранено");
                    if self.models.conn(&saved).is_some_and(|c| c.ready) {
                        self.check_model(&saved);
                    }
                } else if let Some(form) = self.models.form.as_mut() {
                    form.error = detail;
                }
            }
            "key" => {
                if ok {
                    self.models.keys.remove(id);
                    self.check_model(id);
                } else {
                    self.models.status.insert(id.into(), (false, detail));
                }
            }
            "select" => {
                if ok {
                    let name = self.models.current().map(|c| c.label.clone()).unwrap_or_else(|| "локальная модель".into());
                    self.toast(if self.busy { format!("{name}: со следующего сообщения") } else { format!("Модель: {name}") });
                } else if value["need_consent"].as_bool() == Some(true) {
                    self.models.consent = Some((id.into(), String::new()));
                } else {
                    self.toast(format!("Не удалось сменить модель: {detail}"));
                }
            }
            _ => {
                if !ok {
                    self.toast(format!("Не удалось сохранить: {detail}"));
                } else if before.is_some_and(|b| b != LOCAL) && self.models.current().is_none() {
                    self.toast("Снова отвечает локальная модель");
                }
            }
        }
    }

    fn check_model(&mut self, id: &str) {
        if self.models.checking.iter().any(|c| c == id) {
            return;
        }
        self.models.status.remove(id);
        self.models.checking.push(id.into());
        self.models_call(&format!("check:{id}"), json!({"op": "check", "id": id}));
    }

    fn choose_model(&mut self, id: &str, model: &str) {
        self.models.menu = false;
        if let Some(c) = self.models.conn(id) {
            if !c.ready {
                self.open_model_settings();
                self.toast("Сначала вставьте ключ API");
                return;
            }
            if !c.consented {
                self.models.consent = Some((id.into(), model.into()));
                return;
            }
        }
        self.send_choice(id, model, false);
    }

    fn send_choice(&self, id: &str, model: &str, consent: bool) {
        self.models_call(&format!("select:{id}"), json!({"op": "select", "id": id, "model": model, "consent": consent}));
    }

    fn open_model_settings(&mut self) {
        self.models.menu = false;
        self.set_page("settings");
    }

    /// Пояснение рядом с переключателем.
    pub(super) fn model_subtitle(&self) -> String {
        let web = crate::i18n::tr(web_label(&self.web_mode)).to_lowercase();
        match self.models.current() {
            Some(_) if self.web_mode == "offline" && !self.models.current().is_some_and(|c| c.base_url.starts_with("http://")) => {
                "Сеть выключена: отвечает локальная модель".into()
            }
            Some(c) if self.private_mode => format!("Приватный режим: {} получает запрос без истории", c.name),
            None if self.private_mode => "Приватный режим: история не сохраняется".into(),
            _ if self.demo => "Демонстрационный режим".into(),
            Some(c) if !c.tools => format!("Только текст · Веб: {web}"),
            Some(c) => format!("Данные уходят в {} · Веб: {web}", c.name),
            None if self.local_text_only() => format!("Только текст · Веб: {web}"),
            None => format!("Веб: {web}"),
        }
    }

    /// Кнопка текущей модели и выпадающий список. Возвращает занятую ширину.
    pub(super) fn paint_model_switch(&mut self, ui: &mut egui::Ui, at: Pos2, room: f32) -> f32 {
        let (title, cloud) = match self.models.current() {
            Some(c) => (c.label.clone(), true),
            None => ("Локальная модель".to_string(), false),
        };
        let font = FontId::proportional(14.0);
        let w = (widgets::text_width(ui, &title, font.clone()) + 66.0).ceil().min(room.clamp(110.0, 300.0));
        let r = Rect::from_min_size(Pos2::new(at.x, (at.y - SWITCH_H * 0.5).round()), Vec2::new(w, SWITCH_H));
        let hit = ui.interact(r, ui.id().with("model-switch"), Sense::click());
        let hit = if self.models.menu { hit } else { hit.tr_tip("Сменить модель. История чата сохранится") };
        if hit.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let open = self.models.menu;
        let p = ui.painter().clone();
        let fill = if open || hit.hovered() { CONTROL_HOVER } else { CONTROL };
        let edge = if open { BORDER_ACTIVE } else if hit.hovered() { BORDER_HOVER } else { BORDER };
        p.rect(r, 8.0, fill, Stroke::new(1.0_f32, edge), egui::StrokeKind::Inside);
        paint_icon(&p, Rect::from_center_size(Pos2::new(r.left() + 19.0, r.center().y), Vec2::splat(16.0)), if cloud { "globe" } else { "cpu" }, ACCENT);
        text_fit(&p, Pos2::new(r.left() + 36.0, r.center().y), Align2::LEFT_CENTER, &title, font, TEXT, w - 64.0);
        let c = Pos2::new(r.right() - 16.0, r.center().y);
        let d = if open { -1.0 } else { 1.0 };
        p.add(egui::Shape::line(vec![c + Vec2::new(-4.5, -2.2 * d), c + Vec2::new(0.0, 2.2 * d), c + Vec2::new(4.5, -2.2 * d)], Stroke::new(1.5_f32, MUTED)));
        if hit.clicked() {
            self.models.menu = !open;
            if !open {
                self.load_models();
            }
        }
        if self.models.menu {
            self.paint_model_menu(ui.ctx(), r, hit.clicked());
        }
        w
    }

    fn paint_model_menu(&mut self, ctx: &egui::Context, anchor: Rect, just_opened: bool) {
        let data = self.models.data.clone();
        let mut local = self.selected_model_label();
        if self.local_text_only() {
            local = format!("{} · {local}", crate::i18n::tr("только текст"));
        }
        let max_h = (ctx.screen_rect().bottom() - anchor.bottom() - 90.0).clamp(120.0, 460.0);
        let mut pick: Option<(String, String)> = None;
        let mut settings = false;
        let area = egui::Area::new(egui::Id::new("model-menu"))
            .order(egui::Order::Foreground)
            .fixed_pos(Pos2::new(anchor.left(), anchor.bottom() + 6.0))
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(POPUP)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .corner_radius(10)
                    .shadow(widgets::shadow())
                    .inner_margin(egui::Margin::same(6))
                    .show(ui, |ui| {
                        ui.set_width(320.0);
                        ui.spacing_mut().item_spacing.y = 2.0;
                        let selected = data.as_ref().map(|d| d.selected.as_str()).unwrap_or(LOCAL);
                        egui::ScrollArea::vertical().id_salt("model-menu-scroll").max_height(max_h).auto_shrink([false, true]).show(ui, |ui| {
                            if menu_row(ui, "local", "cpu", "Локальная модель", &local, selected == LOCAL) {
                                pick = Some((LOCAL.into(), String::new()));
                            }
                            let Some(data) = &data else {
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    ui.add_space(12.0);
                                    hint(ui, if self.demo { "В демо-режиме облачные модели отключены" } else { "Список моделей пока недоступен" });
                                });
                                ui.add_space(6.0);
                                return;
                            };
                            for c in &data.connections {
                                let active = selected == c.id;
                                if !c.ready {
                                    if menu_row(ui, &c.id, "globe", &c.name, "Нужен ключ API · открыть настройки", false) {
                                        pick = Some((c.id.clone(), String::new()));
                                    }
                                } else if c.preset {
                                    ui.add_space(6.0);
                                    ui.horizontal(|ui| {
                                        ui.add_space(12.0);
                                        label(ui, &c.name, 12.5, DIM);
                                    });
                                    for m in self.models.provider(&c.provider).models {
                                        let sub = about(&Conn { context: m.context, tools: m.tools, ..Default::default() });
                                        if menu_row(ui, &format!("{}:{}", c.id, m.id), "globe", &m.title, &sub, active && c.model == m.id) {
                                            pick = Some((c.id.clone(), m.id.clone()));
                                        }
                                    }
                                } else if menu_row(ui, &c.id, "globe", &c.label, &about(c), active) {
                                    pick = Some((c.id.clone(), String::new()));
                                }
                            }
                        });
                        ui.add_space(4.0);
                        divider(ui);
                        ui.add_space(4.0);
                        settings = menu_row(ui, "settings", "gear", "Настроить модели…", "", false);
                    });
            });
        if let Some((id, model)) = pick {
            self.choose_model(&id, &model);
        } else if settings {
            self.open_model_settings();
        } else if !just_opened {
            let outside = ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !area.response.rect.contains(p) && !anchor.contains(p)));
            if outside {
                self.models.menu = false;
            }
        }
    }

    pub(super) fn paint_model_dialogs(&mut self, ui: &mut egui::Ui, rect: Rect) {
        if let Some((id, model)) = self.models.consent.clone() {
            let Some(c) = self.models.conn(&id).cloned() else {
                self.models.consent = None;
                return;
            };
            let out = widgets::dialog(
                ui,
                rect,
                "model-consent",
                540.0,
                &format!("Отправлять данные в {}?", c.name),
                &[("Разрешить", ButtonKind::Primary), ("Отмена", ButtonKind::Ghost)],
                |ui| {
                    let (lead, rest) = c.consent_text.split_once("\n\n").unwrap_or((&c.consent_text, ""));
                    label(ui, lead, 15.0, BODY);
                    if !rest.is_empty() {
                        widgets::inset(ui, FIELD, CARD_BORDER, |ui| {
                            label(ui, rest, 14.0, MUTED);
                        });
                    }
                },
            );
            match out.action {
                Some(0) => {
                    self.models.consent = None;
                    self.send_choice(&id, &model, true);
                }
                Some(_) => self.models.consent = None,
                None => {}
            }
        }
        if let Some(id) = self.models.remove.clone() {
            let Some(c) = self.models.conn(&id).cloned() else {
                self.models.remove = None;
                return;
            };
            let (title, text) = if c.preset {
                ("Удалить ключ?", format!("Ключ {} будет удалён с этого компьютера.", c.name))
            } else {
                ("Удалить подключение?", format!("Подключение «{}» и его ключ будут удалены.", c.label))
            };
            let out = widgets::dialog(ui, rect, "model-remove", 460.0, title, &[("Удалить", ButtonKind::Danger), ("Отмена", ButtonKind::Ghost)], |ui| {
                label(ui, text, 15.0, BODY);
            });
            match out.action {
                Some(0) => {
                    self.models.remove = None;
                    self.models.status.remove(&id);
                    if self.models.form.as_ref().is_some_and(|f| f.id == id) {
                        self.models.form = None;
                    }
                    self.models_call("delete", json!({"op": "delete", "id": id}));
                }
                Some(_) => self.models.remove = None,
                None => {}
            }
        }
    }

    pub(super) fn paint_models_card(&mut self, ui: &mut egui::Ui) {
        card(ui, |ui| {
            let intro = "Переключаться между моделями можно в шапке чата. Если облачная модель не ответит, ответит локальная.";
            let Some(data) = self.models.data.clone() else {
                section(ui, "Модели", intro);
                if self.demo {
                    banner(ui, ACCENT, "", "В демонстрационном режиме облачные модели недоступны.");
                } else if widgets::banner_with(ui, WARN, "", "Список моделей не загружен: нет связи с ядром помощника.", Some("Повторить")) {
                    self.load_models();
                }
                return;
            };
            if section_with(ui, "Модели", intro, "Добавить подключение") {
                let mut form = Form::default();
                form.apply(&self.models.provider("openrouter"));
                self.models.form = Some(form);
            }
            if self.models.form.as_ref().is_some_and(|f| f.id.is_empty()) {
                self.paint_model_form(ui, &data);
            }
            let local = self.selected_model_label();
            let on_local = data.selected == LOCAL;
            let w = if on_local { 0.0 } else { button_width(ui, "Выбрать") };
            let clicked = split_row(
                ui,
                w,
                |ui| {
                    meta_row(ui, |ui| {
                        strong(ui, "Локальная модель", 15.0);
                        if on_local {
                            pill(ui, "Выбрана", OK);
                        }
                        if self.local_text_only() {
                            pill(ui, "Только чат", WARN);
                        }
                    });
                    hint(ui, format!("{local} · работает на этом компьютере, файл меняется в разделе «Сервис»"));
                },
                |ui| !on_local && ghost_button(ui, "Выбрать").clicked(),
            );
            if clicked {
                self.choose_model(LOCAL, "");
            }
            for c in &data.connections {
                divider(ui);
                ui.push_id(&c.id, |ui| self.paint_conn(ui, c, &data));
            }
            hint(ui, "Ключи шифруются средствами Windows и доступны только вашей учётной записи. После сохранения ключ не показывается.");
        });
    }

    fn paint_conn(&mut self, ui: &mut egui::Ui, c: &Conn, data: &Snapshot) {
        let active = data.selected == c.id;
        let provider = self.models.provider(&c.provider);
        let checking = self.models.checking.contains(&c.id);
        let mut buttons: Vec<&str> = Vec::new();
        if c.ready && !active {
            buttons.push("Выбрать");
        }
        if c.ready {
            buttons.push("Проверить");
        }
        if !c.preset {
            buttons.push("Изменить");
        }
        if !c.preset || c.has_key {
            buttons.push(if c.preset { "Удалить ключ" } else { "Удалить" });
        } else if !provider.key_url.is_empty() {
            buttons.push("Получить ключ");
        }
        let w = buttons_width(ui, &buttons);
        let pressed = split_row(
            ui,
            w,
            |ui| {
                meta_row(ui, |ui| {
                    strong(ui, if c.preset { &c.name } else { &c.label }, 15.0);
                    if active {
                        pill(ui, "Выбрана", OK);
                    } else if !c.ready {
                        pill(ui, "Нужен ключ", WARN);
                    } else if c.has_key {
                        pill(ui, "Ключ сохранён", DIM);
                    }
                });
                hint(ui, if c.preset {
                    match c.provider.as_str() {
                        "gemini" => format!("Есть бесплатный тариф · {}", about(c)),
                        _ => format!("Есть бесплатный тариф · {} с учётом лимита в минуту", tokens(c.context)),
                    }
                } else {
                    format!("{} · {}", host(&c.base_url), about(c))
                });
            },
            |ui| {
                let mut pressed = None;
                for b in &buttons {
                    let kind = if b.starts_with("Удалить") { ButtonKind::Danger } else { ButtonKind::Ghost };
                    let enabled = !(*b == "Проверить" && checking);
                    if button_ex(ui, b, kind, 0.0, enabled).clicked() {
                        pressed = Some(*b);
                    }
                }
                pressed
            },
        );
        match pressed {
            Some("Выбрать") => self.choose_model(&c.id, ""),
            Some("Проверить") => self.check_model(&c.id),
            Some("Изменить") => {
                self.models.form = Some(Form {
                    id: c.id.clone(),
                    provider: c.provider.clone(),
                    name: c.name.clone(),
                    base_url: c.base_url.clone(),
                    model: c.model.clone(),
                    context: c.context.to_string(),
                    tools: c.tools,
                    vision: c.vision,
                    has_key: c.has_key,
                    ..Default::default()
                });
            }
            Some("Получить ключ") => crate::markdown::open_http(&provider.key_url).unwrap_or_default(),
            Some(_) => self.models.remove = Some(c.id.clone()),
            None => {}
        }

        if c.preset {
            let mut next = c.model.clone();
            let mut save = false;
            let key = self.models.keys.entry(c.id.clone()).or_default();
            let mut state = (key, &mut next, &mut save);
            two_cols(
                ui,
                &mut state,
                |ui, (key, _, save)| {
                    setting(ui, "Ключ API", "", |ui| {
                        row(ui, |ui| {
                            let text = if c.has_key { "Заменить" } else { "Сохранить" };
                            let bw = button_width(ui, text);
                            let fw = ui.available_width() - bw - GAP_S;
                            let tip = if c.has_key { "Новый ключ для замены" } else { "Вставьте ключ" };
                            let r = widgets::secret_field(ui, &format!("key-{}", c.id), key, tip, fw);
                            let filled = !key.trim().is_empty();
                            if button_ex(ui, text, if c.has_key { ButtonKind::Ghost } else { ButtonKind::Primary }, 0.0, filled).clicked() || (filled && submitted(ui, &r)) {
                                **save = true;
                            }
                        });
                    });
                },
                |ui, (_, next, _)| {
                    let title = provider.models.iter().find(|m| m.id == c.model).map(|m| m.title.as_str()).unwrap_or(&c.model);
                    setting(ui, "Модель", "", |ui| {
                        combo(ui, &format!("model-{}", c.id), title, |ui| {
                            for m in &provider.models {
                                combo_item(ui, *next, m.id.clone(), &m.title);
                            }
                        });
                    });
                },
            );
            if save {
                let key = self.models.keys.get(&c.id).cloned().unwrap_or_default();
                self.models.status.remove(&c.id);
                self.models_call(&format!("key:{}", c.id), json!({"op": "save", "id": c.id, "model": next, "key": key.trim()}));
            } else if next != c.model {
                self.models.status.remove(&c.id);
                self.models_call("save", json!({"op": "save", "id": c.id, "model": next}));
            }
        } else if self.models.form.as_ref().is_some_and(|f| f.id == c.id) {
            self.paint_model_form(ui, data);
        }

        if self.models.checking.contains(&c.id) {
            meta_row(ui, |ui| {
                ui.add(egui::Spinner::new().size(16.0).color(ACCENT));
                hint(ui, "Проверяю подключение…");
            });
        } else if let Some((ok, text)) = self.models.status.get(&c.id) {
            banner(ui, if *ok { OK } else { ERR }, "", text);
        }
    }

    fn paint_model_form(&mut self, ui: &mut egui::Ui, data: &Snapshot) {
        let Some(mut form) = self.models.form.take() else { return };
        let provider = self.models.provider(&form.provider);
        let mut save = false;
        let mut cancel = false;
        let saving = self.models.saving;
        widgets::inset(ui, mix(CARD, CONTROL, 0.5), BORDER, |ui| {
            ui.spacing_mut().item_spacing.y = GAP_M;
            strong(ui, if form.id.is_empty() { "Новое подключение" } else { "Изменение подключения" }, 15.0);
            if form.id.is_empty() {
                let options: Vec<(&str, &str)> = data.providers.iter().filter(|p| !p.preset).map(|p| (p.id.as_str(), p.title.as_str())).collect();
                if let Some((id, _)) = choice(ui, &form.provider, &options) {
                    if id != form.provider {
                        form.apply(&self.models.provider(id));
                    }
                }
            }
            two_cols(
                ui,
                &mut form,
                |ui, f| setting(ui, "Название", "", |ui| {
                    let tip = if f.provider == "custom" { "Например, Мой сервер" } else { provider.title.as_str() };
                    field(ui, "mf-name", &mut f.name, tip, 0.0);
                }),
                |ui, f| setting(ui, "Адрес API (OpenAI-совместимый)", "", |ui| {
                    field(ui, "mf-url", &mut f.base_url, "https://example.com/v1", 0.0);
                }),
            );
            two_cols(
                ui,
                &mut form,
                |ui, f| setting(ui, "Модель", "", |ui| {
                    field(ui, "mf-model", &mut f.model, "Идентификатор модели", 0.0);
                    if provider.models.len() > 1 {
                        meta_row(ui, |ui| {
                            for m in &provider.models {
                                if ui.link(RichText::new(&m.id).size(13.0)).clicked() {
                                    f.pick(m);
                                }
                            }
                        });
                    }
                }),
                |ui, f| setting(ui, "Окно контекста, токенов", "", |ui| {
                    field(ui, "mf-ctx", &mut f.context, "32768", 0.0);
                }),
            );
            setting(ui, "Ключ API", "", |ui| {
                row(ui, |ui| {
                    let link = !provider.key_url.is_empty();
                    let fw = ui.available_width() - if link { button_width(ui, "Получить ключ") + GAP_S } else { 0.0 };
                    let tip = if form.has_key {
                        "Ключ сохранён. Оставьте пустым, чтобы не менять"
                    } else if form.provider == "custom" {
                        "Можно оставить пустым, если сервер не требует ключ"
                    } else {
                        "Вставьте ключ"
                    };
                    let r = widgets::secret_field(ui, "mf-key", &mut form.key, tip, fw);
                    save |= submitted(ui, &r);
                    if link && ghost_button(ui, "Получить ключ").clicked() {
                        let _ = crate::markdown::open_http(&provider.key_url);
                    }
                });
            });
            two_cols(
                ui,
                &mut form,
                |ui, f| {
                    toggle_row(ui, &mut f.tools, "Вызов инструментов", "Без него модель отвечает только текстом");
                },
                |ui, f| {
                    toggle_row(ui, &mut f.vision, "Понимает изображения", "Получает изображения из чата и снимки окон, которые вы просите осмотреть");
                },
            );
            if !form.error.is_empty() {
                banner(ui, ERR, "", &form.error);
            }
            wrap_row(ui, |ui| {
                save |= button_ex(ui, if saving { "Сохраняю…" } else { "Сохранить" }, ButtonKind::Primary, 0.0, !saving).clicked();
                cancel = ghost_button(ui, "Отмена").clicked();
            });
        });
        if cancel {
            return;
        }
        if save && !saving {
            let digits: String = form.context.chars().filter(|c| !c.is_whitespace() && *c != '_').collect();
            match digits.parse::<u64>() {
                Ok(context) if context > 0 => {
                    form.error.clear();
                    self.models.saving = true;
                    self.models_call("form", json!({
                        "op": "save", "id": form.id, "provider": form.provider, "name": form.name.trim(),
                        "base_url": form.base_url.trim(), "model": form.model.trim(), "context": context,
                        "key": form.key.trim(), "tools": form.tools, "vision": form.vision,
                    }));
                }
                _ => form.error = "Окно контекста задаётся числом токенов".into(),
            }
        }
        self.models.form = Some(form);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_keys() {
        assert!(looks_like_key(&format!("вот ключ gsk_{}", "a1".repeat(20))));
        assert!(looks_like_key(&format!("sk-or-v1-{}", "0f".repeat(20))));
        assert!(!looks_like_key("открой task-list и sk-learn"));
    }

    #[test]
    fn reads_snapshot() {
        let v = json!({"ok": true, "selected": "groq", "connections": [{"id": "groq", "label": "G", "context": 8000, "tools": true}], "providers": []});
        let m = Models { data: serde_json::from_value(v).ok(), ..Default::default() };
        assert_eq!(about(m.current().unwrap()), "8 тыс. токенов · с инструментами");
    }
}
