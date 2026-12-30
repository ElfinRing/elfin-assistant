//! Справка под знаком вопроса в заголовке раздела. Текст берётся из раздела `help` языкового пакета.

use super::*;
use crate::i18n;

const BUTTON: f32 = 28.0;

/// Запасной текст на случай, если языковых пакетов нет.
const LEARN_HELP: [&str; 4] = [
    "Способ выполнения. После удачной задачи скажите «Запомни этот способ как сводка продаж». Потом попросите «Сделай сводку продаж как обычно», и Элфин учтёт сохранённые шаги.",
    "Правило поведения. Скажите «В следующий раз делай так: сохраняй отчёты в папку Отчёты» и подтвердите урок. Формулируйте без «не» и «нет», иначе правило не сохранится.",
    "Факты. «Запомни, что …» добавляет факт в память.",
    "Сохранённые уроки видны в разделе «Обучение», там их можно только отключить. Способы не запоминаются в приватном режиме и при паузе записи в разделе «Память».",
];

fn paragraphs(pack: &i18n::Pack, topic: &str) -> Vec<String> {
    let listed = pack.list("help", topic);
    if listed.is_empty() {
        LEARN_HELP.iter().map(|s| s.to_string()).collect()
    } else {
        listed
    }
}

/// Короткое первое предложение абзаца служит его заголовком.
fn split_lead(text: &str) -> (&str, &str) {
    match text.find(". ") {
        Some(i) if text[..i].split_whitespace().count() <= 3 && !text[..i].contains(['«', '"', '“']) => text.split_at(i + 1),
        _ => ("", text),
    }
}

fn help_button(ui: &mut egui::Ui, open: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(BUTTON), Sense::click());
    let response = response.on_hover_text(i18n::tr("Справка"));
    let hot = response.hovered() || response.has_focus();
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let (fill, line, ink) = if open {
        (CHOICE, BORDER_ACTIVE, ACCENT_SOFT)
    } else if hot {
        (CONTROL_HOVER, BORDER_HOVER, TEXT)
    } else {
        (CONTROL, BORDER, MUTED)
    };
    let r = BUTTON / 2.0 - 1.0;
    ui.painter().circle(rect.center(), r, fill, Stroke::new(1.2_f32, line));
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, "?", semibold(16.0), ink);
    response.clicked()
}

/// Заголовок страницы со знаком вопроса и раскрывающейся справкой.
pub(super) fn header_with_help(ui: &mut egui::Ui, topic: &str, title: &str, subtitle: &str) {
    let id = egui::Id::new(("page-help", topic));
    let mut open: bool = ui.data(|d| d.get_temp(id)).unwrap_or(false);
    widgets::fixed(ui, |ui| {
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(GAP_M, 4.0);
            ui.horizontal(|ui| {
                strong(ui, title, widgets::FONT_TITLE);
                if help_button(ui, open) {
                    open = !open;
                    ui.data_mut(|d| d.insert_temp(id, open));
                }
            });
            label(ui, subtitle, widgets::FONT_CONTROL, MUTED);
        });
        ui.add_space(GAP_S);
        if open {
            let lines = paragraphs(&i18n::active(), topic);
            card(ui, |ui| {
                for line in &lines {
                    let (lead, rest) = split_lead(line);
                    let mut job = egui::text::LayoutJob::default();
                    job.wrap.max_width = ui.available_width();
                    if !lead.is_empty() {
                        job.append(lead, 0.0, egui::TextFormat::simple(semibold(widgets::FONT_BODY), TEXT));
                    }
                    job.append(rest, 0.0, egui::TextFormat::simple(FontId::proportional(widgets::FONT_BODY), BODY));
                    ui.add(egui::Label::new(job).wrap().selectable(true));
                }
            });
            ui.add_space(GAP_S);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shipped(id: &str) -> i18n::Pack {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().join("locales");
        i18n::load(&dir, id).unwrap()
    }

    #[test]
    fn learn_help_comes_from_packs() {
        assert_eq!(shipped("ru").list("help", "learn"), LEARN_HELP);
        let en = paragraphs(&shipped("en"), "learn");
        assert_eq!(en.len(), 4);
        assert!(en[0].starts_with("Method."));
        assert!(en.iter().all(|l| !l.chars().any(|c| ('а'..='я').contains(&c))));
    }

    #[test]
    fn lead_keeps_text_intact() {
        for line in LEARN_HELP {
            let (a, b) = split_lead(line);
            assert_eq!(format!("{a}{b}"), line);
        }
        assert_eq!(split_lead(LEARN_HELP[0]).0, "Способ выполнения.");
        assert_eq!(split_lead(LEARN_HELP[3]).0, "");
    }
}
