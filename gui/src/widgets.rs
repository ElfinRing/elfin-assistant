use std::sync::Arc;

use egui::text::{LayoutJob, TextWrapping};
use egui::{
    Align, Align2, Color32, CursorIcon, FontId, Galley, Layout, Painter, Pos2, Rect, Response,
    RichText, Sense, Stroke, StrokeKind, TextEdit, Ui, UiBuilder, Vec2,
};

use crate::draw::paint_icon;
use crate::i18n::tr;

/// Текст и подсказки, которые рисуются напрямую, тоже проходят через языковой пакет.
pub trait TrPaint {
    fn tr_text(&self, pos: Pos2, anchor: Align2, text: impl ToString, font: FontId, color: Color32) -> Rect;
}

impl TrPaint for Painter {
    fn tr_text(&self, pos: Pos2, anchor: Align2, text: impl ToString, font: FontId, color: Color32) -> Rect {
        self.text(pos, anchor, tr(&text.to_string()), font, color)
    }
}

pub trait TrTip {
    fn tr_tip(self, text: impl AsRef<str>) -> Self;
}

impl TrTip for Response {
    fn tr_tip(self, text: impl AsRef<str>) -> Self {
        self.on_hover_text(tr(text.as_ref()))
    }
}
use crate::theme::*;

pub const CONTROL_H: f32 = 36.0;
pub const RADIUS: f32 = 6.0;
pub const CARD_RADIUS: f32 = 10.0;
/// Базовые отступы сетки.
pub const GAP_S: f32 = 8.0;
pub const GAP_M: f32 = 12.0;
pub const GAP_L: f32 = 16.0;
pub const PAGE_PAD: f32 = 24.0;
pub const GUTTER: f32 = 14.0;

pub const FONT_TITLE: f32 = 26.0;
pub const FONT_SECTION: f32 = 17.0;
pub const FONT_BODY: f32 = 15.0;
pub const FONT_CONTROL: f32 = 14.0;
pub const FONT_HINT: f32 = 13.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    Primary,
    Ghost,
    Danger,
    Choice,
}

// ---------- Текст ----------

pub fn text_galley(painter: &Painter, text: &str, font: FontId, color: Color32, width: f32, rows: usize) -> Arc<Galley> {
    let mut job = LayoutJob::simple(tr(text), font, color, width.max(8.0));
    job.wrap = TextWrapping {
        max_width: width.max(8.0),
        max_rows: rows,
        break_anywhere: rows == 1,
        overflow_character: Some('…'),
    };
    painter.layout_job(job)
}

/// Рисует текст, обрезая его многоточием по заданной ширине.
pub fn text_fit(painter: &Painter, pos: Pos2, anchor: Align2, text: &str, font: FontId, color: Color32, width: f32) -> Rect {
    let single: String = tr(text).split_whitespace().collect::<Vec<_>>().join(" ");
    let galley = crate::i18n::raw(|| text_galley(painter, &single, font, color, width, 1));
    let rect = anchor.anchor_size(pos, galley.size());
    painter.galley(rect.min, galley, color);
    rect
}

pub fn text_width(ui: &Ui, text: &str, font: FontId) -> f32 {
    ui.painter().layout_no_wrap(tr(text), font, TEXT).size().x
}

pub fn label(ui: &mut Ui, text: impl Into<String>, size: f32, color: Color32) -> Response {
    ui.add(egui::Label::new(RichText::new(tr(&text.into())).size(size).color(color)).wrap().selectable(false))
}

pub fn body(ui: &mut Ui, text: impl Into<String>) -> Response {
    label(ui, text, FONT_BODY, TEXT)
}

pub fn hint(ui: &mut Ui, text: impl Into<String>) -> Response {
    label(ui, text, FONT_HINT, DIM)
}

pub fn strong(ui: &mut Ui, text: impl Into<String>, size: f32) -> Response {
    ui.add(egui::Label::new(RichText::new(tr(&text.into())).font(semibold(size)).color(TEXT)).wrap().selectable(false))
}

pub fn capitalize(text: &str) -> String {
    let text = tr(text);
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

// ---------- Каркас страницы ----------

/// Область содержимого страницы на всю ширину окна с едиными полями.
pub fn page<R>(ui: &mut Ui, body: Rect, add: impl FnOnce(&mut Ui) -> R) -> R {
    let left = body.left() + PAGE_PAD;
    let width = (body.width() - PAGE_PAD * 2.0).max(120.0);
    let rect = Rect::from_min_max(
        Pos2::new(left, body.top() + 20.0),
        Pos2::new(left + width + GUTTER, body.bottom() - GAP_L),
    );
    let mut child = ui.new_child(UiBuilder::new().max_rect(rect).layout(Layout::top_down(Align::Min)));
    child.spacing_mut().item_spacing = Vec2::new(GAP_S, GAP_M);
    child.set_clip_rect(body.intersect(ui.clip_rect()));
    add(&mut child)
}

/// Блок над прокруткой, выровненный по ширине прокручиваемого содержимого.
pub fn fixed<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let width = (ui.available_width() - GUTTER).max(100.0);
    ui.allocate_ui_with_layout(Vec2::new(width, 0.0), Layout::top_down(Align::Min), |ui| {
        ui.set_width(width);
        add(ui)
    })
    .inner
}

pub fn scroll<R>(ui: &mut Ui, salt: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let width = (ui.available_width() - GUTTER).max(100.0);
    egui::ScrollArea::vertical()
        .id_salt(salt)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing = Vec2::new(GAP_S, GAP_M);
            let out = add(ui);
            ui.add_space(GAP_S);
            out
        })
        .inner
}

pub fn page_header(ui: &mut Ui, title: &str, subtitle: &str) {
    page_header_with(ui, title, subtitle, None);
}

/// Заголовок страницы с необязательной кнопкой справа.
pub fn page_header_with(ui: &mut Ui, title: &str, subtitle: &str, action: Option<(&str, ButtonKind, bool)>) -> bool {
    let mut clicked = false;
    fixed(ui, |ui| {
        let actions_w = action.map(|(t, _, _)| button_width(ui, t)).unwrap_or(0.0);
        clicked = split_row(
            ui,
            actions_w,
            |ui| {
                strong(ui, title, FONT_TITLE);
                if !subtitle.is_empty() {
                    label(ui, subtitle, FONT_CONTROL, MUTED);
                }
            },
            |ui| match action {
                Some((t, kind, enabled)) => button_ex(ui, t, kind, 0.0, enabled).clicked(),
                None => false,
            },
        );
        ui.add_space(GAP_S);
    });
    clicked
}

/// Строка: текст слева, действия справа по центру. На узкой ширине действия уходят вниз.
pub fn split_row<R>(ui: &mut Ui, actions_w: f32, left: impl FnOnce(&mut Ui), right: impl FnOnce(&mut Ui) -> R) -> R {
    let width = ui.available_width();
    let origin = ui.cursor().min;
    let stacked = actions_w > 0.0 && width - actions_w - GAP_L < 220.0;
    let left_w = if actions_w > 0.0 && !stacked { width - actions_w - GAP_L } else { width };

    let mut l = ui.new_child(
        UiBuilder::new()
            .max_rect(Rect::from_min_size(origin, Vec2::new(left_w, 4000.0)))
            .layout(Layout::top_down(Align::Min)),
    );
    l.set_width(left_w);
    l.spacing_mut().item_spacing = Vec2::new(GAP_S, 4.0);
    let short_id = ui.next_auto_id().with("split-h");
    let prev: f32 = ui.data(|d| d.get_temp(short_id)).unwrap_or(CONTROL_H);
    if actions_w > 0.0 && !stacked && prev < CONTROL_H {
        l.add_space(((CONTROL_H - prev) * 0.5).floor());
    }
    let top = l.cursor().top();
    left(&mut l);
    let content_h = (l.min_rect().bottom() - top).max(0.0);
    ui.data_mut(|d| d.insert_temp(short_id, content_h));
    let left_h = (l.min_rect().bottom() - origin.y).max(0.0);

    if actions_w <= 0.0 {
        ui.advance_cursor_after_rect(Rect::from_min_size(origin, Vec2::new(width, left_h)));
        return right(&mut l);
    }
    if stacked {
        let r_rect = Rect::from_min_size(Pos2::new(origin.x, origin.y + left_h + GAP_M), Vec2::new(width, CONTROL_H));
        let mut r = ui.new_child(
            UiBuilder::new()
                .max_rect(r_rect)
                .layout(Layout::left_to_right(Align::Center).with_main_wrap(true)),
        );
        r.spacing_mut().item_spacing = Vec2::splat(GAP_S);
        let out = right(&mut r);
        let bottom = r.min_rect().bottom().max(r_rect.bottom());
        ui.advance_cursor_after_rect(Rect::from_min_max(origin, Pos2::new(origin.x + width, bottom)));
        return out;
    }
    let h = left_h.max(CONTROL_H);
    let r_rect = Rect::from_min_size(
        Pos2::new(origin.x + width - actions_w, origin.y + ((h - CONTROL_H) * 0.5).round()),
        Vec2::new(actions_w + 1.0, CONTROL_H),
    );
    let mut r = ui.new_child(UiBuilder::new().max_rect(r_rect).layout(Layout::left_to_right(Align::Center)));
    r.spacing_mut().item_spacing = Vec2::splat(GAP_S);
    let out = right(&mut r);
    ui.advance_cursor_after_rect(Rect::from_min_size(origin, Vec2::new(width, h)));
    out
}

/// Горизонтальный ряд элементов одной высоты.
pub fn row<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let width = ui.available_width();
    ui.allocate_ui_with_layout(Vec2::new(width, CONTROL_H), Layout::left_to_right(Align::Center), |ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(GAP_S);
        add(ui)
    })
    .inner
}

pub fn wrap_row<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let width = ui.available_width();
    ui.allocate_ui_with_layout(
        Vec2::new(width, CONTROL_H),
        Layout::left_to_right(Align::Center).with_main_wrap(true),
        |ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(GAP_S);
            add(ui)
        },
    )
    .inner
}

pub fn meta_row<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let width = ui.available_width();
    ui.allocate_ui_with_layout(
        Vec2::new(width, 22.0),
        Layout::left_to_right(Align::Center).with_main_wrap(true),
        |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(GAP_M, 4.0);
            add(ui)
        },
    )
    .inner
}

/// Две равные колонки на широком экране, иначе одна под другой.
pub fn two_cols<T>(ui: &mut Ui, state: &mut T, a: impl FnOnce(&mut Ui, &mut T), b: impl FnOnce(&mut Ui, &mut T)) {
    let width = ui.available_width();
    if width < 640.0 {
        a(ui, state);
        b(ui, state);
        return;
    }
    let col = ((width - GAP_L) * 0.5).floor();
    let origin = ui.cursor().min;
    let mut heights: f32 = 0.0;
    let mut left = ui.new_child(
        UiBuilder::new()
            .id_salt("col-a")
            .max_rect(Rect::from_min_size(origin, Vec2::new(col, 4000.0)))
            .layout(Layout::top_down(Align::Min)),
    );
    left.set_width(col);
    a(&mut left, state);
    heights = heights.max(left.min_rect().height());
    let mut right = ui.new_child(
        UiBuilder::new()
            .id_salt("col-b")
            .max_rect(Rect::from_min_size(Pos2::new(origin.x + width - col, origin.y), Vec2::new(col, 4000.0)))
            .layout(Layout::top_down(Align::Min)),
    );
    right.set_width(col);
    b(&mut right, state);
    heights = heights.max(right.min_rect().height());
    ui.advance_cursor_after_rect(Rect::from_min_size(origin, Vec2::new(width, heights)));
}

// ---------- Карточки и состояния ----------

pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::NONE
        .fill(CARD)
        .stroke(Stroke::new(1.0_f32, CARD_BORDER))
        .corner_radius(CARD_RADIUS)
        .inner_margin(egui::Margin::symmetric(20, 16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = Vec2::new(GAP_S, GAP_M);
            add(ui)
        })
        .inner
}

/// Карточка строки списка: чуть плотнее обычной.
pub fn item_card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::NONE
        .fill(CARD)
        .stroke(Stroke::new(1.0_f32, CARD_BORDER))
        .corner_radius(CARD_RADIUS)
        .inner_margin(egui::Margin::symmetric(20, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = Vec2::new(GAP_S, GAP_S);
            add(ui)
        })
        .inner
}

pub fn inset<R>(ui: &mut Ui, fill: Color32, border: Color32, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::NONE
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(8.0)
        .inner_margin(egui::Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = Vec2::new(GAP_S, GAP_S);
            add(ui)
        })
        .inner
}

pub fn section(ui: &mut Ui, title: &str, subtitle: &str) {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        strong(ui, title, FONT_SECTION);
        if !subtitle.is_empty() {
            hint(ui, subtitle);
        }
    });
}

pub fn section_with(ui: &mut Ui, title: &str, subtitle: &str, action: &str) -> bool {
    let w = button_width(ui, action);
    split_row(
        ui,
        w,
        |ui| {
            strong(ui, title, FONT_SECTION);
            if !subtitle.is_empty() {
                hint(ui, subtitle);
            }
        },
        |ui| ghost_button(ui, action).clicked(),
    )
}

pub fn divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.center().y, Stroke::new(1.0_f32, CARD_BORDER));
}

pub fn empty_state(ui: &mut Ui, icon: &str, title: &str, text: &str) {
    egui::Frame::NONE
        .fill(CARD)
        .stroke(Stroke::new(1.0_f32, CARD_BORDER))
        .corner_radius(CARD_RADIUS)
        .inner_margin(egui::Margin::symmetric(24, 40))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(56.0), Sense::hover());
                ui.painter().circle_filled(rect.center(), 28.0, CONTROL);
                paint_icon(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(26.0)), icon, ACCENT);
                ui.add_space(GAP_S);
                strong(ui, title, FONT_SECTION);
                if !text.is_empty() {
                    let w = ui.available_width().min(460.0);
                    ui.allocate_ui_with_layout(Vec2::new(w, 0.0), Layout::top_down(Align::Center), |ui| {
                        label(ui, text, FONT_CONTROL, MUTED);
                    });
                }
            });
        });
}

fn banner_icon(color: Color32) -> &'static str {
    if color == ERR {
        "error"
    } else if color == WARN {
        "warning"
    } else if color == OK {
        "check"
    } else {
        "info"
    }
}

/// Плашка состояния с иконкой, заголовком и пояснением.
pub fn banner(ui: &mut Ui, color: Color32, title: &str, text: &str) {
    banner_with(ui, color, title, text, None);
}

pub fn banner_with(ui: &mut Ui, color: Color32, title: &str, text: &str, action: Option<&str>) -> bool {
    inset(ui, mix(CARD, color, 0.08), mix(CARD, color, 0.35), |ui| {
        let width = ui.available_width();
        let origin = ui.cursor().min;
        let mut inner = ui.new_child(
            UiBuilder::new()
                .max_rect(Rect::from_min_size(origin + Vec2::new(30.0, 0.0), Vec2::new(width - 30.0, 4000.0)))
                .layout(Layout::top_down(Align::Min)),
        );
        inner.set_width(width - 30.0);
        let actions_w = action.map(|t| button_width(&inner, t)).unwrap_or(0.0);
        let mut icon_y = origin.y + 10.0;
        let clicked = split_row(
            &mut inner,
            actions_w,
            |ui| {
                icon_y = ui.cursor().top() + 10.0;
                if !title.is_empty() {
                    strong(ui, title, FONT_CONTROL);
                }
                if !text.is_empty() {
                    label(ui, text, if title.is_empty() { FONT_CONTROL } else { FONT_HINT }, if title.is_empty() { TEXT } else { MUTED });
                }
            },
            |ui| action.map(|t| ghost_button(ui, t).clicked()).unwrap_or(false),
        );
        paint_icon(ui.painter(), Rect::from_center_size(Pos2::new(origin.x + 9.0, icon_y), Vec2::splat(18.0)), banner_icon(color), color);
        let h = inner.min_rect().height();
        ui.advance_cursor_after_rect(Rect::from_min_size(origin, Vec2::new(width, h)));
        clicked
    })
}

pub fn status_color(status: &str) -> Color32 {
    let value = status.to_lowercase();
    if value.contains("выполняется") {
        ACCENT_SOFT
    } else if value.contains("отмен") || value.contains("disabled") || value.contains("отключ") {
        DIM
    } else if value.contains("ошиб") || value.contains("error") || value.contains("нет связи") || value.contains("заблок") {
        ERR
    } else if value.contains("пауз")
        || value.contains("paused")
        || value.contains("ожида")
        || value.contains("awaiting")
        || value.contains("draft")
        || value.contains("candidate")
        || value.contains("чернов")
        || value.contains("требует")
        || value.contains("частично")
    {
        WARN
    } else if value.contains("выполн")
        || value.contains("заверш")
        || value.contains("done")
        || value.contains("active")
        || value.contains("актив")
        || value.contains("готов")
    {
        OK
    } else {
        ACCENT_SOFT
    }
}

pub fn pill_size(painter: &Painter, text: &str) -> Vec2 {
    let w = painter.layout_no_wrap(tr(text), FontId::proportional(12.5), TEXT).size().x;
    Vec2::new((w + 20.0).ceil(), 22.0)
}

pub fn paint_pill(painter: &Painter, rect: Rect, text: &str, color: Color32) {
    painter.rect(rect, 11.0, mix(CARD, color, 0.13), Stroke::new(1.0_f32, mix(CARD, color, 0.32)), StrokeKind::Inside);
    text_fit(painter, rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(12.5), color, rect.width() - 12.0);
}

pub fn pill(ui: &mut Ui, text: &str, color: Color32) {
    let text = capitalize(text);
    let size = pill_size(ui.painter(), &text);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    paint_pill(ui.painter(), rect, &text, color);
}

/// Строка «название — значение» в сводке.
pub fn kv(ui: &mut Ui, key: &str, value: &str) {
    let width = ui.available_width();
    let key_w = 150.0_f32.min(width * 0.4);
    let origin = ui.cursor().min;
    let mut k = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_size(origin, Vec2::new(key_w - GAP_M, 2000.0))).layout(Layout::top_down(Align::Min)));
    label(&mut k, key, FONT_CONTROL, DIM);
    let mut v = ui.new_child(
        UiBuilder::new()
            .max_rect(Rect::from_min_size(origin + Vec2::new(key_w, 0.0), Vec2::new(width - key_w, 2000.0)))
            .layout(Layout::top_down(Align::Min)),
    );
    v.add(egui::Label::new(RichText::new(tr(value)).size(FONT_CONTROL).color(TEXT)).wrap());
    let h = k.min_rect().height().max(v.min_rect().height());
    ui.advance_cursor_after_rect(Rect::from_min_size(origin, Vec2::new(width, h)));
}

// ---------- Поля ----------

pub fn field(ui: &mut Ui, salt: &str, value: &mut String, hint: &str, width: f32) -> Response {
    field_ex(ui, salt, value, hint, width, None)
}

pub fn field_ex(ui: &mut Ui, salt: &str, value: &mut String, hint: &str, width: f32, icon: Option<&str>) -> Response {
    framed_input(ui, salt, value, hint, width, icon, false)
}

/// Поле для секрета: символы скрыты, история отмены не хранится.
pub fn secret_field(ui: &mut Ui, salt: &str, value: &mut String, hint: &str, width: f32) -> Response {
    let response = framed_input(ui, salt, value, hint, width, None, true);
    if let Some(mut state) = TextEdit::load_state(ui.ctx(), response.id) {
        state.clear_undoer();
        state.store(ui.ctx(), response.id);
    }
    response
}

fn framed_input(ui: &mut Ui, salt: &str, value: &mut String, hint: &str, width: f32, icon: Option<&str>, secret: bool) -> Response {
    let width = if width <= 1.0 { ui.available_width().max(80.0) } else { width.max(60.0) };
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, CONTROL_H), Sense::hover());
    let id = egui::Id::new(("field", salt));
    let focused = ui.memory(|memory| memory.has_focus(id));
    let hovered = ui.rect_contains_pointer(rect);
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::Text);
    }
    let border = if focused { BORDER_ACTIVE } else if hovered { BORDER_HOVER } else { BORDER };
    ui.painter().rect(rect, RADIUS, FIELD, Stroke::new(1.0_f32, border), StrokeKind::Inside);
    if focused {
        ui.painter().rect_filled(
            Rect::from_min_max(Pos2::new(rect.left() + 4.0, rect.bottom() - 2.0), Pos2::new(rect.right() - 4.0, rect.bottom())),
            1.0,
            BORDER_ACTIVE,
        );
    }
    let hit = ui.interact(rect, id.with("hit"), Sense::click());
    let mut left = rect.left() + 12.0;
    if let Some(icon) = icon {
        paint_icon(ui.painter(), Rect::from_center_size(Pos2::new(rect.left() + 19.0, rect.center().y), Vec2::splat(15.0)), icon, DIM);
        left = rect.left() + 36.0;
    }
    let inner = Rect::from_min_max(Pos2::new(left, rect.top()), Pos2::new(rect.right() - 12.0, rect.bottom()));
    let response = input(ui, inner, id, value, hint, FONT_CONTROL, secret);
    if hit.clicked() {
        response.request_focus();
    }
    response
}

/// Однострочный ввод без рамки, выровненный по центру заданной области.
pub fn text_input(ui: &mut Ui, rect: Rect, id: egui::Id, value: &mut String, hint: &str, size: f32) -> Response {
    input(ui, rect, id, value, hint, size, false)
}

fn input(ui: &mut Ui, rect: Rect, id: egui::Id, value: &mut String, hint: &str, size: f32, secret: bool) -> Response {
    let mut child = ui.new_child(UiBuilder::new().max_rect(rect).layout(Layout::left_to_right(Align::Center)));
    child.spacing_mut().interact_size.y = rect.height();
    child.add(
        TextEdit::singleline(value)
            .id(id)
            .password(secret)
            .hint_text(RichText::new(tr(hint)).color(DIM).size(size))
            .font(FontId::proportional(size))
            .text_color(TEXT)
            .frame(false)
            .desired_width(rect.width())
            .min_size(rect.size())
            .vertical_align(Align::Center)
            .margin(egui::Margin::ZERO),
    )
}

pub fn submitted(ui: &Ui, response: &Response) -> bool {
    response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
}

pub fn ru_label(value: &str) -> String {
    match value {
        "done" => "выполнено".into(),
        "active" => "активно".into(),
        "paused" => "пауза".into(),
        "disabled" => "отключено".into(),
        "once" => "разовое".into(),
        "repeat" | "interval" => "повтор".into(),
        "daily" => "ежедневно".into(),
        "weekly" => "еженедельно".into(),
        "awaiting_approval" => "ожидает подтверждения".into(),
        "draft" => "черновик".into(),
        "candidate" => "кандидат".into(),
        "bundled" => "в комплекте ядра".into(),
        "cancelled" => "отменена".into(),
        "fact" => "факт".into(),
        "window" => "окно".into(),
        "chat" => "чат".into(),
        "general" | "общее" => "общее".into(),
        other => other.to_string(),
    }
}

// ---------- Кнопки ----------

fn button_colors(kind: ButtonKind, hovered: bool, pressed: bool, enabled: bool) -> (Color32, Stroke, Color32) {
    if !enabled {
        return (mix(CARD, CONTROL, 0.5), Stroke::new(1.0_f32, CARD_BORDER), mix(CARD, DIM, 0.6));
    }
    let line = |c: Color32| Stroke::new(1.0_f32, c);
    match kind {
        ButtonKind::Primary => {
            let fill = if pressed {
                Color32::from_rgb(0x00, 0xC4, 0xD6)
            } else if hovered {
                ACCENT_SOFT
            } else {
                ACCENT
            };
            (fill, Stroke::NONE, ON_ACCENT)
        }
        ButtonKind::Ghost => {
            let fill = if pressed { CONTROL_PRESSED } else if hovered { CONTROL_HOVER } else { CONTROL };
            (fill, line(if hovered { BORDER_HOVER } else { BORDER }), TEXT)
        }
        ButtonKind::Danger => {
            let fill = if pressed {
                mix(CARD, ERR, 0.08)
            } else if hovered {
                mix(CARD, ERR, 0.16)
            } else {
                mix(CARD, ERR, 0.05)
            };
            (fill, line(if hovered { ERR } else { mix(CARD, ERR, 0.45) }), ERR)
        }
        ButtonKind::Choice => (if hovered { CHOICE_HOVER } else { CHOICE }, line(BORDER_ACTIVE), ACCENT_SOFT),
    }
}

pub fn button_width(ui: &Ui, text: &str) -> f32 {
    (text_width(ui, text, FontId::proportional(FONT_CONTROL)) + 32.0).max(88.0).ceil()
}

pub fn buttons_width(ui: &Ui, texts: &[&str]) -> f32 {
    if texts.is_empty() {
        return 0.0;
    }
    texts.iter().map(|t| button_width(ui, t)).sum::<f32>() + GAP_S * (texts.len() - 1) as f32
}

pub fn button(ui: &mut Ui, text: &str, kind: ButtonKind) -> Response {
    button_ex(ui, text, kind, 0.0, true)
}

pub fn button_ex(ui: &mut Ui, text: &str, kind: ButtonKind, min_w: f32, enabled: bool) -> Response {
    let enabled = enabled && ui.is_enabled();
    let size = Vec2::new(button_width(ui, text).max(min_w), CONTROL_H);
    let (rect, response) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    paint_button(ui, rect, &response, text, kind, enabled);
    response
}

pub fn paint_button(ui: &Ui, rect: Rect, response: &Response, text: &str, kind: ButtonKind, enabled: bool) {
    if enabled && response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let (fill, stroke, color) = button_colors(kind, response.hovered(), response.is_pointer_button_down_on(), enabled);
    ui.painter().rect(rect, RADIUS, fill, stroke, StrokeKind::Inside);
    if response.has_focus() {
        ui.painter().rect_stroke(rect.expand(2.0), RADIUS + 2.0, Stroke::new(1.5_f32, TEXT), StrokeKind::Inside);
    }
    let font = if kind == ButtonKind::Primary { semibold(FONT_CONTROL) } else { FontId::proportional(FONT_CONTROL) };
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, tr(text), font, color);
}

pub fn primary_button(ui: &mut Ui, text: &str) -> Response {
    button(ui, text, ButtonKind::Primary)
}

pub fn ghost_button(ui: &mut Ui, text: &str) -> Response {
    button(ui, text, ButtonKind::Ghost)
}

pub fn danger_button(ui: &mut Ui, text: &str) -> Response {
    button(ui, text, ButtonKind::Danger)
}

/// Группа взаимоисключающих вариантов. Возвращает выбранный вариант.
pub fn choice<'a>(ui: &mut Ui, current: &str, options: &[(&'a str, &'a str)]) -> Option<(&'a str, &'a str)> {
    let mut picked = None;
    let even = options.iter().map(|(_, t)| button_width(ui, t)).fold(0.0, f32::max);
    wrap_row(ui, |ui| {
        for (id, title) in options {
            if button_ex(ui, title, if current == *id { ButtonKind::Choice } else { ButtonKind::Ghost }, even, true).clicked() {
                picked = Some((*id, *title));
            }
        }
    });
    picked
}

pub fn paint_icon_button(ui: &Ui, rect: Rect, response: &Response, kind: ButtonKind) {
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let (fill, stroke, _) = button_colors(kind, response.hovered(), response.is_pointer_button_down_on(), true);
    ui.painter().rect(rect, RADIUS + 2.0, fill, stroke, StrokeKind::Inside);
}

/// Кнопка с иконкой и подсказкой в заданной области.
pub fn icon_action(ui: &mut Ui, rect: Rect, id: &str, icon: &str, kind: ButtonKind, tip: &str) -> bool {
    let response = ui.interact(rect, ui.id().with(id), Sense::click()).on_hover_text(tr(tip));
    paint_icon_button(ui, rect, &response, kind);
    let color = match kind {
        ButtonKind::Primary => ON_ACCENT,
        ButtonKind::Choice => ACCENT_SOFT,
        ButtonKind::Danger => ERR,
        ButtonKind::Ghost => if response.hovered() { TEXT } else { MUTED },
    };
    paint_icon(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat((rect.height() * 0.5).round())), icon, color);
    response.clicked()
}

pub fn paint_composer(ui: &Ui, rect: Rect, focused: bool) {
    let stroke = Stroke::new(1.0_f32, if focused { BORDER_ACTIVE } else { BORDER });
    ui.painter().rect(rect, 12.0, CARD, stroke, StrokeKind::Inside);
}

// ---------- Настройки ----------

pub fn toggle_row(ui: &mut Ui, value: &mut bool, title: &str, hint_text: &str) -> bool {
    let width = ui.available_width();
    let text_w = (width - 64.0).max(80.0);
    let t = ui.painter().layout(tr(title), FontId::proportional(FONT_BODY), TEXT, text_w);
    let h = ui.painter().layout(tr(hint_text), FontId::proportional(FONT_HINT), DIM, text_w);
    let content = t.size().y + if hint_text.is_empty() { 0.0 } else { 2.0 + h.size().y };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, content.max(28.0) + 8.0), Sense::click());
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        ui.painter().rect_filled(rect.expand2(Vec2::new(8.0, 2.0)), RADIUS, mix(CARD, CONTROL, 0.7));
    }
    let top = (rect.center().y - content * 0.5).round();
    let th = t.size().y;
    ui.painter().galley(Pos2::new(rect.left(), top), t, TEXT);
    if !hint_text.is_empty() {
        ui.painter().galley(Pos2::new(rect.left(), top + th + 2.0), h, DIM);
    }
    let k = ui.ctx().animate_bool_with_time(response.id, *value, 0.12);
    let switch = Rect::from_center_size(Pos2::new(rect.right() - 20.0, rect.center().y), Vec2::new(40.0, 20.0));
    ui.painter().rect(
        switch,
        10.0,
        mix(FIELD, ACCENT, k),
        Stroke::new(1.0_f32, mix(DIM, ACCENT, k)),
        StrokeKind::Inside,
    );
    let knob_x = lerp_f(switch.left() + 10.0, switch.right() - 10.0, k);
    ui.painter().circle_filled(
        Pos2::new(knob_x, switch.center().y),
        if response.hovered() { 7.0 } else { 6.0 },
        mix(MUTED, ON_ACCENT, k),
    );
    if response.clicked() {
        *value = !*value;
        true
    } else {
        false
    }
}

/// Подпись и пояснение над элементом управления.
pub fn setting<R>(ui: &mut Ui, title: &str, hint_text: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = GAP_S;
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            body(ui, title);
            if !hint_text.is_empty() {
                hint(ui, hint_text);
            }
        });
        add(ui)
    })
    .inner
}

/// Настройка с выбором варианта: подпись слева, кнопки справа.
pub fn choice_setting<'a>(ui: &mut Ui, title: &str, hint_text: &str, current: &str, options: &[(&'a str, &'a str)]) -> Option<(&'a str, &'a str)> {
    let even = options.iter().map(|(_, t)| button_width(ui, t)).fold(0.0, f32::max);
    let n = options.len() as f32;
    let w = even * n + GAP_S * (n - 1.0);
    if ui.available_width() - w < 240.0 {
        return setting(ui, title, hint_text, |ui| choice(ui, current, options));
    }
    split_row(
        ui,
        w,
        |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            body(ui, title);
            if !hint_text.is_empty() {
                hint(ui, hint_text);
            }
        },
        |ui| {
            let mut picked = None;
            for (id, name) in options {
                if button_ex(ui, name, if current == *id { ButtonKind::Choice } else { ButtonKind::Ghost }, even, true).clicked() {
                    picked = Some((*id, *name));
                }
            }
            picked
        },
    )
}

pub fn combo<R>(ui: &mut Ui, salt: &str, selected: &str, add: impl FnOnce(&mut Ui) -> R) {
    let width = ui.available_width();
    ui.allocate_ui_with_layout(Vec2::new(width, CONTROL_H), Layout::top_down(Align::Min), |ui| {
        ui.set_max_width(width);
        let style = ui.style_mut();
        style.spacing.interact_size.y = CONTROL_H;
        style.spacing.button_padding = Vec2::new(12.0, 8.0);
        style.spacing.icon_width = 14.0;
        style.spacing.icon_spacing = 10.0;
        egui::ComboBox::from_id_salt(salt)
            .selected_text(RichText::new(tr(selected)).size(FONT_CONTROL).color(TEXT))
            .width(width)
            .height(320.0)
            .truncate()
            .icon(|ui, rect, _visuals, open, _side| {
                let c = rect.center();
                let d = if open { -1.0 } else { 1.0 };
                ui.painter().add(egui::Shape::line(
                    vec![c + Vec2::new(-5.0, -2.5 * d), c + Vec2::new(0.0, 2.5 * d), c + Vec2::new(5.0, -2.5 * d)],
                    Stroke::new(1.5_f32, MUTED),
                ));
            })
            .show_ui(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.spacing_mut().interact_size.y = 32.0;
                ui.spacing_mut().button_padding = Vec2::new(10.0, 6.0);
                add(ui)
            });
    });
}

pub fn combo_item<T: PartialEq>(ui: &mut Ui, current: &mut T, value: T, text: &str) {
    ui.selectable_value(current, value, RichText::new(tr(text)).size(FONT_CONTROL));
}

/// Ползунок в стиле Windows 11. Возвращает true при изменении.
pub fn slider(ui: &mut Ui, value: &mut i32, min: i32, max: i32, width: f32, ticks: bool) -> bool {
    let width = width.max(80.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, CONTROL_H), Sense::click_and_drag());
    let active = response.hovered() || response.dragged();
    if active {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let track = Rect::from_center_size(rect.center(), Vec2::new(rect.width() - 20.0, 4.0));
    let span = (max - min).max(1) as f32;
    let mut changed = false;
    if response.dragged() || response.clicked() || response.is_pointer_button_down_on() {
        if let Some(pos) = response.interact_pointer_pos() {
            let t = ((pos.x - track.left()) / track.width()).clamp(0.0, 1.0);
            let next = min + (t * span).round() as i32;
            if next != *value {
                *value = next;
                changed = true;
            }
        }
    }
    if response.has_focus() {
        let step = ui.input(|i| i.key_pressed(egui::Key::ArrowRight) as i32 - i.key_pressed(egui::Key::ArrowLeft) as i32);
        let next = (*value + step).clamp(min, max);
        if next != *value {
            *value = next;
            changed = true;
        }
    }
    let x_of = |v: i32| track.left() + track.width() * ((v - min) as f32 / span).clamp(0.0, 1.0);
    let painter = ui.painter();
    painter.rect_filled(track, 2.0, BORDER);
    let knob_x = x_of(*value);
    let from = if min < 0 && max > 0 { x_of(0) } else { track.left() };
    painter.rect_filled(
        Rect::from_min_max(Pos2::new(from.min(knob_x), track.top()), Pos2::new(from.max(knob_x), track.bottom())),
        2.0,
        ACCENT,
    );
    if ticks {
        for v in min..=max {
            let x = x_of(v);
            painter.vline(x, (track.bottom() + 9.0)..=(track.bottom() + 13.0), Stroke::new(1.0_f32, BORDER_HOVER));
        }
    }
    let c = Pos2::new(knob_x, track.center().y);
    painter.circle(c, 10.0, CONTROL_HOVER, Stroke::new(1.0_f32, BORDER_HOVER));
    painter.circle_filled(c, if response.dragged() { 5.0 } else if active { 7.0 } else { 6.0 }, ACCENT);
    changed
}

pub fn keycap(ui: &mut Ui, key: &str, text: &str) {
    let k = ui.painter().layout_no_wrap(tr(key), FontId::proportional(12.5), TEXT);
    let t = ui.painter().layout_no_wrap(tr(text), FontId::proportional(FONT_HINT), DIM);
    let kw = (k.size().x + 14.0).ceil();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(kw + 6.0 + t.size().x + 8.0, 24.0), Sense::hover());
    let cap = Rect::from_min_size(rect.min, Vec2::new(kw, 24.0));
    ui.painter().rect(cap, 4.0, CONTROL, Stroke::new(1.0_f32, BORDER), StrokeKind::Inside);
    ui.painter().galley(cap.center() - k.size() * 0.5, k, TEXT);
    ui.painter().galley(Pos2::new(cap.right() + 6.0, cap.center().y - t.size().y * 0.5), t, DIM);
}

// ---------- Диалоги и уведомления ----------

pub fn overlay(ui: &mut Ui, rect: Rect) {
    ui.painter().rect_filled(rect, 0.0, Color32::from_rgba_unmultiplied(0, 6, 12, 170));
}

pub fn shadow() -> egui::Shadow {
    egui::Shadow { offset: [0, 8], blur: 28, spread: 0, color: Color32::from_black_alpha(140) }
}

pub struct DialogOut {
    pub action: Option<usize>,
    pub outside: bool,
}

/// Модальный диалог, высота которого подстраивается под содержимое.
/// Кнопки передаются слева направо.
pub fn dialog(
    ui: &mut Ui,
    rect: Rect,
    salt: &str,
    width: f32,
    title: &str,
    actions: &[(&str, ButtonKind)],
    content: impl FnOnce(&mut Ui),
) -> DialogOut {
    let guard = ui.interact(rect, egui::Id::new((salt, "guard")), Sense::click_and_drag());
    // В режиме сферы фон прозрачный, затемнение и тень там не нужны.
    let keyed = ui.visuals().window_fill == Color32::TRANSPARENT;
    if !keyed {
        overlay(ui, rect);
    }
    let id = egui::Id::new((salt, "height"));
    let pad = if rect.width() < 480.0 { 16.0 } else { 24.0 };
    let w = width.min(rect.width() - 24.0).max(200.0);
    let inner_w = w - pad * 2.0;
    let known: Option<f32> = ui.data(|d| d.get_temp(id));
    let content_h = known.unwrap_or(120.0);
    let footer_h = if actions.is_empty() { 0.0 } else { CONTROL_H + 32.0 };
    let total_h = content_h + pad * 2.0 + footer_h;
    let box_r = Rect::from_center_size(rect.center().round(), Vec2::new(w, total_h.round()));
    let box_r = Rect::from_min_size(box_r.min.round(), box_r.size());

    let mut layer = ui.new_child(UiBuilder::new().id_salt(salt).max_rect(rect));
    if known.is_none() {
        layer.set_opacity(0.0);
    }
    let painter = layer.painter().clone();
    if !keyed {
        painter.add(shadow().as_shape(box_r, 12.0));
    }
    painter.rect(box_r, 12.0, POPUP, Stroke::new(1.0_f32, BORDER), StrokeKind::Inside);

    let max_body = (rect.height() - footer_h - pad * 2.0 - 120.0).max(60.0);
    let content_rect = Rect::from_min_size(box_r.min + Vec2::splat(pad), Vec2::new(inner_w, max_body + 100.0));
    let mut c = layer.new_child(UiBuilder::new().max_rect(content_rect).layout(Layout::top_down(Align::Min)));
    c.set_width(inner_w);
    c.spacing_mut().item_spacing = Vec2::new(GAP_S, GAP_M);
    strong(&mut c, title, 20.0);
    egui::ScrollArea::vertical()
        .id_salt((salt, "scroll"))
        .max_height(max_body)
        .min_scrolled_height(max_body.min(64.0))
        .auto_shrink([false, true])
        .show(&mut c, |ui| {
            ui.set_width(ui.available_width());
            content(ui)
        });
    let measured = c.min_rect().height().ceil();
    if known != Some(measured) {
        ui.data_mut(|d| d.insert_temp(id, measured));
        ui.ctx().request_repaint();
    }

    let mut action = None;
    if !actions.is_empty() {
        let footer = Rect::from_min_max(Pos2::new(box_r.left() + 1.0, box_r.bottom() - footer_h), box_r.max - Vec2::splat(1.0));
        painter.rect_filled(footer, egui::CornerRadius { nw: 0, ne: 0, sw: 11, se: 11 }, CARD);
        painter.hline(footer.x_range(), footer.top(), Stroke::new(1.0_f32, CARD_BORDER));
        let n = actions.len() as f32;
        let even = ((inner_w - GAP_S * (n - 1.0)) / n).floor();
        let mut x = box_r.left() + pad;
        for (i, (text, kind)) in actions.iter().enumerate() {
            let bw = if i + 1 == actions.len() { box_r.right() - pad - x } else { even };
            let r = Rect::from_min_size(Pos2::new(x, footer.top() + 16.0), Vec2::new(bw, CONTROL_H));
            let resp = layer.interact(r, egui::Id::new((salt, "action", i)), Sense::click());
            paint_button(&layer, r, &resp, text, *kind, true);
            if resp.clicked() {
                action = Some(i);
            }
            x += bw + GAP_S;
        }
    }
    let outside = guard.clicked() && !box_r.contains(guard.interact_pointer_pos().unwrap_or(box_r.center()));
    DialogOut { action, outside }
}

fn toast_color(text: &str) -> Color32 {
    let v = crate::i18n::source_of(text).to_lowercase();
    if ["ошиб", "не удалось", "недоступ", "нет связи", "error", "не найден", "не сохран", "мост ядра:", "отклон", "не разрешено", "не задан", "failed"]
        .iter()
        .any(|k| v.contains(k))
    {
        ERR
    } else if ["введите", "нужно", "сначала", "уже выполняется", "отключена", "не перезапускается", "не услышан", "не принят", "пауз", "не услышан"]
        .iter()
        .any(|k| v.contains(k))
    {
        WARN
    } else {
        ACCENT
    }
}

pub fn toast_is_error(text: &str) -> bool {
    toast_color(text) == ERR
}

/// Всплывающее уведомление. `anchor` — правый верхний угол (или центр верхнего края).
pub fn toast(ui: &Ui, rect: Rect, text: &str, top: f32, centered: bool) {
    let color = toast_color(text);
    let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("toast")));
    let max_w = 420.0_f32.min(rect.width() - 24.0).max(120.0);
    let text = capitalize(text.trim());
    let galley = text_galley(&painter, &text, FontId::proportional(FONT_CONTROL), TEXT, max_w - 58.0, 5);
    let size = Vec2::new((galley.size().x + 58.0).ceil(), (galley.size().y + 24.0).max(44.0).ceil());
    let x = if centered { rect.center().x - size.x * 0.5 } else { rect.right() - size.x - PAGE_PAD };
    let r = Rect::from_min_size(Pos2::new(x.round(), (rect.top() + top).round()), size);
    if !centered {
        painter.add(shadow().as_shape(r, 8.0));
    }
    painter.rect(r, 8.0, POPUP, Stroke::new(1.0_f32, mix(POPUP, color, 0.5)), StrokeKind::Inside);
    paint_icon(&painter, Rect::from_center_size(Pos2::new(r.left() + 22.0, r.center().y), Vec2::splat(18.0)), banner_icon(color), color);
    painter.galley(Pos2::new(r.left() + 42.0, (r.center().y - galley.size().y * 0.5).round()), galley, TEXT);
}
