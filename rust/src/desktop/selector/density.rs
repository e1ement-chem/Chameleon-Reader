//! Sparse content density for borderless layouts. A two-dimensional prefix
//! sum permits whitespace searches along a whole row or column in O(1).
use super::snap::distance;
use crate::model::Rect;

const BIN: i32 = 5;
pub(super) struct Density {
    sums: Vec<u32>,
    stride: usize,
}
impl Density {
    pub fn new(bits: &[u32], width: i32, height: i32) -> Self {
        let cols = (width + BIN - 1) / BIN;
        let rows = (height + BIN - 1) / BIN;
        let stride = (cols + 1) as usize;
        let mut sums = vec![0u32; stride * (rows as usize + 1)];
        // A text/graphic tile needs local variation, not a particular ink
        // colour. Requiring changes in two directions discounts grid rules.
        for j in 0..rows {
            let mut sum = 0;
            for i in 0..cols {
                let x = i * BIN;
                let y = j * BIN;
                let right = (x + BIN).min(width - 1);
                let bottom = (y + BIN).min(height - 1);
                let get = |x, y| bits[(y * width + x) as usize];
                let mut h = false;
                let mut v = false;
                'cell: for row in (y..=bottom).step_by(2) {
                    for col in (x..=right).step_by(2) {
                        let a = get(col, row);
                        h |= distance(a, get((col + 2).min(right), row)) >= 23;
                        v |= distance(a, get(col, (row + 2).min(bottom))) >= 23;
                        if h && v {
                            sum += 1;
                            break 'cell;
                        }
                    }
                }
                let k = (j + 1) as usize * stride + (i + 1) as usize;
                sums[k] = sums[k - stride] + sum;
            }
        }
        Self { sums, stride }
    }

    fn count(&self, r: Rect) -> i32 {
        if r.w <= 0 || r.h <= 0 {
            return 0;
        }
        let (x0, y0) = (r.x / BIN, r.y / BIN);
        let (x1, y1) = ((r.right() + BIN - 1) / BIN, (r.bottom() + BIN - 1) / BIN);
        let s = |x, y| self.sums[y as usize * self.stride + x as usize] as i32;
        s(x1, y1) + s(x0, y0) - s(x0, y1) - s(x1, y0)
    }

    fn grow(&self, r: Rect, clip: Rect, along_x: bool, gap: i32) -> Rect {
        let (low, high, cross, n, lo, hi) = if along_x {
            (r.x, r.right(), r.y, r.h, clip.x, clip.right())
        } else {
            (r.y, r.bottom(), r.x, r.w, clip.y, clip.bottom())
        };
        let make = |start, end| {
            if along_x {
                Rect::new(start, cross, end - start, n)
            } else {
                Rect::new(cross, start, n, end - start)
            }
        };
        let min = (n / (BIN * 32)).clamp(1, 3);
        let mut from = low;
        let mut to = high;
        let mut k = low / BIN * BIN;
        while k > lo && from - k <= gap {
            if self.count(make((k - BIN).max(lo), k)) >= min {
                from = (k - BIN).max(lo)
            }
            k -= BIN;
        }
        k = (high + BIN - 1) / BIN * BIN;
        while k < hi && k - to <= gap {
            if self.count(make(k, (k + BIN).min(hi))) >= min {
                to = (k + BIN).min(hi)
            }
            k += BIN;
        }
        make(from, to)
    }
    pub fn expand(&self, seed: Rect, clip: Rect, dpi: i32) -> Vec<Rect> {
        let px = |v| v * dpi / 96;
        let mut result = vec![];
        let mut area = seed;
        let mut n = self.count(seed);
        for (gap_x, gap_y) in [(12, 11), (23, 20), (46, 32), (72, 50)] {
            for _ in 0..4 {
                let wider = self.grow(area, clip, true, px(gap_x));
                let taller = self.grow(wider, clip, false, px(gap_y));
                if taller == area {
                    break;
                }
                area = taller;
            }
            let after = self.count(area);
            let fill = after as f64 * f64::from(BIN * BIN) / area.area().max(1) as f64;
            if area.w >= px(30)
                && area.h >= px(13)
                && (0.015..0.76).contains(&fill)
                && after >= n + 4
                && after >= 8
            {
                result.push(area.pad(px(5), px(4)).intersect(clip));
                n = after;
            }
        }
        result
    }
}
