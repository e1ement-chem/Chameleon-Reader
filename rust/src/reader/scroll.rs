//! Move an entire visual row per wheel notch. OCR boxes sharing a baseline
//! are separate text fields, but never separate scroll steps.
use super::*;
use std::sync::Arc;

#[derive(Clone, Copy, Debug)]
pub struct RowFlow {
    /// The original style, independent of the destination's erase mask.
    pub style: usize,
    /// Absolute book offset after *all* fields of this visual line.
    pub end: usize,
    /// Source-independent clip across the destination's editable fields.
    pub clip: Rect,
}

struct Band {
    fields: Vec<usize>,
    ink: Rect,
    zone: Rect,
    baseline: i32,
    blocked: Vec<Rect>,
}

impl Band {
    fn new(line: &Line) -> Self {
        Self {
            fields: Vec::new(),
            ink: line.ink,
            zone: line.zone,
            baseline: line.fit.baseline,
            blocked: Vec::new(),
        }
    }

    fn accepts(&self, doc: &Document, l: &Line) -> bool {
        // Match the same baseline tolerance used by vision::reading_order.
        // Do not merge the first cell of a new manually selected column.
        let a = doc.lines[self.fields[0]].ink;
        let b = l.ink;
        b.x >= self.ink.right() - 1
            && (2 * (a.y - b.y) + a.h - b.h).abs() * 100 < 104 * a.h.max(b.h)
    }

    fn push(&mut self, i: usize, l: &Line) {
        if !self.fields.is_empty() {
            // Gaps between manually selected fields are not writable.
            if l.zone.x > self.zone.right() {
                self.blocked.push(Rect::new(
                    self.zone.right(),
                    self.zone.y,
                    l.zone.x - self.zone.right(),
                    self.zone.h,
                ));
            }
            let top = self.zone.y.max(l.zone.y);
            let bottom = self.zone.bottom().min(l.zone.bottom());
            self.zone = self.zone.union(l.zone);
            self.ink = self.ink.union(l.ink);
            self.zone.y = top.min(self.ink.y);
            self.zone.h = bottom.max(self.ink.bottom()) - self.zone.y;
        }
        self.fields.push(i);
        self.blocked.extend(l.icons.iter().map(|icon| icon.rect));
        self.blocked
            .extend(adaptive::dividers(l).into_iter().map(|x| x.rect));
        self.blocked.extend(
            l.tune
                .segments
                .iter()
                .filter(|s| s.transparent)
                .map(|s| segment_rect(l, s.start, s.end)),
        );
    }

    /// Pens move in whole pixels to keep subpixel antialiasing unchanged.
    /// Keep the original x coordinates except where the receiving line has
    /// an actual obstruction or a different clipping edge.
    fn place(&self, cells: &[Rect], mut shifts: Option<&mut [i32]>) -> usize {
        let mut dx = 0;
        let mut marks = self.blocked.iter().peekable();
        for (i, cell) in cells.iter().enumerate() {
            dx = dx.max(self.zone.x - cell.x);
            while let Some(mark) = marks.peek() {
                if cell.right() + dx <= mark.x {
                    break;
                }
                if cell.x + dx < mark.right() {
                    dx = mark.right() - cell.x + 1;
                }
                marks.next();
            }
            if cell.right() + dx > self.zone.right() {
                return i;
            }
            if let Some(delta) = shifts.as_deref_mut() {
                delta[i] = dx;
            }
        }
        cells.len()
    }
}

fn bands(doc: &Document) -> Vec<Band> {
    let mut lanes = Vec::<Band>::new();
    let mut fixed = doc.holes.clone();
    fixed.extend(doc.icon_groups.iter().flatten().copied());
    for (i, line) in doc.lines.iter().enumerate() {
        if !line.tune.enabled || line.tune.literal.is_some() {
            fixed.push(line.ink);
            fixed.extend(line.underlines.iter().map(|u| u.rect));
            continue;
        }
        if lanes.last().is_none_or(|b| !b.accepts(doc, line)) {
            lanes.push(Band::new(line));
        }
        lanes.last_mut().unwrap().push(i, line);
    }
    for i in 1..lanes.len() {
        let (earlier, rest) = lanes.split_at_mut(i);
        let above = &mut earlier[i - 1];
        let next = &mut rest[0];
        if above.ink.bottom() <= next.ink.y && above.zone.intersect(next.zone).area() > 0 {
            let edge = (above.ink.bottom() + next.ink.y) / 2;
            above.zone.h = above.zone.h.min(edge - above.zone.y);
            let y = next.zone.y.max(edge);
            next.zone.h = next.zone.bottom() - y;
            next.zone.y = y;
        }
    }
    for band in &mut lanes {
        band.blocked.extend(
            fixed
                .iter()
                .copied()
                .filter(|r| r.intersect(band.zone).area() > 0),
        );
        band.blocked.sort_unstable_by_key(|r| r.x);
        band.blocked.dedup();
    }
    lanes
}

fn column_length(bands: &[Band]) -> usize {
    // An OCR box touching the top edge may be shorter than the nominal
    // body em. Never start a new rotation solely because of crop or size.
    let mut span = bands[0].zone;
    let mut y = bands[0].ink.center().1;
    for (i, b) in bands.iter().enumerate().skip(1) {
        span = span.intersect(b.zone);
        let next = b.ink.center().1;
        if next <= y || span.w == 0 {
            return i;
        }
        y = next;
    }
    bands.len()
}
fn cells(donor: &Line, row: &Row) -> Vec<Rect> {
    row.text
        .chars()
        .enumerate()
        .map(|(i, c)| {
            let face = row
                .adaptive_run(i)
                .map(|r| r.face.clone())
                .unwrap_or_else(|| {
                    spans::override_face(
                        donor,
                        crate::inline::replacement_face(&donor.fit, i, c),
                        spans::edit_at(donor, i),
                    )
                });
            let scale = row.scales.get(i).copied().unwrap_or(1.);
            let (x, phase) = phase_at(row.positions[i], face.subpixel() || scale != 1.);
            let tile = crate::raster::at_width(&face, c as u32, phase, scale as f32);
            let dy = row
                .adaptive_run(i)
                .or_else(|| {
                    donor
                        .fit
                        .runs
                        .iter()
                        .find(|run| run.start <= i && i < run.end)
                })
                .map_or(0, |r| r.dy);
            if tile.w() > 0 {
                Rect::new(x + tile.left, tile.top + dy, tile.w(), tile.h())
            } else {
                Rect::new(x, 0, tile.advance.ceil() as i32, 0)
            }
        })
        .collect()
}

// Projected rows may start after a discarded all-whitespace slot or span
// multiple LF separators. Always split at a book scalar, never a UTF-8 byte.
fn book_cut(text: &[char], start: usize, row: &Row, count: usize) -> usize {
    let mut cursor = start;
    for c in row.text.chars().take(count) {
        while cursor < text.len() && text[cursor] != c && text[cursor].is_whitespace() {
            cursor += 1;
        }
        debug_assert_eq!(text.get(cursor), Some(&c));
        cursor += 1;
    }
    cursor
}

#[derive(Debug)]
pub struct ComposedLine {
    style: usize,
    start: usize,
    end: usize,
    fields: Vec<Field>,
    ink: Vec<Rect>,
}
#[derive(Debug)]
struct Field {
    style: usize,
    start: usize,
    end: usize,
    row: Row,
}

fn layout_band(
    doc: &Document,
    book: &Reader,
    first: usize,
    source: &Band,
    model: Option<&adaptive::Model<'_>>,
    checks: &[&Band],
) -> ComposedLine {
    let mut fields = Vec::with_capacity(source.fields.len());
    let mut ink = Vec::new();
    let mut cursor = first;
    for &style in &source.fields {
        if cursor >= book.text.len() || (first < book.row_anchor && cursor >= book.row_anchor) {
            break;
        }
        let start = cursor;
        let donor = &doc.lines[style];
        let projection = model.map(|m| (m, style));
        let (mut row, mut end) =
            breaks::projected(donor, &book.text, start, book.paragraphs, projection);
        if start < book.row_anchor && end > book.row_anchor {
            (row, end) = layout_projected(
                donor,
                &book.text,
                start,
                book.row_anchor,
                book.paragraphs,
                projection,
            );
        }
        cursor = end;
        if row.keep {
            continue;
        }
        ink.extend(
            cells(donor, &row)
                .into_iter()
                .map(|r| r.shifted(0, row.baseline)),
        );
        fields.push(Field {
            style,
            start,
            end,
            row,
        });
    }
    // Compose against every obstacle this band will encounter, so a badge
    // never re-wraps a line halfway through the reader's upward movement.
    let mut count = ink.len();
    for target in checks {
        let n = target.place(&ink[..count], None);
        if n > 0 {
            count = n;
        }
    }
    if count < ink.len() {
        let mut before = 0;
        for i in 0..fields.len() {
            let n = fields[i].row.positions.len();
            if before + n <= count {
                before += n;
                continue;
            }
            if before < count {
                let field = &mut fields[i];
                let donor = &doc.lines[field.style];
                let stop = book_cut(&book.text, field.start, &field.row, count - before);
                let desired = if donor.tune.limit == 0
                    && donor.tune.styles.is_empty()
                    && donor.tune.segments.is_empty()
                {
                    line_end(&book.text, field.start, stop, book.paragraphs)
                } else {
                    stop
                };
                let projection = model.map(|m| (m, field.style));
                let mut shorter = layout_projected(
                    donor,
                    &book.text,
                    field.start,
                    desired,
                    book.paragraphs,
                    projection,
                );
                if shorter.0.keep && desired < stop {
                    shorter = layout_projected(
                        donor,
                        &book.text,
                        field.start,
                        stop,
                        book.paragraphs,
                        projection,
                    );
                }
                ink.truncate(before);
                if !shorter.0.keep {
                    (field.row, field.end) = shorter;
                    ink.extend(
                        cells(donor, &field.row)
                            .into_iter()
                            .map(|r| r.shifted(0, field.row.baseline)),
                    );
                    fields.truncate(i + 1);
                } else {
                    fields.truncate(i);
                }
            } else {
                fields.truncate(i);
                ink.truncate(before);
            }
            break;
        }
        cursor = fields.last().map_or(first, |f| f.end);
    }
    ComposedLine {
        style: source.fields[0],
        start: first,
        end: cursor,
        fields,
        ink,
    }
}

fn bundle(mut fields: Vec<Row>) -> Row {
    if fields.len() == 1 {
        return fields.pop().unwrap();
    }
    let mut row = Row {
        baseline: fields[0].baseline,
        flow: fields[0].flow,
        ..Default::default()
    };
    for field in &fields {
        row.text.push_str(&field.text);
        row.positions.extend_from_slice(&field.positions);
        row.clipped |= field.clipped;
        row.width = field.positions[0] + field.width - row.positions[0];
    }
    row.parts = fields;
    row
}

fn transfer(
    doc: &Document,
    source: &Band,
    target: &Band,
    line: Arc<ComposedLine>,
) -> (Vec<Row>, usize) {
    let first = line.start;
    let end = line.end;
    if line.fields.is_empty() {
        return (Vec::new(), end);
    }
    let ink = &line.ink;
    let mut shifts = vec![0; ink.len()];
    if target.place(ink, Some(&mut shifts)) < ink.len() {
        return (Vec::new(), first);
    }
    let mut dy = target.baseline - source.baseline;
    let top = ink
        .iter()
        .filter(|r| r.h > 0)
        .map(|r| r.y)
        .min()
        .unwrap_or(source.baseline);
    let bottom = ink
        .iter()
        .filter(|r| r.h > 0)
        .map(|r| r.bottom())
        .max()
        .unwrap_or(top);
    if bottom - top <= target.zone.h {
        dy = dy.clamp(target.zone.y - top, target.zone.bottom() - bottom);
    }
    let mut out = Vec::with_capacity(target.fields.len());
    let mut index = 0;
    let mut tail = vec![];
    for field in &line.fields {
        let style = field.style;
        let mut row = field.row.clone();
        row.flow = Some(RowFlow {
            style,
            end,
            clip: target.zone,
        });
        row.baseline += dy;
        let delta = &shifts[index..index + row.positions.len()];
        index += delta.len();
        row.width += f64::from(delta[delta.len() - 1] - delta[0]);
        for (x, &step) in row.positions.iter_mut().zip(delta) {
            *x += f64::from(step);
        }
        let dest = target.fields[out.len().min(target.fields.len() - 1)];
        let paper = doc.lines[dest].bg;
        if doc.lines[style].bg != paper
            && let Some(adaptive) = &mut row.adaptive
        {
            for run in &mut std::sync::Arc::make_mut(adaptive).runs {
                run.lut = linear_lut(paper, run.lut[255]);
            }
        }
        row.separators = target
            .blocked
            .iter()
            .map(|&rect| InlineIcon {
                rect,
                at: row.positions.partition_point(|&x| x < f64::from(rect.x)),
            })
            .collect();
        if out.len() + 1 < target.fields.len() {
            out.push(row);
        } else {
            tail.push(row);
        }
    }
    if !tail.is_empty() {
        let mut last = bundle(tail);
        if !last.parts.is_empty() {
            last.separators = target
                .blocked
                .iter()
                .map(|&rect| InlineIcon {
                    rect,
                    at: last.positions.partition_point(|&x| x < f64::from(rect.x)),
                })
                .collect();
        }
        out.push(last);
    }
    // Erase every destination cell even if the incoming line has fewer fields.
    out.resize_with(target.fields.len(), || Row {
        flow: Some(RowFlow {
            style: source.fields[0],
            end,
            clip: target.zone,
        }),
        ..Default::default()
    });
    out[0].composed = Some(line);
    (out, end)
}

pub(crate) fn paginate_scrolling(
    doc: &Document,
    book: &Reader,
    start: usize,
    measured: Option<bool>,
    first_only: bool,
    prior: Option<&Page>,
) -> Page {
    let model = measured.map(|local| adaptive::Model::new(doc, local));
    let bands = bands(doc);
    // Backward pagination after reopening a book probes several candidate
    // offsets. Stop after one readable slot and avoid shaping fixed captions.
    let mut rows = if first_only {
        Vec::new()
    } else {
        doc.lines
            .iter()
            .enumerate()
            .map(|(i, l)| {
                if let Some(s) = l.tune.literal.as_deref() {
                    return adaptive::fixed(l, s, model.as_ref().map(|m| (m, i)));
                }
                Row {
                    keep: true,
                    text: l.text().to_owned(),
                    ..Row::default()
                }
            })
            .collect::<Vec<_>>()
    };
    let start = start.min(book.text.len());
    let mut end = start;
    let mut remaining = bands.as_slice();
    'columns: while !remaining.is_empty() && end < book.text.len() {
        let (lane, rest) = remaining.split_at(column_length(remaining));
        remaining = rest;
        let phase = (book.row_turn as isize).rem_euclid(lane.len() as isize) as usize;
        let narrowest = lane
            .iter()
            .filter(|b| b.blocked.is_empty())
            .min_by_key(|b| b.zone.w);
        let checks = lane
            .iter()
            .filter(|b| !b.blocked.is_empty() || narrowest.is_none_or(|n| n.zone.x != b.zone.x))
            .chain(narrowest)
            .collect::<Vec<_>>();
        for (i, dest) in lane.iter().enumerate() {
            if end >= book.text.len() {
                break;
            }
            let source = &lane[(i + phase) % lane.len()];
            // The same complete row, not a second layout of its text. Only
            // a newly entering row is composed during a normal one-line turn.
            let old = prior
                .and_then(|p| {
                    let from = if start > p.start {
                        i + 1
                    } else {
                        i.checked_sub(1)?
                    };
                    p.rows.get(lane.get(from)?.fields[0])?.composed.as_ref()
                })
                .filter(|line| line.start == end && line.style == source.fields[0]);
            let line = old.cloned().unwrap_or_else(|| {
                Arc::new(layout_band(doc, book, end, source, model.as_ref(), &checks))
            });
            let (group, next) = transfer(doc, source, dest, line);
            end = next;
            if group.is_empty() {
                continue;
            }
            if first_only {
                rows.extend(group);
                break 'columns;
            }
            for (&j, row) in dest.fields.iter().zip(group) {
                rows[j] = row;
            }
        }
    }
    if !first_only {
        for i in 0..rows.len() {
            for j in 0..rows[i].layers().len() {
                let field = &rows[i].layers()[j];
                if let Some(flow) = field.flow
                    && !field.positions.is_empty()
                {
                    rows[flow.style].destination = Some(i);
                }
            }
        }
    }
    Page {
        rows,
        start,
        end,
        total: book.text.len(),
    }
}
/// Keep the source masks out of the clone. A moved field needs only font
/// data, runs and rule samples. Physical cells supply their own clipping box.
pub(super) fn moved_styles(doc: &Document, page: &Page) -> Vec<Vec<Line>> {
    if !page.rows.iter().any(|r| r.flow.is_some()) {
        return vec![];
    }
    page.rows
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let Some(flow) = r.flow else {
                return vec![];
            };
            let dst = &doc.lines[i];
            if r.positions.is_empty()
                || r.parts.is_empty() && flow.style == i && dst.zone == flow.clip
            {
                return vec![];
            }
            r.layers()
                .iter()
                .filter_map(|layer| {
                    let flow = layer.flow?;
                    let source = doc.lines.get(flow.style)?;
                    let mut fit = source.fit.clone();
                    if dst.bg != source.bg {
                        fit.background = dst.bg;
                        fit.lut = linear_lut(dst.bg, fit.foreground);
                        fit.blend = None;
                        for run in fit
                            .runs
                            .iter_mut()
                            .chain(fit.uniform_replacement.iter_mut())
                        {
                            run.lut = linear_lut(dst.bg, run.lut[255]);
                        }
                    }
                    Some(Line {
                        ink: dst.ink,
                        zone: flow.clip,
                        bg: dst.bg,
                        fg: source.fg,
                        reading: source.reading.clone(),
                        fit,
                        tune: source.tune.clone(),
                        manual: source.manual,
                        icons: layer.separators.clone(),
                        underlines: source.underlines.clone(),
                        ..Default::default()
                    })
                })
                .collect()
        })
        .collect()
}
