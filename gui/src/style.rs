//! Шрифты, значок и оформление, общие для клиента и установщика.

use egui::{Color32, FontId, Stroke, Vec2};

use crate::theme::*;
use crate::widgets::{self, GAP_S};

pub fn window_icon() -> (Vec<u8>, u32, u32) {
    crate::draw::png_rgba(include_bytes!("../assets/elfin-256.png"))
}

pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\segoeui.ttf") {
        fonts.font_data.insert("segoe".into(), egui::FontData::from_owned(bytes).into());
        fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, "segoe".into());
    }
    // Запасные шрифты для письменностей, которых нет в Segoe UI.
    let pack = crate::i18n::active();
    for (i, font) in pack.list("locale", "fonts").iter().enumerate() {
        if let Ok(bytes) = std::fs::read(pack.resolve(font)) {
            let name = format!("pack-{i}");
            fonts.font_data.insert(name.clone(), egui::FontData::from_owned(bytes).into());
            for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts.families.entry(family).or_default().push(name.clone());
            }
        }
    }
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\consola.ttf") {
        fonts.font_data.insert("consola".into(), egui::FontData::from_owned(bytes).tweak(egui::FontTweak { y_offset_factor: 0.12, ..Default::default() }).into());
        fonts
            .families
            .entry(egui::FontFamily::Monospace)
            .or_default()
            .insert(0, "consola".into());
    }
    let icon_path = if std::path::Path::new(r"C:\Windows\Fonts\SegoeIcons.ttf").exists() {
        r"C:\Windows\Fonts\SegoeIcons.ttf"
    } else {
        r"C:\Windows\Fonts\segmdl2.ttf"
    };
    if let Ok(bytes) = std::fs::read(icon_path) {
        fonts
            .font_data
            .insert("icons".into(), egui::FontData::from_owned(bytes).into());
        fonts.families.insert(
            egui::FontFamily::Name("icons".into()),
            vec!["icons".into()],
        );
    }
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\seguisb.ttf") {
        fonts.font_data.insert("semibold".into(), egui::FontData::from_owned(bytes).into());
        let mut family = vec!["semibold".to_string()];
        family.extend(fonts.families.get(&egui::FontFamily::Proportional).cloned().unwrap_or_default());
        fonts.families.insert(egui::FontFamily::Name("semibold".into()), family);
        set_semibold_ready();
    }
    ctx.set_fonts(fonts);
}

pub fn apply_style(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    let mut visuals = egui::Visuals::dark();
    let line = |c: Color32| Stroke::new(1.0_f32, c);
    visuals.dark_mode = true;
    visuals.override_text_color = Some(TEXT);
    visuals.window_fill = POPUP;
    visuals.window_stroke = line(BORDER);
    visuals.window_corner_radius = 10.0.into();
    visuals.menu_corner_radius = 8.0.into();
    visuals.popup_shadow = egui::Shadow { offset: [0, 4], blur: 16, spread: 0, color: Color32::from_black_alpha(120) };
    visuals.panel_fill = BG_CHAT;
    visuals.extreme_bg_color = INPUT_BG;
    visuals.faint_bg_color = PANEL;
    visuals.code_bg_color = SURFACE2;
    visuals.hyperlink_color = ACCENT;
    visuals.selection.bg_fill = SELECTED;
    visuals.selection.stroke = line(ACCENT_SOFT);
    visuals.text_cursor.stroke = Stroke::new(1.5_f32, ACCENT);
    let w = &mut visuals.widgets;
    for (state, fill, border) in [
        (&mut w.noninteractive, CARD, CARD_BORDER),
        (&mut w.inactive, CONTROL, BORDER),
        (&mut w.hovered, CONTROL_HOVER, BORDER_HOVER),
        (&mut w.active, CONTROL_PRESSED, BORDER_ACTIVE),
        (&mut w.open, CONTROL, BORDER_ACTIVE),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = line(border);
        state.fg_stroke = line(TEXT);
        state.corner_radius = widgets::RADIUS.into();
        state.expansion = 0.0;
    }
    style.visuals = visuals;
    style.text_styles.insert(egui::TextStyle::Body, FontId::proportional(14.0));
    style.text_styles.insert(egui::TextStyle::Button, FontId::proportional(14.0));
    style.text_styles.insert(egui::TextStyle::Small, FontId::proportional(12.0));
    style.text_styles.insert(egui::TextStyle::Monospace, FontId::monospace(14.0));
    style.text_styles.insert(egui::TextStyle::Heading, semibold(20.0));
    style.spacing.item_spacing = Vec2::new(GAP_S, GAP_S);
    style.spacing.button_padding = Vec2::new(12.0, 6.0);
    style.spacing.interact_size = Vec2::new(24.0, 22.0);
    style.spacing.menu_margin = egui::Margin::same(6);
    style.spacing.tooltip_width = 320.0;
    let mut scroll = egui::style::ScrollStyle::floating();
    scroll.floating_width = 4.0;
    scroll.bar_width = 6.0;
    scroll.floating_allocated_width = 0.0;
    scroll.bar_inner_margin = 4.0;
    scroll.dormant_handle_opacity = 0.35;
    scroll.active_handle_opacity = 0.5;
    scroll.interact_handle_opacity = 0.8;
    scroll.foreground_color = true;
    style.spacing.scroll = scroll;
    style.interaction.tooltip_delay = 0.4;
    ctx.set_style(style);
}
