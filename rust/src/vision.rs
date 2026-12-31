//! Text-line refinement and background recovery in native screen pixels.
//!
//! The detector provides only a central band. Borders, rows of ink and the
//! colour of the surrounding paper determine the exact erase footprint.
use crate::model::{Color, Line, Rect};
use crate::ocr::Ocr;
use anyhow::Result;
use image::{GrayImage, Rgb, RgbImage};
use std::ops::Range;

#[path = "lists.rs"]
mod lists;

fn distance(a: Color, b: Color) -> u8 {
    (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap_or(0)
}

fn squared(a: Color, b: Color) -> i32 {
    (0..3)
        .map(|i| (i32::from(a[i]) - i32::from(b[i])).pow(2))
        .sum()
}

fn dominant(pixels: impl Iterator<Item = Color>) -> (Color, f64) {
    let mut codes: Vec<u32> = pixels
        .map(|[r, g, b]| u32::from_be_bytes([0, r, g, b]))
        .collect();
    if codes.is_empty() {
        return ([255; 3], 0.);
    }
    codes.sort_unstable();
    let mut best = 0usize;
    let mut color = [255; 3];
    for run in codes.chunk_by(|a, b| a == b) {
        if run.len() > best {
            best = run.len();
            let [_, r, g, b] = run[0].to_be_bytes();
            color = [r, g, b];
        }
    }
    (color, best as f64 / codes.len() as f64)
}

fn median(values: &mut [u8]) -> u8 {
    if values.is_empty() {
        return 0;
    }
    let mid = values.len() / 2;
    let even = values.len().is_multiple_of(2);
    let (left, hi, _) = values.select_nth_unstable(mid);
    if even {
        ((u16::from(*left.iter().max().unwrap()) + u16::from(*hi)) / 2) as u8
    } else {
        *hi
    }
}

/// Consume an 8- or 4-connected binary mask without a full label image.
pub(super) fn connected(
    width: usize,
    bits: &mut [u8],
    diagonal: bool,
    mut visit: impl FnMut(Rect, &[usize]),
) {
    if width == 0 {
        return;
    }
    let height = bits.len() / width;
    let mut points = Vec::<usize>::new();
    for idx in 0..bits.len() {
        if bits[idx] == 0 {
            continue;
        }
        bits[idx] = 0;
        points.clear();
        points.push(idx);
        let (mut left, mut top) = (idx % width, idx / width);
        let (mut right, mut bottom) = (left, top);
        let mut head = 0;
        while head < points.len() {
            let p = points[head];
            head += 1;
            let x = p % width;
            let y = p / width;
            left = left.min(x);
            right = right.max(x);
            top = top.min(y);
            bottom = bottom.max(y);
            for v in y.saturating_sub(1)..(y + 2).min(height) {
                for u in x.saturating_sub(1)..(x + 2).min(width) {
                    if !diagonal && v != y && u != x {
                        continue;
                    }
                    let i = v * width + u;
                    if bits[i] != 0 {
                        bits[i] = 0;
                        points.push(i);
                    }
                }
            }
        }
        visit(
            Rect::new(
                left as i32,
                top as i32,
                (right - left + 1) as i32,
                (bottom - top + 1) as i32,
            ),
            &points,
        );
    }
}

fn spans(data: &[u8], gap: usize) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut end = 0;
    for (i, &value) in data.iter().enumerate() {
        if value == 0 {
            continue;
        }
        if end == 0 {
            start = i;
        } else if i > end + gap {
            out.push(start..end);
            start = i;
        }
        end = i + 1;
    }
    if end != 0 {
        out.push(start..end)
    }
    out
}

/// 1-D binary closing with a 2*r+1 kernel and neutral image boundaries.
fn close_gaps(line: &mut [u8], r: usize) {
    let n = line.len();
    for span in spans(line, 2 * r) {
        let start = if span.start <= r { 0 } else { span.start };
        let end = if n - span.end <= r { n } else { span.end };
        line[start..end].fill(255);
    }
}

fn border_mask(rgb: &RgbImage, cores: &[Rect]) -> GrayImage {
    let (w, h) = (rgb.width() as usize, rgb.height() as usize);
    let mut grid = GrayImage::new(w as u32, h as u32);
    for vertical in [false, true] {
        let (rows, cols) = if vertical { (w, h) } else { (h, w) };
        if rows < 7 || cols < 20 {
            continue;
        }
        let offset = |i: usize, j: usize| if vertical { j * w + i } else { i * w + j };
        let at = |i: usize, j: usize| {
            let base = offset(i, j) * 3;
            [
                rgb.as_raw()[base],
                rgb.as_raw()[base + 1],
                rgb.as_raw()[base + 2],
            ]
        };
        let length = (if vertical { 27 } else { 37 }).min(cols) | 1;
        let mut candidate = vec![0u8; cols];
        let mut flat = vec![0u8; cols];
        let mut opened = vec![0u8; cols];
        for i in 0..rows {
            if i != 0 && i != rows - 1 && (i < 3 || i + 3 >= rows) {
                continue;
            }
            let mut prev = at(i, 0);
            for j in 0..cols {
                let current = at(i, j);
                flat[j] = u8::from(distance(current, prev) < 4);
                prev = current;
                let stroke = if i == 0 {
                    distance(current, at(1, j)) > 7
                } else if i + 1 == rows {
                    distance(current, at(i - 1, j)) > 7
                } else {
                    distance(current, at(i - 3, j)) > 7 && distance(current, at(i + 3, j)) > 7
                };
                candidate[j] = u8::from(stroke);
            }
            close_gaps(&mut flat, 1);
            for (c, f) in candidate.iter_mut().zip(&flat) {
                *c &= f;
            }
            opened.fill(0);
            let mut count = 0;
            // A crossing rule momentarily has no contrast on either side.
            // Sparse one- or two-pixel gaps mustn't split a table into rows.
            for span in spans(&candidate, if vertical { 2 } else { 0 }) {
                if span.len() >= length
                    && candidate[span.clone()].iter().filter(|&&v| v != 0).count() * 100
                        >= span.len() * 91
                    && (span.len() >= length * 2
                        || span
                            .clone()
                            .all(|j| candidate[j] != 0 || grid.as_raw()[offset(i, j)] != 0))
                {
                    count += span.len();
                    opened[span].fill(255);
                }
            }
            if count == 0 {
                continue;
            }
            if count * 100 >= 35 * cols {
                let first = opened.iter().position(|&v| v > 0).unwrap();
                let color = at(i, first);
                for (j, c) in candidate.iter_mut().enumerate() {
                    *c = if distance(at(i, j), color) < 3 {
                        255
                    } else {
                        0
                    }
                }
                if candidate.iter().filter(|&&v| v > 0).count() * 100 > 94 * cols {
                    opened.copy_from_slice(&candidate);
                }
            }
            // Recover isolated short cells at the ends of a longer rule,
            // including their intersections with the bounding rectangle.
            let first = opened.iter().position(|&v| v != 0).unwrap();
            let last = opened.iter().rposition(|&v| v != 0).unwrap();
            for j in (0..first).rev() {
                if distance(at(i, j), at(i, first)) > 2 {
                    break;
                }
                opened[j] = 255;
            }
            for (j, pixel) in opened.iter_mut().enumerate().skip(last + 1) {
                if distance(at(i, j), at(i, last)) > 2 {
                    break;
                }
                *pixel = 255;
            }
            close_gaps(&mut opened, 3);
            for (j, &v) in opened.iter().enumerate() {
                grid.as_mut()[offset(i, j)] |= v;
            }
        }
    }
    if !cores.is_empty() {
        let mut copy = grid.as_raw().clone();
        connected(w, &mut copy, true, |stroke, points| {
            let (x, y) = stroke.center();
            if cores.iter().any(|c| {
                let ch = f64::from(c.h);
                c.pad(
                    (ch * 0.85).round_ties_even() as i32,
                    (ch * 1.1).round_ties_even() as i32,
                )
                .contains(x, y)
                    && f64::from(stroke.w.max(stroke.h)) < ch * 3.25
                    && f64::from((2 * (stroke.y - c.y) + stroke.h - c.h).abs()) < ch * 1.8
            }) {
                for &id in points {
                    grid.as_mut()[id] = 0;
                }
            }
        });
    }
    grid
}

/// Separable binary dilation/erosion, using the neutral value beyond the patch.
fn morph(mask: &[u8], w: usize, radius: usize, dilate: bool) -> Vec<u8> {
    let h = mask.len() / w;
    let mut tmp = vec![0u8; mask.len()];
    let mut out = vec![0u8; mask.len()];
    for y in 0..h {
        for x in 0..w {
            let row = y * w;
            let a = x.saturating_sub(radius);
            let b = (x + radius + 1).min(w);
            let v = if dilate {
                mask[row + a..row + b].iter().any(|&v| v != 0)
            } else {
                mask[row + a..row + b].iter().all(|&v| v != 0)
            };
            tmp[row + x] = u8::from(v);
        }
    }
    for y in 0..h {
        for x in 0..w {
            let mut column =
                (y.saturating_sub(radius)..(y + radius + 1).min(h)).map(|row| tmp[row * w + x]);
            let value = if dilate {
                column.any(|v| v != 0)
            } else {
                column.all(|v| v != 0)
            };
            out[y * w + x] = u8::from(value);
        }
    }
    out
}

fn find_frames(rgb: &RgbImage, grid: &mut GrayImage, page: Color) -> Vec<Rect> {
    let (w, h) = (rgb.width() as usize, rgb.height() as usize);
    let mut frames = Vec::new();
    if grid.as_raw().iter().any(|&v| v != 0) {
        // Recover enclosed table cells, even ones with text or a tinted fill.
        let mut free: Vec<_> = grid.as_raw().iter().map(|&v| u8::from(v == 0)).collect();
        connected(w, &mut free, false, |r, points| {
            if r.w >= 12
                && r.h >= 8
                && r.x > 0
                && r.y > 0
                && r.right() < w as i32
                && r.bottom() < h as i32
                && points.len() * 10 > r.area() as usize * 8
            {
                frames.push(r)
            }
        });
        // A selected range can trim both ends of vertical rules. The
        // enclosed cells still reveal the outline of such a table.
        let cells = frames.len();
        let mut rules = grid.as_raw().clone();
        connected(w, &mut rules, true, |r, _| {
            if r.w >= 14 && r.h >= 10 {
                let continuous = |y| {
                    (r.x..r.right())
                        .filter(|&x| grid.get_pixel(x as u32, y).0[0] != 0)
                        .count() as i32
                        * 10
                        > r.w * 8
                };
                let enclosed: i64 = frames[..cells]
                    .iter()
                    .filter(|&&cell| r.intersect(cell) == cell)
                    .map(|cell| i64::from(cell.area()))
                    .sum();
                if (continuous(r.y as u32) && continuous((r.bottom() - 1) as u32))
                    || enclosed * 10 > i64::from(r.area()) * 8
                {
                    frames.push(r.pad(-1, -1));
                }
            }
        });
    }
    let contrast: Vec<_> = rgb
        .pixels()
        .map(|v| u8::from(distance(v.0, page) > 6))
        .collect();
    let mut flat = morph(&morph(&contrast, w, 2, false), w, 2, true);
    connected(w, &mut flat, true, |r, points| {
        // A solid round avatar can contain perfectly legible lettering.
        // Reserve its full silhouette before searching for names to its right.
        if lists::round_badge(rgb, page, r, points) {
            for id in indices(r.pad(1, 1).intersect(Rect::image(rgb)), w) {
                grid.as_mut()[id] = 255;
            }
            return;
        }
        if r.w >= 32
            && r.h >= 15
            && (r.area() as f64) < 0.94 * (w * h) as f64
            && points.len() as f64 > 0.83 * r.area() as f64
        {
            frames.push(r);
        }
    });
    frames.sort_by_key(|r| (r.area(), r.y, r.x, r.w, r.h));
    frames.dedup_by_key(|r| (r.x, r.y, r.w, r.h));
    frames
}

/// Min/max over a disk, used to estimate nonuniform backgrounds from plateaus.
fn disk_filter(data: &[Color], w: usize, r: i32, maximize: bool) -> Vec<Color> {
    let h = (data.len() / w) as i32;
    let widths: Vec<_> = (-r..=r)
        .map(|dy| {
            let dx = f64::from(r * r - dy * dy).sqrt().round_ties_even() as i32;
            (dy, dx)
        })
        .collect();
    let mut out = vec![[0; 3]; data.len()];
    for (index, pixel) in out.iter_mut().enumerate() {
        let x = (index % w) as i32;
        let y = (index / w) as i32;
        *pixel = if maximize { [0; 3] } else { [255; 3] };
        for &(dy, dx) in &widths {
            let row = y + dy;
            if row < 0 || row >= h {
                continue;
            }
            let begin = row as usize * w + (x - dx).max(0) as usize;
            let end = row as usize * w + ((x + dx + 1) as usize).min(w);
            for src in &data[begin..end] {
                for c in 0..3 {
                    pixel[c] = if maximize {
                        pixel[c].max(src[c])
                    } else {
                        pixel[c].min(src[c])
                    };
                }
            }
        }
    }
    out
}

/// Least-squares RGB plane over intact pixels. Eliminate the normal equations
/// with pivoting, and accept only a fit validated on the unclipped region.
fn plane(data: &[Color], w: usize, exclude: &[u8]) -> Option<Vec<Color>> {
    let mut a = [[0f64; 6]; 3];
    let mut samples = 0;
    for (i, &p) in data.iter().enumerate() {
        if exclude[i] != 0 {
            continue;
        }
        samples += 1;
        let v = [
            (i % w) as f64,
            (i / w) as f64,
            1.,
            p[0] as f64,
            p[1] as f64,
            p[2] as f64,
        ];
        for row in 0..3 {
            for col in 0..6 {
                a[row][col] += v[row] * v[col];
            }
        }
    }
    if samples <= 24 {
        return None;
    }
    for pivot in 0..3 {
        let best = (pivot..3).max_by(|&i, &j| a[i][pivot].abs().total_cmp(&a[j][pivot].abs()))?;
        a.swap(pivot, best);
        let d = a[pivot][pivot];
        if d.abs() < 1e-8 {
            return None;
        }
        for x in &mut a[pivot] {
            *x /= d;
        }
        let row = a[pivot];
        for (i, values) in a.iter_mut().enumerate() {
            if i == pivot {
                continue;
            }
            let weight = values[pivot];
            for (val, b) in values.iter_mut().zip(row) {
                *val -= weight * b;
            }
        }
    }
    let mut large = 0;
    let out = data
        .iter()
        .enumerate()
        .map(|(i, p)| {
            std::array::from_fn(|c| {
                let v = (i % w) as f64 * a[0][c + 3] + (i / w) as f64 * a[1][c + 3] + a[2][c + 3];
                let byte = v.round_ties_even() as u8;
                if exclude[i] == 0 && p[c].abs_diff(byte) > 2 {
                    large += 1;
                }
                byte
            })
        })
        .collect();
    (large * 10 <= samples * 3).then_some(out)
}

/// A dithered linear gradient frequently repeats along an integer offset.
/// Measure it on unclipped pixels, then copy corresponding pristine pixels
/// into the stroke mask. Reject samples inconsistent with the recovered plane.
fn repeating_fill(
    rgb: &RgbImage,
    region: Rect,
    data: &[Color],
    mask: &[u8],
    blocked: &[u8],
    smooth: &mut [Color],
) {
    let w = region.w as usize;
    let mut valid: Vec<_> = mask
        .iter()
        .zip(blocked)
        .map(|(&a, &b)| a == 0 && b == 0)
        .collect();
    let mut best = (0., 0, 0);
    for k in [1, 2, 4, 8, 16] {
        for (dx, dy) in [(k, 0), (0, k), (k, k), (-k, k)] {
            if k >= region.w && dx != 0 || k >= region.h && dy != 0 {
                continue;
            }
            let mut matches = 0;
            let mut count = 0;
            for y in dy..region.h {
                for x in dx.max(0)..region.w + dx.min(0) {
                    let i = y as usize * w + x as usize;
                    let j = (y - dy) as usize * w + (x - dx) as usize;
                    if valid[i] && valid[j] {
                        count += 1;
                        matches += usize::from(data[i] == data[j]);
                    }
                }
            }
            if count < 40 || count * 100 < data.len() * 3 {
                continue;
            }
            let rate = matches as f64 / count as f64;
            if rate >= 0.997 && rate > best.0 {
                best = (rate, dx, dy);
            }
        }
        if best.0 > 0.9999 {
            break;
        }
    }
    if best.0 == 0. {
        return;
    }
    let (_, dx, dy) = best;
    for i in 0..data.len() {
        if valid[i] {
            smooth[i] = data[i];
            continue;
        }
        if mask[i] == 0 {
            continue;
        }
        for factor in [2, -2, 3, -3, 1, -1, 4, -4] {
            let x = region.x + (i % w) as i32 + dx * factor;
            let y = region.y + (i / w) as i32 + dy * factor;
            if x < 0 || y < 0 || x >= rgb.width() as i32 || y >= rgb.height() as i32 {
                continue;
            }
            let c = rgb.get_pixel(x as u32, y as u32).0;
            if distance(c, smooth[i]) <= 2 {
                smooth[i] = c;
                valid[i] = true;
                break;
            }
        }
    }
    for _ in 0..32 {
        let mut changed = false;
        for y in dy..region.h {
            for x in dx.max(0)..region.w + dx.min(0) {
                let i = y as usize * w + x as usize;
                let j = (y - dy) as usize * w + (x - dx) as usize;
                for (a, b) in [(i, j), (j, i)] {
                    if mask[a] != 0 && !valid[a] && valid[b] {
                        smooth[a] = smooth[b];
                        valid[a] = true;
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
}

fn background(
    rgb: &RgbImage,
    region: Rect,
    data: &[Color],
    bg: Color,
    ratio: f64,
    blocked: &[u8],
) -> (Vec<u8>, Vec<Color>) {
    let w = region.w as usize;
    if ratio >= 0.19 {
        let mut mask: Vec<_> = data
            .iter()
            .zip(blocked)
            .map(|(&p, &b)| u8::from(p != bg && b == 0))
            .collect();
        // A flat-looking page can alternate two neighbouring RGB values.
        // Treating every one-level difference as text expands the ink bounds
        // to the entire page, giving the fitter an unrelated size and pitch.
        // Require many such pixels away from any stroke before changing the
        // original mask. Preserve one-pixel antialias fringes and coloured ink.
        let required = (data.len() / 100).max(16);
        let weak = data
            .iter()
            .zip(&mask)
            .filter(|(p, on)| **on != 0 && distance(**p, bg) <= 2);
        if weak.take(required).count() == required {
            let core: Vec<_> = data
                .iter()
                .zip(&mask)
                .map(|(&p, &on)| u8::from(on != 0 && distance(p, bg) > 2))
                .collect();
            let fringe = morph(&core, w, 1, true);
            // One pixel of paper beside every letter can bias the apparent
            // margin. Exclude only specific shades that also occur frequently
            // in open paper. All other near-background tones remain intact.
            let slot =
                |p: Color| (p[0] as usize % 5) * 25 + (p[1] as usize % 5) * 5 + p[2] as usize % 5;
            let mut counts = [0usize; 125];
            for ((&on, &near), &p) in mask.iter().zip(&fringe).zip(data) {
                if on != 0 && near == 0 {
                    counts[slot(p)] += 1;
                }
            }
            if counts.iter().any(|&n| n >= required) {
                for (on, &p) in mask.iter_mut().zip(data) {
                    if *on != 0 && distance(p, bg) <= 2 && counts[slot(p)] >= required {
                        *on = 0;
                    }
                }
            }
        }
        return (mask, vec![bg; data.len()]);
    }
    let mut gray: Vec<_> = data
        .iter()
        .map(|p| {
            ((p[0] as u32 * 4899 + p[1] as u32 * 9617 + p[2] as u32 * 1868 + 8192) >> 14) as u8
        })
        .collect();
    let mid = (*gray.iter().min().unwrap() as u16 + *gray.iter().max().unwrap() as u16).div_ceil(2);
    let light = median(&mut gray) as u16 >= mid;
    let r = (region.h / 3).clamp(2, 8);
    let mut fill = disk_filter(&disk_filter(data, w, r, light), w, r, !light);
    let make_mask = |fill: &[Color], cut: u8| -> Vec<u8> {
        data.iter()
            .zip(fill)
            .zip(blocked)
            .map(|((&a, &b), &protect)| u8::from(protect == 0 && distance(a, b) > cut))
            .collect()
    };
    let mut mask = make_mask(&fill, 6);
    let mut excluded = morph(&mask, w, 1, true);
    for (v, &b) in excluded.iter_mut().zip(blocked) {
        *v |= b;
    }
    if let Some(smoothed) = plane(data, w, &excluded) {
        fill = smoothed;
        mask = make_mask(&fill, 3);
        repeating_fill(rgb, region, data, &mask, blocked, &mut fill);
    }
    (mask, fill)
}

fn indices(rect: Rect, width: usize) -> impl Iterator<Item = usize> {
    (rect.y..rect.bottom()).flat_map(move |y| {
        let start = y as usize * width + rect.x as usize;
        start..start + rect.w as usize
    })
}

fn preserve_marker(data: &[Color], mask: &mut [u8], width: usize, bg: Color) {
    let mut active = vec![0u8; width];
    let mut rows = 0usize;
    let mut peak = 0;
    for (y, row) in mask.chunks_exact(width).enumerate() {
        let mut any = false;
        for (x, &v) in row.iter().enumerate() {
            if v > 0 {
                any = true;
                peak = peak.max(distance(data[y * width + x], bg));
                active[x] = 1;
            }
        }
        rows += usize::from(any);
    }
    if rows == 0 || active.iter().filter(|&&v| v != 0).count() < 2 * rows {
        return;
    }
    let last = active.iter().rposition(|&v| v != 0).unwrap();
    let Some(solid) = (0..=last).rev().find(|&x| {
        (x..mask.len()).step_by(width).any(|id| {
            mask[id] != 0 && usize::from(distance(data[id], bg)) * 100 > usize::from(peak) * 68
        })
    }) else {
        return;
    };
    if (last - solid) * 100 <= rows * 28 {
        return;
    }
    let start = solid + 1;
    let w = last + 1 - start;
    let mut tail: Vec<_> = mask
        .chunks_exact(width)
        .flat_map(|row| row[start..=last].iter().copied())
        .collect();
    connected(w, &mut tail, true, |r, points| {
        if r.right() != w as i32
            || points.len() < 7
            || !(32 * rows..=100 * rows).contains(&(100 * r.w as usize))
            || !(30 * rows..=84 * rows).contains(&(100 * r.h as usize))
        {
            return;
        }
        let wide = (r.y..r.bottom()).any(|y| {
            let pos = y as usize * width + start + r.x as usize;
            mask[pos..pos + r.w as usize]
                .iter()
                .filter(|&&v| v != 0)
                .count()
                * 100
                >= 78 * r.w as usize
        });
        if wide {
            for &id in points {
                mask[(id / w) * width + start + id % w] = 0;
            }
        }
    });
}

fn tighten(rgb: &RgbImage, core: Rect, grid: &GrayImage, cell: Rect, manual: bool) -> Option<Line> {
    let bounds = Rect::image(rgb);
    let region = if manual {
        core.intersect(bounds)
    } else {
        let expand =
            |factor: f64, min: i32| ((factor * core.h as f64).round_ties_even() as i32).max(min);
        core.pad(expand(2.7, 8), expand(1.18, 4))
            .intersect(cell)
            .intersect(bounds)
    };
    if region.area() < 4 {
        return None;
    }
    let data: Vec<_> = indices(region, bounds.w as usize)
        .map(|j| {
            let offset = 3 * j;
            [
                rgb.as_raw()[offset],
                rgb.as_raw()[offset + 1],
                rgb.as_raw()[offset + 2],
            ]
        })
        .collect();
    let blocked: Vec<_> = indices(region, bounds.w as usize)
        .map(|id| grid.as_raw()[id])
        .collect();
    let local_bounds = Rect::new(0, 0, region.w, region.h);
    let local = core.shifted(-region.x, -region.y).intersect(local_bounds);
    if local.area() == 0 {
        return None;
    }
    let w = region.w as usize;
    let h = region.h as usize;
    let margin = core.h.max(3);
    let picker = local.pad(margin, margin).intersect(local_bounds);
    let (mut bg, ratio) = dominant(
        indices(picker, w)
            .filter(|&i| blocked[i] == 0)
            .map(|i| data[i]),
    );
    let (mut mask, fill) = background(rgb, region, &data, bg, ratio, &blocked);
    if ratio < 0.19 {
        bg = std::array::from_fn(|c| {
            median(&mut indices(picker, w).map(|i| fill[i][c]).collect::<Vec<_>>())
        });
    }
    if !manual {
        lists::preserve_frame_edges(&data, &mut mask, region, cell, bounds, bg);
        // The detector's centre band can miss the last glyph's descender
        // horizontally. Sample a narrow shoulder when finding the row limits.
        let shoulder = local.pad((local.h / 2).max(2), 0).intersect(local_bounds);
        let rows: Vec<_> = mask
            .chunks_exact(w)
            .map(|row| {
                u8::from(
                    row[shoulder.x as usize..shoulder.right() as usize]
                        .iter()
                        .any(|&v| v > 0),
                )
            })
            .collect();
        let bands = spans(&rows, 0);
        let cy2 = local.y * 2 + local.h;
        let score = |b: &Range<usize>| {
            let overlap = (local.bottom().min(b.end as i32) - local.y.max(b.start as i32)).max(0);
            20 * overlap - ((b.start + b.end) as i32 - cy2).abs()
        };
        let peak = bands.iter().rev().max_by_key(|b| score(b))?;
        let (mut y0, mut y1) = (peak.start, peak.end);
        for b in &bands {
            let overlap = b.end > local.y as usize && b.start < local.bottom() as usize;
            let nearby = ((b.start + b.end) as i32 - cy2).abs() * 5 <= 30.max(core.h * 12);
            if overlap
                || nearby
                    && ((y0.saturating_sub(1)..=y0).contains(&b.end)
                        || (y1..=y1 + 1).contains(&b.start))
            {
                y0 = y0.min(b.start);
                y1 = y1.max(b.end);
            }
        }
        y0 = y0.min(local.y as usize).saturating_sub(1);
        y1 = (y1.max(local.bottom() as usize) + 1).min(h);
        mask[..y0 * w].fill(0);
        mask[y1 * w..].fill(0);
        let mut cols = vec![0u8; w];
        for row in mask[y0 * w..y1 * w].chunks_exact(w) {
            for (out, &v) in cols.iter_mut().zip(row) {
                *out |= v;
            }
        }
        let gap = (((y1 - y0) as f64 * 0.71).round_ties_even() as usize).max(4);
        let found: Vec<_> = spans(&cols, gap)
            .into_iter()
            .filter(|b| b.end >= local.x as usize && b.start <= local.right() as usize)
            .collect();
        let (left, right) = (found.first()?.start, found.last()?.end);
        for row in mask.chunks_exact_mut(w) {
            row[..left].fill(0);
            row[right..].fill(0);
        }
        preserve_marker(&data, &mut mask, w, bg);
    }
    let mut left = w;
    let mut top = h;
    let (mut right, mut bottom) = (0, 0);
    let mut pixels = Vec::new();
    for (i, &v) in mask.iter().enumerate() {
        if v == 0 {
            continue;
        }
        left = left.min(i % w);
        top = top.min(i / w);
        right = right.max(i % w + 1);
        bottom = bottom.max(i / w + 1);
        pixels.push((squared(data[i], bg), data[i]));
    }
    let flat_single = core.h >= 4 && right >= left + 5 && right - left <= 3 * core.w as usize;
    if pixels.is_empty()
        || (!manual && (right - left < 2 || (bottom - top < 3 && !flat_single) || pixels.len() < 6))
    {
        return None;
    }
    if pixels.iter().all(|p| p.0 < 81) {
        return None;
    }
    let q = ((pixels.len() - 1) * 96).div_ceil(100);
    let threshold = pixels.select_nth_unstable_by_key(q, |p| p.0).1.0;
    let fg = dominant(
        pixels
            .into_iter()
            .filter_map(|(distance, c)| (distance >= threshold).then_some(c)),
    )
    .0;
    let rect = Rect::new(
        left as i32,
        top as i32,
        (right - left) as i32,
        (bottom - top) as i32,
    );
    let erase = GrayImage::from_fn(rect.w as u32, rect.h as u32, |x, y| {
        image::Luma([mask[(y as usize + top) * w + x as usize + left] * 255])
    });
    let fill = RgbImage::from_fn(rect.w as u32, rect.h as u32, |x, y| {
        Rgb(fill[(y as usize + top) * w + x as usize + left])
    });
    Some(Line {
        ink: rect.shifted(region.x, region.y),
        zone: cell,
        bg,
        fg,
        erase,
        fill,
        manual,
        ..Default::default()
    })
}

pub fn manual_line(rgb: &RgbImage, rect: Rect, grid: &GrayImage) -> Option<Line> {
    if rgb.dimensions() != grid.dimensions() {
        return None;
    }
    let safe = rect.intersect(Rect::image(rgb));
    tighten(rgb, safe, grid, safe, true)
}

fn solid_candidates(rgb: &RgbImage, grid: &GrayImage, bg: Color) -> Vec<Rect> {
    let w = rgb.width() as usize;
    let mask: Vec<u8> = rgb
        .pixels()
        .zip(grid.as_raw())
        .map(|(p, &blocked)| u8::from(blocked == 0 && distance(p.0, bg) > 9))
        .collect();
    let active: Vec<_> = mask
        .chunks_exact(w)
        .map(|row| u8::from(row.iter().any(|&v| v != 0)))
        .collect();
    let mut output = Vec::new();
    for band in spans(&active, 0) {
        let h = band.len();
        if !(5..=150).contains(&h) {
            continue;
        }
        let mut cols = vec![0; w];
        for row in mask[band.start * w..band.end * w].chunks_exact(w) {
            for (c, &v) in cols.iter_mut().zip(row) {
                *c |= v;
            }
        }
        for b in spans(&cols, (h as f64 * 0.9).round_ties_even() as usize) {
            if b.len() < 3 {
                continue;
            }
            let r = Rect::new(b.start as i32, band.start as i32, b.len() as i32, h as i32);
            let count = indices(r, w).filter(|&i| mask[i] != 0).count();
            let density = count as f64 / r.area() as f64;
            if count >= 10 && (0.045..=0.78).contains(&density) {
                output.push(r);
            }
        }
    }
    output
}

pub fn reading_order(lines: &mut [Line]) {
    let center = |r: Rect| r.y * 2 + r.h;
    lines.sort_by_key(|l| center(l.ink));
    let mut start = 0usize;
    while start < lines.len() {
        let a = lines[start].ink;
        let mut end = start + 1;
        while end < lines.len() {
            let b = lines[end].ink;
            if (center(a) - center(b)).abs() * 100 >= 104 * a.h.max(b.h) {
                break;
            }
            end += 1;
        }
        lines[start..end].sort_by_key(|l| l.ink.x);
        start = end;
    }
}

fn cell(core: Rect, frames: &[Rect], bounds: Rect) -> Rect {
    let (x, y) = core.center();
    frames
        .iter()
        .copied()
        .find(|b| b.contains(x, y) && core.intersect(*b).area() as f64 > 0.77 * core.area() as f64)
        .unwrap_or(bounds)
}

fn restrict_zones(lines: &mut [Line], bounds: Rect) {
    let geometry: Vec<_> = lines.iter().map(|l| l.ink).collect();
    for (index, line) in lines.iter_mut().enumerate() {
        let r = line.ink;
        let b = line.zone;
        let (mut x0, mut y0, mut x1, mut y1) = (b.x, b.y, b.right(), b.bottom());
        for (j, &other) in geometry.iter().enumerate() {
            if index == j {
                continue;
            }
            if other.y.max(r.y) < other.bottom().min(r.bottom()) {
                if other.right() <= r.x {
                    x0 = x0.max((other.right() + r.x) / 2);
                }
                if r.right() <= other.x {
                    x1 = x1.min((r.right() + other.x) / 2);
                }
            }
            if other.x.max(r.x) < other.right().min(r.right()) {
                if other.bottom() <= r.y {
                    y0 = y0.max((other.bottom() + r.y) / 2);
                }
                if r.bottom() <= other.y {
                    y1 = y1.min((r.bottom() + other.y) / 2);
                }
            }
        }
        line.zone = Rect::new(x0, y0, x1 - x0, y1 - y0)
            .union(r)
            .intersect(bounds);
    }
}

pub fn locate(rgb: &RgbImage, ocr: &mut Ocr) -> Result<(Vec<Line>, Vec<Rect>, GrayImage)> {
    let bounds = Rect::image(rgb);
    if bounds.area() == 0 {
        return Ok((
            Vec::new(),
            Vec::new(),
            GrayImage::new(rgb.width(), rgb.height()),
        ));
    }
    let cores = ocr.detect(rgb)?;
    let mut grid = border_mask(rgb, &cores);
    let (bg, ratio) = dominant((0..rgb.height()).step_by(2).flat_map(|y| {
        (0..rgb.width())
            .step_by(2)
            .map(move |x| rgb.get_pixel(x, y).0)
    }));
    let mut frames = find_frames(rgb, &mut grid, bg);
    let trimmed = lists::cropped_cells(rgb, &cores, &mut grid);
    if !trimmed.is_empty() {
        frames.extend(trimmed);
        frames.sort_by_key(|r| (r.area(), r.y, r.x));
    }
    lists::protect_markers(rgb, &cores, &frames, &mut grid);
    let mut lines = Vec::<Line>::new();
    for &core in &cores {
        if core.h < 2 || core.w < 1 {
            continue;
        }
        let (cx, cy) = core.center();
        if grid.get_pixel(cx as u32, cy as u32)[0] != 0
            && indices(core, bounds.w as usize)
                .filter(|&i| grid.as_raw()[i] != 0)
                .count()
                * 2
                > core.area() as usize
        {
            continue;
        }
        let limit = cell(core, &frames, bounds);
        let Some(line) = tighten(rgb, core, &grid, limit, false) else {
            continue;
        };
        let r = line.ink;
        if r.h * 10 > 200.max(core.h * 39) || r.w > 36.max(3 * core.w) {
            continue;
        }
        if lists::join_fragments(&mut lines, &line) {
            continue;
        }
        if lines
            .iter()
            .any(|l| r.intersect(l.ink).area() as f64 > 0.54 * r.area().min(l.ink.area()) as f64)
        {
            continue;
        }
        lines.push(line);
    }
    if ratio >= 0.5 {
        for r in solid_candidates(rgb, &grid, bg) {
            if lines.iter().any(|l| {
                r.intersect(l.ink).area() as f64 > 0.18 * r.area().min(l.ink.area()) as f64
            }) {
                continue;
            }
            let limit = cell(r, &frames, bounds);
            if let Some(mut line) = tighten(rgb, r, &grid, limit, true) {
                line.manual = false;
                lines.push(line);
            }
        }
    }
    lines = lists::split_runs(lines);
    reading_order(&mut lines);
    lists::recover_flat_labels(rgb, &grid, &frames, &mut lines);
    restrict_zones(&mut lines, bounds);
    Ok((lines, frames, grid))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detached_grid_and_reading_order() {
        let im = image::load_from_memory(include_bytes!("../../tests/fixtures/browser/grid.png"))
            .unwrap()
            .to_rgb8();
        let mut grid = border_mask(&im, &[]);
        let frames = find_frames(&im, &mut grid, [255; 3]);
        assert!(frames.len() >= 12);
        assert!(grid.as_raw().iter().filter(|&&v| v > 0).count() > 1500);
        let mut lines: Vec<_> = [(80, 10), (55, 41), (18, 12), (7, 40)]
            .into_iter()
            .map(|(x, y)| Line {
                ink: Rect::new(x, y, 11, 15),
                ..Default::default()
            })
            .collect();
        reading_order(&mut lines);
        assert_eq!(
            lines.iter().map(|l| l.ink.x).collect::<Vec<_>>(),
            [18, 80, 7, 55]
        );
    }

    #[test]
    fn preserve_pale_formatting_marker() {
        let im = RgbImage::from_fn(62, 27, |x, y| {
            if (6..=39).contains(&x) && (5..=20).contains(&y) {
                Rgb([0; 3])
            } else if y == 16 && (42..=51).contains(&x) || x == 51 && (7..=16).contains(&y) {
                Rgb([136; 3])
            } else {
                Rgb([255; 3])
            }
        });
        let mut mask: Vec<_> = im.pixels().map(|p| u8::from(p[0] != 255)).collect();
        preserve_marker(
            &im.pixels().map(|p| p.0).collect::<Vec<_>>(),
            &mut mask,
            62,
            [255; 3],
        );
        assert_eq!(mask.iter().filter(|&&v| v != 0).count(), 34 * 16);
    }

    #[test]
    fn paper_dither_is_not_ink_but_distinct_fringe_and_thin_colours_remain() {
        let mut src = RgbImage::from_fn(200, 40, |x, y| {
            Rgb([255, 251, 251 + u8::from((x + 2 * y) % 7 < 3)])
        });
        for y in 12..26 {
            src[(31, y)] = Rgb([254, 250, 250]);
            src[(32, y)] = Rgb([115; 3]);
            src[(33, y)] = Rgb([245; 3]);
            src[(52, y)] = Rgb([211, 240, 243]);
        }
        let line = manual_line(&src, Rect::image(&src), &GrayImage::new(200, 40)).unwrap();
        assert_eq!(line.ink, Rect::new(31, 12, 22, 14));
        for (x, expected) in [(0, 255), (1, 255), (2, 255), (8, 0), (21, 255)] {
            assert_eq!(line.erase[(x, 3)][0], expected);
        }
    }

    #[test]
    fn blank_manual_selection_is_empty() {
        let image = RgbImage::from_pixel(241, 16, Rgb([200; 3]));
        assert!(manual_line(&image, Rect::image(&image), &GrayImage::new(241, 16)).is_none());
    }
}
