//! Несколько диалогов: переключение, сохранение и правая панель со списком чатов.

use super::*;
use crate::chats::{ChatStore, ContextMessage};

pub(super) const CHATS_W: f32 = 300.0;

/// Ширина списка чатов: в узком окне он сжимается, чтобы оставить место ленте.
pub(super) fn chats_width(body: f32) -> f32 {
    (body - 480.0).clamp(230.0, CHATS_W).round()
}
pub(super) const CHATS_BTN_W: f32 = 84.0;

/// Подсказка справа от иконки свёрнутого меню, чтобы не закрывать соседние пункты.
pub(super) fn nav_tip(ui: &egui::Ui, hit: &egui::Response, text: &str) {
    if !hit.hovered() {
        return;
    }
    let p = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("nav-tip")));
    let galley = p.layout_no_wrap(crate::i18n::tr(text), FontId::proportional(14.0), TEXT);
    let size = Vec2::new((galley.size().x + 20.0).ceil(), 28.0);
    let r = Rect::from_min_size(Pos2::new(hit.rect.right() + 18.0, (hit.rect.center().y - 14.0).round()), size);
    p.add(widgets::shadow().as_shape(r, 6.0));
    p.rect(r, 6.0, POPUP, Stroke::new(1.0_f32, BORDER), egui::StrokeKind::Inside);
    p.galley(r.center() - galley.size() * 0.5, galley, TEXT);
}

impl JarvisApp {
    fn chat_intro(&self) -> ChatLine {
        ChatLine::new(
            "system",
            if self.demo {
                "Демонстрационный режим. Внешние действия, сеть и модель отключены."
            } else {
                "Рабочий клиент. Ответ строится локальной моделью."
            },
        )
    }

    pub(super) fn init_chats(&mut self) {
        if self.demo {
            let _ = self.chats.update(&self.messages);
            if matches!(self.visual.as_str(), "chats" | "collapsed" | "private") {
                self.chats.seed(
                    vec![
                        self.chat_intro(),
                        ChatLine::new("user", "Подбери книги по истории космонавтики"),
                        ChatLine::new("assistant", "Начните с **«Ракеты и люди»** Бориса Чертока."),
                    ],
                    95,
                );
                self.chats.seed(
                    vec![
                        self.chat_intro(),
                        ChatLine::new("user", "План поездки в Казань на выходные"),
                        ChatLine::new("assistant", "В субботу — Кремль и улица Баумана, в воскресенье — Свияжск."),
                    ],
                    60 * 26,
                );
                self.chats.seed(
                    vec![
                        self.chat_intro(),
                        ChatLine::new("user", "Объясни разницу между TCP и UDP простыми словами"),
                        ChatLine::new("assistant", "TCP гарантирует доставку, UDP быстрее, но может терять пакеты."),
                    ],
                    60 * 24 * 4,
                );
                self.chats_open = true;
                self.nav_collapsed = self.visual == "collapsed";
                self.private_mode = self.visual == "private";
            }
            return;
        }
        crate::markdown::set_picture_store(self.root.join("runtime").join(crate::chats::ATTACHMENTS));
        self.chats = ChatStore::open_with(Some(self.root.join("runtime").join("chats")), self.private_mode);
        self.show_current_chat();
    }

    fn show_current_chat(&mut self) {
        self.leave_turn();
        self.chat_menu.reset();
        self.messages = self.chats.current().messages.clone();
        self.private_turn = false;
        if self.messages.is_empty() {
            self.messages.push(self.chat_intro());
            self.save_chat();
        }
        self.last_phrase = self.messages.iter().rev().find(|m| m.role == "user").map(|m| {
            let (text, pics) = crate::markdown::split_pictures(&m.text, false);
            if text.trim().is_empty() { pics.first().map(|p| p.name.clone()).unwrap_or_default() } else { text.into_owned() }
        }).unwrap_or_default();
        self.sync_context(true);
    }

    pub(super) fn sync_context(&self, push: bool) {
        if let Some(backend) = &self.backend {
            let chat = self.chats.current();
            backend.set_chat(&chat.id, &chat.context, chat.summary.as_ref(), self.private_mode, push);
        }
    }

    pub(super) fn store_summary(&mut self, id: &str, summary: serde_json::Value) {
        if let Err(err) = self.chats.set_summary(id, summary, self.private_mode || self.private_turn) {
            self.toast(format!("Не удалось сохранить сводку чата: {err}"));
        }
        if id == self.chats.active {
            self.sync_context(false);
        }
    }

    pub(super) fn save_chat(&mut self) {
        self.chats.private = self.private_mode;
        if self.private_mode || self.private_turn {
            let known = self.chats.current().messages.len();
            for line in self.messages.iter_mut().skip(known) {
                if !(known == 0 && line.role == "system") {
                    line.private = true;
                }
            }
        }
        if let Err(err) = self.chats.update(&self.messages) {
            self.toast(format!("Не удалось сохранить чат: {err}"));
        }
    }

    pub(super) fn store_context(&mut self, id: &str, history: Vec<ContextMessage>) {
        if let Err(err) = self.chats.set_context(id, history, self.private_mode || self.private_turn) {
            self.toast(format!("Не удалось сохранить контекст чата: {err}"));
        }
        if id == self.chats.active {
            self.sync_context(false);
        }
    }

    /// Пока идёт ответ, лента принадлежит текущему чату.
    fn chat_locked(&mut self) -> bool {
        let locked = !self.demo && (self.busy || !self.confirm_id.is_empty() || self.running_step().is_some());
        if locked {
            self.toast("Сначала дождитесь ответа или остановите его");
        }
        locked
    }

    fn new_chat(&mut self) {
        if self.chat_locked() {
            return;
        }
        self.save_chat();
        if !self.chats.current().is_empty() {
            self.chats.create();
            self.show_current_chat();
        }
    }

    fn open_chat(&mut self, id: &str) {
        if id == self.chats.active || self.chat_locked() {
            return;
        }
        self.save_chat();
        if self.chats.select(id) {
            self.show_current_chat();
        }
    }

    fn delete_chat(&mut self, id: &str) {
        let current = id == self.chats.active;
        if current && self.chat_locked() {
            return;
        }
        self.save_chat();
        match self.chats.delete(id) {
            Ok(()) if current => self.show_current_chat(),
            Ok(()) => {}
            Err(err) => self.toast(format!("Не удалось удалить чат: {err}")),
        }
    }

    /// Кнопка списка чатов в заголовке окна.
    pub(super) fn paint_chats_toggle(&mut self, ui: &mut egui::Ui, rect: Rect, mid: f32) {
        let r = Rect::from_min_size(Pos2::new(rect.right() - 138.0 - GAP_M - CHATS_BTN_W, mid - 15.0), Vec2::new(CHATS_BTN_W, 30.0));
        let tip = if self.chats_open { "Скрыть список чатов" } else { "Показать список чатов" };
        let hit = ui.interact(r, ui.id().with("chats-toggle"), Sense::click()).tr_tip(tip);
        if hit.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let p = ui.painter();
        if self.chats_open {
            p.rect_filled(r, 6.0, NAV_SELECTED);
        } else if hit.hovered() {
            p.rect_filled(r, 6.0, CARD);
        }
        let color = if self.chats_open { ACCENT } else if hit.hovered() { TEXT } else { MUTED };
        paint_icon(p, Rect::from_center_size(Pos2::new(r.left() + 19.0, r.center().y), Vec2::splat(16.0)), "history", color);
        p.tr_text(Pos2::new(r.left() + 35.0, r.center().y), Align2::LEFT_CENTER, "Чаты", FontId::proportional(14.0), if self.chats_open { TEXT } else { color });
        if hit.clicked() {
            self.chats_open = !self.chats_open;
        }
    }

    pub(super) fn paint_chats_panel(&mut self, ui: &mut egui::Ui, panel: Rect) {
        let p = ui.painter().clone();
        p.rect_filled(Rect::from_min_max(panel.min + Vec2::new(0.0, 1.0), panel.max), 0.0, SIDEBAR);
        p.vline(panel.left(), panel.y_range(), Stroke::new(1.0_f32, CARD_BORDER));
        let mut child = ui.new_child(egui::UiBuilder::new().id_salt("chats-panel").max_rect(panel));
        child.set_clip_rect(panel);
        let ui = &mut child;

        let head = panel.top() + 32.0;
        p.tr_text(Pos2::new(panel.left() + 20.0, head), Align2::LEFT_CENTER, "Чаты", semibold(widgets::FONT_SECTION), TEXT);
        let close = Rect::from_center_size(Pos2::new(panel.right() - 30.0, head), Vec2::splat(30.0));
        let hit = ui.interact(close, ui.id().with("chats-close"), Sense::click()).tr_tip("Скрыть список чатов");
        if hit.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            p.rect_filled(close, 6.0, CARD);
        }
        paint_icon(&p, Rect::from_center_size(close.center(), Vec2::splat(12.0)), "close", if hit.hovered() { TEXT } else { MUTED });
        if hit.clicked() {
            self.chats_open = false;
        }

        let focus_input = |ui: &egui::Ui| ui.memory_mut(|m| m.request_focus(egui::Id::new(("chat", "field"))));
        let add = Rect::from_min_size(Pos2::new(panel.left() + 12.0, panel.top() + 60.0), Vec2::new(panel.width() - 24.0, CONTROL_H));
        let hit = ui.interact(add, ui.id().with("chats-new"), Sense::click());
        widgets::paint_button(ui, add, &hit, "Новый чат", ButtonKind::Ghost, true);
        if hit.clicked() {
            self.new_chat();
            focus_input(ui);
        }

        let mut top = add.bottom() + GAP_M;
        if self.private_mode {
            let note = Rect::from_min_size(Pos2::new(add.left(), top), Vec2::new(add.width(), 52.0));
            p.rect(note, 6.0, mix(SIDEBAR, WARN, 0.08), Stroke::new(1.0_f32, mix(SIDEBAR, WARN, 0.35)), egui::StrokeKind::Inside);
            paint_icon(&p, Rect::from_center_size(Pos2::new(note.left() + 20.0, note.center().y), Vec2::splat(16.0)), "info", WARN);
            let room = note.width() - 48.0;
            text_fit(&p, Pos2::new(note.left() + 38.0, note.center().y - 9.0), Align2::LEFT_CENTER, "История не сохраняется", semibold(14.0), WARN, room);
            text_fit(&p, Pos2::new(note.left() + 38.0, note.center().y + 10.0), Align2::LEFT_CENTER, "Включён приватный режим", FontId::proportional(12.5), MUTED, room);
            top = note.bottom() + GAP_M;
        }
        let list = Rect::from_min_max(Pos2::new(panel.left() + 1.0, top), panel.max - Vec2::new(0.0, GAP_S));
        let mut l = ui.new_child(egui::UiBuilder::new().id_salt("chats-list").max_rect(list));
        l.set_clip_rect(list);
        let mut open = None;
        let mut remove = None;
        egui::ScrollArea::vertical().id_salt("chats-scroll").auto_shrink([false, false]).show(&mut l, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            for chat in &self.chats.chats {
                let (slot, _) = ui.allocate_exact_size(Vec2::new(list.width(), 58.0), Sense::hover());
                let row = slot.shrink2(Vec2::new(12.0, 0.0));
                let del = Rect::from_center_size(Pos2::new(row.right() - 22.0, row.center().y), Vec2::splat(30.0));
                let hit = ui.interact(row, ui.id().with(("chat", &chat.id)), Sense::click());
                let del_hit = ui.interact(del, ui.id().with(("chat-del", &chat.id)), Sense::click()).tr_tip("Удалить чат");
                let active = chat.id == self.chats.active;
                let hovered = hit.hovered() || del_hit.hovered();
                if hovered {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                let p = ui.painter();
                if active {
                    p.rect_filled(row, 6.0, NAV_SELECTED);
                    p.rect_filled(Rect::from_center_size(Pos2::new(row.left() + 1.5, row.center().y), Vec2::new(3.0, 20.0)), 1.5, ACCENT);
                } else if hovered {
                    p.rect_filled(row, 6.0, CARD);
                }
                let room = del.left() - row.left() - 14.0 - 6.0;
                let font = if active { semibold(15.0) } else { FontId::proportional(15.0) };
                crate::i18n::user_data(!self.demo && chat.title != crate::chats::NEW_TITLE, || text_fit(p, Pos2::new(row.left() + 14.0, row.center().y - 10.0), Align2::LEFT_CENTER, &chat.title, font, if active || hovered { TEXT } else { BODY }, room));
                text_fit(p, Pos2::new(row.left() + 14.0, row.center().y + 11.0), Align2::LEFT_CENTER, &chat.updated_label(), FontId::proportional(12.5), if active { MUTED } else { DIM }, room);
                if del_hit.hovered() {
                    p.rect_filled(del, 6.0, mix(CARD, ERR, 0.16));
                }
                let tone = if del_hit.hovered() { ERR } else if active || hovered { MUTED } else { DIM };
                paint_icon(p, Rect::from_center_size(del.center(), Vec2::splat(15.0)), "delete", tone);
                if del_hit.clicked() {
                    remove = Some(chat.id.clone());
                } else if hit.clicked() {
                    open = Some(chat.id.clone());
                }
            }
        });
        if let Some(id) = open {
            self.open_chat(&id);
            focus_input(ui);
        }
        if let Some(id) = remove {
            if id != self.chats.active || !self.chat_locked() {
                self.chat_delete = Some(id);
            }
        }
    }

    pub(super) fn paint_chat_delete(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let Some(id) = self.chat_delete.clone() else { return };
        let Some(title) = self.chats.get(&id).map(|c| c.title.clone()) else {
            self.chat_delete = None;
            return;
        };
        let out = widgets::dialog(
            ui,
            rect,
            "chat-delete",
            480.0,
            "Удалить чат?",
            &[("Удалить", ButtonKind::Danger), ("Отмена", ButtonKind::Ghost)],
            |ui| {
                label(ui, format!("Чат «{title}» и его контекст будут удалены без возможности восстановления."), 15.0, BODY);
            },
        );
        match out.action {
            Some(0) => {
                self.chat_delete = None;
                self.delete_chat(&id);
            }
            Some(_) => self.chat_delete = None,
            None if out.outside => self.chat_delete = None,
            None => {}
        }
    }
}
