//! Контекстное меню чата: ответ на сообщение, копирование и вставка.

use std::collections::HashMap;
use std::ops::Range;

use egui::text::CCursor;
use egui::text_selection::{visuals::paint_text_selection, CCursorRange, CursorRange};
use egui::text_edit::TextEditState;
use egui::{Context, Event, Galley, Id, LayerId, PointerButton, Shape};

use super::*;
use crate::chats::Quote;
use crate::clipboard::{self, Clip};
use crate::i18n::tr;

const QUOTE_MAX: usize = 3000;
const ROW_H: f32 = 32.0;
const SEP_H: f32 = 9.0;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Act {
    Reply,
    ReplyQuote,
    Copy,
    CopySelected,
    SelectAll,
    Paste,
    Cut,
}

impl Act {
    fn label(self) -> &'static str {
        match self {
            Act::Reply => "Ответить",
            Act::ReplyQuote => "Ответить с цитатой",
            Act::Copy => "Копировать",
            Act::CopySelected => "Копировать выделенное",
            Act::SelectAll => "Выделить всё",
            Act::Paste => "Вставить",
            Act::Cut => "Вырезать",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Act::Reply => "reply",
            Act::ReplyQuote => "quote",
            Act::Copy | Act::CopySelected => "copy",
            Act::SelectAll => "select_all",
            Act::Paste => "paste",
            Act::Cut => "cut",
        }
    }
}

type Items = Vec<Option<(Act, bool)>>;

fn message_items(several: bool, selected: bool, can_reply: bool) -> Items {
    if several {
        return vec![Some((Act::Copy, true))];
    }
    let mut items = Vec::new();
    if can_reply {
        items.push(Some((Act::Reply, true)));
        items.push(Some((Act::ReplyQuote, true)));
        items.push(None);
    }
    items.push(Some((Act::Copy, true)));
    items.push(Some((Act::CopySelected, selected)));
    items.push(Some((Act::SelectAll, true)));
    items
}

fn input_items(paste: bool, selected: bool, filled: bool) -> Items {
    vec![Some((Act::Paste, paste)), None, Some((Act::Copy, selected)), Some((Act::Cut, selected)), None, Some((Act::SelectAll, filled))]
}

/// Место в тексте ленты: сообщение, блок текста в нём и символ.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Mark {
    index: usize,
    block: usize,
    at: usize,
}

#[derive(Clone, Copy, Debug)]
struct Span {
    anchor: Mark,
    head: Mark,
}

impl Span {
    fn ends(&self) -> (Mark, Mark) {
        (self.anchor.min(self.head), self.anchor.max(self.head))
    }

    fn covers(&self, index: usize) -> bool {
        let (a, b) = self.ends();
        a.index <= index && index <= b.index
    }

    fn part(&self, index: usize, block: usize, len: usize) -> Option<Range<usize>> {
        let (a, b) = self.ends();
        let here = (index, block);
        if here < (a.index, a.block) || here > (b.index, b.block) {
            return None;
        }
        let from = if here == (a.index, a.block) { a.at.min(len) } else { 0 };
        let to = if here == (b.index, b.block) { b.at.min(len) } else { len };
        (from < to).then_some(from..to)
    }
}

#[derive(Clone, Debug, Default)]
struct Picked {
    index: usize,
    text: String,
}

/// Блок текста, нарисованный в этом кадре.
struct Block {
    index: usize,
    block: usize,
    shape: usize,
    pos: Pos2,
    galley: Arc<Galley>,
}

impl Block {
    fn rect(&self) -> Rect {
        self.galley.rect.translate(self.pos.to_vec2())
    }

    fn len(&self) -> usize {
        self.galley.end().ccursor.index
    }

    fn mark(&self, at: usize) -> Mark {
        Mark { index: self.index, block: self.block, at }
    }
}

/// Ближайшее к указателю место в тексте, даже если он между сообщениями или сбоку от них.
fn mark_at(blocks: &[Block], p: Pos2) -> Option<Mark> {
    let gap = |v: f32, lo: f32, hi: f32| (lo - v).max(v - hi).max(0.0);
    let dist = |b: &Block| {
        let r = b.rect();
        (gap(p.y, r.top(), r.bottom()), gap(p.x, r.left(), r.right()))
    };
    let b = blocks.iter().min_by(|a, b| {
        let (x, y) = (dist(a), dist(b));
        x.0.total_cmp(&y.0).then(x.1.total_cmp(&y.1))
    })?;
    let r = b.rect();
    let at = if p.y < r.top() - 4.0 {
        0
    } else if p.y > r.bottom() + 4.0 {
        b.len()
    } else {
        b.galley.cursor_from_pos(p - b.pos).ccursor.index
    };
    Some(b.mark(at))
}

fn word_at(text: &str, at: usize) -> Range<usize> {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return 0..0;
    }
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut i = at.min(chars.len() - 1);
    if !word(chars[i]) && i > 0 && word(chars[i - 1]) {
        i -= 1;
    }
    if !word(chars[i]) {
        return i..i + 1;
    }
    let (mut a, mut b) = (i, i + 1);
    while a > 0 && word(chars[a - 1]) {
        a -= 1;
    }
    while b < chars.len() && word(chars[b]) {
        b += 1;
    }
    a..b
}

enum Target {
    Message { index: usize, text: String, role: String, private: bool, selected: String },
    Input { id: Id },
}

struct Menu {
    at: Pos2,
    rect: Rect,
    items: Items,
    target: Target,
    fresh: bool,
    cursor: Option<usize>,
}

struct Bubble {
    index: usize,
    rect: Rect,
}

#[derive(Default)]
pub(super) struct ChatMenu {
    menu: Option<Menu>,
    span: Option<Span>,
    /// Выделенный текст по сообщениям.
    held: Vec<Picked>,
    blocks: Vec<Block>,
    bubbles: Vec<Bubble>,
    /// Высота сообщений в прошлом кадре.
    heights: HashMap<usize, f32>,
    list: Option<Rect>,
    press: Option<Pos2>,
    /// Где нажата левая кнопка, пока идёт выделение.
    drag: Option<(Pos2, bool)>,
    shown: bool,
    /// Ответ, который готовится над полем ввода.
    pub(super) reply: Option<Quote>,
    pub(super) reply_private: bool,
    /// Следующая отправка принадлежит пользователю и забирает ответ.
    pub(super) own_send: bool,
    /// После отправки лента прокручивается к новому сообщению.
    pub(super) to_end: bool,
    focus: bool,
    queued: Option<(Id, Event)>,
    paste_down: bool,
    paste_done: bool,
}

// ---------- Выделение в нарисованном тексте ----------

fn shape_count(ctx: &Context, layer: LayerId) -> usize {
    ctx.graphics(|g| g.get(layer).map_or(0, |l| l.next_idx().0))
}

fn slice(text: &str, range: &Range<usize>) -> String {
    text.chars().skip(range.start).take(range.len()).collect()
}

#[derive(Default)]
struct Joined {
    text: String,
    last: Option<Rect>,
}

impl Joined {
    fn push(&mut self, rect: Rect, piece: &str, row_h: f32) {
        if piece.is_empty() {
            return;
        }
        if let Some(last) = self.last {
            if last.bottom() <= rect.top() + 1.0 {
                self.text.push('\n');
                if rect.top() - last.bottom() > row_h * 0.5 {
                    self.text.push('\n');
                }
            } else if !self.text.ends_with(char::is_whitespace) && !piece.starts_with(|c: char| c.is_whitespace() || c.is_ascii_punctuation()) {
                self.text.push(' ');
            }
        }
        self.text.push_str(piece);
        self.last = Some(rect);
    }
}

fn highlight(galley: &mut Arc<Galley>, visuals: &egui::Visuals, range: &Range<usize>) {
    let end = galley.end().ccursor.index;
    let (a, b) = (range.start.min(end), range.end.min(end));
    if a < b {
        let cursor = CursorRange::two(galley.from_ccursor(CCursor::new(a)), galley.from_ccursor(CCursor::new(b)));
        paint_text_selection(galley, visuals, &cursor, None);
    }
}

fn hide_pointer(ctx: &Context) -> egui::PointerState {
    ctx.input_mut(|i| std::mem::take(&mut i.pointer))
}

fn show_pointer(ctx: &Context, saved: egui::PointerState) {
    ctx.input_mut(|i| i.pointer = saved);
}

fn right_press(ctx: &Context, layer: LayerId) -> Option<Pos2> {
    let pos = ctx.input(|i| if i.pointer.button_pressed(PointerButton::Secondary) { i.pointer.interact_pos() } else { None })?;
    (ctx.layer_id_at(pos).is_none_or(|l| l == layer)).then_some(pos)
}

// ---------- Поле ввода ----------

fn input_range(ctx: &Context, id: Id, text: &str) -> Range<usize> {
    let len = text.chars().count();
    match TextEditState::load(ctx, id).and_then(|s| s.cursor.char_range()) {
        Some(r) => {
            let [a, b] = r.sorted();
            a.index.min(len)..b.index.min(len)
        }
        None => len..len,
    }
}

fn set_input_range(ctx: &Context, id: Id, range: Range<usize>) {
    let mut state = TextEditState::load(ctx, id).unwrap_or_default();
    state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(range.start), CCursor::new(range.end))));
    state.store(ctx, id);
}

fn one_line(text: &str) -> String {
    text.trim_end_matches(['\r', '\n']).replace("\r\n", " ").replace(['\r', '\n'], " ")
}

fn key_down(vk: i32) -> bool {
    unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(vk) as u16 & 0x8000 != 0 }
}

// ---------- Цитата ----------

fn clip_quote(text: &str) -> String {
    let text = text.trim();
    if text.chars().count() <= QUOTE_MAX {
        return text.to_string();
    }
    format!("{}…", text.chars().take(QUOTE_MAX - 1).collect::<String>().trim_end())
}

fn author(quote: &Quote) -> &'static str {
    if quote.role == "user" { "Вы" } else { "Элфин" }
}

fn quote_galley(painter: &egui::Painter, quote: &Quote, width: f32, rows: usize) -> Arc<Galley> {
    let text = if quote.part {
        quote.text.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n")
    } else {
        quote.text.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let rows = if quote.part { rows } else { 1 };
    crate::i18n::raw(|| widgets::text_galley(painter, &text, FontId::proportional(14.0), MUTED, width, rows))
}

/// Ширина, нужная цитате внутри пузыря.
pub(super) fn quote_width(ui: &egui::Ui, quote: &Quote, max: f32) -> f32 {
    let max = max.min(if quote.part { 520.0 } else { 360.0 });
    let body = quote_galley(ui.painter(), quote, max - 24.0, 6).size().x;
    let head = widgets::text_width(ui, author(quote), semibold(13.0));
    (body.max(head) + 26.0).ceil().min(max)
}

/// Цитата над текстом отправленного сообщения.
pub(super) fn paint_quote(ui: &mut egui::Ui, quote: &Quote, width: f32) {
    let body = quote_galley(ui.painter(), quote, width - 24.0, 6);
    let (r, _) = ui.allocate_exact_size(Vec2::new(width, (body.size().y + 32.0).ceil()), Sense::hover());
    let p = ui.painter();
    p.rect_filled(r, 6.0, with_alpha(Color32::BLACK, 60));
    p.rect_filled(Rect::from_min_size(r.min, Vec2::new(3.0, r.height())), 1.5, ACCENT);
    p.tr_text(r.min + Vec2::new(13.0, 14.0), Align2::LEFT_CENTER, author(quote), semibold(13.0), ACCENT_SOFT);
    p.galley(r.min + Vec2::new(13.0, 25.0), body, MUTED);
}

fn temp_images() -> PathBuf {
    std::env::temp_dir().join(format!("elfin-paste-{}", std::process::id()))
}

/// Удаляет временные копии вставленных изображений.
pub(super) fn forget_temp_images() {
    let _ = std::fs::remove_dir_all(temp_images());
}

fn is_temp_image(path: &str) -> bool {
    Path::new(path).parent() == Some(temp_images().as_path())
}

impl ChatMenu {
    pub(super) fn close(&mut self) -> bool {
        self.menu.take().is_some()
    }

    pub(super) fn escape(&mut self, ctx: &Context) -> bool {
        let closed = self.close();
        if closed {
            ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
        }
        if !self.held.is_empty() {
            self.clear();
            return true;
        }
        closed
    }

    fn clear(&mut self) {
        self.span = None;
        self.held.clear();
        self.drag = None;
    }

    pub(super) fn reset(&mut self) {
        self.menu = None;
        self.clear();
        self.heights.clear();
        self.reply = None;
        self.reply_private = false;
    }

    pub(super) fn take_reply(&mut self) -> Option<(Quote, bool)> {
        if !std::mem::take(&mut self.own_send) {
            return None;
        }
        let private = std::mem::take(&mut self.reply_private);
        self.reply.take().map(|q| (q, private))
    }

    /// Вызывается перед отрисовкой ленты.
    pub(super) fn begin_list(&mut self, ui: &egui::Ui, list: Rect, blocked: bool) {
        let ctx = ui.ctx();
        self.blocks.clear();
        self.bubbles.clear();
        self.list = Some(list);
        self.press = if blocked { None } else { right_press(ctx, ui.layer_id()).filter(|p| list.contains(*p)) };
        let (left, pos, copy, shift) = ctx.input(|i| {
            (i.pointer.primary_pressed(), i.pointer.interact_pos(), i.events.iter().any(|e| matches!(e, Event::Copy | Event::Cut)), i.modifiers.shift)
        });
        if let (true, Some(p)) = (left, pos) {
            let on_menu = self.menu.as_ref().is_some_and(|m| m.rect.contains(p));
            // Правая полоса отдана прокрутке.
            let inside = !blocked && list.contains(p) && p.x < list.right() - GUTTER && ctx.layer_id_at(p).is_none_or(|l| l == ui.layer_id());
            if !on_menu {
                if inside && shift && self.span.is_some() {
                    self.drag = Some((p, true));
                } else {
                    self.clear();
                    if inside {
                        self.drag = Some((p, false));
                    }
                }
            }
        }
        if copy && !self.held.is_empty() && ctx.memory(|m| m.focused().is_none()) {
            ctx.copy_text(joined(&self.held));
        }
    }

    /// Рисует содержимое сообщения и запоминает его текст для выделения.
    pub(super) fn body(&mut self, ui: &mut egui::Ui, index: usize, paint: impl FnOnce(&mut egui::Ui)) {
        let ctx = ui.ctx().clone();
        let layer = ui.layer_id();
        let origin = ui.cursor().min;
        let clip = ui.clip_rect();
        let height = self.heights.get(&index).copied().unwrap_or(100_000.0);
        let near = origin.y < clip.bottom() && origin.y + height > clip.top();
        let active = self.span.is_some() || self.drag.is_some();
        // Пока тянут выделение, нужен и текст сообщений, ушедших за край ленты.
        let needed = self.span.is_some_and(|s| s.covers(index) || (self.drag.is_some() && s.anchor.index.abs_diff(index) <= 30));
        ui.style_mut().interaction.selectable_labels = false;
        if !near && !needed {
            paint(ui);
            self.heights.insert(index, ui.min_rect().bottom() - origin.y);
            crate::markdown::take_decor();
            return;
        }
        let start = shape_count(&ctx, layer);
        crate::markdown::take_decor();
        if active {
            // Текст за краем ленты тоже нужен, чтобы номера блоков не менялись при прокрутке.
            ui.set_clip_rect(Rect::from_x_y_ranges(clip.x_range(), (origin.y - 100.0)..=(origin.y + 100_000.0)));
        }
        paint(ui);
        ui.set_clip_rect(clip);
        self.heights.insert(index, ui.min_rect().bottom() - origin.y);
        let decor = crate::markdown::take_decor();
        let end = shape_count(&ctx, layer);
        let mut block = 0;
        ctx.graphics_mut(|g| {
            let list = g.entry(layer);
            for i in start..end {
                list.mutate_shape(egui::layers::ShapeIdx(i), |s| {
                    s.clip_rect = s.clip_rect.intersect(clip);
                    if decor.iter().any(|d| d.contains(&i)) {
                        return;
                    }
                    let Shape::Text(t) = &s.shape else { return };
                    if t.galley.text().trim().is_empty() {
                        return;
                    }
                    self.blocks.push(Block { index, block, shape: i, pos: t.pos, galley: t.galley.clone() });
                    block += 1;
                });
            }
        });
    }

    pub(super) fn place(&mut self, index: usize, rect: Rect) {
        self.bubbles.push(Bubble { index, rect });
    }

    fn follow_pointer(&mut self, ui: &egui::Ui) {
        let ctx = ui.ctx();
        let (pos, down, double, triple) = ctx.input(|i| {
            let p = &i.pointer;
            (p.interact_pos(), p.primary_down(), p.button_double_clicked(PointerButton::Primary), p.button_triple_clicked(PointerButton::Primary))
        });
        let Some(list) = self.list else { return };
        if let (Some((from, mut moving)), Some(p)) = (self.drag, pos) {
            if self.span.is_none() {
                self.span = mark_at(&self.blocks, from).map(|m| Span { anchor: m, head: m });
            }
            moving |= (p - from).length() > 4.0;
            if moving {
                let inside = Pos2::new(p.x, p.y.clamp(list.top() - 40.0, list.bottom().max(list.top()) + 40.0));
                if let (Some(span), Some(m)) = (self.span.as_mut(), mark_at(&self.blocks, inside)) {
                    span.head = m;
                }
                let push = if p.y < list.top() + 16.0 {
                    (list.top() + 16.0 - p.y).min(60.0)
                } else if p.y > list.bottom() - 16.0 {
                    -(p.y - list.bottom() + 16.0).min(60.0)
                } else {
                    0.0
                };
                if push != 0.0 && down {
                    ui.scroll_with_delta_animation(Vec2::new(0.0, push * 0.3), egui::style::ScrollAnimation::none());
                }
                ctx.set_cursor_icon(egui::CursorIcon::Text);
            } else if !down && (double || triple) {
                if let Some(b) = self.blocks.iter().find(|b| b.rect().expand(2.0).contains(p)) {
                    let r = if triple { 0..b.len() } else { word_at(b.galley.text(), b.galley.cursor_from_pos(p - b.pos).ccursor.index) };
                    self.span = Some(Span { anchor: b.mark(r.start), head: b.mark(r.end) });
                }
            }
            self.drag = down.then_some((from, moving));
        } else if !down {
            self.drag = None;
        }
        if self.drag.is_none() && ctx.output(|o| o.cursor_icon) == egui::CursorIcon::Default {
            let over = ctx.input(|i| i.pointer.hover_pos()).filter(|p| list.contains(*p));
            if over.is_some_and(|p| self.blocks.iter().any(|b| b.rect().contains(p)) && ctx.layer_id_at(p).is_none_or(|l| l == ui.layer_id())) {
                ctx.set_cursor_icon(egui::CursorIcon::Text);
            }
        }
    }

    fn paint_selection(&mut self, ui: &egui::Ui) {
        self.held.clear();
        let Some(span) = self.span else { return };
        if span.anchor == span.head {
            return;
        }
        let visuals = ui.visuals().clone();
        let mut out = Joined::default();
        let mut current = None;
        let mut held = Vec::new();
        let mut flush = |index: Option<usize>, out: &mut Joined| {
            let text = std::mem::take(out).text.trim().to_string();
            if let (Some(index), false) = (index, text.is_empty()) {
                held.push(Picked { index, text });
            }
        };
        ui.ctx().graphics_mut(|g| {
            let list = g.entry(ui.layer_id());
            for b in &self.blocks {
                let Some(range) = span.part(b.index, b.block, b.len()) else { continue };
                if current != Some(b.index) {
                    flush(current, &mut out);
                    current = Some(b.index);
                }
                let row_h = b.galley.rows.first().map_or(16.0, |r| r.rect.height());
                out.push(b.rect(), &slice(b.galley.text(), &range), row_h);
                list.mutate_shape(egui::layers::ShapeIdx(b.shape), |s| {
                    if let Shape::Text(t) = &mut s.shape {
                        highlight(&mut t.galley, &visuals, &range);
                    }
                });
            }
        });
        flush(current, &mut out);
        self.held = held;
    }

    pub(super) fn end_list(&mut self, ui: &egui::Ui, messages: &[ChatLine]) {
        let ctx = ui.ctx();
        self.follow_pointer(ui);
        self.paint_selection(ui);
        self.blocks.clear();
        let Some(at) = self.press.take() else { return };
        let picked = &self.held;
        let hit = self.bubbles.iter().find(|b| b.rect.contains(at)).map(|b| b.index);
        let several = picked.len() > 1;
        let Some(index) = hit.or_else(|| several.then(|| picked[0].index)) else { return };
        let Some(line) = messages.get(index) else { return };
        let selected = if several {
            joined(picked)
        } else {
            picked.iter().find(|p| p.index == index).map(|p| p.text.clone()).unwrap_or_default()
        };
        if selected.is_empty() {
            self.clear();
        }
        ctx.memory_mut(|m| m.stop_text_input());
        let can_reply = matches!(line.role.as_str(), "user" | "assistant");
        let text = if can_reply { crate::markdown::plain_text(&line.text) } else { tr(&line.text) };
        self.open(at, message_items(several, !selected.is_empty(), can_reply), Target::Message {
            index,
            text,
            role: line.role.clone(),
            private: line.private,
            selected,
        });
    }

    fn open(&mut self, at: Pos2, items: Items, target: Target) {
        self.menu = Some(Menu { at, rect: Rect::NOTHING, items, target, fresh: true, cursor: None });
    }
}

fn joined(picked: &[Picked]) -> String {
    picked.iter().map(|p| p.text.as_str()).collect::<Vec<_>>().join("\n\n")
}

impl JarvisApp {
    pub(super) fn chat_blocked(&self) -> bool {
        self.palette_open || self.close_dialog || self.restart_dialog || self.run_confirm.is_some()
            || self.chat_delete.is_some() || !self.confirm_id.is_empty() || self.models.covered() || self.updates.covered()
    }

    /// Высота полосы ответа над полем ввода.
    pub(super) fn reply_height(&self, painter: &egui::Painter, width: f32) -> f32 {
        match &self.chat_menu.reply {
            Some(q) => (quote_galley(painter, q, width - 116.0, 3).size().y + 36.0).ceil(),
            None => 0.0,
        }
    }

    pub(super) fn paint_reply_bar(&mut self, ui: &mut egui::Ui, r: Rect) {
        let Some(quote) = self.chat_menu.reply.clone() else { return };
        let p = ui.painter().clone();
        p.rect(r, 10.0, CARD, Stroke::new(1.0_f32, CARD_BORDER), egui::StrokeKind::Inside);
        paint_icon(&p, Rect::from_center_size(Pos2::new(r.left() + 28.0, r.center().y), Vec2::splat(18.0)), if quote.part { "quote" } else { "reply" }, ACCENT);
        p.rect_filled(Rect::from_min_size(r.min + Vec2::new(52.0, 9.0), Vec2::new(3.0, r.height() - 18.0)), 1.5, ACCENT);
        let head = if quote.role == "user" { "Ответ на своё сообщение" } else { "Ответ на сообщение Элфина" };
        p.tr_text(r.min + Vec2::new(66.0, 17.0), Align2::LEFT_CENTER, head, semibold(13.0), ACCENT_SOFT);
        p.galley(r.min + Vec2::new(66.0, 28.0), quote_galley(&p, &quote, r.width() - 116.0, 3), MUTED);
        let close = Rect::from_center_size(Pos2::new(r.right() - 26.0, r.center().y), Vec2::splat(30.0));
        if icon_action(ui, close, "reply-cancel", "close", ButtonKind::Ghost, "Отменить ответ") {
            self.chat_menu.reply = None;
            self.chat_menu.reply_private = false;
            self.chat_menu.focus = true;
        }
    }

    /// Поле ввода с контекстным меню и вставкой изображений.
    pub(super) fn chat_input(&mut self, ui: &mut egui::Ui, field: Rect, area: Rect, id: Id, hint: &str, font: f32) -> egui::Response {
        let ctx = ui.ctx().clone();
        if std::mem::take(&mut self.chat_menu.focus) {
            ctx.memory_mut(|m| m.request_focus(id));
            let len = self.draft.chars().count();
            set_input_range(&ctx, id, len..len);
        }
        if let Some((target, event)) = self.chat_menu.queued.take() {
            if target == id {
                ctx.memory_mut(|m| m.request_focus(id));
                ctx.input_mut(|i| i.events.push(event));
            }
        }
        let focused = ctx.memory(|m| m.has_focus(id));
        let before = input_range(&ctx, id, &self.draft);
        let press = if self.chat_blocked() { None } else { right_press(&ctx, ui.layer_id()).filter(|p| area.contains(*p)) };
        let open = matches!(&self.chat_menu.menu, Some(Menu { target: Target::Input { id: t }, .. }) if *t == id);

        // egui не сообщает о нажатии Ctrl+V, когда в буфере нет текста, но сообщает об отпускании клавиши.
        let (ctrl, shift, active, released, pasted) = ctx.input(|i| {
            let released = i.events.iter().any(|e| match e {
                Event::Key { key: Key::V, pressed: false, modifiers, .. } => modifiers.ctrl || modifiers.command,
                Event::Key { key: Key::Insert, pressed: false, modifiers, .. } => modifiers.shift,
                _ => false,
            });
            (i.modifiers.ctrl, i.modifiers.shift, i.focused, released, i.events.iter().any(|e| matches!(e, Event::Paste(_))))
        });
        let ready = !open && (focused || (ctx.memory(|m| m.focused().is_none()) && !self.chat_blocked()));
        let down = ready && active && ((ctrl && key_down(0x56)) || (shift && key_down(0x2D)));
        let pressed = down && !self.chat_menu.paste_down;
        self.chat_menu.paste_down = down;
        if ready {
            let late = released && !self.chat_menu.paste_done;
            if pressed || pasted {
                self.chat_menu.paste_done = pasted;
            }
            if ((pressed || late) && !pasted && !clipboard::has_text() && clipboard::has_attachment()) || (pasted && clipboard::has_files()) {
                ctx.input_mut(|i| i.events.retain(|e| !matches!(e, Event::Paste(_))));
                self.chat_menu.paste_done = true;
                self.paste_attachment(clipboard::read());
                if !focused {
                    self.chat_menu.focus = true;
                }
            }
            if released {
                self.chat_menu.paste_done = false;
            }
        }

        let keep = press.is_some() && focused && !before.is_empty();
        let hidden = (keep || open).then(|| hide_pointer(&ctx));
        let mut keys = Vec::new();
        if open {
            ctx.memory_mut(|m| m.request_focus(id));
            ctx.input_mut(|i| {
                let (k, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut i.events).into_iter().partition(|e| {
                    matches!(e, Event::Key { .. } | Event::Text(_) | Event::Paste(_) | Event::Copy | Event::Cut | Event::Ime(_))
                });
                keys = k;
                i.events = rest;
            });
        }
        let response = widgets::text_input(ui, field, id, &mut self.draft, hint, font);
        if let Some(saved) = hidden {
            show_pointer(&ctx, saved);
        }
        if open {
            ctx.input_mut(|i| i.events.extend(keys));
        }
        if let Some(at) = press {
            if !focused && !field.contains(at) {
                let len = self.draft.chars().count();
                set_input_range(&ctx, id, len..len);
            }
            ctx.memory_mut(|m| m.request_focus(id));
            self.chat_menu.clear();
            let selected = !input_range(&ctx, id, &self.draft).is_empty();
            self.chat_menu.open(at, input_items(clipboard::available(), selected, !self.draft.is_empty()), Target::Input { id });
        }
        response
    }

    /// Прикрепляет файлы или изображение из буфера. Текст возвращает обратно.
    fn paste_attachment(&mut self, clip: Clip) -> Option<String> {
        if !self.demo && matches!(clip, Clip::Files(_) | Clip::Image(_)) {
            self.load_models();
            self.request_server_status();
        }
        let attached = self.attachments.len();
        match clip {
            Clip::Text(text) => return Some(text),
            Clip::Files(files) => {
                let before = self.attachments.len();
                for f in files.into_iter().filter(|f| f.is_file()) {
                    let f = f.display().to_string();
                    if !self.attachments.contains(&f) {
                        self.attachments.push(f);
                    }
                }
                if self.attachments.len() > before {
                    self.toast("Файл прикреплён.");
                }
            }
            Clip::Image(img) => {
                let dir = temp_images();
                let name = format!("image-{}.png", chrono::Local::now().format("%Y%m%d-%H%M%S-%3f"));
                let path = dir.join(name);
                match std::fs::create_dir_all(&dir).map_err(|e| e.to_string()).and_then(|_| img.save(&path).map_err(|e| e.to_string())) {
                    Ok(()) => {
                        self.attachments.push(path.display().to_string());
                        self.toast("Изображение прикреплено.");
                    }
                    Err(e) => self.toast(format!("Не удалось вставить изображение: {e}")),
                }
            }
            Clip::Empty => {}
        }
        if self.attachments.len() > attached {
            self.show_attachments();
        }
        None
    }

    /// Вложения видны только в чате, поэтому из обзора переходим туда.
    pub(super) fn show_attachments(&mut self) {
        if self.command_scene() && self.visual != "command" {
            self.set_page("chat");
            self.chat_menu.focus = true;
        }
    }

    /// Предупреждение рядом с приложенным изображением, если модель его не увидит.
    pub(super) fn blind_hint(&self) -> Option<&'static str> {
        if self.demo || !self.attachments.iter().any(|a| crate::markdown::is_image(a)) {
            return None;
        }
        match self.models.cloud_vision(self.web_mode == "offline")? {
            Some(sees) => (!sees).then_some("Выбранная модель не видит изображения"),
            None => (self.server_status.pid.is_some() && !self.server_status.vision).then_some("Модель не видит изображения. Включите профиль «Зрение» в разделе «Сервис»"),
        }
    }

    pub(super) fn drop_attachments(&mut self) {
        for path in self.attachments.drain(..).filter(|p| is_temp_image(p)) {
            let _ = std::fs::remove_file(path);
        }
    }

    /// Изображения копируются в хранилище чата и остаются в истории.
    /// Возвращает разметку вложений для ленты.
    pub(super) fn keep_pictures(&mut self, private: bool) -> String {
        let dir = self.root.join("runtime").join(crate::chats::ATTACHMENTS).join(&self.chats.active);
        let keep = !private && !self.demo;
        let mut out = String::new();
        for path in self.attachments.iter_mut() {
            let from = PathBuf::from(path.as_str());
            let name = from.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if keep && crate::markdown::is_image(path) {
                let ext = from.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
                let to = dir.join(format!("{}.{ext}", uuid::Uuid::new_v4().simple()));
                if std::fs::create_dir_all(&dir).and_then(|_| std::fs::copy(&from, &to)).is_ok() {
                    if is_temp_image(path) {
                        let _ = std::fs::remove_file(&from);
                    }
                    *path = to.display().to_string();
                    out.push_str(&format!("\n{}", crate::markdown::picture_markdown(&name, &to)));
                    continue;
                }
            }
            out.push_str(&format!("\n{}", attachment_markdown(path)));
        }
        out
    }

    pub(super) fn paint_chat_menu(&mut self, ctx: &Context) {
        let shown = std::mem::take(&mut self.chat_menu.shown);
        if !shown || self.chat_blocked() {
            self.chat_menu.menu = None;
            return;
        }
        let Some(menu) = self.chat_menu.menu.as_mut() else { return };
        let font = FontId::proportional(14.5);
        let painter = ctx.layer_painter(LayerId::background());
        let widest = menu.items.iter().flatten().map(|(a, _)| painter.layout_no_wrap(tr(a.label()), font.clone(), TEXT).size().x).fold(0.0, f32::max);
        let width = (widest + 64.0).max(190.0).ceil();
        let height: f32 = menu.items.iter().map(|i| if i.is_some() { ROW_H } else { SEP_H }).sum::<f32>() + 12.0;
        let size = Vec2::new(width + 12.0, height);
        let screen = ctx.screen_rect().shrink(6.0);
        let mut at = menu.at;
        if at.x + size.x > screen.right() {
            at.x = (at.x - size.x).max(screen.left());
        }
        if at.y + size.y > screen.bottom() {
            at.y = (at.y - size.y).max(screen.top());
        }
        let rect = Rect::from_min_size(at, size);
        menu.rect = rect;

        let usable: Vec<usize> = (0..menu.items.len()).filter(|i| matches!(menu.items[*i], Some((_, true)))).collect();
        let (down, up, enter, outside, wheel) = ctx.input(|i| (
            i.key_pressed(Key::ArrowDown),
            i.key_pressed(Key::ArrowUp),
            i.key_pressed(Key::Enter),
            i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !rect.contains(p)),
            i.raw_scroll_delta != Vec2::ZERO,
        ));
        if (down || up) && !usable.is_empty() {
            let n = usable.len();
            let now = menu.cursor.and_then(|c| usable.iter().position(|u| *u == c));
            let next = match (now, down) {
                (None, true) => 0,
                (None, false) => n - 1,
                (Some(k), true) => (k + 1) % n,
                (Some(k), false) => (k + n - 1) % n,
            };
            menu.cursor = Some(usable[next]);
        }
        let mut chosen = if enter { menu.cursor.and_then(|c| menu.items[c]).map(|(a, _)| a) } else { None };
        let fresh = std::mem::take(&mut menu.fresh);
        let (items, cursor) = (menu.items.clone(), menu.cursor);
        egui::Area::new(Id::new("chat-menu"))
            .order(egui::Order::Foreground)
            .fixed_pos(rect.min)
            .constrain(false)
            .fade_in(false)
            .show(ctx, |ui| {
                let (outer, _) = ui.allocate_exact_size(size, Sense::click());
                let p = ui.painter().clone();
                p.add(widgets::shadow().as_shape(outer, 10.0));
                p.rect(outer, 10.0, POPUP, Stroke::new(1.0_f32, BORDER), egui::StrokeKind::Inside);
                let mut y = outer.top() + 6.0;
                for (i, item) in items.iter().enumerate() {
                    let Some((act, enabled)) = *item else {
                        p.hline(outer.left() + 12.0..=outer.right() - 12.0, y + SEP_H * 0.5, Stroke::new(1.0_f32, CARD_BORDER));
                        y += SEP_H;
                        continue;
                    };
                    let row = Rect::from_min_size(Pos2::new(outer.left() + 6.0, y), Vec2::new(width, ROW_H));
                    y += ROW_H;
                    let hit = ui.interact(row, Id::new(("chat-menu-row", i)), if enabled { Sense::click() } else { Sense::hover() });
                    let hot = enabled && (hit.hovered() || cursor == Some(i));
                    if hot {
                        p.rect_filled(row, 6.0, NAV_SELECTED);
                    }
                    if enabled && hit.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    let color = if enabled { TEXT } else { with_alpha(DIM, 120) };
                    let tint = if !enabled { color } else if hot { ACCENT } else { MUTED };
                    paint_icon(&p, Rect::from_center_size(Pos2::new(row.left() + 18.0, row.center().y), Vec2::splat(15.0)), act.icon(), tint);
                    p.tr_text(Pos2::new(row.left() + 38.0, row.center().y), Align2::LEFT_CENTER, act.label(), font.clone(), color);
                    if enabled && hit.clicked() {
                        chosen = Some(act);
                    }
                }
            });
        if let Some(act) = chosen {
            if let Some(menu) = self.chat_menu.menu.take() {
                self.run_chat_menu(ctx, menu.target, act);
            }
        } else if !fresh && (outside || wheel) {
            self.chat_menu.menu = None;
        }
    }

    pub(super) fn chat_menu_shown(&mut self) {
        self.chat_menu.shown = true;
    }

    fn run_chat_menu(&mut self, ctx: &Context, target: Target, act: Act) {
        match target {
            Target::Message { index, text, role, private, selected } => match act {
                Act::Reply | Act::ReplyQuote => {
                    let part = act == Act::ReplyQuote;
                    let source = if part && !selected.is_empty() { &selected } else { &text };
                    if models::looks_like_key(source) {
                        self.toast("Похоже на ключ API. Такое сообщение нельзя цитировать.");
                        return;
                    }
                    self.chat_menu.reply = Some(Quote { text: clip_quote(source), role, part });
                    self.chat_menu.reply_private = private;
                    self.chat_menu.clear();
                    self.chat_menu.focus = true;
                }
                Act::Copy => {
                    // При выделении нескольких сообщений единственный пункт копирует выделенное.
                    ctx.copy_text(if self.chat_menu.held.len() > 1 { selected } else { text });
                }
                Act::CopySelected => ctx.copy_text(selected),
                Act::SelectAll => {
                    self.chat_menu.span = Some(Span { anchor: Mark { index, block: 0, at: 0 }, head: Mark { index, block: usize::MAX, at: usize::MAX } });
                    self.chat_menu.held = vec![Picked { index, text }];
                }
                _ => {}
            },
            Target::Input { id } => {
                ctx.memory_mut(|m| m.request_focus(id));
                let range = input_range(ctx, id, &self.draft);
                match act {
                    Act::Copy => ctx.copy_text(slice(&self.draft, &range)),
                    Act::Cut => self.chat_menu.queued = Some((id, Event::Cut)),
                    Act::SelectAll => set_input_range(ctx, id, 0..self.draft.chars().count()),
                    Act::Paste => {
                        if let Some(text) = self.paste_attachment(clipboard::read()) {
                            self.chat_menu.queued = Some((id, Event::Paste(one_line(&text))));
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn acts(items: &Items) -> Vec<Act> {
        items.iter().flatten().map(|(a, _)| *a).collect()
    }

    #[test]
    fn menus_have_expected_items() {
        use Act::*;
        assert_eq!(acts(&message_items(false, false, true)), [Reply, ReplyQuote, Copy, CopySelected, SelectAll]);
        assert_eq!(message_items(false, false, true)[4], Some((CopySelected, false)));
        assert_eq!(acts(&message_items(true, true, true)), [Copy]);
        assert_eq!(acts(&input_items(true, true, true)), [Paste, Copy, Cut, SelectAll]);
    }

    #[test]
    fn labels_are_translated() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("locales");
        let en = crate::i18n::load(&dir, "en").unwrap();
        let all = [Act::Reply, Act::ReplyQuote, Act::Copy, Act::CopySelected, Act::SelectAll, Act::Paste, Act::Cut];
        let extra = ["Вы", "Ответ на своё сообщение", "Ответ на сообщение Элфина", "Отменить ответ", "Изображение прикреплено.",
            "Убрать вложения", "Модель не видит изображения. Включите профиль «Зрение» в разделе «Сервис»", "Выбранная модель не видит изображения", "Что на этом изображении?", "Похоже на ключ API. Такое сообщение нельзя цитировать.", "Не удалось вставить изображение: x"];
        for s in all.iter().map(|a| a.label()).chain(extra) {
            let out = en.tr(s);
            assert!(!out.chars().any(|c| ('а'..='я').contains(&c.to_lowercase().next().unwrap())), "{s} -> {out}");
        }
    }

    fn frame(ctx: &Context, events: Vec<Event>, mut paint: impl FnMut(&mut egui::Ui)) {
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))), events, ..Default::default() };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| paint(ui));
        });
    }

    fn button(pos: Pos2, button: PointerButton, pressed: bool) -> Event {
        Event::PointerButton { pos, button, pressed, modifiers: Default::default() }
    }

    #[test]
    fn spans_cover_messages_between() {
        let m = |index, block, at| Mark { index, block, at };
        let s = Span { anchor: m(3, 0, 4), head: m(1, 1, 2) };
        assert_eq!(s.part(1, 0, 9), None);
        assert_eq!(s.part(1, 1, 9), Some(2..9));
        assert_eq!(s.part(2, 5, 9), Some(0..9));
        assert_eq!(s.part(3, 0, 9), Some(0..4));
        assert_eq!(word_at("раз два три", 5), 4..7);
    }

    #[test]
    fn right_click_keeps_selection_across_messages() {
        let ctx = Context::default();
        let lines = [ChatLine::new("user", "alpha beta gamma"), ChatLine::new("assistant", "delta epsilon zeta")];
        let mut menu = ChatMenu::default();
        let mut rects = Vec::new();
        let step = |menu: &mut ChatMenu, events: Vec<Event>| {
            let mut got = Vec::new();
            frame(&ctx, events, |ui| {
                got.clear();
                let list = ui.max_rect();
                menu.begin_list(ui, list, false);
                for (i, l) in lines.iter().enumerate() {
                    let mut r = Rect::NOTHING;
                    // Сообщения стоят у разных краёв, как в чате.
                    ui.horizontal(|ui| {
                        ui.add_space(if i == 0 { 400.0 } else { 0.0 });
                        menu.body(ui, i, |ui| r = ui.label(l.text.as_str()).rect);
                    });
                    menu.place(i, r);
                    got.push(r);
                    ui.add_space(20.0);
                }
                menu.end_list(ui, &lines);
            });
            got
        };
        for _ in 0..2 {
            rects = step(&mut menu, vec![]);
        }
        // Указатель идёт вниз мимо второго сообщения.
        let (a, b) = (rects[0].left_center() + Vec2::new(1.0, 0.0), Pos2::new(rects[0].left(), rects[1].center().y));
        step(&mut menu, vec![Event::PointerMoved(a)]);
        step(&mut menu, vec![button(a, PointerButton::Primary, true)]);
        step(&mut menu, vec![Event::PointerMoved(b)]);
        step(&mut menu, vec![Event::PointerMoved(b)]);
        step(&mut menu, vec![button(b, PointerButton::Primary, false)]);
        step(&mut menu, vec![]);
        assert_eq!(menu.held.len(), 2);
        step(&mut menu, vec![button(b, PointerButton::Secondary, true)]);
        step(&mut menu, vec![button(b, PointerButton::Secondary, false)]);
        let open = menu.menu.as_ref().unwrap();
        assert_eq!(acts(&open.items), [Act::Copy]);
        let Target::Message { selected, .. } = &open.target else { panic!() };
        assert_eq!(selected, "alpha beta gamma\n\ndelta epsilon zeta");
    }

    #[test]
    fn reply_goes_only_with_own_message() {
        let mut menu = ChatMenu { reply: Some(Quote { text: "q".into(), role: "user".into(), part: false }), ..Default::default() };
        assert!(menu.take_reply().is_none());
        menu.own_send = true;
        assert_eq!(menu.take_reply().unwrap().0.text, "q");
        assert!(menu.reply.is_none());
        assert_eq!(one_line("a\r\nb\n"), "a b");
        assert_eq!(clip_quote(&"я".repeat(5000)).chars().count(), QUOTE_MAX);
    }
}
