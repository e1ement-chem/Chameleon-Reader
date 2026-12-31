//! Integrate the font outline over destination pixels. Only individual glyph
//! coverages use a finer sampling grid. Neither the scene nor the text layer
//! is ever scaled after compositing.
use super::{Policy, WarmRow};
use crate::{
    model::Face,
    raster::{self, Glyph},
};
use image::{Rgb, RgbImage};
use std::{cell::RefCell, collections::HashMap, sync::Arc};
#[cfg(test)]
#[path = "../../../tests/clarity/performance.rs"]
mod performance;

#[derive(Hash, PartialEq, Eq)]
struct Key {
    family: String,
    size: u64,
    weight: i32,
    mode: i32,
    code: u32,
    stretch: u32,
    phase: i32,
}

#[derive(Default)]
struct Cache {
    epoch: u64,
    bytes: usize,
    glyphs: HashMap<Key, Arc<Glyph>>,
}

thread_local! {static COVERAGE:RefCell<Cache>=RefCell::new(Cache::default());}

fn factor(em: f64, stretch: f32) -> i32 {
    let longer = em * f64::from(stretch.max(1.));
    if em <= 20. && longer <= 28. {
        8
    } else if longer <= 56. {
        4
    } else if longer <= 112. {
        2
    } else {
        1
    }
}

impl Key {
    fn new(face: &Face, code: u32, x: f64, stretch: f32) -> (i32, Self) {
        let stretch = if stretch.is_finite() {
            stretch.clamp(0.25, 3.)
        } else {
            1.
        };
        let ticks = factor(face.size, stretch) * 8;
        let pen = raster::nearest(x * f64::from(ticks));
        let mode = match face.mode {
            436..=544 => face.mode + 200,
            636..=744 => face.mode,
            _ => 37,
        };
        let key = Key {
            family: face.family.clone(),
            size: face.size.to_bits(),
            weight: face.weight,
            code,
            mode,
            stretch: stretch.to_bits(),
            phase: pen.rem_euclid(ticks),
        };
        (pen.div_euclid(ticks), key)
    }

    fn sample(&self) -> Arc<Glyph> {
        let em = f64::from_bits(self.size);
        let stretch = f32::from_bits(self.stretch);
        let n = factor(em, stretch);
        let expanded = Face::new(&self.family, em * f64::from(n), self.weight, self.mode);
        let detail = raster::uncached(
            &expanded,
            self.code,
            f64::from(self.phase % 8) / 8.,
            stretch,
        );
        let mut glyph = integrate(&detail, n, self.phase / 8);
        // Keep a character's contrast independent of neighbouring words,
        // clipping, line breaks and the number of characters on a page.
        let levels = super::response(&glyph.mask, em);
        for p in glyph.mask.pixels_mut() {
            let level = levels[p[0] as usize];
            p.0.fill(level);
        }
        Arc::new(glyph)
    }
}

impl Cache {
    fn invalidate(&mut self) {
        let epoch = crate::font_index::generation();
        if self.epoch != epoch {
            *self = Self {
                epoch,
                ..Self::default()
            };
        }
    }

    fn store(&mut self, key: Key, tile: Arc<Glyph>) {
        let bytes = tile.mask.len()
            + key.family.len()
            + std::mem::size_of::<Key>()
            + std::mem::size_of::<Glyph>();
        if self.bytes + bytes > 12 * 1024 * 1024 || self.glyphs.len() >= 8192 {
            self.glyphs.clear();
            self.bytes = 0;
        }
        self.bytes += bytes;
        self.glyphs.insert(key, tile);
    }
}

/// Only integrate each new shape once. Pooled coverage never contains
/// captured pixels and is invalidated when the font collection changes.
pub(super) fn glyph(face: &Face, code: u32, x: f64, stretch: f32) -> (i32, Arc<Glyph>) {
    let (pen, key) = Key::new(face, code, x, stretch);
    let glyph = COVERAGE.with_borrow_mut(|cache| {
        cache.invalidate();
        if let Some(tile) = cache.glyphs.get(&key) {
            return tile.clone();
        }
        let tile = key.sample();
        cache.store(key, tile.clone());
        tile
    });
    (pen, glyph)
}

/// Parallelize only large, cold pages of body text. Layout and final
/// composition remain ordered. A missing worker merely leaves a cache miss.
pub(super) fn warm<'a>(rows: impl Iterator<Item = WarmRow<'a>>) {
    use std::{collections::HashSet, thread};
    const CHUNK: usize = 64;
    let (epoch, keys) = COVERAGE.with_borrow_mut(|cache| {
        cache.invalidate();
        let mut fresh = HashSet::new();
        let mut estimated = 0;
        'rows: for WarmRow {
            row,
            face,
            styles,
            policy,
        } in rows
        {
            #[cfg(test)]
            if policy == Policy::Scaled && performance::SERIAL.get() {
                continue;
            }
            for (i, (ch, &x)) in row.text.chars().zip(&row.positions).enumerate() {
                let scale = row.scales.get(i).copied().unwrap_or(1.);
                if policy != Policy::Whole && (scale - 1.).abs() <= 1e-5 {
                    continue;
                }
                if !crate::fitting::wide(ch) || ch.is_whitespace() {
                    continue;
                }
                let face = if let Some(s) = row.adaptive_run(i) {
                    &s.face
                } else {
                    styles.map_or(face, |f| crate::inline::replacement_face(f, i, ch))
                };
                if face.size > 48. {
                    continue;
                }
                let scale = scale as f32;
                let (_, key) = Key::new(face, ch as u32, x, scale);
                if !cache.glyphs.contains_key(&key) && fresh.insert(key) {
                    let h = face.size.ceil() as usize + 8;
                    let w = (face.size * f64::from(scale.clamp(0.25, 3.))).ceil() as usize + 8;
                    estimated += h * w * 3 + 256;
                }
                if fresh.len() >= 4096 || estimated >= 8 * 1024 * 1024 {
                    break 'rows;
                }
            }
        }
        (cache.epoch, fresh.into_iter().collect::<Vec<_>>())
    });
    if keys.len() <= CHUNK {
        return;
    }
    let workers = thread::available_parallelism()
        .map_or(1, usize::from)
        .min(8)
        .min(keys.len().div_ceil(CHUNK));
    if workers < 2 {
        return;
    }
    let chunk_size = keys.len().div_ceil(workers);
    let chunks = thread::scope(|scope| {
        let mut handles = vec![];
        for chunk in keys.chunks(chunk_size) {
            let job = thread::Builder::new().spawn_scoped(scope, move || {
                chunk.iter().map(Key::sample).collect::<Vec<_>>()
            });
            let Ok(handle) = job else { break };
            handles.push(handle);
        }
        handles
            .into_iter()
            .map(|worker| worker.join().ok())
            .collect::<Vec<_>>()
    });
    if epoch == crate::font_index::generation() {
        COVERAGE.with_borrow_mut(|cache| {
            let mut remaining = keys.into_iter();
            for chunk in chunks {
                let mut batch = remaining.by_ref().take(chunk_size);
                if let Some(tiles) = chunk {
                    for (key, tile) in batch.zip(tiles) {
                        cache.store(key, tile);
                    }
                } else {
                    batch.by_ref().for_each(drop)
                }
            }
        });
    }
}

fn integrate(detail: &Glyph, n: i32, phase: i32) -> Glyph {
    if detail.w() == 0 || detail.h() == 0 {
        return Glyph {
            advance: detail.advance / f64::from(n),
            present: detail.present,
            ..Glyph::default()
        };
    }
    let origin_x = detail.left + phase;
    let origin_y = detail.top;
    let left = origin_x.div_euclid(n);
    let top = origin_y.div_euclid(n);
    let dx = origin_x.rem_euclid(n) as usize;
    let dy = origin_y.rem_euclid(n) as usize;
    let n = n as usize;
    let w = (detail.mask.width() as usize + dx).div_ceil(n);
    let h = (detail.mask.height() as usize + dy).div_ceil(n);
    let mut sums = vec![0u32; w * h];
    for (y, row) in detail.mask.rows().enumerate() {
        let base = (dy + y) / n * w;
        for (x, p) in row.enumerate() {
            // DirectWrite's grayscale texture has identical components.
            // A missing-glyph fallback can still return a colour texture.
            let alpha = (u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]) + 1) / 3;
            sums[base + (x + dx) / n] += alpha;
        }
    }
    let samples = (n * n) as u32;
    let mask = RgbImage::from_fn(w as u32, h as u32, |x, y| {
        let a = (sums[y as usize * w + x as usize] + samples / 2) / samples;
        Rgb([a as u8; 3])
    });
    Glyph {
        mask,
        left,
        top,
        advance: detail.advance / n as f64,
        present: detail.present,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn integrates_partial_pixels_and_preserves_negative_bearings() {
        let detail = Glyph {
            mask: RgbImage::from_pixel(6, 5, Rgb([240; 3])),
            left: -3,
            top: -7,
            advance: 16.,
            present: true,
        };
        let tile = integrate(&detail, 4, 2);
        assert_eq!((tile.left, tile.top, tile.w(), tile.h()), (-1, -2, 3, 2));
        assert_eq!(tile.advance, 4.);
        assert_eq!(
            tile.mask.pixels().map(|p| p[0]).collect::<Vec<_>>(),
            [45, 180, 45, 30, 120, 30]
        );
    }

    #[test]
    fn width_matrix_moves_the_contour_but_keeps_the_pen_fixed() {
        let f = Face::new("Arial", 20., 400, 37);
        let centroid = |tile: &Glyph| {
            let mut moment = 0.;
            let mut mass = 0.;
            for (x, _, p) in tile.mask.enumerate_pixels() {
                mass += p[0] as f64;
                moment += (x as f64 + tile.left as f64 + 0.5 - 0.375) * p[0] as f64;
            }
            assert!(mass > 0.);
            moment / mass
        };
        let native = raster::at_width(&f, 'H' as u32, 0.375, 1.);
        let (_, integrated) = glyph(&f, 'H' as u32, 0.375, 1.);
        for sx in [0.5, 0.75, 1.25, 2.5] {
            let raw = raster::at_width(&f, 'H' as u32, 0.375, sx);
            let (pen, tile) = glyph(&f, 'H' as u32, 0.375, sx);
            // Compare movement in destination pixels. Native samples may
            // quantize to half a pixel, the integrated tile to much less.
            assert!((centroid(&raw) - centroid(&native) * f64::from(sx)).abs() < 0.5);
            assert!((centroid(&tile) - centroid(&integrated) * f64::from(sx)).abs() < 0.125);
            assert_eq!(pen, 0);
            assert_eq!(native.advance, raw.advance);
            assert_eq!(integrated.advance, tile.advance);
        }
    }

    #[test]
    fn prewarming_and_streaming_use_identical_shapes_and_phases() {
        let face = Face::new("Microsoft YaHei", 15.9375, 400, 12);
        let row = super::super::Row {
            text: (0..96).filter_map(|i| char::from_u32(0x4e00 + i)).collect(),
            positions: (0..96).map(|i| 0.25 + 15.9375 * i as f64).collect(),
            scales: (0..96)
                .map(|i| if i % 3 == 1 { 0.86 } else { 1. })
                .collect(),
            ..Default::default()
        };
        let tiles = || {
            row.text
                .chars()
                .enumerate()
                .map(|(i, c)| glyph(&face, c as u32, row.positions[i], row.scales[i] as f32))
                .collect::<Vec<_>>()
        };
        let serial = tiles();
        COVERAGE.with_borrow_mut(|cache| *cache = Cache::default());
        warm(std::iter::once(WarmRow {
            row: &row,
            face: &face,
            styles: None,
            policy: Policy::Whole,
        }));
        for ((x, a), (y, b)) in serial.iter().zip(tiles()) {
            assert_eq!((*x, a.left, a.top), (y, b.left, b.top));
            assert_eq!(a.mask, b.mask);
        }
    }

    #[test]
    fn scaled_prewarm_skips_plain_slots_and_respects_the_local_font() {
        let face = Face::new("Microsoft YaHei", 16., 400, 12);
        let mut fit = crate::model::Fit {
            face: face.clone(),
            ..Default::default()
        };
        let alternative = Face::new("DengXian", 16., 400, 113);
        fit.runs.push(crate::model::StyleRun {
            start: 0,
            end: 192,
            face: alternative.clone(),
            dy: 0,
            lut: [[0; 3]; 256],
            subpixel: true,
        });
        let row = super::super::Row {
            text: (0..192)
                .filter_map(|i| char::from_u32(0x4e00 + i))
                .collect(),
            positions: (0..192).map(|i| 16. * i as f64).collect(),
            scales: (0..192)
                .map(|i| if i % 2 == 1 { 1.25 } else { 1. })
                .collect(),
            ..Default::default()
        };
        COVERAGE.with_borrow_mut(|cache| *cache = Cache::default());
        warm(std::iter::once(WarmRow {
            row: &row,
            face: &face,
            styles: Some(&fit),
            policy: Policy::Scaled,
        }));
        COVERAGE.with_borrow(|cache| {
            for k in cache.glyphs.keys() {
                assert_eq!(k.stretch, 1.25_f32.to_bits());
                assert_eq!(k.code % 2, 1);
                assert_eq!(k.family, alternative.family);
            }
        });
    }
}
