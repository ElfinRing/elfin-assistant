//! Экраны установщика и деинсталлятора.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use egui::{Align, Align2, Color32, FontId, Layout, Pos2, Rect, RichText, Sense, Shape, Stroke, StrokeKind, Ui, UiBuilder, Vec2, ViewportCommand};
use serde_json::{json, Value};

use crate::draw::{paint_icon, paint_mark, paint_wordmark};
use crate::engine::{self, Item, Options, Plan, PlanFile, Progress, Run, State, STAGES};
use crate::i18n::{self, fmt, tr};
use crate::theme::*;
use crate::widgets::{self, ButtonKind, *};
use crate::Args;

const NO_PACKAGE: &str = "Рядом с установщиком нет файлов программы. Скачайте и запустите Elfin-Setup.";
const NO_INSTALL: &str = "Установка Элфина не найдена. Возможно, программа уже удалена.";
const LATER: &str = "Языковая модель сейчас не скачивается. Позже её можно установить в разделе «Сервис» или выбрать свой файл GGUF.";
const STEPS: [&str; 5] = ["Язык", "Папка", "Компоненты", "Установка", "Готово@@setup"];

pub fn size(bytes: u64) -> String {
    let b = bytes as f64;
    if bytes >= 1 << 30 {
        fmt("{0} ГБ", &[&i18n::decimal(format!("{:.1}", b / (1u64 << 30) as f64))])
    } else if bytes >= 1 << 20 {
        fmt("{0} МБ", &[&format!("{:.0}", b / (1u64 << 20) as f64)])
    } else {
        fmt("{0} КБ", &[&bytes.div_ceil(1024).to_string()])
    }
}

fn to_download(files: &[PlanFile]) -> u64 {
    files.iter().filter(|f| f.state != "ok").map(|f| f.size.saturating_sub(f.partial)).sum()
}

fn defaults(args: &Args) -> Options {
    Options { desktop: true, start_menu: true, autostart: false, redist: true, shortcut_folder: args.shortcut_folder.clone(), skip_models: args.skip_models, ..Default::default() }
}

/// Проверка без окна и без изменений на диске.
pub fn check_report(root: &Path, args: &Args, lang: &str, lang_error: &str, culture: &str) -> (i32, Value) {
    let fail = |e: &str| (1, json!({"ok": false, "language": lang, "error": tr(e)}));
    if !lang_error.is_empty() {
        return fail(lang_error);
    }
    if !engine::has_installer(root) {
        return fail(NO_PACKAGE);
    }
    let target = match engine::check_target(root, &args.target) {
        Ok(t) => t,
        Err(e) => return fail(&e),
    };
    let plan = match engine::load_plan(root, &target, lang, &args.model, args.verify) {
        Ok(p) => p,
        Err(e) => return fail(&e),
    };
    let o = defaults(args);
    let later = o.skip_models || (plan.later && args.model.is_empty());
    let model = plan.wanted(&plan.model, later);
    let files = plan.all_files(model);
    let ok = !plan.no_space(model);
    (if ok { 0 } else { 2 }, json!({
        "ok": ok, "source": root, "target": target, "windows_language": culture, "language": lang,
        "languages": i18n::available().iter().map(|e| e.id.clone()).collect::<Vec<_>>(),
        "hardware": plan.hardware, "model": model, "model_later": later, "download_bytes": to_download(&files), "free_bytes": plan.free,
        "enough_space": ok, "vc_redist_needed": plan.redist, "verified": plan.verified,
        "desktop_shortcut": o.desktop, "start_menu_shortcut": o.start_menu, "autostart": o.autostart,
        "files": files.iter().map(|f| json!({"title": f.title, "name": f.name, "size": f.size, "sha256": f.sha256, "state": f.state})).collect::<Vec<_>>(),
    }))
}

// ---------- Элементы ----------

fn checkbox(ui: &mut Ui, value: &mut bool, title: &str, note: &str) -> bool {
    let width = ui.available_width();
    let t = ui.painter().layout(tr(title), FontId::proportional(FONT_BODY), TEXT, width - 32.0);
    let n = ui.painter().layout(tr(note), FontId::proportional(FONT_HINT), DIM, width - 32.0);
    let th = t.size().y;
    let h = th + if note.is_empty() { 0.0 } else { 2.0 + n.size().y };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, h.max(22.0)), Sense::click());
    let changed = resp.clicked();
    if changed {
        *value = !*value;
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let b = Rect::from_min_size(rect.min + Vec2::new(0.0, 1.0), Vec2::splat(20.0));
    let p = ui.painter();
    if *value {
        p.rect_filled(b, 4.0, if resp.hovered() { ACCENT_SOFT } else { ACCENT });
        let pts = vec![b.min + Vec2::new(5.0, 10.5), b.min + Vec2::new(8.5, 14.0), b.min + Vec2::new(15.0, 6.5)];
        p.add(Shape::line(pts, Stroke::new(2.2_f32, ON_ACCENT)));
    } else {
        p.rect(b, 4.0, FIELD, Stroke::new(1.5_f32, if resp.hovered() { ACCENT } else { DIM }), StrokeKind::Inside);
    }
    if resp.has_focus() {
        p.rect_stroke(b.expand(3.0), 6.0, Stroke::new(1.5_f32, TEXT), StrokeKind::Inside);
    }
    p.galley(rect.min + Vec2::new(32.0, 0.0), t, TEXT);
    if !note.is_empty() {
        p.galley(rect.min + Vec2::new(32.0, th + 2.0), n, DIM);
    }
    let label = tr(title);
    let on = *value;
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, on, &label));
    changed
}

fn option(ui: &mut Ui, selected: bool, title: &str, note: &str, tag: Option<(&str, Color32)>) -> bool {
    let width = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 46.0), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let p = ui.painter();
    let fill = if selected { CHOICE } else if resp.hovered() { CONTROL } else { CARD };
    let border = if selected || resp.has_focus() { BORDER_ACTIVE } else if resp.hovered() { BORDER_HOVER } else { CARD_BORDER };
    p.rect(rect, 8.0, fill, Stroke::new(1.0_f32, border), StrokeKind::Inside);
    let c = Pos2::new(rect.left() + 22.0, rect.center().y);
    p.circle_stroke(c, 8.0, Stroke::new(1.5_f32, if selected { ACCENT } else { DIM }));
    if selected {
        p.circle_filled(c, 4.5, ACCENT);
    }
    let mut right = rect.right() - 16.0;
    if !note.is_empty() {
        let r = text_fit(p, Pos2::new(right, c.y), Align2::RIGHT_CENTER, note, FontId::proportional(FONT_CONTROL), MUTED, 200.0);
        right = r.left() - 16.0;
    }
    let tag_w = tag.map_or(0.0, |(t, _)| pill_size(p, t).x + 12.0);
    let r = text_fit(p, Pos2::new(rect.left() + 44.0, c.y), Align2::LEFT_CENTER, title, semibold(FONT_BODY), TEXT, right - rect.left() - 44.0 - tag_w);
    if let Some((t, color)) = tag {
        let s = pill_size(p, t);
        paint_pill(p, Rect::from_min_size(Pos2::new(r.right() + 12.0, c.y - s.y / 2.0), s), t, color);
    }
    resp.clicked()
}

fn bar(ui: &mut Ui, frac: f32, h: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), h), Sense::hover());
    ui.painter().rect_filled(rect, h / 2.0, CONTROL);
    let w = rect.width() * frac.clamp(0.0, 1.0);
    if w > 0.5 {
        ui.painter().rect_filled(Rect::from_min_size(rect.min, Vec2::new(w.max(h), h)), h / 2.0, color);
    }
}

fn mono(ui: &mut Ui, text: &str, color: Color32) {
    ui.add(egui::Label::new(RichText::new(text).monospace().size(11.5).color(color)).wrap().selectable(true));
}

fn line(ui: &mut Ui, left: &str, right: &str, color: Color32, strong_left: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 20.0), Sense::hover());
    let p = ui.painter();
    let r = text_fit(p, rect.right_center(), Align2::RIGHT_CENTER, right, FontId::proportional(FONT_HINT), color, rect.width() * 0.55);
    let font = if strong_left { semibold(FONT_CONTROL) } else { FontId::proportional(FONT_CONTROL) };
    text_fit(p, rect.left_center(), Align2::LEFT_CENTER, left, font, TEXT, rect.width() - r.width() - 12.0);
}

fn busy(ui: &mut Ui, text: &str) {
    row(ui, |ui| {
        ui.add(egui::Spinner::new().size(20.0).color(ACCENT));
        label(ui, text, FONT_BODY, MUTED);
    });
}

fn groups<'a, T>(items: &'a [T], title: impl Fn(&T) -> &str) -> Vec<Vec<&'a T>> {
    let mut out: Vec<Vec<&T>> = Vec::new();
    for it in items {
        match out.iter_mut().find(|g| title(g[0]) == title(it)) {
            Some(g) => g.push(it),
            None => out.push(vec![it]),
        }
    }
    out
}

fn plan_state(f: &PlanFile, verified: bool) -> (String, Color32) {
    match f.state.as_str() {
        "ok" if verified => ("SHA-256 сверен".into(), OK),
        "ok" => ("Уже есть".into(), OK),
        "size" => ("Размер не совпадает, будет скачан заново".into(), WARN),
        "hash" => ("SHA-256 не совпадает, будет скачан заново".into(), WARN),
        _ if f.partial > 0 => (fmt("Докачка с {0}", &[&size(f.partial)]), ACCENT_SOFT),
        _ => ("Будет скачан".into(), MUTED),
    }
}

fn item_state(it: &Item) -> (String, Color32) {
    match it.state {
        State::Waiting => ("Ожидает".into(), DIM),
        State::Download => (fmt("{0} из {1}", &[&size(it.have), &size(it.file.size)]), ACCENT_SOFT),
        State::Verify => ("Проверка SHA-256…".into(), ACCENT_SOFT),
        State::Done if !it.actual.is_empty() => ("SHA-256 совпал".into(), OK),
        State::Done => ("Установлено".into(), OK),
        State::Failed => ("Ошибка загрузки".into(), ERR),
        State::Mismatch => ("SHA-256 не совпал".into(), ERR),
        State::Skipped => ("Пропущено".into(), WARN),
    }
}

fn spawn<T: Send + 'static>(ctx: &egui::Context, f: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
    let (tx, rx) = mpsc::channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let _ = tx.send(f());
        ctx.request_repaint();
    });
    rx
}

// ---------- Состояние ----------

#[derive(Clone, Copy, PartialEq, Debug)]
enum Screen {
    Fatal,
    Language,
    Folder,
    Components,
    Install,
    Failed,
    Done,
    Remove,
    Removing,
    Removed,
}

enum Copying {
    Step(usize, usize),
    End(Result<(), String>),
}

pub struct Setup {
    root: PathBuf,
    args: Args,
    screen: Screen,
    lang: String,
    langs: Vec<i18n::Entry>,
    target: String,
    checked: String,
    target_info: (Result<PathBuf, String>, Option<u64>, bool),
    error: String,
    opts: Options,
    plan: Option<Plan>,
    plan_key: (PathBuf, String),
    plan_rx: Option<Receiver<Result<Plan, String>>>,
    verifying: bool,
    model: String,
    model_manual: bool,
    /// Пользователь сам выбрал, скачивать ли модель.
    later_manual: bool,
    hashes: bool,
    copy_rx: Option<Receiver<Copying>>,
    copied: (usize, usize),
    run: Option<Run>,
    progress: Progress,
    measured: Instant,
    show_log: bool,
    confirm_stop: bool,
    launch: bool,
    remove_models: bool,
    remove_data: bool,
    sizes: Option<(u64, u64)>,
    sizes_rx: Option<Receiver<(u64, u64)>>,
    close: bool,
}

impl Setup {
    pub fn new(root: PathBuf, args: Args, lang: String, lang_error: String) -> Setup {
        let mut langs = i18n::available();
        if langs.is_empty() {
            langs.push(i18n::Entry { id: "ru".into(), name: "Русский".into() });
        }
        let (screen, error) = if args.uninstall {
            if engine::can_uninstall(&root) { (Screen::Remove, String::new()) } else { (Screen::Fatal, NO_INSTALL.to_string()) }
        } else if !engine::has_installer(&root) {
            (Screen::Fatal, NO_PACKAGE.to_string())
        } else if !lang_error.is_empty() {
            (Screen::Fatal, lang_error)
        } else {
            (Screen::Language, String::new())
        };
        Setup {
            opts: defaults(&args),
            target: args.target.clone(),
            model_manual: !args.model.is_empty(),
            later_manual: args.skip_models || !args.model.is_empty(),
            remove_models: args.remove_models,
            remove_data: args.remove_data,
            root, args, screen, lang, langs, error,
            checked: "\0".into(),
            target_info: (Err(String::new()), None, false),
            plan: None,
            plan_key: Default::default(),
            plan_rx: None,
            verifying: false,
            model: String::new(),
            hashes: false,
            copy_rx: None,
            copied: (0, 0),
            run: None,
            progress: Progress::default(),
            measured: Instant::now(),
            show_log: false,
            confirm_stop: false,
            launch: true,
            sizes: None,
            sizes_rx: None,
            close: false,
        }
    }

    /// Язык уже выбран в окне распаковки; вернуться к выбору можно кнопкой «Назад».
    pub fn unpacked(root: PathBuf, args: Args, lang: String) -> Setup {
        let mut s = Setup::new(root, args, lang, String::new());
        if s.screen == Screen::Language {
            s.screen = Screen::Folder;
        }
        s
    }

    fn refresh_target(&mut self) {
        if self.checked == self.target {
            return;
        }
        self.checked = self.target.clone();
        self.error.clear();
        let res = engine::check_target(&self.root, &self.target);
        let (free, again) = match &res {
            Ok(t) => (engine::free_space(t), engine::is_installed(t)),
            Err(_) => (None, false),
        };
        self.target_info = (res, free, again);
    }

    fn load(&mut self, ctx: &egui::Context, verify: bool) {
        let (src, dst, lang) = (self.root.clone(), self.opts.target.clone(), self.lang.clone());
        let model = if self.model_manual && !self.model.is_empty() { self.model.clone() } else { self.args.model.clone() };
        self.plan_key = (dst.clone(), lang.clone());
        self.verifying = verify;
        self.error.clear();
        self.plan_rx = Some(spawn(ctx, move || engine::load_plan(&src, &dst, &lang, &model, verify)));
    }

    fn to_components(&mut self, ctx: &egui::Context) {
        let Ok(target) = self.target_info.0.clone() else { return };
        if let Err(e) = engine::check_writable(&target) {
            self.error = e;
            return;
        }
        self.opts.target = target;
        self.screen = Screen::Components;
        if self.plan.is_none() || self.plan_key != (self.opts.target.clone(), self.lang.clone()) {
            self.plan = None;
            self.load(ctx, false);
        }
    }

    fn install(&mut self, ctx: &egui::Context) {
        let Some(plan) = &self.plan else { return };
        self.opts.lang = self.lang.clone();
        // Без ручного выбора скрипт уточнит модель после установки llama.cpp.
        self.opts.model = if self.model_manual && !self.opts.skip_models { self.model.clone() } else { String::new() };
        let files = plan.all_files(plan.wanted(&self.model, self.opts.skip_models));
        let mut items: Vec<Item> = files.into_iter().map(Item::new).collect();
        items.sort_by_key(|i| STAGES.iter().position(|(id, _)| *id == i.file.group));
        self.progress = Progress { items, ..Default::default() };
        self.screen = Screen::Install;
        self.copied = (0, 0);
        self.error.clear();
        let (tx, rx) = mpsc::channel();
        let (src, dst, ctx) = (self.root.clone(), self.opts.target.clone(), ctx.clone());
        std::thread::spawn(move || {
            let res = engine::copy_package(&src, &dst, |i, n| {
                let _ = tx.send(Copying::Step(i, n));
            });
            let _ = tx.send(Copying::End(res));
            ctx.request_repaint();
        });
        self.copy_rx = Some(rx);
    }

    fn fail(&mut self, e: String) {
        self.error = e;
        self.screen = Screen::Failed;
        self.confirm_stop = false;
    }

    fn stop(&mut self) {
        if let Some(mut run) = self.run.take() {
            run.cancel();
        }
        self.progress.ask = None;
        self.fail("Установка остановлена. Скачанное сохранено, повторная установка продолжит с того же места.".into());
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(res) = self.plan_rx.as_ref().and_then(|r| r.try_recv().ok()) {
            self.plan_rx = None;
            self.verifying = false;
            match res {
                Ok(p) => {
                    self.model = p.model.clone();
                    if !self.later_manual {
                        self.opts.skip_models = p.later;
                    }
                    self.plan = Some(p);
                }
                Err(e) => self.error = e,
            }
        }
        let mut ended = None;
        if let Some(rx) = &self.copy_rx {
            for m in rx.try_iter() {
                match m {
                    Copying::Step(i, n) => self.copied = (i, n),
                    Copying::End(r) => ended = Some(r),
                }
            }
        }
        if let Some(res) = ended {
            self.copy_rx = None;
            match res.and_then(|_| Run::start(&self.opts)) {
                Ok(run) => self.run = Some(run),
                Err(e) => self.fail(e),
            }
        }
        if self.screen == Screen::Remove && self.sizes.is_none() {
            if let Some(s) = self.sizes_rx.as_ref().and_then(|r| r.try_recv().ok()) {
                self.sizes = Some(s);
            } else if self.sizes_rx.is_none() {
                let root = self.root.clone();
                self.sizes_rx = Some(spawn(ctx, move || (engine::dir_size(&root.join("models")), engine::data_size(&root))));
            }
        }
        if let Some(run) = &mut self.run {
            let code = run.finished();
            let empty = Plan::default();
            for e in run.poll() {
                self.progress.apply(&e, self.plan.as_ref().unwrap_or(&empty));
            }
            if self.measured.elapsed() > Duration::from_millis(300) {
                self.measured = Instant::now();
                self.progress.measure();
            }
            if let Some(code) = code {
                let raw = run.raw_output();
                self.run = None;
                self.confirm_stop = false;
                self.progress.ask = None;
                if code == 0 {
                    self.progress.enter(STAGES.len());
                    self.screen = if self.args.uninstall { Screen::Removed } else { Screen::Done };
                } else {
                    let mut why = self.progress.errors.join("\n");
                    if why.is_empty() {
                        why = if raw.is_empty() { fmt("Скрипт завершился с кодом {0}.", &[&code.to_string()]) } else { raw };
                    }
                    self.fail(why);
                }
            }
        }
        if self.run.is_some() || self.copy_rx.is_some() {
            ctx.request_repaint_after(Duration::from_millis(150));
        }
    }

    fn request_close(&mut self) {
        match self.screen {
            Screen::Install => self.confirm_stop = true,
            Screen::Removing => {}
            _ => self.close = true,
        }
    }

    // ---------- Экраны ----------

    fn header(&self, ui: &mut Ui) {
        let (title, sub): (&str, String) = match self.screen {
            Screen::Fatal => ("Не удалось продолжить", String::new()),
            Screen::Language => ("Добро пожаловать в ELFIN", "Выберите язык установки и программы. Позже его можно сменить в настройках.".into()),
            Screen::Folder => ("Куда установить", "В этой папке будут храниться программа, модели и ваши данные.".into()),
            Screen::Components => ("Что будет установлено", "Компоненты скачиваются из интернета, каждый файл сверяется по SHA-256.".into()),
            Screen::Install => ("Установка", "Это может занять время. Если связь прервётся, загрузку можно продолжить.".into()),
            Screen::Failed if self.args.uninstall => ("Удаление не завершено", String::new()),
            Screen::Failed => ("Установка не завершена", String::new()),
            Screen::Done => ("Элфин установлен", fmt("Программа находится в папке {0}", &[&self.opts.target.display().to_string()])),
            Screen::Remove => ("Удалить Элфина?", fmt("Программа и её ярлыки будут удалены. Папка: {0}", &[&self.root.display().to_string()])),
            Screen::Removing => ("Удаление программы", "Подождите, пока файлы программы удаляются.".into()),
            Screen::Removed => ("Элфин удалён", String::new()),
        };
        page_header(ui, title, &sub);
    }

    fn language(&mut self, ui: &mut Ui) {
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = GAP_S;
            for e in self.langs.clone() {
                if i18n::raw(|| option(ui, e.id == self.lang, &e.name, &e.id.to_uppercase(), None)) && i18n::activate(&e.id) {
                    self.lang = e.id;
                    crate::style::install_fonts(ui.ctx());
                    ui.ctx().send_viewport_cmd(ViewportCommand::Title(tr("Установка Элфина")));
                }
            }
        });
        ui.add_space(GAP_S);
        card(ui, |ui| {
            strong(ui, "Executive Local Framework for Intelligent Navigation", FONT_BODY);
            if !i18n::localized() {
                hint(ui, "Исполнительная локальная система интеллектуальной навигации");
            }
            label(ui, "Автономный интеллект рабочего стола. Локально. Приватно. Умно. Автономно.", FONT_CONTROL, BODY);
            divider(ui);
            hint(ui, "Copyright 2026 Ilya Ring");
            hint(ui, "Лицензия Apache 2.0. Сторонние компоненты и модели распространяются на условиях своих лицензий.");
            wrap_row(ui, |ui| {
                if ghost_button(ui, "Лицензия").clicked() {
                    engine::open_path(&self.root.join("LICENSE"));
                }
                if ghost_button(ui, "Сторонние компоненты").clicked() {
                    engine::open_path(&self.root.join("THIRD-PARTY-NOTICES.txt"));
                }
            });
        });
    }

    fn folder(&mut self, ui: &mut Ui) {
        let w = button_width(ui, "Обзор…");
        let mut enter = false;
        row(ui, |ui| {
            let fw = ui.available_width() - w - GAP_S;
            let r = field_ex(ui, "target", &mut self.target, "C:\\Elfin", fw, Some("folder"));
            enter = submitted(ui, &r);
            if ghost_button(ui, "Обзор…").clicked() {
                if let Some(d) = rfd::FileDialog::new().set_title(tr("Папка установки")).pick_folder() {
                    self.target = engine::picked_target(&d);
                }
            }
        });
        self.refresh_target();
        match &self.target_info {
            (Err(e), ..) => banner(ui, ERR, "", e),
            (Ok(t), free, again) => {
                if let Some(f) = free {
                    hint(ui, fmt("Свободно на диске: {0}", &[&size(*f)]));
                }
                if *again {
                    banner(ui, ACCENT, "Здесь уже установлен Элфин", "Установка проверит компоненты и докачает недостающие. Ваши данные сохранятся.");
                } else if !engine::same_dir(&self.root, t) && t.join("models").is_dir() {
                    banner(ui, ACCENT, "", "Найденные в этой папке модели и данные будут использованы повторно.");
                }
                if t.as_os_str().len() > 120 {
                    banner(ui, WARN, "", engine::LONG_PATH);
                }
            }
        }
        if !self.error.is_empty() {
            banner(ui, ERR, "", &self.error);
        }
        card(ui, |ui| {
            section(ui, "Ярлыки и запуск", "");
            checkbox(ui, &mut self.opts.desktop, "Создать ярлык на рабочем столе", "");
            checkbox(ui, &mut self.opts.start_menu, "Создать ярлык в меню «Пуск»", "");
            checkbox(ui, &mut self.opts.autostart, "Запускать Элфина при входе в Windows", "");
        });
        hint(ui, "Элфин появится в списке установленных приложений Windows, откуда его можно удалить.");
        if enter {
            let ctx = ui.ctx().clone();
            self.to_components(&ctx);
        }
    }

    fn components(&mut self, ui: &mut Ui) {
        if self.plan_rx.is_some() {
            busy(ui, if self.verifying { "Сверяю SHA-256 скачанных файлов…" } else { "Проверяю компьютер и составляю список загрузок…" });
            return;
        }
        if !self.error.is_empty() {
            if banner_with(ui, ERR, "Не удалось подготовить установку", &self.error, Some("Повторить")) {
                let ctx = ui.ctx().clone();
                self.load(&ctx, false);
            }
            return;
        }
        let Some(plan) = self.plan.clone() else { return };
        inset(ui, CARD, CARD_BORDER, |ui| {
            strong(ui, "Компьютер", FONT_CONTROL);
            label(ui, plan.hardware.clone(), FONT_CONTROL, MUTED);
        });
        if plan.redist {
            banner(ui, WARN, "", "Не установлен Microsoft Visual C++ Redistributable (x64). Он нужен для распознавания и синтеза речи.");
            checkbox(ui, &mut self.opts.redist, "Скачать его с сайта Microsoft и установить", "");
        }
        let about = if self.opts.skip_models {
            "Языковая модель не будет скачана."
        } else if plan.saved_model {
            "Выбрана модель, которой вы уже пользуетесь."
        } else {
            "Рекомендуемая модель подобрана под этот компьютер."
        };
        section(ui, "Языковая модель", about);
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            for m in &plan.catalog {
                let tag = if m.recommended { Some(("Рекомендуется", OK)) } else if !m.fits { Some(("Слишком тяжёлая", WARN)) } else { None };
                let on = !self.opts.skip_models && m.id == self.model;
                if option(ui, on, &m.title, &size(m.size()), tag) && !on {
                    self.model = m.id.clone();
                    self.model_manual = true;
                    self.opts.skip_models = false;
                    self.later_manual = true;
                }
            }
            if option(ui, self.opts.skip_models, "Будут установлены позднее", "Без загрузки", None) {
                self.opts.skip_models = true;
                self.later_manual = true;
            }
        });
        if self.opts.skip_models {
            banner(ui, ACCENT, "", if plan.no_model { LATER } else { "Новая модель не скачивается. Элфин будет использовать уже установленную." });
        } else if plan.entry(&self.model).is_some_and(|m| !m.fits) {
            banner(ui, WARN, "", "Выбранная модель тяжелее рекомендуемой для этого компьютера.");
        }
        let wanted = plan.wanted(&self.model, self.opts.skip_models);
        let files = plan.all_files(wanted);
        if self.no_space(&plan) {
            banner(ui, ERR, "Недостаточно места на диске", &fmt("Нужно {0} вместе с запасом, свободно {1}. Освободите место, выберите модель поменьше или другую папку.", &[&size(plan.need_for(wanted) + plan.reserve), &size(plan.free.max(0) as u64)]));
        }
        let total = to_download(&files);
        let summary = if plan.free >= 0 { fmt("Скачать: {0}. Свободно на диске: {1}.", &[&size(total), &size(plan.free as u64)]) } else { fmt("Скачать: {0}.", &[&size(total)]) };
        if section_with(ui, "Загрузки", &summary, if self.hashes { "Скрыть SHA-256" } else { "Показать SHA-256" }) {
            self.hashes = !self.hashes;
        }
        let hashes = self.hashes;
        card(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            for g in groups(&files, |f| &f.title) {
                let bytes: u64 = g.iter().map(|f| f.size).sum();
                let worst = g.iter().find(|f| f.state == "hash" || f.state == "size").or(g.iter().find(|f| f.state != "ok")).unwrap_or(&g[0]);
                let (state, color) = plan_state(worst, plan.verified);
                let title = if g[0].optional { fmt("{0} (необязательно)", &[&g[0].title]) } else { g[0].title.clone() };
                line(ui, &title, &format!("{} · {}", size(bytes), tr(&state)), color, true);
                if hashes {
                    for f in &g {
                        hint(ui, format!("{} · {}", f.name, size(f.size)));
                        mono(ui, &f.sha256, DIM);
                    }
                    ui.add_space(6.0);
                }
            }
            divider(ui);
            line(ui, &format!("Python {}", plan.python), "", DIM, true);
            for v in &plan.venvs {
                let (s, c) = if v.missing == 0 { (fmt("Пакетов: {0}", &[&v.total.to_string()]), OK) } else { (fmt("Будет установлено пакетов: {0}", &[&v.missing.to_string()]), MUTED) };
                line(ui, &v.title, &s, c, false);
            }
            let b = if plan.browser.is_empty() { "будет установлен Chromium".to_string() } else { plan.browser.clone() };
            line(ui, "Браузер для Playwright", &b, MUTED, false);
        });
        if files.iter().any(|f| f.state == "ok") && !plan.verified && ghost_button(ui, "Сверить SHA-256 скачанных файлов").clicked() {
            let ctx = ui.ctx().clone();
            self.load(&ctx, true);
        }
    }

    fn no_space(&self, plan: &Plan) -> bool {
        plan.no_space(plan.wanted(&self.model, self.opts.skip_models))
    }

    fn log_view(&mut self, ui: &mut Ui) {
        if self.progress.log.is_empty() {
            return;
        }
        wrap_row(ui, |ui| {
            if ghost_button(ui, if self.show_log { "Скрыть журнал" } else { "Показать журнал" }).clicked() {
                self.show_log = !self.show_log;
            }
            if self.show_log && ghost_button(ui, "Копировать").clicked() {
                ui.ctx().copy_text(self.progress.log.join("\n"));
            }
        });
        if self.show_log {
            inset(ui, FIELD, CARD_BORDER, |ui| {
                egui::ScrollArea::vertical().id_salt("log").max_height(180.0).stick_to_bottom(true).auto_shrink([false, true]).show(ui, |ui| {
                    let from = self.progress.log.len().saturating_sub(300);
                    mono(ui, &self.progress.log[from..].join("\n"), MUTED);
                });
            });
        }
    }

    fn files_view(&self, ui: &mut Ui) {
        card(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            for g in groups(&self.progress.items, |i| &i.file.title) {
                let pick = |s: State| g.iter().find(|i| i.state == s).copied();
                let lead = [State::Mismatch, State::Failed, State::Download, State::Verify, State::Skipped, State::Waiting].into_iter().find_map(pick).unwrap_or(g[0]);
                let (have, total) = g.iter().fold((0, 0), |(h, t), i| (h + i.have, t + i.file.size));
                let (mut state, color) = item_state(lead);
                if lead.state == State::Download || (lead.state == State::Waiting && have > 0) {
                    state = fmt("{0} из {1}", &[&size(have), &size(total)]);
                } else if lead.state == State::Done && g.iter().any(|i| !i.actual.is_empty()) {
                    state = "SHA-256 совпал".into();
                }
                line(ui, &g[0].file.title, &state, color, true);
                if matches!(lead.state, State::Download | State::Verify) {
                    bar(ui, have as f32 / total.max(1) as f32, 4.0, ACCENT);
                }
                for f in &g {
                    if f.state == State::Mismatch {
                        hint(ui, fmt("{0}: ожидался SHA-256", &[&f.file.name]));
                        mono(ui, &f.file.sha256, MUTED);
                        hint(ui, "Получен SHA-256");
                        mono(ui, &f.actual, ERR);
                    } else if self.hashes || matches!(f.state, State::Download | State::Verify | State::Failed) {
                        hint(ui, format!("{} · {}", f.file.name, tr(&item_state(f).0)));
                        mono(ui, &format!("SHA-256 {}", f.file.sha256), if f.state == State::Done && !f.actual.is_empty() { OK } else { DIM });
                    }
                }
            }
        });
    }

    fn installing(&mut self, ui: &mut Ui) {
        let (have, total) = self.progress.totals();
        let stage = STAGES[self.progress.stage.min(STAGES.len() - 1)].1;
        fixed(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            line(ui, stage, &fmt("{0} из {1}", &[&size(have), &size(total)]), MUTED, true);
            bar(ui, have as f32 / total.max(1) as f32, 8.0, ACCENT);
            let step = if self.copy_rx.is_some() {
                fmt("Копирую файлы программы: {0} из {1}", &[&self.copied.0.to_string(), &self.copied.1.to_string()])
            } else if !self.progress.step.is_empty() {
                self.progress.step.clone()
            } else {
                self.progress.log.last().cloned().unwrap_or_default()
            };
            let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 20.0), Sense::hover());
            text_fit(ui.painter(), r.left_center(), Align2::LEFT_CENTER, &step, FontId::proportional(FONT_HINT), DIM, r.width());
        });
        scroll(ui, "install", |ui| {
            for w in &self.progress.warnings {
                banner(ui, WARN, "", w);
            }
            checkbox(ui, &mut self.hashes, "Показывать SHA-256 всех файлов", "");
            self.files_view(ui);
            self.log_view(ui);
        });
    }

    fn body(&mut self, ui: &mut Ui) {
        self.header(ui);
        if self.screen == Screen::Install {
            return self.installing(ui);
        }
        let salt = format!("{:?}", self.screen);
        if self.screen == Screen::Done {
            fixed(ui, |ui| {
                checkbox(ui, &mut self.launch, "Запустить Элфина", "");
            });
        }
        scroll(ui, &salt, |ui| match self.screen {
            Screen::Fatal => banner(ui, ERR, "", &self.error),
            Screen::Language => self.language(ui),
            Screen::Folder => self.folder(ui),
            Screen::Components => self.components(ui),
            Screen::Failed => {
                banner(ui, ERR, "", &self.error);
                for w in &self.progress.warnings {
                    banner(ui, WARN, "", w);
                }
                self.log_view(ui);
                if self.progress.items.iter().any(|i| matches!(i.state, State::Failed | State::Mismatch)) {
                    self.files_view(ui);
                }
            }
            Screen::Done => {
                banner(ui, OK, if self.progress.warnings.is_empty() { "Все компоненты установлены" } else { "Установка завершена с замечаниями" }, "Удалить программу можно в параметрах Windows, в разделе «Приложения».");
                if self.opts.skip_models && self.plan.as_ref().is_some_and(|p| p.no_model) {
                    banner(ui, ACCENT, "Языковая модель не установлена", "Позже её можно установить в разделе «Сервис» или выбрать свой файл GGUF.");
                }
                for w in &self.progress.warnings {
                    banner(ui, WARN, "", w);
                }
                if !self.error.is_empty() {
                    banner(ui, ERR, "", &self.error);
                }
                self.log_view(ui);
            }
            Screen::Remove => {
                let with = |t: &str, n: Option<u64>| match n {
                    Some(n) => format!("{} ({})", tr(t), size(n)),
                    None => tr(t),
                };
                card(ui, |ui| {
                    section(ui, "Удалить также модели и данные?", "Неотмеченное останется в папке, и его можно будет использовать при новой установке.");
                    checkbox(ui, &mut self.remove_models, &with("Удалить скачанные модели", self.sizes.map(|s| s.0)), "Языковые и речевые модели из папки models. Модели, подключённые из других папок, останутся.");
                    checkbox(ui, &mut self.remove_data, &with("Удалить мои данные", self.sizes.map(|s| s.1)), "Чаты, память, задачи, навыки, документы, настройки, образец голоса и ключи облачных моделей.");
                });
                if self.remove_data {
                    banner(ui, WARN, "", "Удалённые данные нельзя будет восстановить.");
                }
                hint(ui, "Если Элфин запущен, он будет закрыт.");
            }
            Screen::Removing => busy(ui, self.progress.log.last().map(String::as_str).unwrap_or("Начинаю удаление…")),
            Screen::Removed => {
                banner(ui, OK, "", "Программа, её ярлыки и запись в списке приложений Windows удалены.");
                if self.root.is_dir() {
                    let what = match (self.remove_models, self.remove_data) {
                        (false, false) => "Модели и ваши данные сохранены в папке {0}",
                        (false, true) => "Модели сохранены в папке {0}",
                        (true, false) => "Ваши данные сохранены в папке {0}",
                        (true, true) => "В папке {0} остались посторонние файлы.",
                    };
                    body(ui, fmt(what, &[&self.root.display().to_string()]));
                    if ghost_button(ui, "Открыть папку").clicked() {
                        engine::open_path(&self.root);
                    }
                }
            }
            Screen::Install => {}
        });
    }

    fn footer(&mut self, ui: &mut Ui, rect: Rect) {
        let ctx = ui.ctx().clone();
        let mut r = ui.new_child(UiBuilder::new().max_rect(rect).layout(Layout::right_to_left(Align::Center)));
        let main = |ui: &mut Ui, t: &str, on: bool| button_ex(ui, t, ButtonKind::Primary, 130.0, on).clicked();
        match self.screen {
            Screen::Fatal | Screen::Removed => {
                if main(&mut r, "Закрыть", true) {
                    self.close = true;
                }
            }
            Screen::Language => {
                if main(&mut r, "Далее", true) {
                    self.screen = Screen::Folder;
                }
                if ghost_button(&mut r, "Отмена").clicked() {
                    self.close = true;
                }
            }
            Screen::Folder => {
                if main(&mut r, "Далее", self.target_info.0.is_ok()) {
                    self.to_components(&ctx);
                }
                if ghost_button(&mut r, "Назад").clicked() {
                    self.error.clear();
                    self.screen = Screen::Language;
                }
            }
            Screen::Components => {
                let ready = self.plan_rx.is_none() && self.error.is_empty() && self.plan.as_ref().is_some_and(|p| !self.no_space(p));
                if main(&mut r, "Установить", ready) {
                    self.install(&ctx);
                }
                if ghost_button(&mut r, "Назад").clicked() {
                    self.error.clear();
                    self.checked = "\0".into();
                    self.refresh_target();
                    self.screen = Screen::Folder;
                }
            }
            Screen::Install => {
                if button_ex(&mut r, "Остановить", ButtonKind::Ghost, 0.0, self.run.is_some()).clicked() {
                    self.confirm_stop = true;
                }
            }
            Screen::Failed => {
                if main(&mut r, "Повторить", true) {
                    if self.args.uninstall {
                        self.error.clear();
                        self.screen = Screen::Remove;
                    } else {
                        self.screen = Screen::Components;
                        self.load(&ctx, false);
                    }
                }
                if ghost_button(&mut r, "Закрыть").clicked() {
                    self.close = true;
                }
            }
            Screen::Done => {
                if main(&mut r, &fmt("Завершить@@setup", &[]), true) {
                    match if self.launch { engine::launch(&self.opts.target) } else { Ok(()) } {
                        Ok(()) => self.close = true,
                        Err(e) => self.error = e,
                    }
                }
            }
            Screen::Remove => {
                if button_ex(&mut r, "Удалить Элфина", ButtonKind::Danger, 130.0, true).clicked() {
                    self.progress = Progress::default();
                    match Run::uninstall(&self.root, self.remove_models, self.remove_data) {
                        Ok(run) => {
                            self.run = Some(run);
                            self.screen = Screen::Removing;
                        }
                        Err(e) => self.fail(e),
                    }
                }
                if ghost_button(&mut r, "Отмена").clicked() {
                    self.close = true;
                }
            }
            Screen::Removing => {}
        }
    }

    fn sidebar(&self, ui: &Ui, rect: Rect) {
        let p = ui.painter();
        p.rect_filled(rect, 0.0, SIDEBAR);
        p.vline(rect.right(), rect.y_range(), Stroke::new(1.0_f32, CARD_BORDER));
        let c = Pos2::new(rect.left() + 52.0, rect.top() + 64.0);
        for i in 0..10 {
            p.circle_filled(c, 46.0 - i as f32 * 2.0, mix(SIDEBAR, ACCENT, 0.008 + i as f32 * 0.008));
        }
        paint_mark(p, c, 60.0);
        paint_wordmark(p, Pos2::new(rect.left() + 94.0, c.y), semibold(22.0), TEXT, true);
        let mut y = rect.top() + 140.0;
        let x = rect.left() + 36.0;
        let mut item = |text: &str, state: i8, small: bool| {
            if state == 3 {
                y += 12.0;
                return;
            }
            let at = Pos2::new(x, y);
            let text = &fmt(text, &[]);
            match state {
                -1 => paint_icon(p, Rect::from_center_size(at, Vec2::splat(if small { 13.0 } else { 16.0 })), "check", OK),
                0 => {
                    p.circle_filled(at, if small { 4.0 } else { 6.0 }, ACCENT);
                }
                2 => paint_icon(p, Rect::from_center_size(at, Vec2::splat(16.0)), "error", ERR),
                _ => {
                    p.circle_stroke(at, if small { 3.5 } else { 5.0 }, Stroke::new(1.5_f32, BORDER_HOVER));
                }
            }
            let font = if state == 0 { semibold(if small { 13.0 } else { 15.0 }) } else { FontId::proportional(if small { 13.0 } else { 15.0 }) };
            text_fit(p, Pos2::new(x + 20.0, y), Align2::LEFT_CENTER, text, font, if state == 0 { TEXT } else if state == 1 { DIM } else { MUTED }, rect.right() - x - 30.0);
            y += if small { 24.0 } else { 36.0 };
        };
        if self.args.uninstall {
            let now = match self.screen { Screen::Removing => 1, Screen::Removed => 2, _ => 0 };
            for (i, t) in ["Выбор", "Удаление программы", "Готово@@setup"].iter().enumerate() {
                item(t, if self.screen == Screen::Failed && i == 1 { 2 } else if i < now || now == 2 { -1 } else if i == now { 0 } else { 1 }, false);
            }
        } else {
            let now = match self.screen {
                Screen::Folder => 1,
                Screen::Components => 2,
                Screen::Install | Screen::Failed => 3,
                Screen::Done => 4,
                _ => 0,
            };
            for (i, t) in STEPS.iter().enumerate() {
                let failed = self.screen == Screen::Failed && i == 3;
                item(t, if failed { 2 } else if i < now { -1 } else if i == now { 0 } else { 1 }, false);
                if i == 3 && now == 3 {
                    for (k, (id, name)) in STAGES.iter().enumerate() {
                        if *id == "model" && self.opts.skip_models {
                            continue;
                        }
                        let s = self.progress.stage;
                        item(name, if k < s { -1 } else if k == s { 0 } else { 1 }, true);
                    }
                    item("", 3, true);
                }
            }
        }
        if y < rect.bottom() - 50.0 {
            let g = text_galley(p, if self.args.uninstall { "Удаление Элфина" } else { "Установка Элфина" }, FontId::proportional(12.0), DIM, rect.width() - 48.0, 2);
            p.galley(Pos2::new(rect.left() + 26.0, rect.bottom() - 40.0), g, DIM);
        }
    }

    fn dialogs(&mut self, ui: &mut Ui, rect: Rect) {
        if self.confirm_stop {
            let out = dialog(ui, rect, "stop", 460.0, "Остановить установку?", &[("Продолжить установку", ButtonKind::Ghost), ("Остановить", ButtonKind::Danger)], |ui| {
                label(ui, "Уже скачанные файлы сохранятся. При следующем запуске установка продолжится.", FONT_BODY, BODY);
            });
            match out.action {
                Some(1) if self.run.is_some() => self.stop(),
                Some(_) => self.confirm_stop = false,
                None if out.outside => self.confirm_stop = false,
                None => {}
            }
        } else if let Some(ask) = self.progress.ask.clone() {
            let out = dialog(ui, rect, "ask", 640.0, "Файл модели Silero изменился", &[("Не устанавливать", ButtonKind::Primary), ("Доверять и установить", ButtonKind::Danger)], |ui| {
                label(ui, "Файл модели Silero на сервере отличается от проверенного.", FONT_BODY, TEXT);
                label(ui, "Обычно так бывает, когда авторы Silero обновляют модель. Модель содержит исполняемый код.", FONT_CONTROL, BODY);
                hint(ui, "Без этой модели будет звучать голос Windows.");
                inset(ui, FIELD, CARD_BORDER, |ui| {
                    mono(ui, &ask.url, MUTED);
                    hint(ui, fmt("Ожидался SHA-256 ({0} байт)", &[&ask.expected_size.to_string()]));
                    mono(ui, &ask.expected, MUTED);
                    hint(ui, fmt("Получен SHA-256 ({0} байт)", &[&ask.actual_size.to_string()]));
                    mono(ui, &ask.actual, WARN);
                });
            });
            if let (Some(a), Some(run)) = (out.action, &self.run) {
                run.reply(a == 1);
                self.progress.ask = None;
            }
        }
    }
}

impl eframe::App for Setup {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        BG_CHAT.to_normalized_gamma_f32()
    }

    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.poll(ctx);
        if ctx.input(|i| i.viewport().close_requested()) && matches!(self.screen, Screen::Install | Screen::Removing) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.request_close();
        }
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(BG_CHAT)).show(ctx, |ui| {
            let rect = ui.max_rect();
            let drag = ui.interact(Rect::from_min_size(rect.min, Vec2::new(rect.width(), 36.0)), ui.id().with("drag"), Sense::drag());
            if drag.drag_started() {
                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            }
            let side = Rect::from_min_size(rect.min, Vec2::new(240.0, rect.height()));
            self.sidebar(ui, side);
            let main = Rect::from_min_max(Pos2::new(side.right() + 1.0, rect.top()), rect.max);
            for (i, icon) in ["close", "min"].iter().enumerate() {
                let b = Rect::from_min_size(Pos2::new(rect.right() - 44.0 * (i + 1) as f32 - 4.0, rect.top() + 4.0), Vec2::new(42.0, 30.0));
                let hit = ui.interact(b, ui.id().with(icon), Sense::click());
                if hit.hovered() {
                    ui.painter().rect_filled(b, 6.0, if i == 0 { mix(BG_CHAT, ERR, 0.35) } else { HOVER });
                }
                paint_icon(ui.painter(), Rect::from_center_size(b.center(), Vec2::splat(14.0)), icon, if hit.hovered() { TEXT } else { MUTED });
                if hit.clicked() {
                    if i == 0 { self.request_close() } else { ctx.send_viewport_cmd(ViewportCommand::Minimized(true)) }
                }
            }
            let foot = Rect::from_min_max(Pos2::new(main.left(), main.bottom() - 68.0), main.max);
            ui.painter().rect_filled(foot, 0.0, SIDEBAR);
            ui.painter().hline(foot.x_range(), foot.top(), Stroke::new(1.0_f32, CARD_BORDER));
            let area = Rect::from_min_max(main.min + Vec2::new(8.0, 16.0), Pos2::new(main.right() - 8.0, foot.top()));
            self.refresh_target_if_needed();
            page(ui, area, |ui| self.body(ui));
            self.footer(ui, foot.shrink2(Vec2::new(32.0, 0.0)));
            self.dialogs(ui, rect);
            ui.painter().rect_stroke(rect, 0.0, Stroke::new(1.0_f32, BORDER), StrokeKind::Inside);
        });
        if self.close {
            self.close = false;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }
}

impl Setup {
    fn refresh_target_if_needed(&mut self) {
        if self.screen == Screen::Folder {
            self.refresh_target();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_on_by_default() {
        let o = defaults(&Args::default());
        assert!(o.desktop && o.start_menu && !o.autostart);
    }
}
