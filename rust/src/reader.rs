//! Unicode-scalar pagination; no byte offsets escape the TXT decoder.
use crate::{
    fitting::{median, wide},
    model::*,
    pixels::*,
    raster::{browser_advances, glyph, phase_at},
};
use anyhow::{Context, Result, bail, ensure};
use image::RgbImage;
mod adaptive;
mod breaks;
pub use breaks::line_end;
mod clearance;
mod quality;
pub use adaptive::{
    AdaptiveStyle, layout_adaptive, line_faces, paginate_adaptive, refill_original,
};
pub(crate) use adaptive::{layout_measured, paginate_measured, paginate_with};
mod spans;
pub(crate) use spans::cell_advance;
pub use spans::{DetectedSpan, detected_spans, display_spans, effective_spans};
mod sampled;
mod scroll;
pub(crate) use scroll::paginate_scrolling;
pub use scroll::{ComposedLine, RowFlow};

pub fn decode(data: &[u8]) -> Result<String> {
    let s = if data.starts_with(&[255, 254, 0, 0]) || data.starts_with(&[0, 0, 254, 255]) {
        let little = data[0] == 255;
        ensure!(data.len().is_multiple_of(4), "UTF-32 编码不完整");
        data[4..]
            .chunks_exact(4)
            .map(|v| {
                let bytes = v.try_into().unwrap();
                char::from_u32(if little {
                    u32::from_le_bytes(bytes)
                } else {
                    u32::from_be_bytes(bytes)
                })
                .context("无效 UTF-32 文字")
            })
            .collect::<Result<String>>()?
    } else if data.starts_with(&[255, 254]) || data.starts_with(&[254, 255]) {
        ensure!(data.len().is_multiple_of(2), "UTF-16 编码不完整");
        let units = data[2..].chunks_exact(2).map(|p| {
            if data[0] == 255 {
                u16::from_le_bytes([p[0], p[1]])
            } else {
                u16::from_be_bytes([p[0], p[1]])
            }
        });
        char::decode_utf16(units).collect::<std::result::Result<String, _>>()?
    } else if let Ok(value) = std::str::from_utf8(data) {
        value.trim_start_matches('\u{feff}').to_owned()
    } else {
        let (v, bad) = encoding_rs::GB18030.decode_without_bom_handling(data);
        if bad {
            bail!("无法读取文本，请使用 UTF-8、GB18030 或带 BOM 的 UTF-16 文件。")
        }
        v.into_owned()
    };
    checked_text(s)
}

/// Reuse the file buffer for an ordinary UTF-8 book without BOM. On a
/// legacy encoding, fall back to the same decoder used by EPUB and tests.
pub fn decode_owned(data: Vec<u8>) -> Result<String> {
    match String::from_utf8(data) {
        Ok(s) if !s.starts_with('\u{feff}') => checked_text(s),
        Ok(s) => decode(s.as_bytes()),
        Err(error) => decode(error.as_bytes()),
    }
}
fn checked_text(s: String) -> Result<String> {
    ensure!(
        !s.contains('\0') && !s.trim().is_empty(),
        "文件为空或不是纯文本。"
    );
    Ok(if needs_normalizing(&s) {
        normalize(&s)
    } else {
        s
    })
}
fn needs_normalizing(s: &str) -> bool {
    s.contains(['\r', '\t', '\u{2028}', '\u{2029}'])
}
pub fn normalize(s: &str) -> String {
    let tabs = s.bytes().filter(|&b| b == b'\t').count();
    let mut out = String::with_capacity(s.len() + tabs);
    let mut rest = s.chars().peekable();
    while let Some(c) = rest.next() {
        match c {
            '\r' => {
                rest.next_if_eq(&'\n');
                out.push('\n')
            }
            '\u{2028}' | '\u{2029}' => out.push('\n'),
            '\t' => out.push_str("  "),
            other => out.push(other),
        }
    }
    out
}
#[derive(Clone, Default, Debug)]
pub struct Row {
    /// Reading order only. The original document keeps its measured geometry.
    pub flow: Option<RowFlow>,
    /// Multiple moving OCR fields can share one destination. The outer
    /// aggregate remains available to the line list and position controls.
    pub parts: Vec<Row>,
    /// Only the first physical box of a scrolling visual row retains its compact
    /// layout. Immutable, no captured pixel buffers or previous pages inside.
    #[doc(hidden)]
    pub composed: Option<std::sync::Arc<ComposedLine>>,
    /// For the editor: where this style is currently displayed.
    #[doc(hidden)]
    pub destination: Option<usize>,
    pub adaptive: Option<std::sync::Arc<AdaptiveStyle>>,
    /// A source divider consumes horizontal space, never a book character.
    pub separators: Vec<InlineIcon>,
    pub text: String,
    pub positions: Vec<f64>,
    pub scales: Vec<f64>,
    pub baseline: i32,
    pub clipped: bool,
    pub keep: bool,
    pub width: f64,
}
impl Row {
    fn layers(&self) -> &[Self] {
        if self.parts.is_empty() {
            std::slice::from_ref(self)
        } else {
            &self.parts
        }
    }
}
#[derive(Clone, Default, Debug)]
pub struct Page {
    pub rows: Vec<Row>,
    pub start: usize,
    pub end: usize,
    pub total: usize,
}
impl Page {
    /// Rows are indexed by original source boxes for erasure. Editing a
    /// moving style needs the inverse mapping, including split fields.
    pub fn visible_field(&self, index: usize) -> Option<&Row> {
        let row = self.rows.get(index)?;
        if let Some(index_out) = row.destination {
            return self
                .rows
                .get(index_out)?
                .layers()
                .iter()
                .find(|r| r.flow.is_some_and(|f| f.style == index));
        }
        row.flow.is_none().then_some(row)
    }
    pub fn count(&self) -> usize {
        self.rows
            .iter()
            .filter(|r| !r.keep)
            .map(|r| r.text.chars().count())
            .sum()
    }
}
#[derive(PartialEq, Eq, Clone, Copy, Default, Debug, Hash)]
pub enum Mode {
    Source,
    Proof,
    Diff,
    #[default]
    Replace,
}

/// Affects replacement glyphs only. Proof and difference views always
/// use the measured source rasterizer and colour transfer.
#[derive(
    PartialEq, Eq, Clone, Copy, Default, Debug, Hash, serde::Serialize, serde::Deserialize,
)]
pub enum Quality {
    #[default]
    Auto,
    Match,
    Clear,
}
impl Quality {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "自动",
            Self::Match => "原样匹配",
            Self::Clear => "清晰去彩边",
        }
    }
}

/// Source coordinates remain stable across pages, even when the incoming
/// script has a different advance. Prefer a clear column between two letters.
pub fn segment_rect(l: &Line, start: usize, end: usize) -> Rect {
    let f = &l.fit;
    let n = l.text().chars().count();
    let edge = |i: usize| {
        if i == 0 {
            return l.ink.x;
        }
        if i >= n {
            return l.ink.right();
        }
        let pen = f
            .positions
            .get(i)
            .copied()
            .unwrap_or(l.ink.x as f64 + l.ink.w as f64 * i as f64 / n.max(1) as f64);
        let x = pen.round() as i32;
        (x - 2..=x + 2)
            .filter(|&v| v > l.ink.x && v < l.ink.right())
            .min_by_key(|v| {
                let col = (*v - l.ink.x) as u32;
                let cut = (0..l.erase.height())
                    .filter(|&y| {
                        l.erase.get_pixel(col - 1, y)[0] > 0 && l.erase.get_pixel(col, y)[0] > 0
                    })
                    .count();
                (cut, (*v - x).abs())
            })
            .unwrap_or(x)
    };
    let x = edge(start);
    let y = l
        .underlines
        .iter()
        .filter(|u| u.start < end && u.end > start)
        .fold(l.ink.pad(0, 3), |r, u| r.union(u.rect))
        .intersect(l.zone);
    spans::exclude_icons(
        l,
        None,
        start,
        end,
        Rect::new(x, y.y, (edge(end) - x).max(0), y.h),
    )
}

/// Editing geometry follows the moved glyphs. The source box remains fixed
/// for clearing and for protected cells.
pub fn field_bounds(line: &Line, row: &Row) -> Option<Rect> {
    let clip = row.flow?.clip;
    let x = row.positions.first()?.round() as i32;
    let y = line.ink.y + row.baseline - line.fit.baseline;
    let w = if line.tune.width > 0 {
        line.tune.width
    } else {
        row.width.ceil() as i32
    };
    Some(Rect::new(x, y, w.max(1), line.ink.h).intersect(clip))
}

/// When a novel uses different widths from the source, select the visible
/// character cells. For unmodified slots prefer the gaps in the original ink.
pub fn visible_span(line: &Line, row: Option<&Row>, start: usize, end: usize) -> Rect {
    let nominal = segment_rect(line, start, end);
    if row.is_some_and(|r| r.flow.is_some())
        && line
            .tune
            .segments
            .iter()
            .any(|part| part.transparent && part.start == start && part.end == end)
    {
        return nominal;
    }
    let Some(row) = row.filter(|r| !r.keep && !r.positions.is_empty() && start < r.positions.len())
    else {
        return nominal;
    };
    let x0 = row.positions[start].round() as i32;
    let x1 = row
        .positions
        .get(end)
        .copied()
        .unwrap_or(row.positions[0] + row.width)
        .round() as i32;
    if let Some(flow) = row.flow {
        let y = line.ink.y + row.baseline - line.fit.baseline;
        return spans::exclude_icons(
            line,
            Some(row),
            start,
            end,
            Rect::new(x0, y, (x1 - x0).max(1), line.ink.h).intersect(flow.clip),
        );
    }
    if (nominal.x - x0).abs() <= 2 && (nominal.right() - x1).abs() <= 2 && line.tune.dy == 0 {
        return nominal;
    }
    spans::exclude_icons(
        line,
        Some(row),
        start,
        end,
        Rect::new(x0, nominal.y + line.tune.dy, (x1 - x0).max(1), nominal.h).intersect(line.zone),
    )
}

/// Split a selection at every change of width or transparency. A visibility
/// operation must not merge several different widths into one stretch.
pub fn segment_pieces(segments: &[Segment], start: usize, end: usize) -> Vec<Segment> {
    let plain = |start, end| Segment {
        start,
        end,
        percent: 100,
        transparent: false,
    };
    let mut out = Vec::new();
    let mut at = start;
    for s in segments {
        let left = s.start.max(at);
        let right = s.end.min(end);
        if right <= left {
            continue;
        }
        if left > at {
            out.push(plain(at, left));
        }
        out.push(Segment {
            start: left,
            end: right,
            ..s.clone()
        });
        at = right;
        if at >= end {
            break;
        }
    }
    if at < end {
        out.push(plain(at, end))
    }
    out
}

/// Change only the width attribute. A drag may cross one or more
/// transparent slots and should never reveal text in those slots.
pub fn resize_segment(t: &mut Tuning, s: &Segment) {
    for mut part in segment_pieces(&t.segments, s.start, s.end) {
        part.percent = s.percent.clamp(25, 300);
        set_segment(t, part)
    }
}

/// Replace a range while preserving adjustments on either side.
pub fn set_segment(t: &mut Tuning, edit: Segment) {
    if edit.start >= edit.end {
        return;
    }
    let mut parts = Vec::new();
    for old in t.segments.drain(..) {
        if old.end <= edit.start || old.start >= edit.end {
            parts.push(old);
            continue;
        }
        if old.start < edit.start {
            parts.push(Segment {
                end: edit.start,
                ..old.clone()
            });
        }
        if old.end > edit.end {
            parts.push(Segment {
                start: edit.end,
                ..old
            });
        }
    }
    if edit.percent != 100 || edit.transparent {
        parts.push(edit)
    }
    parts.sort_by_key(|s| s.start);
    for p in parts {
        if let Some(prev) = t.segments.last_mut()
            && prev.end == p.start
            && prev.percent == p.percent
            && prev.transparent == p.transparent
        {
            prev.end = p.end
        } else {
            t.segments.push(p)
        }
    }
}

fn repeated_slots(xs: &[f64]) -> Option<(Vec<f64>, f64)> {
    for period in 1..=32.min(xs.len() / 2) {
        let delta: Vec<_> = xs[period..].iter().zip(xs).map(|(a, b)| a - b).collect();
        let stride = median(delta.clone()).round_ties_even();
        if stride <= 0.
            || delta.iter().any(|d| (d - stride).abs() > 0.126)
            || delta.iter().map(|x| (x - stride).abs()).sum::<f64>() > 0.04 * delta.len() as f64
        {
            continue;
        }
        let phases = (0..period)
            .map(|i| {
                median(
                    xs[i..]
                        .iter()
                        .step_by(period)
                        .enumerate()
                        .map(|(k, &x)| x - stride * k as f64)
                        .collect(),
                )
            })
            .collect();
        return Some((phases, stride));
    }
    None
}

/// Natural Latin layouts in a browser round the *pen*, never the individual
/// advances. Shape a bounded prefix so kerning and ligatures survive reflow,
/// including in a large document. CJK and mixed-style runs have their own grid.
fn latin_grid(l: &Line, face: &Face) -> bool {
    l.fit.runs.is_empty()
        && (face.subpixel() || (l.fit.latin_ppem > 0 && *face == l.fit.face))
        && l.fit.subpixel
        && l.text().is_ascii()
        && !l.text().is_empty()
        && l.tune.tracking == 0.
}

/// Mono and Code variants may look identical except for operators. If a
/// source pair fitted as separate glyphs, keep that evidence across pages.
fn separate_operators(l: &Line) -> bool {
    !l.fit.shaped && crate::raster::operator_pairs(&l.text().chars().collect::<Vec<_>>())
}

fn is_shaped(l: &Line, face: &Face, row: &Row) -> bool {
    if row.adaptive.as_ref().is_some_and(|a| a.body) {
        return false;
    }
    l.fit.shaped
        || ((l.tune.styles.iter().any(spans::changes_metrics)
            || latin_grid(l, face) && row.text.is_ascii() && l.fit.tracking.abs() < 1e-6)
            && !separate_operators(l))
}

/// A mixed label often has a tabular prefix, a full-width body and a numeric
/// suffix. Keep the observed pen only while the corresponding advances agree.
/// Once any advance changes, the rest of the row must flow from the new pen.
fn same_slot(font: &Face, old: char, new: char) -> bool {
    old == new
        || ((wide(old) && wide(new)
            || old.is_ascii_digit() && new.is_ascii_digit()
            || old.is_ascii_alphabetic()
                && new.is_ascii_alphabetic()
                && crate::font_index::is_mono(&font.family))
            && (glyph(font, old, 0.).advance - glyph(font, new, 0.).advance).abs() < 0.125)
}

/// Shape Latin islands separately. An equal number of digits is not always an
/// equal physical width: proportional digits can even kern in pairs.
fn mixed_pens(l: &Line, incoming: &[char]) -> Option<Vec<f64>> {
    let f = &l.fit;
    if !f.runs.is_empty() || !f.face.subpixel() || !f.subpixel || f.positions.len() > 256 {
        return None;
    }
    let source = l.text().chars().collect::<Vec<_>>();
    if source.len() != f.positions.len() || !source.iter().any(char::is_ascii_digit) {
        return None;
    }
    if !source.iter().zip(incoming).any(|(&a, &b)| {
        a != b && a.is_ascii_digit() && b.is_ascii_digit() && !same_slot(&f.face, a, b)
    }) {
        return None;
    }
    let prefix = |chars: &[char]| -> Option<Vec<f64>> {
        let mut pen = 0.;
        let mut xs = Vec::new();
        while xs.len() < chars.len() {
            let start = xs.len();
            let ch = chars[start];
            if ch.is_ascii() {
                let end = start + chars[start..].iter().take_while(|c| c.is_ascii()).count();
                for adv in browser_advances(&f.face, &chars[start..end])? {
                    if adv == 0. {
                        return None;
                    }
                    xs.push(pen);
                    pen += adv
                }
            } else {
                xs.push(pen);
                pen += glyph(&f.face, ch, 0.).advance;
            }
        }
        Some(xs)
    };
    let xs = prefix(&source)?;
    // Only adopt a new advance model if it also explains all visible
    // positions in the original text. Retain the observed slots otherwise.
    let start = [0., -0.0625, 0.0625, -0.125, 0.125]
        .into_iter()
        .map(|d| f.x + d)
        .find(|x| {
            xs.iter()
                .zip(&source)
                .zip(&f.positions)
                .all(|((&p, &ch), &obs)| {
                    ch.is_whitespace() || (((x + p) * 4.).round() / 4. - obs).abs() < 0.01
                })
        })?;
    let len = incoming
        .iter()
        .take(512)
        .take_while(|&&c| c != '\n')
        .count();
    Some(
        prefix(&incoming[..len])?
            .into_iter()
            .map(|p| ((p + start) * 4.).round() / 4. - f.x)
            .collect(),
    )
}

pub(crate) fn layout(l: &Line, text: &[char], offset: usize, paragraphs: bool) -> (Row, usize) {
    breaks::projected(l, text, offset, paragraphs, None)
}

fn layout_projected(
    l: &Line,
    text: &[char],
    offset: usize,
    stop: usize,
    paragraphs: bool,
    model: Option<(&adaptive::Model<'_>, usize)>,
) -> (Row, usize) {
    let f = &l.fit;
    let t = &l.tune;
    let kept = || Row {
        text: l.text().to_owned(),
        keep: true,
        ..Row::default()
    };
    if !t.enabled {
        return (kept(), offset);
    }
    let face = l.face();
    let start = f.x + t.dx as f64;
    let right = l
        .icons
        .iter()
        .filter(|i| i.at == f.positions.len())
        .fold(l.zone.right(), |x, i| x.min(i.rect.x));
    let available = (right as f64 - start).max(0.);
    let inferred = if f.advance > 0. {
        f.advance
    } else {
        l.ink.w as f64
    }
    .max(1.);
    let width = available.min(if t.width > 0 {
        t.width as f64
    } else if t.limit != 0 {
        available
    } else {
        inferred
    });
    let projection = model.and_then(|(m, i)| m.prepare(i, &text[offset..], paragraphs, width));
    let guide = projection.as_ref().and_then(|p| p.column);
    let start = guide.map_or(f.x, |c| c.left + c.indent) + t.dx as f64;
    // A line fitted independently can be a few fractional advances shorter
    // than its peers. Use both measured column edges, including the original
    // indent. An explicit width or character limit always takes precedence.
    let column = guide.filter(|c| {
        t.width == 0
            && t.limit == 0
            && t.align == Align::Left
            && c.pitch > 0.
            && c.line_gap > 0.
            && c.right > c.left + c.indent
    });
    let width = column
        .map_or(width, |c| c.right - c.left - c.indent)
        .min((right as f64 - start).max(0.));
    let compatible =
        projection.is_none() && face == f.face && t.tracking == 0. && !f.positions.is_empty();
    let original = compatible
        && text[offset..]
            .iter()
            .copied()
            .take(f.positions.len())
            .eq(l.text().chars());
    let source_all_wide = l.text().chars().all(wide);
    let mut grid = compatible && source_all_wide;
    let mut precise = if compatible
        && !original
        && t.segments.is_empty()
        && t.styles.is_empty()
        && l.icons.is_empty()
    {
        crate::spacing::cjk::grid(f, &l.text().chars().collect::<Vec<_>>())
    } else {
        None
    };
    // A measured row uses its own pen cadence even if the surrounding
    // paragraph chose a different grid. Keep already verified browser pens.
    let local_pitch = model.and_then(|(m, i)| m.line_pitch(i));
    let mut measured_pitch = local_pitch
        .filter(|_| {
            projection.is_none()
                && !original
                && precise.is_none()
                && t.segments.is_empty()
                && t.styles.is_empty()
                && l.icons.is_empty()
                && source_all_wide
                && face == f.face
                && f.runs
                    .iter()
                    .all(|run| (run.face.size - face.size).abs() < 0.05)
        })
        .map(|p| (p + t.tracking).max(0.5));
    let mut mixed = compatible
        && !source_all_wide
        && !original
        && !l.text().is_ascii()
        && text[offset..]
            .iter()
            .copied()
            .take(f.positions.len())
            .take_while(|&c| c != '\n')
            .any(|c| !wide(c));
    let mut source_chars = l.text().chars();
    let adjusted = if compatible
        && !original
        && (!source_all_wide || f.uniform_replacement.is_some())
        && !f.runs.is_empty()
    {
        let incoming = &text[offset..];
        let n = incoming
            .iter()
            .take(1024)
            .take_while(|&&ch| ch != '\n')
            .count();
        crate::inline::run_positions(f, &l.text().chars().collect::<Vec<_>>(), &incoming[..n])
    } else {
        mixed.then(|| mixed_pens(l, &text[offset..])).flatten()
    };
    let latin = projection.is_none()
        && latin_grid(l, &face)
        && !original
        && text.get(offset).is_some_and(char::is_ascii);
    let shaped = if latin {
        let cap = ((width * 2.).ceil() as usize + 4).min(4096);
        let cap = if t.limit > 0 { cap.min(t.limit) } else { cap };
        let mut prefix = Vec::new();
        for &ch in &text[offset..] {
            if ch == '\n' {
                if paragraphs && !prefix.is_empty() {
                    break;
                }
                continue;
            }
            if prefix.len() >= cap || !ch.is_ascii() {
                break;
            }
            prefix.push(ch);
        }
        let plain = separate_operators(l);
        (if face == f.face && f.latin_ppem > 0 {
            if plain || f.tracking.abs() > 1e-6 && !f.shaped {
                crate::fitting::hinted_separate(&face, &prefix, f.latin_ppem)
            } else {
                crate::fitting::hinted_widths(&face, &prefix, f.latin_ppem)
            }
        } else if plain || !f.shaped && (f.tracking + t.tracking).abs() >= 1e-6 {
            crate::raster::separate_advances(&face, &prefix)
        } else {
            browser_advances(&face, &prefix)
        })
        .filter(|values| f.shaped || f.tracking.abs() < 1e-6 || !values.contains(&0.))
    } else {
        None
    };
    let mut row = Row {
        baseline: projection.as_ref().map_or(f.baseline, |p| p.baseline) + t.dy,
        ..Row::default()
    };
    let cap = ((width * 4.).ceil() as usize + 4).min(10_000);
    let edited = if projection.is_some() {
        None
    } else {
        spans::reflow(
            l,
            &text[offset..],
            paragraphs,
            if t.limit > 0 { t.limit.min(cap) } else { cap },
        )
    };
    let (mut pos, mut regular, mut extra) = (offset, 0., 0.);
    let trailing_space = !original
        && stop == text.len()
        && t.literal.is_none()
        && text.last().is_some_and(|c| c.is_whitespace());
    let mut spacing = false;
    let cycle = std::cell::OnceCell::new();
    let protect_spacing = model.is_some() && !original && t.literal.is_none();
    // A browser pen may sit outside the box when the first glyph has a
    // large bearing. The replacement may fill that gap with a solid stem.
    // Keep hand-positioned spans and original pixels out of this correction.
    let guard_edges = protect_spacing
        && !l.manual
        && t.dx == 0
        && t.align == Align::Left
        && t.segments.is_empty()
        && t.styles.is_empty();
    let mut previous_cell = None;
    // Markers are fixed to source pixels. A later centering shift must
    // not push the preceding text back underneath a protected icon.
    let mut free_shift = f64::INFINITY;
    let reserved = if protect_spacing && t.align != Align::Left {
        let mut marks = l.icons.iter().map(|m| m.rect).collect::<Vec<_>>();
        if let Some(p) = &projection {
            marks.extend(p.markers(&[]).into_iter().map(|m| m.rect));
        }
        marks
    } else {
        Vec::new()
    };
    // A punctuation break is a pen limit. Preserve the full lookahead used
    // to choose the face and measure the line, including any interior spaces.
    while pos < stop {
        let c = text[pos];
        let n = row.positions.len();
        // The final paragraph separator and its indentation belong to
        // the last readable page. Preserve literal captions verbatim and
        // leave book offsets untouched. Check each whitespace run once.
        if trailing_space && c.is_whitespace() {
            if !spacing && text[pos..].iter().all(|ch| ch.is_whitespace()) {
                pos = text.len();
                break;
            }
            spacing = true;
        } else {
            spacing = false;
        }
        if c == '\n' {
            pos += 1;
            if paragraphs && n > 0 {
                break;
            }
            continue;
        }
        if t.limit > 0 && n >= t.limit {
            break;
        }
        grid = grid && wide(c);
        let projected = projection.as_ref().and_then(|p| p.at(n));
        let font = if let Some((font, _)) = projected {
            font
        } else if crate::plain::is_slot(l) {
            crate::plain::script_face(l, &face, c)
        } else if face == f.face && !f.runs.is_empty() {
            crate::inline::replacement_face(f, n, c)
        } else {
            &face
        };
        mixed = mixed
            && source_chars
                .next()
                .is_some_and(|old| same_slot(font, old, c));
        precise = precise.filter(|g| g.accepts(font, c));
        measured_pitch = measured_pitch
            .filter(|_| wide(c) && (glyph(font, c, 0.).advance - font.size).abs() < 0.01);
        let x = if let Some(pitch) = measured_pitch {
            let pen = start + n as f64 * pitch;
            if f.subpixel {
                (pen * 4.).round() / 4. - start
            } else {
                pen - start
            }
        } else if let Some(g) = precise {
            g.pen(n) - f.x
        } else if let Some(&p) = adjusted.as_ref().and_then(|a| a.get(n)) {
            p
        } else if (grid || original || mixed) && n < f.positions.len() {
            f.positions[n] - f.x
        } else if grid
            && let Some((base, stride)) = cycle.get_or_init(|| repeated_slots(&f.positions))
        {
            base[n % base.len()] + (n / base.len()) as f64 * stride - f.x
        } else {
            regular
        };
        let advance = if original
            && t.width == 0
            && !f.runs.is_empty()
            && t.segments.is_empty()
            && t.styles.is_empty()
            && n + 1 == f.positions.len()
        {
            // Preserve a measured mixed-script pen trajectory when the
            // text is unchanged. The nominal width of the final glyph may
            // exceed its actual trailing bearing in the captured client.
            (f.x + inferred - f.positions[n]).max(0.)
        } else if let Some((_, advance)) = projected {
            advance
        } else if let Some(&advance) = shaped.as_ref().and_then(|run| run.get(n)) {
            advance
        } else if c == '\u{3000}' {
            font.size
        } else {
            glyph(font, c, 0.).advance.max(0.1)
        };
        let painted = edited
            .as_ref()
            .and_then(|(fonts, _)| fonts.get(n))
            .unwrap_or(font);
        let adjusted_advance = edited
            .as_ref()
            .and_then(|(_, steps)| steps.get(n))
            .copied()
            .unwrap_or(advance);
        let scale = t
            .segments
            .iter()
            .find(|s| s.start <= n && n < s.end)
            .map_or(1., |s| f64::from(s.percent.clamp(25, 300)) / 100.);
        let cell = clearance::Cell {
            ch: c,
            face: painted,
            scale,
        };
        let quantize = |pen: f64| projection.as_ref().map_or(pen, |p| p.snap(n, pen));
        let natural = if protect_spacing && let Some((last, pen)) = previous_cell {
            let candidate = start + x + extra;
            let safe = if (precise.is_some()
                || measured_pitch.is_some()
                || (projected.is_some() && local_pitch.is_some()))
                && cell.fits_grid(last, pen, quantize(candidate))
            {
                candidate
            } else {
                cell.safe_after(last, pen, candidate, quantize)
            };
            x + (safe - candidate)
        } else {
            x
        };
        if guard_edges
            && n == 0
            && start + natural < l.zone.x as f64 + painted.size * 0.5
            && let Some((first, _)) = cell.core(quantize(start + natural))
        {
            extra += (l.zone.x - first).max(0) as f64;
        }
        if !l.icons.is_empty() {
            spans::avoid_icons(
                l,
                n,
                start,
                natural,
                row.width,
                adjusted_advance * scale,
                &mut extra,
            );
        }
        if let Some(p) = &projection {
            p.skip_dividers(start + natural, adjusted_advance * scale, &mut extra);
        }
        let x = natural + extra;
        // Positive tracking is whitespace between pens. The last glyph
        // should not be pushed to the next row just for its trailing gap.
        let outer = if projected.is_some()
            && wide(c)
            && scale == 1.
            && t.tracking == 0.
            && t.styles.is_empty()
            && t.segments.is_empty()
        {
            adjusted_advance.min(painted.size)
        } else {
            adjusted_advance
        };
        let mut end = x + outer * scale;
        if end > width + 0.55 {
            let sp = if projected.is_some() {
                painted.subpixel()
            } else {
                f.subpixel
            };
            let (ix, p) = phase_at(quantize(start + x), sp);
            let g = glyph(painted, c, p);
            if !((scale == 1.)
                && breaks::can_hang(c)
                && g.present
                && g.w() > 0
                && (ix + g.left + g.w()) as f64 <= start + width + 0.5)
            {
                row.clipped = t.limit > 0 || n == 0 || t.literal.is_some();
                break;
            }
            // The excess is blank bearing. Subtracting it again during
            // centre/right alignment would crop the first character.
            end = width;
        }
        // Logical advances do not include the ink overhang. A last glyph
        // painted across a clipping edge would lose part of a stroke.
        if guard_edges
            && start + end > right as f64 - painted.size * 0.5
            && cell
                .core(quantize(start + x))
                .is_some_and(|(_, last)| last > right)
        {
            row.clipped = t.limit > 0 || n == 0;
            break;
        }
        // Mixed-width Blink text uses a quarter-pixel ink grid. Quantize
        // the absolute pen, retaining its unsnapped advance for the next slot.
        let snap = !original
            && !source_all_wide
            && !mixed
            && compatible
            && wide(c)
            && f.subpixel
            && matches!(f.face.mode, 12 | 13 | 45);
        row.positions.push(if snap {
            ((start + x) * 4.).round() / 4. - start
        } else {
            x
        });
        for marker in &reserved {
            let stop = marker.x as f64 - start;
            if stop > x {
                free_shift = free_shift.min((stop - end - 0.5).max(0.));
            }
        }
        previous_cell = Some((cell, quantize(start + x)));
        row.text.push(c);
        if !t.segments.is_empty() {
            row.scales.push(scale);
        }
        // Preserve fractional placements exactly if no metric edit is active.
        extra += adjusted_advance * (scale - 1.) + (adjusted_advance - advance);
        row.width = end;
        pos += 1;
        regular = if advance == 0. {
            natural + advance
        } else {
            (natural + 0.5).max(
                natural + advance + if projected.is_some() { 0. } else { f.tracking } + t.tracking,
            )
        };
    }
    if row.text.trim().is_empty() && t.literal.is_none() {
        // A short slot may be filled by indentation alone. Retry it at
        // the first visible scalar, leaving ordinary indentation intact.
        // That scalar cannot enter this branch a second time with a skip.
        if let Some(skip) = text[pos..stop].iter().position(|c| !c.is_whitespace())
            && pos + skip > offset
        {
            return layout_projected(l, text, pos + skip, stop, paragraphs, model);
        }
        return (
            Row {
                clipped: row.clipped,
                ..kept()
            },
            pos,
        );
    }
    let span = width.min(if t.width > 0 {
        t.width as f64
    } else {
        row.width.max(inferred)
    });
    let shift = (span - row.width)
        * match t.align {
            Align::Left => 0.,
            Align::Center => 0.5,
            Align::Right => 1.,
        };
    let dx = start + shift.min(free_shift);
    let quarter = latin && row.text.is_ascii();
    let shifts = if quarter && compatible && f.tracking.abs() < 1e-6 && edited.is_none() {
        crate::raster::mono_offsets(&face, &row.text.chars().collect::<Vec<_>>())
    } else {
        None
    };
    for (i, x) in row.positions.iter_mut().enumerate() {
        *x += dx;
        if let Some(p) = &projection {
            *x = p.snap(i, *x);
        } else if quarter {
            if let Some(&shift) = shifts.as_ref().and_then(|v| v.get(i)) {
                *x += shift * row.scales.get(i).copied().unwrap_or(1.);
            }
            *x = (*x * 4.).round() / 4.;
        }
    }
    if let Some(p) = projection {
        row.separators = p.markers(&row.positions);
        row.adaptive = Some(p.finish(row.positions.len()));
    }
    (row, pos)
}

pub fn paginate(doc: &Document, text: &[char], start: usize, paragraphs: bool) -> Page {
    paginate_with(doc, text, start, paragraphs, None, None)
}

pub(crate) fn raster_path(row: &Row, line: &Line, quality: Quality) -> &'static str {
    if row.keep || !line.tune.enabled {
        return "keep";
    }
    match quality::choose(quality, line, row, &line.face()) {
        None => "native",
        Some(quality::Policy::Body) => "body-gray",
        Some(quality::Policy::Whole) => "clear",
        Some(quality::Policy::Scaled) => "scaled",
    }
}

pub fn render(doc: &Document, page: &Page, mode: Mode) -> RgbImage {
    render_with_quality(doc, page, mode, Quality::Match)
}

pub fn render_with_quality(doc: &Document, page: &Page, mode: Mode, quality: Quality) -> RgbImage {
    if mode == Mode::Replace
        && let Some((mask, color)) = crate::plain::overlay_ink(doc, page)
    {
        return crate::plain::preview(&doc.source, &mask, color);
    }
    let mut out = doc.source.clone();
    if mode == Mode::Source {
        return out;
    }
    let proof = matches!(mode, Mode::Proof | Mode::Diff);
    let mut jobs = vec![];
    let moved = if proof {
        Vec::new()
    } else {
        scroll::moved_styles(doc, page)
    };
    for (i, l) in doc.lines.iter().enumerate() {
        let f = &l.fit;
        let r = if proof {
            if f.positions.is_empty() {
                continue;
            }
            Row {
                text: l.text().to_owned(),
                positions: f.positions.clone(),
                baseline: f.baseline,
                ..Row::default()
            }
        } else {
            let Some(row) = page.rows.get(i) else {
                continue;
            };
            if row.keep {
                continue;
            }
            row.clone()
        };
        for (x, y, m) in l.erase.enumerate_pixels() {
            if m[0] != 0 {
                out.put_pixel(
                    l.ink.x as u32 + x,
                    l.ink.y as u32 + y,
                    *l.fill.get_pixel(x, y),
                )
            }
        }
        crate::inline::rules::erase(&mut out, l);
        let mut add = |j, row: Row| {
            let l = moved.get(i).and_then(|v| v.get(j)).unwrap_or(l);
            let face = if proof { f.face.clone() } else { l.face() };
            let policy = if proof {
                None
            } else {
                quality::choose(quality, l, &row, &face)
            };
            jobs.push((l, row, face, policy));
        };
        if r.parts.is_empty() {
            add(0, r);
        } else {
            for (j, part) in r.parts.into_iter().enumerate() {
                add(j, part);
            }
        }
    }
    if !proof && quality != Quality::Match {
        quality::warm(&jobs);
    }
    let samples = if quality == Quality::Auto && !proof {
        sampled::Bank::new(doc, page)
    } else {
        sampled::Bank::default()
    };
    for (l, r, face, policy) in jobs {
        if r.positions.is_empty() {
            continue;
        }
        let f = &l.fit;
        let t = &l.tune;
        let tallest = if f.face == face {
            f.runs.iter().fold(face.size, |size, run| {
                size.max(run.face.size + run.dy.unsigned_abs() as f64)
            })
        } else {
            face.size
        };
        let tallest = if let Some(body) = &r.adaptive {
            body.runs.iter().fold(tallest, |s, r| s.max(r.face.size))
        } else if proof {
            tallest
        } else {
            t.styles
                .iter()
                .filter_map(|s| s.size)
                .fold(tallest, f64::max)
        };
        let pad = tallest.ceil().clamp(1., 256.) as i32 + 4;
        let x0 = r.positions[0] as i32 - pad;
        let x1 = *r.positions.last().unwrap() as i32
            + if r.scales.is_empty() {
                2 * pad
            } else {
                4 * pad
            };
        let area = Rect::new(x0, r.baseline - 2 * pad, x1 - x0, 3 * pad)
            .intersect(l.zone)
            .intersect(Rect::image(&out));
        if area.area() == 0 {
            continue;
        }
        let mut im = crop(&out, area);
        let grid = image::imageops::crop_imm(
            &doc.grid,
            area.x as _,
            area.y as _,
            area.w as _,
            area.h as _,
        )
        .to_image();
        let mut chars: Vec<char> = r.text.chars().collect();
        let adjust =
            !proof && face.subpixel() && (t.tracking.fract() != 0. || t.size.fract() != 0.);
        let override_lut = !proof
            && (face.mode != f.face.mode || t.color.is_some_and(|color| color != f.foreground));
        let sprites = if r.adaptive.is_some() {
            vec![]
        } else {
            samples.select(l, &r, &mut chars, area, &im, &grid)
        };
        let edits = (!proof && r.adaptive.is_none() && !t.styles.is_empty())
            .then(|| spans::replacement(l, &chars));
        let customized = r
            .adaptive
            .as_ref()
            .map(|a| a.runs.as_slice())
            .or(edits.as_deref());
        crate::inline::rules::render(
            &doc.source,
            &mut im,
            area,
            l,
            (!proof).then_some(&r),
            Some(&grid),
            false,
        );
        if let Some(policy) = policy {
            let mut target = quality::Target {
                source: &doc.source,
                image: &mut im,
                area,
                protected: &grid,
                row: &r,
                text: &chars,
                policy,
            };
            if let Some(runs) = customized {
                target.draw_edited(l, runs, adjust)
            } else {
                target.draw(l, &face, adjust, override_lut)
            }
        } else if let Some(runs) = customized {
            paint_runs_scaled(
                &mut im,
                area,
                &chars,
                &r.positions,
                r.baseline,
                runs,
                Some(&grid),
                adjust,
                is_shaped(l, &face, &r),
                &r.scales,
            );
        } else if !f.runs.is_empty() && f.face == face && !override_lut {
            // A fallback used for different content must not replace the
            // measured Latin glyphs when a book line equals the source.
            let adjusted =
                (!proof && r.text != l.text()).then(|| crate::inline::replacement_runs(f, &chars));
            paint_runs_scaled(
                &mut im,
                area,
                &chars,
                &r.positions,
                r.baseline,
                adjusted.as_ref().unwrap_or(&f.runs),
                Some(&grid),
                adjust,
                f.shaped,
                &r.scales,
            )
        } else {
            let (mut mask, overs) = draw_scaled(
                area,
                &face,
                &chars,
                &r.positions,
                r.baseline,
                f.subpixel || adjust,
                face.subpixel() || f.latin_ppem != 0,
                f.shaped || !proof && is_shaped(l, &face, &r),
                &r.scales,
            );
            suppress(&mut mask, &grid);
            if override_lut {
                paint(
                    &mut im,
                    &mask,
                    &linear_lut(f.background, t.color.unwrap_or(f.foreground)),
                    None,
                    &overs,
                )
            } else {
                paint(&mut im, &mask, &f.lut, f.blend.as_ref(), &overs)
            }
        }
        for glyph in sprites {
            glyph.paint(&mut im, area)
        }
        crate::inline::rules::render(
            &doc.source,
            &mut im,
            area,
            l,
            (!proof).then_some(&r),
            Some(&grid),
            true,
        );
        image::imageops::replace(&mut out, &im, area.x as _, area.y as _);
    }
    if mode == Mode::Replace {
        let dividers = page
            .rows
            .iter()
            .filter(|r| !r.keep)
            .flat_map(|r| r.separators.iter().map(|m| &m.rect));
        for rect in doc
            .holes
            .iter()
            .chain(doc.icon_groups.iter().flatten())
            .chain(dividers)
        {
            let b = rect.intersect(Rect::image(&out));
            if b.area() > 0 {
                image::imageops::replace(&mut out, &crop(&doc.source, b), b.x as i64, b.y as i64);
            }
        }
        for (i, l) in doc.lines.iter().enumerate() {
            for s in l.tune.segments.iter().filter(|s| s.transparent) {
                let b =
                    visible_span(l, page.rows.get(i), s.start, s.end).intersect(Rect::image(&out));
                if b.area() > 0 {
                    image::imageops::replace(
                        &mut out,
                        &crop(&doc.source, b),
                        b.x as i64,
                        b.y as i64,
                    );
                }
            }
        }
    }
    if mode == Mode::Diff {
        for (p, orig) in out.pixels_mut().zip(doc.source.pixels()) {
            p.0 = if p != orig {
                [220, 37, 65]
            } else {
                orig.0.map(|v| 184 + (v as f64 * 0.28) as u8)
            }
        }
    }
    out
}

#[derive(Default)]
pub struct Reader {
    pub text: Vec<char>,
    pub offset: usize,
    pub paragraphs: bool,
    pub history: Vec<usize>,
    /// Independent of the bounded list of reversible offsets.
    pub row_turn: usize,
    /// A user-selected position can split a logical line in the middle.
    pub row_anchor: usize,
}
impl Reader {
    pub fn new(text: &str, paragraphs: bool) -> Self {
        let normalized;
        let text = if needs_normalizing(text) {
            normalized = normalize(text);
            &normalized
        } else {
            text
        };
        let mut chars = Vec::with_capacity(text.chars().count());
        chars.extend(text.chars());
        Self {
            text: chars,
            paragraphs,
            ..Default::default()
        }
    }
    pub fn seek(&mut self, n: usize) {
        self.offset = n.min(self.text.len().saturating_sub(1));
        // Older versions could save an offset inside trailing whitespace.
        if self.text[self.offset..].iter().all(|c| c.is_whitespace()) {
            self.offset = self.text[..self.offset]
                .iter()
                .rposition(|c| !c.is_whitespace())
                .unwrap_or(0);
        }
        self.reset_history()
    }
    pub fn reset_history(&mut self) {
        self.row_turn = 0;
        self.reflow_here();
    }
    /// A font or width edit invalidates prior breakpoints without moving
    /// the selected logical line to a different place on the desktop.
    pub fn reflow_here(&mut self) {
        self.row_anchor = self.offset;
        self.history.clear()
    }
    pub fn current(&self, doc: &Document) -> Page {
        paginate(doc, &self.text, self.offset, self.paragraphs)
    }
    pub fn next(&mut self, page: &Page) -> bool {
        if page.end <= self.offset || page.end >= self.text.len() {
            return false;
        }
        self.history.push(self.offset);
        self.offset = page.end;
        true
    }
    pub fn prev(&mut self, doc: &Document) -> bool {
        self.previous_with(doc, paginate)
    }
    pub(crate) fn prev_measured(&mut self, doc: &Document) -> bool {
        self.previous_with(doc, paginate_measured)
    }
    pub fn prev_adaptive(&mut self, doc: &Document) -> bool {
        self.previous_with(doc, paginate_adaptive)
    }
    fn previous_with(
        &mut self,
        doc: &Document,
        paginator: fn(&Document, &[char], usize, bool) -> Page,
    ) -> bool {
        if self.offset == 0 {
            return false;
        }
        if let Some(n) = self.history.pop() {
            self.offset = n;
            return true;
        }
        let mut hi = self.offset;
        let mut lo = 0;
        while lo < hi {
            let mid = (lo + hi) / 2;
            if paginator(doc, &self.text, mid, self.paragraphs).end < self.offset {
                lo = mid + 1
            } else {
                hi = mid
            }
        }
        if lo == self.offset {
            return false;
        }
        self.offset = lo;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn txt() {
        assert_eq!(decode(b"\xef\xbb\xbfOne\r\nTwo").unwrap(), "One\nTwo");
        assert_eq!(decode(&[0xff, 0xfe, 0x2d, 0x4e]).unwrap(), "中");
        assert_eq!(decode(&[0xd6, 0xd0, 0xce, 0xc4]).unwrap(), "中文");
        assert!(decode(&[0; 16]).is_err());
    }
    #[test]
    fn slots() {
        let mut xs = vec![];
        for i in 0..4 {
            for x in [24.25, 39.5, 55., 70.5, 85.75] {
                xs.push(i as f64 * 77. + x)
            }
        }
        let (base, stride) = repeated_slots(&xs).unwrap();
        assert_eq!(stride, 77.);
        assert_eq!(base[0] + stride * 4., 332.25);
    }
}
