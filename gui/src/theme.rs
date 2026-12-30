use std::sync::atomic::{AtomicBool, Ordering};

use egui::{Color32, FontFamily, FontId};

pub const BG_COMMAND: Color32 = Color32::from_rgb(0x00, 0x0C, 0x18);
pub const BG_CHAT: Color32 = Color32::from_rgb(0x05, 0x11, 0x1C);
pub const PANEL: Color32 = Color32::from_rgb(0x03, 0x13, 0x22);
pub const PANEL2: Color32 = Color32::from_rgb(0x04, 0x18, 0x26);
pub const SURFACE2: Color32 = Color32::from_rgb(0x07, 0x19, 0x2C);
pub const BORDER: Color32 = Color32::from_rgb(0x25, 0x44, 0x5B);
pub const BORDER_ACTIVE: Color32 = Color32::from_rgb(0x1B, 0xCB, 0xEF);
pub const TEXT: Color32 = Color32::from_rgb(0xF1, 0xF6, 0xFC);
pub const MUTED: Color32 = Color32::from_rgb(0xB9, 0xC9, 0xDB);
pub const ACCENT: Color32 = Color32::from_rgb(0x00, 0xE5, 0xFA);
pub const ACCENT_SOFT: Color32 = Color32::from_rgb(0x6C, 0xFD, 0xFF);
pub const OK: Color32 = Color32::from_rgb(0x48, 0xEE, 0x96);
pub const WARN: Color32 = Color32::from_rgb(0xFF, 0xC3, 0x6B);
pub const ERR: Color32 = Color32::from_rgb(0xFF, 0x6B, 0x7A);
pub const SELECTED: Color32 = Color32::from_rgb(0x05, 0x76, 0x97);
pub const USER_BUBBLE: Color32 = Color32::from_rgb(0x19, 0x46, 0x55);
pub const TRAY: Color32 = Color32::from_rgb(0x0A, 0x17, 0x25);
pub const TRAY_HOVER: Color32 = Color32::from_rgb(0x06, 0x5B, 0x79);
pub const INPUT_BG: Color32 = Color32::from_rgb(0x03, 0x10, 0x18);
pub const HOVER: Color32 = Color32::from_rgb(0x06, 0x24, 0x33);
pub const ON_ACCENT: Color32 = Color32::from_rgb(0x03, 0x10, 0x18);

// Поверхности окна: боковая панель темнее рабочей области, карточки светлее неё.
pub const SIDEBAR: Color32 = Color32::from_rgb(0x03, 0x0D, 0x17);
pub const CARD: Color32 = Color32::from_rgb(0x0A, 0x1A, 0x29);
pub const CARD_BORDER: Color32 = Color32::from_rgb(0x1A, 0x30, 0x43);
pub const CONTROL: Color32 = Color32::from_rgb(0x10, 0x24, 0x36);
pub const CONTROL_HOVER: Color32 = Color32::from_rgb(0x16, 0x30, 0x46);
pub const CONTROL_PRESSED: Color32 = Color32::from_rgb(0x0C, 0x1D, 0x2C);
pub const FIELD: Color32 = Color32::from_rgb(0x05, 0x12, 0x1E);
pub const POPUP: Color32 = Color32::from_rgb(0x0D, 0x1F, 0x30);
pub const BORDER_HOVER: Color32 = Color32::from_rgb(0x3A, 0x62, 0x7E);
pub const DIM: Color32 = Color32::from_rgb(0x8A, 0xA0, 0xB6);
pub const BODY: Color32 = Color32::from_rgb(0xD3, 0xDF, 0xEB);
pub const NAV_SELECTED: Color32 = Color32::from_rgb(0x0C, 0x33, 0x48);
pub const CHOICE: Color32 = Color32::from_rgb(0x0A, 0x3C, 0x50);
pub const CHOICE_HOVER: Color32 = Color32::from_rgb(0x0C, 0x4A, 0x61);

pub fn with_alpha(color: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

/// Непрозрачная смесь двух цветов: предсказуемее полупрозрачной заливки.
pub fn mix(base: Color32, tint: Color32, t: f32) -> Color32 {
    let ch = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t.clamp(0.0, 1.0)).round() as u8;
    Color32::from_rgb(ch(base.r(), tint.r()), ch(base.g(), tint.g()), ch(base.b(), tint.b()))
}

static SEMIBOLD_READY: AtomicBool = AtomicBool::new(false);

pub fn set_semibold_ready() {
    SEMIBOLD_READY.store(true, Ordering::Relaxed);
}

/// Полужирное начертание Segoe UI для заголовков.
pub fn semibold(size: f32) -> FontId {
    if SEMIBOLD_READY.load(Ordering::Relaxed) {
        FontId::new(size, FontFamily::Name("semibold".into()))
    } else {
        FontId::proportional(size)
    }
}

pub fn lerp_f(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t.clamp(0.0, 1.0)
}

pub fn smooth(current: f32, target: f32, dt: f32, speed: f32) -> f32 {
    let k = 1.0 - (-speed * dt).exp();
    current + (target - current) * k
}

pub fn follow(current: f32, target: f32, dt: f32, attack: f32, release: f32) -> f32 {
    smooth(current, target, dt, if target > current { attack } else { release })
}
