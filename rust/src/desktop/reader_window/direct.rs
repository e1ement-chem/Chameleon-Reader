//! On-screen editing is a temporary input surface owned by the reader thread.
//! All coordinates are physical pixels relative to the selected region.
//! Commands contain no document references or callbacks.
use crate::{
    model::{Document, Rect, Segment},
    reader::{self, Page},
};
mod geometry;
mod native;
mod paint;
mod state;
pub(super) use native::{Direct, is_event};
use state::Selection;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DirectAction {
    Select(usize),
    Toggle(usize),
    SelectAll(bool),
    Reset(usize),
    Count {
        line: usize,
        delta: i32,
    },
    Width {
        line: usize,
        left: i32,
        width: i32,
    },
    /// Absolute offsets relative to the untuned line.
    Move {
        line: usize,
        dx: i32,
        dy: i32,
    },
    Span {
        line: usize,
        segment: Segment,
    },
    /// Resize without flattening hidden slots in a mixed selection.
    Resize {
        line: usize,
        segment: Segment,
    },
    /// One transparency switch spanning differently sized runs. Retain
    /// the original advance percentages and make this one undo step.
    Spans {
        line: usize,
        segments: Vec<Segment>,
    },
    Split {
        line: usize,
        start: usize,
        end: usize,
    },
    Bold {
        line: usize,
        start: usize,
        end: usize,
    },
    Underline {
        line: usize,
        start: usize,
        end: usize,
    },
    Restore {
        line: usize,
        start: usize,
        end: usize,
    },
    Protect(Rect),
    Ungroup(Rect),
    Commit,
    Undo,
    Done,
    Cancel,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DirectLine {
    pub area: Rect,
    pub zone: Rect,
    pub cells: Vec<Rect>,
    pub enabled: bool,
    pub dx: i32,
    pub dy: i32,
    pub count: usize,
    pub limit: usize,
    pub segments: Vec<Segment>,
    pub ranges: Vec<(usize, usize)>,
    pub icons: Vec<Rect>,
    pub match_percent: Option<u16>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DirectFrame {
    pub lines: Vec<DirectLine>,
    pub icon_groups: Vec<Vec<Rect>>,
    pub selected: usize,
    pub can_undo: bool,
}
impl DirectFrame {
    pub fn build(doc: &Document, page: &Page, selected: usize, can_undo: bool) -> Self {
        let bounds = Rect::image(&doc.source);
        let lines = doc
            .lines
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let t = &l.tune;
                let row = page.visible_field(i).filter(|r| !r.keep && t.enabled);
                let count = row.map_or_else(|| l.text().chars().count(), |r| r.positions.len());
                let zone = row
                    .and_then(|r| r.flow)
                    .map_or(l.zone, |f| f.clip)
                    .intersect(bounds);
                let cells = (0..count)
                    .map(|n| reader::visible_span(l, row, n, n + 1).intersect(bounds))
                    .collect::<Vec<_>>();
                let area = if let Some(b) = row.and_then(|r| reader::field_bounds(l, r)) {
                    b.intersect(zone)
                } else if t.enabled {
                    let start = l.fit.x.round() as i32 + t.dx;
                    let width = if t.width > 0 {
                        t.width
                    } else {
                        l.ink
                            .w
                            .max(l.fit.advance.ceil() as i32)
                            .max(row.map_or(0, |r| r.width.ceil() as i32))
                    };
                    Rect::new(start, l.ink.y + t.dy, width, l.ink.h).intersect(zone)
                } else {
                    l.ink.intersect(bounds)
                };
                let mut edges = vec![0, count];
                for s in reader::display_spans(l, row) {
                    edges.extend([s.start.min(count), s.end.min(count)])
                }
                for s in &l.tune.segments {
                    edges.extend([s.start.min(count), s.end.min(count)])
                }
                edges.extend(l.tune.cuts.iter().map(|&c| c.min(count)));
                edges.sort_unstable();
                edges.dedup();
                let ranges = if edges.len() > 2 || !l.tune.cuts.is_empty() {
                    edges.windows(2).map(|s| (s[0], s[1])).collect()
                } else {
                    Vec::new()
                };
                let mut icons = l.icons.iter().map(|v| v.rect).collect::<Vec<_>>();
                if !l.tune.enabled && l.review.reason == Some(crate::review::Reason::Artwork) {
                    icons.push(l.ink)
                }
                DirectLine {
                    ranges,
                    icons,
                    match_percent: crate::diagnostics::exact(l)
                        .map(|v| (v * 1000.).round().clamp(0., 1000.) as u16),
                    area: if area.area() > 0 {
                        area
                    } else {
                        l.ink.intersect(bounds)
                    },
                    zone,
                    cells,
                    enabled: t.enabled,
                    dx: t.dx,
                    dy: t.dy,
                    count,
                    limit: t.limit,
                    segments: t.segments.clone(),
                }
            })
            .collect();
        Self {
            lines,
            icon_groups: doc.icon_groups.clone(),
            selected: selected.min(doc.lines.len().saturating_sub(1)),
            can_undo,
        }
    }
}
