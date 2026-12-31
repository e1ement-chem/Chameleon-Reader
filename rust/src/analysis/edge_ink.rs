//! A tightly cropped OCR box can lose the last stem or part of a
//! punctuation mark. Only restore the footprint of a measured glyph when
//! the real pixels at the boundary independently confirm it.
use super::*;
use image::{Luma, Rgb};

pub(super) fn recover(src: &RgbImage, grid: &GrayImage, lines: &mut [Line]) {
    let bounds = Rect::image(src);
    let occupied: Vec<_> = lines.iter().map(|l| l.ink).collect();
    for (i, line) in lines.iter_mut().enumerate() {
        let b = line.ink;
        let f = &line.fit;
        if line.manual
            || !line.tune.enabled
            || b.h < 5
            || b.w < 4
            || f.similarity < 0.9
            || f.blend.is_some()
            || f.positions.is_empty()
            || line.erase.dimensions() != (b.w as u32, b.h as u32)
            || line.fill.dimensions() != line.erase.dimensions()
            || line.fill.pixels().any(|c| c.0 != line.bg)
        {
            continue;
        }
        let area = b.pad(2, 2).intersect(line.zone).intersect(bounds);
        if area == b || area.intersect(b) != b {
            continue;
        }
        let mut candidates = Vec::new();
        for y in area.y..area.bottom() {
            let mut x = area.x;
            while x < area.right() {
                if b.contains(x, y) {
                    x = b.right();
                    continue;
                }
                let point = (x as u32, y as u32);
                if src[point].0 != line.bg && grid[point][0] == 0 {
                    let dx = x.clamp(b.x, b.right() - 1) - b.x;
                    let dy = y.clamp(b.y, b.bottom() - 1) - b.y;
                    if line.erase[(dx as u32, dy as u32)][0] != 0
                        && !line.icons.iter().any(|m| m.rect.contains(x, y))
                        && !occupied
                            .iter()
                            .enumerate()
                            .any(|(j, r)| i != j && r.contains(x, y))
                    {
                        candidates.push((x, y));
                    }
                }
                x += 1
            }
        }
        if candidates.is_empty() {
            continue;
        }
        let chars: Vec<_> = line.text().chars().collect();
        if chars.len() != f.positions.len() {
            continue;
        }
        let mut proof = RgbImage::from_pixel(area.w as u32, area.h as u32, Rgb(line.bg));
        if f.runs.is_empty() {
            let (mask, over) = draw_mask(
                area,
                &f.face,
                &chars,
                &f.positions,
                f.baseline,
                f.subpixel,
                f.face.subpixel(),
                f.shaped,
            );
            paint(&mut proof, &mask, &f.lut, None, &over)
        } else {
            paint_runs_shaped(
                &mut proof,
                area,
                &chars,
                &f.positions,
                f.baseline,
                &f.runs,
                None,
                false,
                f.shaped,
            )
        }
        let mut expanded = b;
        candidates.retain(|&(x, y)| {
            let at = ((x - area.x) as u32, (y - area.y) as u32);
            let value = src[(x as u32, y as u32)].0;
            let expected = proof[at].0;
            let delta = |a: Color, b: Color| (0..3).map(|k| a[k].abs_diff(b[k])).max().unwrap_or(0);
            let difference = delta(expected, value);
            if expected != line.bg && difference <= 6 && difference < delta(value, line.bg) {
                expanded = expanded.union(Rect::new(x, y, 1, 1));
                true
            } else {
                false
            }
        });
        if candidates.is_empty() {
            continue;
        }
        let mut erase = GrayImage::new(expanded.w as _, expanded.h as _);
        image::imageops::replace(
            &mut erase,
            &line.erase,
            (b.x - expanded.x) as _,
            (b.y - expanded.y) as _,
        );
        for (x, y) in candidates {
            erase[((x - expanded.x) as _, (y - expanded.y) as _)] = Luma([255]);
        }
        line.ink = expanded;
        line.fill = RgbImage::from_pixel(expanded.w as _, expanded.h as _, Rgb(line.bg));
        line.erase = erase;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // Generate the original coverage, then simulate the detector stopping
    // one column early. A neighbouring decoration is deliberately off-palette.
    #[test]
    fn evidence_is_required_before_expanding_a_tight_crop() {
        let paper = [255; 3];
        let face = Face::new("Microsoft YaHei", 20., 400, 12);
        let b = Rect::new(0, 0, 60, 36);
        let mut src = RgbImage::from_pixel(60, 36, Rgb(paper));
        let lut = linear_lut(paper, [31, 35, 41]);
        let chars = ['日', '一'];
        let positions = vec![4., 24.];
        let (mask, overs) = draw_mask(b, &face, &chars, &positions, 25, true, true, false);
        paint(&mut src, &mask, &lut, None, &overs);
        let mut right = src
            .enumerate_pixels()
            .filter(|(_, _, v)| v.0 != paper)
            .map(|(x, _, _)| x)
            .max()
            .unwrap();
        let last = right;
        let y = (0..36).find(|&y| src[(last, y)].0 != paper).unwrap();
        right -= 1;
        let ink = Rect::new(0, 0, right as i32 + 1, 36);
        let mut line = Line {
            ink,
            zone: b,
            bg: paper,
            fg: [31, 35, 41],
            erase: GrayImage::from_fn(right + 1, 36, |x, y| {
                Luma([if src[(x, y)].0 != paper { 255 } else { 0 }])
            }),
            fill: RgbImage::from_pixel(right + 1, 36, Rgb(paper)),
            fit: Fit {
                face,
                baseline: 25,
                positions,
                lut,
                subpixel: true,
                similarity: 1.,
                ..Default::default()
            },
            ..Default::default()
        };
        line.reading.text = chars.into_iter().collect();
        let mut grid = GrayImage::new(60, 36);
        for j in 0..36 {
            grid[(last, j)] = Luma([255])
        }
        recover(&src, &grid, std::slice::from_mut(&mut line));
        assert_eq!(line.ink, ink);
        grid.fill(0);
        let mut dot = src.clone();
        for j in 0..36 {
            dot[(last, j)] = Rgb([255, 48, 5]);
        }
        recover(&dot, &grid, std::slice::from_mut(&mut line));
        assert_eq!(line.ink, ink);
        recover(&src, &grid, std::slice::from_mut(&mut line));
        assert!(line.ink.contains(last as _, y as _));
        assert_ne!(line.erase[(last, y)][0], 0);
        assert_eq!(line.fill[(last, y)].0, paper);
    }
}
