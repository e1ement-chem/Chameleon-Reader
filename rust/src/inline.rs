//! Recover native font, weight and colour runs from an OCR line.
use crate::fitting::{Signal, median, wide};
use crate::model::{Color, Face, Fit, Line, Rect, StyleRun};
use crate::pixels::{
    crop, learn_lut, paint, paint_runs, pixel_scores, pixel_scores_image, row_mask, row_overlaps,
};
use crate::raster::{families, glyph, nearest};
use image::{Rgb, RgbImage};
use std::collections::{HashMap, HashSet};

/// Coloured ink on a gray layer has chroma too. Opposite red and blue
/// slopes across a glyph edge identify subpixel sampling more reliably.
pub(crate) fn lcd_edges(image: &RgbImage) -> bool {
    image
        .rows()
        .flat_map(|row| row.clone().zip(row.skip(1)))
        .filter(|(a, b)| (a[0] as i32 - b[0] as i32) * (a[2] as i32 - b[2] as i32) < -15)
        .take(4)
        .count()
        >= 4
}

mod mixed;
mod objects;
mod refine;
pub(crate) mod rules;

pub(crate) fn finalize(src: &RgbImage, lines: &mut Vec<Line>, grid: &mut image::GrayImage) {
    objects::attach_and_join(src, lines, grid);
    for line in lines {
        rules::detect(src, line, grid);
        refine::finish(src, line);
    }
}

/// A corrected OCR string can have a different number of Unicode scalars.
/// Its fitted positions replace the old anchors, without editing user text.
pub(crate) fn remap_objects(src: &RgbImage, line: &mut Line) {
    if line.icons.is_empty() && line.underlines.is_empty() {
        return;
    }
    for icon in &mut line.icons {
        icon.at = line
            .fit
            .positions
            .partition_point(|&x| x < icon.rect.center().0 as f64);
    }
    if !line.underlines.is_empty() {
        line.underlines = rules::intervals(src, line);
    }
    if objects::flat(line) {
        objects::score(src, line)
    }
}

pub use layout::run_positions;
pub(crate) use layout::script_positions;
mod layout;

/// The input string may use a different script than the original slot.
pub fn replacement_face(fit: &Fit, index: usize, ch: char) -> &Face {
    if let Some(run) = &fit.uniform_replacement {
        return &run.face;
    }
    let Some(run) = fit
        .runs
        .iter()
        .find(|run| run.start <= index && index < run.end)
        .or_else(|| fit.runs.last())
    else {
        return &fit.face;
    };
    if wide(ch) && !has_han(&run.face) {
        return &fit.face;
    }
    &run.face
}

fn has_han(face: &Face) -> bool {
    thread_local! {static KNOWN:std::cell::RefCell<(u64,HashMap<String,bool>)>=Default::default();}
    KNOWN.with(|store| {
        let mut cache = store.borrow_mut();
        let generation = crate::font_index::generation();
        if cache.0 != generation {
            cache.0 = generation;
            cache.1.clear();
        }
        *cache.1.entry(face.family.clone()).or_insert_with(|| {
            crate::raster::glyphs(face, &['字'], 0.)
                .first()
                .is_some_and(|g| g.present)
        })
    })
}

/// Keep the local emphasis while using the observed Chinese fallback for
/// characters which did not occur in the original Latin face.
pub fn replacement_runs(fit: &Fit, text: &[char]) -> Vec<StyleRun> {
    if let Some(run) = &fit.uniform_replacement {
        return vec![StyleRun {
            end: text.len(),
            ..run.clone()
        }];
    }
    let mut spans = Vec::<StyleRun>::new();
    for (i, &ch) in text.iter().enumerate() {
        let Some(src) = fit
            .runs
            .iter()
            .find(|run| run.start <= i && i < run.end)
            .or_else(|| fit.runs.last())
        else {
            break;
        };
        let face = replacement_face(fit, i, ch);
        let chosen = if face == &src.face {
            src
        } else {
            fit.runs
                .iter()
                .find(|r| r.face == *face && r.lut[255] == src.lut[255])
                .or_else(|| fit.runs.iter().find(|r| r.face == *face))
                .unwrap_or(src)
        };
        if let Some(last) = spans.last_mut()
            && last.face == chosen.face
            && last.dy == chosen.dy
            && last.lut == chosen.lut
        {
            last.end = i + 1;
        } else {
            spans.push(StyleRun {
                start: i,
                end: i + 1,
                ..chosen.clone()
            })
        }
    }
    spans
}

fn foreground(patch: &RgbImage, bg: Color) -> Color {
    let distance = |p: &Rgb<u8>| {
        (0..3)
            .map(|c| (i32::from(p[c]) - i32::from(bg[c])).pow(2))
            .sum::<i32>()
    };
    let mut dist: Vec<_> = patch.pixels().map(distance).collect();
    if dist.is_empty() {
        return bg;
    }
    let index = ((dist.len() - 1) * 95).div_ceil(100);
    let threshold = *dist.select_nth_unstable(index).1;
    let mut count = HashMap::<Color, usize>::new();
    for p in patch.pixels() {
        if distance(p) >= threshold {
            *count.entry(p.0).or_default() += 1;
        }
    }
    count
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
        .map_or(bg, |a| a.0)
}

fn percentile(sorted: &[f64], q: f64) -> f64 {
    let index = (sorted.len() - 1) as f64 * q;
    let (a, b) = (
        sorted[index.floor() as usize],
        sorted[index.ceil() as usize],
    );
    a + (b - a) * index.fract()
}

struct Grid<'a> {
    line: &'a Line,
    area: Rect,
    reference: &'a RgbImage,
    step: f64,
    chars: Vec<char>,
    positions: Vec<f64>,
}

impl Grid<'_> {
    /// On a composited layer brightness varies with coverage even on the
    /// darkest pixel of a thin glyph. Hue relative to the paper remains
    /// stable. Split at colour changes before considering residual errors.
    fn colour_runs(&self) -> Option<Vec<usize>> {
        if !matches!(self.line.fit.face.mode, 112 | 113 | 145) {
            return None;
        }
        let mut cuts = vec![0];
        let mut previous = None::<[f64; 3]>;
        for i in 0..self.chars.len() {
            let bounds = self.bounds(i, i + 1);
            if bounds.area() < 3 {
                continue;
            }
            let ink = foreground(&self.patch(bounds), self.line.bg);
            let d = [0, 1, 2].map(|c| ink[c] as f64 - self.line.bg[c] as f64);
            let span = d.iter().map(|x| x.abs()).fold(0.0_f64, f64::max);
            if span < 35. {
                continue;
            }
            let hue = d.map(|x| x / span);
            if let Some(prev) = previous
                && (0..3).any(|c| (hue[c] - prev[c]).abs() > 0.12)
            {
                cuts.push(i)
            }
            previous = Some(hue)
        }
        if cuts.len() < 2 || cuts.len() > self.chars.len().div_ceil(2) {
            return None;
        }
        cuts.push(self.chars.len());
        Some(cuts)
    }
    fn bounds(&self, start: usize, end: usize) -> Rect {
        let x = nearest(self.positions[start]) + 1;
        let right = nearest(
            self.positions
                .get(end)
                .copied()
                .unwrap_or_else(|| self.positions[end - 1] + self.step),
        ) - 1;
        Rect::new(x, self.area.y, (right - x).max(0), self.area.h).intersect(self.area)
    }

    fn patch(&self, bounds: Rect) -> RgbImage {
        crop(self.reference, bounds.shifted(-self.area.x, -self.area.y))
    }

    fn fit_span(&self, start: usize, end: usize) -> Option<(StyleRun, Vec<f64>)> {
        let fit = &self.line.fit;
        let bg = self.line.bg;
        let area = self.bounds(start, end);
        if area.w < 3 {
            return None;
        }
        let target = self.patch(area);
        let chars = &self.chars[start..end];
        let pens = &self.positions[start..end];
        let color = foreground(&target, bg);
        let colored = target
            .pixels()
            .filter(|p| {
                let d = [0, 1, 2].map(|c| i16::from(p[c]) - i16::from(bg[c]));
                d.iter().max().unwrap() - d.iter().min().unwrap() > 10
            })
            .count();
        // Composited grayscale labels can still have vivid ink. Reuse the
        // line's sampling method when looking for a highlighted CJK span.
        let modes: &[i32] = if matches!(fit.face.mode, 112 | 113 | 145) {
            &[112, 113, 145, 4, 5, 37]
        } else if colored as f64 > area.area() as f64 * 0.025 {
            &[12, 13, 45, 20]
        } else {
            &[4, 5, 37, 21, 112, 113, 145]
        };
        let base = &fit.face;
        let mut candidates = vec![base.clone()];
        for weight in [400, 700, 300] {
            for &mode in modes {
                candidates.push(Face {
                    weight,
                    mode,
                    ..base.clone()
                });
            }
        }
        for name in [
            "Microsoft YaHei",
            "SimSun",
            "DengXian",
            "KaiTi",
            "SimHei",
            "FangSong",
            "MiSans",
            "Microsoft JhengHei",
            "STSong",
            "STKaiti",
            "YouYuan",
        ] {
            if base.family == name || !families().iter().any(|(face, _)| face == name) {
                continue;
            }
            for weight in [400, 700] {
                for &mode in modes {
                    candidates.push(Face::new(name, base.size, weight, mode));
                }
            }
        }
        if matches!(fit.face.mode, 112 | 113 | 145) && (9.0..=36.0).contains(&base.size) {
            // Synthetic browser bold is a stroked vector outline. Try it
            // separately when a grayscale portion has no native heavy cut.
            let mut names = HashSet::new();
            let synthetic: Vec<_> = candidates
                .iter()
                .filter(|f| f.weight == 700 && names.insert(f.family.clone()))
                .map(|f| {
                    Face::new(
                        &f.family,
                        base.size,
                        700,
                        600 + (4. * base.size).round() as i32,
                    )
                })
                .collect();
            candidates.extend(synthetic);
        }
        let signal: Vec<f32> = target
            .pixels()
            .map(|p| (0..3).map(|c| f32::from(p[c].abs_diff(bg[c]))).sum())
            .collect();
        let ctx = area.pad(3, 4);
        let mut seen = HashSet::new();
        let mut best = None;
        let mut best_error = 5.;
        let mut queue = std::collections::VecDeque::from(candidates);
        while let Some(face) = queue.pop_front() {
            let subpixel = face.subpixel() && fit.subpixel;
            let raw = row_mask(ctx, &face, chars, pens, fit.baseline, subpixel);
            let probe = Signal::new(
                ctx.w as usize,
                raw.pixels()
                    .map(|p| p.0.iter().map(|&v| v as f32).sum())
                    .collect(),
            );
            let (corr, xx, yy) = probe.correlate(
                &signal,
                area.w as usize,
                (0, 0, ctx.w as usize, ctx.h as usize),
            );
            if corr < 0.7 {
                continue;
            }
            let dx = 3 - xx;
            let dy = 4 - yy;
            let trial: Vec<f64> = pens.iter().map(|x| *x + f64::from(dx)).collect();
            let (raw, overs) = if face.subpixel() {
                row_overlaps(area, &face, chars, &trial, fit.baseline + dy, subpixel)
            } else {
                (
                    row_mask(area, &face, chars, &trial, fit.baseline + dy, subpixel),
                    vec![],
                )
            };
            if !seen.insert(raw.as_raw().clone()) {
                continue;
            }
            // Shared antialiasing pixels contain the result of sequential
            // compositing and must not be used to learn a single glyph level.
            let mut lut = if overs.is_empty() {
                learn_lut(&raw, &target, bg, color)
            } else {
                let mut sample = raw.clone();
                for over in &overs {
                    sample.as_mut()[over.channel_index()] = 0;
                }
                learn_lut(&sample, &target, bg, color)
            };
            let mut image = RgbImage::from_pixel(area.w as u32, area.h as u32, Rgb(bg));
            paint(&mut image, &raw, &lut, None, &overs);
            let (exact, _, mae, n) = pixel_scores(&image, &target, bg);
            if n != 0 && mae < best_error {
                if exact < 0.9999 && face.mode == 600 + (4. * face.size).round() as i32 {
                    // The visible size includes the display scale. The
                    // browser strokes the path at its logical CSS size.
                    let mut sizes: Vec<i32> = (9..=36)
                        .filter(|&pt| {
                            (0.75..=2.5).contains(&(face.size / pt as f64))
                                && 600 + pt * 4 != face.mode
                        })
                        .collect();
                    sizes.sort_by(|a, b| {
                        ((face.size - *b as f64).abs()).total_cmp(&(face.size - *a as f64).abs())
                    });
                    for pt in sizes {
                        queue.push_front(Face {
                            mode: 600 + pt * 4,
                            ..face.clone()
                        });
                    }
                }
                if exact >= 0.98 && matches!(face.mode, 112 | 113 | 145 | 636..=744) {
                    mixed::composite::complete(&raw, &target, &mut lut);
                }
                best = Some((
                    StyleRun {
                        start,
                        end,
                        face,
                        dy,
                        lut,
                        subpixel,
                    },
                    trial,
                ));
                best_error = mae;
                if exact == 1. {
                    break;
                }
            }
        }
        best
    }

    /// Use changes of colour or residual distribution to split the grid.
    fn boundaries(&self, image: &RgbImage) -> Option<Vec<usize>> {
        if let Some(cuts) = self.colour_runs() {
            return Some(cuts);
        }
        let n = self.chars.len();
        let mut flags = Vec::with_capacity(n);
        let mut colors = Vec::with_capacity(n);
        let mut residuals = Vec::with_capacity(n);
        for i in 0..n {
            let bounds = self.bounds(i, i + 1);
            if bounds.area() < 3 {
                return None;
            }
            let reference = self.patch(bounds);
            let drawn = crop(image, bounds.shifted(-self.area.x, -self.area.y));
            let mut sum = 0u64;
            let mut large = 0usize;
            let mut ink = 0usize;
            for (a, b) in reference.pixels().zip(drawn.pixels()) {
                let err = (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap();
                ink += usize::from(a.0 != self.line.bg || b.0 != self.line.bg);
                large += usize::from(err > 8);
                sum += u64::from(err);
            }
            residuals.push(sum as f64 / ink.max(1) as f64);
            colors.push(foreground(&reference, self.line.bg));
            let area = f64::from(bounds.area());
            flags.push(large as f64 >= (area * 0.04).max(3.) && sum as f64 > area * 1.8);
        }
        let count = flags.iter().filter(|&&v| v).count();
        if count == 0 || count * 4 > n * 3 {
            let mut sorted = residuals.clone();
            sorted.sort_unstable_by(f64::total_cmp);
            let (mut low, mut high) = (percentile(&sorted, 0.15), percentile(&sorted, 0.85));
            if high - low > 6. {
                for _ in 0..8 {
                    let mut sums = [0., 0.];
                    let mut counts = [0, 0];
                    for (flag, &error) in flags.iter_mut().zip(&residuals) {
                        *flag = error > (low + high) / 2.;
                        sums[*flag as usize] += error;
                        counts[*flag as usize] += 1;
                    }
                    if counts.contains(&0) {
                        return None;
                    }
                    low = sums[0] / f64::from(counts[0]);
                    high = sums[1] / f64::from(counts[1]);
                }
            }
        }
        let mut cuts = vec![0];
        for i in 1..n {
            if flags[i] != flags[i - 1]
                || (0..3).any(|c| colors[i][c].abs_diff(colors[i - 1][c]) > 24)
            {
                cuts.push(i);
            }
        }
        if cuts.len() < 2 || (cuts.len() - 1) as f64 > (n as f64 * 0.65).max(6.) {
            return None;
        }
        cuts.push(n);
        Some(cuts)
    }
}

pub fn find_styles(
    line: &mut Line,
    area: Rect,
    reference: &RgbImage,
    background: &RgbImage,
    image: &RgbImage,
) {
    find_styles_with_options(line, area, reference, background, image, false);
}
pub fn find_styles_with_options(
    line: &mut Line,
    area: Rect,
    reference: &RgbImage,
    background: &RgbImage,
    image: &RgbImage,
    manual: bool,
) {
    line.fit.uniform_replacement = None;
    let has_han = line.text().chars().any(crate::fitting::han);
    let has_words = line
        .text()
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .count()
        >= 4;
    if line.fit.blend.is_none() && (has_han || has_words) && line.text().chars().any(|c| !wide(c)) {
        if line.fit.exact < 0.9999 {
            mixed::recover(line, area, reference, background, manual)
        }
        if !manual && line.fit.exact < 1. {
            mixed::verify_numeric_marks(line, area, reference, background);
        }
        if !manual && line.fit.exact >= 0.99 {
            mixed::recover_spaces(line);
        }
        mixed::body::refine(line, area, reference, background);
        return;
    }
    fit_grid(line, area, reference, background, image);
    if line.fit.exact < 0.9999 && line.fit.blend.is_none() && line.text().chars().all(wide) {
        let before = line.fit.exact;
        mixed::recover(line, area, reference, background, manual);
        // Independent matching can recover a better em or origin than
        // the first row-wide fit. Re-evaluate the colour boundaries on it.
        if line.fit.exact > before
            && line.fit.exact < 0.985
            && matches!(line.fit.face.mode, 112 | 113 | 145)
        {
            fit_grid(line, area, reference, background, image);
        }
    }
    mixed::body::refine(line, area, reference, background);
}
fn fit_grid(
    line: &mut Line,
    area: Rect,
    reference: &RgbImage,
    background: &RgbImage,
    image: &RgbImage,
) {
    let fit = &line.fit;
    let chars: Vec<_> = line.text().chars().collect();
    let n = chars.len();
    if !(3..=200).contains(&n)
        || fit.exact > 0.985
        || fit.blend.is_some()
        || fit.positions.len() != n
        || !chars.iter().copied().all(wide)
    {
        return;
    }
    let step = glyph(&fit.face, chars[0], 0.).advance + fit.tracking;
    if !(6.0..=128.).contains(&step) {
        return;
    }
    let offsets: Vec<f64> = fit
        .positions
        .iter()
        .enumerate()
        .map(|(i, x)| x - step * i as f64)
        .collect();
    let origin = (median(offsets.clone()) * 8.).round_ties_even() / 8.;
    let measured = !fit.runs.is_empty() && matches!(fit.face.mode, 112 | 113 | 145);
    if !measured && median(offsets.iter().map(|x| (x - origin).abs()).collect()) > 0.9 {
        return;
    }
    let positions = if measured {
        fit.positions.clone()
    } else {
        (0..n).map(|i| origin + i as f64 * step).collect()
    };
    let mut grid = Grid {
        line,
        area,
        reference,
        step,
        chars,
        positions,
    };
    let boundaries = if measured {
        grid.colour_runs().or_else(|| {
            // Monochrome emphasis is also observable if it introduces
            // a different pitch between two matching blocks of body text.
            let left = fit.runs.first()?;
            let right = fit.runs.last()?;
            (left.face == right.face
                && left.dy == right.dy
                && left.end >= 2
                && right.start + 2 <= n
                && left.end + 2 <= right.start
                && (offsets[n - 1] - offsets[0]).abs() >= 1.)
                .then(|| vec![0, left.end, right.start, n])
        })
    } else {
        grid.boundaries(image)
    };
    let Some(boundaries) = boundaries else {
        return;
    };
    if measured {
        // Synthetic bold on a bitmap strike can advance one more device
        // pixel. A regular grid on either side fixes both endpoints.
        for cut in boundaries.windows(2) {
            let (a, b) = (cut[0], cut[1]);
            if a < 2 || b + 1 >= n || b - a < 2 {
                continue;
            }
            let xs = &mut grid.positions;
            if (xs[a - 1] - xs[a - 2] - step).abs() > 0.25
                || (xs[b + 1] - xs[b] - step).abs() > 0.25
            {
                continue;
            }
            let start = xs[a - 1] + step;
            let stride = (xs[b] - start) / (b - a) as f64;
            if (stride - step).abs() > 1.25 || (stride - stride.round()).abs() > 0.05 {
                continue;
            }
            if xs[a..b]
                .iter()
                .enumerate()
                .all(|(i, x)| (x - start - i as f64 * stride).abs() <= 1.5)
            {
                for (i, x) in xs[a..b].iter_mut().enumerate() {
                    *x = start + i as f64 * stride
                }
            }
        }
    }
    let mut positions = grid.positions.clone();
    let mut runs = Vec::new();
    for pair in boundaries.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        if let Some((span, origins)) = grid.fit_span(start, end) {
            positions[start..end].copy_from_slice(&origins);
            runs.push(span);
        } else {
            runs.push(StyleRun {
                start,
                end,
                face: fit.face.clone(),
                dy: 0,
                lut: fit.lut,
                subpixel: fit.subpixel,
            });
        }
    }
    let mut composed = background.clone();
    paint_runs(
        &mut composed,
        area,
        &grid.chars,
        &positions,
        fit.baseline,
        &runs,
        None,
        false,
    );
    let (exact, similarity, error, _) = pixel_scores_image(&composed, reference, background);
    if exact > fit.exact + 0.005 && error < fit.error * 0.6 {
        let fit = &mut line.fit;
        fit.runs = runs;
        fit.x = positions[0];
        fit.positions = positions;
        fit.advance = fit.positions[n - 1] - fit.positions[0] + step - fit.tracking;
        fit.exact = exact;
        fit.error = error;
        fit.similarity = similarity;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Reading;
    use image::{GrayImage, Luma};

    #[test]
    fn uniform_fallback_retains_the_measured_proof_and_uses_a_regular_new_grid() {
        let body = Face::new("Microsoft YaHei", 17., 400, 113);
        let original = StyleRun {
            start: 0,
            end: 2,
            face: Face::new("SimSun", 16., 700, 112),
            dy: 1,
            lut: crate::pixels::linear_lut([255; 3], [34, 120, 224]),
            subpixel: true,
        };
        let fallback = StyleRun {
            face: body.clone(),
            dy: 0,
            lut: crate::pixels::linear_lut([255; 3], [28; 3]),
            ..original.clone()
        };
        let fit = Fit {
            x: 3.75,
            positions: vec![3.75, 20.625],
            runs: vec![original.clone()],
            uniform_replacement: Some(fallback),
            ..Default::default()
        };
        let src = ['标', '题'];
        let incoming = ['天', '地', '人'];
        let result = replacement_runs(&fit, &incoming);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].end, incoming.len());
        assert_eq!(result[0].face, body);
        assert_eq!(result[0].lut[255], [28; 3]);
        assert_eq!(
            run_positions(&fit, &src, &incoming).unwrap(),
            vec![0., 17., 34.]
        );
        assert_eq!(fit.runs[0].face, original.face);
        assert_eq!(fit.positions, vec![3.75, 20.625]);
    }

    #[test]
    fn transparent_outline_reduces_the_same_lcd_coverage_before_compositing() {
        if !families().iter().any(|(name, _)| name == "SimHei") {
            return;
        }
        let rgb = Face::new("SimHei", 17., 700, 464);
        let gray = Face::new("SimHei", 17., 700, 664);
        let Some(lcd) = crate::outline::glyph(&rgb, '林' as u32, 0.25) else {
            return;
        };
        let mono = crate::outline::glyph(&gray, '林' as u32, 0.25).unwrap();
        for (x, y, p) in lcd.mask.enumerate_pixels() {
            let expected = (p.0.iter().copied().map(u16::from).sum::<u16>() / 3) as u8;
            let xx = x as i32 + lcd.left - mono.left;
            let yy = y as i32 + lcd.top - mono.top;
            let actual = mono
                .mask
                .get_pixel_checked(xx as u32, yy as u32)
                .map_or([0; 3], |v| v.0);
            assert_eq!(actual, [expected; 3])
        }
    }

    #[test]
    fn colour_boundary_is_recovered_from_a_single_line() {
        if !families().iter().any(|(name, _)| name == "Microsoft YaHei") {
            return;
        }
        let image = image::load_from_memory(include_bytes!(
            "../../tests/fixtures/inline/styled1_source.png"
        ))
        .unwrap()
        .to_rgb8();
        let bg = [255; 3];
        let source = crop(&image, Rect::new(0, 0, image.width() as i32, 45));
        let area = Rect::image(&source);
        let mut bounds = None;
        for (x, y, p) in source.enumerate_pixels() {
            if p.0 != bg {
                let point = Rect::new(x as i32, y as i32, 1, 1);
                bounds = Some(bounds.map_or(point, |r: Rect| r.union(point)));
            }
        }
        let ink = bounds.unwrap();
        let mut line = Line {
            ink,
            zone: area,
            bg,
            fg: [34; 3],
            erase: GrayImage::from_pixel(ink.w as u32, ink.h as u32, Luma([255])),
            reading: Reading {
                text: "请在共享文档里查看最新的项目进度并留下反馈意见".into(),
                ..Reading::default()
            },
            ..Line::default()
        };
        line.fit = crate::fitting::fit_line(&line, &source, &[], false);
        let f = &line.fit;
        let chars: Vec<char> = line.text().chars().collect();
        let blank = RgbImage::from_pixel(source.width(), source.height(), Rgb(bg));
        let mut drawn = blank.clone();
        let (mask, overs) =
            row_overlaps(area, &f.face, &chars, &f.positions, f.baseline, f.subpixel);
        paint(&mut drawn, &mask, &f.lut, None, &overs);
        find_styles(&mut line, area, &source, &blank, &drawn);
        assert!(line.fit.exact >= 0.99);
        assert!(
            line.fit
                .runs
                .iter()
                .any(|r| r.start == 2 && r.end == 6 && r.lut[255] == [18, 104, 206])
        );
    }
}
