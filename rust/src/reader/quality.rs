//! Replacement quality is independent of proof generation and pagination.
use super::{Quality, Row, is_shaped};
use crate::{
    model::{Color, Face, Fit, Line, Lut, Rect},
    pixels, raster,
};
use image::{GrayImage, RgbImage};
mod sampling;

fn has_contrast(a: Color, b: Color) -> bool {
    (0..3).any(|c| a[c].abs_diff(b[c]) >= 16)
}

/// Thin fonts can have very few fully covered pixels. The detector's
/// dominant colour then reflects a partial edge. A darker (or lighter)
/// sample is credible only when supported by connected strokes in several
/// separate character cells, on a uniform background with a single ink.
fn stroke_ink(line: &Line, source: &RgbImage) -> Option<Color> {
    let r = line.ink;
    let positions = &line.fit.positions;
    if !line.fit.runs.is_empty()
        || line.fit.blend.is_some()
        || !(6..=4096).contains(&positions.len())
        || positions.windows(2).any(|p| p[1] <= p[0])
        || r.w < 3
        || r.h < 3
        || r.intersect(Rect::image(source)) != r
        || line.erase.dimensions() != (r.w as u32, r.h as u32)
        || line.fill.pixels().any(|p| p.0 != line.bg)
    {
        return None;
    }
    let delta = |rgb: Color| [0, 1, 2].map(|i| i32::from(rgb[i]) - i32::from(line.bg[i]));
    let axis = delta(line.fg);
    let norm = axis.iter().map(|v| v * v).sum::<i32>();
    if norm < 32 * 32 {
        return None;
    }
    let measure = |x: u32, y: u32| {
        if line.erase[(x, y)][0] == 0 {
            return None;
        }
        let sample = source[(r.x as u32 + x, r.y as u32 + y)].0;
        if sample == line.bg {
            return None;
        }
        let d = delta(sample);
        let dot = d.iter().zip(axis).map(|(a, b)| a * b).sum::<i32>();
        let aligned = dot >= 0 && (0..3).all(|j| (d[j] * norm - axis[j] * dot).abs() <= 3 * norm);
        Some((sample, dot, aligned))
    };
    let mut peaks = vec![(0, line.fg); positions.len()];
    let mut slot = 0;
    let mut total = 0usize;
    let mut off_axis = 0usize;
    for x in 0..r.w as u32 {
        while slot + 1 < positions.len() && positions[slot + 1] <= r.x as f64 + x as f64 {
            slot += 1
        }
        for y in 0..r.h as u32 {
            let Some((sample, dot, aligned)) = measure(x, y) else {
                continue;
            };
            total += 1;
            if !aligned {
                off_axis += 1;
                continue;
            }
            if dot <= peaks[slot].0 || dot * 100 <= 103 * norm {
                continue;
            }
            let mut support = 0;
            'adjacent: for b in y.saturating_sub(1)..=(y + 1).min(r.h as u32 - 1) {
                for a in x.saturating_sub(1)..=(x + 1).min(r.w as u32 - 1) {
                    if (a, b) != (x, y)
                        && measure(a, b)
                            .is_some_and(|(_, strength, ok)| ok && strength * 5 > norm * 2)
                    {
                        support += 1;
                        if support == 2 {
                            peaks[slot] = (dot, sample);
                            break 'adjacent;
                        }
                    }
                }
            }
        }
    }
    if total < 32 || off_axis * 200 > total {
        return None;
    }
    // Ignore an isolated blob, or even a blob straddling adjacent cells.
    let rank = 3.max(peaks.len() / 10);
    let (_, peak, _) = peaks.select_nth_unstable_by_key(rank, |p| std::cmp::Reverse(*p));
    (peak.0 > 0 && peak.0 * 100 <= 145 * norm).then_some(peak.1)
}

fn ink(line: &Line, source: &RgbImage) -> Color {
    // When the wrong outline was fitted, mask level 255 can have sampled
    // bare paper. The detector's dominant core colour is independent of
    // glyph alignment, and remains usable for a manual replacement.
    line.tune.color.unwrap_or_else(|| {
        if line.fit.exact < 0.90 && has_contrast(line.fg, line.bg) {
            stroke_ink(line, source).unwrap_or(line.fg)
        } else {
            line.fit.foreground
        }
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Policy {
    /// Render all glyphs with a single coverage value per pixel.
    Whole,
    /// Leave unedited parts of an accurately matched line untouched.
    Scaled,
    /// Body geometry is shared across the column but there is no trusted
    /// LCD transfer. Retain the physical-size hints, using one neutral
    /// coverage per pixel for every unedited glyph.
    Body,
}

pub(super) fn choose(q: Quality, line: &Line, row: &Row, face: &Face) -> Option<Policy> {
    match q {
        Quality::Match => return None,
        Quality::Clear => return Some(Policy::Whole),
        Quality::Auto => {}
    }
    let fit = &line.fit;
    if let Some(a) = &row.adaptive {
        if line.tune.mode != 0 {
            return None;
        }
        if line.tune.color.is_some()
            || line.tune.size > 0.
            || line.tune.weight > 0
            || !line.tune.family.is_empty()
        {
            return Some(Policy::Whole);
        }
        if !a.reliable {
            // A weak row in an otherwise reliable column uses the column's
            // calibrated run below. Only a uniformly weak column needs a
            // fresh grayscale transfer. Keep the outline integrator for
            // bitmap strikes and unknown backends.
            return Some(
                if a.body
                    && a.runs
                        .iter()
                        .all(|r| matches!(r.face.mode, 12 | 13 | 44 | 45 | 112 | 113 | 145))
                {
                    Policy::Body
                } else {
                    Policy::Whole
                },
            );
        }
        return (!line.tune.styles.is_empty() || row.scales.iter().any(|v| (*v - 1.).abs() > 1e-5))
            .then_some(Policy::Scaled);
    }
    let changed = face != &fit.face
        || line.tune.color.is_some_and(|ink| ink != fit.foreground)
        || line.tune.tracking.abs() > 1e-5;
    // Do not extrapolate a noisy, underdetermined RGB transfer into a
    // different typeface. Keep manual renderer choices when explicitly set.
    // A missing but uniformly spaced body face can have a reliable,
    // independently calibrated monotone grayscale curve. Keep that curve
    // consistent across page turns, even when no repeated glyph is available.
    if !changed
        && !fit.runs.is_empty()
        && row.scales.is_empty()
        && fit
            .uniform_replacement
            .as_ref()
            .is_some_and(|run| matches!(run.face.mode, 112 | 113 | 145))
    {
        return None;
    }
    let user_mode = line.tune.mode != 0;
    if !user_mode
        && (changed
            || fit.uniform_replacement.is_some()
            || fit.positions.is_empty()
            || !fit.exact.is_finite()
            || fit.exact < 0.90
            || (fit.exact < 0.99
                && (fit.similarity < 0.995
                    || matches!(face.mode, 1 | 10..=13 | 20 | 22 | 23 | 44 | 45 | 436..=544)))
            || crate::font_index::available_family(&face.family).is_none())
    {
        return Some(Policy::Whole);
    }
    if !user_mode && fit.runs.is_empty() && line.text().is_ascii() && !row.text.is_ascii() {
        // A successful Latin fit says nothing about a missing Chinese
        // fallback. Use fresh coverage instead of the Latin LCD palette.
        let chars: Vec<_> = row
            .text
            .chars()
            .filter(|c| !c.is_ascii() && !c.is_whitespace())
            .collect();
        if !chars.is_empty()
            && raster::nominal_ids(&face.family, face.weight, &chars)
                .is_none_or(|ids| ids.contains(&0))
        {
            return Some(Policy::Whole);
        }
    }
    if line
        .tune
        .styles
        .iter()
        .any(|s| super::spans::changes_metrics(s) || s.color.is_some())
    {
        return Some(Policy::Scaled);
    }
    row.scales
        .iter()
        .any(|&s| (s - 1.).abs() > 1e-5)
        .then_some(Policy::Scaled)
}

struct WarmRow<'a> {
    row: &'a Row,
    face: &'a Face,
    styles: Option<&'a Fit>,
    policy: Policy,
}

pub(super) fn warm(jobs: &[(&Line, Row, Face, Option<Policy>)]) {
    let rows = jobs.iter().filter_map(|(line, row, face, policy)| {
        let policy = (*policy)?;
        let f = &line.fit;
        let styled = row.adaptive.is_none()
            && !f.runs.is_empty()
            && f.face == *face
            && line.tune.color.is_none_or(|c| c == f.foreground);
        Some(WarmRow {
            row,
            face,
            styles: styled.then_some(f),
            policy,
        })
    });
    sampling::warm(rows)
}

pub(super) struct Target<'a> {
    pub source: &'a RgbImage,
    pub image: &'a mut RgbImage,
    pub area: Rect,
    pub protected: &'a GrayImage,
    pub row: &'a Row,
    pub text: &'a [char],
    pub policy: Policy,
}
struct Style<'a> {
    face: &'a Face,
    ink: Color,
    lut: &'a Lut,
    blend: Option<&'a Lut>,
    baseline: i32,
    subpixel: bool,
    record: bool,
    shaped: bool,
}

impl Target<'_> {
    pub(super) fn draw_edited(
        &mut self,
        line: &Line,
        runs: &[crate::model::StyleRun],
        adjust: bool,
    ) {
        let old = self.policy;
        let body = self.row.adaptive.as_ref().is_some_and(|style| style.body);
        for r in runs {
            let edited = super::spans::edit_at(line, r.start)
                .is_some_and(|s| super::spans::changes_metrics(s) || s.color.is_some());
            // The adaptive projection has already resolved this style. Its
            // offsets belong to the new text and can refer to a completely
            // different source run, especially around punctuation.
            let unchanged = || {
                line.fit
                    .runs
                    .iter()
                    .find(|s| s.start <= r.start && r.start < s.end)
                    .map_or_else(
                        || r.face == line.fit.face && r.lut[255] == line.fit.foreground,
                        |s| s.face == r.face && s.lut[255] == r.lut[255],
                    )
            };
            self.policy = if edited && (body || !unchanged()) {
                Policy::Whole
            } else {
                old
            };
            self.run(
                r.start,
                r.end,
                Style {
                    face: &r.face,
                    ink: r.lut[255],
                    lut: &r.lut,
                    blend: None,
                    baseline: self.row.baseline + r.dy,
                    subpixel: r.subpixel || adjust && r.face.subpixel(),
                    record: r.face.subpixel(),
                    shaped: is_shaped(line, &r.face, self.row),
                },
            );
        }
        self.policy = old;
    }
    pub(super) fn draw(&mut self, line: &Line, face: &Face, adjust: bool, override_lut: bool) {
        let fit = &line.fit;
        if !fit.runs.is_empty() && fit.face == *face && !override_lut {
            let fragmented = fit.uniform_replacement.is_none()
                && fit.exact < 0.8
                && fit.runs.len() >= 5
                && fit.runs.len() * 3 > fit.positions.len();
            for span in crate::inline::replacement_runs(fit, self.text) {
                self.run(
                    span.start,
                    span.end,
                    Style {
                        face: &span.face,
                        ink: if fragmented {
                            ink(line, self.source)
                        } else {
                            span.lut[255]
                        },
                        lut: &span.lut,
                        blend: None,
                        baseline: self.row.baseline + span.dy,
                        subpixel: span.subpixel || (adjust && span.face.subpixel()),
                        record: span.face.subpixel(),
                        shaped: fit.shaped,
                    },
                );
            }
        } else {
            let ink = ink(line, self.source);
            let replacement;
            let lut = if override_lut {
                replacement = pixels::linear_lut(fit.background, ink);
                &replacement
            } else {
                &fit.lut
            };
            self.run(
                0,
                self.text.len(),
                Style {
                    face,
                    ink,
                    lut,
                    blend: if override_lut {
                        None
                    } else {
                        fit.blend.as_ref()
                    },
                    baseline: self.row.baseline,
                    subpixel: fit.subpixel || adjust,
                    record: face.subpixel() || fit.latin_ppem != 0,
                    shaped: is_shaped(line, face, self.row),
                },
            );
        }
    }
    fn run(&mut self, start: usize, end: usize, style: Style<'_>) {
        let end = end.min(self.text.len()).min(self.row.positions.len());
        if start >= end {
            return;
        }
        let mut clear: Vec<bool> = (start..end)
            .map(|i| {
                self.policy == Policy::Whole
                    || self
                        .row
                        .scales
                        .get(i)
                        .is_some_and(|s| (s - 1.).abs() > 1e-5)
            })
            .collect();
        if style.shaped && self.policy != Policy::Whole {
            // Keep a ligature or contextual substitution in one shaping run.
            let mut i = 0;
            while i < clear.len() {
                if self.text[start + i].is_ascii_alphabetic() {
                    let mut next = i + 1;
                    while next < clear.len() && self.text[start + next].is_ascii_alphabetic() {
                        next += 1
                    }
                    if clear[i..next].contains(&true)
                        && clear[i..next].contains(&false)
                        && raster::ligatures(style.face, &self.text[start + i..start + next])
                            .iter()
                            .any(Option::is_some)
                    {
                        clear[i..next].fill(true)
                    }
                    i = next;
                } else {
                    i += 1
                }
            }
        }
        let mut i = 0;
        while i < clear.len() {
            let mut next = i + 1;
            while next < clear.len() && clear[next] == clear[i] {
                next += 1
            }
            let a = start + i;
            let b = start + next;
            if clear[i] {
                self.paint_clear(a, b, &style);
            } else {
                let (mut mask, overlaps) = pixels::draw_mask(
                    self.area,
                    style.face,
                    &self.text[a..b],
                    &self.row.positions[a..b],
                    style.baseline,
                    style.subpixel,
                    style.record && self.policy != Policy::Body,
                    style.shaped,
                );
                pixels::suppress(&mut mask, self.protected);
                if self.policy == Policy::Body {
                    // Integrate the native LCD samples before painting. A
                    // single scalar alpha preserves stroke area without
                    // carrying local RGB edges or per-glyph contrast boosts
                    // from independently fitted pieces of the source row.
                    for p in mask.pixels_mut() {
                        let alpha = (u16::from(p[0]) + u16::from(p[1]) + u16::from(p[2]) + 1) / 3;
                        p.0.fill(alpha as u8);
                    }
                    composite(self.image, &mask, style.ink);
                } else {
                    pixels::paint(self.image, &mask, style.lut, style.blend, &overlaps);
                }
            }
            i = next;
        }
    }
    fn paint_clear(&mut self, start: usize, end: usize, style: &Style<'_>) {
        let mut mask = RgbImage::new(self.image.width(), self.image.height());
        let chars = &self.text[start..end];
        let clusters = if style.shaped {
            raster::ligatures(style.face, chars)
        } else {
            Vec::new()
        };
        for (j, &ch) in chars.iter().enumerate() {
            let id = clusters.get(j).copied().flatten().unwrap_or(ch as u32);
            if ch.is_whitespace() || id == 0 {
                continue;
            }
            let scale = self.row.scales.get(start + j).copied().unwrap_or(1.);
            let (pen, glyph) =
                sampling::glyph(style.face, id, self.row.positions[start + j], scale as f32);
            pixels::place(
                &mut mask,
                &glyph,
                pen - self.area.x,
                style.baseline - self.area.y,
            );
        }
        pixels::suppress(&mut mask, self.protected);
        composite(self.image, &mask, style.ink);
    }
}

/// Contrast adjustment is monotone, endpoint-preserving and applied to the
/// glyph alpha before blending. Pixels outside the support remain untouched.
fn response(mask: &RgbImage, em: f64) -> [u8; 256] {
    let mut sum = 0u64;
    let mut energy = 0u64;
    for p in mask.pixels() {
        let a = u64::from(p[0]);
        sum += a;
        energy += a * a;
    }
    let density = energy as f64 / (sum.max(1) as f64 * 255.);
    let small = ((24. - em) / 14.).clamp(0., 1.);
    let slope = 0.12 + 0.28 * small;
    let gain = (0.68 - density).mul_add(1.2, 0.04).clamp(0., 0.32) * small;
    std::array::from_fn(|i| {
        let a = i as f64 / 255.;
        let value = a + a * (1. - a) * (slope * (2. * a - 1.) + gain);
        (value * 255.).round().clamp(0., 255.) as u8
    })
}

fn composite(dest: &mut RgbImage, mask: &RgbImage, ink: Color) {
    for (x, y, p) in mask.enumerate_pixels() {
        let value = p[0];
        if value == 0 {
            continue;
        }
        // Suppress a lone coverage speck only. Any connected stroke or
        // solid punctuation is retained, including a one-pixel full stop.
        if value <= 8
            && !(y.saturating_sub(1)..=(y + 1).min(mask.height() - 1)).any(|j| {
                (x.saturating_sub(1)..=(x + 1).min(mask.width() - 1))
                    .any(|i| (i, j) != (x, y) && mask[(i, j)][0] != 0)
            })
        {
            continue;
        }
        let a = u32::from(value);
        let target = &mut dest[(x, y)];
        for c in 0..3 {
            target[c] =
                ((u32::from(target[c]) * (255 - a) + u32::from(ink[c]) * a + 127) / 255) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::{Document, Fit, Reading},
        reader::{Mode, Page, render_with_quality},
    };
    use image::{Luma, Rgb};

    fn demo() -> (Document, Page) {
        let pane = Rect::new(0, 0, 196, 40);
        let paper = [255; 3];
        let fg = [27; 3];
        let positions: Vec<_> = (0..10).map(|i| 10.25 + 17. * f64::from(i)).collect();
        let baseline = 27;
        let doc = Document {
            source: RgbImage::from_pixel(196, 40, Rgb(paper)),
            grid: GrayImage::new(196, 40),
            lines: vec![Line {
                bg: paper,
                fg,
                zone: pane,
                reading: Reading {
                    text: "湖面升起一层薄薄的雾".into(),
                    ..Default::default()
                },
                fit: Fit {
                    face: Face::new("Microsoft YaHei", 17., 400, 12),
                    foreground: fg,
                    background: paper,
                    x: positions[0],
                    positions: positions.clone(),
                    baseline,
                    subpixel: true,
                    exact: 1.,
                    similarity: 1.,
                    error: 0.,
                    lut: pixels::linear_lut(paper, fg),
                    ..Default::default()
                },
                ..Default::default()
            }],
            ..Default::default()
        };
        let page = Page {
            rows: vec![Row {
                text: "河边柳树抽出了新枝。".into(),
                positions,
                baseline,
                ..Default::default()
            }],
            ..Default::default()
        };
        (doc, page)
    }

    #[test]
    fn auto_keeps_trusted_coverage_and_clears_only_the_edited_part() {
        let (doc, mut page) = demo();
        let draw = |page: &Page, quality| render_with_quality(&doc, page, Mode::Replace, quality);
        let native = draw(&page, Quality::Match);
        assert_eq!(native, draw(&page, Quality::Auto));
        let gray = draw(&page, Quality::Clear);
        assert!(gray.pixels().all(|p| p[0] == p[1] && p[1] == p[2]));
        assert!(gray.pixels().any(|p| p[0] < 128));
        page.rows[0].scales = vec![1., 1., 1., 1., 0.82, 0.82, 1., 1., 1., 1.];
        let partial = draw(&page, Quality::Auto);
        let left = Rect::new(0, 0, 65, 40);
        assert_eq!(pixels::crop(&partial, left), pixels::crop(&native, left));
        let middle = pixels::crop(&partial, Rect::new(80, 0, 28, 40));
        assert!(middle.pixels().any(|p| p[0] < 128));
        assert!(middle.pixels().all(|p| p[0] == p[1] && p[1] == p[2]));
        for mode in [Mode::Proof, Mode::Diff, Mode::Source] {
            assert_eq!(
                render_with_quality(&doc, &page, mode, Quality::Clear),
                render_with_quality(&doc, &page, mode, Quality::Match)
            );
        }
    }

    #[test]
    fn shared_body_ignores_source_confidence_and_local_palettes() {
        use crate::{model::StyleRun, reader::AdaptiveStyle};
        use std::sync::Arc;

        let (mut doc, mut page) = demo();
        let run = StyleRun {
            start: 0,
            end: 10,
            face: doc.lines[0].fit.face.clone(),
            lut: doc.lines[0].fit.lut,
            dy: 0,
            subpixel: true,
        };
        page.rows[0].text = "“柳树”，又发芽了。".into();
        page.rows[0].adaptive = Some(Arc::new(AdaptiveStyle {
            runs: vec![run.clone()],
            reliable: true,
            body: true,
        }));
        let draw =
            |doc: &Document, page: &Page, q| render_with_quality(doc, page, Mode::Replace, q);
        let trusted = draw(&doc, &page, Quality::Auto);
        assert_eq!(trusted, draw(&doc, &page, Quality::Match));
        let clear = draw(&doc, &page, Quality::Clear);
        let mut suspect = run;
        suspect.face.weight = 700;
        suspect.lut = pixels::linear_lut([255; 3], [185, 100, 200]);
        let f = &mut doc.lines[0].fit;
        f.exact = 0.74;
        f.foreground = [250; 3];
        f.runs = vec![suspect.clone()];
        f.uniform_replacement = Some(suspect);
        assert_eq!(trusted, draw(&doc, &page, Quality::Auto));
        assert_eq!(clear, draw(&doc, &page, Quality::Clear));
        Arc::make_mut(page.rows[0].adaptive.as_mut().unwrap()).reliable = false;
        let neutral = draw(&doc, &page, Quality::Auto);
        assert!(neutral.pixels().all(|p| p[0] == p[1] && p[1] == p[2]));
        let mass = |im: &RgbImage| im.as_raw().iter().map(|&v| f64::from(255 - v)).sum::<f64>();
        assert!(mass(&trusted) > 0.);
        assert!((mass(&neutral) / mass(&trusted) - 1.).abs() < 0.005);
        doc.lines[0].fit.exact = 1.;
        doc.lines[0].fit.runs.clear();
        assert_eq!(neutral, draw(&doc, &page, Quality::Auto));
        // The explicit native backend and untouched proof/kept rows still
        // bypass the automatic body policy.
        doc.lines[0].tune.mode = 12;
        assert_eq!(trusted, draw(&doc, &page, Quality::Auto));
        assert_eq!(clear, draw(&doc, &page, Quality::Clear));
        page.rows[0].keep = true;
        assert_eq!(doc.source, draw(&doc, &page, Quality::Auto));
        for mode in [Mode::Proof, Mode::Diff, Mode::Source] {
            assert_eq!(
                render_with_quality(&doc, &page, mode, Quality::Auto),
                render_with_quality(&doc, &Page::default(), mode, Quality::Match)
            );
        }
    }

    #[test]
    fn incorrect_lut_does_not_bleach_text_or_paint_over_protected_pixels() {
        let (mut doc, page) = demo();
        let f = &mut doc.lines[0].fit;
        f.exact = 0.16;
        f.similarity = 0.89;
        f.foreground = [255; 3];
        f.lut = [[255; 3]; 256];
        doc.holes = vec![Rect::new(40, 0, 16, 40)];
        for y in 0..40 {
            for x in 80..94 {
                doc.grid[(x, y)] = Luma([255]);
            }
        }
        let auto = render_with_quality(&doc, &page, Mode::Replace, Quality::Auto);
        assert!(auto.pixels().any(|p| p[0] < 60));
        for r in [doc.holes[0], Rect::new(80, 0, 14, 40)] {
            assert_eq!(pixels::crop(&auto, r), pixels::crop(&doc.source, r));
        }
        doc.lines[0].tune.color = Some([30, 90, 210]);
        let tinted = render_with_quality(&doc, &page, Mode::Replace, Quality::Clear);
        assert!(tinted.pixels().any(|p| p[2] > p[0].saturating_add(50)));
        assert!(tinted.pixels().all(|p| p[0] <= p[1] && p[1] <= p[2]));
    }

    #[test]
    fn recovers_the_stroke_colour_only_from_repeated_single_ink_evidence() {
        for (paper, edge, core) in [(255, 73, 40), (17, 186, 226)] {
            let (mut doc, _) = demo();
            let line = &mut doc.lines[0];
            let source = &mut doc.source;
            line.bg = [paper; 3];
            line.fg = [edge; 3];
            line.ink = Rect::image(source);
            source.pixels_mut().for_each(|p| p.0 = line.bg);
            line.fill = source.clone();
            line.erase = GrayImage::from_pixel(source.width(), source.height(), Luma([255]));
            line.fit.exact = 0.4;
            for x in line.fit.positions.iter().map(|x| *x as u32 + 3) {
                for y in 10..25 {
                    source[(x, y)].0 = line.fg;
                }
                // Each isolated, spurious extreme must be ignored.
                source[(x + 2, 5)].0 = [255 - paper; 3];
            }
            assert_eq!(stroke_ink(line, source), None);
            for x in line.fit.positions.iter().take(4).map(|x| *x as u32 + 3) {
                source[(x, 18)].0 = [core; 3];
            }
            assert_eq!(ink(line, source), [core; 3]);
            line.fit.exact = 1.;
            assert_eq!(ink(line, source), line.fit.foreground);
            line.fit.exact = 0.3;
            line.tune.color = Some([121, 24, 58]);
            assert_eq!(ink(line, source), [121, 24, 58]);
            // A second ink colour invalidates the one-dimensional model.
            for y in 9..21 {
                source[(14, y)].0 = [212, 77, 32]
            }
            assert_eq!(stroke_ink(line, source), None);
        }
    }

    #[test]
    fn removes_only_isolated_weak_specks_on_a_nonuniform_background() {
        let mut bg = RgbImage::from_fn(12, 8, |x, y| Rgb([202 + x as u8, 213 + y as u8, 247]));
        let original = bg.clone();
        let mut mask = RgbImage::new(12, 8);
        mask[(1, 1)] = Rgb([6; 3]);
        mask[(6, 3)] = Rgb([255; 3]);
        mask[(7, 3)] = Rgb([8; 3]);
        mask[(10, 6)] = Rgb([150; 3]);
        let levels = response(&mask, 14.);
        assert_eq!((levels[0], levels[255]), (0, 255));
        assert!(levels.windows(2).all(|pair| pair[0] <= pair[1]));
        composite(&mut bg, &mask, [20; 3]);
        assert_eq!(bg[(1, 1)], original[(1, 1)]);
        assert_eq!(bg[(6, 3)].0, [20; 3]);
        for p in [(7, 3), (10, 6)] {
            assert_ne!(bg[p], original[p]);
        }
        for (x, y, p) in mask.enumerate_pixels() {
            if p[0] == 0 {
                assert_eq!(bg[(x, y)], original[(x, y)]);
            }
        }
    }
}
