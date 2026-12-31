//! Complete unobserved levels on grayscale layers. In a browser, the
//! coverage and the premultiplied foreground are rounded *separately* before
//! compositing. Ordinary linear interpolation can be a level off on many
//! pixels even when the glyph positions are exact.
use crate::model::{Color, Lut};
use image::RgbImage;
const ALPHAS: &[u8; 2048] = include_bytes!("alpha.bin");

// Empirical integer conversion in the Windows software compositor. Its
// threshold repeats every 16 output levels, with a carry at large values.
// The independent calibration chart covers every paint byte at once.
// Units here are hundredths of a product of two bytes.
fn quantize(product: i32) -> i32 {
    let whole = product / 25500;
    let carry = whole >= 127 && (whole & 15) == 15;
    let bias = if carry { 111 } else { 112 + (whole & 15) };
    (product + 100 * bias + 25) / 25500
}

#[derive(Clone, Copy)]
struct Model {
    table: usize,
    opacity: i32,
    paint: Color,
}
impl Model {
    fn channel(self, level: usize, c: usize, paper: Color) -> u8 {
        let a = i32::from(ALPHAS[self.table * 256 + level]);
        let premul = quantize(100 * a * i32::from(self.paint[c]));
        let foreground = quantize(self.opacity * 255 * premul);
        let transparent = 255 - quantize(self.opacity * 255 * a);
        (foreground + quantize(100 * transparent * i32::from(paper[c]))).clamp(0, 255) as u8
    }
}

/// Find a physical foreground and gamma table by counting all colours
/// present in the source. This check does not use the proposed font or
/// positions. Multiple unrelated ink colours fail the palette test.
pub(super) fn opaque(image: &RgbImage, paper: Color) -> Option<Lut> {
    use std::collections::{HashMap, HashSet};
    let mut counts = HashMap::<Color, usize>::new();
    let mut n = 0;
    for p in image.pixels() {
        if p.0 == paper {
            continue;
        }
        *counts.entry(p.0).or_default() += 1;
        n += 1;
        if counts.len() > 512 {
            return None;
        }
    }
    if n < 100 || counts.len() < 12 {
        return None;
    }
    let distance = |p: &Color| (0..3).map(|c| p[c].abs_diff(paper[c]) as u32).sum::<u32>();
    let ink = *counts
        .iter()
        .filter(|(_, v)| **v >= 3)
        .map(|(p, _)| p)
        .max_by_key(|&p| (distance(p), *p))?;
    if distance(&ink) < 120 {
        return None;
    }
    let mut best = None;
    let mut unmatched = n;
    for table in 0..8 {
        let model = Model {
            table,
            opacity: 100,
            paint: ink,
        };
        let lut: Lut = std::array::from_fn(|u| std::array::from_fn(|c| model.channel(u, c, paper)));
        let palette: HashSet<_> = lut.iter().copied().collect();
        let miss = counts
            .iter()
            .filter(|(p, _)| !palette.contains(*p))
            .map(|(_, n)| n)
            .sum::<usize>();
        if miss < unmatched {
            unmatched = miss;
            best = Some(lut);
        }
    }
    if unmatched * 500 > n {
        return None;
    }
    best
}

pub(in crate::inline) fn complete(mask: &RgbImage, reference: &RgbImage, lut: &mut Lut) {
    let mut conflict = [false; 256];
    let mut values = [None; 256];
    for (p, r) in mask.pixels().zip(reference.pixels()) {
        let u = p[0] as usize;
        if u == 0 {
            continue;
        }
        if let Some(v) = values[u] {
            if v != r.0 {
                conflict[u] = true
            }
        } else {
            values[u] = Some(r.0)
        }
    }
    let levels: Vec<_> = (1..256)
        .rev()
        .filter(|&u| !conflict[u])
        .filter_map(|u| Some((u, values[u]?)))
        .collect();
    if levels.len() < 9 || levels[0].0 < 230 {
        return;
    }
    let paper = lut[0];
    let mut models = vec![];
    // At a boundary an isolated coverage value can also contain a
    // neighbouring glyph. Accept a tiny number of such exceptions only
    // when many independent levels agree on the same physical curve.
    let mut best_misses = levels.len() / 40;
    for table in 0..8 {
        let (u, fg) = levels[0];
        let a = ALPHAS[table * 256 + u] as f64;
        for opacity in (10..=100).rev() {
            let mut model = Model {
                table,
                opacity,
                paint: [0; 3],
            };
            let mut valid = true;
            let mut misses = 0;
            for c in 0..3 {
                let delta = fg[c] as f64 - paper[c] as f64;
                let ink =
                    (paper[c] as f64 + delta * 25500. / (a * f64::from(opacity))).round() as i32;
                let mut best = None;
                let mut least = best_misses - misses + 1;
                for shift in [0, -1, 1, -2, 2, -3, 3] {
                    let Ok(byte) = u8::try_from(ink + shift) else {
                        continue;
                    };
                    model.paint[c] = byte;
                    let bad = levels
                        .iter()
                        .filter(|&&(u, r)| model.channel(u, c, paper) != r[c])
                        .take(least)
                        .count();
                    if bad < least {
                        least = bad;
                        best = Some(byte);
                        if least == 0 {
                            break;
                        }
                    }
                }
                let Some(byte) = best else {
                    valid = false;
                    break;
                };
                model.paint[c] = byte;
                misses += least;
            }
            if valid {
                if misses < best_misses {
                    best_misses = misses;
                    models.clear();
                }
                models.push(model)
            }
        }
    }
    if models.is_empty() {
        return;
    }
    for (u, entry) in lut.iter_mut().enumerate().skip(1) {
        if values[u].is_some() {
            continue;
        }
        for (c, value) in entry.iter_mut().enumerate() {
            let x = models[0].channel(u, c, paper);
            if models.iter().all(|m| m.channel(u, c, paper) == x) {
                *value = x
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    #[test]
    fn one_physical_gray_palette_does_not_swallow_a_coloured_link() {
        let paper = [255; 3];
        let m = Model {
            table: 1,
            opacity: 100,
            paint: [36, 42, 45],
        };
        let mut chart = RgbImage::from_fn(256, 5, |x, _| {
            Rgb(std::array::from_fn(|c| m.channel(x as usize, c, paper)))
        });
        let recovered = opaque(&chart, paper).unwrap();
        for (x, &value) in recovered.iter().enumerate() {
            assert_eq!(value, chart[(x as u32, 1)].0);
        }
        for x in 100..150 {
            chart.put_pixel(x, 3, Rgb([24, 91, 180]));
        }
        assert!(opaque(&chart, paper).is_none());
    }
}
