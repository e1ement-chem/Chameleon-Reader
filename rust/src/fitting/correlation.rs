//! Scan a small glyph over all candidate origins. Keep the accumulation order
//! of every dot product fixed so ties still select the first position.
use super::Signal;

pub(super) const PADDING: usize = 7;
type Spot = (f64, i32, i32);

struct Patch<'a> {
    signal: &'a Signal,
    dots: Vec<(usize, f32)>,
    norm: f64,
    nx: usize,
    width: usize,
    height: usize,
    left: usize,
    top: usize,
    last: usize,
}

impl Signal {
    pub(crate) fn correlate(
        &self,
        template: &[f32],
        width: usize,
        region: (usize, usize, usize, usize),
    ) -> Spot {
        let (left, top, right, bottom) = region;
        if width == 0
            || template.is_empty()
            || !template.len().is_multiple_of(width)
            || right > self.stride
            || bottom > self.rows
            || right.saturating_sub(left) < width
        {
            return (0., 0, 0);
        }
        let height = template.len() / width;
        if bottom.saturating_sub(top) < height {
            return (0., 0, 0);
        }
        // Build this list once for all vertical offsets. Most thin glyphs
        // have more blank pixels than ink. Unused tail samples never enter
        // normalization and Signal has seven extra floats after the last row.
        let mut dots = Vec::with_capacity(template.len());
        let mut norm = 0.;
        for (y, row) in template.chunks_exact(width).enumerate() {
            for (x, &v) in row.iter().enumerate() {
                if v != 0. {
                    dots.push((y * self.stride + x, v));
                    norm += f64::from(v).powi(2);
                }
            }
        }
        if dots.is_empty() {
            return (0., 0, 0);
        }
        let patch = Patch {
            signal: self,
            dots,
            norm,
            nx: right - left - width + 1,
            width,
            height,
            left,
            top,
            last: bottom - height,
        };
        #[cfg(target_arch = "x86_64")]
        if std::is_x86_feature_detected!("avx") {
            // SAFETY: OS and CPU support for this feature are checked above.
            return unsafe { patch.scan_avx() };
        }
        patch.scan()
    }
}

impl Patch<'_> {
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx")]
    unsafe fn scan_avx(&self) -> Spot {
        self.scan()
    }

    #[inline(always)]
    fn scan(&self) -> Spot {
        let mut best = (0., self.left as i32, self.top as i32);
        for y in self.top..=self.last {
            let start = self.left + y * self.signal.stride;
            let data = &self.signal.values[start..];
            let mut x = 0;
            while x + 32 <= self.nx {
                self.row::<32>(&data[x..], y, x, &mut best);
                x += 32;
            }
            match self.nx - x {
                0 => (),
                1..=8 => self.row::<8>(&data[x..], y, x, &mut best),
                9..=16 => self.row::<16>(&data[x..], y, x, &mut best),
                17..=24 => self.row::<24>(&data[x..], y, x, &mut best),
                _ => self.row::<32>(&data[x..], y, x, &mut best),
            }
        }
        best
    }

    #[inline(always)]
    fn row<const N: usize>(&self, data: &[f32], y: usize, x: usize, best: &mut Spot) {
        // Fixed-size arrays allow vectorization without pointer arithmetic
        // or reordering additions for individual candidates.
        let mut scores = [0f32; N];
        for &(off, weight) in &self.dots {
            let samples = &data[off..off + N];
            for i in 0..N {
                scores[i] += samples[i] * weight;
            }
        }
        let stride = self.signal.stride + 1;
        let base = y * stride + self.left + x;
        let end = base + self.height * stride;
        let sq = &self.signal.sq;
        for (i, &dot) in scores.iter().take(self.nx - x).enumerate() {
            if dot <= 0. {
                continue;
            }
            let den =
                sq[end + self.width + i] - sq[end + i] - sq[base + self.width + i] + sq[base + i];
            if den > 0. {
                let score = f64::from(dot) / (self.norm * den).sqrt();
                if score > best.0 {
                    *best = (score.min(1.), (self.left + x + i) as i32, y as i32);
                }
            }
        }
    }
}

#[cfg(test)]
impl Signal {
    fn reference(
        &self,
        template: &[f32],
        width: usize,
        region: (usize, usize, usize, usize),
    ) -> (f64, i32, i32) {
        let (left, top, right, bottom) = region;
        if width == 0
            || template.is_empty()
            || right < left + width
            || right > self.stride
            || bottom > self.rows
        {
            return (0., 0, 0);
        }
        let height = template.len() / width;
        if bottom < top + height {
            return (0., 0, 0);
        }
        let norm = template.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>();
        if norm == 0. {
            return (0., 0, 0);
        }
        let nx = right - left - width + 1;
        let mut dots = vec![0f32; nx];
        let mut best = (0., left as i32, top as i32);
        for y in top..=bottom - height {
            dots.fill(0.);
            for (ty, line) in template.chunks_exact(width).enumerate() {
                let at = (y + ty) * self.stride + left;
                for (dx, &weight) in line.iter().enumerate() {
                    if weight == 0. {
                        continue;
                    }
                    let samples = &self.values[at + dx..at + dx + nx];
                    for (d, v) in dots.iter_mut().zip(samples) {
                        *d += v * weight;
                    }
                }
            }
            let base = y * (self.stride + 1) + left;
            let end = base + height * (self.stride + 1);
            for (i, &dot) in dots.iter().enumerate() {
                if dot <= 0. {
                    continue;
                }
                let den = self.sq[end + width + i] - self.sq[end + i] - self.sq[base + width + i]
                    + self.sq[base + i];
                if den <= 0. {
                    continue;
                }
                let score = f64::from(dot) / (norm * den).sqrt();
                if score > best.0 {
                    best = (score.min(1.), (left + i) as i32, y as i32);
                }
            }
        }
        best
    }
}

#[test]
fn full_and_partial_vectors_match_the_scalar_scan() {
    let mut state = 71_u32;
    let mut value = || {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        if state & 3 == 1 {
            0.
        } else {
            (state >> 22) as f32 / 3.1
        }
    };
    // Include very narrow images and the last possible position in both
    // dimensions. The scalar version runs without horizontal padding.
    let mut verified = 0;
    for nx in 1..=83 {
        for (w, h) in [(1, 1), (2, 3), (5, 7), (10, 17), (27, 19)] {
            let left = nx % 3;
            let top = nx % 4;
            let width = nx + w - 1 + left;
            let height = h + top + nx % 6;
            let mut image: Vec<_> = (0..width * height).map(|_| value()).collect();
            let pattern: Vec<_> = (0..w * h).map(|_| value()).collect();
            for edge in [false, true] {
                if edge {
                    for (y, row) in pattern.chunks_exact(w).enumerate() {
                        let start = (height - h + y) * width + width - w;
                        image[start..start + w].copy_from_slice(row);
                    }
                }
                let signal = Signal::new(width, image.clone());
                let region = (left, top, width, height);
                assert_eq!(
                    signal.correlate(&pattern, w, region),
                    signal.reference(&pattern, w, region),
                    "w={w} h={h} nx={nx} edge={edge}"
                );
                verified += 1;
            }
        }
    }
    assert_eq!(verified, 830);
}

#[test]
fn repeated_equal_peaks_still_choose_first_in_reading_order() {
    let s = Signal::new(94, vec![49.; 94 * 6]);
    let pattern = [49.; 6];
    assert_eq!(s.correlate(&pattern, 3, (5, 1, 94, 6)), (1., 5, 1));
    for bad in [(95, 0, 94, 6), (2, 10, 93, 6), (0, 0, 94, 7), (0, 0, 97, 5)] {
        assert_eq!(s.correlate(&pattern, 3, bad), (0., 0, 0));
    }
    assert_eq!(s.correlate(&pattern, 4, (0, 0, 94, 6)), (0., 0, 0));
}
