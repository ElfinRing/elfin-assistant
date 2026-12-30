use std::path::{Path, PathBuf};

use egui::{
    Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, TextStyle, Ui, Vec2,
};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};

use crate::theme::*;

#[derive(Clone, Debug)]
enum Block {
    Markdown(String),
    Heading(usize, String),
    Code(String, String),
    Quote(String),
    Chart(String),
    Mermaid(String),
    Table(Vec<Vec<String>>),
}

thread_local! {
    static DECOR: std::cell::RefCell<Vec<std::ops::Range<usize>>> = Default::default();
}

fn shapes(ui: &Ui) -> usize {
    let layer = ui.layer_id();
    ui.ctx().graphics(|g| g.get(layer).map_or(0, |l| l.next_idx().0))
}

/// Подписи, нарисованные напрямую: в выделение текста они не входят.
fn decor(ui: &mut Ui, paint: impl FnOnce(&mut Ui)) {
    let start = shapes(ui);
    paint(ui);
    let end = shapes(ui);
    DECOR.with(|d| {
        let mut d = d.borrow_mut();
        if d.len() > 512 {
            d.clear();
        }
        d.push(start..end);
    });
}

pub fn take_decor() -> Vec<std::ops::Range<usize>> {
    DECOR.with(|d| std::mem::take(&mut *d.borrow_mut()))
}

pub fn is_image(path: &str) -> bool {
    is_image_path(Path::new(path))
}

pub fn install(ctx: &egui::Context) {
    egui_extras::install_image_loaders(ctx);
}

pub fn paint_rich(
    ui: &mut Ui,
    cache: &mut CommonMarkCache,
    text: &str,
    wrap_w: f32,
    allow_remote: bool,
) {
    ui.set_max_width(wrap_w);
    {
        let style = ui.style_mut();
        style.text_styles.insert(TextStyle::Body, FontId::proportional(16.0));
        style.text_styles.insert(TextStyle::Button, FontId::proportional(14.0));
        style.text_styles.insert(TextStyle::Heading, semibold(22.0));
        style.text_styles.insert(TextStyle::Small, FontId::proportional(14.0));
        style.text_styles.insert(TextStyle::Monospace, FontId::monospace(15.5));
        style.spacing.item_spacing = Vec2::new(8.0, 10.0);
        style.spacing.interact_size = Vec2::new(20.0, 20.0);
        style.spacing.button_padding = Vec2::new(4.0, 2.0);
        // Жирный текст в egui отличается только цветом, поэтому обычный чуть приглушён.
        style.visuals.override_text_color = None;
        style.visuals.widgets.noninteractive.fg_stroke.color = Color32::from_rgb(0xC4, 0xD2, 0xE0);
        style.visuals.widgets.active.fg_stroke.color = Color32::WHITE;
        style.visuals.code_bg_color = mix(SURFACE2, ACCENT, 0.14);
        style.visuals.extreme_bg_color = PANEL;
        style.visuals.faint_bg_color = mix(PANEL, CONTROL, 0.6);
        style.visuals.widgets.noninteractive.corner_radius = 6.0.into();
    }
    let prepared = prepare_markdown(text, allow_remote);
    for (i, block) in split_blocks(&prepared).into_iter().enumerate() {
        if matches!(&block, Block::Markdown(body) if body.trim().is_empty()) {
            continue;
        }
        ui.push_id(i, |ui| match block {
            Block::Markdown(body) => {
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    CommonMarkViewer::new()
                        .max_image_width(Some(wrap_w.clamp(80.0, 480.0) as usize))
                        .default_width(Some(wrap_w.max(80.0) as usize))
                        .show(ui, cache, body.trim_matches('\n'));
                });
            }
            Block::Heading(level, title) => {
                if i > 0 {
                    ui.add_space(4.0);
                }
                let size = [22.0, 19.5, 17.5, 16.0][level.min(4) - 1];
                ui.add(egui::Label::new(RichText::new(title).font(semibold(size)).color(TEXT)).wrap());
            }
            Block::Quote(body) => {
                let r = egui::Frame::NONE
                    .inner_margin(egui::Margin { left: 14, right: 0, top: 2, bottom: 2 })
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.visuals_mut().widgets.noninteractive.fg_stroke.color = DIM;
                        CommonMarkViewer::new().default_width(Some((wrap_w - 14.0).max(80.0) as usize)).show(ui, cache, &body);
                    })
                    .response
                    .rect;
                ui.painter().rect_filled(Rect::from_min_size(r.min, Vec2::new(3.0, r.height())), 1.5, BORDER_ACTIVE);
            }
            Block::Code(lang, body) => paint_code(ui, &lang, &body, wrap_w),
            Block::Chart(body) => decor(ui, |ui| paint_chart(ui, &body, wrap_w)),
            Block::Mermaid(body) => decor(ui, |ui| paint_mermaid(ui, &body, wrap_w)),
            Block::Table(rows) => paint_table(ui, cache, &rows, wrap_w, allow_remote),
        });
    }
    open_clicked_url(ui);
}

/// Ширина простого сообщения без блочной разметки, чтобы пузырь облегал текст.
pub fn natural_width(ui: &Ui, text: &str, max_w: f32) -> Option<f32> {
    let trimmed = text.trim();
    if trimmed.is_empty() || looks_rich(trimmed) {
        return None;
    }
    let blocky = trimmed.lines().any(|line| {
        let l = line.trim_start();
        l.starts_with(['#', '-', '+', '>']) || l.starts_with("* ") || l.starts_with("___")
            || l.chars().next().is_some_and(|c| c.is_ascii_digit()) && (l.contains(". ") || l.contains(") "))
    });
    if blocky {
        return None;
    }
    let plain = trimmed.replace("**", "").replace("__", "").replace('`', "").replace('*', "");
    let galley = ui.painter().layout(plain, FontId::proportional(16.0), TEXT, (max_w - 4.0).max(40.0));
    Some((galley.size().x + 4.0).ceil().max(16.0))
}

fn paint_code(ui: &mut Ui, lang: &str, body: &str, wrap_w: f32) {
    let code = body.trim_end_matches('\n');
    egui::Frame::NONE
        .fill(PANEL)
        .stroke(Stroke::new(1.0_f32, CARD_BORDER))
        .corner_radius(8.0)
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            let inner = (wrap_w - 30.0).max(80.0);
            ui.set_width(inner);
            ui.spacing_mut().item_spacing.y = 6.0;
            let (head, _) = ui.allocate_exact_size(Vec2::new(inner, 20.0), Sense::hover());
            decor(ui, |ui| {
                ui.painter().text(head.left_center(), Align2::LEFT_CENTER, if lang.is_empty() { crate::i18n::tr("код") } else { lang.to_string() }, FontId::proportional(13.0), DIM);
            });
            let id = ui.id().with("copied");
            let now = ui.input(|i| i.time);
            let copied = ui.data(|d| d.get_temp::<f64>(id)).is_some_and(|t| now - t < 1.5);
            let btn = Rect::from_min_max(Pos2::new(head.right() - 96.0, head.top()), head.max);
            let hit = ui.interact(btn, id.with("btn"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            if hit.clicked() {
                ui.ctx().copy_text(code.to_owned());
                ui.data_mut(|d| d.insert_temp(id, now));
            }
            let (caption, color) = if copied { ("Скопировано", OK) } else { ("Копировать", if hit.hovered() { ACCENT_SOFT } else { DIM }) };
            decor(ui, |ui| {
                ui.painter().text(head.right_center(), Align2::RIGHT_CENTER, crate::i18n::tr(caption), FontId::proportional(13.0), color);
            });
            ui.style_mut().text_styles.insert(TextStyle::Monospace, FontId::monospace(14.5));
            let theme = egui_extras::syntax_highlighting::CodeTheme::from_style(ui.style());
            let mut job = egui_extras::syntax_highlighting::highlight(ui.ctx(), ui.style(), &theme, code, lang);
            job.wrap.max_width = inner;
            ui.add(egui::Label::new(job).wrap());
        });
}

pub fn looks_rich(text: &str) -> bool {
    let lower = text.to_lowercase();
    text.contains("```")
        || text.contains("](")
        || text.contains("![")
        || text.contains("|")
        || text.contains("http://")
        || text.contains("https://")
        || lower.contains("chart")
        || lower.contains("mermaid")
}

pub fn attachment_markdown(path: &str) -> String {
    let file = Path::new(path);
    let name = file
        .file_name()
        .and_then(|v| v.to_str())
        .unwrap_or("файл");
    let fallback = crate::i18n::tr(name);
    let name = if file.file_name().and_then(|v| v.to_str()).is_none() { fallback.as_str() } else { name };
    if is_image_path(file) {
        picture_markdown(name, file)
    } else {
        format!("[{name}]({})", file_uri(file))
    }
}

/// Ссылка на изображение в тексте сообщения.
pub fn picture_markdown(name: &str, file: &Path) -> String {
    format!("![{}]({})", name.replace(['[', ']'], "_"), file_uri(file))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    /// Локальный файл; `None` — изображение из сети или встроенное в текст.
    pub file: Option<PathBuf>,
    pub url: String,
    pub name: String,
}

static STORE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Каталог изображений чатов: в нём ищутся файлы после переноса программы.
pub fn set_picture_store(dir: PathBuf) {
    let _ = STORE.set(dir);
}

fn picture(label: &str, url: &str, allow_remote: bool) -> Option<Picture> {
    let url = url.trim().trim_start_matches('<').trim_end_matches('>');
    let lower = url.to_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("data:image/") {
        return safe_image_url(url, allow_remote).map(|url| Picture { file: None, url, name: label.trim().to_string() });
    }
    let raw = url.strip_prefix("file:///").or_else(|| url.strip_prefix("file://")).unwrap_or(url);
    let mut file = PathBuf::from(raw.replace('/', "\\"));
    // Относительный путь считается от рабочей папки, как и в обычной разметке.
    if !lower.starts_with("file:") && !file.has_root() && !raw.contains(':') && is_image_path(&file) && file.is_file() {
        file = std::path::absolute(&file).ok()?;
    }
    let text = file.to_string_lossy();
    // Сетевые пути не открываются: обращение к ним раскрывает учётные данные Windows.
    if text.starts_with("\\\\") || !file.is_absolute() || !is_image_path(&file) {
        return None;
    }
    if text.contains('%') && !file.exists() {
        file = PathBuf::from(percent_decode(raw).replace('/', "\\"));
    }
    if let (Some(store), Some(dir), Some(name)) = (STORE.get(), file.parent(), file.file_name()) {
        if dir.parent().and_then(|d| d.file_name()) == store.file_name() {
            if let Some(chat) = dir.file_name() {
                file = store.join(chat).join(name);
            }
        }
    }
    let name = if label.trim().is_empty() { file.file_name()?.to_string_lossy().into_owned() } else { label.trim().to_string() };
    Some(Picture { file: Some(file), url: String::new(), name })
}

/// Отделяет изображения от остального текста сообщения.
pub fn split_pictures(text: &str, allow_remote: bool) -> (std::borrow::Cow<'_, str>, Vec<Picture>) {
    use std::borrow::Cow;
    if !text.contains("![") {
        return (Cow::Borrowed(text), Vec::new());
    }
    let mut pics = Vec::new();
    let mut out: Vec<String> = Vec::new();
    let mut in_fence = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
        }
        if in_fence || !line.contains("![") {
            out.push(line.to_string());
            continue;
        }
        let (mut kept, mut rest, before) = (String::new(), line, pics.len());
        while let Some(i) = rest.find("![") {
            let tail = &rest[i + 2..];
            let Some(mid) = tail.find("](") else { break };
            let target = &tail[mid + 2..];
            // В имени файла бывают скобки: у отдельной строки конец ссылки совпадает с концом строки.
            let whole = line.trim().len() == rest.len() - i && rest.ends_with(')') && !target.contains("![");
            let Some(end) = (if whole { Some(target.len() - 1) } else { target.find(')') }) else { break };
            let stop = i + 2 + mid + 2 + end + 1;
            match picture(&tail[..mid], &target[..end], allow_remote) {
                Some(pic) => {
                    kept.push_str(&rest[..i]);
                    pics.push(pic);
                }
                None => kept.push_str(&rest[..stop]),
            }
            rest = &rest[stop..];
        }
        kept.push_str(rest);
        if pics.len() == before || !kept.trim().is_empty() {
            out.push(kept);
        }
    }
    if pics.is_empty() {
        return (Cow::Borrowed(text), pics);
    }
    (Cow::Owned(out.join("\n").trim().to_string()), pics)
}

/// Текст сообщения для копирования и цитирования: без разметки, но с переносами, кодом и адресами ссылок.
pub fn plain_text(text: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut in_fence = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            out.push(line.to_string());
            continue;
        }
        if trimmed.starts_with("![") && trimmed.contains(crate::chats::ATTACHMENTS) && split_pictures(trimmed, false).0.is_empty() {
            continue;
        }
        if is_table_line(line) {
            let cells = split_table_cells(line);
            if !is_table_sep(&cells) {
                out.push(cells.iter().map(|c| plain_inline(c)).collect::<Vec<_>>().join("\t"));
            }
            continue;
        }
        let mut body = line.trim_end();
        if let Some((_, title)) = heading_line(trimmed) {
            out.push(plain_inline(&title));
            continue;
        }
        if trimmed.starts_with('>') {
            body = trimmed.trim_start_matches('>').trim_start();
        }
        out.push(plain_inline(body));
    }
    let joined = out.join("\n").trim().to_string();
    if joined.is_empty() { text.trim().to_string() } else { joined }
}

fn plain_inline(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let image = chars[i] == '!' && chars.get(i + 1) == Some(&'[');
        let at = if image { i + 1 } else { i };
        if chars[at] == '[' {
            if let Some((used, label)) = plain_label(&chars[at..]) {
                let whole: String = chars[at..at + used].iter().collect();
                let url = whole.rsplit_once("](").map_or("", |(_, u)| u.trim_end_matches(')')).trim();
                out.push_str(&label);
                if !image && (url.starts_with("http://") || url.starts_with("https://")) && url != label {
                    out.push_str(&format!(" ({url})"));
                }
                i = at + used;
                continue;
            }
        }
        if chars[i] == '`' {
            i += 1;
            continue;
        }
        if matches!(chars[i], '*' | '~') && chars.get(i + 1) == Some(&chars[i]) {
            i += 2;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

pub fn plain_speech(text: &str) -> String {
    let mut out = String::new();
    let mut in_fence = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let mut cleaned = trimmed.to_string();
        cleaned = cleaned.replace("**", "").replace("__", "").replace('`', "");
        cleaned = strip_md_links(&cleaned);
        if cleaned.starts_with('#') {
            cleaned = cleaned.trim_start_matches('#').trim().to_string();
        }
        if cleaned.starts_with("|") {
            cleaned = cleaned.replace('|', " ");
        }
        if !cleaned.is_empty() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(&cleaned);
        }
    }
    if out.is_empty() {
        text.trim().to_string()
    } else {
        out
    }
}

fn prepare_markdown(text: &str, allow_remote: bool) -> String {
    let mut out = String::new();
    let mut in_fence = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            out.push_str(line);
            out.push('\n');
            continue;
        }
        if in_fence {
            out.push_str(line);
            out.push('\n');
            continue;
        }
        let mut prepared = rewrite_links(line, allow_remote);
        prepared = autolink_bare_urls(&prepared);
        out.push_str(&prepared);
        out.push('\n');
    }
    out
}

fn flush_markdown(blocks: &mut Vec<Block>, markdown: &mut String) {
    if !markdown.trim().is_empty() {
        blocks.extend(split_tables(markdown));
    }
    markdown.clear();
}

fn heading_line(line: &str) -> Option<(usize, String)> {
    let level = line.chars().take_while(|c| *c == '#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let title = line[level..].strip_prefix(' ')?.trim().trim_end_matches('#').trim();
    if title.is_empty() || title.contains("](") {
        return None;
    }
    Some((level, title.replace("**", "").replace('`', "")))
}

fn split_blocks(text: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut markdown = String::new();
    let mut lines = text.lines().peekable();
    let mut in_nested = false;
    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        if let Some(lang) = fence_lang(trimmed) {
            let special = lang == "chart" || lang == "mermaid";
            if special || (line.starts_with("```") && !in_nested) {
                flush_markdown(&mut blocks, &mut markdown);
                let mut body = String::new();
                let mut closed = false;
                for inner in lines.by_ref() {
                    if inner.trim() == "```" {
                        closed = true;
                        break;
                    }
                    body.push_str(inner);
                    body.push('\n');
                }
                match lang.as_str() {
                    "chart" if closed => blocks.push(Block::Chart(body)),
                    "mermaid" if closed => blocks.push(Block::Mermaid(body)),
                    _ => blocks.push(Block::Code(lang, body)),
                }
                continue;
            }
            in_nested = !in_nested;
        } else if !in_nested {
            if line.starts_with('>') && !trimmed.starts_with("> [!") && !trimmed.starts_with(">[!") {
                flush_markdown(&mut blocks, &mut markdown);
                let strip = |l: &str| format!("{}\n", l.trim_start_matches('>').trim_start());
                let mut body = strip(line);
                while let Some(next) = lines.peek().filter(|l| l.starts_with('>')) {
                    body.push_str(&strip(next));
                    lines.next();
                }
                blocks.push(Block::Quote(body));
                continue;
            }
            if let Some((level, title)) = heading_line(line) {
                flush_markdown(&mut blocks, &mut markdown);
                blocks.push(Block::Heading(level, title));
                continue;
            }
        }
        markdown.push_str(line);
        markdown.push('\n');
    }
    flush_markdown(&mut blocks, &mut markdown);
    if blocks.is_empty() {
        blocks.push(Block::Markdown(text.to_string()));
    }
    blocks
}

fn split_tables(text: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut markdown = String::new();
    let mut table: Vec<Vec<String>> = Vec::new();
    for line in text.lines() {
        if is_table_line(line) {
            if !markdown.trim().is_empty() {
                blocks.push(Block::Markdown(std::mem::take(&mut markdown)));
            } else {
                markdown.clear();
            }
            let cells = split_table_cells(line);
            if !is_table_sep(&cells) {
                table.push(cells);
            }
            continue;
        }
        push_table_or_text(&mut blocks, &mut markdown, &mut table);
        markdown.push_str(line);
        markdown.push('\n');
    }
    push_table_or_text(&mut blocks, &mut markdown, &mut table);
    if !markdown.trim().is_empty() {
        blocks.push(Block::Markdown(markdown));
    }
    blocks
}

fn push_table_or_text(blocks: &mut Vec<Block>, markdown: &mut String, table: &mut Vec<Vec<String>>) {
    if table.len() >= 2 {
        blocks.push(Block::Table(std::mem::take(table)));
        return;
    }
    for row in table.drain(..) {
        markdown.push_str(&row.join(" | "));
        markdown.push('\n');
    }
}

fn is_table_line(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.starts_with('|') && trimmed.ends_with('|') && trimmed.matches('|').count() >= 2
}

fn split_table_cells(line: &str) -> Vec<String> {
    line.trim()
        .trim_matches('|')
        .split('|')
        .map(|cell| cell.trim().to_string())
        .collect()
}

fn is_table_sep(cells: &[String]) -> bool {
    !cells.is_empty()
        && cells.iter().all(|cell| {
            let compact: String = cell.chars().filter(|c| !c.is_whitespace()).collect();
            !compact.is_empty() && compact.chars().all(|c| c == '-' || c == ':')
        })
}

fn paint_table(
    ui: &mut Ui,
    cache: &mut CommonMarkCache,
    rows: &[Vec<String>],
    wrap_w: f32,
    allow_remote: bool,
) {
    if rows.is_empty() {
        return;
    }
    let cols = rows.iter().map(|r| r.len()).max().unwrap_or(1).max(1);
    let pad = 14.0;
    let font = FontId::proportional(15.0);
    let mut widths: Vec<f32> = (0..cols)
        .map(|c| {
            rows.iter()
                .filter_map(|r| r.get(c))
                .map(|cell| ui.painter().layout_no_wrap(strip_md_links(cell).replace('*', ""), semibold(15.0), TEXT).size().x)
                .fold(48.0_f32, f32::max)
                .ceil()
                + 6.0
        })
        .collect();
    let room = (wrap_w - 2.0 - pad * 2.0 * cols as f32).max(40.0 * cols as f32);
    let total: f32 = widths.iter().sum();
    if total > room {
        let even = room / cols as f32;
        let fixed: f32 = widths.iter().filter(|w| **w <= even).sum();
        let flex = (total - fixed).max(1.0);
        for w in widths.iter_mut().filter(|w| **w > even) {
            *w = ((*w / flex) * (room - fixed)).max(40.0).floor();
        }
    }
    let table_w = widths.iter().sum::<f32>() + pad * 2.0 * cols as f32;
    egui::Frame::NONE
        .fill(PANEL)
        .stroke(Stroke::new(1.0_f32, CARD_BORDER))
        .corner_radius(8.0)
        .show(ui, |ui| {
            ui.set_width(table_w);
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.style_mut().text_styles.insert(TextStyle::Body, font.clone());
            for (row_idx, row) in rows.iter().enumerate() {
                let origin = ui.cursor().min;
                let bg = ui.painter().add(egui::Shape::Noop);
                let mut x = origin.x;
                let mut height: f32 = 20.0;
                for (c, w) in widths.iter().enumerate() {
                    let cell = row.get(c).map(String::as_str).unwrap_or("");
                    let mut child = ui.new_child(
                        egui::UiBuilder::new()
                            .id_salt((row_idx, c))
                            .max_rect(Rect::from_min_size(Pos2::new(x + pad, origin.y + 8.0), Vec2::new(*w, 4000.0)))
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                    );
                    child.set_width(*w);
                    child.spacing_mut().item_spacing.y = 2.0;
                    if row_idx == 0 {
                        child.add(egui::Label::new(RichText::new(cell.replace("**", "")).font(semibold(15.0)).color(TEXT)).wrap());
                    } else {
                        paint_rich_inline(&mut child, cache, cell, allow_remote);
                    }
                    height = height.max(child.min_rect().height());
                    x += w + pad * 2.0;
                }
                let r = Rect::from_min_size(origin, Vec2::new(table_w, (height + 16.0).ceil()));
                if row_idx == 0 {
                    ui.painter().set(bg, egui::epaint::RectShape::filled(r, egui::CornerRadius { nw: 7, ne: 7, sw: 0, se: 0 }, CONTROL));
                } else if row_idx > 1 {
                    ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0_f32, CARD_BORDER));
                }
                ui.advance_cursor_after_rect(r);
            }
        });
}

fn paint_rich_inline(ui: &mut Ui, cache: &mut CommonMarkCache, text: &str, allow_remote: bool) {
    CommonMarkViewer::new().show(ui, cache, &prepare_markdown(text, allow_remote));
}

fn fence_lang(line: &str) -> Option<String> {
    let rest = line.strip_prefix("```")?;
    let lang = rest
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim()
        .to_lowercase();
    Some(lang)
}

fn rewrite_links(line: &str, allow_remote: bool) -> String {
    let mut out = String::new();
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let image = chars[i] == '!' && i + 1 < chars.len() && chars[i + 1] == '[';
        let link = chars[i] == '[';
        if image || link {
            if let Some((consumed, rendered)) = parse_md_target(&chars[i..], image, allow_remote) {
                out.push_str(&rendered);
                i += consumed;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn parse_md_target(chars: &[char], image: bool, allow_remote: bool) -> Option<(usize, String)> {
    let start = if image { 2 } else { 1 };
    let mut i = start;
    while i < chars.len() && chars[i] != ']' {
        i += 1;
    }
    if i + 1 >= chars.len() || chars[i] != ']' || chars[i + 1] != '(' {
        return None;
    }
    let label: String = chars[start..i].iter().collect();
    i += 2;
    let url_start = i;
    while i < chars.len() && chars[i] != ')' {
        i += 1;
    }
    if i >= chars.len() {
        return None;
    }
    let raw_url: String = chars[url_start..i].iter().collect();
    let consumed = i + 1;
    let url = raw_url.trim();
    if image {
        if let Some(safe) = safe_image_url(url, allow_remote) {
            return Some((consumed, format!("![{label}]({safe})")));
        }
        let lower = url.to_lowercase();
        if lower.starts_with("https://") || lower.starts_with("http://") {
            // Картинку, которую нельзя загрузить самой, пользователь может открыть по ссылке.
            let shown = if label.trim().is_empty() { url } else { label.as_str() };
            return Some((consumed, format!("[{shown}]({url})")));
        }
        return Some((consumed, label));
    }
    if let Some(safe) = safe_href(url) {
        return Some((consumed, format!("[{label}]({safe})")));
    }
    Some((consumed, label))
}

fn autolink_bare_urls(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(idx) = find_bare_url(rest) {
        out.push_str(&rest[..idx]);
        let tail = &rest[idx..];
        let end = tail
            .find(|c: char| c.is_whitespace() || matches!(c, ')' | ']' | '"' | '\'' | '<' | '>'))
            .unwrap_or(tail.len());
        let mut url = &tail[..end];
        while url.ends_with(['.', ',', ';', ':']) {
            url = &url[..url.len() - 1];
        }
        if url.is_empty() {
            out.push_str(&tail[..1]);
            rest = &tail[1..];
            continue;
        }
        let already = out.ends_with("](") || out.ends_with('(');
        if already {
            out.push_str(url);
        } else {
            out.push_str(&format!("[{url}]({url})"));
        }
        rest = &tail[url.len()..];
    }
    out.push_str(rest);
    out
}

fn find_bare_url(text: &str) -> Option<usize> {
    let http = text.find("https://");
    let http2 = text.find("http://");
    match (http, http2) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn safe_href(url: &str) -> Option<String> {
    let trimmed = url.trim();
    let lower = trimmed.to_lowercase();
    if lower.starts_with("javascript:") || lower.starts_with("data:") || lower.starts_with("vbscript:") {
        return None;
    }
    if lower.starts_with("https://") || lower.starts_with("http://") {
        return Some(trimmed.to_string());
    }
    if lower.starts_with("file:") {
        return local_file_from_url(trimmed).map(|path| file_uri(&path));
    }
    let path = PathBuf::from(trimmed);
    if path.exists() {
        return Some(file_uri(&path));
    }
    None
}

fn safe_image_url(url: &str, allow_remote: bool) -> Option<String> {
    let trimmed = url.trim();
    let lower = trimmed.to_lowercase();
    if lower.starts_with("data:image/") {
        return Some(trimmed.to_string());
    }
    if lower.starts_with("https://") || lower.starts_with("http://") {
        return if allow_remote {
            Some(trimmed.to_string())
        } else {
            None
        };
    }
    if lower.starts_with("file:") {
        return local_file_from_url(trimmed)
            .filter(|path| path.is_file() && is_image_path(path))
            .map(|path| file_uri(&path));
    }
    let path = PathBuf::from(trimmed);
    if path.is_file() && is_image_path(&path) {
        return Some(file_uri(&path));
    }
    None
}

fn local_file_from_url(url: &str) -> Option<PathBuf> {
    let trimmed = url.trim();
    let raw = trimmed
        .strip_prefix("file:///")
        .or_else(|| trimmed.strip_prefix("file://"))
        .unwrap_or(trimmed);
    [raw.to_string(), percent_decode(raw)]
        .into_iter()
        .map(|s| PathBuf::from(s.replace('/', "\\")))
        .find(|path| path.is_absolute() && path.exists())
}

fn percent_decode(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = text.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn file_uri(path: &Path) -> String {
    let text = path.display().to_string().replace('\\', "/");
    if text.starts_with('/') {
        format!("file://{text}")
    } else {
        format!("file:///{text}")
    }
}

fn is_image_path(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|v| v.to_str())
            .unwrap_or("")
            .to_lowercase()
            .as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp"
    )
}

fn strip_md_links(text: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '!' && i + 1 < chars.len() && chars[i + 1] == '[' {
            if let Some((consumed, label)) = plain_label(&chars[i + 1..]) {
                out.push_str(&label);
                i += consumed + 1;
                continue;
            }
        }
        if chars[i] == '[' {
            if let Some((consumed, label)) = plain_label(&chars[i..]) {
                out.push_str(&label);
                i += consumed;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn plain_label(chars: &[char]) -> Option<(usize, String)> {
    if chars.first() != Some(&'[') {
        return None;
    }
    let mut i = 1;
    while i < chars.len() && chars[i] != ']' {
        i += 1;
    }
    if i + 1 >= chars.len() || chars[i + 1] != '(' {
        return None;
    }
    let label: String = chars[1..i].iter().collect();
    i += 2;
    while i < chars.len() && chars[i] != ')' {
        i += 1;
    }
    if i >= chars.len() {
        return None;
    }
    Some((i + 1, label))
}

/// Веб-ссылки открывает egui. Остальные ссылки из ответа не уходят в систему напрямую.
fn open_clicked_url(ui: &Ui) {
    let mut local = None;
    ui.ctx().output_mut(|out| {
        out.commands.retain(|cmd| {
            let egui::OutputCommand::OpenUrl(open) = cmd else { return true };
            let lower = open.url.trim().to_lowercase();
            if lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("mailto:") {
                return true;
            }
            local = local_file_from_url(&open.url);
            false
        });
    });
    if let Some(path) = local {
        // Файл открывает окно: для программ и скриптов оно спросит подтверждение.
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(CLICKED_FILE), path));
    }
}

const CLICKED_FILE: &str = "markdown-clicked-file";

/// Локальный файл, по ссылке на который кликнули.
pub fn take_clicked_file(ctx: &egui::Context) -> Option<PathBuf> {
    ctx.data_mut(|d| d.remove_temp::<PathBuf>(egui::Id::new(CLICKED_FILE)))
}

pub fn open_http(url: &str) -> Result<(), String> {
    let mut cmd = std::process::Command::new("cmd");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.args(["/C", "start", "", url]);
    cmd.spawn().map_err(|e| e.to_string())?;
    Ok(())
}

fn paint_chart(ui: &mut Ui, body: &str, wrap_w: f32) {
    let spec = parse_chart(body);
    egui::Frame::NONE
        .fill(PANEL)
        .stroke(Stroke::new(1.0_f32, CARD_BORDER))
        .corner_radius(8.0)
        .inner_margin(egui::Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_max_width((wrap_w - 30.0).clamp(80.0, 560.0));
            ui.spacing_mut().item_spacing = Vec2::new(10.0, 8.0);
            if !spec.title.is_empty() {
                ui.label(RichText::new(&spec.title).color(TEXT).font(semibold(15.0)));
            }
            match spec.kind.as_str() {
                "pie" => paint_pie(ui, &spec.rows, wrap_w),
                "line" => paint_line(ui, &spec.rows, wrap_w),
                _ => paint_bars(ui, &spec.rows, wrap_w),
            }
        });
}

fn paint_mermaid(ui: &mut Ui, body: &str, wrap_w: f32) {
    let kind = body
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .to_lowercase();
    if kind.starts_with("pie") {
        paint_chart(ui, &mermaid_pie_to_chart(body), wrap_w);
        return;
    }
    if kind.starts_with("xychart") {
        paint_chart(ui, &mermaid_xy_to_chart(body), wrap_w);
        return;
    }
    paint_flowchart(ui, body, wrap_w);
}

struct ChartSpec {
    kind: String,
    title: String,
    rows: Vec<(String, f32)>,
}

fn parse_chart(body: &str) -> ChartSpec {
    let mut spec = ChartSpec {
        kind: "bar".into(),
        title: String::new(),
        rows: Vec::new(),
    };
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_lowercase();
        if lower == "bar" || lower == "line" || lower == "pie" {
            spec.kind = lower;
            continue;
        }
        if let Some(title) = trimmed.strip_prefix("title:").or_else(|| trimmed.strip_prefix("title ")) {
            spec.title = title.trim().trim_matches('"').to_string();
            continue;
        }
        if let Some((label, value)) = split_pair(trimmed) {
            spec.rows.push((label, value));
        }
    }
    spec
}

fn mermaid_pie_to_chart(body: &str) -> String {
    let mut out = String::from("pie\n");
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.to_lowercase().starts_with("pie") {
            if let Some(title) = trimmed.split("title").nth(1) {
                out.push_str("title: ");
                out.push_str(title.trim());
                out.push('\n');
            }
            continue;
        }
        if let Some((label, value)) = split_pair(&trimmed.replace('"', "")) {
            out.push_str(&format!("{label}: {value}\n"));
        }
    }
    out
}

fn mermaid_xy_to_chart(body: &str) -> String {
    let mut kind = "bar";
    let mut title = String::new();
    let mut labels: Vec<String> = Vec::new();
    let mut values: Vec<f32> = Vec::new();
    for line in body.lines() {
        let trimmed = line.trim();
        let lower = trimmed.to_lowercase();
        if lower.starts_with("title") {
            title = trimmed
                .split_once(char::is_whitespace)
                .map(|(_, rest)| rest.trim().trim_matches('"').to_string())
                .unwrap_or_default();
        } else if lower.starts_with("x-axis") {
            labels = bracket_items(trimmed);
        } else if lower.starts_with("bar") {
            kind = "bar";
            values = bracket_items(trimmed)
                .into_iter()
                .filter_map(|item| item.parse().ok())
                .collect();
        } else if lower.starts_with("line") {
            kind = "line";
            values = bracket_items(trimmed)
                .into_iter()
                .filter_map(|item| item.parse().ok())
                .collect();
        }
    }
    let mut out = format!("{kind}\n");
    if !title.is_empty() {
        out.push_str(&format!("title: {title}\n"));
    }
    for (idx, value) in values.iter().enumerate() {
        let label = labels.get(idx).cloned().unwrap_or_else(|| format!("{}", idx + 1));
        out.push_str(&format!("{label}: {value}\n"));
    }
    out
}

fn bracket_items(line: &str) -> Vec<String> {
    let Some(start) = line.find('[') else {
        return Vec::new();
    };
    let Some(end) = line.rfind(']') else {
        return Vec::new();
    };
    line[start + 1..end]
        .split(',')
        .map(|item| item.trim().trim_matches('"').to_string())
        .filter(|item| !item.is_empty())
        .collect()
}

fn split_pair(line: &str) -> Option<(String, f32)> {
    let cleaned = line.trim().trim_start_matches("- ").replace('"', "");
    let (label, value) = cleaned
        .rsplit_once(':')
        .or_else(|| cleaned.rsplit_once('='))
        .or_else(|| cleaned.rsplit_once(','))?;
    let number = value
        .trim()
        .trim_end_matches('%')
        .replace(',', ".")
        .parse::<f32>()
        .ok()?;
    let name = label.trim().to_string();
    if name.is_empty() {
        None
    } else {
        Some((name, number))
    }
}

fn paint_bars(ui: &mut Ui, rows: &[(String, f32)], wrap_w: f32) {
    if rows.is_empty() {
        ui.label(RichText::new(crate::i18n::tr("В графике нет чисел.")).color(MUTED).size(13.0));
        return;
    }
    let max = rows
        .iter()
        .map(|(_, value)| value.abs())
        .fold(0.0_f32, f32::max)
        .max(0.001);
    let width = ui.available_width().min(wrap_w).max(160.0);
    let font = FontId::proportional(14.0);
    let measure = |ui: &Ui, s: &str| ui.painter().layout_no_wrap(s.to_owned(), font.clone(), TEXT).size().x.ceil();
    let label_w = rows.iter().map(|(l, _)| measure(ui, l)).fold(40.0_f32, f32::max).min(width * 0.35);
    let value_w = rows.iter().map(|(_, v)| measure(ui, &format_num(*v))).fold(24.0_f32, f32::max);
    let bar_max = (width - label_w - value_w - 24.0).max(40.0);
    for (label, value) in rows {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 22.0), Sense::hover());
        let p = ui.painter();
        crate::widgets::text_fit(p, rect.left_center(), Align2::LEFT_CENTER, label, font.clone(), MUTED, label_w + 1.0);
        let track = Rect::from_min_size(Pos2::new(rect.left() + label_w + 12.0, rect.center().y - 5.0), Vec2::new(bar_max, 10.0));
        p.rect_filled(track, 5.0, CONTROL);
        let bar_w = (bar_max * (value.abs() / max)).max(4.0);
        p.rect_filled(Rect::from_min_size(track.min, Vec2::new(bar_w, 10.0)), 5.0, ACCENT);
        p.text(rect.right_center(), Align2::RIGHT_CENTER, format_num(*value), font.clone(), TEXT);
    }
}

fn paint_line(ui: &mut Ui, rows: &[(String, f32)], wrap_w: f32) {
    if rows.len() < 2 {
        paint_bars(ui, rows, wrap_w);
        return;
    }
    let width = ui.available_width().min(wrap_w).max(140.0);
    let height = 120.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let max = rows.iter().map(|(_, v)| *v).fold(f32::MIN, f32::max);
    let min = rows.iter().map(|(_, v)| *v).fold(f32::MAX, f32::min);
    let span = (max - min).abs().max(0.001);
    let mut points = Vec::new();
    for (idx, (_, value)) in rows.iter().enumerate() {
        let x = rect.left() + 10.0 + (rect.width() - 20.0) * (idx as f32 / (rows.len() - 1) as f32);
        let y = rect.bottom() - 8.0 - (rect.height() - 16.0) * ((*value - min) / span);
        points.push(Pos2::new(x, y));
    }
    ui.painter()
        .rect_stroke(rect, 6.0, Stroke::new(1.0_f32, CARD_BORDER), egui::StrokeKind::Inside);
    ui.painter()
        .add(egui::Shape::line(points.clone(), Stroke::new(2.0, ACCENT)));
    for point in points {
        ui.painter().circle_filled(point, 3.0, ACCENT_SOFT);
    }
    ui.horizontal_wrapped(|ui| {
        for (label, value) in rows {
            ui.label(
                RichText::new(format!("{label}: {}", format_num(*value)))
                    .color(MUTED)
                    .size(12.0),
            );
        }
    });
}

fn paint_pie(ui: &mut Ui, rows: &[(String, f32)], wrap_w: f32) {
    let total: f32 = rows.iter().map(|(_, value)| value.max(0.0)).sum();
    if total <= 0.0 {
        ui.label(RichText::new(crate::i18n::tr("В круговой диаграмме нет чисел.")).color(MUTED).size(13.0));
        return;
    }
    let size = (wrap_w * 0.42).clamp(120.0, 180.0);
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
        let center = rect.center();
        let radius = size * 0.42;
        let colors = [ACCENT, ACCENT_SOFT, OK, WARN, SELECTED, BORDER_ACTIVE];
        let mut angle = -std::f32::consts::FRAC_PI_2;
        for (idx, (_, value)) in rows.iter().enumerate() {
            let sweep = (value.max(0.0) / total) * std::f32::consts::TAU;
            let color = colors[idx % colors.len()];
            let steps = ((sweep / 0.18).ceil() as usize).max(3);
            let mut mesh = egui::Mesh::default();
            let center_idx = mesh.vertices.len() as u32;
            mesh.colored_vertex(center, color);
            for step in 0..=steps {
                let a = angle + sweep * (step as f32 / steps as f32);
                mesh.colored_vertex(
                    Pos2::new(center.x + radius * a.cos(), center.y + radius * a.sin()),
                    color,
                );
            }
            for step in 0..steps {
                mesh.add_triangle(center_idx, center_idx + 1 + step as u32, center_idx + 2 + step as u32);
            }
            ui.painter().add(egui::Shape::mesh(mesh));
            angle += sweep;
        }
        ui.vertical(|ui| {
            let colors = [ACCENT, ACCENT_SOFT, OK, WARN, SELECTED, BORDER_ACTIVE];
            for (idx, (label, value)) in rows.iter().enumerate() {
                ui.horizontal(|ui| {
                    let (swatch, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                    ui.painter()
                        .rect_filled(swatch, 2.0, colors[idx % colors.len()]);
                    ui.label(
                        RichText::new(format!("{label}: {}", format_num(*value)))
                            .color(TEXT)
                            .size(13.0),
                    );
                });
            }
        });
    });
}

fn paint_flowchart(ui: &mut Ui, body: &str, wrap_w: f32) {
    let graph = parse_flowchart(body);
    egui::Frame::NONE
        .fill(PANEL)
        .stroke(Stroke::new(1.0_f32, CARD_BORDER))
        .corner_radius(8.0)
        .inner_margin(egui::Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_max_width((wrap_w - 30.0).max(80.0));
            ui.spacing_mut().item_spacing.y = 4.0;
            if graph.nodes.is_empty() {
                ui.label(RichText::new(body.trim()).color(TEXT).size(13.0).monospace());
                return;
            }
            let _ = graph.horizontal;
            let node_w = (wrap_w - 36.0).clamp(120.0, 280.0);
            for (idx, node) in graph.nodes.iter().enumerate() {
                let galley = crate::widgets::text_galley(ui.painter(), node, FontId::proportional(14.0), TEXT, node_w - 20.0, 3);
                let (rect, _) = ui.allocate_exact_size(Vec2::new(node_w, (galley.size().y + 14.0).max(34.0)), Sense::hover());
                ui.painter().rect(rect, 6.0, CONTROL, Stroke::new(1.0_f32, BORDER_ACTIVE), egui::StrokeKind::Inside);
                ui.painter().galley(rect.center() - galley.size() * 0.5, galley, TEXT);
                if idx + 1 < graph.nodes.len() {
                    let (a, _) = ui.allocate_exact_size(Vec2::new(node_w, 18.0), Sense::hover());
                    ui.painter().text(a.center(), Align2::CENTER_CENTER, "↓", FontId::proportional(15.0), ACCENT);
                }
            }
            if !graph.edges.is_empty() && graph.nodes.len() > 1 {
                ui.add_space(4.0);
                for (from, to) in &graph.edges {
                    ui.label(
                        RichText::new(format!("{from} → {to}"))
                            .color(MUTED)
                            .size(12.0),
                    );
                }
            }
        });
}

struct FlowGraph {
    horizontal: bool,
    nodes: Vec<String>,
    edges: Vec<(String, String)>,
}

fn parse_flowchart(body: &str) -> FlowGraph {
    let mut graph = FlowGraph {
        horizontal: false,
        nodes: Vec::new(),
        edges: Vec::new(),
    };
    let mut labels = std::collections::HashMap::<String, String>::new();
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_lowercase();
        if lower.starts_with("flowchart") || lower.starts_with("graph") {
            graph.horizontal = lower.contains("lr") || lower.contains("rl");
            continue;
        }
        if lower.starts_with("subgraph") || lower == "end" {
            continue;
        }
        let normalized = trimmed
            .replace("-->", " -> ")
            .replace("---", " -> ")
            .replace("-.->", " -> ");
        let parts: Vec<&str> = normalized.split("->").map(str::trim).filter(|p| !p.is_empty()).collect();
        if parts.len() >= 2 {
            let mut ids = Vec::new();
            for part in parts {
                let (id, label) = parse_node(part);
                labels.entry(id.clone()).or_insert(label);
                if !graph.nodes.iter().any(|item| item == labels.get(&id).unwrap()) {
                    graph.nodes.push(labels.get(&id).cloned().unwrap_or(id.clone()));
                }
                ids.push(id);
            }
            for pair in ids.windows(2) {
                let from = labels.get(&pair[0]).cloned().unwrap_or(pair[0].clone());
                let to = labels.get(&pair[1]).cloned().unwrap_or(pair[1].clone());
                graph.edges.push((from, to));
            }
        } else {
            let (id, label) = parse_node(trimmed);
            labels.entry(id.clone()).or_insert(label.clone());
            if !graph.nodes.contains(&label) {
                graph.nodes.push(label);
            }
        }
    }
    graph
}

fn parse_node(raw: &str) -> (String, String) {
    let text = raw.trim().trim_end_matches(';');
    let id_end = text
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(text.len());
    let id = if id_end == 0 {
        text.to_string()
    } else {
        text[..id_end].to_string()
    };
    let label = text
        .find(['[', '(', '{'])
        .and_then(|start| {
            let end = text.rfind([']', ')', '}'])?;
            Some(text[start + 1..end].trim().trim_matches('"').to_string())
        })
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| id.clone());
    (id, label)
}

fn format_num(value: f32) -> String {
    if (value - value.round()).abs() < 0.001 {
        format!("{}", value.round() as i64)
    } else {
        format!("{value:.1}")
    }
}

#[cfg(test)]
mod remote_image_tests {
    use super::prepare_markdown;

    #[test]
    fn remote_images_load_only_when_allowed() {
        let text = "![кот](https://example.com/cat.png)";
        assert!(prepare_markdown(text, true).contains(text));
        let held = prepare_markdown(text, false);
        assert!(!held.contains("![") && held.contains("[кот](https://example.com/cat.png)"));
    }
}
