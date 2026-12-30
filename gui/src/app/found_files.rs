//! Найденные файлы в ленте чата: «Открыть» и «Папка» у каждого файла.

use super::*;
use crate::i18n;
use crate::tools::{needs_confirm, reveal_file};

const SHOWN: usize = 6;
const ROW: f32 = 46.0;
const BTN_H: f32 = 30.0;

pub(super) enum Pick {
    Open(PathBuf),
    Folder(PathBuf),
}

/// Файлы, найденные шагами группы, которая заканчивается перед `end`.
fn group_files(lines: &[ChatLine], end: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let start = lines[..end].iter().rposition(|m| m.step.is_none()).map_or(0, |i| i + 1);
    for step in lines[start..end].iter().filter_map(|m| m.step.as_ref()) {
        for f in step.files() {
            if !out.contains(f) {
                out.push(f.clone());
            }
        }
    }
    out
}

/// Список показывается под ответом, а пока ответа нет — под шагами.
pub(super) fn files_after(lines: &[ChatLine], i: usize) -> Vec<String> {
    let answered = |m: &ChatLine| m.step.is_none() && m.role == "assistant";
    if lines[i].step.is_some() {
        let end = lines[i..].iter().position(|m| m.step.is_none()).map_or(lines.len(), |n| i + n);
        return if lines.get(end).is_some_and(answered) { Vec::new() } else { group_files(lines, end) };
    }
    if i > 0 && answered(&lines[i]) && lines[i - 1].step.is_some() {
        return group_files(lines, i);
    }
    Vec::new()
}

pub(super) fn paint(ui: &mut egui::Ui, id: usize, files: &[String], width: f32) -> Option<Pick> {
    let mut pick = None;
    let key = ui.id().with(("found-files", id));
    let all = ui.data(|d| d.get_temp::<bool>(key)).unwrap_or(false);
    let count = if all { files.len() } else { files.len().min(SHOWN) };
    let more = files.len() > SHOWN;
    let height = 12.0 + ROW * count as f32 + if more { 36.0 } else { 0.0 };
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return None;
    }
    let p = ui.painter().clone();
    p.rect(rect, 10.0, CARD, Stroke::new(1.0_f32, CARD_BORDER), egui::StrokeKind::Inside);
    let (open_w, dir_w) = (button_width(ui, "Открыть"), button_width(ui, "Папка"));
    for (n, file) in files[..count].iter().enumerate() {
        let path = Path::new(file);
        let top = rect.top() + 6.0 + ROW * n as f32;
        let mid = top + ROW * 0.5;
        if n > 0 {
            p.hline((rect.left() + 12.0)..=(rect.right() - 12.0), top, Stroke::new(1.0_f32, CARD_BORDER));
        }
        let dir_r = Rect::from_min_size(Pos2::new(rect.right() - 12.0 - dir_w, mid - BTN_H * 0.5), Vec2::new(dir_w, BTN_H));
        let open_r = Rect::from_min_size(Pos2::new(dir_r.left() - GAP_S - open_w, dir_r.top()), Vec2::new(open_w, BTN_H));
        paint_icon(&p, Rect::from_center_size(Pos2::new(rect.left() + 22.0, mid), Vec2::splat(16.0)), "file", DIM);
        let left = rect.left() + 42.0;
        let text_w = (open_r.left() - GAP_M - left).max(40.0);
        let name = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| file.clone());
        let dir = path.parent().map(|d| d.display().to_string()).unwrap_or_default();
        i18n::raw(|| {
            text_fit(&p, Pos2::new(left, mid - 9.0), Align2::LEFT_CENTER, &name, FontId::proportional(14.0), TEXT, text_w);
            text_fit(&p, Pos2::new(left, mid + 10.0), Align2::LEFT_CENTER, &dir, FontId::proportional(12.0), DIM, text_w);
        });
        let hit = Rect::from_min_max(Pos2::new(left, top), Pos2::new(left + text_w, top + ROW));
        ui.interact(hit, key.with(("path", n)), Sense::hover()).on_hover_text(file.as_str());
        let open = ui.interact(open_r, key.with(("open", n)), Sense::click());
        widgets::paint_button(ui, open_r, &open, "Открыть", ButtonKind::Ghost, true);
        if open.clicked() {
            pick = Some(Pick::Open(path.to_path_buf()));
        }
        let folder = ui.interact(dir_r, key.with(("dir", n)), Sense::click());
        widgets::paint_button(ui, dir_r, &folder, "Папка", ButtonKind::Ghost, true);
        if folder.clicked() {
            pick = Some(Pick::Folder(path.to_path_buf()));
        }
    }
    if more {
        let text = if all { i18n::tr("Скрыть остальные") } else { i18n::fmt("Показать все ({0})", &[&files.len().to_string()]) };
        let r = Rect::from_min_max(Pos2::new(rect.left(), rect.bottom() - 40.0), rect.max);
        let resp = ui.interact(r, key.with("more"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        p.hline((rect.left() + 12.0)..=(rect.right() - 12.0), r.top() - 2.0, Stroke::new(1.0_f32, CARD_BORDER));
        p.text(r.center(), Align2::CENTER_CENTER, text, FontId::proportional(13.0), if resp.hovered() { ACCENT_SOFT } else { ACCENT });
        if resp.clicked() {
            ui.data_mut(|d| d.insert_temp(key, !all));
        }
    }
    pick
}

impl JarvisApp {
    pub(super) fn paint_found_files(&mut self, ui: &mut egui::Ui, lines: &[ChatLine], i: usize, width: f32) {
        let files = files_after(lines, i);
        if files.is_empty() {
            return;
        }
        if let Some(pick) = paint(ui, i, &files, width) {
            self.pick_file(pick);
        }
    }

    pub(super) fn pick_file(&mut self, pick: Pick) {
        match pick {
            Pick::Open(path) => self.open_found(&path),
            Pick::Folder(path) => {
                let result = reveal_file(&path);
                self.report(result);
            }
        }
    }

    /// Единственный путь открытия локального файла из чата.
    pub(super) fn open_found(&mut self, path: &Path) {
        if path.exists() && needs_confirm(path) {
            self.run_confirm = Some(path.to_path_buf());
            return;
        }
        let result = open_file(path);
        self.report(result);
    }

    pub(super) fn paint_run_confirm(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let Some(path) = self.run_confirm.clone() else { return };
        let out = widgets::dialog(
            ui,
            rect,
            "run-file",
            520.0,
            "Запуск файла",
            &[("Запустить", ButtonKind::Primary), ("Отмена", ButtonKind::Ghost)],
            |ui| {
                label(ui, "Запустить файл?", 15.0, BODY);
                widgets::inset(ui, FIELD, CARD_BORDER, |ui| {
                    ui.add(egui::Label::new(RichText::new(path.display().to_string()).size(14.0).color(BODY)).wrap());
                });
                hint(ui, "Этот файл может выполнить программу на компьютере. Запускайте его, только если доверяете источнику.");
            },
        );
        match out.action {
            Some(0) => {
                self.run_confirm = None;
                let result = open_file(&path);
                self.report(result);
            }
            Some(_) => self.run_confirm = None,
            None if out.outside => self.run_confirm = None,
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_follows_the_answer() {
        let step = actions::apply_found(std::iter::empty(), "fs_search", "готово", "a", "", &["C:\\a.txt".to_string()]).unwrap_err();
        let mut lines = vec![ChatLine::new("user", "найди"), ChatLine { step: Some(step), ..ChatLine::new("action", "") }];
        assert_eq!(files_after(&lines, 1).len(), 1);
        lines.push(ChatLine::new("assistant", "Нашёл"));
        assert!(files_after(&lines, 1).is_empty());
        assert_eq!(files_after(&lines, 2), vec!["C:\\a.txt".to_string()]);
        lines.push(ChatLine::new("assistant", "Ещё"));
        assert!(files_after(&lines, 3).is_empty());
    }
}
