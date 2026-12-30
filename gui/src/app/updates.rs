//! Уведомление о новой версии и карточка обновлений в разделе «Сервис».

use std::sync::mpsc::{self, Receiver};

use super::*;
use crate::draw::VERSION;
use crate::i18n::{self, fmt};
use crate::update::{self, Checked, Config, Failure, Release, Source, Step};

#[derive(Clone, PartialEq, Default)]
enum State {
    #[default]
    Idle,
    Checking { manual: bool },
    NoRelease,
    UpToDate,
    Available(Release),
    Loading { release: Release, step: Step },
    Ready(String),
    Failed { error: Failure, release: Option<Release> },
}

#[derive(Clone, PartialEq)]
enum Ask {
    Install,
    Restart,
    Repo(String),
}

enum Event {
    Checked(Result<Checked, Failure>),
    Step(Step),
    Prepared(Result<(), Failure>),
}

#[derive(Default)]
pub(super) struct Updates {
    config: Config,
    state: State,
    rx: Option<Receiver<Event>>,
    cancel: Arc<AtomicBool>,
    ask: Option<Ask>,
    /// Карточка над лентой чата.
    notice: bool,
    /// Итог прошлого обновления.
    outcome: Option<(String, Result<(), Failure>)>,
    repo: String,
    repo_error: Option<Failure>,
    settings: bool,
    installable: bool,
    notes: (String, String, String),
}

impl Updates {
    pub(super) fn covered(&self) -> bool {
        self.ask.is_some()
    }

    pub(super) fn close_top(&mut self) -> bool {
        self.ask.take().is_some()
    }

    fn busy(&self) -> bool {
        matches!(self.state, State::Checking { .. } | State::Loading { .. })
    }

    fn notes(&mut self, body: &str) -> String {
        let lang = i18n::current();
        if self.notes.0 != lang || self.notes.1 != body {
            self.notes = (lang.clone(), body.to_string(), update::notes_for(body, &lang));
        }
        self.notes.2.clone()
    }
}

fn text_of(e: &Failure) -> String {
    let (t, arg) = e.message();
    fmt(t, &[&arg])
}

fn megabytes(bytes: u64) -> String {
    let n = format!("{:.1}", bytes as f64 / 1_048_576.0);
    fmt("{0} МБ", &[&if i18n::localized() { i18n::decimal(n) } else { n.replace('.', ",") }])
}

fn paint_notes(ui: &mut egui::Ui, salt: &str, notes: &str, height: f32) {
    widgets::inset(ui, FIELD, CARD_BORDER, |ui| {
        if notes.is_empty() {
            hint(ui, "Описание изменений не опубликовано.");
            return;
        }
        egui::ScrollArea::vertical().id_salt(salt).max_height(height).auto_shrink([false, true]).show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(notes).size(14.0).color(BODY)).wrap().selectable(true));
        });
    });
}

enum Act {
    Install,
    Keep,
    Cancel,
    Restart,
    Later,
}

impl JarvisApp {
    pub(super) fn init_updates(&mut self, ctx: &egui::Context) {
        let u = &mut self.updates;
        u.config = Config::load(&self.root);
        u.repo = u.config.repo.clone();
        u.installable = update::installable(&self.root);
        if u.installable {
            u.outcome = update::take_result(&self.root);
            match update::prepared(&self.root, VERSION) {
                Some(v) => {
                    u.state = State::Ready(v);
                    u.notice = true;
                }
                None => update::discard(&self.root),
            }
        }
        if let Some((v, Ok(()))) = u.outcome.clone() {
            self.toast(fmt("ELFIN обновлён до версии {0}", &[&v]));
        }
        if self.updates.config.check_on_start && !self.updates_offline() && self.updates.state == State::Idle {
            self.check_updates(ctx, false);
        }
    }

    fn updates_offline(&self) -> bool {
        self.web_mode == "offline" || self.private_mode
    }

    fn check_updates(&mut self, ctx: &egui::Context, manual: bool) {
        if self.demo || self.updates.busy() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.updates.rx = Some(rx);
        self.updates.state = State::Checking { manual };
        let (repo, ctx) = (self.updates.config.repo.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Event::Checked(update::check(&Source::github(), &repo, VERSION)));
            ctx.request_repaint();
        });
    }

    fn download_update(&mut self, ctx: &egui::Context) {
        let release = match &self.updates.state {
            State::Available(r) | State::Failed { release: Some(r), .. } => r.clone(),
            _ => return,
        };
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let total = release.asset.as_ref().map_or(0, |a| a.size);
        self.updates.rx = Some(rx);
        self.updates.cancel = cancel.clone();
        self.updates.state = State::Loading { release: release.clone(), step: Step::Download { done: 0, total } };
        let (root, ctx) = (self.root.clone(), ctx.clone());
        std::thread::spawn(move || {
            let mut last = Instant::now();
            let result = update::prepare(&Source::github(), &root, &release, &mut |step| {
                if step == Step::Verify || last.elapsed().as_millis() > 100 {
                    last = Instant::now();
                    let _ = tx.send(Event::Step(step));
                    ctx.request_repaint();
                }
                !cancel.load(Ordering::Relaxed)
            });
            let _ = tx.send(Event::Prepared(result));
            ctx.request_repaint();
        });
    }

    pub(super) fn poll_updates(&mut self) {
        let Some(rx) = &self.updates.rx else { return };
        let events: Vec<Event> = rx.try_iter().collect();
        for ev in events {
            let u = &mut self.updates;
            match (ev, u.state.clone()) {
                (Event::Checked(res), State::Checking { manual }) => {
                    u.rx = None;
                    u.notice = false;
                    u.state = match res {
                        Ok(Checked::Available(r)) => {
                            u.notice = r.version != u.config.skipped;
                            if u.notice {
                                let text = fmt("Вышла новая версия ELFIN {0}. Подробности в разделе «Сервис».", &[&r.version]);
                                self.notices.insert(0, Notice { text, read: false });
                            }
                            State::Available(*r)
                        }
                        Ok(Checked::NoRelease) => State::NoRelease,
                        Ok(Checked::UpToDate) => State::UpToDate,
                        // Сбой фоновой проверки пользователя не беспокоит.
                        Err(_) if !manual => State::Idle,
                        Err(error) => State::Failed { error, release: None },
                    };
                }
                (Event::Step(step), State::Loading { release, .. }) => u.state = State::Loading { release, step },
                (Event::Prepared(res), State::Loading { release, .. }) => {
                    u.rx = None;
                    u.notice = true;
                    u.state = match res {
                        Ok(()) => {
                            u.ask = Some(Ask::Restart);
                            State::Ready(release.version)
                        }
                        Err(Failure::Cancelled) => State::Available(release),
                        Err(error) => State::Failed { error, release: Some(release) },
                    };
                }
                _ => {}
            }
        }
    }

    fn save_update_config(&mut self) {
        if let Err(e) = self.updates.config.save(&self.root) {
            self.toast(text_of(&e));
        }
    }

    fn update_act(&mut self, act: Act) {
        match act {
            Act::Install => self.updates.ask = Some(Ask::Install),
            Act::Restart => self.updates.ask = Some(Ask::Restart),
            Act::Cancel => self.updates.cancel.store(true, Ordering::Relaxed),
            Act::Later => self.updates.notice = false,
            Act::Keep => {
                self.updates.notice = false;
                match self.updates.state.clone() {
                    State::Available(r) | State::Failed { release: Some(r), .. } => {
                        self.updates.config.skipped = r.version.clone();
                        self.updates.state = State::Available(r);
                    }
                    State::Ready(v) => {
                        update::discard(&self.root);
                        self.updates.config.skipped = v;
                        self.updates.state = State::Idle;
                    }
                    _ => return,
                }
                self.save_update_config();
                self.toast(fmt("Оставлена версия {0}. Обновиться можно позже в разделе «Сервис».", &[VERSION]));
            }
        }
    }

    /// Состояние найденного обновления: общее для уведомления и карточки.
    fn paint_update_state(&mut self, ui: &mut egui::Ui, compact: bool) {
        let mut act = None;
        let keep = fmt("Оставить {0}", &[VERSION]);
        let can = self.updates.installable;
        let install_buttons = |ui: &mut egui::Ui, r: &Release, act: &mut Option<Act>, skipped: bool| {
            wrap_row(ui, |ui| {
                if can && r.asset.is_some() && primary_button(ui, "Скачать и обновить").clicked() {
                    *act = Some(Act::Install);
                }
                if !skipped && ghost_button(ui, &keep).clicked() {
                    *act = Some(Act::Keep);
                }
            });
        };
        let skipped = |u: &Updates, r: &Release| !compact && u.config.skipped == r.version;
        match self.updates.state.clone() {
            State::Available(r) => {
                row(ui, |ui| {
                    strong(ui, fmt("Доступна версия {0}", &[&r.version]), widgets::FONT_SECTION);
                    hint(ui, fmt("Сейчас установлена {0}", &[VERSION]));
                });
                let notes = self.updates.notes(&r.notes);
                paint_notes(ui, if compact { "upd-notes-chat" } else { "upd-notes" }, &notes, if compact { 96.0 } else { 220.0 });
                if r.asset.is_none() {
                    hint(ui, text_of(&Failure::NoAsset));
                } else if !can {
                    hint(ui, text_of(&Failure::Source));
                }
                let skipped = skipped(&self.updates, &r);
                if skipped {
                    hint(ui, "Вы решили остаться на текущей версии. Напоминание об этой версии больше не появится.");
                }
                install_buttons(ui, &r, &mut act, skipped);
            }
            State::Loading { release, step } => {
                strong(ui, fmt("Обновление до версии {0}", &[&release.version]), widgets::FONT_SECTION);
                match step {
                    Step::Download { done, total } => {
                        let (bar, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 6.0), Sense::hover());
                        ui.painter().rect_filled(bar, 3.0, CONTROL_HOVER);
                        let part = if total > 0 { done as f32 / total as f32 } else { 0.0 };
                        ui.painter().rect_filled(Rect::from_min_size(bar.min, Vec2::new(bar.width() * part, 6.0)), 3.0, ACCENT);
                        row(ui, |ui| {
                            label(ui, fmt("Скачано {0} из {1}", &[&megabytes(done), &megabytes(total)]), 14.0, BODY);
                            if ghost_button(ui, "Отмена").clicked() {
                                act = Some(Act::Cancel);
                            }
                        });
                    }
                    Step::Verify => {
                        row(ui, |ui| {
                            ui.add(egui::Spinner::new().size(18.0).color(ACCENT));
                            label(ui, "Проверяю SHA-256 и распаковываю пакет…", 14.0, BODY);
                        });
                    }
                }
            }
            State::Ready(v) => {
                banner(ui, OK, &fmt("Версия {0} готова к установке", &[&v]), "Сумма SHA-256 проверена. Перезапустите ELFIN, чтобы завершить обновление.");
                wrap_row(ui, |ui| {
                    if primary_button(ui, "Перезапустить").clicked() {
                        act = Some(Act::Restart);
                    }
                    if compact && ghost_button(ui, "Позже").clicked() {
                        act = Some(Act::Later);
                    }
                    if ghost_button(ui, &keep).clicked() {
                        act = Some(Act::Keep);
                    }
                });
            }
            State::Failed { error, release } => {
                let title = if release.is_some() { "Не удалось подготовить обновление" } else { "Не удалось проверить обновления" };
                banner(ui, ERR, title, &text_of(&error));
                if let Some(r) = release {
                    install_buttons(ui, &r, &mut act, false);
                }
            }
            State::Checking { .. } => {
                row(ui, |ui| {
                    ui.add(egui::Spinner::new().size(16.0).color(ACCENT));
                    hint(ui, "Проверяю обновления…");
                });
            }
            State::NoRelease => {
                hint(ui, "Опубликованных релизов пока нет.");
            }
            State::UpToDate => {
                label(ui, "Установлена последняя версия.", 14.0, OK);
            }
            State::Idle => {}
        }
        if let Some(a) = act {
            self.update_act(a);
        }
    }

    /// Уведомление над лентой чата.
    pub(super) fn paint_update_notice(&mut self, ui: &mut egui::Ui, room: f32) -> bool {
        if let Some((v, Err(e))) = self.updates.outcome.clone() {
            if widgets::banner_with(ui, ERR, &fmt("Не удалось установить версию {0}", &[&v]), &text_of(&e), Some("Скрыть")) {
                self.updates.outcome = None;
            }
            return true;
        }
        if !self.updates.notice {
            return false;
        }
        if room < 300.0 {
            if let State::Available(r) = &self.updates.state {
                if widgets::banner_with(ui, ACCENT, &fmt("Доступна версия {0}", &[&r.version]), "", Some("Подробнее")) {
                    self.set_page("service");
                }
                return true;
            }
        }
        item_card(ui, |ui| self.paint_update_state(ui, true));
        true
    }

    pub(super) fn paint_updates_card(&mut self, ui: &mut egui::Ui) {
        card(ui, |ui| {
            let idle = !self.demo && !self.updates.busy() && !matches!(self.updates.state, State::Ready(_));
            let w = button_width(ui, "Проверить обновления");
            let about = fmt("Установлена версия {0}. Источник: github.com/{1}", &[VERSION, &self.updates.config.repo]);
            let clicked = split_row(ui, w, |ui| section(ui, "Обновления", &about), |ui| button_ex(ui, "Проверить обновления", ButtonKind::Ghost, 0.0, idle).clicked());
            if clicked {
                self.check_updates(ui.ctx(), true);
            }
            self.paint_update_state(ui, false);
            if self.updates.config.check_on_start && self.updates_offline() && !self.demo {
                hint(ui, "При запуске проверка пропускается, пока включён режим «Без сети» или приватный режим.");
            }
            divider(ui);
            let mut on = self.updates.config.check_on_start;
            if toggle_row(ui, &mut on, "Проверять обновления при запуске", "ELFIN только сообщает о новой версии. Загрузка и установка начинаются по вашему выбору.") && !self.demo {
                self.updates.config.check_on_start = on;
                self.save_update_config();
            }
            let toggle = if self.updates.settings { "Скрыть источник" } else { "Изменить источник" };
            if ghost_button(ui, toggle).clicked() {
                self.updates.settings = !self.updates.settings;
                self.updates.repo = self.updates.config.repo.clone();
                self.updates.repo_error = None;
            }
            if self.updates.settings {
                self.paint_update_source(ui);
            }
        });
    }

    fn paint_update_source(&mut self, ui: &mut egui::Ui) {
        let mut chosen = None;
        let free = !self.demo && !self.updates.busy();
        let changed = self.updates.repo.trim() != self.updates.config.repo;
        let custom = self.updates.config.repo != update::DEFAULT_REPO;
        setting(ui, "Репозиторий GitHub", "Укажите в виде владелец/название или вставьте ссылку.", |ui| {
            let w = buttons_width(ui, &["Сохранить", "По умолчанию"]);
            let field_w = (ui.available_width() - w - GAP_S).max(160.0);
            row(ui, |ui| {
                let r = field(ui, "update-repo", &mut self.updates.repo, update::DEFAULT_REPO, field_w);
                if r.changed() {
                    self.updates.repo_error = None;
                }
                if button_ex(ui, "Сохранить", ButtonKind::Primary, 0.0, free && changed).clicked() || (free && changed && submitted(ui, &r)) {
                    chosen = Some(self.updates.repo.clone());
                }
                if button_ex(ui, "По умолчанию", ButtonKind::Ghost, 0.0, free && custom).clicked() {
                    chosen = Some(update::DEFAULT_REPO.to_string());
                }
            });
        });
        if let Some(e) = &self.updates.repo_error {
            label(ui, text_of(e), 13.0, ERR);
        }
        if let Some(text) = chosen {
            match update::parse_repo(&text) {
                None => self.updates.repo_error = Some(Failure::Repo),
                Some(repo) if repo == self.updates.config.repo => self.updates.repo = repo,
                Some(repo) if repo.eq_ignore_ascii_case(update::DEFAULT_REPO) => self.set_update_repo(update::DEFAULT_REPO.into()),
                Some(repo) => self.updates.ask = Some(Ask::Repo(repo)),
            }
        }
    }

    fn set_update_repo(&mut self, repo: String) {
        if self.updates.installable {
            update::discard(&self.root);
        }
        self.updates.repo = repo.clone();
        self.updates.config.repo = repo;
        self.updates.config.skipped.clear();
        self.updates.state = State::Idle;
        self.updates.notice = false;
        self.save_update_config();
        self.toast("Источник обновлений сохранён");
    }

    pub(super) fn paint_update_dialog(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let Some(ask) = self.updates.ask.clone() else { return };
        let root = self.root.display().to_string();
        let keep = "Чаты, память, модели и ваши настройки сохранятся.";
        let out = match &ask {
            Ask::Install => {
                let r = match &self.updates.state {
                    State::Available(r) | State::Failed { release: Some(r), .. } => r.clone(),
                    _ => {
                        self.updates.ask = None;
                        return;
                    }
                };
                let size = megabytes(r.asset.as_ref().map_or(0, |a| a.size));
                widgets::dialog(ui, rect, "upd-install", 540.0, &fmt("Обновить ELFIN до {0}?", &[&r.version]), &[("Скачать и обновить", ButtonKind::Primary), ("Отмена", ButtonKind::Ghost)], |ui| {
                    label(ui, "Пакет будет скачан и проверен по SHA-256. Файлы программы заменятся после перезапуска, о котором ELFIN спросит отдельно.", 15.0, BODY);
                    widgets::inset(ui, FIELD, CARD_BORDER, |ui| {
                        widgets::kv(ui, "Версия", &format!("{VERSION} → {}", r.version));
                        widgets::kv(ui, "Источник", &format!("github.com/{}", r.repo));
                        widgets::kv(ui, "Размер", &size);
                        widgets::kv(ui, "Папка", &root);
                    });
                    hint(ui, keep);
                    hint(ui, "Если в новой версии изменились компоненты, при следующем запуске они будут докачаны.");
                })
            }
            Ask::Restart => {
                let State::Ready(v) = self.updates.state.clone() else {
                    self.updates.ask = None;
                    return;
                };
                let busy = self.busy;
                widgets::dialog(ui, rect, "upd-restart", 540.0, "Перезапустить ELFIN сейчас?", &[("Перезапустить", ButtonKind::Primary), ("Позже", ButtonKind::Ghost)], |ui| {
                    label(ui, fmt("Окно закроется, сервисы остановятся, и ELFIN откроется снова уже в версии {0}.", &[&v]), 15.0, BODY);
                    hint(ui, keep);
                    if busy {
                        banner(ui, WARN, "", "Текущий ответ будет прерван.");
                    }
                })
            }
            Ask::Repo(repo) => widgets::dialog(ui, rect, "upd-repo", 540.0, "Сменить источник обновлений?", &[("Сменить", ButtonKind::Danger), ("Отмена", ButtonKind::Ghost)], |ui| {
                label(ui, fmt("Обновления будут браться из github.com/{0}. Владелец этого репозитория сможет предлагать программы для установки на ваш компьютер.", &[repo]), 15.0, BODY);
                banner(ui, WARN, "", "Указывайте только репозиторий, которому доверяете.");
            }),
        };
        if out.outside {
            self.updates.ask = None;
        }
        let Some(i) = out.action else { return };
        self.updates.ask = None;
        if i != 0 {
            return;
        }
        match ask {
            Ask::Install => self.download_update(ui.ctx()),
            Ask::Repo(repo) => self.set_update_repo(repo),
            Ask::Restart => {
                if let State::Ready(v) = self.updates.state.clone() {
                    match update::apply_after_exit(&self.root, &v) {
                        Ok(()) => {
                            self.stop_model_download();
                            self.startup.launcher.stop_and_exit(&self.root);
                        }
                        Err(e) => self.toast(text_of(&e)),
                    }
                }
            }
        }
    }
}
