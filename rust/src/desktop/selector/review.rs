//! Adjustment after capture. Moving and resizing are expressed as a delta
//! from the button-down rectangle, so event coalescing never accumulates error.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Action {
    Reset,
    Cancel,
    Confirm,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Hit {
    Button(Action),
    Bar,
    Move,
    Edge(i32, i32),
    Outside,
}

#[derive(Clone, Copy)]
struct Drag {
    anchor: (i32, i32),
    original: Rect,
    hit: Hit,
}

#[derive(Clone, Copy)]
pub(super) struct Review {
    pub area: Rect,
    pub monitor: Rect,
    pub dpi: i32,
    drag: Option<Drag>,
}

pub(super) struct Bar {
    pub frame: Rect,
    pub label: Rect,
    pub buttons: [(Action, Rect); 3],
}

impl Review {
    pub fn new(area: Rect, monitor: Rect, dpi: i32) -> Self {
        Self {
            area,
            monitor,
            dpi,
            drag: None,
        }
    }
    pub fn moving(&self) -> bool {
        self.drag
            .is_some_and(|d| matches!(d.hit, Hit::Move | Hit::Edge(..)))
    }
    pub fn pressed(&self) -> Option<Hit> {
        self.drag.map(|g| g.hit)
    }

    pub fn bar(&self) -> Bar {
        let m = self.monitor;
        let dpi = self.dpi.min(m.w * 96 / 330).max(48);
        let px = |v: i32| (v * dpi + 48) / 96;
        let width = px(306);
        let height = px(42);
        let pad = px(8);
        let gap = px(14);
        let safe = |x: i32, start: i32, end: i32, size: i32| {
            x.clamp(start + pad, (end - size - pad).max(start + pad))
        };
        let r = self.area;
        let l = safe(r.right() - width, m.x, m.right(), width);
        let top = if r.bottom() + gap + height + pad <= m.bottom() {
            r.bottom() + gap
        } else if r.y - gap - height - pad >= m.y {
            r.y - gap - height
        } else {
            m.bottom() - height - gap
        };
        let t = safe(top, m.y, m.bottom(), height);
        let frame = Rect::new(l, t, width, height);
        // Round the actual target, then center it. Rounding both margins
        // independently loses a hit pixel at 150% scale.
        let button_h = px(32);
        let field = |x, w| Rect::new(l + px(x), t + (height - button_h) / 2, px(w), button_h);
        Bar {
            frame,
            label: field(12, 108),
            buttons: [
                (Action::Reset, field(125, 48)),
                (Action::Cancel, field(176, 48)),
                (Action::Confirm, field(229, 70)),
            ],
        }
    }
    pub fn hit(&self, (x, y): (i32, i32)) -> Hit {
        let bar = self.bar();
        if bar.frame.contains(x, y) {
            return bar
                .buttons
                .into_iter()
                .find(|(_, b)| b.contains(x, y))
                .map_or(Hit::Bar, |(a, _)| Hit::Button(a));
        }
        let r = self.area;
        let margin = (self.dpi * 6 + 48) / 96;
        if !r.pad(margin + 1, margin + 1).contains(x, y) {
            return Hit::Outside;
        }
        let side = |n: i32, lo: i32, hi: i32| {
            if n <= lo + margin.min((hi - lo) / 4) {
                -1
            } else if n >= hi - margin.min((hi - lo) / 4) {
                1
            } else {
                0
            }
        };
        let (h, v) = (side(x, r.x, r.right()), side(y, r.y, r.bottom()));
        if (h, v) == (0, 0) {
            Hit::Move
        } else {
            Hit::Edge(h, v)
        }
    }
    pub fn begin(&mut self, anchor: (i32, i32)) -> bool {
        let hit = self.hit(anchor);
        if hit == Hit::Outside {
            return false;
        }
        self.drag = Some(Drag {
            anchor,
            original: self.area,
            hit,
        });
        true
    }
    pub fn finish(&mut self, point: (i32, i32)) -> Option<Action> {
        if let Hit::Button(a) = self.drag.take()?.hit
            && self.hit(point) == Hit::Button(a)
        {
            Some(a)
        } else {
            None
        }
    }
    pub fn shift(&mut self, dx: i32, dy: i32, bounds: Rect) {
        let r = self.area;
        self.area = r.shifted(
            dx.clamp(-r.x, bounds.w - r.right()),
            dy.clamp(-r.y, bounds.h - r.bottom()),
        );
    }
    pub fn adjust(
        &mut self,
        point: (i32, i32),
        img: &snap::Image<'_>,
        bounds: Rect,
        snap: bool,
        dpi: i32,
    ) {
        let Some(d) = self.drag else { return };
        if !self.moving() {
            return;
        }
        let (dx, dy) = (point.0 - d.anchor.0, point.1 - d.anchor.1);
        let r = d.original;
        self.monitor = img.clip;
        self.dpi = dpi;
        self.area = r;
        if dx == 0 && dy == 0 {
            return;
        }
        match d.hit {
            Hit::Move => self.shift(dx, dy, bounds),
            Hit::Edge(u, v) => {
                let (mut x0, mut x1, mut y0, mut y1) = (r.x, r.right(), r.y, r.bottom());
                if u < 0 {
                    x0 = (r.x + dx).clamp(0, x1 - 4)
                }
                if u > 0 {
                    x1 = (r.right() + dx).clamp(x0 + 4, bounds.w)
                }
                if v < 0 {
                    y0 = (r.y + dy).clamp(0, y1 - 4)
                }
                if v > 0 {
                    y1 = (r.bottom() + dy).clamp(y0 + 4, bounds.h)
                }
                let raw = Rect::new(x0, y0, x1 - x0, y1 - y0);
                if snap && raw.intersect(img.clip) == raw {
                    // Only the manipulated edge can snap. Never change an
                    // orthogonal edge that the user already positioned.
                    if dx != 0 && u < 0 {
                        x0 = img.align(true, x0, y0, y1).min(x1 - 4)
                    }
                    if dx != 0 && u > 0 {
                        x1 = img.align(true, x1, y0, y1).max(x0 + 4)
                    }
                    if dy != 0 && v < 0 {
                        y0 = img.align(false, y0, x0, x1).min(y1 - 4)
                    }
                    if dy != 0 && v > 0 {
                        y1 = img.align(false, y1, x0, x1).max(y0 + 4)
                    }
                }
                self.area = Rect::new(x0, y0, x1 - x0, y1 - y0);
            }
            _ => {}
        }
    }
}

impl Scene {
    pub(super) fn update_cursor(&self) {
        let shape = if let Some(r) = &self.review {
            match r.pressed().unwrap_or_else(|| r.hit(self.cursor)) {
                Hit::Button(_) => IDC_HAND,
                Hit::Move => IDC_SIZEALL,
                Hit::Edge(0, _) => IDC_SIZENS,
                Hit::Edge(_, 0) => IDC_SIZEWE,
                Hit::Edge(h, v) if h == v => IDC_SIZENWSE,
                Hit::Edge(..) => IDC_SIZENESW,
                Hit::Bar => IDC_ARROW,
                Hit::Outside => IDC_CROSS,
            }
        } else {
            IDC_CROSS
        };
        unsafe {
            SetCursor(LoadCursorW(null_mut(), shape));
        }
    }
    pub(super) fn reset(&mut self) {
        self.start = None;
        self.dragging = false;
        self.review = None;
        self.restore_hint = false;
        self.index = 0;
        self.locked = false;
        self.remainder = 0;
        self.hover.clear();
        self.find_candidates();
    }

    pub(super) fn begin(&mut self) {
        if let Some(r) = self.review.as_mut() {
            if r.begin(self.cursor) {
                return;
            }
            self.reset();
        }
        self.start = Some(self.cursor);
        self.dragging = false;
    }

    pub(super) fn finish(&mut self) -> Option<Action> {
        if let Some(r) = self.review.as_mut() {
            return r.finish(self.cursor);
        }
        if self.start.is_some()
            && let Some(rect) = self.selection().filter(|r| r.w >= 4 && r.h >= 4)
        {
            self.review = Some(Review::new(rect, self.monitor, self.dpi));
        }
        self.start = None;
        self.dragging = false;
        None
    }
    pub(super) fn arrows(&mut self, key: u16, step: i32) -> bool {
        let Some(r) = self.review.as_mut() else {
            return false;
        };
        if r.pressed().is_some() {
            return false;
        }
        let (x, y) = match key {
            VK_LEFT => (-step, 0),
            VK_RIGHT => (step, 0),
            VK_UP => (0, -step),
            VK_DOWN => (0, step),
            _ => return false,
        };
        r.shift(x, y, self.bounds);
        true
    }
}
