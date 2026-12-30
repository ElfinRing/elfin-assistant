//! Раздел «Навыки»: создание с предпросмотром, запуск, подключение и удаление.

use std::sync::mpsc::{channel, Receiver, Sender};

use serde_json::{json, Value};

use super::*;
use crate::i18n::{fmt, raw, tr};
use crate::skills::{self, SkillItem};

#[derive(Default)]
struct Form {
    name: String,
    task: String,
    error: String,
    focus: bool,
}

pub(super) struct SkillsPage {
    items: Vec<SkillItem>,
    loaded: bool,
    loading: bool,
    /// Раздел открыт: при каждом входе список перечитывается.
    shown: bool,
    offline: String,
    form: Option<Form>,
    proposal: Option<(String, SkillItem)>,
    /// Операция, ответа на которую ждём.
    pending: &'static str,
    remove: String,
    lang: String,
    channel: (Sender<(&'static str, Value)>, Receiver<(&'static str, Value)>),
}

impl Default for SkillsPage {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            loaded: false,
            loading: false,
            shown: false,
            offline: String::new(),
            form: None,
            proposal: None,
            pending: "",
            remove: String::new(),
            lang: String::new(),
            channel: channel(),
        }
    }
}

impl SkillsPage {
    fn send(&self, op: &'static str, mut body: Value, ctx: Option<egui::Context>) {
        body["op"] = json!(op);
        let tx = self.channel.0.clone();
        let wait = match op {
            "propose" => 480,
            "save" => 180,
            _ => 20,
        };
        std::thread::spawn(move || {
            let value = crate::backend::bridge_post_timeout("/v1/skill", body, wait).unwrap_or_else(|e| json!({"ok": false, "detail": e}));
            let _ = tx.send((op, value));
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        });
    }

    /// Применяет ответ ядра и возвращает текст уведомления.
    fn apply(&mut self, op: &str, value: &Value) -> Option<String> {
        let ok = value["ok"].as_bool().unwrap_or(false);
        let detail = widgets::capitalize(value["detail"].as_str().unwrap_or(""));
        if let Some(items) = skills::parse_list(value) {
            self.items = items;
            self.loaded = true;
            self.offline.clear();
        }
        if op == "list" {
            self.loading = false;
            if !ok {
                self.offline = detail;
            }
            return None;
        }
        if op == "discard" {
            return None;
        }
        self.pending = "";
        if !ok {
            if op == "save" {
                self.proposal = None;
            }
            match self.form.as_mut() {
                Some(form) if op == "propose" || op == "save" => {
                    form.error = detail;
                    return None;
                }
                _ => return Some(detail),
            }
        }
        match op {
            "propose" => {
                let token = value["token"].as_str().unwrap_or("").to_string();
                if let Ok(skill) = serde_json::from_value::<SkillItem>(value["skill"].clone()) {
                    self.proposal = Some((token, skill));
                }
                None
            }
            "save" => {
                self.proposal = None;
                self.form = None;
                Some("Навык сохранён и подключён.".into())
            }
            "enable" => Some("Навык подключён.".into()),
            "disable" => Some("Навык отключён.".into()),
            "delete" => Some("Навык удалён.".into()),
            _ => None,
        }
    }
}

fn details(ui: &mut egui::Ui, skill: &SkillItem) {
    if !skill.phrases.is_empty() {
        let text = fmt("Фразы вызова: {0}", &[&skill.phrases.join("; ")]);
        raw(|| hint(ui, text));
    }
    for p in &skill.params {
        let mut text = fmt("Параметр {0}: {1}", &[&format!("{{{}}}", p.name), &p.description]);
        if !p.default.is_empty() {
            text.push_str(&format!(" ({})", p.default));
        }
        raw(|| hint(ui, text));
    }
    widgets::inset(ui, FIELD, CARD_BORDER, |ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        for (i, step) in skill.lines.iter().enumerate() {
            raw(|| label(ui, format!("{}. {}", i + 1, step.line), 14.0, BODY));
            if step.risky {
                label(ui, "Спросит подтверждение при выполнении", 12.5, WARN);
            }
        }
    });
}

impl JarvisApp {
    pub(super) fn load_skills(&mut self) {
        if self.demo {
            self.skills.items = skills::demo();
            self.skills.loaded = true;
            return;
        }
        if !self.skills.loading {
            self.skills.loading = true;
            self.skills.lang = crate::i18n::current();
            self.skills.send("list", json!({}), None);
        }
    }

    pub(super) fn poll_skills(&mut self) {
        if self.page != "skills" {
            self.skills.shown = false;
        }
        while let Ok((op, value)) = self.skills.channel.1.try_recv() {
            if let Some(text) = self.skills.apply(op, &value) {
                if !text.is_empty() {
                    self.toast(text);
                }
            }
        }
    }

    fn skill_op(&mut self, ui: &egui::Ui, op: &'static str, mut body: Value) {
        if self.demo {
            let id = body["id"].as_str().unwrap_or("").to_string();
            match op {
                "delete" => self.skills.items.retain(|s| s.id != id),
                "enable" | "disable" => self.skills.items.iter_mut().filter(|s| s.id == id).for_each(|s| s.enabled = op == "enable"),
                _ => {
                    if let Some(form) = self.skills.form.as_mut() {
                        form.error = "В демонстрационном режиме навыки не создаются.".into();
                    }
                }
            }
            return;
        }
        body["private"] = json!(self.private_mode);
        if op != "discard" {
            self.skills.pending = op;
        }
        self.skills.send(op, body, Some(ui.ctx().clone()));
    }

    pub(super) fn paint_skills(&mut self, ui: &mut egui::Ui, body: Rect) {
        if !self.skills.shown || (!self.demo && self.skills.lang != crate::i18n::current()) {
            self.skills.shown = true;
            self.load_skills();
        }
        if self.skills.loading {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
        }
        page(ui, body, |ui| {
            let idle = self.skills.pending.is_empty();
            let can_add = self.skills.form.is_none() && idle;
            if page_header_with(
                ui,
                "Навыки",
                "Свои цепочки действий. Подключённый навык Элфин выполняет, когда получает подходящую просьбу.",
                Some(("Создать навык", ButtonKind::Primary, can_add)),
            ) {
                self.skills.form = Some(Form { focus: true, ..Default::default() });
            }
            scroll(ui, "skills-scroll", |ui| {
                if !self.skills.offline.is_empty() && widgets::banner_with(ui, ERR, "Не удалось получить список навыков", &self.skills.offline.clone(), Some("Повторить")) {
                    self.load_skills();
                }
                if self.skills.proposal.is_some() {
                    self.paint_skill_proposal(ui);
                } else if self.skills.form.is_some() {
                    self.paint_skill_form(ui);
                }
                if self.skills.items.is_empty() {
                    if self.skills.loaded && self.skills.form.is_none() {
                        empty_state(ui, "cube", "Навыков пока нет", "Нажмите «Создать навык» или скажите «Разработай навык…» и опишите, что он должен делать.");
                    } else if self.skills.loading && !self.skills.loaded {
                        ui.add(egui::Spinner::new().size(18.0).color(ACCENT));
                    }
                }
                for skill in self.skills.items.clone() {
                    ui.push_id(&skill.id, |ui| self.paint_skill(ui, &skill, idle));
                }
            });
        });
    }

    fn paint_skill_form(&mut self, ui: &mut egui::Ui) {
        let waiting = self.skills.pending == "propose";
        let private = self.private_mode;
        let (mut go, mut close) = (false, false);
        let Some(form) = self.skills.form.as_mut() else { return };
        card(ui, |ui| {
            section(ui, "Новый навык", "Опишите задачу своими словами. Элфин составит шаги и покажет их до сохранения.");
            if private {
                banner(ui, WARN, "", "В приватном режиме навыки не создаются.");
            }
            ui.add_enabled_ui(!waiting, |ui| {
                hint(ui, "Что должен делать навык");
                egui::Frame::NONE
                    .fill(FIELD)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .corner_radius(widgets::RADIUS)
                    .inner_margin(egui::Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        let edit = ui.add(
                            egui::TextEdit::multiline(&mut form.task)
                                .id(egui::Id::new("skill-task"))
                                .hint_text(RichText::new(tr("Например: открыть блокнот, поставить громкость 20 и таймер на 25 минут")).color(DIM))
                                .font(FontId::proportional(14.0))
                                .text_color(TEXT)
                                .frame(false)
                                .char_limit(3000)
                                .desired_rows(3)
                                .desired_width(f32::INFINITY),
                        );
                        if std::mem::take(&mut form.focus) {
                            edit.request_focus();
                        }
                    });
                hint(ui, "Название (необязательно)");
                let name = field(ui, "skill-name", &mut form.name, "Элфин подберёт сам", 0.0);
                go = submitted(ui, &name) && !form.task.trim().is_empty() && !private;
            });
            if !form.error.is_empty() {
                banner(ui, ERR, "Навык не создан", &form.error);
            }
            row(ui, |ui| {
                if waiting {
                    ui.add(egui::Spinner::new().size(18.0).color(ACCENT));
                    label(ui, "Составляю шаги навыка…", 14.0, MUTED);
                } else {
                    go |= button_ex(ui, "Составить навык", ButtonKind::Primary, 0.0, !form.task.trim().is_empty() && !private).clicked();
                    close = ghost_button(ui, "Отмена").clicked();
                }
            });
        });
        if close {
            self.skills.form = None;
        } else if go {
            let body = json!({"task": form.task.trim(), "name": form.name.trim()});
            if models::looks_like_key(&form.task) || models::looks_like_key(&form.name) {
                form.error = "Похоже на ключ API. Навыки с ключами не сохраняются.".into();
                return;
            }
            form.error.clear();
            self.skill_op(ui, "propose", body);
        }
    }

    fn paint_skill_proposal(&mut self, ui: &mut egui::Ui) {
        let Some((token, skill)) = self.skills.proposal.clone() else { return };
        let saving = self.skills.pending == "save";
        let mut picked = 0;
        card(ui, |ui| {
            section(ui, "Проверьте навык", "Навык сохранится и подключится только после подтверждения.");
            raw(|| {
                strong(ui, &skill.name, 16.0);
                label(ui, &skill.description, 14.0, MUTED);
            });
            details(ui, &skill);
            row(ui, |ui| {
                if saving {
                    ui.add(egui::Spinner::new().size(18.0).color(ACCENT));
                    label(ui, if skill.risky { "Жду проверки владельца…" } else { "Сохраняю…" }, 14.0, MUTED);
                    return;
                }
                if primary_button(ui, "Сохранить и подключить").clicked() {
                    picked = 1;
                }
                if ghost_button(ui, "Изменить описание").clicked() {
                    picked = 2;
                }
                if ghost_button(ui, "Отмена").clicked() {
                    picked = 3;
                }
            });
        });
        match picked {
            1 => self.skill_op(ui, "save", json!({"token": token})),
            2 | 3 => {
                self.skill_op(ui, "discard", json!({"token": token}));
                self.skills.proposal = None;
                if picked == 3 {
                    self.skills.form = None;
                }
            }
            _ => {}
        }
    }

    fn paint_skill(&mut self, ui: &mut egui::Ui, skill: &SkillItem, idle: bool) {
        let mut picked = "";
        let asking = self.skills.remove == skill.id;
        item_card(ui, |ui| {
            let toggle = if skill.enabled { "Отключить" } else { "Подключить" };
            let mut names = vec![toggle, "Удалить"];
            if skill.enabled {
                names.insert(0, "Запустить");
            }
            let w = buttons_width(ui, &names);
            picked = split_row(
                ui,
                w,
                |ui| {
                    raw(|| {
                        strong(ui, &skill.name, 16.0);
                        label(ui, &skill.description, 14.0, MUTED);
                    });
                    ui.add_space(2.0);
                    meta_row(ui, |ui| {
                        if skill.enabled {
                            pill(ui, "Подключён", OK);
                        } else {
                            pill(ui, "Отключён", DIM);
                        }
                        if skill.runs > 0 {
                            let text = fmt("Запусков: {0}", &[&skill.runs.to_string()]);
                            raw(|| hint(ui, text));
                        }
                    });
                },
                |ui| {
                    let mut picked = "";
                    if skill.enabled && button_ex(ui, "Запустить", ButtonKind::Primary, 0.0, idle).clicked() {
                        picked = "run";
                    }
                    let kind = if skill.enabled { ButtonKind::Ghost } else { ButtonKind::Primary };
                    if button_ex(ui, toggle, kind, 0.0, idle).clicked() {
                        picked = if skill.enabled { "disable" } else { "enable" };
                    }
                    if button_ex(ui, "Удалить", ButtonKind::Danger, 0.0, idle).clicked() {
                        picked = "ask";
                    }
                    picked
                },
            );
            if asking {
                widgets::inset(ui, FIELD, ERR, |ui| {
                    label(ui, "Удалить этот навык насовсем?", 14.0, TEXT);
                    row(ui, |ui| {
                        if danger_button(ui, "Да, удалить").clicked() {
                            picked = "delete";
                        }
                        if ghost_button(ui, "Отмена").clicked() {
                            picked = "keep";
                        }
                    });
                });
            }
            details(ui, skill);
        });
        match picked {
            "" => {}
            "ask" => self.skills.remove = skill.id.clone(),
            "keep" => self.skills.remove.clear(),
            "run" => {
                let command = fmt("Запусти навык «{0}»", &[&skill.name]);
                self.set_page("chat");
                if skill.needs_input() {
                    self.draft = format!("{command} ");
                    let names: Vec<&str> = skill.params.iter().filter(|p| p.default.is_empty()).map(|p| p.description.as_str()).collect();
                    self.toast(fmt("Допишите в сообщении: {0}", &[&names.join(", ")]));
                } else {
                    self.submit_text(command);
                }
            }
            op => {
                self.skills.remove.clear();
                self.skill_op(ui, op, json!({"id": skill.id}));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proposal_flow() {
        let mut page = SkillsPage { form: Some(Form::default()), pending: "propose", ..Default::default() };
        assert!(page.apply("propose", &json!({"ok": false, "detail": "нет шагов", "items": []})).is_none());
        assert_eq!(page.form.as_ref().unwrap().error, "Нет шагов");
        page.apply("propose", &json!({"ok": true, "token": "t", "skill": {"name": "A"}, "items": []}));
        assert_eq!(page.proposal.as_ref().unwrap().0, "t");
        assert!(page.items.is_empty());
        assert!(page.apply("save", &json!({"ok": true, "items": [{"id": "1", "name": "A", "enabled": true}]})).is_some());
        assert!(page.form.is_none() && page.proposal.is_none() && page.items.len() == 1);
        page.apply("list", &json!({"ok": false, "detail": "нет связи"}));
        assert!(!page.offline.is_empty() && page.items.len() == 1);
    }
}
