//! Detect controls in the frozen frame itself, including browser-rendered
//! controls that don't have their own HWND. All bounds are half-open, in
//! physical pixels, relative to the captured virtual desktop.
use super::{density::Density, layout::Window};
use crate::model::Rect;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Type {
    Control,
    Text,
    Group,
    Panel,
    Content,
    Window,
    Screen,
    Manual,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Candidate {
    pub area: Rect,
    pub kind: Type,
}
#[derive(Clone, Copy)]
struct Seam {
    at: i32,
    lo: i32,
    hi: i32,
}

pub(super) fn distance(a: u32, b: u32) -> u8 {
    let [x, y, z, _] = a.to_le_bytes();
    let [u, v, w, _] = b.to_le_bytes();
    x.abs_diff(u).max(y.abs_diff(v)).max(z.abs_diff(w))
}

pub(super) struct Image<'a> {
    pub bits: &'a [u32],
    pub width: i32,
    pub clip: Rect,
    pub dpi: i32,
}

impl Image<'_> {
    fn px(&self, n: i32) -> i32 {
        (n * self.dpi + 48) / 96
    }
    fn at(&self, x: i32, y: i32) -> u32 {
        self.bits[(y * self.width + x) as usize] & 0x00ff_ffff
    }
    fn pair(&self, vertical: bool, p: i32, cross: i32) -> (u32, u32) {
        if vertical {
            (self.at(p - 1, cross), self.at(p, cross))
        } else {
            (self.at(cross, p - 1), self.at(cross, p))
        }
    }
    /// Walk a boundary in either direction. Comparing neighbouring colour
    /// pairs tolerates long gradual gradients. A few isolated interruptions
    /// (grid intersections, anti-aliased corners) do not fragment a panel edge.
    fn continuity(&self, vertical: bool, p: i32, cross: i32, step: i32, lo: i32, hi: i32) -> i32 {
        let mut last = cross;
        let mut next = cross + step;
        let mut prev = self.pair(vertical, p, cross);
        let mut support = 1;
        while next >= lo && next < hi {
            let pair = self.pair(vertical, p, next);
            let gap = (next - last).abs();
            if distance(pair.0, pair.1) >= 3
                && distance(prev.0, pair.0) <= (5 * gap) as u8
                && distance(prev.1, pair.1) <= (5 * gap) as u8
            {
                prev = pair;
                last = next;
                support += 1;
            } else if gap > self.px(2).clamp(2, 6) {
                break;
            }
            next += step;
        }
        if support * 10 < (last - cross).abs() * 7 {
            cross
        } else {
            last
        }
    }

    fn ray(&self, vertical: bool, cursor: (i32, i32), step: i32) -> Vec<Seam> {
        let r = self.clip;
        let (a, b, lo, hi, start, mid) = if vertical {
            (r.x, r.right(), r.y, r.bottom(), cursor.0, cursor.1)
        } else {
            (r.y, r.bottom(), r.x, r.right(), cursor.1, cursor.0)
        };
        let mut p = start + i32::from(step > 0);
        let mut hits: Vec<Seam> = vec![];
        let min = if vertical { self.px(12) } else { self.px(22) };
        let mut inspections = 0;
        while p > a && p < b && hits.len() < 12 && inspections < 900 {
            for d in [0, -self.px(7), self.px(7)] {
                let offset = mid + d;
                if offset < lo || offset >= hi {
                    continue;
                }
                let (outside, inside) = self.pair(vertical, p, offset);
                if distance(outside, inside) < 4 {
                    continue;
                }
                inspections += 1;
                let l = self.continuity(vertical, p, offset, -1, lo, hi);
                let h = self.continuity(vertical, p, offset, 1, lo, hi) + 1;
                if h - l < min || mid < l - 2 || mid > h + 1 {
                    continue;
                }
                if let Some(prev) = hits.last_mut().filter(|s| (p - s.at).abs() <= self.px(2)) {
                    let (u, v) = self.pair(vertical, prev.at, offset);
                    let stronger = distance(outside, inside) > distance(u, v).saturating_add(6);
                    if h - l > prev.hi - prev.lo + self.px(10)
                        || (stronger && h - l + self.px(6) >= prev.hi - prev.lo)
                    {
                        *prev = Seam {
                            at: p,
                            lo: l,
                            hi: h,
                        };
                    }
                } else {
                    hits.push(Seam {
                        at: p,
                        lo: l,
                        hi: h,
                    });
                }
                break;
            }
            p += step;
        }
        hits
    }

    fn controls(&self, cursor: (i32, i32)) -> Vec<Rect> {
        let left = self.ray(true, cursor, -1);
        let right = self.ray(true, cursor, 1);
        let above = self.ray(false, cursor, -1);
        let below = self.ray(false, cursor, 1);
        let mut found = Vec::new();
        let spans = |s: &Seam, lo: i32, hi: i32| {
            let tolerance = ((hi - lo) / 4).min(self.px(16));
            s.lo <= lo + tolerance && s.hi >= hi - tolerance
        };
        // A closed four-sided box must have support on all sides. In a dense
        // grid the nearest valid cell wins. Do not generate every possible
        // union of adjacent cells as ancestors of that cell.
        for (ai, a) in above.iter().enumerate() {
            for (bi, b) in below.iter().enumerate() {
                if b.at - a.at < self.px(14) {
                    continue;
                }
                for (li, l) in left.iter().enumerate() {
                    if !spans(l, a.at, b.at) {
                        continue;
                    }
                    for (ri, r) in right.iter().enumerate() {
                        let rect = Rect::new(l.at, a.at, r.at - l.at, b.at - a.at);
                        if rect.w < self.px(26)
                            || !spans(r, a.at, b.at)
                            || !spans(a, l.at, r.at)
                            || !spans(b, l.at, r.at)
                        {
                            continue;
                        }
                        let t = self.px(18);
                        let ends = [
                            (a.lo - l.at).abs(),
                            (b.lo - l.at).abs(),
                            (a.hi - r.at).abs(),
                            (b.hi - r.at).abs(),
                            (l.lo - a.at).abs(),
                            (r.lo - a.at).abs(),
                            (l.hi - b.at).abs(),
                            (r.hi - b.at).abs(),
                        ]
                        .into_iter()
                        .filter(|&d| d <= t)
                        .count();
                        if ai + bi + li + ri == 0 || ends >= 5 {
                            found.push(rect);
                        }
                    }
                }
            }
        }

        // A browser sidebar or a list highlight often has no border on one
        // or two sides. Infer its missing sides only from matching endpoints
        // or a long separator reaching the containing window's boundaries.
        let closed = found.len();
        for (vertical, first, second) in [(false, &above, &below), (true, &left, &right)] {
            let make = |a: i32, b: i32, l: i32, h: i32| {
                if vertical {
                    Rect::new(a, l, b - a, h - l)
                } else {
                    Rect::new(l, a, h - l, b - a)
                }
            };
            let (start, end, lo, hi) = if vertical {
                (
                    self.clip.x,
                    self.clip.right(),
                    self.clip.y,
                    self.clip.bottom(),
                )
            } else {
                (
                    self.clip.y,
                    self.clip.bottom(),
                    self.clip.x,
                    self.clip.right(),
                )
            };
            for (i, a) in first.iter().enumerate() {
                for (j, b) in second.iter().enumerate() {
                    let tol = self.px(6);
                    if (a.lo - b.lo).abs() > tol || (a.hi - b.hi).abs() > tol {
                        continue;
                    }
                    let r = make(a.at, b.at, a.lo.max(b.lo), a.hi.min(b.hi));
                    let same = |s: &Seam| (s.lo - a.lo).abs() <= tol && (s.hi - a.hi).abs() <= tol;
                    if first[..i].iter().any(same) || second[..j].iter().any(same) {
                        continue;
                    }
                    // The straight part between rounded corners can be a
                    // few pixels shorter. Prefer the measured four edges.
                    if found[..closed].iter().any(|f| {
                        (f.x - r.x).abs() <= tol
                            && (f.y - r.y).abs() <= tol
                            && (f.right() - r.right()).abs() <= tol
                            && (f.bottom() - r.bottom()).abs() <= tol
                    }) {
                        continue;
                    }
                    if r.w >= self.px(26) && r.h >= self.px(14) {
                        found.push(r)
                    }
                }
            }
            for (list, low) in [(first, true), (second, false)] {
                if let Some(s) = list.iter().find(|s| (s.hi - s.lo) * 10 >= (hi - lo) * 7) {
                    let (a, b) = if low { (s.at, end) } else { (start, s.at) };
                    let r = make(a, b, s.lo, s.hi);
                    let near = |d: i32| d <= self.px(12);
                    if r.w >= self.px(60)
                        && r.h >= self.px(50)
                        && (near(s.lo - lo) || near(hi - s.hi))
                        && (s.hi - s.lo) >= self.px(160)
                    {
                        found.push(r)
                    }
                }
            }
        }
        found.retain(|r| r.contains(cursor.0, cursor.1) && r.area() < self.clip.area());
        found.sort_by_key(|r| r.area());
        found.dedup();
        found
    }

    // Keep drag endpoints exact unless most of the proposed side is
    // already adjacent to a single straight, uninterrupted edge.
    pub fn align(&self, vertical: bool, p: i32, start: i32, end: i32) -> i32 {
        let min_len = if vertical { self.px(16) } else { self.px(23) };
        if end - start < min_len {
            return p;
        }
        let r = self.clip;
        let (a, b) = if vertical {
            (r.x, r.right())
        } else {
            (r.y, r.bottom())
        };
        let radius = self.px(3).min(5);
        let center = (start + end) / 2;
        for d in 0..=radius {
            for x in [p - d, p + d] {
                if x <= a || x >= b {
                    continue;
                }
                let (l, h) = self.pair(vertical, x, center);
                if distance(l, h) < 6 {
                    continue;
                }
                let votes = (1..=11)
                    .filter(|i| {
                        let q = start + ((end - start) * i) / 12;
                        let (u, v) = self.pair(vertical, x, q);
                        distance(l, u) <= 5 && distance(h, v) <= 5 && distance(u, v) >= 5
                    })
                    .count();
                if votes >= 9 {
                    return x;
                }
            }
        }
        p
    }

    pub fn drag(&self, raw: Rect) -> Rect {
        if raw.w < 8 || raw.h < 8 || self.clip.intersect(raw) != raw {
            return raw;
        }
        let x = self.align(true, raw.x, raw.y, raw.bottom());
        let y = self.align(false, raw.y, raw.x, raw.right());
        let w = self.align(true, raw.right(), raw.y, raw.bottom()) - x;
        let h = self.align(false, raw.bottom(), raw.x, raw.right()) - y;
        if w >= 4 && h >= 4 {
            Rect::new(x, y, w, h)
        } else {
            raw
        }
    }

    fn dominant(&self, x: i32, y: i32) -> Option<u32> {
        let box_ = Rect::new(x, y, 1, 1)
            .pad(self.px(60), self.px(14))
            .intersect(self.clip);
        let mut samples = Vec::new();
        for v in (box_.y..box_.bottom()).step_by(2) {
            for u in (box_.x..box_.right()).step_by(3) {
                samples.push(self.at(u, v));
            }
        }
        samples.sort_unstable();
        let (&first, rest) = samples.split_first()?;
        let (mut now, mut best, mut color) = (1, 1, first);
        let mut last = first;
        for &s in rest {
            now = if last == s { now + 1 } else { 1 };
            if now > best {
                color = s;
                best = now;
            }
            last = s;
        }
        if best * 100 >= samples.len() * 38 {
            return Some(color);
        }
        // On gradients a neighbourhood can have no precise colour mode.
        // A tight median cluster still provides an adequate ink reference.
        let median = samples[samples.len() / 2];
        let votes = samples
            .iter()
            .filter(|&&p| distance(median, p) <= 16)
            .count();
        (votes * 100 >= samples.len() * 42).then_some(median)
    }
    // Find a connected span of glyphs by horizontal / vertical projections
    // near the cursor. Reject icons, large dark patches and isolated rules.
    fn line(&self, x: i32, y: i32, bg: u32) -> Option<Rect> {
        let c = self.clip;
        let ink = |x, y| distance(self.at(x, y), bg) >= 29;
        let x0 = (x - self.px(30)).max(c.x);
        let x1 = (x + self.px(30)).min(c.right());
        let row = |v: i32| (x0..x1).filter(|&u| ink(u, v)).take(2).count() >= 2;
        let mid = (0..=self.px(4))
            .flat_map(|d| [y - d, y + d])
            .find(|&v| v >= c.y && v < c.bottom() && row(v))?;
        let mut top = mid;
        let mut bottom = mid + 1;
        while top > c.y && mid - top < self.px(48) && row(top - 1) {
            top -= 1;
        }
        while bottom < c.bottom() && bottom - mid < self.px(48) && row(bottom) {
            bottom += 1;
        }
        let height = bottom - top;
        if height < self.px(7) || height > self.px(47) {
            return None;
        }
        // Estimate a background for each column just above and below this
        // line. This follows a long gradient without treating its far end
        // as text. If the samples conflict, use our local estimate.
        let y0 = (top - self.px(3)).max(c.y);
        let y1 = (bottom + self.px(2)).min(c.bottom() - 1);
        let base = |u: i32| {
            let (a, b) = (self.at(u, y0), self.at(u, y1));
            if distance(a, b) <= 18 { a } else { bg }
        };
        let ink = |u, v| distance(self.at(u, v), base(u)) >= 29;
        let column = |u: i32| {
            let ref_color = base(u);
            (top..bottom).any(|v| distance(self.at(u, v), ref_color) >= 29)
        };
        let bridge = (height * 4 / 5).clamp(self.px(9), self.px(18));
        let mut start = x;
        let mut end = x;
        let mut cursor = x;
        while cursor >= c.x && start - cursor <= bridge && x - cursor <= self.px(1400) {
            if column(cursor) {
                start = cursor
            }
            cursor -= 1;
        }
        cursor = x;
        while cursor < c.right() && cursor - end <= bridge && cursor - x <= self.px(1400) {
            if column(cursor) {
                end = cursor
            }
            cursor += 1;
        }
        let width = end - start + 1;
        if width < height * 3 / 2 || width < self.px(18) || !column(start) || !column(end) {
            return None;
        }
        // The initial narrow probe can miss ascenders and descenders. Use
        // the full text width now so hovering across the line doesn't
        // change the suggested bounds from one glyph to the next.
        let occupied = |v| (start..=end).any(|u| ink(u, v));
        for _ in 0..self.px(3) {
            if top > c.y && occupied(top - 1) {
                top -= 1;
            }
            if bottom < c.bottom() && occupied(bottom) {
                bottom += 1;
            }
        }
        let height = bottom - top;
        let mut count = 0;
        for v in top..bottom {
            let n = (start..=end).filter(|&u| ink(u, v)).count() as i32;
            if n * 100 > width * 92 {
                return None;
            }
            count += n;
        }
        let area = width * height;
        if count * 100 < area * 4 || count * 100 > area * 69 {
            return None;
        }
        Some(Rect::new(start, top, width, height))
    }
    fn paragraph(&self, line: Rect, bg: u32) -> Rect {
        let mut all = line;
        for direction in [-1, 1] {
            let mut last = line;
            for _ in 0..18 {
                let x = last.x + self.px(10);
                let y = if direction < 0 {
                    last.y
                } else {
                    last.bottom() - 1
                };
                let next = (1..=line.h * 2).step_by(4).find_map(|step| {
                    let v = y + direction * (step + self.px(4));
                    if v < self.clip.y || v >= self.clip.bottom() {
                        return None;
                    }
                    let l = self.line(x, v, bg)?;
                    ((l.x - line.x).abs() <= self.px(5)
                        && (l.h - line.h).abs() <= self.px(4)
                        && if direction < 0 {
                            l.bottom() < last.y
                        } else {
                            l.y > last.bottom()
                        })
                    .then_some(l)
                });
                let Some(next) = next else { break };
                all = all.union(next);
                last = next;
            }
        }
        all
    }
    pub fn candidates(&self, cursor: (i32, i32)) -> Vec<Candidate> {
        let (x, y) = cursor;
        if !self.clip.contains(x, y) {
            return vec![];
        }
        let boxes = self.controls(cursor);
        let mut list = Vec::new();
        let mut push = |area: Rect, kind: Type| {
            if area.contains(x, y) && !list.iter().any(|c: &Candidate| c.area == area) {
                list.push(Candidate { area, kind })
            }
        };
        let view = Image {
            clip: boxes.first().copied().unwrap_or(self.clip),
            ..*self
        };
        if let Some(bg) = view.dominant(x, y)
            && let Some(line) = view.line(x, y, bg)
        {
            let pad = |r: Rect| r.pad(self.px(4), self.px(3)).intersect(view.clip);
            push(pad(line), Type::Text);
            let paragraph = view.paragraph(line, bg);
            if paragraph != line {
                push(pad(paragraph), Type::Group)
            }
        }
        for r in boxes {
            push(
                r,
                if r.h <= self.px(74) {
                    Type::Control
                } else {
                    Type::Panel
                },
            );
        }
        list
    }

    /// Build a strict containment chain. Real windows and unambiguous borders
    /// have priority. Whitespace can fill in missing levels but may not split a
    /// known parent or create near-identical intermediate steps.
    pub fn hierarchy(
        &self,
        cursor: (i32, i32),
        windows: &[Window],
        density: Option<&Density>,
    ) -> Vec<Candidate> {
        let (x, y) = cursor;
        if !self.clip.contains(x, y) {
            return vec![];
        }
        let window = windows.iter().find(|w| w.area.contains(x, y));
        let root = window.map_or(self.clip, |w| w.area.intersect(self.clip));
        let view = Self {
            clip: root,
            ..*self
        };
        let mut chain = vec![];
        let is_inside = |small: Rect, big: Rect| big.intersect(small) == small;
        let add = |chain: &mut Vec<Candidate>, c: Candidate, ratio: i64| {
            let r = c.area;
            if r.w < 4 || r.h < 4 || !r.contains(x, y) {
                return;
            }
            for entry in chain.iter() {
                let (s, b) = if r.area() < entry.area.area() {
                    (r, entry.area)
                } else {
                    (entry.area, r)
                };
                if !is_inside(s, b) || i64::from(b.area()) * 100 <= i64::from(s.area()) * ratio {
                    return;
                }
                if (s.w - b.w).abs() <= self.px(4) && (s.h - b.h).abs() <= self.px(4) {
                    return;
                }
            }
            chain.push(c);
            chain.sort_by_key(|v| v.area.area());
        };
        if let Some(window) = window {
            add(
                &mut chain,
                Candidate {
                    area: root,
                    kind: Type::Window,
                },
                100,
            );
            for r in &window.children {
                add(
                    &mut chain,
                    Candidate {
                        area: r.intersect(root),
                        kind: Type::Panel,
                    },
                    105,
                );
            }
        }
        let mut candidates = view.candidates(cursor);
        candidates.sort_by_key(|c| match c.kind {
            Type::Control | Type::Panel => 0,
            Type::Text => 1,
            _ => 2,
        });
        for c in candidates {
            add(&mut chain, c, 105);
        }
        if let Some(index) = density {
            let seed = Rect::new(x, y, 1, 1)
                .pad(self.px(4), self.px(4))
                .intersect(root);
            let mut inner = seed;
            // Discover whitespace levels only within the first panel. From
            // there outward, the next panel or native window should win over
            // fuzzy unions of a card and part of its neighbouring column.
            let mut limits = chain.clone();
            limits.push(Candidate {
                area: root,
                kind: Type::Window,
            });
            for candidate in limits {
                let limit = candidate.area;
                if is_inside(inner, limit)
                    && i64::from(limit.area()) * 2 > i64::from(inner.area()) * 3
                {
                    for r in index.expand(inner, limit, self.dpi) {
                        add(
                            &mut chain,
                            Candidate {
                                area: r,
                                kind: Type::Content,
                            },
                            125,
                        );
                    }
                }
                if matches!(candidate.kind, Type::Panel | Type::Window) {
                    break;
                }
                inner = limit;
            }
        }
        // Keep an unstructured, empty screen unselected until the user
        // explicitly requests the screen with the wheel or a shortcut.
        if !chain.is_empty() && chain.last().is_none_or(|c| c.area != self.clip) {
            chain.push(Candidate {
                area: self.clip,
                kind: Type::Screen,
            });
        }
        chain
    }
}

impl Type {
    pub fn label(self) -> &'static str {
        match self {
            Type::Text => "文字行",
            Type::Group => "段落",
            Type::Control => "组件",
            Type::Panel => "面板",
            Type::Content => "内容区",
            Type::Window => "窗口",
            Type::Screen => "屏幕",
            Type::Manual => "自选",
        }
    }
}
