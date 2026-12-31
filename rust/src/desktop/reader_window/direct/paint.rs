//! Per-pixel-alpha decoration only. Text, OCR, and the original image are not
//! input to these drawing routines. All coordinates are absolute screen pixels.
use super::Rect;
use super::geometry::{Button, Hit, Layout, Point};
use super::state::State;
use crate::desktop::labels::Caption;
use crate::desktop::{Dib, chrome};
use windows_sys::Win32::Graphics::Gdi::DT_CENTER;

struct Pen<'a> {
    area: Rect,
    bits: &'a mut [u32],
}
impl<'a> Pen<'a> {
    fn new(dib: &'a mut Dib, area: Rect) -> Self {
        debug_assert_eq!((dib.w, dib.h), (area.w, area.h));
        let bits = dib.pixels_mut();
        bits.fill(0);
        Self { area, bits }
    }
    fn coverage(&mut self, r: Rect, color: u32, opacity: u8, mask: impl Fn(f32, f32) -> f32) {
        let r = self.area.intersect(r);
        let src = (color | 0xff000000).to_le_bytes();
        for y in r.y..r.bottom() {
            let start = ((y - self.area.y) * self.area.w - self.area.x) as i64;
            for x in r.x..r.right() {
                let a = (mask(x as f32 + 0.5, y as f32 + 0.5).clamp(0., 1.) * opacity as f32)
                    .round() as u32;
                if a == 0 {
                    continue;
                }
                let bit = &mut self.bits[(start + i64::from(x)) as usize];
                if a == 255 {
                    *bit = u32::from_le_bytes(src);
                } else {
                    let old = bit.to_le_bytes();
                    *bit = u32::from_le_bytes(std::array::from_fn(|i| {
                        ((u32::from(old[i]) * (255 - a) + u32::from(src[i]) * a + 127) / 255) as u8
                    }));
                }
            }
        }
    }
    fn fill(&mut self, r: Rect, color: u32, alpha: u8) {
        self.coverage(r, color, alpha, |_, _| 1.)
    }
    fn rounded(&mut self, r: Rect, radius: i32, color: u32, alpha: u8) {
        if r.area() <= 0 {
            return;
        }
        let c = (r.x as f32 + r.w as f32 / 2., r.y as f32 + r.h as f32 / 2.);
        let radius = (radius as f32).min(r.w.min(r.h) as f32 * 0.5);
        self.coverage(r, color, alpha, |x, y| {
            let a = ((x - c.0).abs() - r.w as f32 * 0.5 + radius).max(0.);
            let b = ((y - c.1).abs() - r.h as f32 * 0.5 + radius).max(0.);
            radius + 0.5 - (a * a + b * b).sqrt()
        });
    }
    fn stroke(&mut self, r: Rect, w: i32, color: u32, opacity: u8) {
        if r.w <= 0 || r.h <= 0 {
            return;
        }
        let w = w.max(1);
        self.fill(Rect::new(r.x, r.y, r.w, w), color, opacity);
        self.fill(Rect::new(r.x, r.bottom() - w, r.w, w), color, opacity);
        self.fill(
            Rect::new(r.x, r.y + w, w, (r.h - w * 2).max(0)),
            color,
            opacity,
        );
        self.fill(
            Rect::new(r.right() - w, r.y + w, w, (r.h - w * 2).max(0)),
            color,
            opacity,
        );
    }
    fn dash(&mut self, p: Point, w: i32, unit: i32, color: u32) {
        for i in (0..w).step_by((unit * 2) as usize) {
            self.fill(Rect::new(p.0 + i, p.1, (w - i).min(unit), 1), color, 245);
        }
    }
    fn rule(&mut self, from: Point, to: Point, width: f32, color: u32) {
        let (x, y) = (from.0 as f32 + 0.5, from.1 as f32 + 0.5);
        let (dx, dy) = ((to.0 - from.0) as f32, (to.1 - from.1) as f32);
        let r = width * 0.5;
        let pad = r.ceil() as i32 + 1;
        let bounds = Rect::new(
            from.0.min(to.0),
            from.1.min(to.1),
            dx.abs() as i32 + 1,
            dy.abs() as i32 + 1,
        )
        .pad(pad, pad);
        self.coverage(bounds, color, 255, |a, b| {
            let t = (((a - x) * dx + (b - y) * dy) / (dx * dx + dy * dy).max(0.01)).clamp(0., 1.);
            let (u, v) = (a - x - t * dx, b - y - t * dy);
            r + 0.5 - (u * u + v * v).sqrt()
        })
    }
    fn clear(&mut self, rect: Rect) {
        let r = self.area.intersect(rect);
        if r.w <= 0 {
            return;
        }
        for y in r.y..r.bottom() {
            let i = ((y - self.area.y) * self.area.w + (r.x - self.area.x)) as usize;
            self.bits[i..i + r.w as usize].fill(0);
        }
    }
}

pub(super) fn outline(dib: &mut Dib, l: Layout, state: &State) {
    let mut p = Pen::new(dib, l.canvas);
    let px = |n| l.display.px(n);
    let source = l.source;
    let tone = chrome::current();
    let accent = if state.flashing() {
        tone.strong
    } else {
        tone.accent
    };
    p.stroke(source.pad(px(2), px(2)), 1, tone.frame, 112);
    for (i, line) in state.frame.lines.iter().enumerate() {
        let r = line.area.shifted(source.x, source.y);
        if i != state.selected() {
            p.stroke(
                r.pad(px(2), px(2)),
                1,
                if line.enabled {
                    tone.accent
                } else {
                    tone.subtle
                },
                74,
            )
        }
        if i != state.selected() && state.hover != Hit::Label(i) && state.icon_selection.is_none() {
            continue;
        }
        for &(start, _) in line.ranges.iter().skip(1) {
            if let Some(cell) = line.cells.get(start) {
                let x = source.x + cell.x;
                p.fill(
                    Rect::new(x, r.y - px(5), px(1).max(1), px(4)),
                    tone.accent,
                    215,
                );
                p.fill(
                    Rect::new(x, r.bottom() + 1, px(1).max(1), px(4)),
                    tone.accent,
                    215,
                );
            }
        }
        for icon in &line.icons {
            p.stroke(
                icon.shifted(source.x, source.y).pad(px(2), px(2)),
                1,
                tone.marker,
                160,
            );
        }
    }
    if let Some(r) = state.icon_selection {
        for &icon in state
            .frame
            .lines
            .iter()
            .flat_map(|l| l.icons.iter())
            .filter(|&&b| r.intersect(b).area() * 2 >= b.area())
        {
            p.stroke(
                icon.shifted(source.x, source.y).pad(px(3), px(3)),
                px(2),
                tone.marker,
                250,
            );
        }
    }
    if let Hit::Label(i) = state.hover
        && i != state.selected()
        && state.held().is_none()
        && let Some(line) = state.frame.lines.get(i)
    {
        let r = line.area.shifted(source.x, source.y).pad(px(2), px(2));
        p.stroke(
            r,
            1,
            if line.enabled {
                tone.accent
            } else {
                tone.subtle
            },
            218,
        );
    }
    if let Some(row) = l.selected {
        let edge = row.pad(px(3), px(3));
        if state.reading() {
            if state.flashing() {
                p.stroke(edge.pad(px(1), px(1)), px(2), tone.accent, 90);
            }
            p.stroke(edge, px(2), accent, 255);
        } else {
            p.dash((edge.x, edge.y), edge.w, px(4), tone.subtle);
            p.dash((edge.x, edge.bottom() - 1), edge.w, px(4), tone.subtle);
            for x in [edge.x, edge.right() - 1] {
                p.fill(Rect::new(x, edge.y, 1, edge.h), tone.subtle, 225);
            }
        }
        if let Some(area) = l.span {
            let color = if state.segment().is_some_and(|s| s.transparent) {
                tone.marker
            } else {
                tone.accent
            };
            let h = px(4);
            p.rounded(
                Rect::new(area.x, edge.y - h / 2, area.w, h),
                px(2),
                color,
                255,
            );
            p.rounded(
                Rect::new(area.x, edge.bottom() - 1, area.w, h),
                px(2),
                color,
                255,
            );
            for x in [area.x, area.right() - 1] {
                p.fill(Rect::new(x, edge.y - h / 2, 1, h + px(2)), color, 255);
                p.fill(
                    Rect::new(x, edge.bottom() - 1, h / 2, h + px(2)),
                    color,
                    255,
                );
            }
        }
    }
    for g in l.grips.iter().flatten() {
        let hot = state.hover == g.hit || state.held() == Some(g.hit);
        let color = if hot { tone.yellow } else { tone.accent };
        let symbol = if hot {
            chrome::LIGHT.strong
        } else {
            tone.on_accent
        };
        let mark = g.mark;
        let radius = if g.hit == Hit::Move { mark.w } else { px(3) };
        p.rounded(mark.pad(px(1), px(1)), radius + px(1), tone.paper, 255);
        p.rounded(mark, radius, color, 255);
        let (x, y) = mark.center();
        match g.hit {
            Hit::Move => {
                let r = px(2);
                p.rounded(Rect::new(x - r, y - r, 2 * r, 2 * r), r, symbol, 255);
            }
            Hit::Stretch => {
                p.rule((x - px(2), y), (x + px(2), y), px(1) as f32, symbol);
            }
            _ if mark.w > mark.h => p.fill(Rect::new(x - px(3), y, px(6), 1), symbol, 225),
            _ => p.fill(Rect::new(x, y - px(3), 1, px(6)), symbol, 225),
        }
    }
    // Any visual that would touch body pixels loses to the text. In
    // particular a handle may not tint the preceding or following row.
    for line in &state.frame.lines {
        p.clear(line.area.shifted(source.x, source.y));
    }
}

#[derive(Debug)]
struct Label {
    rect: Rect,
    value: String,
    size: i32,
    bold: bool,
    color: u32,
}
fn labels(dib: &mut Dib, labels: &[Label]) {
    let stride = dib.w;
    let bits = dib.pixels_mut();
    for label in labels {
        Caption {
            text: &label.value,
            size: label.size,
            bold: label.bold,
            ink: label.color,
            align: DT_CENTER,
        }
        .draw(bits, stride, label.rect);
    }
}

fn title(button: Button, state: &State) -> String {
    let span = state.segment();
    let line = state.frame.lines.get(state.selected());
    if let Some(group) = state.icon_selection {
        match button {
            Button::Row => return "回到行".into(),
            Button::Value => {
                let count = state
                    .frame
                    .lines
                    .iter()
                    .flat_map(|l| l.icons.iter())
                    .filter(|&&r| group.intersect(r).area() * 2 >= r.area())
                    .count();
                return format!("{count} 图标");
            }
            Button::Visibility => return "解除分组".into(),
            _ => {}
        }
    }
    match button {
        Button::Row => {
            if let Some(s) = span {
                format!("选 {} 字", s.end - s.start)
            } else if line.is_some() {
                format!("第 {} 行", state.selected() + 1)
            } else {
                "无行".to_owned()
            }
        }
        Button::Value => {
            if state.selection.is_some_and(|s| s.mixed(&state.frame)) {
                "混合".to_owned()
            } else if let Some(s) = span {
                format!("{}%", s.percent)
            } else if !state.reading() {
                "—".to_owned()
            } else if let Some(l) = line {
                if l.limit > 0 && l.limit != l.count {
                    format!("{}/{}", l.count, l.limit)
                } else {
                    format!("{} 字", l.count)
                }
            } else {
                "—".to_owned()
            }
        }
        Button::Visibility => if let Some(s) = span {
            if s.transparent {
                "恢复覆盖"
            } else {
                "显示原文"
            }
        } else if state.reading() {
            "显示原文"
        } else {
            "覆盖本行"
        }
        .to_owned(),
        Button::All => if state.all() { "全不选" } else { "全选" }.to_owned(),
        Button::Undo => "撤销".to_owned(),
        Button::Reset => "重置".to_owned(),
        Button::Cancel => "取消".to_owned(),
        Button::Done => "完成".to_owned(),
        _ => String::new(),
    }
}

pub(super) fn strip(dib: &mut Dib, l: Layout, state: &State) {
    let strip = l.strip;
    let mut p = Pen::new(dib, strip.frame);
    let px = |n| strip.px(n);
    let tone = chrome::current();
    let body = strip.frame.pad(-px(4), -px(4));
    let margin = px(3).max(1);
    p.rounded(
        body.pad(margin, margin).shifted(0, 1),
        px(10) + margin,
        chrome::SHADOW,
        12,
    );
    p.rounded(body.pad(1, 1).shifted(0, 1), px(10) + 1, chrome::SHADOW, 18);
    p.rounded(body, px(10), tone.edge, 255);
    p.rounded(body.pad(-1, -1), px(10) - 1, tone.paper, 255);
    let counter = strip
        .button(Button::Minus)
        .union(strip.button(Button::Plus));
    p.rounded(counter, px(6), tone.rest, 255);
    let mut words = Vec::new();
    for button in Button::ORDER {
        let r = strip.button(button);
        let hover = state.hover == Hit::Control(button);
        let down = state.held() == Some(Hit::Control(button));
        let usable = state.active(button);
        let mut color = if usable { tone.text } else { tone.faint };
        let mut heavy = false;
        let fill = match button {
            Button::Done => {
                color = tone.on_accent;
                heavy = true;
                Some(if down || hover {
                    tone.strong
                } else {
                    tone.accent
                })
            }
            Button::Row if !usable => {
                color = tone.subtle;
                None
            }
            Button::Value if state.flashing() && usable => {
                color = chrome::LIGHT.strong;
                heavy = true;
                Some(tone.yellow)
            }
            Button::Visibility | Button::Row if usable => {
                color = if down { tone.strong } else { tone.accent };
                Some(if hover || down {
                    tone.pressed
                } else {
                    tone.hover
                })
            }
            _ if usable && (down || hover) => {
                color = tone.strong;
                Some(if down { tone.pressed } else { tone.hover })
            }
            Button::Value if usable => {
                color = tone.accent;
                heavy = true;
                None
            }
            Button::Cancel => {
                color = tone.subtle;
                None
            }
            _ => None,
        };
        if let Some(fill) = fill {
            p.rounded(r, px(6), fill, 255);
        }
        let (x, y) = r.center();
        let pen = 1.6 * strip.dpi as f32 / 96.;
        match button {
            Button::Previous | Button::Next => {
                let d = if button == Button::Next {
                    px(2)
                } else {
                    -px(2)
                };
                p.rule((x - d, y - px(4)), (x + d, y), pen, color);
                p.rule((x + d, y), (x - d, y + px(4)), pen, color);
            }
            Button::Plus | Button::Minus => {
                p.rule((x - px(5), y), (x + px(5), y), pen, color);
                if button == Button::Plus {
                    p.rule((x, y - px(5)), (x, y + px(5)), pen, color);
                }
            }
            _ => {
                let area = r.pad(-1, -px(4)).shifted(-strip.frame.x, -strip.frame.y);
                let value = title(button, state);
                let mut size = px(14).max(8);
                if matches!(button, Button::Value | Button::Row) {
                    while size > px(11).max(8)
                        && crate::desktop::labels::width(&value, size) > area.w - px(2)
                    {
                        size -= 1;
                    }
                }
                words.push(Label {
                    rect: area,
                    value,
                    size,
                    bold: heavy,
                    color,
                });
            }
        }
    }
    labels(dib, &words);
}

pub(super) fn hint(dib: &mut Dib, dpi: i32, title: &str) {
    let shape = Rect::new(0, 0, dib.w, dib.h);
    let px = |n: i32| (n * dpi + 48) / 96;
    let mut p = Pen::new(dib, shape);
    p.rounded(shape, px(7), chrome::current().tip, 255);
    labels(
        dib,
        &[Label {
            rect: shape.pad(-px(5), -px(3)),
            value: title.to_owned(),
            size: px(13),
            bold: false,
            color: chrome::TIP_TEXT,
        }],
    );
}
