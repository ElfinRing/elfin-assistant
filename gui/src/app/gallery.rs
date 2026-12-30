//! Изображения в чате: миниатюры в ленте и отдельное окно просмотра.

use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};

use egui::load::{SizeHint, SizedTexture, TexturePoll};
use egui::{Context, TextureHandle, TextureOptions, ViewportBuilder, ViewportId};
use image::{DynamicImage, ImageDecoder, ImageReader};

use super::*;
use crate::i18n::{fmt, tr};
use crate::markdown::Picture;

const THUMB_PX: u32 = 640;
const FULL_PX: u32 = 4096;
const THUMB: Vec2 = Vec2::new(280.0, 220.0);
const THUMB_SMALL: Vec2 = Vec2::new(180.0, 150.0);
const GAP: f32 = 6.0;
const MAX_BYTES: u64 = 80 * 1024 * 1024;

enum Slot {
    Loading(Option<Vec2>),
    Ready { tex: TextureHandle, size: Vec2 },
    Failed,
}

enum Shown {
    Loading(Option<Vec2>),
    Ready(SizedTexture),
    Failed,
}

type Done = (PathBuf, bool, Option<(egui::ColorImage, Vec2)>);

struct Viewer {
    pictures: Vec<Picture>,
    at: usize,
    chat: String,
    fresh: bool,
}

pub(super) struct Gallery {
    thumbs: HashMap<PathBuf, Slot>,
    full: HashMap<PathBuf, Slot>,
    tx: Sender<Done>,
    rx: Receiver<Done>,
    viewer: Option<Viewer>,
    /// Миниатюра, по которой щёлкнули: сообщение и номер изображения в нём.
    clicked: Option<(usize, usize)>,
    icon: Option<Arc<egui::IconData>>,
}

impl Default for Gallery {
    fn default() -> Self {
        let (tx, rx) = channel();
        Self { thumbs: HashMap::new(), full: HashMap::new(), tx, rx, viewer: None, clicked: None, icon: None }
    }
}

fn reader(path: &Path) -> Option<ImageReader<std::io::BufReader<std::fs::File>>> {
    if std::fs::metadata(path).ok()?.len() > MAX_BYTES {
        return None;
    }
    ImageReader::open(path).ok()?.with_guessed_format().ok()
}

/// Размер изображения без полного чтения файла.
fn dimensions(path: &Path) -> Option<Vec2> {
    let mut d = reader(path)?.into_decoder().ok()?;
    let (w, h) = d.dimensions();
    use image::metadata::Orientation::*;
    let turned = matches!(d.orientation().ok()?, Rotate90 | Rotate270 | Rotate90FlipH | Rotate270FlipH);
    let (w, h) = if turned { (h, w) } else { (w, h) };
    (w > 0 && h > 0).then(|| Vec2::new(w as f32, h as f32))
}

fn decode(path: &Path, limit: u32) -> Option<(egui::ColorImage, Vec2)> {
    let mut d = reader(path)?.into_decoder().ok()?;
    let turn = d.orientation().ok()?;
    let mut img = DynamicImage::from_decoder(d).ok()?;
    img.apply_orientation(turn);
    let size = Vec2::new(img.width() as f32, img.height() as f32);
    if img.width() > limit || img.height() > limit {
        img = img.thumbnail(limit, limit);
    }
    let rgba = img.to_rgba8();
    Some((egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw()), size))
}

fn fit(size: Vec2, room: Vec2, grow: bool) -> Vec2 {
    let k = (room.x / size.x.max(1.0)).min(room.y / size.y.max(1.0));
    size * if grow { k } else { k.min(1.0) }
}

/// Размер миниатюры: вписывается в рамку, но не становится слишком мелкой.
fn thumb_size(size: Option<Vec2>, room: Vec2) -> Vec2 {
    let size = fit(size.unwrap_or(Vec2::new(4.0, 3.0) * 100.0), room, size.is_none());
    size.max(Vec2::splat(48.0).min(room)).round()
}

/// Раскладывает миниатюры рядами. Возвращает места и общий размер.
fn arrange(sizes: &[Option<Vec2>], width: f32) -> (Vec<Rect>, Vec2) {
    let base = if sizes.len() > 1 { THUMB_SMALL } else { THUMB };
    let room = Vec2::new(base.x.min(width), base.y);
    let (mut x, mut y, mut row, mut total) = (0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32);
    let mut out = Vec::new();
    for s in sizes {
        let t = thumb_size(*s, room);
        if x > 0.0 && x + t.x > width {
            (x, y, row) = (0.0, y + row + GAP, 0.0);
        }
        out.push(Rect::from_min_size(Pos2::new(x, y), t));
        total = total.max(x + t.x);
        row = row.max(t.y);
        x += t.x + GAP;
    }
    (out, Vec2::new(total, y + row))
}

/// Обрезка по центру, чтобы заполнить рамку без искажений.
fn cover(size: Vec2, frame: Vec2) -> Rect {
    let k = (frame.x / size.x).max(frame.y / size.y);
    Rect::from_center_size(Pos2::new(0.5, 0.5), frame / (size * k))
}

fn step(at: usize, len: usize, by: isize) -> usize {
    (at as isize + by).clamp(0, len.saturating_sub(1) as isize) as usize
}

impl Gallery {
    fn poll(&mut self, ctx: &Context) {
        while let Ok((path, full, got)) = self.rx.try_recv() {
            let map = if full { &mut self.full } else { &mut self.thumbs };
            if let Some(slot) = map.get_mut(&path) {
                *slot = match got {
                    Some((img, size)) => Slot::Ready { tex: ctx.load_texture(path.display().to_string(), img, TextureOptions::LINEAR), size },
                    None => Slot::Failed,
                };
            }
        }
    }

    fn get(&mut self, ctx: &Context, pic: &Picture, full: bool) -> Shown {
        let Some(path) = &pic.file else {
            return match ctx.try_load_texture(&pic.url, TextureOptions::LINEAR, SizeHint::default()) {
                Ok(TexturePoll::Ready { texture }) => Shown::Ready(texture),
                Ok(TexturePoll::Pending { size }) => Shown::Loading(size),
                Err(_) => Shown::Failed,
            };
        };
        let map = if full { &mut self.full } else { &mut self.thumbs };
        let slot = map.entry(path.clone()).or_insert_with(|| {
            let Some(size) = dimensions(path) else { return Slot::Failed };
            let (tx, ctx, path) = (self.tx.clone(), ctx.clone(), path.clone());
            let limit = if full { FULL_PX.min(ctx.input(|i| i.max_texture_side) as u32) } else { THUMB_PX };
            std::thread::spawn(move || {
                let got = decode(&path, limit);
                let _ = tx.send((path, full, got));
                ctx.request_repaint();
            });
            Slot::Loading(Some(size))
        });
        match slot {
            Slot::Loading(s) => Shown::Loading(*s),
            Slot::Ready { tex, size } => Shown::Ready(SizedTexture::new(tex.id(), *size)),
            Slot::Failed => Shown::Failed,
        }
    }

    pub(super) fn layout(&mut self, ctx: &Context, pics: &[Picture], width: f32) -> (Vec<Rect>, Vec2) {
        self.poll(ctx);
        let sizes: Vec<Option<Vec2>> = pics
            .iter()
            .map(|p| match self.get(ctx, p, false) {
                Shown::Ready(t) => Some(t.size),
                Shown::Loading(s) => s,
                Shown::Failed => Some(Vec2::new(220.0, 90.0)),
            })
            .collect();
        arrange(&sizes, width)
    }

    pub(super) fn paint_thumbs(&mut self, ui: &mut egui::Ui, index: usize, pics: &[Picture], places: &[Rect], total: Vec2) {
        let (area, _) = ui.allocate_exact_size(total, Sense::hover());
        if !ui.is_rect_visible(area) {
            return;
        }
        let p = ui.painter().clone();
        for (n, (pic, place)) in pics.iter().zip(places).enumerate() {
            let r = place.translate(area.min.to_vec2());
            let hit = ui.interact(r, ui.id().with(("thumb", n)), Sense::click());
            match self.get(ui.ctx(), pic, false) {
                Shown::Ready(t) => {
                    p.add(egui::epaint::RectShape::filled(r, 8.0, Color32::WHITE).with_texture(t.id, cover(t.size, r.size())));
                }
                Shown::Loading(_) => {
                    p.rect_filled(r, 8.0, CONTROL);
                    egui::Spinner::new().size(20.0).color(ACCENT).paint_at(ui, Rect::from_center_size(r.center(), Vec2::splat(20.0)));
                }
                Shown::Failed => {
                    p.rect_filled(r, 8.0, CONTROL);
                    paint_icon(&p, Rect::from_center_size(r.center() - Vec2::new(0.0, 12.0), Vec2::splat(18.0)), "image", DIM);
                    text_fit(&p, r.center() + Vec2::new(0.0, 14.0), Align2::CENTER_CENTER, "Изображение недоступно", FontId::proportional(13.0), MUTED, r.width() - 16.0);
                }
            }
            let edge = if hit.hovered() { Stroke::new(1.5_f32, ACCENT) } else { Stroke::new(1.0_f32, CARD_BORDER) };
            p.rect_stroke(r, 8.0, edge, egui::StrokeKind::Inside);
            if hit.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if hit.clicked() {
                self.clicked = Some((index, n));
            }
        }
    }

    /// Небольшая миниатюра вложения над полем ввода.
    pub(super) fn paint_small(&mut self, ui: &mut egui::Ui, r: Rect, path: &str) {
        self.poll(ui.ctx());
        let pic = Picture { file: Some(PathBuf::from(path)), url: String::new(), name: String::new() };
        match self.get(ui.ctx(), &pic, false) {
            Shown::Ready(t) => {
                ui.painter().add(egui::epaint::RectShape::filled(r, 4.0, Color32::WHITE).with_texture(t.id, cover(t.size, r.size())));
            }
            _ => paint_icon(ui.painter(), r.shrink(3.0), "image", ACCENT),
        }
    }

    pub(super) fn open(&mut self, messages: &[ChatLine], chat: &str, index: usize, n: usize, remote: bool) {
        let mut pictures = Vec::new();
        let mut at = 0;
        for (i, m) in messages.iter().enumerate() {
            if m.step.is_some() || !matches!(m.role.as_str(), "user" | "assistant") {
                continue;
            }
            if i == index {
                at = pictures.len() + n;
            }
            pictures.extend(crate::markdown::split_pictures(&m.text, remote).1);
        }
        if at < pictures.len() {
            self.viewer = Some(Viewer { pictures, at, chat: chat.to_string(), fresh: true });
        }
    }

    fn close(&mut self) {
        self.viewer = None;
        self.full.clear();
    }
}

fn round_button(ui: &egui::Ui, r: Rect, id: &str, icon: &str, tip: &str, enabled: bool) -> bool {
    let hit = ui.interact(r, egui::Id::new(("viewer", id)), if enabled { Sense::click() } else { Sense::hover() });
    let hot = enabled && hit.hovered();
    if hot {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let p = ui.painter();
    p.circle_filled(r.center(), r.width() * 0.5, if hot { CONTROL_HOVER } else { with_alpha(CONTROL, if enabled { 220 } else { 90 }) });
    let color = if !enabled { with_alpha(DIM, 90) } else if hot { TEXT } else { BODY };
    paint_icon(p, Rect::from_center_size(r.center(), Vec2::splat((r.width() * 0.42).round())), icon, color);
    let clicked = hit.clicked();
    if enabled {
        hit.tr_tip(tip);
    }
    clicked
}

impl JarvisApp {
    /// Отдельное окно просмотра изображений текущего чата.
    pub(super) fn paint_viewer(&mut self, ctx: &Context) {
        if let Some((index, n)) = self.gallery.clicked.take() {
            let remote = self.web_mode == "auto";
            self.gallery.open(&self.messages, &self.chats.active, index, n, remote);
        }
        let Some(mut v) = self.gallery.viewer.take() else { return };
        if v.chat != self.chats.active || self.client_hidden {
            self.gallery.close();
            return;
        }
        self.gallery.poll(ctx);
        let icon = self
            .gallery
            .icon
            .get_or_insert_with(|| {
                let (rgba, width, height) = crate::style::window_icon();
                Arc::new(egui::IconData { rgba, width, height })
            })
            .clone();
        let screen = ctx.input(|i| i.viewport().monitor_size).unwrap_or(Vec2::new(1280.0, 800.0));
        let builder = ViewportBuilder::default()
            .with_title(tr("Просмотр изображений"))
            .with_inner_size((screen * 0.75).min(Vec2::new(1280.0, 860.0)).max(Vec2::new(480.0, 360.0)))
            .with_min_inner_size([480.0, 360.0])
            .with_icon(icon);
        let id = ViewportId::from_hash_of("image-viewer");
        let fresh = std::mem::take(&mut v.fresh);
        let gallery = &mut self.gallery;
        let close = ctx.show_viewport_immediate(id, builder, |ctx, _| {
            if fresh {
                ctx.send_viewport_cmd(ViewportCommand::SetTheme(egui::SystemTheme::Dark));
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
            let len = v.pictures.len();
            let (left, right, mut close) = ctx.input(|i| {
                (i.key_pressed(Key::ArrowLeft), i.key_pressed(Key::ArrowRight), i.key_pressed(Key::Escape) || i.viewport().close_requested())
            });
            v.at = step(v.at, len, right as isize - left as isize);
            let back = Color32::from_rgb(0x08, 0x0B, 0x10);
            egui::CentralPanel::default().frame(egui::Frame::NONE.fill(back)).show(ctx, |ui| {
                let rect = ui.max_rect();
                let p = ui.painter().clone();
                let bar = Rect::from_min_size(rect.min, Vec2::new(rect.width(), 56.0));
                let side = if len > 1 { 76.0 } else { 24.0 };
                let stage = Rect::from_min_max(Pos2::new(rect.left() + side, bar.bottom()), Pos2::new(rect.right() - side, rect.bottom() - 24.0));
                let pic = &v.pictures[v.at];
                let shown = match gallery.get(ctx, pic, true) {
                    Shown::Loading(s) => match gallery.get(ctx, pic, false) {
                        Shown::Ready(t) => Shown::Ready(t),
                        _ => Shown::Loading(s),
                    },
                    other => other,
                };
                let mut info = String::new();
                match shown {
                    Shown::Ready(t) => {
                        let r = Rect::from_center_size(stage.center(), fit(t.size, stage.size(), false));
                        p.image(t.id, r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                        info = format!("{} × {}", t.size.x as u32, t.size.y as u32);
                    }
                    Shown::Loading(_) => {
                        egui::Spinner::new().size(32.0).color(ACCENT).paint_at(ui, Rect::from_center_size(stage.center(), Vec2::splat(32.0)));
                    }
                    Shown::Failed => {
                        paint_icon(&p, Rect::from_center_size(stage.center() - Vec2::new(0.0, 20.0), Vec2::splat(28.0)), "image", DIM);
                        p.tr_text(stage.center() + Vec2::new(0.0, 16.0), Align2::CENTER_CENTER, "Изображение недоступно", FontId::proportional(16.0), MUTED);
                    }
                }
                let mid = bar.center().y;
                let count = fmt("{0} из {1}", &[&(v.at + 1).to_string(), &len.to_string()]);
                let c = p.text(Pos2::new(bar.left() + 24.0, mid), Align2::LEFT_CENTER, count, semibold(15.0), TEXT);
                let name = [pic.name.as_str(), info.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
                let x = c.right() + 16.0;
                crate::i18n::raw(|| text_fit(&p, Pos2::new(x, mid), Align2::LEFT_CENTER, &name, FontId::proportional(14.0), MUTED, bar.right() - x - 76.0));
                let x_btn = Rect::from_center_size(Pos2::new(bar.right() - 36.0, mid), Vec2::splat(36.0));
                close |= round_button(ui, x_btn, "close", "close", "Закрыть (Esc)", true);
                if len > 1 {
                    let y = stage.center().y;
                    let prev = Rect::from_center_size(Pos2::new(rect.left() + 38.0, y), Vec2::splat(44.0));
                    let next = Rect::from_center_size(Pos2::new(rect.right() - 38.0, y), Vec2::splat(44.0));
                    if round_button(ui, prev, "prev", "nav_collapse", "Предыдущее изображение (←)", v.at > 0) {
                        v.at = step(v.at, len, -1);
                    }
                    if round_button(ui, next, "next", "nav_expand", "Следующее изображение (→)", v.at + 1 < len) {
                        v.at = step(v.at, len, 1);
                    }
                }
            });
            close
        });
        if close {
            self.gallery.close();
            return;
        }
        // В памяти остаются только текущее и соседние изображения.
        let keep: Vec<&PathBuf> = v.pictures[v.at.saturating_sub(1)..(v.at + 2).min(v.pictures.len())].iter().filter_map(|p| p.file.as_ref()).collect();
        self.gallery.full.retain(|k, _| keep.contains(&k));
        self.gallery.viewer = Some(v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnails_fit_and_wrap() {
        let (r, total) = arrange(&[Some(Vec2::new(1600.0, 800.0))], 600.0);
        assert_eq!((r[0].size(), total), (Vec2::new(280.0, 140.0), Vec2::new(280.0, 140.0)));
        let (r, total) = arrange(&[Some(Vec2::new(800.0, 600.0)); 3], 400.0);
        assert!(total.x <= 400.0 && r[2].top() > r[0].bottom());
        assert_eq!(thumb_size(Some(Vec2::new(10.0, 10.0)), THUMB), Vec2::splat(48.0));
    }

    #[test]
    fn viewer_walks_all_images_of_chat() {
        let img = |n: &str| crate::markdown::attachment_markdown(&format!("C:\\pics\\{n}.png"));
        let lines = [ChatLine::new("user", &format!("a\n{}", img("1"))), ChatLine::new("assistant", "b"), ChatLine::new("user", &format!("c\n{}\n{}", img("2"), img("3")))];
        let mut g = Gallery::default();
        g.open(&lines, "c", 2, 1, false);
        let v = g.viewer.unwrap();
        assert_eq!((v.pictures.len(), v.at, v.pictures[2].name.as_str()), (3, 2, "3.png"));
        assert_eq!((step(2, 3, 1), step(0, 3, -1), step(1, 3, 1)), (2, 0, 2));
    }

    #[test]
    fn decodes_thumbnail() {
        let path = std::env::temp_dir().join(format!("elfin-thumb-{}.png", std::process::id()));
        image::RgbImage::new(1280, 640).save(&path).unwrap();
        assert_eq!(dimensions(&path), Some(Vec2::new(1280.0, 640.0)));
        let (img, size) = decode(&path, THUMB_PX).unwrap();
        assert_eq!((img.size, size), ([640, 320], Vec2::new(1280.0, 640.0)));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn labels_are_translated() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("locales");
        let en = crate::i18n::load(&dir, "en").unwrap();
        for s in ["Изображение недоступно", "Просмотр изображений", "1 из 3", "Закрыть (Esc)", "Предыдущее изображение (←)", "Следующее изображение (→)"] {
            let out = en.tr(s);
            assert!(!out.chars().any(|c| ('а'..='я').contains(&c.to_lowercase().next().unwrap())), "{s} -> {out}");
        }
    }
}
