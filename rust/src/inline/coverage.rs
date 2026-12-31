//! When two cuts of a typeface have different stroke widths, fit a
//! monotone density curve. The only possible output colours come from
//! the validated ink and paper model. The curve is shared by all text.
use crate::model::Lut;
use image::RgbImage;
use std::collections::HashMap;

struct Block {
    start: usize,
    counts: [u32; 256],
    weight: u32,
    median: usize,
}

impl Block {
    fn revise(&mut self) {
        let mut seen = 0;
        for (level, &n) in self.counts.iter().enumerate() {
            seen += n;
            if seen * 2 >= self.weight {
                self.median = level;
                return;
            }
        }
    }
}

pub(super) fn adapt(mask: &RgbImage, reference: &RgbImage, physical: &Lut) -> Lut {
    let levels: HashMap<_, _> = physical
        .iter()
        .enumerate()
        .map(|(i, &color)| (color, i))
        .collect();
    let mut bins: Vec<_> = (0..256)
        .map(|i| {
            let mut counts = [0u32; 256];
            // Preserve physical calibration where there is little evidence.
            counts[i] = 2;
            Block {
                start: i,
                counts,
                weight: 2,
                median: i,
            }
        })
        .collect();
    for (raw, target) in mask.pixels().zip(reference.pixels()) {
        let i = raw[0] as usize;
        if matches!(i, 0 | 255) {
            continue;
        }
        let Some(&level) = levels.get(&target.0) else {
            continue;
        };
        bins[i].counts[level] += 1;
        bins[i].weight += 1;
    }
    // Pool adjacent violations of monotonicity. The pooled median minimizes
    // the weighted absolute error without chasing displaced stroke edges.
    let mut blocks = Vec::<Block>::new();
    for mut next in bins {
        next.revise();
        while blocks.last().is_some_and(|prev| prev.median > next.median) {
            let mut prev = blocks.pop().unwrap();
            for (out, n) in prev.counts.iter_mut().zip(next.counts) {
                *out += n
            }
            prev.weight += next.weight;
            prev.revise();
            next = prev;
        }
        blocks.push(next);
    }
    let mut lut = *physical;
    let mut end = 256;
    for block in blocks.iter().rev() {
        lut[block.start..end].fill(physical[block.median]);
        end = block.start;
    }
    lut
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;
    #[test]
    fn shared_curve_rejects_colour_outliers_and_preserves_monotonicity() {
        let palette = crate::pixels::linear_lut([255; 3], [0; 3]);
        let mask = RgbImage::from_fn(256, 10, |x, _| Rgb([x as u8; 3]));
        let reference = RgbImage::from_fn(256, 10, |x, y| {
            if y == 0 {
                return Rgb([91, 12, 200]);
            }
            let denser = if x == 120 { 190 } else { x + 12 };
            Rgb(palette[denser.min(255) as usize])
        });
        let lut = adapt(&mask, &reference, &palette);
        assert_eq!(lut[0], [255; 3]);
        assert_eq!(lut[255], [0; 3]);
        assert_eq!(lut[64], palette[76]);
        assert!(lut.windows(2).all(|pair| pair[0][0] >= pair[1][0]));
        assert!(lut.iter().all(|rgb| rgb[0] == rgb[1] && rgb[1] == rgb[2]));
    }
}
