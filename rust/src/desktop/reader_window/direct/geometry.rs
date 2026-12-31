//! Screen-space geometry shared by hit testing and painting. Virtual monitor
//! coordinates may be negative. Rectangles are half-open physical pixels.
use super::{DirectFrame, DirectLine, Rect, Selection};

pub(super) type Point = (i32, i32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Display {
    pub work: Rect,
    pub dpi: i32,
}
impl Display {
    pub fn px(self, n: i32) -> i32 {
        (n * self.dpi + 48) / 96
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Button {
    Previous,
    Row,
    Next,
    Minus,
    Value,
    Plus,
    Visibility,
    All,
    Reset,
    Undo,
    Cancel,
    Done,
}
impl Button {
    pub const ORDER: [Self; 12] = [
        Self::Previous,
        Self::Row,
        Self::Next,
        Self::Minus,
        Self::Value,
        Self::Plus,
        Self::Visibility,
        Self::All,
        Self::Reset,
        Self::Undo,
        Self::Cancel,
        Self::Done,
    ];
    fn width(self) -> i32 {
        match self {
            Self::Previous | Self::Next | Self::Minus | Self::Plus => 32,
            Self::Row => 56,
            Self::Value => 61,
            Self::Visibility => 75,
            Self::All => 53,
            Self::Reset | Self::Undo | Self::Cancel => 44,
            Self::Done => 57,
        }
    }
    fn gap(self) -> i32 {
        match self {
            Self::Minus | Self::Visibility | Self::Cancel => 9,
            Self::Done | Self::All | Self::Reset | Self::Undo => 3,
            _ => 0,
        }
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Hit {
    #[default]
    None,
    Label(usize),
    Left,
    Right,
    Move,
    Stretch,
    Control(Button),
    Panel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Strip {
    pub frame: Rect,
    pub buttons: [Rect; 12],
    pub dpi: i32,
    pub split: bool,
}

impl Strip {
    pub fn button(&self, b: Button) -> Rect {
        self.buttons[b as usize]
    }
    pub fn hit(&self, p: Point) -> Hit {
        if !self.frame.contains(p.0, p.1) {
            return Hit::None;
        }
        Button::ORDER
            .into_iter()
            .find(|b| self.button(*b).contains(p.0, p.1))
            .map_or(Hit::Panel, Hit::Control)
    }
    pub fn px(&self, n: i32) -> i32 {
        (n * self.dpi + 48) / 96
    }

    fn place(source: Rect, monitor: Display, selected: Option<Rect>) -> Self {
        let work = monitor.work;
        let visible = source.intersect(work);
        let lengths = |buttons: &[Button]| {
            buttons
                .iter()
                .enumerate()
                .map(|(i, &b)| b.width() + if i == 0 { 0 } else { b.gap() })
                .sum::<i32>()
                + 16
        };
        let order = Button::ORDER;
        let normal = lengths(&order);
        let (first, second) = (lengths(&order[..7]), lengths(&order[7..]));
        let narrow = first.max(second);
        let margin = monitor.px(7);
        let height_room = (visible.y - work.y).max(work.bottom() - visible.bottom());
        let side_room = (visible.x - work.x).max(work.right() - visible.right());
        let split = monitor.px(normal) + margin * 2 > work.w
            || height_room >= monitor.px(104)
            || side_room >= monitor.px(narrow) + margin * 2;
        let design_w = if split { narrow } else { normal };
        let design_h = if split { 90 } else { 48 };
        let dpi = monitor
            .dpi
            .min((work.w - 2) * 96 / design_w)
            .min((work.h - 2) * 96 / design_h)
            .max(1);
        let px = |v: i32| (v * dpi + 48) / 96;
        let (w, h) = (px(design_w), px(design_h));
        let gap = if visible.w < px(65) || visible.h < px(40) {
            px(31)
        } else {
            px(14)
        };
        let fit_x = |x: i32| x.clamp(work.x, (work.right() - w).max(work.x));
        let fit_y = |y: i32| y.clamp(work.y, (work.bottom() - h).max(work.y));
        let x = fit_x(visible.center().0 - w / 2);
        let y = fit_y(visible.center().1 - h / 2);
        let outside = [
            Rect::new(x, visible.y - h - gap, w, h),
            Rect::new(x, visible.bottom() + gap, w, h),
            Rect::new(visible.right() + gap, y, w, h),
            Rect::new(visible.x - gap - w, y, w, h),
        ];
        let frame = outside
            .into_iter()
            .find(|r| r.intersect(work) == *r && r.intersect(source).area() == 0)
            .unwrap_or_else(|| {
                // Full-work-area captures leave no exterior space. Keep the
                // bar as far as possible from the line currently being edited.
                let selected = selected.unwrap_or(visible);
                let l = fit_x(visible.right() - w);
                let r = fit_x(visible.x);
                let t = fit_y(visible.y);
                let b = fit_y(visible.bottom() - h);
                [(l, t), (l, b), (r, t), (r, b)]
                    .map(|(x, y)| Rect::new(x, y, w, h))
                    .into_iter()
                    .min_by_key(|p| {
                        let (a, b) = p.center();
                        let (x, y) = selected.center();
                        (
                            p.intersect(selected.pad(gap, gap)).area(),
                            p.intersect(source).area(),
                            -((a - x).abs() + (b - y).abs()),
                        )
                    })
                    .unwrap()
            });
        let mut current = 8;
        let mut y = 8;
        let mut buttons = [Rect::default(); 12];
        for (i, b) in order.into_iter().enumerate() {
            if split && (i == 0 || i == 7) {
                current = 8;
                if i == 7 {
                    y += 42;
                }
            } else if split && b == Button::Cancel {
                current += b.gap() + design_w - second;
            } else {
                current += b.gap();
            }
            let left = px(current);
            current += b.width();
            buttons[i] = Rect::new(
                frame.x + left,
                frame.y + px(y),
                (px(current) - left).max(1),
                px(32),
            );
        }
        Self {
            frame,
            buttons,
            split,
            dpi,
        }
    }

    /// Find a tooltip position that does not hide the active row or sit
    /// under the pointer. Omit it when no such position exists.
    pub fn hint(&self, display: Display, anchor: Point, avoid: Rect, title: &str) -> Option<Rect> {
        let work = display.work;
        let (cx, cy) = anchor;
        let w = (crate::desktop::labels::width(title, self.px(13)) + self.px(20)).min(work.w);
        let h = self.px(28);
        let gap = self.px(5);
        if w > work.w || h > work.h {
            return None;
        }
        let x = (cx - w / 2).clamp(work.x, work.right() - w);
        let y = (cy - h / 2).clamp(work.y, work.bottom() - h);
        let bar = self.frame;
        [
            Rect::new(x, bar.y - gap - h, w, h),
            Rect::new(x, bar.bottom() + gap, w, h),
            Rect::new(x, cy - gap * 4 - h, w, h),
            Rect::new(x, cy + gap * 4, w, h),
            Rect::new(bar.right() + gap, y, w, h),
            Rect::new(bar.x - w - gap, y, w, h),
        ]
        .into_iter()
        .filter(|r| {
            r.intersect(work) == *r
                && !r.pad(2, 2).contains(cx, cy)
                && r.intersect(avoid).area() == 0
                && r.intersect(bar).area() == 0
        })
        .min_by_key(|r| {
            let (u, v) = r.center();
            (u - cx).abs() + (v - cy).abs()
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Grip {
    pub hit: Hit,
    pub mark: Rect,
    pub target: Rect,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Layout {
    pub source: Rect,
    pub canvas: Rect,
    pub display: Display,
    pub strip: Strip,
    pub selected: Option<Rect>,
    pub span: Option<Rect>,
    pub grips: [Option<Grip>; 4],
}

fn centered(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect::new(x - w / 2, y - h / 2, w, h)
}

impl Layout {
    pub fn place(
        source: Rect,
        display: Display,
        frame: &DirectFrame,
        selection: Option<Selection>,
    ) -> Self {
        Self::place_on(source, display, &[display], frame, selection)
    }

    /// A spanning capture can put a whole selected line on the smaller
    /// monitor. Anchor its controls to the line (or the highlighted text)
    /// and allow the two ends of a long line to use different work areas.
    pub fn across(
        source: Rect,
        displays: &[Display],
        frame: &DirectFrame,
        selection: Option<Selection>,
    ) -> Option<Self> {
        let place = |r: Rect| r.shifted(source.x, source.y).intersect(source);
        let focus = selection
            .and_then(|s| s.area(frame))
            .map(place)
            .filter(|r| r.area() > 0)
            .or_else(|| frame.lines.get(frame.selected).map(|line| place(line.area)))
            .unwrap_or(source);
        let display = displays.iter().copied().max_by_key(|m| {
            let (x, y) = focus.center();
            (
                m.work.intersect(focus).area(),
                m.work.contains(x, y),
                m.work.intersect(source).area(),
            )
        })?;
        Some(Self::place_on(source, display, displays, frame, selection))
    }

    fn place_on(
        source: Rect,
        display: Display,
        displays: &[Display],
        frame: &DirectFrame,
        selection: Option<Selection>,
    ) -> Self {
        let px = |v| display.px(v);
        let canvas = source.pad(px(31), px(29));
        let line = frame.lines.get(frame.selected);
        let place = |r: Rect| r.shifted(source.x, source.y).intersect(source);
        let selected = line.map(|l| place(l.area)).filter(|r| r.area() > 0);
        let span = selection
            .and_then(|s| s.area(frame))
            .map(place)
            .filter(|r| r.area() > 0);
        let strip = Strip::place(source, display, selected);
        let mut grips = [None; 4];
        if let Some(area) = selected
            && line.is_some_and(|l| l.enabled)
        {
            // Compact controls and their clearances must use the same
            // effective scale on narrow high-DPI work areas.
            let px = |v| strip.px(v).max(1);
            // Handles normally sit just outside the text. At the screen
            // boundary, or in tightly packed cells, choose the closest
            // alternate position that is visible, clickable and ink-free.
            let work_for = |r: Rect| {
                let primary = display.work.intersect(canvas);
                if displays.len() == 1 || primary.intersect(r) == r {
                    return primary;
                }
                displays
                    .iter()
                    .map(|m| m.work.intersect(canvas))
                    .max_by_key(|work| r.intersect(*work).area())
                    .unwrap_or(primary)
            };
            let mut put = |i: usize, hit: Hit, choices: &[Rect]| {
                let previous = &grips[..i];
                let score = |r: Rect| {
                    let pad = px(2);
                    let outside = r.intersect(work_for(r)) != r;
                    let bar = r.pad(1, 1).intersect(strip.frame).area();
                    let collision = previous
                        .iter()
                        .flatten()
                        .map(|g: &Grip| r.pad(pad, pad).intersect(g.target).area())
                        .sum::<i32>();
                    let text = frame
                        .lines
                        .iter()
                        .map(|line| place(line.area).intersect(r).area())
                        .sum::<i32>();
                    (outside, bar, collision, text)
                };
                let mut best = None;
                for &mark in choices {
                    let grade = score(mark);
                    if best.as_ref().is_none_or(|(v, _)| grade < *v) {
                        best = Some((grade, mark))
                    }
                    if grade == (false, 0, 0, 0) {
                        break;
                    }
                }
                let Some((_, mark)) = best else { return };
                let work = work_for(mark);
                let mark = mark.intersect(work);
                if mark.area() > 0 {
                    grips[i] = Some(Grip {
                        hit,
                        mark,
                        target: mark.pad(px(3), px(3)).intersect(work),
                    });
                }
            };
            let y = area.center().1;
            let w = px(6);
            let h = (area.h + px(2)).clamp(px(10), px(18));
            let left = area.x - px(5);
            let right = area.right() + px(5);
            let top = area.y - px(8);
            let bottom = area.bottom() + px(8);
            for (i, hit, edge, inside) in [
                (0, Hit::Left, left, area.x + px(7)),
                (1, Hit::Right, right, area.right() - px(7)),
            ] {
                let mut choices = vec![centered(edge, y, w, h)];
                for x in [inside, edge, area.x + px(18), area.right() - px(18)] {
                    for v in [bottom, top] {
                        choices.push(centered(x, v, px(12), w));
                    }
                }
                for x in [left - px(17), right + px(17)] {
                    choices.push(centered(x, y, w, h));
                }
                put(i, hit, &choices);
            }
            let d = px(13);
            let mut choices = Vec::new();
            for pos in [
                (left - px(15), y),
                (right + px(15), y),
                (area.center().0, area.y - px(11)),
                (area.center().0, area.bottom() + px(11)),
            ] {
                choices.push(centered(pos.0, pos.1, d, d));
            }
            for x in [
                area.right() + px(12),
                area.x - px(12),
                area.x + px(25),
                area.right() - px(25),
            ] {
                for v in [area.y - px(20), area.bottom() + px(20)] {
                    choices.push(centered(x, v, d, d))
                }
            }
            put(2, Hit::Move, &choices);
            if let Some(s) = span {
                let mut choices = Vec::new();
                for x in [
                    s.right(),
                    s.right() - px(9),
                    s.right() + px(9),
                    area.center().0,
                    area.right() - px(17),
                ] {
                    for d in [px(10), px(7), 6] {
                        let gap = d / 2 + 2;
                        for v in [area.bottom() + gap, area.y - gap] {
                            choices.push(centered(x, v, d, d));
                        }
                    }
                }
                put(3, Hit::Stretch, &choices);
            }
        }
        Self {
            source,
            canvas,
            display,
            strip,
            selected,
            span,
            grips,
        }
    }

    pub fn hit(&self, point: Point, frame: &DirectFrame) -> Hit {
        let (x, y) = point;
        let over = self.strip.hit(point);
        if over != Hit::None {
            return over;
        }
        if let Some(g) = self
            .grips
            .iter()
            .flatten()
            .filter(|g| g.target.contains(x, y))
            .min_by_key(|g| {
                let (a, b) = g.mark.center();
                (a - x).abs() + (b - y).abs()
            })
        {
            return g.hit;
        }
        if !self.source.contains(x, y) {
            return Hit::None;
        }
        let u = x - self.source.x;
        let v = y - self.source.y;
        let slop = self.display.px(4);
        if let Some(i) = frame
            .lines
            .iter()
            .position(|l| l.icons.iter().any(|r| r.contains(u, v)))
        {
            return Hit::Label(i);
        }
        frame
            .lines
            .iter()
            .enumerate()
            .filter(|(_, l)| {
                l.area.pad(slop, slop).contains(u, v)
                    || (l.zone.contains(u, v)
                        && l.area.pad(self.display.px(22), slop).contains(u, v))
            })
            .min_by_key(|(_, l)| {
                (
                    !l.area.contains(u, v),
                    (l.area.center().1 - v).abs(),
                    (l.area.center().0 - u).abs(),
                )
            })
            .map_or(Hit::None, |(i, _)| Hit::Label(i))
    }
}

/// Visible cells can vary in width or even share an origin (ligatures).
/// Return the closest legal character rather than dividing by average pitch.
pub(super) fn cell_at(line: &DirectLine, x: i32) -> Option<usize> {
    line.cells
        .iter()
        .enumerate()
        .filter(|(_, r)| r.w > 0)
        .min_by_key(|(_, r)| {
            let distance = (r.x - x).max(x - r.right() + 1).max(0);
            (distance, (r.center().0 - x).abs())
        })
        .map(|(i, _)| i)
}
