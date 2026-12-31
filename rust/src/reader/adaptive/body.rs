//! Learn one physical text style for a continuous column of Chinese prose.
//! The same evidence must be used when laying out a whole page or stepping
//! one row at a time. Only the measured source lines participate.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Body<'a> {
    pub(super) anchor: Observation<'a>,
    pub(super) column: ColumnGuide,
    pub(super) baseline: i32,
    pub(super) reliable: bool,
    pub(super) phase: Option<f64>,
}

pub(super) fn difference(a: Color, b: Color) -> u8 {
    (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap_or(0)
}
pub(super) fn paper_colored(o: Observation<'_>) -> bool {
    difference(o.ink.lut[255], o.line.bg) < 16 && difference(o.line.fg, o.line.bg) >= 32
}

pub(super) fn family(face: &Face) -> &str {
    match face.family.as_str() {
        "Microsoft YaHei UI" => "Microsoft YaHei",
        name => name,
    }
}

fn full_line(o: Observation<'_>) -> bool {
    o.han >= 7 && o.line.ink.w as f64 >= o.ink.face.size * 8.
}

fn caption_or_list(text: &str) -> bool {
    let title = text.trim_start();
    let mut chars = title.chars();
    let Some(first) = chars.next() else {
        return true;
    };
    if first.is_numeric() || "•·●○※*-—#■◆①②③④⑤⑥⑦⑧⑨⑩(".contains(first)
    {
        return true;
    }
    if first == '第' && chars.clone().take(10).any(|c| "章节回卷部篇".contains(c)) {
        return true;
    }
    if "一二三四五六七八九十甲乙丙丁".contains(first)
        && chars.clone().next().is_some_and(|c| "、.．）".contains(c))
    {
        return true;
    }
    if first == '（'
        && chars
            .clone()
            .next()
            .is_some_and(|c| c.is_numeric() || "一二三四五六七八九十".contains(c))
    {
        return true;
    }
    ["注：", "注:", "附注", "说明：", "来源", "备注", "提示："]
        .iter()
        .any(|p| title.starts_with(p))
}

fn tail(o: Observation<'_>) -> bool {
    let text = o.line.text().trim();
    o.han >= 4
        && o.ink.face.weight < 600
        && o.line.icons.is_empty()
        && o.line.underlines.is_empty()
        && text.ends_with(['。', '，', '！', '？', '；', '”', '’', '」', '』', '…'])
        && !caption_or_list(text)
}

/// A long list item can look exactly like prose to the width heuristic.
/// Accept dates and decimal numbers while keeping explicit list labels.
fn independent_label(text: &str) -> bool {
    let title = text.trim_start();
    if title.starts_with([
        '•', '●', '○', '■', '◆', '※', '①', '②', '③', '④', '⑤', '⑥', '⑦', '⑧', '⑨', '⑩',
    ]) || ["- ", "* ", "注：", "注:", "备注：", "说明：", "来源："]
        .iter()
        .any(|p| title.starts_with(p))
    {
        return true;
    }
    let numeral =
        |c: char| c.is_ascii_digit() || "０１２３４５６７８９一二三四五六七八九十百".contains(c);
    let ordinal = title.trim_start_matches(['（', '(', '第']);
    let rest = ordinal.trim_start_matches(numeral);
    if rest.len() == ordinal.len() {
        return false;
    }
    if title.starts_with('第') {
        return rest.starts_with(['章', '节', '回', '部', '卷', '篇']);
    }
    rest.starts_with(['、', '）', ')'])
        || rest
            .strip_prefix(['.', '．'])
            .is_some_and(|s| !s.starts_with(numeral))
}

/// An isolated list prefix should not trigger ordinary Latin-to-Han
/// adaptation merely because its number is an ASCII digit.
pub(super) fn isolated_label(o: Observation<'_>) -> bool {
    (!full_line(o) || independent_label(o.line.text()))
        && o.han > 0
        && caption_or_list(o.line.text())
        && !o.line.text().chars().any(|c| c.is_ascii_alphabetic())
}

pub(super) fn reference(o: Observation<'_>) -> bool {
    full_line(o) && o.line.icons.is_empty() && o.line.underlines.is_empty()
}

fn eligible(o: Observation<'_>) -> bool {
    let l = o.line;
    o.usable()
        && !independent_label(l.text())
        && o.han * 2 >= o.letters
        && (full_line(o) || tail(o))
        && l.fit.blend.is_none()
        && l.underlines.len() <= 2
        && l.icons.len() <= 2
        && has_chinese(o.ink.face)
}

fn close(a: Observation<'_>, b: Observation<'_>) -> bool {
    // A short final fragment may receive a style from the paragraph
    // above it, but it must not bridge or seed two independent blocks.
    if !full_line(a) {
        return false;
    }
    let (af, bf) = (a.ink.face, b.ink.face);
    let em = af.size.min(bf.size);
    let gap = (b.baseline() - a.baseline()) as f64;
    if gap < em * 0.91
        || gap > em * 2.32
        || (af.size - bf.size).abs() > em * 0.135
        || family(af) != family(bf) && a.line.fit.exact.min(b.line.fit.exact) >= 0.9
        || difference(a.line.bg, b.line.bg) > 3
    {
        return false;
    }
    let left = a.line.ink;
    let right = b.line.ink;
    if !full_line(b)
        && ((af.size - bf.size).abs() > 1.25
            || af.weight.abs_diff(bf.weight) > 100
            || difference(a.line.fg, b.line.fg) > 12
            || difference(a.ink.lut[255], b.ink.lut[255]) > 12
            || (left.x - right.x).abs() as f64 > em * 0.65)
    {
        return false;
    }
    if (left.x - right.x).abs() as f64 > 3.25 * em
        || (left.right().min(right.right()) - left.x.max(right.x)) * 2 < left.w.min(right.w)
    {
        return false;
    }
    if af.weight.abs_diff(bf.weight) > 150 {
        let (bold, normal) = if af.weight > bf.weight {
            (a, b)
        } else {
            (b, a)
        };
        if bold.han < 18
            || bold.line.ink.w * 4 < normal.line.ink.w * 3
            || bold.ink.face.size > normal.ink.face.size + 1.
        {
            return false;
        }
    }
    if a.line.fit.exact >= 0.93 && b.line.fit.exact >= 0.93 {
        // Distinct labelled sections and independent headings should not
        // donate their font to a neighbouring paragraph.
        if difference(a.ink.lut[255], b.ink.lut[255]) > 42 {
            return false;
        }
    }
    true
}

fn score(o: Observation<'_>) -> u32 {
    let exact = o.line.fit.exact;
    let certainty = if exact >= 0.99 {
        5
    } else if exact >= 0.95 {
        4
    } else if exact >= 0.8 {
        3
    } else {
        2
    };
    let uniform = if o.mixed_sizes || o.tiny_island { 1 } else { 2 };
    // Compare the actual text width represented by the vote. Otherwise
    // two equally reliable wrapped rows favour the smaller size simply
    // because another character fitted on that line.
    let em = o.ink.face.size.round().clamp(1., 256.) as i32;
    let width = o.line.ink.w.clamp(em * 10, em * 44) as u32;
    width * certainty * uniform
}

fn pitch_of(o: Observation<'_>) -> f64 {
    if o.measurement.is_some() {
        return o.pitch;
    }
    let fitted = o.line.fit.face.size + o.line.fit.tracking;
    // Consecutive pens are quantized to 1/4 px. A reliable long-run
    // estimate can retain 1/16 px tracking which single gaps cannot show.
    if (fitted - o.pitch).abs() <= 0.20 && (o.ink.face.size - fitted).abs() <= 1.25 {
        fitted
    } else {
        o.pitch
    }
}

fn pitch(group: &[Observation<'_>], anchor: Observation<'_>) -> f64 {
    let em = anchor.ink.face.size;
    let mut candidates: Vec<_> = group
        .iter()
        .copied()
        .filter_map(|o| {
            let value = pitch_of(o);
            // A smaller font in the second half of a wrapped sentence
            // often fits more letters. Its shorter advance must not squeeze
            // the chosen face if the two rows receive a near-equal vote.
            ((value - em).abs() <= em * 0.09 && (o.ink.face.size - em).abs() < 0.5)
                .then(|| (value, score(o)))
        })
        .collect();
    candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
    let sum = candidates.iter().map(|(_, n)| *n as u64).sum::<u64>();
    let mut cumulative = 0;
    for (value, n) in candidates {
        cumulative += u64::from(n);
        if cumulative * 2 >= sum {
            return value;
        }
    }
    em
}

fn energy(palette: &Lut) -> u32 {
    let paper = palette[0];
    palette[16..241]
        .iter()
        .step_by(8)
        .map(|pixel| {
            (0..3)
                .map(|i| u32::from(paper[i].abs_diff(pixel[i])))
                .sum::<u32>()
        })
        .sum()
}
fn representative<'a>(group: &[Observation<'a>]) -> Observation<'a> {
    // Vote by style across multiple rows, then take one measured palette
    // from the winning style. Never blend RGB transfer curves from
    // different rasterizers or borrow isolated corrections as the base.
    let mut best = group[0];
    let mut highest = (0u64, 0u32, 0u32);
    for &a in group {
        let mut style = 0u64;
        let mut color = 0u32;
        for &b in group {
            if a.ink.face != b.ink.face {
                continue;
            }
            let vote = score(b);
            style += u64::from(vote);
            if difference(a.ink.lut[255], b.ink.lut[255]) <= 2 {
                color = color.saturating_add(vote)
            }
        }
        let certainty = (a.line.fit.exact * 10000.).round() as u32;
        let preference = (
            style,
            color,
            certainty * 100 + u32::from(a.line.fit.runs.is_empty()) * 50 + a.han.min(49) as u32,
        );
        if preference > highest {
            highest = preference;
            best = a
        }
    }
    // Different shadow strengths may have identical foreground endpoints.
    // Choose the median observed transfer among well-supported faces,
    // breaking ties towards the thinner sample to avoid duplicating halos.
    let mut strong: Vec<_> = group
        .iter()
        .copied()
        .filter(|o| {
            o.ink.face == best.ink.face
                && o.line.fit.exact >= 0.985
                && difference(o.ink.lut[255], best.ink.lut[255]) <= 2
        })
        .collect();
    if strong.len() >= 2 {
        strong.sort_by_key(|o| energy(o.ink.lut));
        let median = energy(strong[(strong.len() - 1) / 2].ink.lut);
        if energy(best.ink.lut) != median {
            return strong
                .into_iter()
                .filter(|o| energy(o.ink.lut) == median)
                .max_by(|a, b| a.line.fit.exact.total_cmp(&b.line.fit.exact))
                .unwrap_or(best);
        }
    }
    best
}

fn same_han_shape(a: &Face, b: &Face) -> bool {
    // YaHei's UI companion shares Han outlines with the text face. The
    // family name alone says nothing about a weight or raster mismatch.
    family(a) == family(b) && a.size == b.size && a.weight == b.weight && a.mode == b.mode
}

/// Narrow punctuation and kerned Latin pairs are not evidence of
/// irregular Han spacing. Compare consecutive ideographs only, and
/// require more than one deviation beyond ordinary raster rounding.
fn irregular_cells(o: Observation<'_>, pitch: f64) -> bool {
    if !reference(o) || o.han < 12 || o.ascii > 0 || !o.line.tune.segments.is_empty() {
        return false;
    }
    let chars = o.line.text().chars();
    let widths = o
        .line
        .fit
        .positions
        .windows(2)
        .zip(chars.clone().zip(chars.skip(1)));
    let mut samples = 0;
    let mut shifts = 0;
    for (x, (left, right)) in widths {
        if !han(left) || !han(right) {
            continue;
        }
        samples += 1;
        if (x[1] - x[0] - pitch).abs() > (pitch * 0.055).max(1.) {
            shifts += 1;
        }
    }
    samples >= 8 && shifts >= 2 && shifts * 8 >= samples
}

fn unstable(o: Observation<'_>, a: Observation<'_>, pitch: f64) -> bool {
    let f = &o.line.fit;
    if f.exact < 0.99
        || f.uniform_replacement.is_some()
        || !same_han_shape(o.ink.face, a.ink.face)
        || difference(o.ink.lut[255], a.ink.lut[255]) > 1
        || (pitch_of(o) - pitch).abs() > 0.04
        || irregular_cells(o, pitch)
        || f.positions
            .windows(2)
            .zip(o.line.text().chars().zip(o.line.text().chars().skip(1)))
            .any(|(v, (left, right))| han(left) && han(right) && v[0] >= v[1])
    {
        return true;
    }
    let expected = energy(a.ink.lut);
    if energy(o.ink.lut).abs_diff(expected) * 40 > expected {
        return true;
    }
    !f.runs.is_empty()
        && o.line.text().chars().enumerate().any(|(i, c)| {
            if !han(c) {
                return false;
            }
            let style = Ink::at(f, i);
            !same_han_shape(style.face, a.ink.face)
                || style.dy != o.ink.dy
                || difference(style.lut[255], a.ink.lut[255]) > 1
        })
}

/// Compare actual stroke coverage energy at the four browser pen phases.
/// A phase decision is made once per physical face, never per book letter.
fn phase_sensitive(face: &Face) -> bool {
    type PhaseCache = (
        u64,
        std::collections::HashMap<(String, u64, i32, i32), bool>,
    );
    thread_local! {static CACHE:std::cell::RefCell<PhaseCache>=Default::default();}
    CACHE.with_borrow_mut(|state| {
        let generation = crate::font_index::generation();
        if state.0 != generation {
            state.0 = generation;
            state.1.clear()
        }
        *state
            .1
            .entry((
                face.family.clone(),
                face.size.to_bits(),
                face.weight,
                face.mode,
            ))
            .or_insert_with(|| {
                let mut changed = 0;
                for c in ['目', '明', '中', '田', '山', '林'] {
                    let mut minimum = f64::INFINITY;
                    let mut maximum = 0_f64;
                    for phase in [0., 0.25, 0.5, 0.75] {
                        let tile = glyph(face, c, phase);
                        let energy = tile
                            .mask
                            .pixels()
                            .map(|p| {
                                let l =
                                    0.21 * p[0] as f64 + 0.72 * p[1] as f64 + 0.07 * p[2] as f64;
                                l * l
                            })
                            .sum::<f64>();
                        minimum = minimum.min(energy);
                        maximum = maximum.max(energy);
                    }
                    if maximum > 0. && maximum - minimum > maximum * 0.012 {
                        changed += 1
                    }
                }
                changed >= 2
            })
    })
}

fn assign<'a>(group: &[usize], rows: &[Observation<'a>], results: &mut [Option<Body<'a>>]) {
    if group.len() < 2 {
        return;
    }
    let samples = group.iter().map(|&i| rows[i]).collect::<Vec<_>>();
    let references = samples
        .iter()
        .copied()
        .filter(|o| reference(*o))
        .collect::<Vec<_>>();
    if references.is_empty() {
        return;
    }
    if let [a, b] = samples.as_slice() {
        // A high reconstruction score says the two individual styles
        // are known, not that they will produce consistent prose. Only
        // preserve a genuine hierarchy between adjacent short blocks.
        if a.line.fit.exact.min(b.line.fit.exact) >= 0.99
            && (a.ink.face.weight.abs_diff(b.ink.face.weight) > 150
                || difference(a.ink.lut[255], b.ink.lut[255]) > 16
                || (a.ink.face.size - b.ink.face.size).abs() > 1.25)
        {
            return;
        }
    }
    let anchor = representative(&references);
    let pitch = pitch(&references, anchor);
    let unstable = samples.iter().any(|&o| unstable(o, anchor, pitch));
    // A badly compressed estimate should not make adjacent full-width
    // glyphs overlap. Explicit spacing and manual segment scales apply later.
    let pitch = pitch.max(anchor.ink.face.size - 0.5);
    let geometry = super::geometry::measure(&samples, anchor, pitch);
    if !unstable && !geometry.changed {
        return;
    }
    let face = anchor.ink.face;
    let reliable =
        anchor.line.fit.exact >= 0.99 && difference(anchor.line.bg, anchor.ink.lut[255]) >= 25;
    let left = geometry.columns[0].left;
    let phase = if matches!(face.mode, 12 | 13 | 45 | 112 | 113 | 145)
        && face.size <= 21.
        && pitch + 0.01 >= face.size
        && pitch.fract().abs() > 0.01
        && unstable
        && phase_sensitive(face)
    {
        Some((left * 4.).round() / 4.)
    } else {
        None
    };
    for ((&i, column), baseline) in group.iter().zip(geometry.columns).zip(geometry.ys) {
        results[i] = Some(Body {
            anchor,
            column,
            baseline,
            reliable,
            phase,
        })
    }
}

pub(super) fn paragraphs<'a>(rows: &[Observation<'a>]) -> Vec<Option<Body<'a>>> {
    let mut results = vec![None; rows.len()];
    let mut order = (0..rows.len())
        .filter(|&i| eligible(rows[i]))
        .collect::<Vec<_>>();
    order.sort_unstable_by_key(|&i| (rows[i].baseline(), rows[i].line.ink.x));
    let mut groups = Vec::<Vec<usize>>::new();
    for i in order {
        let row = rows[i];
        let prior = groups
            .iter_mut()
            .rev()
            .take(16)
            .filter(|g| close(rows[*g.last().unwrap()], row))
            .min_by_key(|g| rows[*g.last().unwrap()].line.ink.x.abs_diff(row.line.ink.x));
        if let Some(g) = prior {
            g.push(i)
        } else {
            groups.push(vec![i])
        }
    }
    for group in groups {
        let parts = super::geometry::sections(&group, rows);
        if parts.is_empty() {
            assign(&group, rows, &mut results)
        } else {
            for part in parts {
                assign(&group[part], rows, &mut results)
            }
        }
    }
    results
}
