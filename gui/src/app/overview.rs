//! Раскладка страницы «Обзор»: панели прижаты к краям окна, глобус занимает середину.

use egui::{Pos2, Rect, Vec2};

const BASE_W: f32 = 1672.0;
const BASE_H: f32 = 941.0;
/// Ниже этого масштаба текст перестаёт помещаться в панели.
const MIN_S: f32 = 0.8;

pub(super) struct Overview {
    pub s: f32,
    pub header: Rect,
    pub nav_left: f32,
    pub nav_top: f32,
    pub nav_size: f32,
    pub nav_step: f32,
    pub sys: Rect,
    /// Правая колонка; в узком окне скрыта.
    pub lists: Option<Rect>,
    pub center: Rect,
    pub bar: Rect,
}

impl Overview {
    pub fn new(rect: Rect) -> Self {
        let (w, h) = (rect.width(), rect.height());
        let s = (w / BASE_W).min(h / BASE_H).max(MIN_S);
        let header = Rect::from_min_size(rect.min, Vec2::new(w, 65.0 * s));
        let left = rect.left() + 96.0 * s;
        let right = rect.right() - 22.0 * s;
        let bar_h = (72.0 * s).round();
        let bar_bottom = rect.bottom() - (33.0 * s).min(h * 0.035);
        let bar = Rect::from_min_max(Pos2::new(left, bar_bottom - bar_h), Pos2::new(right, bar_bottom));

        let top = header.bottom() + (21.0 * s).min(h * 0.022);
        // В высоком окне панели растут вместе с ним, оставляя воздух над полем ввода.
        let room = bar.top() - top;
        let bottom = top + (room - 20.0).min((room * 0.853).max(640.0 * s));
        let span = right - left;
        let three = span >= 1180.0 * s;
        let (sys_w, lists_w) = if three {
            let k = span / (1554.0 * s);
            let grow = (1.0 + (k - 1.0) * 0.6).clamp(0.82, 1.5);
            (418.0 * s * grow, 456.0 * s * grow)
        } else {
            ((span * 0.4).min(418.0 * s), 0.0)
        };
        let sys = Rect::from_min_max(Pos2::new(left, top), Pos2::new(left + sys_w, bottom));
        let lists = three.then(|| Rect::from_min_max(Pos2::new(right - lists_w, top), Pos2::new(right, bottom)));
        let center = Rect::from_min_max(Pos2::new(sys.right(), top), Pos2::new(right - lists_w, bar.top()));

        let nav_step = (78.0 * s).min((rect.bottom() - top - 12.0) / 8.0);
        let nav_size = (66.0 * s).min(nav_step - 6.0);
        Self { s, header, nav_left: rect.left() + 49.0 * s - nav_size * 0.5, nav_top: top, nav_size, nav_step, sys, lists, center, bar }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window_frame::{DEFAULT, MIN};

    #[test]
    fn panels_fill_width_without_overlap() {
        for size in [MIN, DEFAULT, Vec2::new(1672.0, 941.0), Vec2::new(3440.0, 1400.0), Vec2::new(1100.0, 1300.0)] {
            let r = Rect::from_min_size(Pos2::ZERO, size);
            let o = Overview::new(r);
            let last = o.lists.unwrap_or(o.center);
            assert!((r.right() - last.right() - 22.0 * o.s).abs() < 0.5);
            assert!(o.center.width() > 300.0 && o.sys.bottom() < o.bar.top());
            assert!(o.nav_top + o.nav_step * 7.0 + o.nav_size < r.bottom());
        }
        assert!(Overview::new(Rect::from_min_size(Pos2::ZERO, DEFAULT)).lists.is_some());
    }
}
