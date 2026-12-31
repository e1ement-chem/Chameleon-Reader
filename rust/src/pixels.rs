//! Per-channel transfer curves, calibrated LCD compositing and ink-only scores.
use crate::{
    model::{Color, Face, Lut, Rect, StyleRun},
    raster::{self, Glyph},
};
use image::{GrayImage, RgbImage};

const CURVES: &[u8; 2048] = include_bytes!("../assets/coverage.bin");
const ROUNDING: &[u8; 24576] = include_bytes!("../assets/rounding.bin");

pub fn crop(src: &RgbImage, r: Rect) -> RgbImage {
    image::imageops::crop_imm(src, r.x as _, r.y as _, r.w as _, r.h as _).to_image()
}
pub fn linear_lut(bg: Color, fg: Color) -> Lut {
    std::array::from_fn(|i| {
        std::array::from_fn(|c| {
            ((bg[c] as usize * (255 - i) + fg[c] as usize * i + 127) / 255) as u8
        })
    })
}
fn mix_byte(x: f64) -> u8 {
    x.round_ties_even().clamp(0., 255.) as u8
}
fn level(idx: usize, c: usize, u: usize) -> usize {
    (CURVES[idx * 256 + u] as usize) >> usize::from(c != 1)
}

/// Infer the solid ink from partial coverage. With very small text, even the
/// darkest pixel in a channel can be several LCD quantization steps from it.
/// Keep the empirical table unless the source supplies a unique, strong match.
pub(crate) fn infer_ink(
    mask: &RgbImage,
    reference: &RgbImage,
    overlaps: &[Overlap],
    lut: &mut Lut,
) {
    let mut ignore = vec![false; mask.as_raw().len()];
    for o in overlaps {
        ignore[o.channel_index()] = true;
    }
    for (c, paper) in lut[0].into_iter().enumerate() {
        let base = paper as i32;
        let mut counts = [0u32; 256];
        let mut samples = [0u8; 256];
        let mut mixed = [false; 256];
        for (i, (&u, &actual)) in mask
            .as_raw()
            .iter()
            .zip(reference.as_raw())
            .enumerate()
            .skip(c)
            .step_by(3)
        {
            if u == 0 || ignore[i] {
                continue;
            }
            let k = u as usize;
            if counts[k] > 0 && samples[k] != actual {
                mixed[k] = true
            }
            counts[k] += 1;
            samples[k] = actual;
        }
        let observations: Vec<_> = (1..256).filter(|&i| counts[i] > 0 && !mixed[i]).collect();
        if observations.len() < 12 || mixed.iter().filter(|&&v| v).count() > observations.len() / 10
        {
            continue;
        }
        let scale = if c == 1 { 63 } else { 31 };
        let offset = if c == 1 { 32 } else { 0 };
        let mut best = None;
        let mut max_misses = observations.len() / 25;
        for ink in 0..=255i32 {
            if counts[255] > 0 && samples[255] as i32 != ink {
                continue;
            }
            if (base - ink).abs() < 35 {
                continue;
            }
            let color = |u: usize| {
                let q = level(ink as usize / 32, c, u);
                let a = ((q * 255 + scale / 2) / scale) as i32;
                let corr = ROUNDING[ink as usize * 96 + offset + q] as i8 as i32;
                (((ink * a + 127) / 255) + corr + ((base * (255 - a) + 127) / 255)).clamp(0, 255)
                    as u8
            };
            let mut misses = 0;
            for &u in observations.iter().rev() {
                misses += usize::from(color(u) != samples[u]);
                if misses > max_misses {
                    break;
                }
            }
            if misses <= max_misses {
                if misses == max_misses && best.is_some() {
                    best = None;
                    break;
                }
                best = Some(std::array::from_fn::<_, 256, _>(color));
                max_misses = misses;
            }
        }
        if let Some(curve) = best {
            for u in 1..256 {
                if counts[u] == 0 {
                    lut[u][c] = curve[u]
                }
            }
        }
    }
}
fn max_bin(values: &[u32]) -> (usize, u32) {
    let mut best = (0, 0);
    for (i, &n) in values.iter().enumerate() {
        if n > best.1 {
            best = (i, n)
        }
    }
    best
}
fn interpolate(table: &mut Lut, c: usize, points: &[(usize, u8)]) {
    if points.is_empty() {
        return;
    }
    let mut next = 0;
    for (u, entry) in table.iter_mut().enumerate() {
        while next + 1 < points.len() && points[next + 1].0 <= u {
            next += 1
        }
        let (x0, a) = points[next];
        entry[c] = if let Some(&(x1, b)) = points.get(next + 1) {
            mix_byte(a as f64 + (b as f64 - a as f64) * (u - x0) as f64 / (x1 - x0) as f64)
        } else {
            a
        };
    }
}

// Use the empirical prior only for unobserved coverage levels where the
// measured colour transfer agrees with the device's quantization.
fn complete_levels(
    hist: &[u32],
    modes: &[usize; 256],
    counts: &[u32; 256],
    c: usize,
    lut: &mut Lut,
) {
    let base = lut[0][c] as f64;
    let end = lut[255][c] as f64;
    let span = end - base;
    let observed: Vec<_> = (0..256).filter(|&u| counts[u] > 0).collect();
    if span.abs() < 42. || observed.len() < 20 {
        return;
    }
    let scale = if c == 1 { 63 } else { 31 };
    let measured =
        |u: usize| ((modes[u] as f64 - base) * scale as f64 / span).round_ties_even() as i32;
    let (miss, idx) = (0..8)
        .map(|id| {
            (
                observed
                    .iter()
                    .filter(|&&u| level(id, c, u) as i32 != measured(u))
                    .count(),
                id,
            )
        })
        .min()
        .unwrap();
    if miss as f64 > observed.len() as f64 * 0.085 {
        return;
    }
    let mut bins = vec![[0u32; 256]; scale + 1];
    for &u in &observed {
        let bin = &mut bins[level(idx, c, u)];
        for (v, &freq) in bin.iter_mut().zip(&hist[u * 256..][..256]) {
            *v += freq;
        }
    }
    let values: Vec<_> = bins.iter().map(|b| max_bin(b)).collect();
    let mut approx: Vec<_> = (0..=scale)
        .map(|i| {
            let a = (i as f64 * 255. / scale as f64).round_ties_even();
            mix_byte(base + span * a / 255.)
        })
        .collect();
    if (base == 0. || base == 255.) && idx == end as usize / 32 {
        let shift = end as usize * 96 + if c == 1 { 32 } else { 0 };
        let mut corrected = approx.clone();
        let mut n = 0;
        let mut good = 0;
        for (i, value) in corrected.iter_mut().enumerate() {
            *value = value.saturating_add_signed(ROUNDING[shift + i] as i8);
            if values[i].1 > 0 {
                n += 1;
                good += usize::from(*value as usize == values[i].0)
            }
        }
        if good * 10 > n * 9 {
            approx = corrected;
        }
    }
    for (v, &(mode, n)) in approx.iter_mut().zip(&values) {
        if n > 0 {
            *v = mode as u8
        }
    }
    for u in 0..256 {
        let q = level(idx, c, u);
        if counts[u] == 0 || (counts[u] <= 2 && measured(u) == q as i32 && values[q].1 > 6) {
            lut[u][c] = approx[q]
        }
    }
}

// The raw mask is coverage, not an arbitrary lookup key. A slight pen
// offset can pair a nearly empty sample with a fully inked pixel and
// vice versa. Reusing that table on new text punches holes in strokes.
// Preserve calibrated device levels, including their one-byte rounding.
fn stabilize(lut: &mut Lut, c: usize, paper: u8, ink: u8) {
    let span = i32::from(ink) - i32::from(paper);
    let direction = span.signum();
    let contrast = span.abs();
    let level = |sample: u8| (i32::from(sample) - i32::from(paper)) * direction;
    let mut backtrack = 0;
    let mut top = 0;
    let mut reverse = 0;
    let mut prev = 0;
    for sample in &lut[1..] {
        let v = level(sample[c]);
        backtrack += (prev - v - 2).max(0);
        reverse = reverse.max(top - v);
        top = top.max(v);
        prev = v;
    }
    if reverse <= 6 && backtrack <= (contrast / 6).max(8) && prev * 2 >= contrast {
        return;
    }

    // When the aggregate reversals alone span a complete stroke there
    // is no stable photometric signal left. Keep the native coverage.
    if backtrack >= contrast || prev * 2 < contrast || reverse * 2 > contrast {
        for (i, sample) in lut.iter_mut().enumerate() {
            sample[c] = ((i32::from(paper) * 255 + span * i as i32 + 127) / 255) as u8;
        }
        return;
    }

    // Isolated contamination: use a small median around each offending
    // coverage and retain the rest of the measured device response.
    let old = *lut;
    let mut prev = 0;
    let end = level(old[255][c]);
    for (i, sample) in lut.iter_mut().enumerate().take(255).skip(1) {
        let d = i.min(255 - i).min(2);
        let mut values = [0u8; 5];
        let slice = &mut values[..2 * d + 1];
        for (dest, src) in slice.iter_mut().zip(&old[i - d..]) {
            *dest = src[c];
        }
        slice.sort_unstable();
        prev = level(slice[d]).clamp(prev, end);
        sample[c] = (i32::from(paper) + prev * direction) as u8;
    }
}

pub fn learn_lut(mask: &RgbImage, reference: &RgbImage, bg: Color, fg: Color) -> Lut {
    let mut lut = linear_lut(bg, fg);
    let mut hist = vec![0u32; 65536];
    for c in 0..3 {
        if fg[c].abs_diff(bg[c]) < 5 {
            continue;
        }
        hist.fill(0);
        for (m, r) in mask
            .as_raw()
            .chunks_exact(3)
            .zip(reference.as_raw().chunks_exact(3))
        {
            if m[c] != 0 {
                hist[m[c] as usize * 256 + r[c] as usize] += 1
            }
        }
        hist[bg[c] as usize] = 100000;
        let mut modes = [0usize; 256];
        let mut freq = [0u32; 256];
        let mut counts = [0u32; 256];
        let mut valid = vec![];
        for (u, bin) in hist.chunks_exact(256).enumerate() {
            counts[u] = bin.iter().sum();
            if counts[u] == 0 {
                continue;
            }
            (modes[u], freq[u]) = max_bin(bin);
            if freq[u] * 5 >= counts[u] {
                valid.push(u)
            }
        }
        if valid.len() < 2 {
            continue;
        }
        // For linear alpha blending each measured pair (coverage, colour)
        // constrains the integer ink colour to an interval. Fill unseen
        // levels directly only when every sample agrees on exactly one ink.
        // Interpolating already-rounded neighbours can shift them by one.
        if valid.len() >= 16 {
            let paper = i32::from(bg[c]);
            let (mut lo, mut hi) = (0i32, 255i32);
            for u in (1..256).rev().filter(|&u| counts[u] != 0) {
                if freq[u] != counts[u] {
                    lo = 256;
                    break;
                }
                let delta = 255 * modes[u] as i32 - paper * (255 - u as i32);
                let alpha = u as i32;
                lo = lo.max((delta - 127 + alpha - 1).div_euclid(alpha));
                hi = hi.min((delta + 127).div_euclid(alpha));
                if lo > hi {
                    break;
                }
            }
            if lo == hi {
                for (u, entry) in lut.iter_mut().enumerate() {
                    entry[c] = ((paper * (255 - u as i32) + lo * u as i32 + 127) / 255) as u8;
                }
                continue;
            }
        }
        let sign = (fg[c] as i32 - bg[c] as i32).signum();
        let mut points = vec![];
        for (j, &u) in valid.iter().enumerate() {
            if j > 0 && j + 1 < valid.len() && valid.len() >= 4 {
                let l = valid[j - 1];
                let r = valid[j + 1];
                let left = modes[u] as i32 - modes[l] as i32;
                let right = modes[r] as i32 - modes[u] as i32;
                if (left - right).abs() > 16
                    && ((left * sign < -3 && freq[u] < freq[l])
                        || (right * sign < -3 && freq[u] < freq[r]))
                {
                    continue;
                }
            }
            points.push((u, modes[u] as u8));
        }
        if points.last().unwrap().0 < 248 {
            points.push((255, fg[c]))
        }
        interpolate(&mut lut, c, &points);
        complete_levels(&hist, &modes, &counts, c, &mut lut);
        stabilize(&mut lut, c, bg[c], fg[c]);
    }
    lut[0] = bg;
    lut
}

pub fn learn_blend(mask: &RgbImage, src: &RgbImage, bg: &RgbImage, fg: Color) -> Lut {
    let mut lut = linear_lut([0; 3], [255; 3]);
    let mut hist = vec![0u32; 65536];
    for c in 0..3 {
        hist.fill(0);
        for ((m, s), b) in mask.pixels().zip(src.pixels()).zip(bg.pixels()) {
            let span = b[c] as f64 - fg[c] as f64;
            if span.abs() > 25. {
                let opacity = mix_byte(255. * (b[c] as f64 - s[c] as f64) / span);
                hist[m[c] as usize * 256 + opacity as usize] += 1;
            }
        }
        hist[0] += 1000000;
        hist[65535] += 1;
        let points: Vec<_> = hist
            .chunks_exact(256)
            .enumerate()
            .filter_map(|(i, bin)| {
                let (mode, n) = max_bin(bin);
                (n > 0).then_some((i, mode as u8))
            })
            .collect();
        interpolate(&mut lut, c, &points);
        stabilize(&mut lut, c, 0, 255);
    }
    lut
}

#[derive(Debug, Clone, Copy)]
pub struct Overlap {
    index: usize,
    a: u8,
    b: u8,
}
impl Overlap {
    pub fn channel_index(&self) -> usize {
        self.index
    }
}
fn blit(mask: &mut RgbImage, tile: &Glyph, x: i32, y: i32, mut overs: Option<&mut Vec<Overlap>>) {
    let dst = Rect::new(x + tile.left, y + tile.top, tile.w(), tile.h());
    let r = dst.intersect(Rect::image(mask));
    if r.area() == 0 {
        return;
    }
    let stride = mask.width() as usize * 3;
    let buf: &mut [u8] = mask.as_mut();
    for row in r.y..r.bottom() {
        let i = row as usize * stride + r.x as usize * 3;
        let j = ((row - dst.y) * tile.w() + r.x - dst.x) as usize * 3;
        for (off, &u) in tile.mask.as_raw()[j..j + r.w as usize * 3]
            .iter()
            .enumerate()
        {
            if u == 0 {
                continue;
            }
            let index = i + off;
            let old = buf[index];
            if old != 0 {
                if let Some(store) = &mut overs {
                    store.push(Overlap {
                        index,
                        a: old,
                        b: u,
                    });
                }
                let product = (old as u16 * u as u16 + 127) / 255;
                buf[index] = (old as u16 + u as u16 - product) as u8;
            } else {
                buf[index] = u;
            }
        }
    }
}
pub fn place(mask: &mut RgbImage, tile: &Glyph, x: i32, y: i32) {
    blit(mask, tile, x, y, None)
}
pub fn row_mask(
    area: Rect,
    f: &Face,
    text: &[char],
    positions: &[f64],
    baseline: i32,
    subpixel: bool,
) -> RgbImage {
    draw_mask(area, f, text, positions, baseline, subpixel, false, false).0
}
pub fn row_overlaps(
    area: Rect,
    f: &Face,
    text: &[char],
    positions: &[f64],
    baseline: i32,
    subpixel: bool,
) -> (RgbImage, Vec<Overlap>) {
    draw_mask(area, f, text, positions, baseline, subpixel, true, false)
}
#[allow(clippy::too_many_arguments)]
pub fn draw_mask(
    area: Rect,
    f: &Face,
    text: &[char],
    positions: &[f64],
    baseline: i32,
    subpixel: bool,
    record: bool,
    shaped: bool,
) -> (RgbImage, Vec<Overlap>) {
    draw_scaled(
        area,
        f,
        text,
        positions,
        baseline,
        subpixel,
        record,
        shaped,
        &[],
    )
}

/// A horizontal adjustment acts on the outline with the pen as the fixed
/// point. Resampling a finished LCD tile would stretch the RGB subpixels
/// along with the glyph and introduce ringing outside narrow stems.
#[allow(clippy::too_many_arguments)]
pub fn draw_scaled(
    area: Rect,
    f: &Face,
    text: &[char],
    positions: &[f64],
    baseline: i32,
    subpixel: bool,
    record: bool,
    shaped: bool,
    scales: &[f64],
) -> (RgbImage, Vec<Overlap>) {
    let mut mask = RgbImage::new(area.w.max(0) as _, area.h.max(0) as _);
    let mut overlaps = vec![];
    let clusters = if shaped {
        raster::ligatures(f, text)
    } else {
        vec![]
    };
    for (i, (&ch, &x)) in text.iter().zip(positions).enumerate() {
        let code = clusters.get(i).copied().flatten().unwrap_or(ch as u32);
        if ch.is_whitespace() || code == 0 {
            continue;
        }
        let scale = scales.get(i).copied().unwrap_or(1.).clamp(0.25, 3.);
        let changed = (scale - 1.).abs() > 1e-5;
        let (ix, phase) = raster::phase_at(x, subpixel || changed);
        let g = if changed {
            // Pixel-grid hints and embedded bitmap strikes belong to the
            // original width. Keep its colour model and draw the actual
            // transformed outline with symmetric antialiasing.
            let replacement;
            let mode = match f.mode {
                10..=13 | 20 | 23 | 44 => 45,
                1..=5 | 21 | 22 | 36 => 37,
                112 | 113 => 145,
                mode => mode,
            };
            let font = if mode != f.mode {
                replacement = Face { mode, ..f.clone() };
                &replacement
            } else {
                f
            };
            raster::at_width(font, code, phase, scale as f32)
        } else {
            raster::cached(f, code, phase)
        };
        blit(
            &mut mask,
            &g,
            ix - area.x,
            baseline - area.y,
            record.then_some(&mut overlaps),
        );
    }
    (mask, overlaps)
}

fn layer(lut: &Lut, c: usize, u: u8, bottom: u8, top: u8) -> u8 {
    if u == 0 {
        return bottom;
    }
    let base = lut[0][c] as f64;
    let ink = lut[255][c] as f64;
    let top = top as f64;
    let bottom = bottom as f64;
    let q = level(ink as usize / 32, c, u as usize);
    let alpha = (q as f64 * 255. / if c == 1 { 63. } else { 31. }).round_ties_even();
    let remain = (255. - alpha) / 255.;
    if (top - (base * remain + ink * (1. - remain))).abs() <= 1.1 {
        mix_byte(top + (bottom * remain).round_ties_even() - (base * remain).round_ties_even())
    } else if base != ink {
        mix_byte(top + (bottom - base) * (top - ink) / (base - ink))
    } else {
        top as u8
    }
}

pub fn colorize(mask: &RgbImage, lut: &Lut) -> RgbImage {
    let mut out = mask.clone();
    for v in out.pixels_mut() {
        for c in 0..3 {
            v[c] = lut[v[c] as usize][c]
        }
    }
    out
}

pub fn paint(
    dest: &mut RgbImage,
    mask: &RgbImage,
    lut: &Lut,
    blend: Option<&Lut>,
    overlaps: &[Overlap],
) {
    debug_assert_eq!(dest.dimensions(), mask.dimensions());
    for (m, p) in mask.pixels().zip(dest.pixels_mut()) {
        if m.0 == [0; 3] {
            continue;
        }
        for c in 0..3 {
            let u = m[c];
            if u == 0 {
                continue;
            }
            if let Some(alphas) = blend {
                let a = alphas[u as usize][c] as u32;
                p[c] = ((p[c] as u32 * (255 - a) + a * lut[255][c] as u32 + 127) / 255) as u8;
            } else {
                let top = lut[u as usize][c];
                p[c] = if p[c] == lut[0][c] {
                    top
                } else {
                    layer(lut, c, u, p[c], top)
                };
            }
        }
    }
    if blend.is_none() {
        let data = dest.as_mut();
        for &Overlap { index, a, b } in overlaps {
            let c = index % 3;
            if mask.as_raw()[index] != 0 {
                data[index] = layer(lut, c, b, lut[a as usize][c], lut[b as usize][c]);
            }
        }
    }
}

pub fn suppress(mask: &mut RgbImage, grid: &GrayImage) {
    for (p, g) in mask.pixels_mut().zip(grid.pixels()) {
        if g[0] != 0 {
            p.0 = [0; 3];
        }
    }
}
#[allow(clippy::too_many_arguments)]
pub fn paint_runs(
    dest: &mut RgbImage,
    area: Rect,
    text: &[char],
    positions: &[f64],
    baseline: i32,
    runs: &[StyleRun],
    forbidden: Option<&GrayImage>,
    adjust_phase: bool,
) {
    paint_runs_shaped(
        dest,
        area,
        text,
        positions,
        baseline,
        runs,
        forbidden,
        adjust_phase,
        false,
    )
}
#[allow(clippy::too_many_arguments)]
pub fn paint_runs_shaped(
    dest: &mut RgbImage,
    area: Rect,
    text: &[char],
    positions: &[f64],
    baseline: i32,
    runs: &[StyleRun],
    forbidden: Option<&GrayImage>,
    adjust_phase: bool,
    shaped: bool,
) {
    paint_runs_scaled(
        dest,
        area,
        text,
        positions,
        baseline,
        runs,
        forbidden,
        adjust_phase,
        shaped,
        &[],
    )
}
#[allow(clippy::too_many_arguments)]
pub fn paint_runs_scaled(
    dest: &mut RgbImage,
    area: Rect,
    text: &[char],
    positions: &[f64],
    baseline: i32,
    runs: &[StyleRun],
    forbidden: Option<&GrayImage>,
    adjust_phase: bool,
    shaped: bool,
    scales: &[f64],
) {
    for (i, span) in runs.iter().enumerate() {
        let n = if i + 1 == runs.len() {
            text.len()
        } else {
            span.end.min(text.len())
        };
        if n <= span.start {
            continue;
        }
        let (mut raw, overs) = draw_scaled(
            area,
            &span.face,
            &text[span.start..n],
            &positions[span.start..n],
            baseline + span.dy,
            span.subpixel || (adjust_phase && span.face.subpixel()),
            span.face.subpixel(),
            shaped,
            scales.get(span.start..n).unwrap_or_default(),
        );
        if let Some(grid) = forbidden {
            suppress(&mut raw, grid)
        }
        paint(dest, &raw, &span.lut, None, &overs)
    }
}

fn stats(
    a: &RgbImage,
    b: &RgbImage,
    mut background: impl FnMut(usize) -> Color,
) -> (f64, f64, f64, usize) {
    assert_eq!(a.dimensions(), b.dimensions());
    let (mut count, mut bad, mut sum) = (0usize, 0usize, 0u64);
    for (i, (x, y)) in a.pixels().zip(b.pixels()).enumerate() {
        if x == y && x.0 == background(i) {
            continue;
        }
        count += 1;
        if x != y {
            bad += 1;
            for c in 0..3 {
                sum += x[c].abs_diff(y[c]) as u64;
            }
        }
    }
    let mae = sum as f64 / (3 * count.max(1)) as f64;
    (
        1. - bad as f64 / count.max(1) as f64,
        1. - mae / 255.,
        mae,
        count,
    )
}
pub fn pixel_scores(a: &RgbImage, b: &RgbImage, bg: Color) -> (f64, f64, f64, usize) {
    stats(a, b, |_| bg)
}
pub fn pixel_scores_image(a: &RgbImage, b: &RgbImage, bg: &RgbImage) -> (f64, f64, f64, usize) {
    assert_eq!(a.dimensions(), bg.dimensions());
    stats(a, b, |i| bg.as_raw()[i * 3..i * 3 + 3].try_into().unwrap())
}

#[cfg(test)]
mod transfer_tests {
    use super::*;
    use image::Rgb;

    #[test]
    fn repeated_ink_cannot_invert_at_noisy_coverage_levels() {
        // Alternate source pixels jump to the other side of a stroke.
        // Independently choosing a mode for each level can make the entire
        // foreground vanish, including completely black binary samples.
        let mask = RgbImage::from_fn(256, 1, |x, _| Rgb([x as u8; 3]));
        for (paper, ink) in [
            ([255; 3], [0; 3]),
            ([255, 251, 251], [115; 3]),
            ([24; 3], [210, 224, 243]),
        ] {
            let background = RgbImage::from_pixel(256, 1, Rgb(paper));
            let actual =
                RgbImage::from_fn(256, 1, |x, _| Rgb(if x % 2 == 0 { ink } else { paper }));
            let learned = learn_lut(&mask, &actual, paper, ink);
            assert_eq!(learned, linear_lut(paper, ink));
            let alpha = learn_blend(&mask, &actual, &background, ink);
            assert_eq!(alpha, linear_lut([0; 3], [255; 3]));
        }
    }

    #[test]
    fn stable_nonlinear_and_one_level_quantization_curves_stay_byte_exact() {
        let bg = [255, 251, 251];
        let ink = [115; 3];
        let mask = RgbImage::from_fn(256, 1, |x, _| Rgb([x as u8; 3]));
        let mut measured = linear_lut(bg, ink);
        for (i, color) in measured.iter_mut().enumerate().take(255).skip(1) {
            color[1] = 251 - ((i * i * 136 + 32512) / 65025) as u8;
            color[2] += u8::from(i % 3 == 0);
        }
        let source = colorize(&mask, &measured);
        assert_eq!(learn_lut(&mask, &source, bg, ink), measured);
    }
}
