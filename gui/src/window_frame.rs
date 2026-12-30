//! Размер главного окна: изменение мышью за края и запоминание между запусками.

use std::time::{Duration, Instant};

use egui::viewport::ResizeDirection;
use egui::{Context, CursorIcon, Pos2, Rect, Vec2, ViewportCommand};

pub const DEFAULT: Vec2 = Vec2::new(1504.0, 820.0);
/// Меньше нельзя: при раскрытом меню и списке чатов ленте остаётся около 500 точек.
pub const MIN: Vec2 = Vec2::new(960.0, 640.0);
const EDGE: f32 = 6.0;
const CORNER: f32 = 14.0;
const SETTLE: Duration = Duration::from_millis(700);
const SAVE_AFTER: Duration = Duration::from_millis(600);

pub struct WindowFrame {
    pub size: Vec2,
    pub maximized: bool,
    /// До этого момента окно ещё принимает заданный размер.
    settle: Option<Instant>,
    dirty: Option<Instant>,
}

/// Размер в допустимых пределах и не больше рабочей области экрана.
pub fn fit(size: Vec2, screen: Option<Vec2>) -> Vec2 {
    let size = if size.x.is_finite() && size.y.is_finite() { size } else { DEFAULT };
    let size = match screen {
        Some(s) if s.x > 0.0 && s.y > 0.0 => size.min(s),
        _ => size,
    };
    size.max(MIN).round()
}

impl Default for WindowFrame {
    fn default() -> Self {
        Self { size: DEFAULT, maximized: false, settle: None, dirty: None }
    }
}

impl WindowFrame {
    pub fn read(prefs: &serde_json::Value) -> Self {
        let num = |k: &str| prefs.get(k).and_then(|v| v.as_f64()).map(|v| v as f32);
        let size = match (num("window_width"), num("window_height")) {
            (Some(w), Some(h)) if w > 0.0 && h > 0.0 => fit(Vec2::new(w, h), None),
            _ => DEFAULT,
        };
        let maximized = prefs.get("window_maximized").and_then(|v| v.as_bool()).unwrap_or(false);
        Self { size, maximized, ..Default::default() }
    }

    /// Сохранённый размер из файла настроек рядом с программой.
    pub fn saved() -> Self {
        let path = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("ui-prefs.json")));
        path.and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
            .map_or_else(Self::default, |v| Self::read(&v))
    }

    /// Возвращает окну запомненный размер после запуска, сферы или трея.
    pub fn apply(&mut self, ctx: &Context) {
        let now = ctx.input(|i| i.viewport().maximized).unwrap_or(false);
        ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(MIN));
        if !(now && self.maximized) {
            let screen = work_area().map(|s| s / ctx.pixels_per_point().max(0.1));
            if now {
                ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
            }
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(fit(self.size, screen)));
            if self.maximized {
                ctx.send_viewport_cmd(ViewportCommand::Maximized(true));
            }
        }
        self.settle = Some(Instant::now() + SETTLE);
    }

    pub fn toggle_maximized(&mut self, ctx: &Context) {
        let now = ctx.input(|i| i.viewport().maximized).unwrap_or(self.maximized);
        self.maximized = !now;
        ctx.send_viewport_cmd(ViewportCommand::Maximized(self.maximized));
        self.settle = Some(Instant::now() + SETTLE);
        self.dirty = Some(Instant::now());
    }

    fn observe(&mut self, size: Vec2, maximized: bool, now: Instant) {
        if self.settle.is_some_and(|t| now < t) {
            return;
        }
        self.settle = None;
        let size = size.round();
        if maximized != self.maximized {
            self.maximized = maximized;
            self.dirty = Some(now);
        }
        // Свёрнутое окно и окно в переходе между режимами меньше допустимого.
        if !maximized && size.x >= MIN.x - 1.0 && size.y >= MIN.y - 1.0 && (size - self.size).abs().max_elem() >= 1.0 {
            self.size = size;
            self.dirty = Some(now);
        }
    }

    /// Следит за размером. Возвращает `true`, когда его пора сохранить.
    pub fn track(&mut self, ctx: &Context) -> bool {
        let (size, maximized, hidden) = ctx.input(|i| {
            let v = i.viewport();
            (i.screen_rect().size(), v.maximized.unwrap_or(false), v.minimized == Some(true) || v.fullscreen == Some(true))
        });
        let now = Instant::now();
        if !hidden {
            self.observe(size, maximized, now);
        }
        if self.dirty.is_some_and(|t| now.duration_since(t) >= SAVE_AFTER) {
            self.dirty = None;
            return true;
        }
        false
    }

    pub fn pending(&mut self) -> bool {
        self.dirty.take().is_some()
    }
}

/// Рабочая область монитора, на котором стоит окно, в пикселях.
fn work_area() -> Option<Vec2> {
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    let hwnd = crate::orb_alpha::jarvis_hwnd()?;
    unsafe {
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info) == 0 {
            return None;
        }
        let r = info.rcWork;
        Some(Vec2::new((r.right - r.left) as f32, (r.bottom - r.top) as f32))
    }
}

fn edge(r: Rect, p: Pos2) -> Option<ResizeDirection> {
    use ResizeDirection::*;
    if !r.contains(p) {
        return None;
    }
    let (l, rt, t, b) = (p.x - r.left(), r.right() - p.x, p.y - r.top(), r.bottom() - p.y);
    let near = l.min(rt).min(t).min(b) < EDGE;
    if !near {
        return None;
    }
    Some(match (l < CORNER, rt < CORNER, t < CORNER, b < CORNER) {
        (true, _, true, _) => NorthWest,
        (_, true, true, _) => NorthEast,
        (true, _, _, true) => SouthWest,
        (_, true, _, true) => SouthEast,
        _ if l < EDGE => West,
        _ if rt < EDGE => East,
        _ if t < EDGE => North,
        _ => South,
    })
}

fn cursor(d: ResizeDirection) -> CursorIcon {
    use ResizeDirection::*;
    match d {
        North | South => CursorIcon::ResizeVertical,
        East | West => CursorIcon::ResizeHorizontal,
        NorthWest | SouthEast => CursorIcon::ResizeNwSe,
        NorthEast | SouthWest => CursorIcon::ResizeNeSw,
    }
}

/// Край окна под указателем. Нажатие на нём начинает изменение размера и не доходит до интерфейса.
pub fn grab(ctx: &Context) -> Option<ResizeDirection> {
    let (dir, pressed) = ctx.input(|i| {
        let v = i.viewport();
        if v.maximized == Some(true) || v.fullscreen == Some(true) {
            return (None, false);
        }
        let pressed = i.pointer.primary_pressed();
        if i.pointer.any_down() && !pressed {
            return (None, false);
        }
        (i.pointer.hover_pos().and_then(|p| edge(i.screen_rect(), p)), pressed)
    });
    let dir = dir?;
    if pressed {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
        ctx.input_mut(|i| i.pointer = Default::default());
    }
    Some(dir)
}

pub fn show_cursor(ctx: &Context, dir: Option<ResizeDirection>) {
    if let Some(d) = dir {
        ctx.set_cursor_icon(cursor(d));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restores_saved_size() {
        let f = WindowFrame::read(&serde_json::json!({"window_width": 1100, "window_height": 700, "window_maximized": true}));
        assert_eq!((f.size, f.maximized), (Vec2::new(1100.0, 700.0), true));
        assert_eq!(WindowFrame::read(&serde_json::json!({"window_width": "x"})).size, DEFAULT);
        assert_eq!(fit(Vec2::new(100.0, 100.0), None), MIN);
        assert_eq!(fit(Vec2::new(3000.0, 2000.0), Some(Vec2::new(1920.0, 1040.0))), Vec2::new(1920.0, 1040.0));
    }

    #[test]
    fn remembers_only_settled_normal_size() {
        let mut f = WindowFrame::default();
        let t = Instant::now();
        f.settle = Some(t + SETTLE);
        f.observe(Vec2::new(1000.0, 700.0), false, t);
        assert_eq!(f.size, DEFAULT);
        let t = t + SETTLE;
        f.observe(Vec2::new(440.0, 454.0), false, t);
        assert!(!f.pending());
        f.observe(Vec2::new(1000.0, 700.0), false, t);
        f.observe(Vec2::new(1920.0, 1040.0), true, t);
        assert_eq!((f.size, f.maximized), (Vec2::new(1000.0, 700.0), true));
        assert!(f.pending());
    }

    #[test]
    fn finds_edges() {
        let r = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 600.0));
        assert_eq!(edge(r, Pos2::new(998.0, 300.0)), Some(ResizeDirection::East));
        assert_eq!(edge(r, Pos2::new(2.0, 2.0)), Some(ResizeDirection::NorthWest));
        assert_eq!(edge(r, Pos2::new(990.0, 598.0)), Some(ResizeDirection::SouthEast));
        assert_eq!(edge(r, Pos2::new(500.0, 300.0)), None);
    }
}
