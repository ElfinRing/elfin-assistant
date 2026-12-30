use egui::{Align2, Color32, FontFamily, FontId, Painter, Pos2, Rect, Shape, Stroke, Vec2};
use image::GenericImageView;

use crate::theme::*;

pub struct LandMask {
    pub width: u32,
    pub height: u32,
    pixels: Vec<u8>,
}

impl LandMask {
    pub fn load() -> Self {
        let bytes = include_bytes!("../assets/land_mask.png");
        let img = image::load_from_memory(bytes).expect("land_mask.png");
        let (width, height) = img.dimensions();
        let rgb = img.to_rgb8();
        let mut pixels = Vec::with_capacity((width * height) as usize);
        for p in rgb.pixels() {
            pixels.push(p[0].max(p[1]).max(p[2]));
        }
        Self {
            width,
            height,
            pixels,
        }
    }

    pub fn is_land(&self, lon_deg: f32, lat_deg: f32) -> bool {
        let u = ((lon_deg + 180.0) / 360.0).rem_euclid(1.0);
        let v = ((90.0 - lat_deg) / 180.0).clamp(0.0, 0.9999);
        let x = (u * self.width as f32) as u32 % self.width;
        let y = (v * self.height as f32) as u32;
        self.pixels[(y * self.width + x) as usize] > 80
    }
}

#[derive(Clone, Copy)]
pub struct GlobePoint {
    pub lat: f32,
    pub lon: f32,
    pub land: bool,
}

pub fn build_points(mask: &LandMask, step: f32) -> Vec<GlobePoint> {
    let mut points = Vec::new();
    let mut lat = -78.0_f32;
    while lat <= 78.0 {
        let mut lon = -180.0_f32;
        let lon_step = step / lat.to_radians().cos().max(0.28);
        while lon < 180.0 {
            let land = mask.is_land(lon, lat);
            if land || ((lat / step).round() as i32 + (lon / step).round() as i32) % 1 == 0 {
                points.push(GlobePoint { lat, lon, land });
            }
            lon += lon_step.max(step);
        }
        lat += step;
    }
    points
}

pub struct GlobeView {
    pub yaw: f32,
    pub tilt: f32,
    pub radius_factor: f32,
    pub glow: f32,
    pub level: f32,
    pub show_bars: bool,
    pub mini: bool,
    pub facing_americas: bool,
    pub busy: bool,
    pub ring_phase: f32,
    pub ticks: bool,
}

pub fn paint_globe(painter: &Painter, rect: Rect, points: &[GlobePoint], view: &GlobeView, time: f32) {
    let center = rect.center();
    let radius = rect.width().min(rect.height()) * view.radius_factor;
    paint_circular_glow(painter, center, radius, view.glow, view.level, view.mini);
    paint_particle_rings(painter, center, radius, view, false);
    paint_ribbons(painter, center, radius, view, time, false);

    let yaw = view.yaw
        + if view.facing_americas {
            1.15
        } else {
            -0.06
        }
        + time * if view.mini { 0.08 } else { 0.045 };
    let tilt = view.tilt;
    let (st, ct) = tilt.sin_cos();

    let mut ocean = Vec::with_capacity(points.len() / 2);
    let mut land = Vec::with_capacity(points.len() / 2);
    for p in points {
        let lat = p.lat.to_radians();
        let lon = p.lon.to_radians() + yaw;
        let cl = lat.cos();
        let x = cl * lon.sin();
        let y = lat.sin();
        let z = cl * lon.cos();
        let y2 = y * ct - z * st;
        let z2 = y * st + z * ct;
        if z2 < 0.02 {
            continue;
        }
        let depth = z2.clamp(0.0, 1.0);
        let pos = Pos2::new(center.x + x * radius, center.y - y2 * radius);
        let size = if p.land {
            (if view.mini { 0.85 } else { 1.35 }) + depth * (if view.mini { 0.55 } else { 1.05 })
        } else {
            (if view.mini { 0.45 } else { 0.72 }) + depth * 0.28
        };
        let alpha = if p.land {
            ((90.0 + depth * 150.0) * if view.mini { 0.78 } else { 1.0 }) as u8
        } else {
            ((28.0 + depth * 70.0) * if view.mini { 0.72 } else { 1.0 }) as u8
        };
        let color = if p.land {
            Color32::from_rgba_unmultiplied(0x7A, 0xF6, 0xFF, alpha)
        } else {
            Color32::from_rgba_unmultiplied(0x1A, 0x6E, 0x92, alpha)
        };
        if p.land {
            land.push(Shape::circle_filled(pos, size, color));
        } else {
            ocean.push(Shape::circle_filled(pos, size, color));
        }
    }
    painter.extend(ocean);
    painter.extend(land);

    paint_ribbons(painter, center, radius, view, time, true);
    paint_particle_rings(painter, center, radius, view, true);
    paint_orbit(painter, center, radius, view, time);
    if !view.mini || view.ticks {
        paint_ticks(painter, center, radius, view.mini);
    }
    if view.show_bars {
        paint_spectrum(painter, center, radius, view.level, time);
    }
}

fn paint_circular_glow(painter: &Painter, center: Pos2, radius: f32, glow: f32, level: f32, mini: bool) {
    let strength = (0.55 + glow * 0.45 + level * 0.25).clamp(0.2, 1.4) * if mini { 0.62 } else { 1.0 };
    for i in (0..18).rev() {
        let t = i as f32 / 17.0;
        let r = radius * (1.02 + t * if mini { 0.28 } else { 0.42 });
        // Сложение света малыми долями: слои не пересвечивают диск глобуса.
        let k = (1.0 - t).powf(1.5) * strength * if mini { 0.75 } else { 0.55 };
        painter.circle_filled(
            center,
            r,
            Color32::from_rgba_premultiplied((1.0 * k) as u8, (9.0 * k).round() as u8, (14.0 * k).round() as u8, 0),
        );
    }
    painter.circle_stroke(
        center,
        radius * 0.995,
        Stroke::new(1.2, with_alpha(ACCENT, 70)),
    );
}

fn ellipse_point(center: Pos2, radius: f32, tilt: f32, roll: f32, angle: f32) -> (Pos2, f32) {
    let x = angle.cos();
    let y = angle.sin() * tilt.cos();
    let z = angle.sin() * tilt.sin();
    let xr = x * roll.cos() - y * roll.sin();
    let yr = x * roll.sin() + y * roll.cos();
    (Pos2::new(center.x + xr * radius, center.y + yr * radius), z)
}

fn paint_particle_rings(painter: &Painter, center: Pos2, radius: f32, view: &GlobeView, front: bool) {
    let rings: &[(f32, f32, f32, f32, i32)] = if view.mini {
        &[
            (1.18, -0.62, 0.34, 1.00, 72),
            (1.28, 0.48, -0.22, -0.72, 54),
        ]
    } else {
        &[
            (1.16, -0.42, 0.18, 1.00, 140),
            (1.24, 0.55, -0.28, -0.78, 110),
            (1.33, -0.18, 0.62, 0.58, 96),
        ]
    };
    let phase = view.ring_phase;
    for (scale, tilt, roll, speed, count) in rings {
        for i in 0..*count {
            let t = i as f32 / *count as f32;
            let angle = t * std::f32::consts::TAU + phase * speed;
            let wobble = (angle * 3.0 + phase * 0.4).sin() * 0.012;
            let (pos, z) = ellipse_point(center, radius * (*scale + wobble), *tilt, *roll, angle);
            if (z >= 0.0) != front {
                continue;
            }
            let spark = hash01(i, *scale * 9.0);
            let size = if view.mini { 0.9 + spark * 0.8 } else { 1.45 + spark * 1.35 };
            let depth = ((z + 1.0) * 0.5).clamp(0.0, 1.0);
            let boost = if view.busy { 36.0 } else { 0.0 };
            let alpha = if front {
                (120.0 + depth * 120.0 + spark * 20.0 + boost).min(255.0) as u8
            } else {
                (55.0 + depth * 70.0 + boost * 0.4) as u8
            };
            painter.circle_filled(
                pos,
                size,
                Color32::from_rgba_unmultiplied(0x8A, 0xF8, 0xFF, alpha),
            );
        }
    }
}

fn paint_ribbons(painter: &Painter, center: Pos2, radius: f32, view: &GlobeView, time: f32, front: bool) {
    if view.mini {
        return;
    }
    let ribbons = [
        (1.08_f32, -0.34_f32, 0.22_f32, 0.55_f32, 0.0_f32),
        (1.14, 0.46, -0.30, -0.38, 1.4),
        (1.20, -0.12, 0.58, 0.27, 2.3),
    ];
    for (scale, tilt, roll, speed, phase0) in ribbons {
        let steps = 96;
        let mut run = Vec::new();
        let mut run_front = false;
        for i in 0..=steps {
            let u = i as f32 / steps as f32;
            let angle = u * std::f32::consts::TAU + time * speed + phase0;
            let wave = (angle * 2.0 + time * 0.8 + phase0).sin() * radius * 0.07;
            let (pos, z) = ellipse_point(center, radius * scale + wave, tilt, roll, angle);
            let is_front = z >= 0.0;
            if i == 0 {
                run_front = is_front;
            }
            if is_front == run_front {
                run.push(pos);
            } else {
                if run.len() >= 2 && run_front == front {
                    painter.add(Shape::line(
                        run.clone(),
                        Stroke::new(if front { 2.4 } else { 1.5 }, with_alpha(ACCENT_SOFT, if front { 180 } else { 70 })),
                    ));
                }
                run.clear();
                run.push(pos);
                run_front = is_front;
            }
        }
        if run.len() >= 2 && run_front == front {
            painter.add(Shape::line(
                run,
                Stroke::new(if front { 2.4 } else { 1.5 }, with_alpha(ACCENT_SOFT, if front { 180 } else { 70 })),
            ));
        }
    }
}

fn paint_ticks(painter: &Painter, center: Pos2, radius: f32, mini: bool) {
    let n = if mini { 64 } else { 72 };
    let inner_major = if mini { 1.24 } else { 1.36 };
    let inner_minor = if mini { 1.26 } else { 1.38 };
    let outer_major = if mini { 1.33 } else { 1.46 };
    let outer_minor = if mini { 1.30 } else { 1.42 };
    for i in 0..n {
        let a = i as f32 / n as f32 * std::f32::consts::TAU;
        let major = i % 6 == 0;
        let inner = radius * if major { inner_major } else { inner_minor };
        let outer = radius * if major { outer_major } else { outer_minor };
        let dir = Vec2::new(a.cos(), a.sin());
        painter.line_segment(
            [center + dir * inner, center + dir * outer],
            Stroke::new(if major { 1.5 } else { 1.0 }, with_alpha(ACCENT, if major { 150 } else { 80 })),
        );
    }
    let ring_inner = if mini { 1.22 } else { 1.34 };
    let ring_outer = if mini { 1.34 } else { 1.48 };
    painter.circle_stroke(center, radius * ring_inner, Stroke::new(1.0, with_alpha(ACCENT, 55)));
    painter.circle_stroke(center, radius * ring_outer, Stroke::new(1.0, with_alpha(ACCENT, 40)));
}

fn paint_orbit(painter: &Painter, center: Pos2, radius: f32, view: &GlobeView, time: f32) {
    let _ = time;
    let tilt = if view.mini { -0.86_f32 } else { -0.38_f32 };
    let roll = if view.mini { 0.52_f32 } else { 0.18_f32 };
    let orbit_r = radius * if view.mini { 1.28 } else { 1.16 };
    let mut front = Vec::new();
    let mut back = Vec::new();
    let steps = if view.mini { 96 } else { 160 };
    for i in 0..=steps {
        let a = i as f32 / steps as f32 * std::f32::consts::TAU + view.ring_phase;
        let x = a.cos();
        let y = a.sin() * tilt.cos();
        let z = a.sin() * tilt.sin();
        let xr = x * roll.cos() - y * roll.sin();
        let yr = x * roll.sin() + y * roll.cos();
        let pos = Pos2::new(center.x + xr * orbit_r, center.y + yr * orbit_r);
        if z >= 0.0 {
            if !back.is_empty() && front.is_empty() {
                // keep runs separate
            }
            front.push(pos);
        } else {
            if !front.is_empty() {
                stroke_run(painter, &front, view.mini, true);
                front.clear();
            }
            back.push(pos);
            continue;
        }
        if z < 0.0 {
            let _ = ();
        }
    }
    if !front.is_empty() {
        stroke_run(painter, &front, view.mini, true);
    }
    // rebuild back as separate contiguous runs
    let mut run = Vec::new();
    let mut prev_back = false;
    for i in 0..=steps {
        let a = i as f32 / steps as f32 * std::f32::consts::TAU + view.ring_phase;
        let x = a.cos();
        let y = a.sin() * tilt.cos();
        let z = a.sin() * tilt.sin();
        let xr = x * roll.cos() - y * roll.sin();
        let yr = x * roll.sin() + y * roll.cos();
        let pos = Pos2::new(center.x + xr * orbit_r, center.y + yr * orbit_r);
        let is_back = z < 0.0;
        if is_back {
            run.push(pos);
            prev_back = true;
        } else if prev_back {
            stroke_run(painter, &run, view.mini, false);
            run.clear();
            prev_back = false;
        }
    }
    if !run.is_empty() {
        stroke_run(painter, &run, view.mini, false);
    }
    let _ = back;
}

fn stroke_run(painter: &Painter, pts: &[Pos2], mini: bool, front: bool) {
    if pts.len() < 2 {
        return;
    }
    let color = if front {
        with_alpha(ACCENT_SOFT, if mini { 220 } else { 190 })
    } else {
        with_alpha(ACCENT, if mini { 90 } else { 70 })
    };
    painter.add(Shape::line(
        pts.to_vec(),
        Stroke::new(if mini { 1.8 } else { 1.6 }, color),
    ));
}

fn paint_spectrum(painter: &Painter, center: Pos2, radius: f32, level: f32, time: f32) {
    let n = 64;
    let drive = level.clamp(0.0, 1.0);
    for i in 0..n {
        let a = i as f32 / n as f32 * std::f32::consts::TAU;
        // Нижнюю дугу оставляем свободной под статус и ленту.
        if a > 1.15 && a < 1.99 {
            continue;
        }
        let band = (time * 2.6 + i as f32 * 0.41).sin() * 0.5 + 0.5;
        let height = if drive < 0.04 {
            3.0 + band * 2.0
        } else {
            4.0 + drive * (10.0 + band * 20.0)
        };
        let inner = radius * 1.46;
        let outer = inner + height;
        let dir = Vec2::new(a.cos(), a.sin());
        painter.line_segment(
            [center + dir * inner, center + dir * outer],
            Stroke::new(1.8, with_alpha(ACCENT, (55.0 + drive * 150.0 + band * 30.0) as u8)),
        );
    }
}

fn voice_vertical(u: f32, level: f32) -> f32 {
    let nx = ((u - 0.5) * 2.0).clamp(-1.0, 1.0);
    let center = (1.0 - nx.abs()).powf(1.35);
    let expand = 1.0 + level * 1.45 * center;
    let compress = 1.0 - level * 0.52 * (1.0 - center);
    (expand * compress).clamp(0.34, 2.4)
}

pub fn paint_wave(
    painter: &Painter,
    rect: Rect,
    time: f32,
    level: f32,
    particle_level: f32,
    active: bool,
) {
    let live = if active { level.clamp(0.0, 1.0) } else { 0.0 };
    let delayed = if active { particle_level.clamp(0.0, 1.0) } else { 0.0 };
    let drive = if active {
        (0.22 + live * 0.90).min(1.18)
    } else {
        0.18
    };
    let cy = rect.center().y;
    let glow_n = 90;
    for g in 0..glow_n {
        let u = g as f32 / (glow_n - 1) as f32;
        let x = rect.left() + 6.0 + u * (rect.width() - 12.0);
        let env = (-((x - rect.center().x) / (rect.width() * 0.34)).powi(2)).exp();
        let v = voice_vertical(u, live);
        let y = cy + (x * 0.026 + time).sin() * 16.0 * env * drive * v;
        painter.circle_filled(
            Pos2::new(x, y),
            (5.2 + env * 2.2) * (0.72 + v * 0.28),
            Color32::from_rgba_unmultiplied(0x5C, 0xFF, 0xFF, (8.0 + env * 18.0) as u8),
        );
    }
    let n = 1400;
    for i in 0..n {
        let u = i as f32 / (n - 1) as f32;
        let rnd = hash01(i, 1.3);
        let x = rect.left() + 2.0 + u * (rect.width() - 4.0) + (rnd - 0.5) * 4.0;
        let env = (-((x - rect.center().x) / (rect.width() * 0.32)).powi(2)).exp();
        let edge = (u.min(1.0 - u) * 7.5).min(1.0);
        let ribbon_v = voice_vertical(u, live);
        let particle_v = voice_vertical(u, delayed);
        let trail = i % 5;
        let phase = match trail {
            0 => 0.0,
            1 => 0.78,
            2 => 1.42,
            3 => -0.62,
            _ => 2.10,
        };
        let amp = match trail {
            0 => 16.0,
            1 => 12.5,
            2 => 9.5,
            3 => 7.5,
            _ => 5.5,
        } * drive
            * ribbon_v;
        let base = cy + (x * 0.026 + phase + time).sin() * amp * env;
        let scatter = (hash01(i, 2.7) - 0.5)
            * (6.0 + env * 16.0)
            * (0.35 + edge * 0.65)
            * particle_v;
        let y = base + scatter;
        let size = (0.42 + hash01(i, 8.4) * 0.7 + env * 0.18) * (0.78 + particle_v * 0.22);
        let alpha = ((0.10 + env * 0.50) * (0.42 + hash01(i, 11.6) * 0.58) * (0.28 + edge * 0.72) * 255.0) as u8;
        painter.circle_filled(
            Pos2::new(x, y),
            size,
            Color32::from_rgba_unmultiplied(0xC8, 0xFF, 0xFF, alpha),
        );
    }
}

pub fn paint_sparkline(painter: &Painter, rect: Rect, values: &[f32], stroke: Color32, fill: Color32, stepped: bool) {
    let _ = fill;
    if values.len() < 2 {
        painter.line_segment(
            [Pos2::new(rect.left(), rect.center().y), Pos2::new(rect.right(), rect.center().y)],
            Stroke::new(1.4, with_alpha(stroke, 90)),
        );
        return;
    }
    let max_v = values.iter().cloned().fold(1.0_f32, f32::max).max(1.0);
    let mut pts = Vec::with_capacity(values.len() * 2);
    for (i, v) in values.iter().enumerate() {
        let x = rect.left() + i as f32 / (values.len() - 1) as f32 * rect.width();
        let y = rect.bottom() - (v / max_v).clamp(0.0, 1.0) * (rect.height() - 4.0) - 2.0;
        if stepped && i > 0 {
            let prev_y = pts.last().map(|p: &Pos2| p.y).unwrap_or(y);
            pts.push(Pos2::new(x, prev_y));
        }
        pts.push(Pos2::new(x, y));
    }
    let smooth = if stepped { pts.clone() } else { catmull(&pts, 6) };
    let mut mesh = egui::Mesh::default();
    for i in 0..smooth.len().saturating_sub(1) {
        let a = smooth[i];
        let b = smooth[i + 1];
        let base = mesh.vertices.len() as u32;
        let col = stroke.gamma_multiply(0.32);
        let low = stroke.gamma_multiply(0.03);
        mesh.colored_vertex(a, col);
        mesh.colored_vertex(b, col);
        mesh.colored_vertex(Pos2::new(b.x, rect.bottom()), low);
        mesh.colored_vertex(Pos2::new(a.x, rect.bottom()), low);
        mesh.add_triangle(base, base + 1, base + 2);
        mesh.add_triangle(base, base + 2, base + 3);
    }
    painter.add(Shape::mesh(mesh));
    painter.add(Shape::line(smooth, Stroke::new(1.8_f32, stroke)));
}

fn catmull(pts: &[Pos2], samples: usize) -> Vec<Pos2> {
    if pts.len() < 3 {
        return pts.to_vec();
    }
    let mut out = Vec::new();
    for i in 0..pts.len() - 1 {
        let p0 = pts[i.saturating_sub(1)];
        let p1 = pts[i];
        let p2 = pts[i + 1];
        let p3 = pts[(i + 2).min(pts.len() - 1)];
        for s in 0..samples {
            let t = s as f32 / samples as f32;
            let t2 = t * t;
            let t3 = t2 * t;
            let x = 0.5
                * ((2.0 * p1.x)
                    + (-p0.x + p2.x) * t
                    + (2.0 * p0.x - 5.0 * p1.x + 4.0 * p2.x - p3.x) * t2
                    + (-p0.x + 3.0 * p1.x - 3.0 * p2.x + p3.x) * t3);
            let y = 0.5
                * ((2.0 * p1.y)
                    + (-p0.y + p2.y) * t
                    + (2.0 * p0.y - 5.0 * p1.y + 4.0 * p2.y - p3.y) * t2
                    + (-p0.y + 3.0 * p1.y - 3.0 * p2.y + p3.y) * t3);
            out.push(Pos2::new(x, y));
        }
    }
    out.push(*pts.last().unwrap());
    out
}

pub fn paint_floor(painter: &Painter, rect: Rect, time: f32) {
    for i in 0..1800 {
        let u = hash01(i, 1.7);
        let v = hash01(i, 4.3);
        let depth = v.powf(1.02);
        let y0 = rect.top() + 8.0 + depth * (rect.height() - 14.0);
        let spread = 0.46 + depth * 0.58;
        let x0 = rect.center().x + (u - 0.5) * rect.width() * spread;
        let n = hash01(i, 8.1);
        // Две бегущие волны: ближние частицы качаются сильнее, дальние почти стоят.
        let swell = (x0 * 0.016 + time * 0.85 + depth * 1.7).sin();
        let chop = (x0 * 0.031 - time * 1.15 + n * 4.0).sin();
        let amp = 1.1 + depth * 3.4;
        let y = y0 + (swell * 0.72 + chop * 0.28) * amp;
        let x = x0 + (x0 * 0.012 + time * 0.62 + depth).sin() * (0.6 + depth * 1.8);
        let fade = (1.0 - ((y0 - rect.top() - rect.height() * 0.82) / (rect.height() * 0.18)).max(0.0)).max(0.40);
        let shimmer = 0.88 + 0.12 * (time * 1.4 + n * 6.0 + depth * 2.0).sin();
        let alpha = ((0.55 + depth * 0.35) * fade * (0.66 + n * 0.34) * shimmer * 180.0) as u8;
        painter.circle_filled(
            Pos2::new(x, y),
            0.55 + depth * 1.0,
            Color32::from_rgba_unmultiplied(0xB8, 0xFF, 0xFF, alpha),
        );
    }
}

/// Знак ELFIN: буква E в шестиугольнике внутри прерывистого кольца.
pub fn paint_mark(painter: &Painter, center: Pos2, diameter: f32) {
    let r = diameter * 0.46;
    let thin = (r * 0.09).clamp(1.1, 2.6);
    let at = |radius: f32, deg: f32| {
        let a = deg.to_radians();
        center + Vec2::new(a.cos(), a.sin()) * radius
    };
    let arcs: &[(f32, f32)] = if diameter < 28.0 {
        &[(-80.0, 70.0), (10.0, 70.0), (100.0, 70.0), (190.0, 70.0)]
    } else {
        &[(-112.0, 46.0), (-58.0, 14.0), (-36.0, 62.0), (34.0, 14.0), (56.0, 40.0), (104.0, 34.0), (146.0, 62.0), (216.0, 24.0)]
    };
    for &(a0, span) in arcs {
        let steps = (span / 6.0).ceil().max(2.0) as usize;
        let pts = (0..=steps).map(|i| at(r, a0 + span * i as f32 / steps as f32)).collect();
        painter.add(Shape::line(pts, Stroke::new(thin, ACCENT)));
    }
    let hex = r * 0.70;
    let corners = (0..6).map(|i| at(hex, -90.0 + 60.0 * i as f32)).collect();
    painter.add(Shape::closed_line(corners, Stroke::new((thin * 0.8).max(1.0), ACCENT.gamma_multiply(0.75))));
    let w = (r * 0.15).clamp(1.6, 4.0);
    let (left, right, half) = (center.x - hex * 0.40, center.x + hex * 0.36, hex * 0.46);
    let e = Stroke::new(w, ACCENT_SOFT);
    painter.line_segment([Pos2::new(left, center.y - half), Pos2::new(left, center.y + half)], e);
    for (y, x) in [(center.y - half, right), (center.y, center.x + hex * 0.20), (center.y + half, right)] {
        painter.line_segment([Pos2::new(left, y), Pos2::new(x, y)], e);
        painter.circle_filled(Pos2::new(left, y), w * 0.5, ACCENT_SOFT);
        painter.circle_filled(Pos2::new(x, y), w * 0.68, ACCENT_SOFT);
    }
}

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const WINDOW_TITLE: &str = concat!("ELFIN ", env!("CARGO_PKG_VERSION"));

/// Надпись ELFIN с разрядкой и номером версии под ней или справа.
pub fn paint_wordmark(painter: &Painter, left_center: Pos2, font: FontId, color: Color32, below: bool) {
    let mut job = egui::text::LayoutJob::default();
    let small = FontId::proportional((font.size * 0.66).max(11.0));
    let drop = font.size * 0.62;
    let spacing = font.size * 0.22;
    job.append("ELFIN", 0.0, egui::TextFormat { font_id: font, color, extra_letter_spacing: spacing, ..Default::default() });
    let galley = painter.layout_job(job);
    let width = galley.size().x;
    let at = if below { left_center - Vec2::new(0.0, small.size * 0.55) } else { left_center };
    let pos = Align2::LEFT_CENTER.anchor_size(at, galley.size()).min;
    painter.galley(pos, galley, color);
    let tag = if below { left_center + Vec2::new(0.0, drop) } else { left_center + Vec2::new(width + 8.0, 1.0) };
    painter.text(tag, Align2::LEFT_CENTER, VERSION, small, DIM);
}

pub fn png_rgba(bytes: &[u8]) -> (Vec<u8>, u32, u32) {
    let img = image::load_from_memory(bytes)
        .expect("иконка PNG")
        .to_rgba8();
    let (width, height) = img.dimensions();
    (img.into_raw(), width, height)
}

fn icon_family() -> FontFamily {
    FontFamily::Name("icons".into())
}

fn icon_glyph(name: &str) -> Option<char> {
    Some(match name {
        "attach" => '\u{E723}',
        "mic" => '\u{E720}',
        "mic_off" => '\u{E198}',
        "send" => '\u{E724}',
        "stop" => '\u{E71A}',
        "home" => '\u{E80F}',
        "chat" => '\u{E8BD}',
        "tasks" => '\u{E8FD}',
        "layers" => '\u{E81E}',
        "calendar" => '\u{E787}',
        "memory" => '\u{E8F1}',
        "folder" => '\u{E8B7}',
        "learn" => '\u{E7BE}',
        "cube" | "skills" => '\u{E8C3}',
        "grid" => '\u{E80A}',
        "service" => '\u{E90F}',
        "chart" => '\u{E9D2}',
        "gear" | "settings" => '\u{E713}',
        "tools" => '\u{E90F}',
        "search" => '\u{E721}',
        "volume" => '\u{E767}',
        "play" => '\u{E768}',
        "bell" => '\u{EA8F}',
        "globe" => '\u{E774}',
        "vision" => '\u{E890}',
        "expand" => '\u{E740}',
        "min" => '\u{E921}',
        "max" => '\u{E922}',
        "close" => '\u{E8BB}',
        "file" => '\u{E8A5}',
        "cpu" => '\u{E950}',
        "info" => '\u{E946}',
        "warning" => '\u{E7BA}',
        "error" => '\u{E783}',
        "check" => '\u{E930}',
        "power" => '\u{E7E8}',
        "person" => '\u{E77B}',
        "delete" => '\u{E74D}',
        "history" => '\u{E81C}',
        "nav_collapse" => '\u{E76B}',
        "nav_expand" => '\u{E76C}',
        "reply" => '\u{E97A}',
        "quote" => '\u{E8F2}',
        "copy" => '\u{E8C8}',
        "paste" => '\u{E77F}',
        "cut" => '\u{E8C6}',
        "select_all" => '\u{E8B3}',
        "image" => '\u{EB9F}',
        "restore" => '\u{E923}',
        _ => return None,
    })
}

fn paint_icon_font(painter: &Painter, rect: Rect, name: &str, color: Color32) -> bool {
    let Some(glyph) = icon_glyph(name) else {
        return false;
    };
    let family = icon_family();
    let ready = painter
        .ctx()
        .fonts(|fonts| fonts.families().iter().any(|item| item == &family));
    if !ready {
        return false;
    }
    let size = (rect.width().min(rect.height()) * 0.92).clamp(10.0, 28.0);
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        glyph.to_string(),
        FontId::new(size, family),
        color,
    );
    true
}

pub fn paint_orb_wave(painter: &Painter, center: Pos2, color: Color32) {
    let heights = [7.0_f32, 12.0, 16.0, 11.0, 8.0];
    for (i, h) in heights.iter().enumerate() {
        let x = center.x + (i as f32 - 2.0) * 4.2;
        painter.line_segment(
            [Pos2::new(x, center.y - h * 0.5), Pos2::new(x, center.y + h * 0.5)],
            Stroke::new(1.8, color),
        );
    }
}

pub fn paint_icon(painter: &Painter, rect: Rect, name: &str, color: Color32) {
    if paint_icon_font(painter, rect, name, color) {
        return;
    }
    let c = rect.center();
    let s = rect.width().min(rect.height());
    let stroke = Stroke::new((s * 0.08).clamp(1.2, 2.0), color);
    match name {
        "home" => {
            let p = [
                Pos2::new(c.x, c.y - s * 0.32),
                Pos2::new(c.x + s * 0.32, c.y - 0.02 * s),
                Pos2::new(c.x + s * 0.22, c.y - 0.02 * s),
                Pos2::new(c.x + s * 0.22, c.y + s * 0.30),
                Pos2::new(c.x - s * 0.22, c.y + s * 0.30),
                Pos2::new(c.x - s * 0.22, c.y - 0.02 * s),
                Pos2::new(c.x - s * 0.32, c.y - 0.02 * s),
            ];
            painter.add(Shape::closed_line(p.to_vec(), stroke));
        }
        "chat" => {
            painter.rect_stroke(
                Rect::from_center_size(c, Vec2::new(s * 0.62, s * 0.46)),
                4.0,
                stroke,
                egui::StrokeKind::Middle,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - s * 0.10, c.y + s * 0.23),
                    Pos2::new(c.x - s * 0.22, c.y + s * 0.36),
                ],
                stroke,
            );
        }
        "tasks" | "layers" => {
            for i in 0..3 {
                let y = c.y - s * 0.22 + i as f32 * s * 0.20;
                painter.line_segment(
                    [Pos2::new(c.x - s * 0.28, y), Pos2::new(c.x + s * 0.28, y)],
                    stroke,
                );
            }
        }
        "folder" | "memory" => {
            painter.rect_stroke(
                Rect::from_min_max(
                    Pos2::new(c.x - s * 0.32, c.y - s * 0.16),
                    Pos2::new(c.x + s * 0.32, c.y + s * 0.28),
                ),
                3.0,
                stroke,
                egui::StrokeKind::Middle,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - s * 0.32, c.y - s * 0.16),
                    Pos2::new(c.x - s * 0.08, c.y - s * 0.30),
                ],
                stroke,
            );
        }
        "calendar" => {
            painter.rect_stroke(
                Rect::from_center_size(c, Vec2::splat(s * 0.62)),
                3.0,
                stroke,
                egui::StrokeKind::Middle,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - s * 0.31, c.y - s * 0.12),
                    Pos2::new(c.x + s * 0.31, c.y - s * 0.12),
                ],
                stroke,
            );
        }
        "chart" => {
            painter.line_segment(
                [Pos2::new(c.x - s * 0.28, c.y + s * 0.26), Pos2::new(c.x - s * 0.28, c.y - s * 0.05)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(c.x, c.y + s * 0.26), Pos2::new(c.x, c.y - s * 0.22)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(c.x + s * 0.28, c.y + s * 0.26), Pos2::new(c.x + s * 0.28, c.y + s * 0.08)],
                stroke,
            );
        }
        "cube" | "grid" | "service" => {
            painter.rect_stroke(
                Rect::from_center_size(c, Vec2::splat(s * 0.52)),
                2.0,
                stroke,
                egui::StrokeKind::Middle,
            );
            painter.line_segment(
                [Pos2::new(c.x, c.y - s * 0.26), Pos2::new(c.x, c.y + s * 0.26)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(c.x - s * 0.26, c.y), Pos2::new(c.x + s * 0.26, c.y)],
                stroke,
            );
        }
        "tools" => {
            painter.circle_stroke(c, s * 0.18, stroke);
            painter.line_segment(
                [c + Vec2::new(-s * 0.22, s * 0.22), c + Vec2::new(s * 0.22, -s * 0.22)],
                stroke,
            );
        }
        "gear" | "settings" => {
            painter.circle_stroke(c, s * 0.16, stroke);
            painter.circle_stroke(c, s * 0.30, stroke);
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::TAU / 8.0;
                let d = Vec2::new(a.cos(), a.sin());
                painter.line_segment([c + d * s * 0.30, c + d * s * 0.40], stroke);
            }
        }
        "bell" => {
            painter.circle_stroke(c + Vec2::new(0.0, -s * 0.02), s * 0.22, stroke);
            painter.line_segment(
                [Pos2::new(c.x - s * 0.22, c.y + s * 0.16), Pos2::new(c.x + s * 0.22, c.y + s * 0.16)],
                stroke,
            );
        }
        "globe" => {
            painter.circle_stroke(c, s * 0.32, stroke);
            painter.circle_stroke(c, s * 0.16, Stroke::new(stroke.width, with_alpha(color, 160)));
        }
        "expand" => {
            painter.line_segment(
                [Pos2::new(c.x - s * 0.22, c.y - s * 0.08), Pos2::new(c.x - s * 0.22, c.y - s * 0.26)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(c.x - s * 0.22, c.y - s * 0.26), Pos2::new(c.x - s * 0.04, c.y - s * 0.26)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(c.x + s * 0.22, c.y + s * 0.08), Pos2::new(c.x + s * 0.22, c.y + s * 0.26)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(c.x + s * 0.22, c.y + s * 0.26), Pos2::new(c.x + s * 0.04, c.y + s * 0.26)],
                stroke,
            );
        }
        "attach" => {
            let rot = |x: f32, y: f32| {
                let a = -0.55_f32;
                Pos2::new(
                    c.x + x * a.cos() - y * a.sin(),
                    c.y + x * a.sin() + y * a.cos(),
                )
            };
            let mut outer = Vec::new();
            for i in 0..=18 {
                let t = std::f32::consts::PI + i as f32 / 18.0 * std::f32::consts::PI;
                outer.push(rot(t.cos() * s * 0.20, -s * 0.10 + t.sin() * s * 0.18));
            }
            outer.push(rot(s * 0.20, s * 0.28));
            for i in 0..=18 {
                let t = i as f32 / 18.0 * std::f32::consts::PI;
                outer.push(rot(s * 0.20 - s * 0.40 + t.cos() * s * 0.20, s * 0.28 + t.sin() * s * 0.16));
            }
            outer.push(rot(-s * 0.20, -s * 0.02));
            painter.add(Shape::line(outer, stroke));
            let mut inner = Vec::new();
            for i in 0..=14 {
                let t = std::f32::consts::PI + i as f32 / 14.0 * std::f32::consts::PI;
                inner.push(rot(t.cos() * s * 0.09, -s * 0.04 + t.sin() * s * 0.10));
            }
            inner.push(rot(s * 0.09, s * 0.16));
            painter.add(Shape::line(inner, stroke));
        }
        "mic" => {
            painter.rect_stroke(
                Rect::from_center_size(c + Vec2::new(0.0, -s * 0.06), Vec2::new(s * 0.22, s * 0.36)),
                6.0,
                stroke,
                egui::StrokeKind::Middle,
            );
            painter.circle_stroke(c + Vec2::new(0.0, s * 0.04), s * 0.22, stroke);
            painter.line_segment(
                [Pos2::new(c.x, c.y + s * 0.26), Pos2::new(c.x, c.y + s * 0.36)],
                stroke,
            );
        }
        "mic_off" => {
            paint_icon(painter, rect, "mic", color);
            painter.line_segment(
                [Pos2::new(c.x - s * 0.28, c.y + s * 0.28), Pos2::new(c.x + s * 0.28, c.y - s * 0.28)],
                Stroke::new(stroke.width, ERR),
            );
        }
        "send" => {
            let p = [
                Pos2::new(c.x - s * 0.28, c.y - s * 0.22),
                Pos2::new(c.x + s * 0.30, c.y),
                Pos2::new(c.x - s * 0.28, c.y + s * 0.22),
                Pos2::new(c.x - s * 0.12, c.y),
            ];
            painter.add(Shape::convex_polygon(p.to_vec(), color, Stroke::NONE));
        }
        "min" => {
            painter.line_segment(
                [Pos2::new(c.x - s * 0.22, c.y), Pos2::new(c.x + s * 0.22, c.y)],
                stroke,
            );
        }
        "max" | "restore" => {
            painter.rect_stroke(
                Rect::from_center_size(c, Vec2::splat(s * 0.36)),
                1.0,
                stroke,
                egui::StrokeKind::Middle,
            );
        }
        "close" => {
            painter.line_segment(
                [Pos2::new(c.x - s * 0.20, c.y - s * 0.20), Pos2::new(c.x + s * 0.20, c.y + s * 0.20)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(c.x + s * 0.20, c.y - s * 0.20), Pos2::new(c.x - s * 0.20, c.y + s * 0.20)],
                stroke,
            );
        }
        "cpu" | "ram" | "gpu" | "vram" | "file" => {
            painter.rect_stroke(
                Rect::from_center_size(c, Vec2::splat(s * 0.50)),
                2.0,
                stroke,
                egui::StrokeKind::Middle,
            );
        }
        _ => {
            painter.circle_stroke(c, s * 0.28, stroke);
        }
    }
}

pub fn tray_icon_rgba(size: u32) -> Vec<u8> {
    let (rgba, width, height) = png_rgba(include_bytes!("../assets/elfin-tray-32.png"));
    if width == size && height == size {
        return rgba;
    }
    let img = image::RgbaImage::from_raw(width, height, rgba).expect("tray icon");
    image::imageops::resize(&img, size, size, image::imageops::FilterType::Lanczos3).into_raw()
}

fn hash01(i: i32, k: f32) -> f32 {
    let x = ((i as f32) * 12.9898 + k * 78.233).sin() * 43758.5453;
    x - x.floor()
}
