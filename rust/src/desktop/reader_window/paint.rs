//! Small, antialiased vector controls. A per-pixel-alpha DIB keeps corners and
//! glyph strokes smooth at fractional scaling without an icon-font dependency.
use super::super::Dib;
use super::{
    Rect,
    toolbar::{Layout, Strip},
};
use crate::desktop::{chrome, labels::Caption};
use windows_sys::Win32::Graphics::Gdi::DT_CENTER;

type Color = u32;
type Point = (f32, f32);
struct Canvas<'a> {
    w: i32,
    h: i32,
    pixels: &'a mut [u32],
}
impl<'a> Canvas<'a> {
    fn new(dib: &'a mut Dib) -> Self {
        let c = Self {
            w: dib.w,
            h: dib.h,
            pixels: dib.pixels_mut(),
        };
        c.pixels.fill(0);
        c
    }
    // All values remain premultiplied BGRA for UpdateLayeredWindow.
    fn shape(&mut self, rect: Rect, c: Color, dist: impl Fn(f32, f32) -> f32) {
        let b = rect.intersect(Rect::new(0, 0, self.w, self.h));
        let [_, r, g, blue] = c.to_be_bytes();
        for y in b.y..b.bottom() {
            for x in b.x..b.right() {
                let d = dist(x as f32 + 0.5, y as f32 + 0.5);
                if d >= 0.5 {
                    continue;
                }
                let a = ((0.5 - d).min(1.) * 255.).round() as u32;
                let p = &mut self.pixels[(y * self.w + x) as usize];
                let old = p.to_le_bytes();
                let new = [blue, g, r, 255];
                *p = u32::from_le_bytes(std::array::from_fn(|k| {
                    ((u32::from(new[k]) * a + u32::from(old[k]) * (255 - a) + 127) / 255) as u8
                }));
            }
        }
    }
    fn round(&mut self, r: Rect, radius: f32, c: Color) {
        let (u, v) = (r.w as f32 / 2., r.h as f32 / 2.);
        let radius = radius.min(u).min(v);
        self.shape(r, c, |x, y| {
            let dx = (x - r.x as f32 - u).abs() - u + radius;
            let dy = (y - r.y as f32 - v).abs() - v + radius;
            dx.max(dy).min(0.) + (dx.max(0.).powi(2) + dy.max(0.).powi(2)).sqrt() - radius
        });
    }
    fn panel(&mut self, radius: f32) {
        let frame = Rect::new(0, 0, self.w, self.h);
        let tone = chrome::current();
        self.round(frame, radius, tone.edge);
        self.round(frame.pad(-1, -1), radius - 1., tone.paper);
    }
}

struct Pen<'a, 'b> {
    canvas: &'a mut Canvas<'b>,
    center: Point,
    scale: f32,
    color: Color,
}
impl Pen<'_, '_> {
    fn line(&mut self, start: Point, end: Point, width: f32) {
        let (x, y) = (
            self.center.0 + start.0 * self.scale,
            self.center.1 + start.1 * self.scale,
        );
        let (dx, dy) = (
            (end.0 - start.0) * self.scale,
            (end.1 - start.1) * self.scale,
        );
        let len2 = (dx * dx + dy * dy).max(0.00001);
        let radius = width * self.scale * 0.5;
        let px = (x.min(x + dx) - radius - 1.).floor() as i32;
        let py = (y.min(y + dy) - radius - 1.).floor() as i32;
        let area = Rect::new(
            px,
            py,
            (dx.abs() + 2. * radius + 3.).ceil() as i32,
            (dy.abs() + 2. * radius + 3.).ceil() as i32,
        );
        self.canvas.shape(area, self.color, |u, v| {
            let t = (((u - x) * dx + (v - y) * dy) / len2).clamp(0., 1.);
            ((u - x - dx * t).powi(2) + (v - y - dy * t).powi(2)).sqrt() - radius
        });
    }
    fn path(&mut self, coords: &[Point], width: f32) {
        for p in coords.windows(2) {
            self.line(p[0], p[1], width)
        }
    }
    fn ring(&mut self, radius: f32, weight: f32) {
        // One distance field per ring. Adjacent short strokes would overprint
        // shared endpoints, adding dark notches at fractional DPI.
        let (x, y) = self.center;
        let r = radius * self.scale;
        let half = weight * self.scale * 0.5;
        let extent = (r + half + 1.).ceil() as i32;
        self.canvas.shape(
            Rect::new(x as i32 - extent, y as i32 - extent, extent * 2, extent * 2),
            self.color,
            |u, v| (((u - x).powi(2) + (v - y).powi(2)).sqrt() - r).abs() - half,
        );
    }
    fn icon(&mut self, i: usize, paused: bool, flags: [bool; 3]) {
        match i {
            0 | 1 => {
                let d = if i == 0 { -1. } else { 1. };
                self.path(&[(-2.7 * d, -5.8), (3.1 * d, 0.), (-2.7 * d, 5.8)], 2.);
            }
            2 => {
                for s in [-1., 1.] {
                    self.path(
                        &[
                            (-8.4, 0.),
                            (-6., s * 3.),
                            (-3., s * 4.9),
                            (0., s * 5.4),
                            (3., s * 4.9),
                            (6., s * 3.),
                            (8.4, 0.),
                        ],
                        1.55,
                    );
                }
                self.ring(2.3, 1.4);
                if paused {
                    self.line((-7., -7.), (7., 7.), 1.8);
                }
            }
            3 => {
                for (x, y) in [(1., 1.), (-1., 1.), (1., -1.), (-1., -1.)] {
                    self.path(
                        &[
                            (x * 8., y * 4.),
                            (x * 8., y * 7.),
                            (x * 7., y * 8.),
                            (x * 4., y * 8.),
                        ],
                        1.7,
                    );
                }
                self.ring(3.5, 1.65);
            }
            4 => {
                self.path(
                    &[
                        (-7., 6.),
                        (-6., 2.),
                        (4.5, -8.),
                        (8., -4.5),
                        (-2.5, 5.5),
                        (-7., 6.),
                    ],
                    1.5,
                );
                self.line((2., -5.5), (5.5, -2.), 1.5);
                self.line((-1., 7.), (8., 7.), 1.6);
            }
            5 if flags[0] => {
                self.line((-2.8, -4.8), (-2.8, 4.8), 2.8);
                self.line((2.8, -4.8), (2.8, 4.8), 2.8);
            }
            5 => {
                // A solid, slightly right-shifted triangle optically centers
                // the playback glyph next to its text label.
                let (x, y) = self.center;
                let scale = self.scale;
                let extent = (8. * scale).ceil() as i32 + 1;
                self.canvas.shape(
                    Rect::new(x as i32 - extent, y as i32 - extent, 2 * extent, 2 * extent),
                    self.color,
                    |px, py| {
                        let dx = px - x;
                        let dy = (py - y).abs();
                        (-3.5 * scale - dx).max((dx + dy * 1.65 - 6.5 * scale) / 1.93)
                    },
                );
            }
            6 => {
                self.ring(6.7, 1.6);
                let (x, y) = self.center;
                let r = 6.8 * self.scale;
                let edge = r.ceil() as i32 + 1;
                self.canvas.shape(
                    Rect::new(x as i32 - edge, y as i32 - edge, edge * 2, edge * 2),
                    self.color,
                    |u, v| (u - x).max(((u - x).powi(2) + (v - y).powi(2)).sqrt() - r),
                );
            }
            8 => {
                // Upright when fixed, leaning when the strip can still hide.
                let angle = |x: f32, y: f32| {
                    if flags[2] {
                        (x, y)
                    } else {
                        ((x - y) * 0.707, (x + y) * 0.707)
                    }
                };
                self.line(angle(-4.7, -6.6), angle(4.7, -6.6), 1.65);
                self.path(
                    &[
                        angle(-3.3, -6.),
                        angle(-3.3, -1.),
                        angle(-6., 2.2),
                        angle(6., 2.2),
                        angle(3.3, -1.),
                        angle(3.3, -6.),
                    ],
                    1.55,
                );
                self.line(angle(0., 2.5), angle(0., 7.8), 1.6);
                if flags[2] {
                    self.line((-2., -3.), (2., -3.), 2.2);
                }
            }
            9 => {
                for (x, y) in [(-3., -4.), (3., 4.)] {
                    self.line((-7., y), (x - 2., y), 1.6);
                    self.line((x + 2., y), (7., y), 1.6);
                    let center = self.center;
                    self.center = (center.0 + x * self.scale, center.1 + y * self.scale);
                    self.ring(2.1, 1.55);
                    self.center = center;
                }
            }
            19 => {
                self.ring(2.2, 1.6);
                self.ring(5.8, 1.5);
                for (x, y) in [(0., 1.), (0.707, 0.707), (1., 0.), (0.707, -0.707)] {
                    for d in [-1., 1.] {
                        self.line((x * d * 6., y * d * 6.), (x * d * 7.3, y * d * 7.3), 2.25);
                    }
                }
            }
            20 => {
                for d in [-1., 1.] {
                    self.path(
                        &[(-6. * d, -3. * d), (6. * d, -3. * d), (3. * d, -6. * d)],
                        1.65,
                    );
                }
            }
            21 => {
                self.path(
                    &[
                        (-5., -2.),
                        (-5., 2.),
                        (-4., 5.),
                        (-2., 7.),
                        (2., 7.),
                        (4., 5.),
                        (5., 2.),
                        (5., -2.),
                        (4., -5.),
                        (2., -7.),
                        (-2., -7.),
                        (-4., -5.),
                        (-5., -2.),
                    ],
                    1.5,
                );
                self.line((0., -4.), (0., -1.), 1.55);
                if paused {
                    self.line((-6., -7.), (6., 7.), 1.65);
                }
            }
            7 => {
                // Open pages with one shared spine.
                for d in [-1., 1.] {
                    self.path(
                        &[
                            (0., -5.),
                            (d * 3., -6.3),
                            (d * 7.5, -6.3),
                            (d * 7.5, 5.5),
                            (d * 3., 5.5),
                            (0., 6.8),
                        ],
                        1.55,
                    );
                }
                self.line((0., -5.), (0., 6.8), 1.5);
            }
            10 => {
                // The last action returns to the app rather than quitting it.
                self.path(
                    &[
                        (-6., -6.),
                        (6., -6.),
                        (7.5, -4.5),
                        (7.5, 4.5),
                        (6., 6.),
                        (-6., 6.),
                        (-7.5, 4.5),
                        (-7.5, -4.5),
                        (-6., -6.),
                    ],
                    1.55,
                );
                self.line((-2.4, -5.5), (-2.4, 5.5), 1.4);
                self.line((0.8, -2.), (4.6, -2.), 1.45);
                self.line((0.8, 1.5), (3.4, 1.5), 1.45);
            }
            11 | 12 => {
                self.line((-5.8, 0.), (5.8, 0.), 1.8);
                if i == 12 {
                    self.line((0., -5.8), (0., 5.8), 1.8)
                }
            }
            22 => {
                self.line((-5., -5.), (5., 5.), 1.7);
                self.line((5., -5.), (-5., 5.), 1.7);
            }
            13 | 14 => {
                let dir = if i == 13 { -1. } else { 1. };
                self.line((dir * 6., -6.), (dir * 6., 6.), 1.75);
                self.path(&[(-4. * dir, -5.6), (2. * dir, 0.), (-4. * dir, 5.6)], 1.8);
            }
            15 => {
                self.line((-7., 0.), (7., 0.), 1.8);
                self.path(&[(-1., -6.), (-7., 0.), (-1., 6.)], 1.8);
            }
            16 => {
                self.ring(6.9, 1.6);
                self.path(&[(0., -3.5), (0., 0.), (3., 2.)], 1.8);
            }
            17 => {
                self.center.0 -= self.scale;
                self.center.1 -= self.scale;
                self.ring(5.5, 1.7);
                self.line((4., 4.), (8., 8.), 1.7);
            }
            18 => {
                for y in [-5., 0., 5.] {
                    self.line((-4., y), (7., y), 1.5);
                    self.line((-8., y), (-7.8, y), 2.);
                }
            }
            _ => {}
        }
    }
}

pub(super) fn toolbar(
    dib: &mut Dib,
    layout: Layout,
    hot: Option<usize>,
    pressed: Option<usize>,
    paused: bool,
    flags: [bool; 3],
) {
    let s = layout.unit as f32 / 32.;
    let mut canvas = Canvas::new(dib);
    let tone = chrome::current();
    canvas.panel(10. * s);
    let stepper = match layout.mode {
        Strip::Read if layout.plain => Some((7, 9)),
        _ => None,
    };
    if let Some((a, b)) = stepper {
        canvas.round(layout.button(a).union(layout.button(b)), 7. * s, tone.rest)
    }
    let mut labels = vec![];
    for i in layout.items() {
        let b = layout.button(i);
        let enabled = !layout.disabled(i);
        let active = match (layout.mode, i) {
            (Strip::Read, 3) => flags[1],
            (Strip::Read, 11) => layout.pinned,
            (Strip::Read, 6) => layout.wheel,
            _ => false,
        };
        let busy = enabled && pressed == Some(i);
        let over = enabled && hot == Some(i);
        let resample = layout.mode == Strip::Read && i == 10;
        let color = if !enabled {
            if layout.mode == Strip::Read && i == 8 {
                tone.text
            } else {
                tone.faint
            }
        } else if busy || over || active {
            let bg = if busy || active && over {
                tone.pressed
            } else {
                tone.hover
            };
            canvas.round(b.pad(-1, -1), 6. * s, bg);
            if busy { tone.strong } else { tone.accent }
        } else if resample {
            tone.accent
        } else {
            tone.text
        };
        if layout.mode == Strip::Type && i > 0 {
            let (name, value) = layout.preview.label(i);
            let soft = if i == 6 && !layout.preview.score.is_some_and(|(_, fresh)| fresh) {
                tone.faint
            } else {
                color
            };
            let (cx, cy) = b.center();
            let pad = (10. * s).round() as i32;
            let h = if layout.vertical {
                (layout.unit * 6 / 5).min(b.h)
            } else {
                b.h
            };
            let mut body = Rect::new(b.x, cy - h / 2, b.w, h);
            if i < 6 {
                if layout.vertical {
                    labels.push((Rect::new(b.x, b.y, b.w, pad + 3), "+".into(), color));
                    labels.push((
                        Rect::new(b.x, b.bottom() - pad - 3, b.w, pad + 3),
                        "−".into(),
                        color,
                    ));
                } else {
                    let width = (pad + 5).min(b.w / 4);
                    labels.push((Rect::new(b.x, b.y, width, b.h), "−".into(), tone.subtle));
                    labels.push((
                        Rect::new(b.right() - width, b.y, width, b.h),
                        "+".into(),
                        tone.subtle,
                    ));
                    body = Rect::new(cx - b.w / 2 + width, b.y, b.w - 2 * width, b.h);
                }
            }
            labels.push((
                Rect::new(body.x, body.y, body.w, h / 2),
                name.into(),
                tone.subtle,
            ));
            labels.push((
                Rect::new(body.x, body.y + h / 2, body.w, h / 2),
                value,
                soft,
            ));
            continue;
        }
        let mut icon = match layout.mode {
            Strip::Type => 15,
            Strip::Read => [0, 1, 7, 2, 4, 20, 21, 11, 6, 12, 3, 8, 19, 10, 22][i],
            Strip::Books => [15, 13, 14, 18, 17, 7][i],
        };
        let words = match (layout.mode, i) {
            (Strip::Read, _) if layout.compact => String::new(),
            (Strip::Read, 4) if layout.plain => "Aa".into(),
            (Strip::Read, 10) => "重采样".into(),
            (Strip::Read, 5) => layout.step.label().into(),
            (Strip::Read, 8) => format!("{}%", layout.opacity),
            (Strip::Books, 3) => "目录".into(),
            (Strip::Books, 4) => "搜索".into(),
            (Strip::Books, 5) => "书架".into(),
            _ => String::new(),
        };
        let (mut x, mut y) = b.center();
        if !layout.compact
            && layout.vertical
            && layout.mode == Strip::Read
            && matches!(i, 5 | 8 | 10)
        {
            y = b.y + b.h / 3;
            labels.push((
                Rect::new(b.x, b.y + b.h / 2, b.w, b.h / 2),
                words.clone(),
                color,
            ));
        }
        if !words.is_empty() && !layout.vertical {
            let mut pos = b;
            if layout.mode == Strip::Books || layout.mode == Strip::Read && i == 5 {
                x = b.x + (14. * s).round() as i32;
                pos.x += (18. * s) as i32;
                pos.w -= (18. * s) as i32;
            } else {
                icon = 99
            }
            labels.push((pos, words, color));
        }
        let mut pen = Pen {
            canvas: &mut canvas,
            center: (x as f32, y as f32),
            scale: s,
            color,
        };
        pen.icon(
            icon,
            icon == 2 && (paused || flags[1]) || icon == 21 && !layout.wheel,
            [flags[0], flags[1], layout.pinned],
        );
        if active && i == 3 {
            let size = (6. * s).round() as i32;
            let dot = Rect::new(x + size / 2, y - size * 3 / 2, size, size);
            canvas.round(dot.pad(1, 1), size as f32, tone.strong);
            canvas.round(dot, size as f32, tone.yellow);
        }
    }
    for (rect, text, color) in labels {
        caption(
            dib,
            (if layout.mode == Strip::Type { 12 } else { 14 } * layout.unit + 16) / 33,
            rect,
            &text,
            color,
        )
    }
}
pub(super) fn hint_size(unit: i32) -> i32 {
    (13 * unit + 16) / 33
}
pub(super) fn tooltip(dib: &mut Dib, unit: i32, title: &str) {
    let s = unit as f32 / 32.;
    let box_ = Rect::new(0, 0, dib.w, dib.h);
    Canvas::new(dib).round(box_, 7. * s, chrome::current().tip);
    caption(
        dib,
        hint_size(unit),
        Rect::new(0, 0, dib.w, dib.h),
        title,
        chrome::TIP_TEXT,
    )
}
fn caption(dib: &mut Dib, size: i32, rect: Rect, title: &str, ink: Color) {
    let stride = dib.w;
    // Keep labels readable on narrow vertical rails.
    let inset = if rect.w <= size * 3 {
        (size / 9).max(1)
    } else {
        (size * 2 + 3) / 7
    };
    let mut size = size;
    while size > 8 && crate::desktop::labels::width(title, size) > rect.w - 2 * inset {
        size -= 1;
    }
    Caption {
        text: title,
        size,
        bold: false,
        ink,
        align: DT_CENTER,
    }
    .draw(dib.pixels_mut(), stride, rect.pad(-inset, -1));
}
