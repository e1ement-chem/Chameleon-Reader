//! Model the Chinese reading face from visible text in this column.
//! Only the book projection changes. The OCR evidence, measurements, proof
//! and fixed captions retain their original runs and pen positions.
use super::*;
use crate::raster::{DEFAULT_FONT, nominal_ids};
use std::sync::Arc;
mod body;
mod geometry;

#[derive(Clone, Copy, Debug)]
pub(super) struct ColumnGuide {
    pub(super) left: f64,
    pub(super) right: f64,
    pub(super) indent: f64,
    pub(super) pitch: f64,
    pub(super) line_gap: f64,
}

#[derive(Clone, Debug)]
pub struct AdaptiveStyle {
    pub runs: Vec<StyleRun>,
    pub(crate) reliable: bool,
    pub(crate) body: bool,
}

impl Row {
    /// Effective replacement metrics for the character at this scalar index.
    /// None means that the source's ordinary style resolution is in use.
    pub fn adaptive_run(&self, i: usize) -> Option<&StyleRun> {
        let runs = &self.adaptive.as_ref()?.runs;
        runs.get(runs.partition_point(|r| r.end <= i))
            .filter(|s| s.start <= i)
    }
}

fn han(c: char) -> bool {
    matches!(c as u32,0x3400..=0x9fff|0xf900..=0xfaff|0x20000..=0x323af)
}

fn latin_letter(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c as u32, 0xc0..=0x024f) && c.is_alphabetic()
}

fn same_word(c: char) -> bool {
    c.is_ascii() || latin_letter(c) || matches!(c, '\u{a0}' | '\u{2019}')
}

fn has_chinese(f: &Face) -> bool {
    type FamilyProbe = (u64, std::collections::HashMap<String, Vec<(i32, bool)>>);
    thread_local! {
        static KNOWN:std::cell::RefCell<FamilyProbe>=Default::default();
    }
    KNOWN.with_borrow_mut(|cache| {
        let generation = crate::font_index::generation();
        if cache.0 != generation {
            cache.0 = generation;
            cache.1.clear()
        }
        if let Some(weights) = cache.1.get(&f.family)
            && let Some((_, value)) = weights.iter().find(|(w, _)| *w == f.weight)
        {
            return *value;
        }
        let value = nominal_ids(&f.family, f.weight, &['中', '文', '的', '人'])
            .is_some_and(|v| v.iter().all(|&id| id != 0));
        cache
            .1
            .entry(f.family.clone())
            .or_default()
            .push((f.weight, value));
        value
    })
}

/// One visible editing region can span several fitted anti-aliasing
/// profiles. Never let a visible change in emphasis or colour disappear.
pub(super) fn same_text_style(fit: &Fit, a: &StyleRun, b: &StyleRun) -> bool {
    // A poor fit often reports a bold or tinted stroke for just one
    // character. Restrict this tolerance to visibly fragmented rows.
    let speck = fit.exact < 0.85
        && fit.runs.len() >= 5
        && fit.runs.len() * 4 >= fit.positions.len()
        && (a.end.saturating_sub(a.start) == 1 || b.end.saturating_sub(b.start) == 1);
    (body::family(&a.face) == body::family(&b.face)
        || speck && has_chinese(&a.face) && has_chinese(&b.face))
        && (a.face.size - b.face.size).abs() <= 1.
        && (speck
            || a.face.weight.abs_diff(b.face.weight) <= 100
                && (a.face.weight >= 600) == (b.face.weight >= 600))
        && a.dy.abs_diff(b.dy) <= if speck { 2 } else { 1 }
        && body::difference(a.lut[255], b.lut[255]) <= if speck { 44 } else { 6 }
}

#[derive(Default)]
struct Accent<'a> {
    face: Option<&'a Face>,
    color: Option<Color>,
}

#[derive(Clone, Copy)]
struct Ink<'a> {
    face: &'a Face,
    lut: &'a Lut,
    dy: i32,
}
impl<'a> Ink<'a> {
    fn at(f: &'a Fit, index: usize) -> Self {
        if let Some(r) = f.uniform_replacement.as_ref().or_else(|| {
            f.runs
                .get(f.runs.partition_point(|r| r.end <= index))
                .filter(|r| r.start <= index)
        }) {
            Self {
                face: &r.face,
                lut: &r.lut,
                dy: r.dy,
            }
        } else {
            Self {
                face: &f.face,
                lut: &f.lut,
                dy: 0,
            }
        }
    }
}
#[derive(Clone, Copy)]
struct Observation<'a> {
    line: &'a Line,
    ink: Ink<'a>,
    latin: Option<Ink<'a>>,
    pitch: f64,
    measurement: Option<crate::spacing::SpacingEstimate>,
    ascii: usize,
    han: usize,
    letters: usize,
    mixed_sizes: bool,
    tiny_island: bool,
}
impl<'a> Observation<'a> {
    fn measure(l: &'a Line) -> Self {
        let f = &l.fit;
        let mut ink = Ink::at(f, 0);
        let mut ascii = 0;
        let mut count = 0usize;
        let mut max_size = 0_f64;
        // A font fallback is a property of the script. It does not start
        // a new editing interval or occupy fixed positions in the book.
        let mut scored = Vec::<(Ink<'_>, [usize; 2])>::new();
        for (i, ch) in l.text().chars().enumerate() {
            if han(ch) {
                count += 1
            } else if latin_letter(ch) {
                ascii += 1
            } else {
                continue;
            }
            let style = Ink::at(f, i);
            max_size = max_size.max(style.face.size);
            let slot = usize::from(!han(ch));
            let score = if ch.is_ascii_digit() { 1 } else { 2 };
            if let Some((_, votes)) = scored.iter_mut().find(|(s, _)| {
                s.face == style.face && s.lut[255] == style.lut[255] && s.dy == style.dy
            }) {
                votes[slot] += score;
            } else {
                let mut votes = [0; 2];
                votes[slot] = score;
                scored.push((style, votes));
            }
        }
        let chinese = scored
            .iter()
            .rev()
            .filter(|(_, votes)| votes[0] > 0)
            .max_by_key(|(_, votes)| votes[0])
            .map(|(style, _)| *style);
        // If a smaller, bold abbreviation and ordinary Latin words coexist,
        // prefer the words as the Latin companion, not the abbreviation.
        let latin = scored
            .iter()
            .rev()
            .filter(|(_, votes)| votes[1] > 0)
            .max_by_key(|(s, votes)| {
                let ordinary = chinese.is_some_and(|main| {
                    (s.face.weight >= 600) == (main.face.weight >= 600)
                        && body::difference(s.lut[255], main.lut[255]) <= 12
                });
                votes[1] * (if ordinary { 3 } else { 1 })
            })
            .map(|(style, _)| *style);
        ink = chinese.or(latin).unwrap_or(ink);
        // Keep only scalar widths. Ink observations hold three machine
        // words per character and are unnecessary after selecting a face.
        let mut widths = Vec::with_capacity(count.saturating_sub(1));
        let mut previous = false;
        for (i, ch) in l.text().chars().take(f.positions.len()).enumerate() {
            let current = han(ch) && (f.runs.is_empty() || Ink::at(f, i).face == ink.face);
            if previous && current {
                let w = f.positions[i] - f.positions[i - 1];
                if (w - ink.face.size).abs() < ink.face.size * 0.15 {
                    widths.push(w);
                }
            }
            previous = current;
        }
        let stride = if widths.is_empty() {
            ink.face.size + f.tracking.clamp(-0.75, 0.75)
        } else {
            let mid = widths.len() / 2;
            *widths.select_nth_unstable_by(mid, f64::total_cmp).1
        };
        let measurement = crate::spacing::estimate(l).filter(|m| {
            m.reliable
                && m.pitch.is_finite()
                && (m.advance - ink.face.size).abs() <= ink.face.size * 0.15
        });
        // The width of a short, smaller phrase biases a whole-line average.
        // If the dominant size has its own repeated cadence, keep those
        // measured pens together when flattening the style.
        let mut pitch = measurement.map_or(stride, |m| m.pitch);
        if f.runs.len() > 1 && ascii == 0 {
            if widths.len() >= 3
                && widths.iter().all(|&dx| (dx - stride).abs() < 0.01)
                && f.runs
                    .iter()
                    .any(|r| (r.face.size - ink.face.size).abs() > 0.5)
            {
                pitch = stride;
            } else if f.exact < 0.85
                && f.runs.len() * 4 >= f.positions.len()
                && (pitch - ink.face.size).abs() < 0.20
            {
                pitch = ink.face.size;
            }
        }
        let tiny_island = f.runs.windows(3).any(|s| {
            s[1].end.saturating_sub(s[1].start) <= 2
                && s[0].face == s[2].face
                && (s[1].face.weight.abs_diff(s[0].face.weight) > 125
                    || (s[1].face.size - s[0].face.size).abs() > 1.5)
        });
        Self {
            line: l,
            ink,
            latin,
            pitch,
            measurement,
            ascii,
            han: count,
            letters: ascii + count,
            mixed_sizes: max_size > ink.face.size + 1.,
            tiny_island,
        }
    }
    fn baseline(self) -> i32 {
        self.line.fit.baseline + self.ink.dy
    }

    fn latin_face(self) -> Option<Face> {
        let tune = &self.line.tune;
        if let Some(face) = &tune.latin {
            return Some(face.clone());
        }
        let mut face = self.latin?.face.clone();
        if tune.coherent && self.han > 0 {
            face.size = self.ink.face.size;
            face.weight = self.ink.face.weight;
        }
        Some(spans::override_face(self.line, &face, None))
    }
    // A reliable multi-character bold word, a clearly larger phrase, or
    // a coloured link carries meaning. A transient one-pixel mismatch
    // between two OCR runs in otherwise continuous Han prose does not.
    fn accent(self, run: &'a StyleRun) -> Accent<'a> {
        let fit = &self.line.fit;
        let base = self.ink.face;
        let marked = run.end.saturating_sub(run.start) >= 2
            && fit.exact >= 0.97
            && fit.runs.len() <= 5
            && (run.face.weight.abs_diff(base.weight) > 150
                || !self.line.tune.coherent
                    && (run.face.size - base.size).abs() > (base.size * 0.14).max(1.5));
        let colored = body::difference(run.lut[255], self.ink.lut[255]) > 32
            && (fit.exact >= 0.9
                || self
                    .line
                    .underlines
                    .iter()
                    .any(|u| u.start < run.end && run.start < u.end));
        if (colored || marked)
            && self.ascii > 0
            && !self
                .line
                .text()
                .chars()
                .skip(run.start)
                .take(run.end.saturating_sub(run.start))
                .any(han)
        {
            return Accent::default();
        }
        Accent {
            face: marked.then_some(&run.face),
            color: colored.then_some(run.lut[255]),
        }
    }
    fn needs_common_ink(self) -> bool {
        let f = &self.line.fit;
        if self.han < 5
            || self.ascii > self.han
            || f.runs.len() < 2
            || f.uniform_replacement.is_some()
            || f.blend.is_some()
            || body::isolated_label(self)
        {
            return false;
        }
        let mut chars = self.line.text().chars().enumerate().peekable();
        for r in &f.runs {
            let mut han_here = false;
            while let Some((i, c)) = chars.next_if(|&(i, _)| i < r.end) {
                han_here |= i >= r.start && han(c);
            }
            if !han_here {
                continue;
            }
            let accent = self.accent(r);
            if accent.face.is_none()
                && (r.face != *self.ink.face
                    || r.dy != self.ink.dy
                    || body::difference(r.lut[255], self.ink.lut[255]) > 1
                        && accent.color.is_none())
            {
                return true;
            }
        }
        false
    }
    fn usable(self) -> bool {
        self.line.tune.enabled
            && (!self.line.manual && self.line.tune.literal.is_none()
                || self.han != 0 && self.latin.is_some() && !self.line.fit.runs.is_empty()
                || self.line.tune.coherent
                || self.line.tune.latin.is_some())
            && self.letters > 0
            && self.ink.face.size >= 5.
            && self.ink.face.size.is_finite()
            && !self.line.fit.positions.is_empty()
    }
    fn peer(self, other: Self) -> bool {
        let a = self.line;
        let b = other.line;
        let size = self.ink.face.size;
        if !other.usable()
            || other.letters < 4
            || a.bg != b.bg
            || b.fit.exact < 0.875
            || (other.ink.face.size - size).abs() > size * 0.145
            || (self.baseline() - other.baseline()).unsigned_abs() as f64 > size * 24.
        {
            return false;
        }
        let overlap = a.ink.right().min(b.ink.right()) - a.ink.x.max(b.ink.x);
        overlap * 2 >= a.ink.w.min(b.ink.w)
    }
}

/// The two script choices of the same logical paragraph style. Both may
/// legitimately use the same family, but different sizes or weights.
pub fn line_faces(line: &Line) -> (Face, Option<Face>, Color) {
    let sample = Observation::measure(line);
    let main = spans::override_face(line, sample.ink.face, None);
    let latin = sample
        .latin_face()
        .filter(|_| sample.han > 0 || line.tune.latin.is_some());
    let ink = if body::paper_colored(sample) {
        line.fg
    } else {
        sample.ink.lut[255]
    };
    (main, latin, line.tune.color.unwrap_or(ink))
}

pub(super) struct Model<'a> {
    measured: bool,
    rows: Vec<Observation<'a>>,
    paragraphs: Vec<Option<body::Body<'a>>>,
}

impl<'a> Model<'a> {
    pub(super) fn new(doc: &'a Document, measured: bool) -> Self {
        let rows = doc
            .lines
            .iter()
            .map(Observation::measure)
            .collect::<Vec<_>>();
        let paragraphs = if measured {
            vec![None; rows.len()]
        } else {
            body::paragraphs(&rows)
        };
        Self {
            rows,
            paragraphs,
            measured,
        }
    }
    pub(super) fn line_pitch(&self, i: usize) -> Option<f64> {
        let sample = self.rows[i];
        let m = sample.measurement?;
        (self.measured
            && sample.usable()
            && !sample.mixed_sizes
            && sample.ink.face == &sample.line.fit.face)
            .then_some(m.pitch)
    }
    fn peers(&self, i: usize) -> impl Iterator<Item = Observation<'a>> + '_ {
        let target = self.rows[i];
        self.rows[i.saturating_sub(24)..(i + 25).min(self.rows.len())]
            .iter()
            .copied()
            .filter(move |p| target.peer(*p))
    }
    pub(super) fn prepare(
        &self,
        i: usize,
        text: &[char],
        paragraphs: bool,
        width: f64,
    ) -> Option<Prepared> {
        let sample = self.rows[i];
        let l = sample.line;
        if !sample.usable() || text.is_empty() {
            return None;
        }
        let f = &l.fit;
        let t = &l.tune;
        let forced = t.coherent || t.latin.is_some();
        let dual = sample.han > 0
            && sample.latin.is_some()
            && !f.runs.is_empty()
            && !body::isolated_label(sample);
        let body = self.paragraphs[i].filter(|_| !forced);
        let consolidate = forced || !self.measured && body.is_none() && sample.needs_common_ink();
        // Prepare at least as many slots as the common right boundary
        // permits. The final physical clipping decision stays in layout.
        let width = if t.width == 0 && t.limit == 0 && t.align == Align::Left {
            body.map_or(width, |p| {
                width.max(p.column.right - p.column.left - p.column.indent)
            })
        } else {
            width
        };
        let dividers = dividers(l);
        if body.is_none()
            && !consolidate
            && dividers.is_empty()
            && (sample.ascii == 0 && !sample.tiny_island || body::isolated_label(sample))
        {
            return None;
        }
        let cap = (((width * 4.).ceil() as usize + 2).min(4096)).min(if t.limit == 0 {
            usize::MAX
        } else {
            t.limit
        });
        // Read an expected row once. Extend it lazily only if unusually
        // narrow characters leave more space in the measured text box.
        let mut incoming = text
            .iter()
            .copied()
            .take(cap.saturating_mul(2).max(256))
            .skip_while(|c| *c == '\n')
            .take_while(|c| !paragraphs || *c != '\n')
            .filter(|c| *c != '\n')
            .take(cap);
        let look = ((width / (sample.ink.face.size * 0.95)).ceil() as usize).clamp(1, 96);
        let n = f.positions.len();
        let mut chars = incoming.by_ref().take(n.max(look + 1)).collect::<Vec<_>>();
        let head = &chars[..look.min(chars.len())];
        let cjk = head.iter().filter(|&&c| han(c)).count();
        let latin = head.iter().filter(|c| c.is_ascii_alphanumeric()).count();
        let prose = body.is_some()
            && (text.iter().take(96).filter(|&&c| han(c)).take(3).count() >= 3
                || !head.is_empty()
                    && head.iter().all(|&c| {
                        c.is_whitespace() || "。，！？；：“”‘’《》「」『』、…—".contains(c)
                    }));
        if (cjk == 0 || cjk < latin) && !prose && !dual && !forced {
            return None;
        }
        if !forced && chars.len() >= n && chars[..n].iter().copied().eq(l.text().chars()) {
            return None;
        }
        let switched = l
            .text()
            .chars()
            .zip(head)
            .any(|(a, &b)| a.is_ascii_alphanumeric() && (wide(b) || "“”‘’—…".contains(b)));
        if body.is_none()
            && !consolidate
            && !dual
            && !switched
            && !sample.tiny_island
            && dividers.is_empty()
        {
            return None;
        }
        // A replacement retaining the complete script sequence is most
        // accurately set using the original ink slots.
        if !consolidate
            && !dual
            && (body.is_none() || sample.ascii > 0 && latin > 0 && f.exact >= 0.99)
            && !sample.tiny_island
            && n <= chars.len()
            && l.text().chars().zip(&chars).all(|(a, &b)| {
                a == b
                    || wide(a) && wide(b)
                    || a.is_ascii_alphanumeric() && b.is_ascii_alphanumeric()
            })
        {
            return None;
        }
        let peers = if body.is_some() || forced || consolidate && sample.ascii == 0 {
            vec![]
        } else {
            self.peers(i).collect()
        };
        let anchor = body.map_or_else(|| donor(sample, &peers), |p| p.anchor);
        let mut face = anchor.ink.face.clone();
        let mut stride = body.map_or(anchor.pitch, |p| p.column.pitch);
        if self.measured
            && let Some(m) = sample.measurement
        {
            stride = if (sample.ink.face.size - face.size).abs() < 0.5 {
                m.pitch
            } else {
                face.size + m.tracking
            };
        }
        let mut reliable = anchor.han > 0
            && (anchor.line.fit.exact >= 0.985
                || anchor.line.fit.exact >= 0.95
                    && anchor.ascii > 0
                    && anchor.han >= 4
                    && !anchor.tiny_island);
        let missing_family = !has_chinese(&face);
        if missing_family || anchor.han == 0 {
            if missing_family {
                face.family = DEFAULT_FONT.into()
            }
            if face.outlined() {
                face.mode = if face.mode >= 600 { 112 } else { 12 }
            }
            stride = face.size;
            // The pen follows the fractional CSS size, while the Windows
            // CJK strike is selected at a whole physical pixel size. Use
            // the fallback font's own smoothing and grid-fitting ranges.
            if matches!(face.mode, 12 | 13 | 45 | 112 | 113 | 145) {
                face.size = face.size.round();
                if let Some(flags) = crate::raster::gasp_flags(&face) {
                    let smooth = flags & 8 != 0;
                    let grid = flags & 4 != 0;
                    let mode = if !smooth {
                        12
                    } else if grid {
                        13
                    } else {
                        45
                    };
                    face.mode = mode + if face.mode >= 100 { 100 } else { 0 };
                    reliable = anchor.line.fit.exact >= 0.995;
                }
            }
        }
        if let Some(column) = body {
            reliable = column.reliable;
        }
        let baseline = if self.measured {
            sample.baseline()
        } else {
            body.map_or_else(|| baseline(sample, &peers), |p| p.baseline)
        };
        let color = if (body.is_some() || consolidate) && body::paper_colored(anchor) {
            anchor.line.fg
        } else if body.is_none() && sample.line.fit.exact >= 0.8 {
            sample.ink.lut[255]
        } else {
            anchor.ink.lut[255]
        };
        let fallback;
        // A weak isolated line should not alternate between grayscale
        // and subpixel coverage when another verified paragraph on the
        // same paper provides the exact same face and colour.
        let transfer = (consolidate && !reliable && sample.ascii == 0)
            .then(|| {
                self.peers(i).find(|p| {
                    p.han >= 7
                        && p.line.fit.exact >= 0.99
                        && *p.ink.face == face
                        && p.ink.lut[255] == color
                        && !body::paper_colored(*p)
                })
            })
            .flatten();
        let lut = if let Some(peer) = transfer {
            reliable = true;
            peer.ink.lut
        } else if (body.is_some() || consolidate) && color != anchor.ink.lut[255] {
            fallback = linear_lut(anchor.line.bg, color);
            &fallback
        } else if color == anchor.ink.lut[255] {
            anchor.ink.lut
        } else {
            sample.ink.lut
        };
        let latin_ink = sample.latin.filter(|_| dual || forced || sample.han == 0);
        let latin_face = sample
            .latin_face()
            .filter(|_| latin_ink.is_some() || t.latin.is_some());
        let latin_dy = if forced {
            0
        } else {
            latin_ink.map_or(0, |s| s.dy - sample.ink.dy)
        };
        // YaHei and YaHei UI share most Han outlines, but curly quotes
        // have different bearings. A measured Segoe UI Latin companion
        // favours the UI form when no source quote resolved the tie.
        let mut punctuation = face.clone();
        if body.is_none()
            && face.family == "Microsoft YaHei"
            && !l.text().contains(['“', '”', '‘', '’'])
            && l.fit
                .runs
                .iter()
                .any(|s| s.face.family.starts_with("Segoe UI"))
        {
            punctuation.family = "Microsoft YaHei UI".into();
        }
        let mut runs = Vec::<StyleRun>::new();
        let mut slots = Vec::<(usize, f64, bool)>::with_capacity(look + 4);
        let mut occupied = 0.;
        let mut styles = f.runs.iter().peekable();
        let mut accent = Accent::default();
        let mut accent_end = 0;
        let mut western = false;
        for idx in 0..cap {
            if idx + 1 >= chars.len()
                && let Some(c) = incoming.next()
            {
                chars.push(c)
            }
            let Some(&ch) = chars.get(idx) else { break };
            // Adjacent spaces and punctuation share a Latin word's face,
            // including the second '+' in C++ and opening parentheses.
            western = same_word(ch)
                && (western
                    || chars[idx..]
                        .iter()
                        .take(16)
                        .copied()
                        .take_while(|&c| same_word(c))
                        .any(latin_letter));
            let base = if western {
                latin_face.as_ref().unwrap_or(&face)
            } else if "“”‘’".contains(ch) {
                &punctuation
            } else {
                &face
            };
            // Anchor only intentional Han emphasis. Latin fallback glyphs
            // have no positional meaning after the script has changed.
            if (!self.measured || forced || dual)
                && f.uniform_replacement.is_none()
                && idx >= accent_end
            {
                if let Some(run) = styles.next_if(|r| r.start <= idx) {
                    accent = sample.accent(run);
                    accent_end = run.end;
                } else {
                    accent = Accent::default();
                    accent_end = styles.peek().map_or(usize::MAX, |r| r.start);
                }
            }
            let edit = spans::edit_at(l, idx);
            let resolved_latin = western && latin_face.is_some();
            let base = if western {
                base
            } else {
                accent.face.unwrap_or(base)
            };
            let actual = spans::with_overrides((!resolved_latin).then_some(t), base, edit);
            let dy = if western { latin_dy } else { 0 };
            let paint = edit
                .and_then(|s| s.color)
                .or(t.color)
                .or(accent.color)
                .unwrap_or(color);
            if let Some(last) = runs.last_mut()
                && last.face == actual
                && last.dy == dy
                && last.lut[255] == paint
            {
                last.end = idx + 1
            } else {
                let palette = if western
                    && let Some(ink) = latin_ink
                    && *ink.face == actual
                    && ink.lut[255] == paint
                {
                    *ink.lut
                } else if paint == color && actual.mode == face.mode {
                    *lut
                } else {
                    linear_lut(l.bg, paint)
                };
                runs.push(StyleRun {
                    start: idx,
                    end: idx + 1,
                    subpixel: actual.subpixel(),
                    face: actual.clone(),
                    dy,
                    lut: palette,
                });
            }
            let ratio = if actual.size == face.size && !(western && latin_face.is_some()) {
                stride / face.size
            } else {
                1.
            };
            if idx > 0
                && !ch.is_alphanumeric()
                && !ch.is_whitespace()
                && !chars[idx - 1].is_alphanumeric()
                && !chars[idx - 1].is_whitespace()
                && let Some((previous, step, _)) = slots.last_mut()
                && runs[*previous].face == actual
                && let Some(delta) = crate::raster::pair_adjustment(&actual, chars[idx - 1], ch)
                && delta.abs() <= actual.size * 0.5
            {
                *step = (*step + delta * ratio).max(0.1);
                occupied += delta * ratio;
            }
            let advance = if wide(ch) || ch == '\u{3000}' {
                actual.size * ratio
            } else {
                let nominal = glyph(&actual, ch, 0.).advance.max(0.1);
                if self.measured && sample.measurement.is_some() && actual.size == face.size {
                    (nominal + stride - face.size).max(0.1)
                } else {
                    nominal * ratio
                }
            };
            let factor = t
                .segments
                .iter()
                .find(|s| s.start <= idx && idx < s.end)
                .map_or(1., |s| f64::from(s.percent.clamp(25, 300)) / 100.);
            let lock = wide(ch)
                && factor == 1.
                && actual == face
                && !edit.is_some_and(spans::changes_metrics);
            slots.push((runs.len() - 1, advance, lock));
            occupied += (advance * factor + t.tracking).max(0.5);
            if occupied > width + face.size * 4. {
                break;
            }
        }
        // Shape Latin words as words even when they moved across original
        // script boundaries. Character positions reflect real kerning.
        let mut script_grid = false;
        if dual
            && !forced
            && t.styles.is_empty()
            && t.tracking == 0.
            && t.family.is_empty()
            && t.size == 0.
            && t.weight == 0
            && t.mode == 0
            && t.segments.is_empty()
            && l.icons.is_empty()
            && dividers.is_empty()
            && chars.iter().any(char::is_ascii_alphabetic)
            && let Some(pens) = crate::inline::script_positions(
                f,
                &l.text().chars().collect::<Vec<_>>(),
                &chars[..slots.len()],
                &runs,
            )
        {
            script_grid = true;
            for (slot, pair) in slots.iter_mut().zip(pens.windows(2)) {
                slot.1 = (pair[1] - pair[0]).max(0.1);
            }
        } else if latin_face.is_some() {
            let steps = if separate_operators(l) {
                crate::raster::separate_advances
            } else {
                browser_advances
            };
            for run in &runs {
                let mut pos = run.start;
                while pos < run.end {
                    if !chars[pos].is_ascii() {
                        pos += 1;
                        continue;
                    }
                    let end = pos
                        + chars[pos..run.end]
                            .iter()
                            .take_while(|c| c.is_ascii())
                            .count();
                    if let Some(widths) = steps(&run.face, &chars[pos..end])
                        && !widths.contains(&0.)
                    {
                        for (slot, w) in slots[pos..end].iter_mut().zip(widths) {
                            slot.1 = (w + f.tracking).max(0.1);
                        }
                    }
                    pos = end;
                }
            }
        }
        Some(Prepared {
            runs,
            slots,
            script_grid,
            baseline,
            reliable,
            body: body.is_some() || consolidate,
            column: body.map(|p| p.column),
            phase: body
                .and_then(|p| p.phase)
                .filter(|_| t.tracking == 0. && t.mode == 0 && t.dx == 0 && t.align == Align::Left),
            dividers,
        })
    }
}

fn donor<'a>(local: Observation<'a>, peers: &[Observation<'a>]) -> Observation<'a> {
    // Do not level an independently bold heading into the body.
    if local.ink.face.weight >= 600
        && local.han >= 3
        && !local.tiny_island
        && local.line.fit.exact >= 0.97
    {
        return local;
    }
    let mut best = local;
    let mut highest = 0;
    for &p in peers {
        if p.han == 0 || !has_chinese(p.ink.face) {
            continue;
        }
        let mut score = 0;
        for &q in peers {
            if q.ink.face == p.ink.face && q.han > 0 && q.ink.face.weight == p.ink.face.weight {
                score += q.han.min(24) + 2;
            }
        }
        score += usize::from(p.line.fit.exact >= 0.995) * 3 + usize::from(p.ascii == 0) * 3;
        score += usize::from(p.ink.lut[255] == local.ink.lut[255]) * 2;
        if p.ink.face == local.ink.face {
            score += 2
        }
        if score > highest {
            best = p;
            highest = score
        }
    }
    if local.han >= 3
        && local.line.fit.exact >= 0.985
        && local.ink.face != best.ink.face
        && (highest < local.han * 2 || local.ink.face.weight.abs_diff(best.ink.face.weight) > 150)
    {
        local
    } else {
        best
    }
}

/// A taller inline fragment can move the entire CSS baseline down by a
/// pixel or two. Accept a correction only on a repeated, independently
/// supported sequence of physical baselines in the same column.
fn baseline(local: Observation<'_>, peers: &[Observation<'_>]) -> i32 {
    let original = local.baseline();
    if peers.len() < 3 || !local.mixed_sizes && local.han > 0 && local.line.fit.exact >= 0.95 {
        return original;
    }
    let em = local.ink.face.size;
    let mut ys: Vec<_> = peers
        .iter()
        .filter(|r| !r.mixed_sizes && r.line.fit.exact > 0.95)
        .map(|r| r.baseline())
        .collect();
    ys.sort_unstable();
    ys.dedup();
    if ys.len() < 3 {
        return original;
    }
    let mut best = (0, original);
    for pair in ys.windows(2) {
        let stride = pair[1] - pair[0];
        if (stride as f64) < em * 0.95 || stride as f64 > em * 4. {
            continue;
        }
        let y = pair[0] + ((original - pair[0]) as f64 / stride as f64).round() as i32 * stride;
        if (y - original).abs() as f64 > em * 0.22 {
            continue;
        }
        let support = ys.iter().filter(|&&v| (v - y) % stride == 0).count();
        if support > best.0 {
            best = (support, y)
        }
    }
    if best.0 >= 3 && best.0 * 2 > ys.len() {
        best.1
    } else {
        original
    }
}

pub(super) struct Divider {
    pub(super) rect: Rect,
    before: f64,
    after: f64,
}

/// A typographic separator needs a visible gap on both sides. A slash in
/// a date or conjunction and a middle dot inside a name remain ordinary text.
pub(super) fn dividers(line: &Line) -> Vec<Divider> {
    let f = &line.fit;
    let marks = "｜|│┃·•/／→⇒➜";
    if !line.text().chars().any(|ch| marks.contains(ch)) || f.exact < 0.90 {
        return vec![];
    }
    let chars: Vec<_> = line.text().chars().collect();
    if chars.len() != f.positions.len() {
        return vec![];
    }
    let conjunction = |word: &[char]| {
        let word = word.iter().collect::<String>().to_ascii_lowercase();
        matches!(
            word.as_str(),
            "and" | "or" | "nor" | "but" | "与" | "和" | "或者" | "或" | "及" | "以及" | "并"
        )
    };
    let mut out = Vec::new();
    for (i, &ch) in chars.iter().enumerate() {
        if !marks.contains(ch)
            || i == 0
            || i + 1 >= chars.len()
            || !chars[i - 1].is_whitespace()
            || !chars[i + 1].is_whitespace()
        {
            continue;
        }
        let Some(left) = chars[..i].iter().rposition(|c| !c.is_whitespace()) else {
            continue;
        };
        let Some(right) = (i + 1..chars.len()).find(|&j| !chars[j].is_whitespace()) else {
            continue;
        };
        let a = chars[left];
        let b = chars[right];
        if !a.is_alphanumeric() || !b.is_alphanumeric() || a.is_numeric() && b.is_numeric() {
            continue;
        }
        let prefix = chars[..=left]
            .iter()
            .rposition(|c| c.is_whitespace())
            .map_or(0, |v| v + 1);
        let suffix = (right..chars.len())
            .find(|&j| chars[j].is_whitespace())
            .unwrap_or(chars.len());
        if conjunction(&chars[prefix..=left]) || conjunction(&chars[right..suffix]) {
            continue;
        }
        let style = Ink::at(f, i);
        let pen = f.positions[i];
        let before = pen;
        let after = f.positions[right];
        let (x, phase) = phase_at(pen, style.face.subpixel());
        let g = glyph(style.face, ch, phase);
        let rect = Rect::new(
            x + g.left,
            f.baseline + style.dy + g.top,
            g.w(),
            g.mask.height() as i32,
        )
        .intersect(line.ink)
        .intersect(line.zone);
        if rect.area() == 0
            || after <= before
            || rect.right() as f64 > after + 1.
            || rect.x as f64 <= f.positions[left]
        {
            continue;
        }
        out.push(Divider {
            rect,
            before,
            after,
        });
    }
    out
}

pub(super) struct Prepared {
    pub(super) column: Option<ColumnGuide>,
    runs: Vec<StyleRun>,
    slots: Vec<(usize, f64, bool)>,
    script_grid: bool,
    pub(super) baseline: i32,
    phase: Option<f64>,
    reliable: bool,
    body: bool,
    dividers: Vec<Divider>,
}
impl Prepared {
    pub(super) fn snap(&self, index: usize, x: f64) -> f64 {
        // The browser snaps both grayscale and LCD word positions to the
        // same grid. Only round at paint time, never the intervening steps.
        if self.script_grid {
            return (x * 4.).round() / 4.;
        }
        if let Some(phase) = self.phase
            && self.slots.get(index).is_some_and(|s| s.2)
        {
            // Snap the absolute pen only. Fractional advances and the
            // pagination boundary always use the unrounded text trajectory.
            return phase + (x - phase).round();
        }
        if self
            .at(index)
            .is_some_and(|(f, _)| matches!(f.mode, 12 | 13 | 45))
        {
            (x * 4.).round() / 4.
        } else {
            x
        }
    }
    pub(super) fn skip_dividers(&self, pen: f64, width: f64, extra: &mut f64) {
        for d in &self.dividers {
            let x = pen + *extra;
            if x < d.after && x + width > d.before + 0.35 {
                *extra = d.after - pen
            }
        }
    }
    pub(super) fn markers(&self, pens: &[f64]) -> Vec<InlineIcon> {
        self.dividers
            .iter()
            .map(|d| InlineIcon {
                at: pens.partition_point(|x| *x < d.before),
                rect: d.rect,
            })
            .collect()
    }
    pub(super) fn at(&self, i: usize) -> Option<(&Face, f64)> {
        self.slots
            .get(i)
            .map(|&(run, step, _)| (&self.runs[run].face, step))
    }
    pub(super) fn finish(mut self, n: usize) -> Arc<AdaptiveStyle> {
        self.runs.retain(|s| s.start < n);
        if let Some(last) = self.runs.last_mut() {
            last.end = n
        }
        Arc::new(AdaptiveStyle {
            runs: self.runs,
            reliable: self.reliable,
            body: self.body,
        })
    }
}

pub fn layout_adaptive(
    doc: &Document,
    index: usize,
    text: &[char],
    start: usize,
    paragraphs: bool,
) -> (Row, usize) {
    layout_with(doc, index, text, start, paragraphs, false)
}
pub(crate) fn layout_measured(
    doc: &Document,
    index: usize,
    text: &[char],
    start: usize,
    paragraphs: bool,
) -> (Row, usize) {
    layout_with(doc, index, text, start, paragraphs, true)
}
fn layout_with(
    doc: &Document,
    index: usize,
    text: &[char],
    start: usize,
    paragraphs: bool,
    measured: bool,
) -> (Row, usize) {
    let start = start.min(text.len());
    let Some(line) = doc.lines.get(index) else {
        return (
            Row {
                keep: true,
                ..Default::default()
            },
            start,
        );
    };
    let model = Model::new(doc, measured);
    if let Some(s) = &line.tune.literal {
        return (fixed(line, s, Some((&model, index))), start);
    }
    super::breaks::projected(line, text, start, paragraphs, Some((&model, index)))
}

pub(super) fn fixed(line: &Line, s: &str, model: Option<(&Model<'_>, usize)>) -> Row {
    let apply = line.tune.coherent
        || line.tune.latin.is_some()
        || s.chars().any(latin_letter)
            && model.is_some_and(|(m, i)| m.rows[i].han != 0 && m.rows[i].latin.is_some());
    let text = s.chars().collect::<Vec<_>>();
    if apply {
        super::breaks::projected(line, &text, 0, false, model).0
    } else {
        layout(line, &text, 0, false).0
    }
}

pub fn paginate_adaptive(doc: &Document, text: &[char], start: usize, paragraphs: bool) -> Page {
    paginate_with(doc, text, start, paragraphs, Some(false), None)
}

/// Reflow the OCR result as book text, one source row at a time. A short
/// row must never pull characters from the next one into this comparison.
/// This returns layout only. Mode::Replace still erases and paints glyphs.
pub fn refill_original(doc: &Document, measured: bool) -> Page {
    let model = Model::new(doc, measured);
    let mut page = Page::default();
    for (i, line) in doc.lines.iter().enumerate() {
        let chars: Vec<_> = line.text().chars().collect();
        if line.tune.enabled {
            page.total += chars.len();
        }
        let (row, end) = super::breaks::projected(line, &chars, 0, true, Some((&model, i)));
        page.rows.push(row);
        page.end += end;
    }
    page
}
pub(crate) fn paginate_measured(
    doc: &Document,
    text: &[char],
    start: usize,
    paragraphs: bool,
) -> Page {
    paginate_with(doc, text, start, paragraphs, Some(true), None)
}
pub(crate) fn paginate_with(
    doc: &Document,
    text: &[char],
    start: usize,
    paragraphs: bool,
    measured: Option<bool>,
    prefix: Option<&Page>,
) -> Page {
    let start = start.min(text.len());
    let model = measured.map(|local| Model::new(doc, local));
    let mut end = prefix.map_or(start, |p| p.end.min(text.len()));
    let rows = doc
        .lines
        .iter()
        .enumerate()
        .map(|(index, line)| {
            if let Some(old) = prefix.and_then(|p| p.rows.get(index)) {
                return old.clone();
            }
            if let Some(s) = &line.tune.literal {
                return fixed(line, s, model.as_ref().map(|m| (m, index)));
            }
            let (row, next) = if let Some(model) = model.as_ref() {
                super::breaks::projected(line, text, end, paragraphs, Some((model, index)))
            } else {
                layout(line, text, end, paragraphs)
            };
            end = next;
            row
        })
        .collect();
    Page {
        rows,
        start,
        end,
        total: text.len(),
    }
}
