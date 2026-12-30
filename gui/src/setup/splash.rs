//! Окно распаковки установочного EXE. На первом экране выбирается язык,
//! после распаковки в том же окне открывается установщик на этом языке.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Instant;

use egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, ViewportCommand};

use crate::draw::{paint_icon, paint_mark};
use crate::engine;
use crate::i18n::{self, fmt, tr};
use crate::sfx::{self, Package};
use crate::theme::*;
use crate::ui::{size, Setup};
use crate::widgets::*;
use crate::Args;

/// Распаковка занимает доли секунды; ход работы показывается дольше, чтобы экран не мелькал.
const MIN_SHOW: f32 = 2.4;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Phase {
    Choose,
    Unpack,
    Verify,
    Done,
}

enum Msg {
    Step(Phase, u64),
    End(Result<(), sfx::Error>),
}

pub struct Splash {
    root: PathBuf,
    args: Args,
    lang: String,
    langs: Vec<i18n::Entry>,
    pkg: Option<Arc<Package>>,
    setup: Option<Setup>,
    version: String,
    files: usize,
    total: u64,
    done: u64,
    phase: Phase,
    error: Option<sfx::Error>,
    /// Замечание к параметрам запуска, уже не мешающее выбору языка.
    notice: String,
    shown: f32,
    started: Instant,
    rx: Option<Receiver<Msg>>,
    worker: Option<JoinHandle<()>>,
    cancel: Arc<AtomicBool>,
}

fn centered(p: &egui::Painter, at: Pos2, text: &str, font: FontId, color: Color32, width: f32) -> f32 {
    let mut job = egui::text::LayoutJob::simple(tr(text), font, color, width);
    job.halign = egui::Align::Center;
    let g = p.layout_job(job);
    let h = g.size().y;
    p.galley(at, g, color);
    h
}

fn button_at(ui: &Ui, rect: Rect, id: &str, text: &str, kind: ButtonKind) -> bool {
    let r = ui.interact(rect, ui.id().with(id), Sense::click());
    paint_button(ui, rect, &r, text, kind, true);
    r.clicked()
}

impl Splash {
    pub fn new(pkg: Result<Package, sfx::Error>, root: PathBuf, args: Args, lang: String, notice: String) -> Splash {
        let (pkg, error) = match pkg {
            Ok(p) => (Some(Arc::new(p)), None),
            Err(e) => (None, Some(e)),
        };
        Splash {
            version: pkg.as_ref().map_or(crate::draw::VERSION.to_string(), |p| p.version().to_string()),
            files: pkg.as_ref().map_or(0, |p| p.count()),
            total: pkg.as_ref().map_or(0, |p| p.size()),
            root, args, lang, pkg, error, notice,
            langs: i18n::available(),
            setup: None,
            done: 0,
            phase: Phase::Choose,
            shown: 0.0,
            started: Instant::now(),
            rx: None,
            worker: None,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    fn choose(&mut self, ctx: &egui::Context, id: &str) {
        if i18n::activate(id) {
            self.lang = id.to_string();
            self.notice.clear();
            crate::style::install_fonts(ctx);
            ctx.send_viewport_cmd(ViewportCommand::Title(tr("Установка Элфина")));
        }
    }

    fn start(&mut self, ctx: &egui::Context) {
        let Some(pkg) = self.pkg.clone() else { return };
        self.stop();
        (self.phase, self.done, self.shown, self.error, self.started) = (Phase::Unpack, 0, 0.0, None, Instant::now());
        self.cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let (ctx, dir, cancel) = (ctx.clone(), self.root.clone(), self.cancel.clone());
        self.worker = Some(std::thread::spawn(move || {
            let step = |phase| {
                let (tx, cancel) = (tx.clone(), cancel.clone());
                move |_: &str, n: u64| {
                    let _ = tx.send(Msg::Step(phase, n));
                    !cancel.load(Ordering::Relaxed)
                }
            };
            let res = pkg.extract(&dir, step(Phase::Unpack)).and_then(|_| sfx::verify(&dir, step(Phase::Verify)));
            let _ = tx.send(Msg::End(res));
            ctx.request_repaint();
        }));
        self.rx = Some(rx);
    }

    fn stop(&mut self) {
        // Временную папку нельзя удалять, пока в неё пишут.
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
        self.rx = None;
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if self.phase == Phase::Choose || self.error.is_some() {
            return;
        }
        if let Some(rx) = &self.rx {
            for m in rx.try_iter() {
                match m {
                    Msg::Step(phase, n) => {
                        if phase != self.phase {
                            (self.phase, self.done) = (phase, 0);
                        }
                        self.done += n;
                    }
                    Msg::End(Ok(())) => self.phase = Phase::Done,
                    Msg::End(Err(e)) => self.error = Some(e),
                }
            }
        }
        let t = self.started.elapsed().as_secs_f32();
        let part = (self.done as f32 / self.total.max(1) as f32).min(1.0);
        let real = match self.phase {
            Phase::Choose => 0.0,
            Phase::Unpack => part * 0.7,
            Phase::Verify => 0.7 + part * 0.3,
            Phase::Done => 1.0,
        };
        let paced = (t / (MIN_SHOW - 0.4)).min(1.0);
        self.shown = self.shown.max(real.min(1.0 - (1.0 - paced).powi(2)));
        if self.phase == Phase::Done && t >= MIN_SHOW {
            self.stop();
            self.setup = Some(Setup::unpacked(self.root.clone(), self.args.clone(), self.lang.clone()));
        }
        ctx.request_repaint();
    }

    /// Ряд кнопок выбора языка по центру.
    fn languages(&mut self, ui: &Ui, center: Pos2) {
        let w = 150.0;
        let n = self.langs.len() as f32;
        let mut x = center.x - (n * w + (n - 1.0) * GAP_S) / 2.0;
        for e in self.langs.clone() {
            let r = Rect::from_min_size(Pos2::new(x, center.y - 20.0), Vec2::new(w, 40.0));
            let hit = ui.interact(r, ui.id().with(("lang", &e.id)), Sense::click());
            let on = e.id == self.lang;
            if hit.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            let p = ui.painter();
            let fill = if on { CHOICE } else if hit.hovered() { CONTROL } else { CARD };
            let border = if on || hit.has_focus() { BORDER_ACTIVE } else if hit.hovered() { BORDER_HOVER } else { CARD_BORDER };
            p.rect(r, 8.0, fill, Stroke::new(1.0_f32, border), StrokeKind::Inside);
            let c = Pos2::new(r.left() + 20.0, r.center().y);
            p.circle_stroke(c, 7.0, Stroke::new(1.5_f32, if on { ACCENT } else { DIM }));
            if on {
                p.circle_filled(c, 4.0, ACCENT);
            }
            i18n::raw(|| text_fit(p, Pos2::new(r.left() + 38.0, c.y), Align2::LEFT_CENTER, &e.name, semibold(FONT_BODY), TEXT, w - 46.0));
            hit.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, on, &e.name));
            if hit.clicked() && !on {
                self.choose(ui.ctx(), &e.id);
            }
            x += w + GAP_S;
        }
    }

    fn detail(&self) -> String {
        format!("{}  ·  {}", fmt("Файлов: {0}", &[&self.files.to_string()]), size(self.total))
    }

    fn paint(&mut self, ui: &mut Ui, rect: Rect) {
        let p = ui.painter().clone();
        let cx = rect.center().x;
        let top = rect.center().y - 300.0;
        let c = Pos2::new(cx, top + 96.0);
        let failed = self.error.is_some();
        let tone = if failed { ERR } else { ACCENT };

        let mut glow = egui::Mesh::default();
        glow.colored_vertex(c, mix(BG_CHAT, tone, 0.2));
        for i in 0..=64u32 {
            let a = i as f32 / 64.0 * std::f32::consts::TAU;
            glow.colored_vertex(c + Vec2::new(a.cos(), a.sin()) * 200.0, BG_CHAT);
            if i > 0 {
                glow.add_triangle(0, i, i + 1);
            }
        }
        p.add(glow);
        for (r, a) in [(100.0, 0.10), (82.0, 0.16)] {
            p.circle_stroke(c, r, Stroke::new(1.0_f32, tone.gamma_multiply(a)));
        }
        if !failed && self.phase != Phase::Choose {
            let n = 96;
            let pts: Vec<Pos2> = (0..=((n as f32 * self.shown) as usize))
                .map(|i| {
                    let a = (i as f32 / n as f32) * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
                    c + Vec2::new(a.cos(), a.sin()) * 82.0
                })
                .collect();
            if pts.len() > 1 {
                p.add(egui::Shape::line(pts, Stroke::new(2.5_f32, ACCENT)));
            }
        }
        paint_mark(&p, c, 100.0);
        let mut job = egui::text::LayoutJob::default();
        job.append("ELFIN", 0.0, egui::TextFormat { font_id: semibold(26.0), color: TEXT, extra_letter_spacing: 6.0, ..Default::default() });
        let g = p.layout_job(job);
        p.galley(Align2::CENTER_CENTER.anchor_size(Pos2::new(cx, top + 222.0), g.size()).min, g, TEXT);
        text_fit(&p, Pos2::new(cx, top + 248.0), Align2::CENTER_CENTER, &fmt("Версия {0}", &[&self.version]), FontId::proportional(FONT_HINT), DIM, 300.0);

        let w = 560.0_f32.min(rect.width() - 80.0);
        let x = cx - w / 2.0;
        let mut y = top + 290.0;
        let pair = |y: f32, i: f32| Rect::from_center_size(Pos2::new(cx + i * 82.0, y), Vec2::new(152.0, CONTROL_H));
        let one = |y: f32| Rect::from_center_size(Pos2::new(cx, y), Vec2::new(152.0, CONTROL_H));
        let close = || ui.ctx().send_viewport_cmd(ViewportCommand::Close);
        let ctx = ui.ctx().clone();

        if let Some(e) = self.error.clone() {
            p.tr_text(Pos2::new(cx, y), Align2::CENTER_CENTER, "Не удалось продолжить", semibold(20.0), ERR);
            y += 24.0;
            y += centered(&p, Pos2::new(cx, y), &e.text(), FontId::proportional(FONT_BODY), BODY, w) + 36.0;
            self.languages(ui, Pos2::new(cx, y));
            y += 64.0;
            if e.retryable() && self.pkg.is_some() {
                if button_at(ui, pair(y, -1.0), "ok", "Закрыть", ButtonKind::Ghost) {
                    close();
                }
                if button_at(ui, pair(y, 1.0), "retry", "Повторить", ButtonKind::Primary) {
                    self.start(&ctx);
                }
            } else if button_at(ui, one(y), "ok", "Закрыть", ButtonKind::Primary) {
                close();
            }
            return;
        }

        if self.phase == Phase::Choose {
            p.tr_text(Pos2::new(cx, y), Align2::CENTER_CENTER, "Добро пожаловать в ELFIN", semibold(22.0), TEXT);
            y += 24.0;
            y += centered(&p, Pos2::new(cx, y), "Выберите язык установки и программы. Позже его можно сменить в настройках.", FontId::proportional(FONT_CONTROL), MUTED, w);
            if !self.notice.is_empty() {
                y += 6.0;
                y += centered(&p, Pos2::new(cx, y), &self.notice, FontId::proportional(FONT_HINT), WARN, w);
            }
            y += 36.0;
            self.languages(ui, Pos2::new(cx, y));
            y += 58.0;
            if button_at(ui, pair(y, -1.0), "cancel", "Отмена", ButtonKind::Ghost) {
                close();
            }
            if button_at(ui, pair(y, 1.0), "next", "Далее", ButtonKind::Primary) || ctx.input(|i| i.key_pressed(egui::Key::Enter)) && ctx.memory(|m| m.focused().is_none()) {
                self.start(&ctx);
            }
            y += 44.0;
            text_fit(&p, Pos2::new(cx, y), Align2::CENTER_CENTER, &fmt("Будут распакованы файлы установщика. {0}", &[&self.detail()]), FontId::proportional(FONT_HINT), DIM, w);

            let foot = rect.bottom() - 62.0;
            centered(&p, Pos2::new(cx, foot - 10.0), "Лицензия Apache 2.0. Сторонние компоненты и модели распространяются на условиях своих лицензий.", FontId::proportional(12.0), DIM, rect.width() - 80.0);
            let links = [("Лицензия", "LICENSE"), ("Сторонние компоненты", "THIRD-PARTY-NOTICES.txt")];
            let font = FontId::proportional(12.5);
            let widths: Vec<f32> = links.iter().map(|(t, _)| text_width(ui, t, font.clone())).collect();
            let copy = "Copyright 2026 Ilya Ring";
            let cw = text_width(ui, copy, font.clone());
            let mut lx = cx - (cw + widths.iter().sum::<f32>() + 48.0) / 2.0;
            let ly = foot + 34.0;
            p.text(Pos2::new(lx, ly), Align2::LEFT_CENTER, copy, font.clone(), DIM);
            lx += cw + 24.0;
            for ((t, file), lw) in links.iter().zip(widths) {
                let r = Rect::from_min_size(Pos2::new(lx, ly - 10.0), Vec2::new(lw, 20.0));
                let hit = ui.interact(r, ui.id().with(file), Sense::click());
                let color = if hit.hovered() || hit.has_focus() { ACCENT_SOFT } else { ACCENT };
                if hit.hovered() {
                    ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                p.tr_text(r.left_center(), Align2::LEFT_CENTER, t, font.clone(), color);
                if hit.clicked() {
                    engine::open_path(&self.root.join(file));
                }
                lx += lw + 24.0;
            }
            return;
        }

        p.tr_text(Pos2::new(cx, y), Align2::CENTER_CENTER, "Подготовка к установке", semibold(22.0), TEXT);
        let stage = if self.shown < 0.7 { "Распаковываю файлы установщика…" } else if self.shown < 1.0 { "Сверяю SHA-256…" } else { "Запускаю установщик…" };
        y += 52.0;
        text_fit(&p, Pos2::new(x, y), Align2::LEFT_CENTER, stage, FontId::proportional(FONT_CONTROL), BODY, w - 70.0);
        p.text(Pos2::new(x + w, y), Align2::RIGHT_CENTER, format!("{:.0}%", self.shown * 100.0), semibold(FONT_CONTROL), ACCENT_SOFT);
        let bar = Rect::from_min_size(Pos2::new(x, y + 18.0), Vec2::new(w, 8.0));
        p.rect_filled(bar, 4.0, CONTROL);
        let fill = Rect::from_min_size(bar.min, Vec2::new((w * self.shown).max(8.0), 8.0));
        p.rect_filled(fill.expand(3.0), 7.0, ACCENT.gamma_multiply(0.15));
        p.rect_filled(fill, 4.0, ACCENT);
        text_fit(&p, Pos2::new(cx, y + 48.0), Align2::CENTER_CENTER, &self.detail(), FontId::proportional(FONT_HINT), DIM, w);
        if button_at(ui, one(y + 100.0), "cancel", "Отмена", ButtonKind::Ghost) {
            close();
        }
        p.tr_text(Pos2::new(cx, rect.bottom() - 28.0), Align2::CENTER_CENTER, "Автономный интеллект рабочего стола. Локально. Приватно. Умно. Автономно.", FontId::proportional(12.0), DIM);
    }
}

impl Drop for Splash {
    fn drop(&mut self) {
        self.stop();
    }
}

impl eframe::App for Splash {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        BG_CHAT.to_normalized_gamma_f32()
    }

    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if self.setup.is_none() {
            self.poll(ctx);
        }
        if let Some(setup) = &mut self.setup {
            return setup.update(ctx, frame);
        }
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(BG_CHAT)).show(ctx, |ui| {
            let rect = ui.max_rect();
            if ui.interact(rect, ui.id().with("drag"), Sense::drag()).drag_started() {
                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            }
            self.paint(ui, rect);
            let b = Rect::from_min_size(Pos2::new(rect.right() - 48.0, rect.top() + 4.0), Vec2::new(42.0, 30.0));
            let hit = ui.interact(b, ui.id().with("close"), Sense::click());
            if hit.hovered() {
                ui.painter().rect_filled(b, 6.0, mix(BG_CHAT, ERR, 0.35));
            }
            let color: Color32 = if hit.hovered() { TEXT } else { MUTED };
            paint_icon(ui.painter(), Rect::from_center_size(b.center(), Vec2::splat(14.0)), "close", color);
            if hit.clicked() {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            ui.painter().rect_stroke(rect, 0.0, Stroke::new(1.0_f32, BORDER), StrokeKind::Inside);
        });
    }
}
