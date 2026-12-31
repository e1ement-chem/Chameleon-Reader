//! Physical spacing measured on an existing source line. The optional
//! reading controls and the incoming replacement never enter this model.
use crate::{
    fitting::median,
    model::{Face, Line},
    raster::{glyph, phase_at},
};

/// Source measurements, in physical pixels. The strike size and its
/// nominal advance need not be equal on a proportional or condensed face.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpacingEstimate {
    /// Distance between corresponding pen positions of full-width cells.
    pub pitch: f64,
    /// Nominal glyph advance before adding measured letter spacing.
    pub advance: f64,
    /// Physical pitch minus nominal advance. Negative values are valid.
    pub tracking: f64,
    /// Median horizontal space between the detected neighbouring ink edges.
    pub gap: Option<f64>,
    /// Evidence strength in [0,1], not a calibrated probability.
    pub confidence: f64,
    /// Adjacent samples supporting this estimate.
    pub samples: usize,
    /// Sufficient evidence to use the pitch for unfamiliar text.
    pub reliable: bool,
    /// At least one independent ink interval was measured from the mask.
    pub from_mask: bool,
}

fn ideograph(ch: char) -> bool {
    matches!(ch as u32,0x3400..=0x9fff|0xf900..=0xfaff|0x20000..=0x323af)
}

fn font(line: &Line, i: usize) -> (&Face, i32, bool) {
    let f = &line.fit;
    let runs = &f.runs;
    if let Some(r) = runs
        .get(runs.partition_point(|r| r.end <= i))
        .filter(|r| r.start <= i)
    {
        (&r.face, f.baseline + r.dy, r.subpixel)
    } else {
        (&f.face, f.baseline, f.subpixel)
    }
}

/// Physical mask only. Exclude decorations and cells that are effectively
/// empty or solid; a filled rectangle is not evidence of glyph spacing.
struct Ink<'a> {
    line: &'a Line,
    columns: Vec<u32>,
}
impl<'a> Ink<'a> {
    fn read(line: &'a Line) -> Option<Self> {
        let r = line.ink;
        if r.w < 2
            || r.h < 2
            || line.erase.dimensions() != (r.w as u32, r.h as u32)
            || line.erase.len() > 4_000_000
        {
            return None;
        }
        let mut columns = vec![0u32; r.w as usize];
        let mut n = 0usize;
        for (x, y, p) in line.erase.enumerate_pixels() {
            if p[0] == 0 {
                continue;
            }
            let (u, v) = (r.x + x as i32, r.y + y as i32);
            if line.underlines.iter().any(|m| m.rect.contains(u, v))
                || line.icons.iter().any(|m| m.rect.contains(u, v))
            {
                continue;
            }
            columns[x as usize] += 1;
            n += 1;
        }
        (n >= 4 && n * 10 < line.erase.len() * 9).then_some(Self { line, columns })
    }
    /// Measure a character's actual horizontal projection in its local
    /// cell. A narrow glyph may leave much more whitespace than its peers.
    fn interval(&self, x: f64, pitch: f64) -> Option<(i32, i32)> {
        let origin = self.line.ink.x;
        let w = self.line.ink.w;
        // Search only near the predicted side bearing. Real whitespace
        // beats a busy column, but an interior counter must not take over
        // merely because the character has a white opening.
        let edge = |at: f64| {
            let centre = (at - f64::from(origin)).round().clamp(0., w as f64) as usize;
            let radius = (pitch * 0.17).round().clamp(1., 6.) as usize;
            (centre.saturating_sub(radius)..=(centre + radius).min(w as usize))
                .min_by_key(|&i| {
                    let left = i.checked_sub(1).map_or(0, |j| self.columns[j]);
                    let right = self.columns.get(i).copied().unwrap_or(0);
                    4 * left.min(right) + left.max(right) / 3 + 3 * i.abs_diff(centre) as u32
                })
                .unwrap_or(centre)
        };
        let start = edge(x);
        let end = edge(x + pitch);
        let range = self.columns.get(start..end)?;
        let left = range.iter().position(|&n| n > 0)?;
        let right = range.iter().rposition(|&n| n > 0)? + 1;
        if range.iter().sum::<u32>() < 3 {
            return None;
        }
        Some((
            origin + (start + left) as i32,
            origin + (start + right) as i32,
        ))
    }

    /// For a matched font use the outline to distinguish a neighbouring
    /// stem from LCD fringe. Every counted point must also be in the
    /// original erase mask. Reject unsupported or badly aligned templates.
    fn core(&self, i: usize, c: char, pen: f64) -> Option<(i32, i32)> {
        let (face, baseline, sp) = font(self.line, i);
        let (ix, phase) = phase_at(pen, sp);
        let g = glyph(face, c, phase);
        let r = self.line.ink;
        let (mut left, mut right) = (i32::MAX, i32::MIN);
        let (mut expected, mut seen) = (0usize, 0usize);
        for (x, y, p) in g.mask.enumerate_pixels() {
            if u16::from(p[0]) + 2 * u16::from(p[1]) + u16::from(p[2]) < 4 * 128 {
                continue;
            }
            expected += 1;
            let u = ix + g.left + x as i32;
            let v = baseline + g.top + y as i32;
            if r.contains(u, v) && self.line.erase[((u - r.x) as u32, (v - r.y) as u32)][0] > 0 {
                left = left.min(u);
                right = right.max(u + 1);
                seen += 1;
            }
        }
        (seen >= 3 && seen * 10 >= expected * 9).then_some((left, right))
    }
}

/// When pens are unavailable, account for the narrower widths of digits
/// and punctuation before laying rough cells over the mask. This is only
/// a starting guess for finding the actual ink edges, never the result.
fn projected(line: &Line, text: &[char], advance: f64) -> Option<Vec<(f64, f64)>> {
    let mut cells = Vec::with_capacity(text.len());
    let mut left = 0.;
    let mut right = 0.;
    for (i, &ch) in text.iter().enumerate() {
        let face = font(line, i).0;
        if !(5.0..=256.).contains(&face.size) {
            return None;
        }
        let tile = glyph(face, ch, 0.);
        let w = if tile.advance > 0. {
            tile.advance
        } else {
            advance
        };
        if i == 0 {
            left = f64::from(tile.left);
        }
        right = w - f64::from(tile.left + tile.w());
        cells.push(w);
    }
    let extra = (f64::from(line.ink.w) + left + right - cells.iter().sum::<f64>())
        / (cells.len() - 1) as f64;
    if !extra.is_finite() || extra.abs() > advance * 0.30 {
        return None;
    }
    let mut x = f64::from(line.ink.x) - left;
    Some(
        cells
            .into_iter()
            .map(|w| {
                let p = x;
                x += w + extra;
                (p, w + extra)
            })
            .collect(),
    )
}

#[derive(Clone, Copy)]
struct Evidence {
    pitch: f64,
    samples: usize,
    ratio: f64,
}
/// Use long baselines wherever available. An advance quantized to 1/4
/// pixel is biased if estimated as the most common adjacent difference.
/// Limit pair distances to powers of two to bound work on large selections.
fn evidence(points: &[Option<f64>], advance: f64, tolerance: f64) -> Option<Evidence> {
    let mut local = Vec::new();
    let mut long = Vec::new();
    let mut start = 0;
    for end in 0..=points.len() {
        if points.get(end).is_some_and(Option::is_some) {
            continue;
        }
        for j in start..end {
            for d in [1, 2, 4, 8, 16, 32, 64] {
                if j + d >= end {
                    break;
                }
                let pitch = (points[j + d]? - points[j]?) / d as f64;
                if d == 1 {
                    local.push(pitch)
                }
                if d >= 4 && (pitch - advance).abs() < advance * 0.40 {
                    long.push(pitch)
                }
            }
        }
        start = end + 1;
    }
    if local.is_empty() {
        return None;
    }
    let pitch = if long.is_empty() {
        median(local.clone())
    } else {
        median(long)
    };
    if !(advance * 0.60..=advance * 1.40).contains(&pitch) {
        return None;
    }
    let samples = local
        .iter()
        .filter(|v| (**v - pitch).abs() <= tolerance)
        .count();
    (samples > 0).then_some(Evidence {
        pitch,
        samples,
        ratio: samples as f64 / local.len() as f64,
    })
}

/// Measure the original line, independent of replacement text or tuning.
/// Punctuation, spacing characters and numbers break a run: their widths
/// are not evidence of a smaller full-width CJK advance.
pub fn estimate(line: &Line) -> Option<SpacingEstimate> {
    let f = &line.fit;
    let text = line.text().chars().take(2049).collect::<Vec<_>>();
    let n = text.len();
    if !(2..=2048).contains(&n) {
        return None;
    }
    let mut widths = vec![None; n];
    for (i, &c) in text.iter().enumerate() {
        if !ideograph(c) {
            continue;
        }
        let face = font(line, i).0;
        if !(5.0..=256.).contains(&face.size) {
            continue;
        }
        let g = glyph(face, c, 0.);
        let advance = if g.present && g.advance > 0. {
            g.advance
        } else {
            face.size
        };
        widths[i] = Some(advance);
    }
    let observed = widths.iter().flatten().copied().collect::<Vec<_>>();
    if observed.len() < 2 {
        return None;
    }
    let advance = median(observed);
    let has_pens = f.positions.len() == n;
    let has_ocr = line.reading.centers.len() == n;
    let photo = Ink::read(line);
    let mut pens = vec![None; n];
    let mut masks = vec![None; n];
    let mut edges = vec![None; n];
    let mut gaps = Vec::new();
    let verified = super::cjk::grid(f, &text);
    let projected = if photo.is_some() && line.icons.is_empty() && (!has_pens || f.exact < 0.9) {
        projected(line, &text, advance)
    } else {
        None
    };
    for (i, &ch) in text.iter().enumerate() {
        let Some(w) = widths[i].filter(|v| (*v - advance).abs() <= advance * 0.08) else {
            continue;
        };
        let pen = has_pens
            .then(|| f.positions[i])
            .filter(|x| x.is_finite() && x.abs() < 1e7);
        pens[i] = pen;
        let Some(mask) = &photo else { continue };
        let (rough, typical) = if let Some(slots) = &projected {
            slots[i]
        } else if let Some(x) = pen {
            (x, w)
        } else if has_ocr {
            (f64::from(line.ink.x) + line.reading.centers[i] - w * 0.5, w)
        } else {
            continue;
        };
        let Some(span) = mask.interval(rough, typical) else {
            continue;
        };
        let core = if f.exact >= 0.95 {
            pen.and_then(|x| mask.core(i, ch, x))
        } else {
            None
        };
        edges[i] = Some(core.unwrap_or(span));
        let g = glyph(font(line, i).0, ch, 0.);
        // Correct for unequal left and right bearings only where the
        // local face is credible. An unknown font uses the ink centre.
        let bearing = if f.exact >= 0.90 {
            f64::from(g.left) + 0.5 * f64::from(g.w())
        } else {
            w * 0.5
        };
        masks[i] = Some(0.5 * (f64::from(span.0) + f64::from(span.1)) - bearing);
    }
    for pair in edges.windows(2) {
        if let [Some((_, r)), Some((l, _))] = pair {
            let gap = f64::from(l - r);
            if gap.abs() < advance * 0.65 {
                gaps.push(gap);
            }
        }
    }
    let from_mask = !gaps.is_empty();
    let gap = from_mask.then(|| median(gaps));
    let fitted = evidence(&pens, advance, 0.55);
    let pixels = evidence(&masks, advance, (advance * 0.12).max(2.));
    let ocr = has_ocr
        .then(|| {
            let centers = widths
                .iter()
                .zip(&line.reading.centers)
                .map(|(w, &x)| (w.is_some() && x.is_finite()).then_some(x))
                .collect::<Vec<_>>();
            evidence(&centers, advance, (advance * 0.20).max(3.))
        })
        .flatten();
    let agrees =
        |a: Evidence, b: Evidence| (a.pitch - b.pitch).abs() <= (advance * 0.035).max(0.45);
    // OCR centres are noisy and their patches have side bearings of
    // their own. They can corroborate a pitch, never override valid ink.
    let independent = pixels.filter(|p| p.ratio >= 0.80 && p.samples >= 5);
    let use_mask = independent.is_some_and(|image| {
        fitted.is_none_or(|pens| {
            // A small error at every slot can shift the far end by several
            // pixels. Prefer consistent image evidence to an unverified grid.
            let drift = (image.pitch - pens.pitch).abs() * image.samples.min(24) as f64;
            pens.ratio < 0.65 || f.exact < 0.90 && (!agrees(image, pens) || drift > 1.5)
        })
    });
    let measured = if use_mask {
        independent?
    } else {
        fitted.or(pixels).or(ocr)?
    };
    let supports = pixels.is_some_and(|p| agrees(p, measured) && p.ratio >= 0.6);
    let corroborated = ocr.is_some_and(|p| agrees(p, measured) && p.ratio >= 0.6);
    let old = advance + f.tracking;
    let pitch = if let Some(g) = verified {
        g.pitch
    } else if fitted.is_some()
        && !use_mask
        && f.exact >= 0.95
        && (old - measured.pitch).abs() * measured.samples.min(24) as f64 <= 0.30
    {
        old
    } else {
        measured.pitch
    };
    let samples = measured.samples;
    let score = if verified.is_some() {
        0.99
    } else {
        0.40 * measured.ratio
            + 0.20 * (samples as f64 / 6.).min(1.)
            + if supports { 0.20 } else { 0. }
            + if corroborated { 0.05 } else { 0. }
            + if fitted.is_some() && f.exact >= 0.95 {
                0.15
            } else {
                0.
            }
    };
    Some(SpacingEstimate {
        pitch,
        advance,
        tracking: pitch - advance,
        gap,
        confidence: score,
        samples,
        reliable: samples >= 3
            && score >= 0.74
            && (verified.is_some()
                || supports && (fitted.is_some() || corroborated || independent.is_some())
                || fitted.is_some() && f.exact >= 0.99 && photo.is_none()),
        from_mask,
    })
}

/// Optional measurements for proportional Latin text. Neither the average
/// pitch nor the average advance is a full-width CJK cell.
pub fn estimate_latin(line: &Line) -> Option<SpacingEstimate> {
    use crate::{fitting, raster};
    let f = &line.fit;
    if !line.text().is_ascii()
        || !(8..=256).contains(&line.text().len())
        || f.positions.len() != line.text().len()
        || !f.exact.is_finite()
        || f.exact < 0.99
        || !f.x.is_finite()
        || !f.subpixel
        || f.face.gdi()
        || f.blend.is_some()
        || !line.icons.is_empty()
        || !f.runs.is_empty()
        || f.uniform_replacement.is_some()
        || f.positions.iter().any(|x| !x.is_finite() || x.abs() > 1e7)
        || f.positions.windows(2).any(|p| p[1] <= p[0])
    {
        return None;
    }
    let text = line.text().chars().collect::<Vec<_>>();
    let letters = (0..text.len() - 1)
        .filter(|&i| text[i].is_ascii_alphabetic() && text[i + 1].is_ascii_alphabetic())
        .collect::<Vec<_>>();
    if letters.len() < 4
        || raster::nominal_ids(&f.face.family, f.face.weight, &text)?.contains(&0)
        || raster::mono_offsets(&f.face, &text).is_some()
        || f.shaped
            && raster::ligatures(&f.face, &text)
                .iter()
                .any(Option::is_some)
    {
        return None;
    }
    // Both shapers include kerning. A hinted face rounds advances at the
    // logical ppem before scaling to physical pixels. Never substitute a
    // sum of unkerned character widths for either measurement.
    let primary = if f.latin_ppem == 0 {
        raster::browser_advances(&f.face, &text)
    } else {
        fitting::hinted_widths(&f.face, &text, f.latin_ppem)
    };
    let separate = || {
        if f.latin_ppem == 0 {
            raster::separate_advances(&f.face, &text)
        } else {
            fitting::hinted_separate(&f.face, &text, f.latin_ppem)
        }
    };
    let (advance, tracking, uncertainty) = primary
        .as_ref()
        .and_then(|ws| latin_fit(line, &text, ws, &letters))
        .or_else(|| {
            if f.shaped {
                None
            } else {
                latin_fit(line, &text, &separate()?, &letters)
            }
        })?;
    let mut gaps = Vec::new();
    if let Some(ink) = Ink::read(line) {
        let spans = text
            .iter()
            .enumerate()
            .map(|(i, &c)| ink.core(i, c, f.positions[i]))
            .collect::<Vec<_>>();
        for &i in &letters {
            if let (Some((_, a)), Some((b, _))) = (spans[i], spans[i + 1]) {
                gaps.push(f64::from(b - a));
            }
        }
    }
    let from_mask = !gaps.is_empty();
    Some(SpacingEstimate {
        pitch: advance + tracking,
        advance,
        tracking,
        gap: from_mask.then(|| median(gaps)),
        from_mask,
        samples: letters.len(),
        reliable: true,
        confidence: (0.99 - uncertainty * 2.).clamp(0., 0.99),
    })
}

fn latin_fit(
    line: &Line,
    text: &[char],
    widths: &[f64],
    letters: &[usize],
) -> Option<(f64, f64, f64)> {
    if widths.len() != text.len() || widths.iter().any(|&w| !w.is_finite() || w <= 0.) {
        return None;
    }
    let mut points = Vec::new();
    let mut pen = 0.;
    for (i, &ch) in text.iter().enumerate() {
        if !ch.is_ascii_whitespace() {
            points.push((i as f64, line.fit.positions[i] - pen));
        }
        pen += widths[i];
    }
    // Every visible pair bounds the same unknown slope after subtracting
    // the shaped advances. Each endpoint was rounded by at most 1/8 px.
    let (mut low, mut high) = (-4_f64, 4_f64);
    for (i, &(x, y)) in points.iter().enumerate() {
        for &(u, v) in &points[i + 1..] {
            low = low.max((v - y - 0.25) / (u - x));
            high = high.min((v - y + 0.25) / (u - x));
            if high < low {
                return None;
            }
        }
    }
    if high - low > 0.08 {
        return None;
    }
    let likely = |t| (low..=high).contains(&t);
    let tracking = if likely(0.) {
        0.
    } else if likely(line.fit.tracking) {
        line.fit.tracking
    } else {
        (low + high) * 0.5
    };
    if points
        .iter()
        .any(|&(i, y)| (y - i * tracking - line.fit.x).abs() > 0.26)
    {
        return None;
    }
    let advance = letters.iter().map(|&i| widths[i]).sum::<f64>() / letters.len() as f64;
    Some((advance, tracking, high - low))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Fit, Reading, Rect};
    use image::{GrayImage, Luma};

    fn image_line(pitch: f64) -> Line {
        let n = 24;
        let left = 19;
        let positions = (0..n)
            .map(|i| left as f64 + pitch * i as f64)
            .collect::<Vec<_>>();
        let width = ((*positions.last().unwrap()).round() as i32 - left + 14) as u32;
        let erase = GrayImage::from_fn(width, 16, |x, _| {
            let visible = positions.iter().any(|&p| {
                let local = x as i32 + left - p.round() as i32;
                (0..14).contains(&local)
            });
            Luma([u8::from(visible) * 255])
        });
        Line {
            reading: Reading {
                text: "国".repeat(n),
                score: 1.,
                ..Default::default()
            },
            ink: Rect::new(left, 4, width as i32, 16),
            erase,
            fit: Fit {
                face: Face::new("Microsoft YaHei", 20., 400, 12),
                baseline: 19,
                positions,
                exact: 0.7,
                tracking: 3.,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn image_recovers_negative_spacing_without_usable_pens() {
        let mut line = image_line(19.75);
        line.fit.positions.clear();
        let measured = estimate(&line).unwrap();
        assert!(measured.from_mask && measured.reliable);
        assert!((measured.pitch - 19.75).abs() < 0.03, "{measured:?}");
        assert!((measured.tracking + 0.25).abs() < 0.03);
        assert_eq!(measured.gap, Some(6.));
        assert_eq!(measured.samples, 23);
        line.fit.positions = (0..24).map(|i| 16. + i as f64 * 20.).collect();
        assert_eq!(estimate(&line).unwrap().pitch, measured.pitch);
    }

    #[test]
    fn margins_and_manual_tuning_do_not_change_the_source_measurement() {
        let mut line = image_line(20.5);
        let observed = estimate(&line).unwrap();
        assert_eq!(observed.tracking, 0.5);
        line.zone = Rect::new(0, 0, 3000, 98);
        line.tune.tracking = -1.;
        line.tune.size = 15.;
        line.tune.enabled = false;
        assert_eq!(Some(observed), estimate(&line));
    }

    #[test]
    fn narrow_digits_and_punctuation_do_not_count_as_han_intervals() {
        let mut line = image_line(20.);
        line.erase = GrayImage::default();
        line.reading.text = "第09项：会议通知，请查收".into();
        line.fit.positions = vec![
            0., 20., 31., 42., 62., 82., 102., 122., 142., 162., 182., 202., 222.,
        ];
        let measured = estimate(&line).unwrap();
        assert_eq!((measured.samples, measured.pitch), (5, 20.));
        assert!(!measured.from_mask && measured.gap.is_none() && !measured.reliable);
        line.reading.text = "1234".into();
        assert!(estimate(&line).is_none());
        line.reading.text = "标题".into();
        line.fit.positions = vec![30., 50.];
        assert!(!estimate(&line).unwrap().reliable);
        line.fit.positions[1] = f64::NAN;
        assert!(estimate(&line).is_none());
    }

    #[test]
    fn latin_spacing_uses_kerning_and_logical_strikes() {
        let phrase = "AVATAR Wave Over The Valley";
        let text = phrase.chars().collect::<Vec<_>>();
        for (ppem, tracking) in [(0, 0.25), (0, -0.375), (15, 0.5)] {
            let face = Face::new("Arial", 18.75, 400, 12);
            let widths = if ppem > 0 {
                crate::fitting::hinted_widths(&face, &text, ppem).unwrap()
            } else {
                crate::raster::browser_advances(&face, &text).unwrap()
            };
            let mut x: f64 = 20.;
            let positions = widths
                .into_iter()
                .map(|width| {
                    let pos = (4. * x).round() / 4.;
                    x += width + tracking;
                    pos
                })
                .collect();
            let mut line = Line {
                reading: Reading {
                    text: phrase.into(),
                    score: 1.,
                    ..Default::default()
                },
                fit: Fit {
                    face,
                    positions,
                    x: 20.,
                    subpixel: true,
                    exact: 1.,
                    latin_ppem: ppem,
                    ..Default::default()
                },
                ..Default::default()
            };
            assert!(estimate(&line).is_none());
            let m = estimate_latin(&line).unwrap();
            assert!((m.tracking - tracking).abs() < 0.02, "{m:?}");
            line.fit.positions[4] += 1.;
            assert!(estimate_latin(&line).is_none());
            line.fit.exact = 0.7;
            line.fit.positions[4] -= 1.;
            assert!(estimate_latin(&line).is_none());
        }
    }
}
