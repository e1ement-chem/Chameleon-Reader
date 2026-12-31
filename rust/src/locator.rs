//! Locate a saved arrangement of text in a fresh, bounded application image.
//! The template contains geometry and coarse style statistics only. A readable
//! screenshot, a title or a string of OCR text is never part of this format.
use crate::model::{Document, Line, Rect};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Mark {
    ink: Rect,
    bg: [u8; 3],
    fg: [u8; 3],
    density: u8,
}
impl Mark {
    fn new(l: &Line) -> Self {
        let mass = l.erase.as_raw().iter().filter(|&&x| x != 0).count();
        Self {
            ink: l.ink,
            bg: l.bg.map(|v| v >> 4),
            fg: l.fg.map(|v| v >> 4),
            density: ((mass * 64) / l.erase.len().max(1)).min(64) as u8,
        }
    }
    fn useful(&self) -> bool {
        self.ink.w >= self.ink.h.max(6) && self.ink.h >= 4 && self.density >= 2
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LayoutMemory {
    width: i32,
    height: i32,
    dpi: u32,
    marks: Vec<Mark>,
}
#[derive(Clone, Copy, Debug, Serialize, PartialEq)]
pub struct Located {
    pub area: Rect,
    pub score: f32,
    pub matched: usize,
    pub count: usize,
    pub ambiguous: bool,
    pub confident: bool,
}
#[derive(Clone, Copy, Debug)]
struct Candidate {
    area: Rect,
    score: f32,
    hits: usize,
    group: u64,
}
fn ratio(a: i32, b: i32) -> f32 {
    a.min(b) as f32 / a.max(b).max(1) as f32
}
fn agreement(a: [u8; 3], b: [u8; 3]) -> f32 {
    let d = (0..3).map(|k| a[k].abs_diff(b[k]) as f32).sum::<f32>() / 3.;
    (1. - d / 6.).max(0.)
}
fn scaled(x: i32, s: f32) -> i32 {
    (x as f32 * s).round() as i32
}
fn transform(r: Rect, sx: f32, sy: f32) -> Rect {
    Rect::new(
        scaled(r.x, sx),
        scaled(r.y, sy),
        scaled(r.w, sx).max(1),
        scaled(r.h, sy).max(1),
    )
}

impl LayoutMemory {
    pub fn from_document(doc: &Document, dpi: u32) -> Self {
        let mut rows: Vec<_> = doc
            .lines
            .iter()
            .map(Mark::new)
            .filter(Mark::useful)
            .collect();
        rows.sort_by_key(|m| (m.ink.y, m.ink.x));
        // Keep the first and last rows, with even coverage of long documents.
        if rows.len() > 36 {
            rows = (0..36).map(|i| rows[i * (rows.len() - 1) / 35]).collect();
        }
        Self {
            width: doc.source.width() as i32,
            height: doc.source.height() as i32,
            dpi,
            marks: rows,
        }
    }
    pub fn count(&self) -> usize {
        self.marks.len()
    }
    pub fn size(&self) -> (i32, i32) {
        (self.width, self.height)
    }
    /// Select a small set of well-distributed anchors. A one-line template
    /// is intentionally never accepted without explicit visual confirmation.
    fn anchors(&self) -> Vec<Mark> {
        let mut sorted = self.marks.clone();
        sorted.sort_by_key(|m| std::cmp::Reverse(m.ink.w));
        let mut chosen = Vec::<Mark>::new();
        for m in &sorted {
            if chosen.iter().all(|old| {
                (old.ink.center().1 - m.ink.center().1).abs() >= self.height / 8
                    || (old.ink.x - m.ink.x).abs() >= self.width / 3
            }) {
                chosen.push(*m)
            }
            if chosen.len() == 6 {
                break;
            }
        }
        if chosen.is_empty() && !sorted.is_empty() {
            chosen.push(sorted[0]);
        }
        chosen
    }
    pub fn locate(&self, bounds: Rect, lines: &[Line], prediction: Rect, dpi: u32) -> Located {
        let mut observed: Vec<_> = lines.iter().map(Mark::new).filter(Mark::useful).collect();
        observed.sort_by_key(|m| m.ink.center().1);
        let fallback = Located {
            area: prediction.intersect(bounds),
            score: 0.,
            matched: 0,
            count: self.count(),
            ambiguous: false,
            confident: false,
        };
        if self.marks.is_empty()
            || observed.is_empty()
            || self.width < 4
            || self.height < 4
            || self.marks.len() > 36
            || self.width > 65535
            || self.height > 65535
            || self.marks.iter().any(|m| {
                m.ink.w < 1
                    || m.ink.h < 1
                    || m.ink.x < 0
                    || m.ink.y < 0
                    || m.ink.x as i64 + m.ink.w as i64 > self.width as i64
                    || m.ink.y as i64 + m.ink.h as i64 > self.height as i64
            })
        {
            return fallback;
        }
        let dpi_scale = if self.dpi == 0 || dpi == 0 {
            1.
        } else {
            dpi as f32 / self.dpi as f32
        };
        let pw = prediction.w as f32 / self.width as f32;
        let ph = prediction.h as f32 / self.height as f32;
        let mut factors = vec![(dpi_scale, dpi_scale), (1., 1.), (pw, ph)];
        for scale in [
            0.6, 0.67, 0.75, 0.8, 0.875, 0.9, 1.0625, 1.1, 1.125, 1.1875, 1.2, 1.25, 1.33, 1.375,
            1.5, 1.6, 1.75, 2.,
        ] {
            factors.push((scale, scale));
        }
        let mut seen = HashSet::new();
        let mut scores = Vec::new();
        let anchors = self.anchors();
        let mut add = |r: Rect| {
            if (r.w < 4 || r.h < 4) || (r.w > bounds.w || r.h > bounds.h) {
                return;
            }
            let valid = Rect::new(
                r.x.clamp(bounds.x, bounds.right() - r.w),
                r.y.clamp(bounds.y, bounds.bottom() - r.h),
                r.w,
                r.h,
            );
            if (valid.x - r.x).abs() > 12 || (valid.y - r.y).abs() > 12 || !seen.insert(valid) {
                return;
            }
            if let Some(candidate) = self.score(valid, &observed, prediction, None) {
                scores.push(candidate)
            }
        };
        add(prediction);
        // Only row neighbourhoods enter the search, not every x/y pixel.
        // Candidate costs stay bounded even on dense spreadsheet screenshots.
        for (sx, sy) in factors {
            if !(0.5..=2.5).contains(&sx) || !(0.5..=2.5).contains(&sy) {
                continue;
            }
            let w = scaled(self.width, sx);
            let h = scaled(self.height, sy);
            if w > bounds.w || h > bounds.h {
                continue;
            }
            for old in &anchors {
                let scaled_mark = transform(old.ink, sx, sy);
                for obs in observed.iter().take(1600) {
                    let b = obs.ink;
                    if ratio(scaled_mark.h, b.h) < 0.74 || ratio(scaled_mark.w, b.w) < 0.28 {
                        continue;
                    }
                    let y = b.center().1 - scaled_mark.center().1;
                    let x = b.x - scaled_mark.x;
                    add(Rect::new(x, y, w, h));
                    // A centred or right-aligned subtitle can change in length.
                    if ratio(b.w, scaled_mark.w) > 0.55 && (b.w - scaled_mark.w).abs() > 1 {
                        add(Rect::new(b.right() - scaled_mark.right(), y, w, h));
                        add(Rect::new(b.center().0 - scaled_mark.center().0, y, w, h));
                    }
                }
            }
        }
        scores.sort_by(|a, b| b.score.total_cmp(&a.score));
        // Match text line spacing, not a preset list of zoom factors. A
        // median of sufficiently separated baselines also rejects a stray
        // icon that passed through the first detector.
        let mut improved = vec![];
        for c in scores.iter().take(12) {
            let mut pairs = vec![];
            self.score(c.area, &observed, prediction, Some(&mut pairs));
            if pairs.len() < 3 {
                continue;
            }
            let mut slopes = vec![];
            for (i, (r, b)) in pairs.iter().enumerate() {
                for (rr, bb) in &pairs[i + 1..] {
                    let d = rr.center().1 - r.center().1;
                    if d.abs() < self.height.max(16) / 4 {
                        continue;
                    }
                    slopes.push((bb.center().1 - b.center().1) as f32 / d as f32);
                }
            }
            if slopes.is_empty() {
                continue;
            }
            slopes.sort_by(f32::total_cmp);
            let sy = (slopes[slopes.len() / 2] + slopes[(slopes.len() - 1) / 2]) * 0.5;
            if !(0.5..=2.5).contains(&sy)
                || (sy * self.height as f32 - c.area.h as f32).abs() > 0.17 * c.area.h as f32
            {
                continue;
            }
            let sx = if (c.area.w as f32 / self.width as f32 - sy).abs() < sy * 0.14 {
                sy
            } else {
                c.area.w as f32 / self.width as f32
            };
            let mut xs = vec![];
            let mut ys = vec![];
            for (r, b) in pairs {
                let sp = transform(r, sx, sy);
                let left = b.x - sp.x;
                let right = b.right() - sp.right();
                xs.push(if (left - c.area.x).abs() > (right - c.area.x).abs() + 2 {
                    right
                } else {
                    left
                });
                ys.push(b.center().1 - sp.center().1);
            }
            xs.sort();
            ys.sort();
            let refined = Rect::new(
                xs[xs.len() / 2],
                ys[ys.len() / 2],
                scaled(self.width, sx),
                scaled(self.height, sy),
            );
            if refined.intersect(bounds) == refined
                && seen.insert(refined)
                && let Some(next) = self.score(refined, &observed, prediction, None)
            {
                improved.push(next);
            }
        }
        scores.extend(improved);
        scores.sort_by(|a, b| b.score.total_cmp(&a.score));
        let Some(best) = scores.first().copied() else {
            return fallback;
        };
        let tolerance = self.marks.iter().map(|m| m.ink.h).min().unwrap_or(8);
        let competing = scores.iter().skip(1).any(|other| {
            let distinct = (other.area.y - best.area.y).abs() > (tolerance * 2 / 3).max(5)
                || (other.area.x - best.area.x).abs() > tolerance.max(9)
                || ratio(other.area.w, best.area.w) < 0.83
                || ratio(other.area.h, best.area.h) < 0.85;
            distinct
                && other.group != best.group
                && other.score > best.score - 0.035
                && other.hits >= best.hits.saturating_sub(1)
        });
        // Very similar text blocks cannot be disambiguated by location alone.
        let certain = best.hits >= 3
            && best.hits * 4 >= self.count() * 3
            && best.score >= 0.775
            && !competing;
        Located {
            area: if best.score >= 0.60 {
                best.area
            } else {
                fallback.area
            },
            score: best.score,
            matched: best.hits,
            count: self.count(),
            ambiguous: competing,
            confident: certain,
        }
    }
    fn score(
        &self,
        area: Rect,
        obs: &[Mark],
        prediction: Rect,
        mut pairs: Option<&mut Vec<(Rect, Rect)>>,
    ) -> Option<Candidate> {
        let (sx, sy) = (
            area.w as f32 / self.width as f32,
            area.h as f32 / self.height as f32,
        );
        let mut used = [usize::MAX; 36];
        let mut hits = 0;
        let mut total = 0.;
        let mut clipped = false;
        for (j, old) in self.marks.iter().enumerate() {
            let r = transform(old.ink, sx, sy).shifted(area.x, area.y);
            let margin = (r.h / 2 + 2).max(5);
            let start = obs.partition_point(|m| m.ink.center().1 < r.center().1 - margin);
            let mut best = None;
            let mut high = 0.;
            for (k, other) in obs.iter().enumerate().skip(start) {
                let b = other.ink;
                if b.center().1 > r.center().1 + margin {
                    break;
                }
                if r.intersect(b).w * 3 < r.w.min(b.w)
                    || ratio(r.h, b.h) < 0.6
                    || used[..hits].contains(&k)
                {
                    continue;
                }
                let left = (b.x - r.x).abs();
                let right = (b.right() - r.right()).abs();
                let middle = (b.center().0 - r.center().0).abs();
                let dx = left.min(right + 1).min(middle + 1);
                let dy = (b.center().1 - r.center().1).abs();
                let align = (1. - dx as f32 / (r.h * 2).max(10) as f32).clamp(0., 1.);
                let vertical = (1. - dy as f32 / margin as f32).max(0.);
                if align < 0.20 || ratio(r.w, b.w) < 0.21 {
                    continue;
                }
                let density = 1. - (old.density.abs_diff(other.density) as f32 / 31.).min(1.);
                let s = 0.20 * align
                    + 0.24 * vertical
                    + 0.17 * ratio(r.h, b.h)
                    + 0.16 * ratio(r.w, b.w)
                    + 0.08 * agreement(old.bg, other.bg)
                    + 0.07 * agreement(old.fg, other.fg)
                    + 0.08 * density;
                if s > high {
                    high = s;
                    best = Some(k)
                }
            }
            if let Some(k) = best.filter(|_| high >= 0.60) {
                let b = obs[k].ink;
                if b.x < area.x - 1
                    || b.right() > area.right() + 1
                    || b.y < area.y - 1
                    || b.bottom() > area.bottom() + 1
                {
                    clipped = true
                }
                if let Some(pairs) = pairs.as_mut() {
                    pairs.push((old.ink, b))
                }
                used[hits] = k;
                hits += 1;
                total += high;
            }
            if hits + self.marks.len() - 1 - j < self.count().div_ceil(2) {
                return None;
            }
        }
        if hits == 0 {
            return None;
        }
        let p = area.intersect(prediction).area() as f32
            / area.area().max(prediction.area()).max(1) as f32;
        let coverage = hits as f32 / self.count() as f32;
        let score = (total / self.count() as f32 * 0.91 + coverage * 0.075 + p * 0.015
            - if clipped { 0.25 } else { 0. })
        .clamp(0., 1.);
        let group = used[..hits].iter().fold(1u64, |h, &id| {
            h.wrapping_mul(16777619).wrapping_add(id as u64)
        });
        Some(Candidate {
            area,
            score,
            hits,
            group,
        })
    }
}
