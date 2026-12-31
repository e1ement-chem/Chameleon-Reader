//! Underline discovery and reflow. A rule has its own ink and vertical
//! profile, distinct from both the letters and the grid beneath them.
use super::*;
use crate::{model::Underline, reader::Row};
use image::GrayImage;

fn contrast(a: Color, b: Color) -> u8 {
    (0..3)
        .map(|c| a[c].abs_diff(b[c]))
        .max()
        .unwrap_or_default()
}

fn ink(source: &RgbImage, rect: Rect, bg: Color) -> Color {
    let mut counts = HashMap::<Color, usize>::new();
    for x in rect.x..rect.right() {
        let p = source[(x as u32, rect.y as u32)].0;
        if p != bg {
            *counts.entry(p).or_default() += 1
        }
    }
    counts
        .into_iter()
        .max_by_key(|&(color, n)| (n, color))
        .map_or(bg, |v| v.0)
}

fn advance(l: &Line, i: usize, ch: char) -> f64 {
    let face = super::objects::style(&l.fit, i).0;
    if ch == '\u{3000}' {
        face.size
    } else {
        glyph(face, ch, 0.).advance
    }
}

struct Stripe {
    x: i32,
    end: i32,
    color: Color,
    count: i32,
    longest: i32,
}

fn stripes(src: &RgbImage, l: &Line, band: Rect, y: i32, em: i32) -> Vec<Stripe> {
    let mut out = Vec::<Stripe>::new();
    let mut x = band.x;
    while x < band.right() {
        let c = src[(x as u32, y as u32)].0;
        let left = x;
        x += 1;
        while x < band.right() && src[(x as u32, y as u32)].0 == c {
            x += 1
        }
        let count = x - left;
        if count < 3 || contrast(c, l.bg) < 8 {
            continue;
        }
        if let Some(run) = out
            .iter_mut()
            .rev()
            .take_while(|r| r.end + 2 * em >= left)
            .find(|r| r.color == c && left - r.end <= em * 4 / 5)
        {
            run.end = x;
            run.count += count;
            run.longest = run.longest.max(count);
        } else {
            out.push(Stripe {
                x: left,
                end: x,
                color: c,
                count,
                longest: count,
            })
        }
    }
    out
}

pub(super) fn intervals(src: &RgbImage, l: &Line) -> Vec<Underline> {
    let f = &l.fit;
    let n = f.positions.len();
    if n < 2 || f.face.size < 7. || f.similarity < 0.65 || !objects::flat(l) {
        return vec![];
    }
    let em = f.face.size.round().clamp(7., 128.) as i32;
    let band = Rect::new(
        f.x.floor() as i32 - em,
        f.baseline + 1,
        f.advance.ceil() as i32 + 2 * em,
        (em * 2 / 5).clamp(4, 18),
    )
    .intersect(l.zone)
    .intersect(Rect::image(src));
    if band.area() == 0 {
        return vec![];
    }
    let chars = l.text().chars().collect::<Vec<_>>();
    let mut out = Vec::<Underline>::new();
    for y in band.y..band.bottom() {
        for s in stripes(src, l, band, y, em) {
            if s.longest * 5 < 4 * em || s.count * 2 < s.end - s.x || s.end - s.x < 5 * em / 4 {
                continue;
            }
            let start = (0..n)
                .filter(|&i| !chars[i].is_whitespace())
                .min_by_key(|&i| (f.positions[i].round() as i32 - s.x).abs())
                .unwrap_or_default();
            let left = f.positions[start];
            if (s.x as f64 - left).abs() > 2.6 {
                continue;
            }
            let edge = |i: usize| {
                if i == n {
                    f.x + f.advance
                } else if chars[i].is_whitespace() || l.icons.iter().any(|icon| icon.at == i) {
                    f.positions[i - 1] + advance(l, i - 1, chars[i - 1])
                } else {
                    f.positions[i]
                }
            };
            let Some(end) = (start + 2..=n)
                .filter(|&i| !chars[i - 1].is_whitespace())
                .min_by_key(|&i| (edge(i).round() as i32 - s.end).abs())
            else {
                continue;
            };
            let right = edge(end);
            if (s.end as f64 - right).abs() > 2.6
                || l.icons.iter().any(|icon| start < icon.at && icon.at < end)
            {
                continue;
            }
            let mut x = left.floor() as i32;
            let mut stop = right.ceil() as i32;
            if s.x < x {
                x = s.x
            }
            if s.end > stop {
                stop = s.end
            }
            let rect = Rect::new(x, y, stop - x, 1).intersect(band);
            if rect.w < 2
                || [rect.x - 1, rect.right()]
                    .into_iter()
                    .any(|x| band.contains(x, y) && src[(x as u32, y as u32)].0 == s.color)
            {
                continue;
            }
            if let Some(u) = out
                .iter_mut()
                .find(|u| (u.start == start || u.end == end) && u.rect.bottom() == y)
            {
                u.start = u.start.min(start);
                u.end = u.end.max(end);
                u.rect = u.rect.union(rect);
                if contrast(s.color, l.bg) > contrast(u.color, l.bg) {
                    u.color = s.color
                }
            } else if !out.iter().any(|m| m.start < end && start < m.end) {
                out.push(Underline {
                    start,
                    end,
                    rect,
                    color: s.color,
                })
            }
        }
    }
    if out.is_empty() {
        return out;
    }
    // The bottom strokes of neighbouring Han characters can look like
    // broken underlines. Require additional ink that the measured glyphs
    // cannot account for, even when a border detector masked the rule.
    let mut letters = RgbImage::from_pixel(band.w as u32, band.h as u32, Rgb(l.bg));
    objects::letters(&mut letters, l, band);
    out.retain(|u| {
        let rect = u.rect;
        if rect.h > (em / 4).clamp(2, 8) {
            return false;
        }
        let extra = (rect.x..rect.right())
            .filter(|&x| {
                (rect.y..rect.bottom()).any(|y| {
                    let observed = src[(x as u32, y as u32)].0;
                    let predicted = letters[((x - band.x) as u32, (y - band.y) as u32)].0;
                    contrast(observed, l.bg) > contrast(predicted, l.bg).saturating_add(4)
                })
            })
            .count();
        extra * 3 >= rect.w as usize
    });
    for u in &mut out {
        let text = f
            .runs
            .iter()
            .find(|r| r.start <= u.start && u.start < r.end)
            .map_or(f.foreground, |r| r.lut[255]);
        if contrast(tint(l.bg, text, coverage(l.bg, text, u.color)), u.color) <= 2 {
            u.color = text
        }
    }
    out.sort_by_key(|u| u.start);
    out
}

pub(super) fn detect(src: &RgbImage, l: &mut Line, grid: &mut GrayImage) {
    let intervals = intervals(src, l);
    if intervals.is_empty() {
        return;
    }
    l.underlines = intervals;
    for u in &l.underlines {
        // A space immediately after a link belongs to the following plain
        // run. Treat it as such instead of exposing an empty style island.
        let run = l
            .fit
            .runs
            .iter()
            .position(|r| r.end == u.end + 1 && r.start < u.end);
        if let Some(i) = run
            && l.fit.runs.get(i + 1).is_some_and(|s| s.start == u.end + 1)
            && l.text().chars().nth(u.end).is_some_and(char::is_whitespace)
        {
            l.fit.runs[i].end = u.end;
            l.fit.runs[i + 1].start = u.end;
        }
        for y in u.rect.y..u.rect.bottom() {
            for x in u.rect.x..u.rect.right() {
                grid[(x as u32, y as u32)].0 = [0];
            }
        }
    }
    objects::score(src, l);
}

pub(crate) fn erase(image: &mut RgbImage, l: &Line) {
    for u in &l.underlines {
        let b = u.rect.intersect(Rect::image(image));
        for y in b.y..b.bottom() {
            for x in b.x..b.right() {
                image[(x as u32, y as u32)].0 = l.bg
            }
        }
    }
}

fn tint(bg: Color, ink: Color, coverage: f64) -> Color {
    std::array::from_fn(|c| {
        (bg[c] as f64 + (ink[c] as f64 - bg[c] as f64) * coverage)
            .round()
            .clamp(0., 255.) as u8
    })
}

fn coverage(bg: Color, ink: Color, observed: Color) -> f64 {
    let c = (0..3).max_by_key(|&c| bg[c].abs_diff(ink[c])).unwrap();
    if bg[c] == ink[c] {
        1.
    } else {
        ((observed[c] as f64 - bg[c] as f64) / (ink[c] as f64 - bg[c] as f64)).clamp(0., 1.)
    }
}

/// Paint only visible ranges. Measured RGB per stripe models fractional
/// pixel thickness at high DPI. New text always supplies the horizontal
/// extent and the positions of descenders that interrupt the decoration.
pub(crate) fn render(
    src: &RgbImage,
    image: &mut RgbImage,
    area: Rect,
    l: &Line,
    replacement: Option<&Row>,
    grid: Option<&GrayImage>,
    after_text: bool,
) {
    let t = &l.tune;
    if l.underlines.is_empty()
        && (replacement.is_none() || !t.styles.iter().any(|s| s.underline == Some(true)))
    {
        return;
    }
    let f = &l.fit;
    let pens = replacement.map_or(&f.positions, |r| &r.positions);
    let chars = replacement
        .map_or(l.text(), |r| &r.text)
        .chars()
        .collect::<Vec<_>>();
    let n = pens.len().min(chars.len());
    let mut edges = vec![0, n];
    edges.extend(l.icons.iter().map(|i| i.at.min(n)));
    for u in &l.underlines {
        edges.extend([u.start.min(n), u.end.min(n)])
    }
    if replacement.is_some() {
        for s in &t.styles {
            if s.underline.is_some() || s.color.is_some() {
                edges.extend([s.start.min(n), s.end.min(n)])
            }
        }
    }
    edges.sort_unstable();
    edges.dedup();
    for pair in edges.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        let rule = l
            .underlines
            .iter()
            .find(|u| u.start <= start && start < u.end);
        let edit =
            replacement.and_then(|_| t.styles.iter().find(|s| s.start <= start && start < s.end));
        if !edit.and_then(|s| s.underline).unwrap_or(rule.is_some()) {
            continue;
        }
        let style = f.runs.iter().find(|r| r.start <= start && start < r.end);
        let color = edit
            .and_then(|s| s.color)
            .or_else(|| replacement.and(t.color));
        let size = edit
            .and_then(|s| s.size)
            .filter(|v| v.is_finite() && *v > 0.)
            .or_else(|| (t.size > 0. && replacement.is_some()).then_some(t.size))
            .unwrap_or_else(|| style.map_or(f.face.size, |s| s.face.size))
            .clamp(1., 256.);
        let offset = rule.map_or((size / 8.).round().max(1.) as i32, |u| {
            u.rect.y - f.baseline
        });
        let top = replacement.map_or(f.baseline, |r| r.baseline) + offset;
        let h = rule.map_or((size / 16.).round().max(1.) as i32, |u| u.rect.h);
        let fg = rule.map_or_else(|| style.map_or(f.foreground, |s| s.lut[255]), |u| u.color);
        let left = pens[start];
        let mut right = if end == n {
            replacement.map_or(f.x + f.advance, |r| r.positions[0] + r.width)
        } else {
            pens[end]
        };
        if end < n && (chars[end].is_whitespace() || l.icons.iter().any(|icon| icon.at == end)) {
            right = right.min(
                pens[end - 1]
                    + crate::reader::cell_advance(l, replacement, end - 1, chars[end - 1]),
            );
        }
        if right <= left {
            continue;
        }
        let x0 = left.floor() as i32;
        let x1 = right.ceil() as i32;
        let rect = Rect::new(x0, top, x1 - x0, h).intersect(area);
        if rect.area() == 0 {
            continue;
        }
        let skip = chars[start..end].iter().any(char::is_ascii_alphabetic)
            && rule.is_some_and(|u| {
                let r = u.rect;
                (r.x + 1..r.right() - 1).any(|x| src[(x as _, r.y as _)].0 == l.bg)
            });
        if skip != after_text {
            continue;
        }
        let mut blocked = vec![false; rect.w as usize];
        if skip {
            for x in rect.x..rect.right() {
                for y in rect.y..rect.bottom() {
                    let p = image[((x - area.x) as _, (y - area.y) as _)].0;
                    if contrast(p, l.bg) > 40 {
                        let pad = (size / 9.).round().max(1.) as i32;
                        for col in (x - pad).max(rect.x)..=(x + pad).min(rect.right() - 1) {
                            blocked[(col - rect.x) as usize] = true
                        }
                    }
                }
            }
        }
        for y in rect.y..rect.bottom() {
            let shade = rule.map_or(fg, |u| {
                ink(
                    src,
                    Rect::new(u.rect.x, u.rect.y + y - top, u.rect.w, 1),
                    l.bg,
                )
            });
            let stripe = color.map_or(shade, |target| {
                tint(l.bg, target, coverage(l.bg, fg, shade))
            });
            for x in rect.x..rect.right() {
                let pos = ((x - area.x) as u32, (y - area.y) as u32);
                if blocked[(x - rect.x) as usize] || grid.is_some_and(|g| g[pos][0] != 0) {
                    continue;
                }
                let width = (right.min(x as f64 + 1.) - left.max(x as f64)).clamp(0., 1.);
                let paint = if width == 1. {
                    stripe
                } else {
                    tint(
                        l.bg,
                        color.unwrap_or(fg),
                        coverage(l.bg, fg, shade).min(width),
                    )
                };
                image[pos].0 = paint;
            }
        }
    }
}
