//! Source style boundaries and the effective styles of replacement text.
use super::*;

#[derive(Clone, Debug, PartialEq)]
pub struct DetectedSpan {
    pub start: usize,
    pub end: usize,
    pub rect: Rect,
    pub face: Face,
    pub color: Color,
    pub underline: bool,
}

pub fn detected_spans(line: &Line) -> Vec<DetectedSpan> {
    parts(line, false, None)
}

/// Editable source intervals. A cut only changes this partition; it never
/// reshapes an otherwise continuous sequence of glyphs.
pub fn effective_spans(line: &Line) -> Vec<DetectedSpan> {
    parts(line, true, None)
}

/// A page can contain more cells than the original row, e.g. when
/// narrow Latin letters replace ideographs. Use actual current positions.
pub fn display_spans(line: &Line, row: Option<&Row>) -> Vec<DetectedSpan> {
    parts(
        line,
        true,
        row.filter(|r| !r.keep && !r.positions.is_empty()),
    )
}

pub(super) fn edit_at(line: &Line, i: usize) -> Option<&SpanStyle> {
    let edits = &line.tune.styles;
    edits
        .get(edits.partition_point(|s| s.end <= i))
        .filter(|s| s.start <= i)
}

pub(super) fn override_face(line: &Line, base: &Face, edit: Option<&SpanStyle>) -> Face {
    with_overrides(Some(&line.tune), base, edit)
}

pub(super) fn with_overrides(tune: Option<&Tuning>, base: &Face, edit: Option<&SpanStyle>) -> Face {
    let mut face = base.clone();
    if let Some(name) = edit
        .and_then(|s| s.family.as_deref())
        .filter(|v| !v.is_empty())
        .or_else(|| tune.map(|t| t.family.as_str()).filter(|s| !s.is_empty()))
    {
        face.family = name.to_owned();
    }
    if let Some(size) = edit
        .and_then(|s| s.size)
        .or_else(|| tune.map(|t| t.size))
        .filter(|v| v.is_finite() && *v > 0.)
    {
        face.size = size.clamp(1., 256.);
    }
    if let Some(weight) = edit
        .and_then(|s| s.weight)
        .or_else(|| tune.map(|t| t.weight).filter(|w| *w > 0))
    {
        face.weight = weight.clamp(1, 999);
    }
    if let Some(mode) = tune.map(|t| t.mode).filter(|m| *m > 0) {
        face.mode = mode
    } else if face.outlined() && (face.family != base.family || face.weight < 600) {
        face.mode = if face.mode >= 600 { 112 } else { 12 };
    }
    face
}

pub(super) fn changes_metrics(s: &SpanStyle) -> bool {
    s.family.is_some() || s.size.is_some() || s.weight.is_some()
}

pub(super) fn reflow(
    line: &Line,
    text: &[char],
    paragraphs: bool,
    cap: usize,
) -> Option<(Vec<Face>, Vec<f64>)> {
    if !line.tune.styles.iter().any(changes_metrics) {
        return None;
    }
    let mut chars = vec![];
    let mut faces = vec![];
    let mut changed = false;
    for &c in text {
        if c == '\n' {
            if paragraphs && !chars.is_empty() {
                break;
            }
            continue;
        }
        if chars.len() >= cap {
            break;
        }
        let i = chars.len();
        let base = crate::inline::replacement_face(&line.fit, i, c);
        let face = override_face(line, base, edit_at(line, i));
        changed |= face != override_face(line, base, None);
        faces.push(face);
        chars.push(c)
    }
    if !changed {
        return None;
    }
    let mut steps = Vec::with_capacity(chars.len());
    let mut i = 0;
    let separate = super::separate_operators(line);
    while i < chars.len() {
        let mut end = i + 1;
        if chars[i].is_ascii() {
            while end < chars.len() && chars[end].is_ascii() && faces[i] == faces[end] {
                end += 1
            }
            let advance = if separate {
                crate::raster::separate_advances
            } else {
                browser_advances
            };
            if let Some(ws) = advance(&faces[i], &chars[i..end]) {
                steps.extend(ws);
                i = end;
                continue;
            }
        }
        steps.push(if chars[i] == '\u{3000}' {
            faces[i].size
        } else {
            glyph(&faces[i], chars[i], 0.).advance.max(0.1)
        });
        i += 1;
    }
    Some((faces, steps))
}

/// Apply only explicit edits, inheriting all other measured properties.
/// Width, transparency and visual cuts are independent of the shape runs.
pub(super) fn replacement(line: &Line, text: &[char]) -> Vec<StyleRun> {
    let f = &line.fit;
    let (n, t) = (text.len(), &line.tune);
    let mut original = crate::inline::replacement_runs(f, text);
    if original.is_empty() {
        original.push(StyleRun {
            start: 0,
            end: n,
            face: f.face.clone(),
            dy: 0,
            lut: f.lut,
            subpixel: f.subpixel,
        });
    }
    let mut out = Vec::<StyleRun>::new();
    for r in &original {
        let mut start = r.start;
        while start < r.end.min(n) {
            let next = t.styles.get(t.styles.partition_point(|s| s.end <= start));
            let edit = next.filter(|e| e.start <= start);
            let end = r
                .end
                .min(n)
                .min(next.map_or(n, |e| if edit.is_some() { e.end } else { e.start }));
            let face = override_face(line, &r.face, edit);
            let color = edit.and_then(|s| s.color).or(t.color).unwrap_or(r.lut[255]);
            let lut = if color == r.lut[255] && face.mode == r.face.mode {
                r.lut
            } else {
                linear_lut(line.bg, color)
            };
            let subpixel = face.subpixel() && (r.subpixel || face != r.face);
            if let Some(last) = out.last_mut()
                && last.face == face
                && last.dy == r.dy
                && last.lut == lut
                && last.subpixel == subpixel
            {
                last.end = end
            } else {
                out.push(StyleRun {
                    start,
                    end,
                    face,
                    dy: r.dy,
                    lut,
                    subpixel,
                });
            }
            start = end;
        }
    }
    out
}

/// Keep the icon at its source coordinate. A glyph wider than the remaining
/// space before an icon must move as a whole, never be sliced by the mask.
pub(super) fn avoid_icons(
    line: &Line,
    index: usize,
    start: f64,
    natural: f64,
    previous_end: f64,
    width: f64,
    extra: &mut f64,
) {
    for icon in &line.icons {
        let Some(&right) = line.fit.positions.get(icon.at) else {
            continue;
        };
        let resume = right.max(icon.rect.right() as f64) - start;
        let x = natural + *extra;
        if (index == icon.at && icon.at > 0)
            || (x < icon.rect.right() as f64 - start && x + width > icon.rect.x as f64 - start)
        {
            *extra = resume.max(previous_end) - natural;
        }
    }
}

pub(crate) fn cell_advance(line: &Line, row: Option<&Row>, i: usize, ch: char) -> f64 {
    let base = crate::inline::replacement_face(&line.fit, i, ch);
    let font = if let Some(s) = row.and_then(|r| r.adaptive_run(i)) {
        s.face.clone()
    } else if row.is_some() {
        override_face(line, base, edit_at(line, i))
    } else {
        base.clone()
    };
    let scale = row.and_then(|r| r.scales.get(i)).copied().unwrap_or(1.);
    let advance = if ch == '\u{3000}' {
        font.size
    } else {
        glyph(&font, ch, 0.).advance
    };
    advance * scale
}

pub(super) fn exclude_icons(
    line: &Line,
    row: Option<&Row>,
    start: usize,
    end: usize,
    mut rect: Rect,
) -> Rect {
    for icon in line
        .icons
        .iter()
        .filter(|_| row.is_none_or(|r| r.flow.is_none()))
        .chain(row.into_iter().flat_map(|r| &r.separators))
    {
        if icon.at == start && icon.rect.right() > rect.x {
            rect.w = (rect.right() - icon.rect.right()).max(0);
            rect.x = icon.rect.right();
        } else if icon.at == end && end > start {
            let pens = row.map_or(&line.fit.positions, |r| &r.positions);
            let text = row.map_or(line.text(), |r| &r.text);
            let mut right = rect.right().min(icon.rect.x);
            let i = end - 1;
            if let (Some(&pen), Some(ch)) = (pens.get(i), text.chars().nth(i)) {
                right = right.min((pen + cell_advance(line, row, i, ch)).ceil() as i32);
            }
            rect.w = (right - rect.x).max(0);
        }
    }
    rect
}

/// A mixed paragraph can have a different font family and optical size
/// for each script. Compare each script with its own first measurement,
/// but compare emphasis and colour across the whole editing interval.
fn continuous(line: &Line, base: &StyleRun, peer: Option<&StyleRun>, r: &StyleRun) -> bool {
    let noisy = line.fit.exact < 0.85;
    let tolerance = if noisy { 24 } else { 8 };
    if (0..3).any(|c| base.lut[255][c].abs_diff(r.lut[255][c]) > tolerance) {
        return false;
    }
    let other = peer.unwrap_or(base);
    let emphasis = (r.face.weight >= 600) != (other.face.weight >= 600);
    if line.tune.coherent {
        return !emphasis || noisy;
    }
    if peer.is_some() {
        return adaptive::same_text_style(&line.fit, other, r);
    }
    !emphasis
        && r.dy.abs_diff(base.dy) <= 3
        && r.face.size.min(base.face.size) * 1.5 >= r.face.size.max(base.face.size)
}

fn parts(line: &Line, edited: bool, row: Option<&Row>) -> Vec<DetectedSpan> {
    let n = row.map_or_else(|| line.text().chars().count(), |r| r.positions.len());
    let f = &line.fit;
    let mut edges = vec![0, n];
    let adaptive = row.and_then(|r| r.adaptive.as_ref());
    let runs = adaptive.map_or(&f.runs, |s| &s.runs);
    let unified = if adaptive.is_some() {
        None
    } else {
        f.uniform_replacement.as_ref()
    };
    let merge = edited
        && (!line.manual && line.tune.literal.is_none()
            || line.tune.coherent
            || line.tune.latin.is_some());
    // A font fallback does not imply a user-editable cut. Keep both glyph
    // faces in the renderer but group the two scripts in the editor.
    let mixed_text = if edited && runs.len() > 1 {
        let text = row.map_or(line.text(), |r| r.text.as_str());
        (line.tune.coherent
            || text.chars().any(wide) && text.chars().any(|c| c.is_ascii_alphanumeric()))
        .then(|| text.chars().collect::<Vec<_>>())
    } else {
        None
    };
    let script = |r: &StyleRun| {
        mixed_text.as_deref().map(|chars| {
            let part = &chars[r.start.min(chars.len())..r.end.min(chars.len())];
            if part.iter().copied().any(wide) {
                0
            } else if part.iter().any(char::is_ascii_alphanumeric) {
                1
            } else {
                2
            }
        })
    };
    if unified.is_none() {
        let mut first = 0;
        let mut representatives = [None; 2];
        for (i, r) in runs.iter().enumerate() {
            // Compare to the first run of the interval, so that a gradient
            // of small corrections cannot swallow a real style change.
            let channel = script(r);
            if i == 0 || {
                let p = &runs[i - 1];
                p.end != r.start
                    || if let Some(kind) = channel {
                        let peer = representatives.get(kind).copied().flatten();
                        !continuous(line, &runs[first], peer, r)
                    } else if merge && adaptive.is_none() {
                        !adaptive::same_text_style(f, &runs[first], r)
                    } else {
                        p.face != r.face || p.dy != r.dy || p.lut[255] != r.lut[255]
                    }
            } {
                first = i;
                representatives = [None; 2];
                edges.push(r.start.min(n));
            }
            if let Some(slot) = channel.and_then(|kind| representatives.get_mut(kind)) {
                slot.get_or_insert(r);
            }
            if runs.get(i + 1).is_none_or(|p| r.end != p.start) {
                edges.push(r.end.min(n))
            }
        }
    }
    for u in &line.underlines {
        edges.extend([u.start.min(n), u.end.min(n)])
    }
    edges.extend(line.icons.iter().map(|icon| icon.at.min(n)));
    if let Some(row) = row {
        edges.extend(row.separators.iter().map(|icon| icon.at.min(n)))
    }
    if edited {
        for s in &line.tune.styles {
            edges.extend([s.start.min(n), s.end.min(n)])
        }
        for s in &line.tune.segments {
            edges.extend([s.start.min(n), s.end.min(n)])
        }
        edges.extend(line.tune.cuts.iter().map(|&i| i.min(n)));
    }
    edges.sort_unstable();
    edges.dedup();
    edges
        .windows(2)
        .map(|pair| {
            let (start, end) = (pair[0], pair[1]);
            let run = unified.or_else(|| {
                let i = runs.partition_point(|s| s.end <= start);
                let first = runs.get(i).filter(|s| s.start <= start)?;
                if !merge || first.end >= end {
                    return Some(first);
                }
                // A stray initial glyph should not set the visible style
                // of the entire editable line.
                runs[i..]
                    .iter()
                    .take_while(|s| s.start < end)
                    .max_by_key(|s| {
                        (
                            script(s) == Some(0),
                            s.end.min(end).saturating_sub(s.start.max(start)),
                        )
                    })
            });
            let edit = if edited { edit_at(line, start) } else { None };
            let base = run.map_or(&f.face, |s| &s.face);
            let color = run.map_or(f.foreground, |s| s.lut[255]);
            let rect = if row.is_some() {
                visible_span(line, row, start, end)
            } else {
                segment_rect(line, start, end)
            };
            DetectedSpan {
                start,
                end,
                rect,
                face: if edited && adaptive.is_none() {
                    override_face(line, base, edit)
                } else {
                    base.clone()
                },
                color: if edited {
                    edit.and_then(|s| s.color)
                        .or(line.tune.color)
                        .unwrap_or(color)
                } else {
                    color
                },
                underline: edit.and_then(|s| s.underline).unwrap_or_else(|| {
                    line.underlines
                        .iter()
                        .any(|u| u.start <= start && start < u.end)
                }),
            }
        })
        .collect()
}
