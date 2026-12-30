//! Своя GGUF-модель в разделе «Сервис»: выбор файла, инструменты, контекст и память.

use std::sync::mpsc::{self, Receiver};

use super::*;
use crate::gguf::{self, Fit, Info, Memory, Problem};
use crate::i18n;
use crate::server;

pub(super) struct LocalModels {
    /// Модель, к которой относятся сведения ниже.
    key: String,
    info: Option<Result<Info, Problem>>,
    rx: Option<Receiver<(String, Result<Info, Problem>)>>,
    memory: Option<Memory>,
    memory_rx: Option<Receiver<Memory>>,
    own_ctx: u32,
    profile: (String, u32),
    scanned: Instant,
    pub(super) failure: String,
}

impl Default for LocalModels {
    fn default() -> Self {
        Self { key: String::new(), info: None, rx: None, memory: None, memory_rx: None, own_ctx: 0, profile: Default::default(), scanned: Instant::now(), failure: String::new() }
    }
}

pub(super) fn gb(mib: u64) -> String {
    i18n::fmt("{0} ГБ", &[&i18n::decimal(format!("{:.1}", mib as f64 / 1024.0))])
}

fn tokens(ctx: u32) -> String {
    i18n::fmt("{0} токенов", &[&ctx.to_string()])
}

fn fit_text(fit: &Fit) -> String {
    let head = i18n::fmt(
        "С контекстом {0} нужно около {1}, доступно около {2} видеопамяти и ОЗУ.",
        &[&fit.ctx.to_string(), &gb(fit.need_mib), &gb(fit.avail_mib)],
    );
    let tail = match fit.smaller {
        Some((ctx, true)) => i18n::fmt("С контекстом {0} модель поместится.", &[&ctx.to_string()]),
        Some(_) => i18n::tr("Даже с меньшим контекстом модель будет работать медленно или не запустится. Лучше выбрать модель поменьше."),
        None => i18n::tr("Модель будет работать медленно или не запустится. Лучше выбрать модель поменьше."),
    };
    format!("{head} {tail}")
}

impl JarvisApp {
    fn chosen_is_loaded(&self) -> bool {
        self.rel_from_loaded_model(&self.server_status.model_path).is_some_and(|r| r.eq_ignore_ascii_case(&self.model_choice))
    }

    /// Подгружает сведения о выбранной модели в фоне.
    pub(super) fn sync_local_model(&mut self) {
        if self.demo {
            return;
        }
        let state = &mut self.local_models;
        if let Some(rx) = &state.rx {
            if let Ok((key, info)) = rx.try_recv() {
                state.rx = None;
                if key == state.key {
                    state.info = Some(info);
                }
            }
        }
        if let Some(rx) = &state.memory_rx {
            if let Ok(mem) = rx.try_recv() {
                state.memory_rx = None;
                state.memory = Some(mem);
            }
        }
        if state.memory.is_none() && state.memory_rx.is_none() {
            state.memory = gguf::planned_memory(&self.root);
            if state.memory.is_none() {
                let (tx, rx) = mpsc::channel();
                state.memory_rx = Some(rx);
                let root = self.root.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(gguf::detect_memory(&root));
                });
            }
        }
        if state.profile.0 != self.server_choice {
            state.profile = (self.server_choice.clone(), gguf::profile_ctx(&self.root, &self.server_choice));
        }
        if state.key != self.model_choice {
            state.key = self.model_choice.clone();
            state.info = None;
            state.failure.clear();
            state.own_ctx = server::saved_context(&self.root, &state.key);
            state.rx = None;
            if !state.key.is_empty() {
                let (tx, rx) = mpsc::channel();
                state.rx = Some(rx);
                let (root, key) = (self.root.clone(), state.key.clone());
                std::thread::spawn(move || {
                    let path = root.join(&key);
                    let info = gguf::read(&path, gguf::in_catalog(&root, &path));
                    let _ = tx.send((key, info));
                });
            }
        }
    }

    fn local_info(&self) -> Option<&Info> {
        self.local_models.info.as_ref().and_then(|i| i.as_ref().ok())
    }

    fn local_memory(&self) -> Memory {
        self.local_models.memory.unwrap_or_default()
    }

    /// Контекст, с которым будет запущена выбранная модель.
    fn local_ctx(&self, info: &Info) -> u32 {
        if self.local_models.own_ctx > 0 { self.local_models.own_ctx } else { info.default_ctx(self.local_models.profile.1, self.local_memory()) }
    }

    pub(super) fn local_fit(&self) -> Option<Fit> {
        let info = self.local_info()?;
        Some(info.fit(self.local_ctx(info), self.local_memory()))
    }

    fn local_tools(&self, info: &Info) -> bool {
        match self.server_status.tools {
            Some(live) if self.chosen_is_loaded() => live,
            _ => info.tools,
        }
    }

    /// Запущенная локальная модель отвечает только текстом.
    pub(super) fn local_text_only(&self) -> bool {
        let s = &self.server_status;
        s.tools == Some(false) || (s.tools.is_some() && s.ctx > 0 && s.ctx < gguf::MIN_TOOL_CTX)
    }

    pub(super) fn set_local_ctx(&mut self, ctx: u32) {
        match server::save_context(&self.root, &self.model_choice, ctx) {
            Ok(()) => {
                self.local_models.own_ctx = ctx;
                self.local_models.failure.clear();
                self.model_choice_manual = true;
            }
            Err(err) => self.toast(err),
        }
    }

    fn add_local_model(&mut self, path: &Path) -> bool {
        match server::add_external_model(&self.root, path) {
            Ok(rel) => {
                self.model_choice = rel;
                self.model_choice_manual = true;
                self.refresh_chat_models();
                match save_selected_model(&self.root, &self.model_choice) {
                    Ok(()) => {
                        self.toast(if self.without_model() { "Модель выбрана. Её можно запускать." } else { "Модель выбрана. Перезапуск применит этот файл." });
                        return true;
                    }
                    Err(err) => self.toast(err),
                }
            }
            Err(err) => self.toast(err),
        }
        false
    }

    pub(super) fn pick_local_model(&mut self) -> bool {
        let dialog = rfd::FileDialog::new().set_title(i18n::tr("Выберите файл модели GGUF")).add_filter("GGUF", &["gguf"]);
        dialog.pick_file().is_some_and(|path| self.add_local_model(&path))
    }

    fn forget_local_model(&mut self) {
        let gone = self.model_choice.clone();
        let next = self
            .rel_from_loaded_model(&self.server_status.model_path)
            .filter(|r| !r.eq_ignore_ascii_case(&gone))
            .or_else(|| self.chat_models.iter().find(|m| !m.rel.eq_ignore_ascii_case(&gone)).map(|m| m.rel.clone()));
        let Some(next) = next else { return };
        if let Err(err) = save_selected_model(&self.root, &next).and_then(|_| server::forget_external_model(&self.root, &gone)) {
            self.toast(err);
            return;
        }
        self.model_choice = next;
        self.refresh_chat_models();
        self.toast("Модель убрана из списка. Файл остался на диске.");
    }

    /// Кнопки под списком моделей.
    pub(super) fn paint_local_pick(&mut self, ui: &mut egui::Ui) {
        if self.demo {
            return;
        }
        // Файл, положенный в папку models, появляется в списке сам.
        if self.local_models.scanned.elapsed().as_secs() >= 4 {
            self.local_models.scanned = Instant::now();
            self.refresh_chat_models();
        }
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(4));
        let dropped = ui.ctx().input(|i| i.raw.dropped_files.iter().find_map(|f| f.path.clone()));
        if let Some(path) = dropped {
            self.add_local_model(&path);
        }
        let external = self.chat_models.iter().any(|m| m.external && m.rel.eq_ignore_ascii_case(&self.model_choice));
        wrap_row(ui, |ui| {
            if ghost_button(ui, "Выбрать GGUF на диске…").clicked() {
                self.pick_local_model();
            }
            if ghost_button(ui, "Обновить список").clicked() {
                self.local_models.key.clear();
                self.refresh_chat_models();
            }
            if external && self.chat_models.len() > 1 && !self.chosen_is_loaded() && ghost_button(ui, "Убрать из списка").clicked() {
                self.forget_local_model();
            }
        });
        if external {
            let path = i18n::fmt("Файл используется на месте: {0}", &[&self.model_choice]);
            i18n::raw(|| hint(ui, path));
        } else {
            hint(ui, "Подойдёт любая языковая модель GGUF. Файл можно выбрать на диске, перетащить сюда или положить в папку models.");
        }
    }

    /// Возможности модели, контекст и предупреждения.
    pub(super) fn paint_local_details(&mut self, ui: &mut egui::Ui) {
        self.sync_local_model();
        if self.local_models.rx.is_some() || self.local_models.memory_rx.is_some() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
        }
        let info = match &self.local_models.info {
            Some(Ok(info)) => info.clone(),
            Some(Err(problem)) => {
                banner(ui, ERR, "", server::problem_text(*problem));
                return;
            }
            None => return,
        };
        let memory = self.local_memory();
        let ctx = self.local_ctx(&info);
        let fit = info.fit(ctx, memory);
        let tools = self.local_tools(&info);
        let own = self.local_models.own_ctx;

        meta_row(ui, |ui| {
            if tools && ctx >= gguf::MIN_TOOL_CTX {
                pill(ui, "Инструменты поддерживаются", OK);
            } else {
                pill(ui, "Только чат", WARN);
            }
            if info.catalog {
                pill(ui, "Из каталога", ACCENT_SOFT);
            } else {
                pill(ui, "Своя модель", ACCENT_SOFT);
            }
            i18n::raw(|| hint(ui, info.arch.clone()));
            if fit.ok() {
                hint(ui, i18n::fmt("Нужно около {0} памяти", &[&gb(fit.need_mib)]));
            }
        });
        if !tools {
            banner(ui, WARN, "Модель не поддерживает вызов инструментов", "Доступен только чат: работать с файлами, программами и интернетом через эту модель нельзя.");
        } else if ctx < gguf::MIN_TOOL_CTX {
            banner(ui, WARN, "Контекст слишком мал для инструментов", "С таким контекстом доступен только чат. Для инструментов выберите 6144 токена или больше.");
        }

        let auto = i18n::fmt("По профилю ({0})", &[&info.default_ctx(self.local_models.profile.1, memory).to_string()]);
        let mut next = own;
        let mut options = info.contexts();
        if own > 0 && !options.contains(&own) {
            options.push(own);
            options.sort_unstable();
        }
        setting(ui, "Контекст", "Сколько текста модель держит в памяти. Меньший контекст экономит память.", |ui| {
            combo(ui, "local-ctx", &if own == 0 { auto.clone() } else { tokens(own) }, |ui| {
                combo_item(ui, &mut next, 0, &auto);
                for c in options {
                    combo_item(ui, &mut next, c, &tokens(c));
                }
            });
        });
        if next != own {
            self.set_local_ctx(next);
        } else if own > 0 && self.chosen_is_loaded() && self.server_status.ctx > 0 && self.server_status.ctx != own {
            banner(ui, WARN, "", &i18n::fmt("Сейчас модель работает с контекстом {0}. Перезапуск применит выбранный.", &[&self.server_status.ctx.to_string()]));
        }

        let mut apply = None;
        if !fit.ok() {
            let action = fit.smaller.map(|(c, _)| i18n::fmt("Уменьшить до {0}", &[&c.to_string()]));
            if widgets::banner_with(ui, WARN, "Модели может не хватить памяти", &fit_text(&fit), action.as_deref()) {
                apply = fit.smaller.map(|(c, _)| c);
            }
        }
        if !self.local_models.failure.is_empty() {
            let lower = if fit.ok() { gguf::CONTEXTS.iter().rev().copied().find(|c| *c <= ctx / 2).or(gguf::CONTEXTS.iter().copied().find(|c| *c < ctx)) } else { None };
            let action = lower.map(|c| i18n::fmt("Уменьшить до {0}", &[&c.to_string()]));
            let text = i18n::tr(&self.local_models.failure);
            if widgets::banner_with(ui, ERR, "Модель не запустилась", &text, action.as_deref()) {
                apply = lower;
            }
        }
        if let Some(c) = apply {
            self.set_local_ctx(c);
            self.toast(i18n::fmt("Выбран контекст {0}. Перезапуск применит его.", &[&c.to_string()]));
        }
    }

    /// Предупреждения в окне подтверждения перезапуска.
    pub(super) fn local_restart_notes(&self) -> Vec<(Color32, String, String)> {
        let mut out = Vec::new();
        let Some(info) = self.local_info() else { return out };
        if !self.local_tools(info) {
            out.push((WARN, "Модель не поддерживает вызов инструментов".into(), "Доступен только чат: работать с файлами, программами и интернетом через эту модель нельзя.".into()));
        }
        if let Some(fit) = self.local_fit().filter(|f| !f.ok()) {
            out.push((WARN, "Модели может не хватить памяти".into(), fit_text(&fit)));
        }
        out
    }
}
