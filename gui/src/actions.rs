//! Рабочие шаги агента в ленте чата: подписи, смена стадий и отрисовка.

use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{Color32, CursorIcon, FontId, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2};

use crate::draw::paint_icon;
use crate::theme::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StepState {
    Running,
    Done,
    Failed,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ActionStep {
    name: String,
    #[serde(default)]
    target: String,
    /// Окно и что в нём изменилось.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    note: String,
    /// Файлы, найденные поиском.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    files: Vec<String>,
    pub state: StepState,
    /// Шаг закрыт без итоговой стадии от ядра: поздний итог ещё может его уточнить.
    #[serde(skip)]
    unsettled: bool,
    /// Ответ по этому шагу уже получен, группу можно сворачивать.
    #[serde(default)]
    settled: bool,
    /// Хранится в первом шаге группы.
    #[serde(skip)]
    expanded: bool,
}

struct Spec {
    name: &'static str,
    icon: &'static str,
    /// «Читаю», «Прочитал», «прочитать».
    verb: [&'static str; 3],
    /// Объект по умолчанию: «файл».
    object: &'static str,
    /// Шаблон с конкретным объектом, `{}` заменяется значением.
    with: &'static str,
}

const fn spec(name: &'static str, icon: &'static str, verb: [&'static str; 3], object: &'static str, with: &'static str) -> Spec {
    Spec { name, icon, verb, object, with }
}

const LOOK: [&str; 3] = ["Смотрю", "Посмотрел", "посмотреть"];
const READ: [&str; 3] = ["Читаю", "Прочитал", "прочитать"];
const FIND: [&str; 3] = ["Ищу", "Искал", "найти"];
const RUN: [&str; 3] = ["Запускаю", "Запустил", "запустить"];
const OPEN: [&str; 3] = ["Открываю", "Открыл", "открыть"];
const CREATE: [&str; 3] = ["Создаю", "Создал", "создать"];
const SWITCH: [&str; 3] = ["Переключаю", "Переключил", "переключить"];
const CHANGE: [&str; 3] = ["Меняю", "Изменил", "изменить"];
const OFF: [&str; 3] = ["Выключаю", "Выключил", "выключить"];
const ON: [&str; 3] = ["Включаю", "Включил", "включить"];
const CHECK: [&str; 3] = ["Проверяю", "Проверил", "проверить"];
const SAVE: [&str; 3] = ["Сохраняю", "Сохранил", "сохранить"];
const STOP: [&str; 3] = ["Останавливаю", "Остановил", "остановить"];
const EXEC: [&str; 3] = ["Выполняю", "Выполнил", "выполнить"];

/// Инструменты модели (`agent_tools.py`).
const TOOLS: &[Spec] = &[
    spec("fs_list", "folder", LOOK, "содержимое папки", "папку {}"),
    spec("fs_read", "file", READ, "файл", "{}"),
    spec("fs_write", "file", ["Записываю", "Записал", "записать"], "файл", "{}"),
    spec("fs_mkdir", "folder", CREATE, "папку", "папку {}"),
    spec("fs_copy", "file", ["Копирую", "Скопировал", "скопировать"], "файл или папку", "{}"),
    spec("fs_move", "file", ["Перемещаю", "Переместил", "переместить"], "файл или папку", "{}"),
    spec("fs_delete", "file", ["Удаляю", "Удалил", "удалить"], "файл или папку", "{}"),
    spec("fs_search", "search", FIND, "файлы", "файлы “{}”"),
    spec("app_list", "grid", FIND, "приложения", "приложение “{}”"),
    spec("app_launch", "play", RUN, "приложение", "{}"),
    spec("open_path", "folder", OPEN, "файл или папку", "{}"),
    spec("window_list", "layers", LOOK, "открытые окна", ""),
    spec("window_focus", "layers", SWITCH, "окно", "окно на “{}”"),
    spec("app_close", "layers", ["Закрываю", "Закрыл", "закрыть"], "окно", "{}"),
    spec("ui_steps", "tasks", EXEC, "действия в окне", ""),
    spec("ui_inspect", "vision", LOOK, "окно", ""),
    spec("ui_click", "vision", ["Нажимаю", "Нажал", "нажать"], "в окне", "“{}”"),
    spec("ui_type", "file", ["Ввожу", "Ввёл", "ввести"], "текст", ""),
    spec("ui_draw", "vision", ["Рисую", "Нарисовал", "нарисовать"], "в окне", "“{}”"),
    spec("web_search", "globe", FIND, "в интернете", "в интернете “{}”"),
    spec("browser", "globe", ["Работаю", "Поработал", "поработать"], "с сайтом", "с сайтом {}"),
    spec("web_fetch", "globe", READ, "веб-страницу", "страницу {}"),
    spec("download_file", "file", ["Скачиваю", "Скачал", "скачать"], "файл", "{}"),
    spec("run_code", "chart", ["Считаю", "Посчитал", "посчитать"], "кодом", "по {}"),
    spec("reminder", "calendar", ["Работаю", "Поработал", "поработать"], "с напоминаниями", "с напоминанием “{}”"),
    spec("run_file", "play", RUN, "файл", "{}"),
];

/// Прямые команды (`commands.py`).
const COMMANDS: &[Spec] = &[
    spec("open_app", "play", RUN, "приложение", "{}"),
    spec("set_volume", "volume", CHANGE, "громкость", "громкость на {}"),
    spec("mute", "volume", OFF, "звук", ""),
    spec("unmute", "volume", ON, "звук", ""),
    spec("media_pause", "play", ["Ставлю", "Поставил", "поставить"], "воспроизведение на паузу", ""),
    spec("media_play", "play", ["Продолжаю", "Продолжил", "продолжить"], "воспроизведение", ""),
    spec("volume_down", "volume", CHANGE, "громкость", ""),
    spec("volume_up", "volume", CHANGE, "громкость", ""),
    spec("media_prev", "play", ON, "предыдущий трек", ""),
    spec("media_next", "play", ON, "следующий трек", ""),
    spec("get_time", "calendar", CHECK, "время", ""),
    spec("get_load", "chart", CHECK, "загрузку компьютера", ""),
    spec("forget_dialog", "chat", ["Очищаю", "Очистил", "очистить"], "диалог", ""),
    spec("remember", "memory", SAVE, "в память", ""),
    spec("recall", "memory", FIND, "в памяти", ""),
    spec("remember_result", "memory", SAVE, "результат поиска", ""),
    spec("stop_all", "stop", STOP, "работу", ""),
    spec("mic_off", "mic_off", OFF, "микрофон", ""),
    spec("mic_on", "mic", ON, "микрофон", ""),
    spec("look_screen", "vision", LOOK, "на экран", ""),
    spec("watch_window", "vision", ["Начинаю", "Начал", "начать"], "наблюдение за окном", ""),
    spec("stop_watch", "vision", STOP, "наблюдение", ""),
    spec("find_click", "vision", ["Ищу", "Нашёл", "найти"], "элемент на экране", "кнопку “{}”"),
    spec("minimize", "layers", ["Сворачиваю", "Свернул", "свернуть"], "окно", ""),
    spec("switch_window", "layers", SWITCH, "окно", "окно на “{}”"),
    spec("snap_window", "expand", CHANGE, "расположение окна", ""),
    spec("dictate", "file", ["Ввожу", "Ввёл", "ввести"], "текст", ""),
    spec("search_files", "search", FIND, "файлы", "файлы “{}”"),
    spec("list_local_files", "folder", LOOK, "локальные файлы", "локальные файлы “{}”"),
    spec("read_document", "file", READ, "документ", "{}"),
    spec("write_draft", "file", SAVE, "черновик", ""),
    spec("open_url", "globe", OPEN, "ссылку", ""),
    spec("github_search", "search", FIND, "на GitHub", "на GitHub “{}”"),
    spec("learn_rule", "learn", SAVE, "правило", ""),
    spec("develop_skill", "cube", CREATE, "навык", ""),
    spec("list_skills", "cube", LOOK, "навыки", ""),
    spec("run_skill", "cube", EXEC, "навык", "навык “{}”"),
    spec("save_macro", "tasks", SAVE, "команду", ""),
    spec("macro", "tasks", EXEC, "команду", "команду “{}”"),
    spec("timer_set", "calendar", ["Ставлю", "Поставил", "поставить"], "таймер", ""),
    spec("reminder_set", "calendar", CREATE, "напоминание", "напоминание “{}”"),
    spec("timer_list", "calendar", LOOK, "таймеры и напоминания", ""),
    spec("timer_cancel", "calendar", ["Отменяю", "Отменил", "отменить"], "напоминание", ""),
    spec("close_app", "layers", ["Закрываю", "Закрыл", "закрыть"], "окно", "{}"),
    spec("save_way", "learn", SAVE, "способ выполнения", ""),
    spec("list_ways", "learn", LOOK, "сохранённые способы", ""),
    spec("forget_way", "learn", ["Забываю", "Забыл", "забыть"], "способ выполнения", ""),
    spec("dangerous_stub", "warning", ["Проверяю", "Проверил", "выполнить"], "опасное действие", ""),
];

fn find_spec(name: &str) -> Option<&'static Spec> {
    TOOLS.iter().chain(COMMANDS).find(|s| s.name == name)
}

fn is_command(name: &str) -> bool {
    COMMANDS.iter().any(|s| s.name == name)
}

fn known_stage(stage: &str) -> Option<StepState> {
    match stage.trim().to_lowercase().replace('ё', "е").as_str() {
        "исполнение" | "выполнение" | "running" | "start" | "started" => Some(StepState::Running),
        "готово" | "выполнено" | "завершено" | "успех" | "done" | "ok" | "success" | "completed" | "finished" => Some(StepState::Done),
        "ошибка" | "сбой" | "error" | "failed" | "failure" => Some(StepState::Failed),
        "отменено" | "отмена" | "остановлено" | "прервано" | "cancelled" | "canceled" | "stopped" => Some(StepState::Cancelled),
        _ => None,
    }
}

/// Аккуратная форма неизвестного имени: `sync_calendar` → «sync calendar».
fn tidy(raw: &str) -> String {
    let words = raw
        .split(|c: char| matches!(c, '_' | '-' | '.' | ':' | '/' | '\\') || c.is_whitespace())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    clip(&words, 40)
}

fn clip(text: &str, max: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() > max {
        format!("{}…", text.chars().take(max - 1).collect::<String>().trim_end())
    } else {
        text
    }
}

/// Запасной путь для ядра, которое не присылает итог прямой команды.
fn outcome_from_reply(name: &str, reply: &str) -> StepState {
    let r = reply.trim().to_lowercase().replace('ё', "е");
    let starts = |list: &[&str]| list.iter().any(|p| r.starts_with(p));
    if starts(&["черновик не сохранен", "диктовка отменена", "фокус окна изменился", "урок не сохранен", "команда не сохранена", "операция отменена", "команда остановлена"]) {
        return StepState::Cancelled;
    }
    let ok = match name {
        "open_app" | "set_volume" | "volume_down" | "volume_up" => r.starts_with("готово"),
        "mute" | "unmute" => r.starts_with("звук "),
        "switch_window" => r.ends_with("активно"),
        "minimize" => r.starts_with("окно свернуто"),
        "snap_window" => r.starts_with("окно поставлено"),
        "remember" | "remember_result" => r.starts_with("запомнил"),
        "search_files" => r.starts_with("найден"),
        "github_search" | "list_local_files" => r.starts_with("найдено"),
        "read_document" => r.starts_with("прочитан "),
        "write_draft" => r.starts_with("черновик сохранен"),
        "dictate" => starts(&["текст введен", "dry-run ввод"]),
        "find_click" => starts(&["клик выполнен", "цель подсвечена"]),
        "save_macro" => r.ends_with("сохранена."),
        "web_search" => !starts(&["свежая информация не проверена", "источники не получены", "поиск не выполнен"]),
        "look_screen" => !r.starts_with("модель зрения недоступна"),
        "open_url" | "dangerous_stub" | "recall" => false,
        _ => !r.starts_with("команда распознана, но еще не подключена"),
    };
    if ok {
        StepState::Done
    } else {
        StepState::Failed
    }
}

impl ActionStep {
    pub fn is_running(&self) -> bool {
        self.state == StepState::Running
    }

    pub fn toggle(&mut self) {
        self.expanded = !self.expanded;
    }

    /// Подпись из трёх частей: текст до объекта, сам объект и хвост.
    fn parts(&self) -> (String, String, String) {
        let (verb, object, with) = match find_spec(&self.name) {
            Some(s) => (s.verb, s.object.to_string(), s.with),
            None => {
                let name = tidy(&self.name);
                let object = if name.is_empty() { "действие".to_string() } else { format!("действие «{name}»") };
                (EXEC, object, "действие “{}”")
            }
        };
        if crate::i18n::localized() {
            use crate::i18n::{fmt, tr};
            let lead = match self.state {
                StepState::Running => format!("{} ", tr(verb[0])),
                StepState::Done => format!("{} ", tr(verb[1])),
                StepState::Failed => fmt("Не удалось {0} ", &[&tr(verb[2])]),
                StepState::Cancelled => fmt("Отменено: {0} ", &[&tr(verb[2])]),
            };
            let with = fmt(&with.replace("{}", "{0}"), &["\u{1}"]);
            return match with.split_once('\u{1}') {
                Some((before, after)) if !self.target.is_empty() => (format!("{lead}{before}"), self.target.clone(), after.to_string()),
                _ => (format!("{lead}{}", tr(&object)), String::new(), String::new()),
            };
        }
        let lead = match self.state {
            StepState::Running => format!("{} ", verb[0]),
            StepState::Done => format!("{} ", verb[1]),
            StepState::Failed => format!("Не удалось {} ", verb[2]),
            StepState::Cancelled => format!("Отменено: {} ", verb[2]),
        };
        match with.split_once("{}") {
            Some((before, after)) if !self.target.is_empty() => (format!("{lead}{before}"), self.target.clone(), after.to_string()),
            _ => (format!("{lead}{object}"), String::new(), String::new()),
        }
    }

    pub fn label(&self) -> String {
        let (a, b, c) = self.parts();
        if self.note.is_empty() {
            a + &b + &c
        } else {
            format!("{a}{b}{c} — {}", crate::i18n::tr(&self.note))
        }
    }

    pub fn set_note(&mut self, note: &str) {
        let note = clip(note, 160);
        if !note.is_empty() {
            self.note = note;
        }
    }

    pub fn files(&self) -> &[String] {
        &self.files
    }

    fn close(&mut self, state: StepState) {
        self.state = state;
        self.unsettled = true;
    }

    /// Ядро прислало ответ.
    pub fn on_reply(&mut self, reply: &str) {
        self.settled = true;
        if !self.is_running() {
            return;
        }
        if self.name == "macro" {
            // Макрос отвечает после каждого шага и заканчивается позже.
            if reply.trim() == "Команда остановлена." {
                self.close(StepState::Cancelled);
            }
            return;
        }
        self.close(outcome_from_reply(&self.name, reply));
    }

    /// Ядро освободилось.
    pub fn on_idle(&mut self) {
        self.settled = true;
        if !self.is_running() {
            return;
        }
        self.close(if self.name == "macro" {
            StepState::Done
        } else if is_command(&self.name) {
            StepState::Failed
        } else {
            StepState::Cancelled
        });
    }

    pub fn interrupt(&mut self) {
        self.settled = true;
        if self.is_running() {
            self.close(StepState::Cancelled);
        }
    }
}

/// Применяет стадию к открытому шагу того же действия.
/// `Ok` — подпись обновлённого шага, `Err` — новый шаг, если обновлять нечего.
pub fn apply<'a>(steps: impl DoubleEndedIterator<Item = &'a mut ActionStep>, name: &str, stage: &str, target: &str) -> Result<String, ActionStep> {
    let name = name.trim();
    let mut target = clip(target, 60);
    let known = known_stage(stage);
    if name == "macro" && known.is_none() && target.is_empty() {
        // Прежний формат: название макроса приходило в поле стадии.
        target = clip(stage, 60);
    }
    // Промежуточные стадии означают, что работа идёт.
    let state = known.unwrap_or(StepState::Running);
    let open = steps.rev().find(|s| s.name == name && (s.is_running() || (s.unsettled && state != StepState::Running)));
    if let Some(step) = open {
        step.state = state;
        step.unsettled = false;
        if !target.is_empty() {
            step.target = target;
        }
        return Ok(step.label());
    }
    Err(ActionStep { name: name.to_string(), target, note: String::new(), files: Vec::new(), state, unsettled: false, settled: false, expanded: false })
}

/// Как `apply`, но дописывает пояснение в тот же шаг.
pub fn apply_noted<'a>(steps: impl DoubleEndedIterator<Item = &'a mut ActionStep>, name: &str, stage: &str, target: &str, note: &str) -> Result<String, ActionStep> {
    if note.trim().is_empty() {
        return apply(steps, name, stage, target);
    }
    let mut steps: Vec<&'a mut ActionStep> = steps.collect();
    let running = known_stage(stage).unwrap_or(StepState::Running) == StepState::Running;
    let open = steps.iter().rposition(|s| s.name == name.trim() && (s.is_running() || (s.unsettled && !running)));
    match apply(steps.iter_mut().map(|s| &mut **s), name, stage, target) {
        Ok(label) => Ok(match open {
            Some(i) => {
                steps[i].set_note(note);
                steps[i].label()
            }
            None => label,
        }),
        Err(mut step) => {
            step.set_note(note);
            Err(step)
        }
    }
}

/// Как `apply_noted`, но сохраняет в шаге найденные файлы.
pub fn apply_found<'a>(steps: impl DoubleEndedIterator<Item = &'a mut ActionStep>, name: &str, stage: &str, target: &str, note: &str, files: &[String]) -> Result<String, ActionStep> {
    if files.is_empty() {
        return apply_noted(steps, name, stage, target, note);
    }
    let mut steps: Vec<&'a mut ActionStep> = steps.collect();
    let running = known_stage(stage).unwrap_or(StepState::Running) == StepState::Running;
    let open = steps.iter().rposition(|s| s.name == name.trim() && (s.is_running() || (s.unsettled && !running)));
    match apply_noted(steps.iter_mut().map(|s| &mut **s), name, stage, target, note) {
        Ok(label) => {
            if let Some(i) = open {
                steps[i].files = files.to_vec();
            }
            Ok(label)
        }
        Err(mut step) => {
            step.files = files.to_vec();
            Err(step)
        }
    }
}

fn collapsible(steps: &[ActionStep]) -> bool {
    // Шаги в окне остаются на виду: в них записано, что изменилось.
    // Вызов навыка тоже остаётся на виду.
    steps.len() > 1 && steps.iter().all(|s| s.settled && !s.is_running() && s.note.is_empty() && s.name != "run_skill")
}

fn plural<'a>(n: usize, one: &'a str, few: &'a str, many: &'a str) -> String {
    if crate::i18n::localized() {
        return crate::i18n::fmt(&format!("{{0}} {many}"), &[&n.to_string()]);
    }
    let word = match (n % 10, n % 100) {
        (_, 11..=14) => many,
        (1, _) => one,
        (2..=4, _) => few,
        _ => many,
    };
    format!("{n} {word}")
}

struct Summary {
    main: String,
    errors: String,
    rest: String,
}

fn summary(steps: &[ActionStep]) -> Summary {
    let count = |state| steps.iter().filter(|s| s.state == state).count();
    let (failed, cancelled) = (count(StepState::Failed), count(StepState::Cancelled));
    let total = plural(steps.len(), "действие", "действия", "действий");
    let main = if failed + cancelled == 0 { crate::i18n::fmt("Выполнил {0}", &[&total]) } else { total };
    let errors = if failed > 0 { format!(" · {}", plural(failed, "ошибка", "ошибки", "ошибок")) } else { String::new() };
    let mut rest = String::new();
    if cancelled > 0 {
        rest.push_str(&crate::i18n::fmt(" · отменено: {0}", &[&cancelled.to_string()]));
    }
    let mut seen: Vec<&str> = Vec::new();
    for s in steps {
        if !s.target.is_empty() && !seen.contains(&s.target.as_str()) {
            seen.push(&s.target);
        }
    }
    if !seen.is_empty() {
        rest.push_str(" — ");
        rest.push_str(&seen.iter().take(3).copied().collect::<Vec<_>>().join(", "));
        if seen.len() > 3 {
            rest.push('…');
        }
    }
    Summary { main, errors, rest }
}

const ROW_H: f32 = 26.0;
const ICON_X: f32 = 14.0;
const TEXT_X: f32 = 32.0;

fn paint_line(ui: &Ui, pos: Pos2, parts: &[(&str, Color32)], width: f32) -> Rect {
    let mut job = LayoutJob::default();
    for (text, color) in parts {
        if !text.is_empty() {
            job.append(text, 0.0, TextFormat::simple(FontId::proportional(14.0), *color));
        }
    }
    job.wrap = TextWrapping { max_width: width.max(8.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let galley = ui.painter().layout_job(job);
    let rect = Rect::from_min_size(Pos2::new(pos.x, pos.y - galley.size().y * 0.5), galley.size());
    ui.painter().galley(rect.min, galley, DIM);
    rect
}

/// Группа подряд идущих шагов. Возвращает `true`, если по сводке кликнули.
pub fn paint_steps(ui: &mut Ui, id: usize, steps: &[ActionStep], width: f32, time: f32) -> bool {
    let folded = collapsible(steps);
    let open = !folded || steps[0].expanded;
    let rows = folded as usize + if open { steps.len() } else { 0 };
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, ROW_H * rows as f32), Sense::hover());
    let mut y = rect.top() + ROW_H * 0.5;
    let mut clicked = false;

    if folded {
        let sum = summary(steps);
        let hit_id = ui.id().with(("steps", id));
        let hovered = ui.ctx().read_response(hit_id).is_some_and(|r| r.hovered());
        let tone = if hovered { TEXT } else { MUTED };
        let c = Pos2::new(rect.left() + ICON_X, y);
        let icon = Rect::from_center_size(c, Vec2::splat(15.0));
        let error_tone = mix(DIM, ERR, 0.8);
        if sum.errors.is_empty() {
            paint_icon(ui.painter(), icon, "tasks", tone);
        } else {
            paint_icon(ui.painter(), icon, "error", ERR);
        }
        let preview = if open { sum.rest.split(" — ").next().unwrap_or("") } else { sum.rest.as_str() };
        let line = paint_line(
            ui,
            Pos2::new(rect.left() + TEXT_X, y),
            &[(&sum.main, tone), (&sum.errors, error_tone), (preview, mix(BG_CHAT, DIM, 0.85))],
            width - TEXT_X - 22.0,
        );
        let k = Pos2::new(line.right() + 12.0, y);
        let chevron = if open {
            vec![k + Vec2::new(-4.0, -2.0), k + Vec2::new(0.0, 2.0), k + Vec2::new(4.0, -2.0)]
        } else {
            vec![k + Vec2::new(-2.0, -4.0), k + Vec2::new(2.0, 0.0), k + Vec2::new(-2.0, 4.0)]
        };
        ui.painter().add(Shape::line(chevron, Stroke::new(1.4_f32, tone)));
        let hit = Rect::from_min_max(Pos2::new(rect.left(), y - ROW_H * 0.5), Pos2::new(k.x + 10.0, y + ROW_H * 0.5));
        let response = ui.interact(hit, hit_id, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        clicked = response.clicked();
        y += ROW_H;
    }
    if !open {
        return clicked;
    }

    let left = if folded { rect.left() + 16.0 } else { rect.left() };
    if folded {
        ui.painter().vline(rect.left() + ICON_X, (y - 9.0)..=(rect.bottom() - 5.0), Stroke::new(1.0_f32, CARD_BORDER));
    }
    for step in steps {
        let c = Pos2::new(left + ICON_X, y);
        let icon = Rect::from_center_size(c, Vec2::splat(15.0));
        let painter = ui.painter();
        let (color, strong) = match step.state {
            StepState::Running => {
                paint_spinner(painter, c, time);
                let pulse = (time * 3.2).sin() * 0.5 + 0.5;
                (mix(MUTED, TEXT, pulse), TEXT)
            }
            StepState::Done => {
                let glyph = find_spec(&step.name).map(|s| s.icon).unwrap_or("check");
                paint_icon(painter, icon, glyph, DIM);
                (DIM, BODY)
            }
            StepState::Failed => {
                paint_icon(painter, icon, "error", mix(BG_CHAT, ERR, 0.85));
                (mix(DIM, ERR, 0.6), mix(BODY, ERR, 0.5))
            }
            StepState::Cancelled => {
                let stroke = Stroke::new(1.3_f32, DIM);
                painter.circle_stroke(c, 6.0, stroke);
                painter.line_segment([c + Vec2::new(-4.2, 4.2), c + Vec2::new(4.2, -4.2)], stroke);
                (DIM, MUTED)
            }
        };
        let (lead, target, mut tail) = step.parts();
        let mut note = if step.note.is_empty() { String::new() } else { format!(" — {}", crate::i18n::tr(&step.note)) };
        if step.is_running() {
            if note.is_empty() { tail.push('…') } else { note.push('…') }
        }
        let line = paint_line(ui, Pos2::new(left + TEXT_X, y), &[(&lead, color), (&target, strong), (&tail, color), (&note, color)], rect.right() - left - TEXT_X);
        if !note.is_empty() {
            ui.interact(line, ui.id().with(("note", id, y as i32)), Sense::hover()).on_hover_text(step.label());
        }
        y += ROW_H;
    }
    clicked
}

fn paint_spinner(painter: &egui::Painter, c: Pos2, time: f32) {
    let r = 6.0;
    painter.circle_stroke(c, r, Stroke::new(1.6_f32, mix(BG_CHAT, ACCENT, 0.2)));
    let start = time * 6.0;
    let points: Vec<Pos2> = (0..=16)
        .map(|i| {
            let a = start + i as f32 / 16.0 * std::f32::consts::PI * 1.2;
            c + Vec2::new(a.cos(), a.sin()) * r
        })
        .collect();
    painter.add(Shape::line(points, Stroke::new(1.6_f32, ACCENT)));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed_t(steps: &mut Vec<ActionStep>, name: &str, stage: &str, target: &str) {
        if let Err(step) = apply(steps.iter_mut(), name, stage, target) {
            steps.push(step);
        }
    }

    fn feed(steps: &mut Vec<ActionStep>, name: &str, stage: &str) {
        feed_t(steps, name, stage, "");
    }

    fn label(name: &str, stage: &str, target: &str) -> String {
        let mut steps = Vec::new();
        feed_t(&mut steps, name, "исполнение", target);
        feed_t(&mut steps, name, stage, target);
        assert_eq!(steps.len(), 1);
        steps[0].label()
    }

    #[test]
    fn stages_update_one_row() {
        let mut steps = Vec::new();
        feed(&mut steps, "app_launch", "исполнение");
        assert_eq!(steps[0].label(), "Запускаю приложение");
        feed(&mut steps, "app_launch", "готово");
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].label(), "Запустил приложение");
        feed(&mut steps, "app_launch", "исполнение");
        feed(&mut steps, "app_launch", "ошибка");
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[1].label(), "Не удалось запустить приложение");
    }

    #[test]
    fn target_in_label() {
        assert_eq!(label("fs_read", "готово", "draft.txt"), "Прочитал draft.txt");
        assert_eq!(label("app_launch", "готово", "Paint"), "Запустил Paint");
        assert_eq!(label("web_search", "готово", "Алан Тьюринг"), "Искал в интернете “Алан Тьюринг”");
        assert_eq!(label("fs_read", "готово", ""), "Прочитал файл");
        assert_eq!(label("fs_delete", "отменено", "draft.txt"), "Отменено: удалить draft.txt");
        assert_eq!(label("macro", "готово", "Утро"), "Выполнил команду “Утро”");
        let mut steps = Vec::new();
        feed_t(&mut steps, "app_launch", "исполнение", "paint");
        feed_t(&mut steps, "app_launch", "готово", "Paint");
        assert_eq!(steps[0].label(), "Запустил Paint");
    }

    #[test]
    fn group_folds_after_reply() {
        let mut steps = Vec::new();
        feed_t(&mut steps, "fs_read", "готово", "a.txt");
        steps[0].on_reply("ok");
        assert!(!collapsible(&steps));
        feed_t(&mut steps, "fs_read", "готово", "b.txt");
        assert!(!collapsible(&steps));
        steps.iter_mut().for_each(|s| s.on_reply("ok"));
        assert!(collapsible(&steps));
        assert_eq!(summary(&steps).main, "Выполнил 2 действия");
        feed(&mut steps, "fs_write", "ошибка");
        feed(&mut steps, "fs_delete", "отменено");
        let sum = summary(&steps);
        assert_eq!(sum.main, "4 действия");
        assert_eq!(sum.errors, " · 1 ошибка");
        assert!(sum.rest.contains("отменено: 1"));
    }

    #[test]
    fn all_core_actions_have_labels() {
        let tools = include_str!("../../src/jarvis_local/agent_tools.py");
        let commands = include_str!("../../src/jarvis_local/commands.py");
        let mut names: Vec<&str> = tools
            .lines()
            .filter_map(|l| l.trim().strip_prefix("\"name\": \""))
            .filter_map(|l| l.split('"').next())
            .collect();
        let allowed = commands.split("ALLOWED_ACTIONS = {").nth(1).unwrap().split('}').next().unwrap();
        names.extend(allowed.split('"').skip(1).step_by(2));
        names.push("dangerous_stub");
        assert!(names.len() > 40);
        for name in names {
            let s = find_spec(name).unwrap_or_else(|| panic!("нет подписи для {name}"));
            assert!(s.with.is_empty() || s.with.contains("{}"), "{name}");
            for word in ["Думаю", "Готовлю", "Распозна", "Отвечаю", "Ошибка"] {
                assert!(!s.verb.iter().any(|v| v.contains(word)), "{name}");
            }
        }
    }

    #[test]
    fn skill_wraps_its_steps() {
        let mut steps = Vec::new();
        feed_t(&mut steps, "run_skill", "исполнение", "Утро");
        feed(&mut steps, "get_time", "исполнение");
        feed(&mut steps, "get_time", "готово");
        feed_t(&mut steps, "run_skill", "готово", "Утро");
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0].label(), "Выполнил навык “Утро”");
        steps.iter_mut().for_each(|s| s.on_reply("ok"));
        assert!(!collapsible(&steps));
    }

    #[test]
    fn note_stays_in_one_step() {
        let mut steps = Vec::new();
        feed_t(&mut steps, "ui_click", "исполнение", "");
        apply_noted(steps.iter_mut(), "ui_click", "исполнение", "", "Paint · смотрю окно").unwrap();
        assert_eq!(steps[0].label(), "Нажимаю в окне — Paint · смотрю окно");
        apply_noted(steps.iter_mut(), "ui_click", "готово", "Карандаш", "Paint · Карандаш: вкл").unwrap();
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].label(), "Нажал “Карандаш” — Paint · Карандаш: вкл");
        feed(&mut steps, "ui_draw", "готово");
        steps.iter_mut().for_each(|s| s.on_reply("ok"));
        assert!(!collapsible(&steps));
    }

    #[test]
    fn found_files_survive_saving() {
        let mut steps = Vec::new();
        feed_t(&mut steps, "fs_search", "исполнение", "отчёт");
        let files = vec!["C:\\docs\\отчёт.pdf".to_string()];
        apply_found(steps.iter_mut(), "fs_search", "готово", "отчёт", "", &files).unwrap();
        let saved = serde_json::to_string(&steps[0]).unwrap();
        let back: ActionStep = serde_json::from_str(&saved).unwrap();
        assert_eq!(back.files(), files.as_slice());
        let old: ActionStep = serde_json::from_str(r#"{"name":"fs_read","state":"done"}"#).unwrap();
        assert!(old.files().is_empty());
    }

    #[test]
    fn unknown_name_is_tidy() {
        assert_eq!(label("sync_calendar", "готово", ""), "Выполнил действие «sync calendar»");
    }

    #[test]
    fn legacy_commands_close_on_reply() {
        let mut steps = Vec::new();
        feed(&mut steps, "open_app", "исполнение");
        steps[0].on_reply("Не вышло. приложение не разрешено");
        assert_eq!(steps[0].state, StepState::Failed);
        feed(&mut steps, "write_draft", "исполнение");
        steps[1].on_reply("Черновик не сохранён.");
        assert_eq!(steps[1].state, StepState::Cancelled);
        feed(&mut steps, "macro", "Утро");
        steps[2].on_reply("Привет");
        assert!(steps[2].is_running());
        steps[2].on_idle();
        assert_eq!(steps[2].label(), "Выполнил команду “Утро”");
    }

    #[test]
    fn late_result_after_stop() {
        let mut steps = Vec::new();
        feed(&mut steps, "fs_read", "исполнение");
        steps[0].interrupt();
        feed(&mut steps, "fs_read", "готово");
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].label(), "Прочитал файл");
    }
}
