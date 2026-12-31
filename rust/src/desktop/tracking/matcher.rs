//! The original RGB is immutable. Manual relocation requires complete matches.
//! Scrolling uses the same marks with clipped-origin voting and revalidation.
use crate::model::Rect;
use anyhow::{Context, Result, ensure};
use image::RgbImage;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug)]
pub(super) struct NoMatch;
impl std::fmt::Display for NoMatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("未找到足够相似的完整区域，请检查遮挡或重新框选")
    }
}
impl std::error::Error for NoMatch {}

#[derive(Clone, Copy)]
pub(super) struct View<'a> {
    pub area: Rect,
    pub pixels: &'a [u32],
}
impl View<'_> {
    fn index(&self, x: i32, y: i32) -> usize {
        ((y - self.area.y) * self.area.w + x - self.area.x) as usize
    }
    pub fn at(&self, x: i32, y: i32) -> u32 {
        self.pixels[self.index(x, y)] & 0xffffff
    }
    fn patch(&self, x: i32, y: i32) -> [u32; 4] {
        let n = self.index(x, y);
        let m = n + self.area.w as usize;
        [
            self.pixels[n],
            self.pixels[n + 1],
            self.pixels[m],
            self.pixels[m + 1],
        ]
    }
}

pub(super) fn packed([r, g, b]: [u8; 3]) -> u32 {
    u32::from_le_bytes([b, g, r, 0])
}
fn grey(p: u32) -> u32 {
    ((p & 255) + ((p >> 7) & 510) + ((p >> 16) & 255)) >> 2
}
fn strength([a, b, c, d]: [u32; 4]) -> u32 {
    let [a, b, c, d] = [a, b, c, d].map(grey);
    (a.abs_diff(b) + c.abs_diff(d)).min(a.abs_diff(c) + b.abs_diff(d))
}

/// A small local shape rather than an absolute colour. Thresholding each
/// neighbourhood at its *own* midpoint preserves the index across a change
/// of brightness. The soft, signed intensity pattern is checked separately.
#[derive(Clone, Copy)]
struct Shape {
    low: u8,
    span: u8,
    samples: [u8; 16],
}

impl Shape {
    fn read(x: i32, y: i32, at: impl Fn(i32, i32) -> u32) -> Self {
        // The central 2x2 anchors the exact pixel. The ring distinguishes
        // common corners made by different letters or repeat list markers.
        let samples = [
            (0, 0),
            (1, 0),
            (0, 1),
            (1, 1),
            (-2, -1),
            (0, -1),
            (2, -1),
            (3, -1),
            (-2, 1),
            (-1, 2),
            (2, 2),
            (3, 1),
            (-2, 3),
            (0, 3),
            (2, 3),
            (3, 3),
        ]
        .map(|(dx, dy)| grey(at(x + dx, y + dy)) as u8);
        let low = *samples.iter().min().unwrap();
        let span = samples.iter().max().unwrap() - low;
        Self { low, span, samples }
    }

    fn key(&self) -> usize {
        let threshold = self.low + self.span / 2;
        self.samples
            .iter()
            .fold(0, |n, v| (n << 1) | usize::from(*v > threshold))
    }

    fn compatible(&self, other: &Self, support: Support) -> bool {
        let a = self.span as i32;
        let b = other.span as i32;
        if 3 * b < a || 3 * a < b || a * b == 0 {
            return false;
        }
        // Mean absolute error <= 1/8 of contrast. A second, softer pass
        // permits 3/16 only when the full-frame stroke test is stricter.
        let limit = match support {
            Support::Sharp => 2,
            Support::Smoothed => 3,
        } * a
            * b;
        let mut error = 0;
        for (&u, &v) in self.samples.iter().zip(&other.samples) {
            error += ((u - self.low) as i32 * b - (v - other.low) as i32 * a).abs();
            if error > limit {
                return false;
            }
        }
        true
    }
}

#[derive(Clone, Copy)]
enum Support {
    Sharp,
    Smoothed,
}

#[derive(Clone, Copy)]
struct Mark {
    x: i32,
    y: i32,
    shape: Shape,
}

pub(super) struct Template {
    image: Arc<RgbImage>,
    marks: Vec<Mark>,
    // A flat bucket table avoids a hash lookup for every screen pixel.
    lookup: Box<[u16]>,
    next: Vec<u16>,
}

impl Template {
    pub fn new(image: Arc<RgbImage>) -> Option<Self> {
        Self::with_guard(image, None)
    }
    pub(super) fn with_guard(
        image: Arc<RgbImage>,
        guard: Option<&image::GrayImage>,
    ) -> Option<Self> {
        let r = Rect::image(&image);
        if r.w < 6 || r.h < 5 || r.area() > 16_777_216 {
            return None;
        }
        let tw = ((r.w + 31) / 32).max(5);
        let th = ((r.h + 23) / 24).max(4);
        let get = |x: i32, y: i32| packed(image[(x as u32, y as u32)].0);
        let mut marks = Vec::new();
        for top in (1..r.h - 3).step_by(th as usize) {
            for left in (2..r.w - 3).step_by(tw as usize) {
                let mut best = None;
                let mut score = 24;
                for y in top..(top + th).min(r.h - 3) {
                    for x in left..(left + tw).min(r.w - 3) {
                        let patch = [get(x, y), get(x + 1, y), get(x, y + 1), get(x + 1, y + 1)];
                        let value = strength(patch);
                        if value > score {
                            if guard.is_some_and(|g| g[(x as u32, y as u32)][0] == 0) {
                                continue;
                            }
                            score = value;
                            best = Some((x, y));
                        }
                    }
                }
                if let Some((x, y)) = best {
                    marks.push(Mark {
                        x,
                        y,
                        shape: Shape::read(x, y, get),
                    });
                }
            }
        }
        if marks.len() < 5 {
            return None;
        }
        let mut lookup = vec![u16::MAX; 65536].into_boxed_slice();
        let mut next = Vec::with_capacity(marks.len());
        let mut distinct = 0;
        for (i, m) in marks.iter().enumerate() {
            let k = m.shape.key();
            if lookup[k] == u16::MAX {
                distinct += 1;
            }
            next.push(lookup[k]);
            lookup[k] = i as u16;
        }
        // A blank panel with a lone border or repeated grid intersections
        // doesn't identify a document, however closely the colours agree.
        if distinct < 4 {
            return None;
        }
        Some(Self {
            image,
            marks,
            lookup,
            next,
        })
    }

    pub fn size(&self) -> (i32, i32) {
        (self.image.width() as i32, self.image.height() as i32)
    }

    // Browser chrome and fixed panes may share a client with the scrolling
    // article. A full strip which changed relative to the page itself is
    // evidence of clipping even though the HWND's client still contains r.
    fn margins(&self, frame: View<'_>, r: Rect) -> bool {
        let drift = |x: i32, y: i32| {
            let a = packed(self.image[(x as u32, y as u32)].0);
            grey(frame.at(r.x + x, r.y + y)) as i32 - grey(a) as i32
        };
        let mut sample = [0; 117];
        for (j, d) in sample.iter_mut().enumerate() {
            let (x, y) = (j as i32 % 13, j as i32 / 13);
            *d = drift((2 * x + 1) * r.w / 26, (2 * y + 1) * r.h / 18);
        }
        let page = *sample.select_nth_unstable(58).1;
        for (dx, dy, x, y, n) in [
            (1, 0, 0, 0, r.w),
            (1, 0, 0, r.h - 1, r.w),
            (0, 1, 0, 0, r.h),
            (0, 1, r.w - 1, 0, r.h),
        ] {
            let count = n.min(111);
            let mut changed = 0;
            for i in 0..count {
                let t = (2 * i + 1) * n / (2 * count);
                if (drift(x + dx * t, y + dy * t) - page).abs() > 42 {
                    changed += 1;
                }
            }
            if changed * 10 >= 7 * count {
                return false;
            }
        }
        true
    }

    /// Require a majority of independent local shapes to support one
    /// translation exactly. Allow a few displaced components only as
    /// secondary evidence. Recheck the strokes themselves below.
    fn supported(&self, frame: View<'_>, r: Rect) -> Option<Support> {
        let get = |x, y| frame.at(r.x + x, r.y + y);
        let mut misses = Vec::new();
        let mut lost = 0;
        for m in &self.marks {
            let observed = Shape::read(m.x, m.y, get);
            if !m.shape.compatible(&observed, Support::Sharp) {
                misses.push(m);
                if !m.shape.compatible(&observed, Support::Smoothed) {
                    lost += 1;
                }
                if lost * 100 > self.marks.len() * 46 {
                    return None;
                }
            }
        }
        let mut matched = self.marks.len() - misses.len();
        let needed = (self.marks.len() * 65).div_ceil(100);
        let soft = (self.marks.len() - lost >= needed).then_some(Support::Smoothed);
        if matched * 100 < 54 * self.marks.len() {
            return soft;
        }
        for m in misses {
            if matched >= needed {
                break;
            }
            if ((m.y - 3).max(1)..=(m.y + 3).min(r.h - 4)).any(|y| {
                ((m.x - 3).max(2)..=(m.x + 3).min(r.w - 4))
                    .any(|x| m.shape.compatible(&Shape::read(x, y, get), Support::Sharp))
            }) {
                matched += 1;
            }
        }
        (matched >= needed).then_some(Support::Sharp).or(soft)
    }

    /// Cosine similarity of signed horizontal and vertical stroke edges.
    /// Whitespace adds nothing. Both new and missing edges incur a cost,
    /// and a shared horizontal divider cannot hide a different text body.
    fn strokes(&self, frame: View<'_>, r: Rect, cancel: &AtomicBool, support: Support) -> bool {
        let mut x_edge = Edges::default();
        let mut y_edge = Edges::default();
        let mut difference = 0_i64;
        let mut previous = vec![(0i32, 0i32); r.w as usize];
        let stride = r.w as usize * 3;
        for (y, row) in self.image.as_raw().chunks_exact(stride).enumerate() {
            if cancel.load(Ordering::Acquire) {
                return false;
            }
            let n = frame.index(r.x, r.y + y as i32);
            let mut left = (0i32, 0i32);
            for (x, (&pixel, rgb)) in frame.pixels[n..n + r.w as usize]
                .iter()
                .zip(row.chunks_exact(3))
                .enumerate()
            {
                let a = grey(packed([rgb[0], rgb[1], rgb[2]])) as i32;
                let b = grey(pixel) as i32;
                difference += i64::from((a - b).abs());
                if x > 0 {
                    x_edge.add(a - left.0, b - left.1);
                }
                if y > 0 {
                    y_edge.add(a - previous[x].0, b - previous[x].1);
                }
                previous[x] = (a, b);
                left = (a, b);
            }
        }
        let x = x_edge.score();
        let y = y_edge.score();
        difference <= 48 * i64::from(r.area())
            && match support {
                Support::Sharp => x.min(y) >= 0.47 && x + y >= 1.16,
                Support::Smoothed => x.min(y) >= 0.73 && x + y >= 1.56,
            }
    }

    /// Each distinctive mark votes for one physical position. Manual
    /// relocation requests only complete origins; a scrolling viewport may
    /// also include origins outside its edges.
    pub(super) fn votes(
        &self,
        frame: View<'_>,
        origins: Rect,
        cancel: &AtomicBool,
        minimum: u16,
    ) -> Result<Vec<(Rect, u16)>> {
        let (cols, rows) = (origins.w, origins.h);
        ensure!(cols > 0 && rows > 0, "不可用的区域");
        let size = cols as usize * rows as usize;
        let mut votes = Vec::<u16>::new();
        votes
            .try_reserve_exact(size)
            .context("画面过大，请重新框选")?;
        votes.resize(size, 0);
        let mut candidates = Vec::new();
        let mut examined = 0;
        for y in frame.area.y + 1..frame.area.bottom() - 3 {
            ensure!(!cancel.load(Ordering::Acquire), "重吸附已取消");
            for x in frame.area.x + 2..frame.area.right() - 3 {
                if strength(frame.patch(x, y)) < 12 {
                    continue;
                }
                let shape = Shape::read(x, y, |u, v| frame.at(u, v));
                let mut i = self.lookup[shape.key()];
                while i != u16::MAX {
                    examined += 1;
                    ensure!(
                        examined <= 12_000_000 && candidates.len() <= 20_000,
                        "画面重复过多，请重新框选"
                    );
                    let m = &self.marks[i as usize];
                    let (a, b) = (x - m.x - origins.x, y - m.y - origins.y);
                    if (0..cols).contains(&a)
                        && (0..rows).contains(&b)
                        && m.shape.compatible(&shape, Support::Smoothed)
                    {
                        let id = b as usize * cols as usize + a as usize;
                        let vote = &mut votes[id];
                        *vote = vote.saturating_add(1);
                        if *vote == minimum {
                            candidates.push(id);
                        }
                    }
                    i = self.next[i as usize];
                }
            }
        }
        let (w, h) = self.size();
        Ok(candidates
            .into_iter()
            .map(|id| {
                let x = origins.x + (id % cols as usize) as i32;
                let y = origins.y + (id / cols as usize) as i32;
                (Rect::new(x, y, w, h), votes[id])
            })
            .collect())
    }

    /// Require multiple different, independently placed glyph fragments in
    /// the visible part. A blank strip or regular grid is never sufficient.
    pub(super) fn evidence(&self, frame: View<'_>, full: Rect, clip: Rect) -> Option<usize> {
        let mut keys = [0usize; 4];
        let (mut distinct, mut good, mut possible, mut elsewhere) = (0, 0, 0, 0);
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for m in &self.marks {
            let (x, y) = (full.x + m.x, full.y + m.y);
            if !frame.area.contains(x - 2, y - 1) || !frame.area.contains(x + 3, y + 3) {
                continue;
            }
            let inside = clip.contains(x - 2, y - 1) && clip.contains(x + 3, y + 3);
            possible += usize::from(inside);
            let observed = Shape::read(x, y, |u, v| frame.at(u, v));
            if !m.shape.compatible(&observed, Support::Smoothed) {
                continue;
            }
            if !inside {
                elsewhere += usize::from(!clip.pad(4, 4).contains(x, y));
                continue;
            }
            good += 1;
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
            if distinct < 4 && !keys[..distinct].contains(&m.shape.key()) {
                keys[distinct] = m.shape.key();
                distinct += 1;
            }
        }
        // Broad, independently placed evidence can tolerate raster
        // phase changes. Keep the original threshold on sparse crops.
        let minimum = if possible >= 32 { 68 } else { 80 };
        if good < 5
            || distinct < 4
            || good * 100 < possible * minimum
            || elsewhere * 5 > good
            || (max_x - min_x).max(max_y - min_y) < 14
        {
            return None;
        }
        Some(good)
    }

    /// Vote on both coordinates at once. Never use distance to the old
    /// window as a tiebreaker: the document may be on another monitor.
    pub fn locate(
        &self,
        frame: View<'_>,
        cancel: &AtomicBool,
        allow: impl Fn(Rect) -> bool,
    ) -> Result<Rect> {
        let (w, h) = self.size();
        let cols = frame.area.w - w + 1;
        let rows = frame.area.h - h + 1;
        ensure!(cols > 0 && rows > 0, "请将整个区域移入可见画面");
        let origins = Rect::new(frame.area.x, frame.area.y, cols, rows);
        let minimum = (self.marks.len() / 24).clamp(2, 32) as u16;
        let mut found = None;
        for (r, _) in self.votes(frame, origins, cancel, minimum)? {
            ensure!(!cancel.load(Ordering::Acquire), "重吸附已取消");
            if let Some(support) = self.supported(frame, r)
                && self.margins(frame, r)
                && self.strokes(frame, r, cancel, support)
                && allow(r)
            {
                ensure!(found.is_none(), "找到多个相似区域，请只保留一处可见");
                found = Some(r);
            }
        }
        found.context(NoMatch)
    }
}

#[derive(Default)]
struct Edges {
    left: i64,
    right: i64,
    product: i64,
}
impl Edges {
    fn add(&mut self, a: i32, b: i32) {
        fn clip(d: i32) -> i64 {
            if d.abs() < 7 {
                0
            } else {
                i64::from(d.clamp(-96, 96))
            }
        }
        let a = clip(a);
        let b = clip(b);
        self.left += a * a;
        self.right += b * b;
        self.product += a * b;
    }
    fn score(&self) -> f64 {
        self.product as f64 / (self.left as f64 * self.right as f64).max(1.).sqrt()
    }
}
