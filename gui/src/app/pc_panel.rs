//! Блок параметров компьютера справа от графиков на странице «Система».

use super::*;
use crate::i18n;
use crate::pcinfo::Labels;

/// (ширина графиков, ширина блока справа). В узком окне блок уходит под графики.
pub(super) fn split(width: f32) -> (f32, Option<f32>) {
    if width < 760.0 {
        return (width, None);
    }
    let side = (width * 0.32).clamp(280.0, 400.0).floor();
    (width - side - GAP_M, Some(side))
}

impl JarvisApp {
    /// Рисует блок в заданной области и возвращает занятую высоту.
    pub(super) fn paint_pc_panel(&mut self, ui: &mut egui::Ui, origin: Pos2, width: f32, min_h: f32) -> f32 {
        let info = self.pc_probe.get(&self.root);
        let vram = self.metrics.vram_used_mib.zip(self.metrics.vram_total_mib);
        let labels = Labels { fmt: &i18n::fmt, decimal: &i18n::decimal };
        let pad = 20.0;
        let bg = ui.painter().add(egui::Shape::Noop);
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("pc-panel")
                .max_rect(Rect::from_min_size(origin + Vec2::splat(pad), Vec2::new(width - pad * 2.0, 4000.0)))
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        child.set_width(width - pad * 2.0);
        child.spacing_mut().item_spacing = Vec2::new(GAP_S, 14.0);
        child.add(egui::Label::new(RichText::new(i18n::tr("Характеристики устройства")).font(semibold(15.0)).color(MUTED)).selectable(false));
        match info {
            None => {
                hint(&mut child, "Читаю параметры компьютера…");
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
            }
            Some(info) => {
                for (i, (name, value)) in labels.rows(&info, vram).into_iter().enumerate() {
                    if i == 4 {
                        divider(&mut child);
                    }
                    child.scope(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.add(egui::Label::new(RichText::new(name).size(widgets::FONT_HINT).color(DIM)).wrap().selectable(false));
                        ui.add(egui::Label::new(RichText::new(value).size(widgets::FONT_BODY).color(TEXT)).wrap().selectable(true));
                    });
                }
            }
        }
        let h = (child.min_rect().height() + pad * 2.0).max(min_h);
        ui.painter().set(bg, egui::epaint::RectShape::new(Rect::from_min_size(origin, Vec2::new(width, h)), widgets::CARD_RADIUS, CARD, Stroke::new(1.0_f32, CARD_BORDER), egui::StrokeKind::Inside));
        h
    }
}
