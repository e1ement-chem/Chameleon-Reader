//! Geometry checks for list items and compact UI rows.
use super::{Color, GrayImage, Line, Rect, RgbImage, cell, distance, dominant, indices, spans};

pub(super) fn round_badge(rgb: &RgbImage, background: Color, r: Rect, points: &[usize]) -> bool {
    let area = r.area() as usize;
    if !(11..=240).contains(&r.h)
        || r.w.min(r.h) * 10 < 9 * r.w.max(r.h)
        || points.len() * 100 < 69 * area
        || points.len() * 100 > 86 * area
    {
        return false;
    }
    // A circular component should have very little solid ink in the corners.
    let w = rgb.width() as usize;
    let mut outer = 0;
    for i in points {
        let x = ((*i % w) as i32 - r.x) * 2 + 1 - r.w;
        let y = ((*i / w) as i32 - r.y) * 2 + 1 - r.h;
        if x * x + y * y > r.w.max(r.h).pow(2) * 11 / 10 {
            outer += 1
        }
    }
    if outer * 50 > points.len() {
        return false;
    }
    let (color, ratio) = dominant(
        points
            .iter()
            .map(|&i| rgb.get_pixel((i % w) as _, (i / w) as _).0),
    );
    ratio >= 0.45 && distance(background, color) > 40
}

/// Adjacent detector cores in a speech bubble can both grow out to the
/// same strokes. Dropping the second box as a duplicate then loses a suffix.
pub(super) fn join_fragments(lines: &mut Vec<Line>, next: &Line) -> bool {
    let Some(index) = lines.iter_mut().position(|line| join(line, next)) else {
        return false;
    };
    // Detection order follows the top of each core. A short Latin word
    // may arrive *after* both Han fragments, bridging two earlier boxes.
    // Each successful merge must recheck the enlarged footprint.
    if lines.len() > 1 {
        let mut joined = lines.remove(index);
        while let Some(i) = lines.iter().position(|line| join(&mut joined, line)) {
            lines.remove(i);
        }
        lines.insert(index.min(lines.len()), joined);
    }
    true
}

fn join(original: &mut Line, next: &Line) -> bool {
    let b = next.ink;
    let a = original.ink;
    let together = a.union(b);
    let hit = a.intersect(b);
    if original.zone != next.zone
        || original.bg != next.bg
        || hit.h * 5 < a.h.max(b.h) * 4
        || hit.w < 5.max(a.h / 2)
    {
        return false;
    }
    // Require an actual overlap of the sampled ink, not just boxes
    // sharing whitespace. Preserve the individual background estimates.
    let local = |p: Rect, x: i32, y: i32| ((x - p.x) as u32, (y - p.y) as u32);
    let shared = (hit.y..hit.bottom()).any(|y| {
        (hit.x..hit.right())
            .any(|x| original.erase[local(a, x, y)][0] != 0 && next.erase[local(b, x, y)][0] != 0)
    });
    if !shared {
        return false;
    }
    if together == a {
        return true;
    }
    if together == b {
        *original = next.clone();
        return true;
    }
    let mut erase = GrayImage::new(together.w as _, together.h as _);
    let mut fill = RgbImage::from_pixel(together.w as _, together.h as _, image::Rgb(original.bg));
    for line in [&*original, next] {
        for (x, y, m) in line.erase.enumerate_pixels() {
            if m[0] == 0 {
                continue;
            }
            let p = local(together, line.ink.x + x as i32, line.ink.y + y as i32);
            erase[p] = *m;
            fill[p] = line.fill[(x, y)];
        }
    }
    original.ink = together;
    original.erase = erase;
    original.fill = fill;
    true
}

/// A crop entirely inside one spreadsheet row has no visible horizontal
/// rules, and the vertical separators may be shorter than the normal opening
/// kernel. Infer cells only when aligned text columns and at least two narrow,
/// continuous separator strips support the same interpretation.
pub(super) fn cropped_cells(rgb: &RgbImage, cores: &[Rect], grid: &mut GrayImage) -> Vec<Rect> {
    let bounds = Rect::image(rgb);
    let (w, h) = (bounds.w, bounds.h);
    if !(9..=72).contains(&h)
        || w < 3 * h
        || cores.len() < 2
        || !cores.iter().all(|c| (2 * c.center().1 - h).abs() < h / 2)
    {
        return Vec::new();
    }
    let at = |x: i32, y: i32| rgb.get_pixel(x as u32, y as u32).0;
    let mid = 2..(h - 2);
    let mut cols = vec![0; w as usize];
    for x in 3..w - 3 {
        if cores.iter().any(|r| x >= r.x - 1 && x <= r.right()) {
            continue;
        }
        let color = at(x, h / 2);
        if !mid.clone().all(|y| distance(at(x, y), color) < 3) {
            continue;
        }
        let differences = mid
            .clone()
            .filter(|&y| distance(at(x - 3, y), color) >= 3 && distance(at(x + 3, y), color) >= 3)
            .count();
        if differences * 10 >= mid.len() * 9 {
            cols[x as usize] = 1;
        }
    }
    let mut separators = spans(&cols, 1);
    separators.retain(|s| s.len() <= 4);
    if separators.len() < 2 {
        return Vec::new();
    }
    let mut cells = Vec::new();
    let mut prev = 0;
    for s in &separators {
        let end = s.start as i32;
        if end - prev >= 5 {
            cells.push(Rect::new(prev, 0, end - prev, h))
        }
        prev = s.end as i32;
    }
    if w - prev >= 5 {
        cells.push(Rect::new(prev, 0, w - prev, h))
    }
    cells.retain(|cell| cores.iter().any(|core| core.intersect(*cell) == *core));
    if cells.len() < 2 {
        return Vec::new();
    }
    for s in separators {
        for x in s {
            for y in 0..h as usize {
                grid.as_mut()[y * w as usize + x] = 255;
            }
        }
    }
    cells
}

pub(super) fn preserve_frame_edges(
    data: &[Color],
    mask: &mut [u8],
    region: Rect,
    cell: Rect,
    bounds: Rect,
    bg: Color,
) {
    if cell == bounds {
        return;
    }
    let w = region.w as usize;
    let h = region.h as usize;
    for x in 0..w {
        if region.x + x as i32 > cell.x + 1 && region.x + (x as i32) < cell.right() - 2 {
            continue;
        }
        let (color, ratio) = dominant((0..h).map(|y| data[y * w + x]));
        if ratio < 0.60 || distance(color, bg) > 45 || color == bg {
            continue;
        }
        for y in 0..h {
            let k = y * w + x;
            if distance(data[k], bg) <= 45 {
                mask[k] = 0;
            }
        }
    }
}

/// Detect compact, separated markers from their shape, independently of the
/// character predictor. Keep their whole extent under the same protection as
/// table borders, including digits or tick marks inside a coloured badge.
pub(super) fn protect_markers(
    rgb: &RgbImage,
    cores: &[Rect],
    frames: &[Rect],
    grid: &mut GrayImage,
) {
    let bounds = Rect::image(rgb);
    let width = rgb.width() as usize;
    let mut protect = Vec::new();
    for &core in cores {
        if core.h < 3 || core.w < core.h * 3 {
            continue;
        }
        let panel = cell(core, frames, bounds);
        let h = core.h;
        let (_, cy) = core.center();
        let area = core.pad(h * 10, h).intersect(panel).intersect(bounds);
        let sample = core.pad(0, h / 2 + 2).intersect(area);
        let (colour, ratio) = dominant(indices(sample, width).map(|id| {
            let p = 3 * id;
            rgb.as_raw()[p..p + 3].try_into().unwrap()
        }));
        if ratio < 0.20 {
            continue;
        }
        let x0 = area.x;
        let x1 = core.right().min(core.x + h * 6).min(area.right());
        let active = |x: i32, y: i32| {
            let p = rgb.get_pixel(x as u32, y as u32).0;
            p != colour && grid.get_pixel(x as u32, y as u32)[0] == 0
        };
        // Stay within the central band when finding the gutter, so neighbouring
        // lines cannot connect a marker to the text in a dense list.
        let cols: Vec<_> = (x0..x1)
            .map(|x| {
                u8::from(
                    ((cy - h * 5 / 4).max(area.y)..(cy + h * 5 / 4 + 1).min(area.bottom()))
                        .any(|y| active(x, y)),
                )
            })
            .collect();
        let parts = spans(&cols, 0);
        for pair in parts.windows(2) {
            let left = x0 + pair[0].start as i32;
            let right = x0 + pair[0].end as i32;
            let w = right - left;
            let next = x0 + pair[1].start as i32;
            let gap = next - right;
            if w < 3
                || w > 9 * h
                || gap < 4.max((h + 1) / 2)
                || gap > h * 4
                || left > core.x + h / 2
                || next < core.x - h
                || next > core.right() - h
            {
                continue;
            }
            let rows: Vec<_> = (area.y..area.bottom())
                .map(|y| u8::from((left..right).any(|x| active(x, y))))
                .collect();
            let bands = spans(&rows, 1);
            let Some(band) = bands.iter().find(|b| b.contains(&((cy - area.y) as usize))) else {
                continue;
            };
            let y0 = band.start as i32 + area.y;
            let y1 = band.end as i32 + area.y;
            let bh = y1 - y0;
            if bh < 3 {
                continue;
            }
            let visible = Rect::new(left, y0, w, bh);
            let filled = (y0..y1)
                .map(|y| (left..right).filter(|&x| active(x, y)).count())
                .sum::<usize>() as i32;
            let dense = filled * 100 >= visible.area() * 68;
            let square = w * 10 >= bh * 7 && w * 7 <= bh * 10;
            let centered = (y0 + y1 - 2 * cy).abs() <= h.max(4);
            let min_border = |(a, b): (i32, i32), count: i32| a.min(b) * 100 >= count * 50;
            let along_y = |x| (y0..y1).filter(|&y| active(x, y)).count() as i32;
            let along_x = |y| (left..right).filter(|&x| active(x, y)).count() as i32;
            let outlined = min_border((along_y(left), along_y(right - 1)), bh)
                && min_border((along_x(y0), along_x(y1 - 1)), w);
            let large_block =
                w >= h * 3 && bh >= h * 2 && dense && (y0 == area.y || y1 == area.bottom());
            let small = bh * 3 <= h * 4 && dense;
            if !large_block
                && !(square && centered && (small || outlined || (dense && w * 10 >= bh * 9)))
            {
                continue;
            }
            if !large_block && !small && w * 10 < bh * 8 {
                continue;
            }
            let background_dist = (left..right)
                .map(|x| distance(rgb.get_pixel(x as u32, cy as u32).0, colour))
                .max()
                .unwrap_or(0);
            if background_dist < 14 {
                continue;
            }
            // A ClearType stem can also look rectangular. Unlike a filled badge,
            // checkbox or list dot, its boundary contains a large number of RGB
            // subpixel fringes that do not lie on a single foreground/background ramp.
            let pixels = || {
                indices(visible, width)
                    .map(|id| {
                        let p = id * 3;
                        let rgb: Color = rgb.as_raw()[p..p + 3].try_into().unwrap();
                        rgb
                    })
                    .filter(|p| *p != colour)
            };
            let strongest = pixels()
                .max_by_key(|p| super::squared(*p, colour))
                .unwrap_or(colour);
            let vector = |p: Color| {
                std::array::from_fn::<_, 3, _>(|k| i64::from(p[k]) - i64::from(colour[k]))
            };
            let fringe_count = |shade| {
                let v = vector(shade);
                let len = i64::from(super::squared(shade, colour));
                pixels()
                    .filter(|&p| {
                        let dot = vector(p)
                            .into_iter()
                            .zip(v)
                            .map(|(a, b)| a * b)
                            .sum::<i64>();
                        (i64::from(super::squared(p, colour)) - 100) * len > dot * dot
                    })
                    .count() as i32
            };
            if fringe_count(strongest) * 10 > filled * 3 {
                // A checked outline has a second colour in its centre.
                let (mode, ratio) = dominant(pixels());
                if !outlined || ratio < 0.12 || fringe_count(mode) * 10 > filled * 3 {
                    continue;
                }
            }
            protect.push(if large_block {
                visible.pad(1, 0).intersect(bounds)
            } else {
                visible
            });
        }
    }
    for r in protect {
        for id in indices(r, width) {
            grid.as_mut()[id] = 255
        }
    }
}

fn subline(l: &Line, r: Rect) -> Line {
    let local = r.shifted(-l.ink.x, -l.ink.y);
    let cut = (
        local.x as u32,
        local.y as u32,
        local.w as u32,
        local.h as u32,
    );
    Line {
        ink: r,
        zone: l.zone,
        bg: l.bg,
        fg: l.fg,
        erase: image::imageops::crop_imm(&l.erase, cut.0, cut.1, cut.2, cut.3).to_image(),
        fill: image::imageops::crop_imm(&l.fill, cut.0, cut.1, cut.2, cut.3).to_image(),
        ..Line::default()
    }
}

fn split(l: &Line, vertical: bool) -> Vec<Rect> {
    let r = l.ink;
    let (along, across) = if vertical { (r.h, r.w) } else { (r.w, r.h) };
    if along * 2 < across * 3 || along < 12 {
        return vec![r];
    }
    let mut projection = vec![0; along as usize];
    let mut top = vec![across; along as usize];
    let mut bottom = vec![0; along as usize];
    for (x, y, m) in l.erase.enumerate_pixels() {
        if m[0] == 0 {
            continue;
        }
        let (i, j) = if vertical { (y, x) } else { (x, y) };
        projection[i as usize] = 1;
        top[i as usize] = top[i as usize].min(j as i32);
        bottom[i as usize] = bottom[i as usize].max(j as i32 + 1);
    }
    let gap = if vertical {
        (r.w / 3).max(3)
    } else {
        r.h.max(6)
    };
    let mut out: Vec<Rect> = Vec::new();
    for b in spans(&projection, gap as usize) {
        let a = *top[b.clone()].iter().min().unwrap();
        let z = *bottom[b.clone()].iter().max().unwrap();
        let x = b.start as i32;
        let w = b.len() as i32;
        if vertical {
            if z - a < 2 {
                return vec![r];
            }
            let b = Rect::new(r.x + a, r.y + x, z - a, w);
            if let Some(last) = out.last_mut()
                && (w < 4 || last.h < 4)
                && last.union(b).h * 10 <= r.w * 11
            {
                *last = last.union(b);
            } else {
                out.push(b)
            }
        } else {
            if w < 2 || z - a < 3 {
                return vec![r];
            }
            out.push(Rect::new(r.x + x, r.y + a, w, z - a));
        }
    }
    out
}

/// A detector may see several stacked single-character labels as one vertical
/// word, or merge the first two fields in a table. Separate at blank gutters
/// before OCR, retaining the exact pixel mask in each resulting rectangle.
pub(super) fn split_runs(lines: Vec<Line>) -> Vec<Line> {
    let mut out: Vec<Line> = vec![];
    let layout = lines.iter().map(|l| l.ink).collect::<Vec<_>>();
    for l in lines {
        let vertical = l.ink.h > l.ink.w;
        let parts = split(&l, vertical);
        if parts.len() < 2 {
            out.push(l);
            continue;
        }
        if !vertical
            && !parts.windows(2).all(|pair| {
                let (a, b) = (pair[0], pair[1]);
                let x = (a.right() + b.x) / 2;
                b.x - a.right() > 2 * l.ink.h
                    || layout
                        .iter()
                        .any(|q| *q != l.ink && (q.x - b.x).abs() <= 2 && q.x > x)
            })
        {
            out.push(l);
            continue;
        }
        for r in parts {
            out.push(subline(&l, r))
        }
    }
    out
}

/// A single horizontal stroke has no recognisable interior and may never
/// form a detector core. Require an empty slot in a regular column of labels.
/// The provisional character must still be confirmed by native peer matching.
pub(super) fn recover_flat_labels(
    rgb: &RgbImage,
    grid: &GrayImage,
    frames: &[Rect],
    lines: &mut Vec<Line>,
) {
    if lines.len() < 3 {
        return;
    }
    let bounds = Rect::image(rgb);
    let mut candidates = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if line.ink.h < 5 {
            continue;
        }
        let (x, y) = (line.ink.x, line.ink.center().1);
        let near = |other: &&Line| {
            let distance = (other.ink.center().1 - y).abs();
            other.ink.h >= 5
                && other.bg == line.bg
                && (other.ink.x - x).abs() <= 4.max(line.ink.h / 3)
                && distance >= line.ink.h
        };
        let Some(prev) = lines[..i].iter().rev().take(48).find(near) else {
            continue;
        };
        let Some(next) = lines[i + 1..].iter().take(48).find(near) else {
            continue;
        };
        let before = y - prev.ink.center().1;
        let after = next.ink.center().1 - y;
        let stride = before.min(after);
        if (before.max(after) - stride * 2).abs() > 3.max(stride / 8) {
            continue;
        }
        let expected = if before > after {
            y - before / 2
        } else {
            y + after / 2
        };
        let em = line.ink.h.max(prev.ink.h.min(next.ink.h));
        if !(6..=100).contains(&em) || stride > 5 * em {
            continue;
        }
        let radius = (stride / 3).min(em / 2).max(3);
        let area =
            Rect::new(x - em / 2, expected - radius, em * 3, 2 * radius + 1).intersect(bounds);
        if area.w < 5 || area.h < 3 {
            continue;
        }
        let Some(mut candidate) = super::tighten(rgb, area, grid, area, true) else {
            continue;
        };
        let ink = candidate.ink;
        if !(1..=3).contains(&ink.h)
            || !(em * 6..=em * 17).contains(&(ink.w * 10))
            || (ink.x - x).abs() > 4.max(em / 3)
            || candidate.bg != line.bg
            || distance(candidate.fg, line.fg) > 65
            || (ink.center().1 - expected).abs() > radius / 2 + 1
        {
            continue;
        }
        candidate.zone = cell(ink, frames, bounds);
        candidate.manual = false;
        candidate.reading.text = "一".to_owned();
        candidate.tune.enabled = false;
        candidates.push(candidate);
    }
    if candidates.is_empty() {
        return;
    }
    for label in candidates {
        if let Some(existing) = lines
            .iter_mut()
            .find(|l| l.ink.intersect(label.ink).area() > 0)
        {
            if existing.ink == label.ink {
                existing.reading = label.reading;
                existing.tune.enabled = false;
            }
        } else {
            lines.push(label)
        }
    }
    super::reading_order(lines);
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Luma, Rgb};

    #[test]
    fn a_late_latin_core_joins_both_halves_without_the_status_icon() {
        let img = image::load_from_memory(include_bytes!("../tests/fresh/station.png"))
            .unwrap()
            .into_rgb8();
        let grid = GrayImage::new(img.width(), img.height());
        // Detector cores from the compact model: Chinese suffix, prefix,
        // Latin word and checkmark. Test ordering independently of ONNX.
        let parts = [
            Rect::new(169, 22, 60, 10),
            Rect::new(24, 23, 62, 9),
            Rect::new(100, 24, 57, 9),
            Rect::new(386, 24, 11, 7),
        ]
        .map(|core| super::super::tighten(&img, core, &grid, Rect::image(&img), false).unwrap());
        for order in [[0, 1, 2, 3], [1, 0, 3, 2], [2, 1, 0, 3], [3, 2, 0, 1]] {
            let mut lines = vec![];
            for i in order {
                if !join_fragments(&mut lines, &parts[i]) {
                    lines.push(parts[i].clone());
                }
            }
            lines.sort_by_key(|l| l.ink.x);
            assert_eq!(lines.len(), 2);
            let row = &lines[0];
            assert_eq!(row.ink, Rect::new(21, 19, 212, 18));
            assert_eq!(lines[1].ink, parts[3].ink);
            for part in &parts[..3] {
                for (x, y, ink) in part.erase.enumerate_pixels() {
                    if ink[0] != 0 {
                        let local = (
                            (part.ink.x - row.ink.x) as u32 + x,
                            (part.ink.y - row.ink.y) as u32 + y,
                        );
                        assert_eq!(row.erase[local], *ink);
                    }
                }
            }
        }
    }

    #[test]
    fn boxes_sharing_only_whitespace_or_different_cells_stay_separate() {
        let mut left = Line {
            ink: Rect::new(0, 0, 24, 12),
            zone: Rect::new(0, 0, 40, 12),
            erase: GrayImage::from_fn(24, 12, |x, _| Luma([if x < 14 { 255 } else { 0 }])),
            fill: RgbImage::new(24, 12),
            ..Default::default()
        };
        let mut right = left.clone();
        right.ink.x = 15;
        assert!(!join(&mut left, &right));
        left.erase[(17, 5)] = Luma([255]);
        right.zone.x = 15;
        assert!(!join(&mut left, &right));
    }

    #[test]
    fn isolated_horizontal_stroke_requires_a_missing_slot_and_matching_ink() {
        let bounds = Rect::new(0, 0, 140, 120);
        let original = [16, 44, 100].map(|y| Line {
            ink: Rect::new(12, y - 6, 36, 12),
            zone: bounds,
            bg: [255; 3],
            fg: [35; 3],
            ..Default::default()
        });
        let grid = GrayImage::new(140, 120);
        for (width, level, expected) in [(13, 35, 4), (98, 35, 3), (13, 212, 3)] {
            let image = RgbImage::from_fn(140, 120, |x, y| {
                Rgb(if y == 72 && (12..12 + width).contains(&x) {
                    [level; 3]
                } else {
                    [255; 3]
                })
            });
            let mut lines = original.to_vec();
            recover_flat_labels(&image, &grid, &[], &mut lines);
            assert_eq!(lines.len(), expected);
            if expected == 4 {
                assert_eq!(lines[2].ink, Rect::new(12, 72, 13, 1));
                assert_eq!(lines[2].reading.text, "一");
                assert!(!lines[2].tune.enabled);
            }
        }
    }

    #[test]
    fn vertically_stacked_short_labels_keep_all_ink() {
        let bounds = Rect::new(0, 0, 150, 240);
        let line = Line {
            ink: Rect::new(15, 27, 16, 53),
            zone: bounds,
            erase: GrayImage::from_fn(16, 53, |x, y| {
                Luma([if !(13..40).contains(&y) && x >= (y / 40) * 2 {
                    255
                } else {
                    0
                }])
            }),
            fill: RgbImage::from_pixel(16, 53, Rgb([253; 3])),
            ..Default::default()
        };
        let result = split_runs(vec![line]);
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].ink, Rect::new(15, 27, 16, 13));
        assert_eq!(result[1].ink, Rect::new(17, 67, 14, 13));
        for l in result {
            assert_eq!(l.fill.dimensions(), l.erase.dimensions());
            assert!(l.erase.pixels().all(|p| p[0] != 0));
        }
    }

    #[test]
    fn gutter_separator_requires_independent_column_evidence() {
        let line = Line {
            ink: Rect::new(12, 18, 135, 13),
            zone: Rect::new(0, 0, 160, 100),
            erase: GrayImage::from_fn(135, 13, |x, _| {
                Luma([if (12..29).contains(&x) { 0 } else { 255 }])
            }),
            fill: RgbImage::from_pixel(135, 13, Rgb([255; 3])),
            ..Default::default()
        };
        assert_eq!(split_runs(vec![line.clone()]).len(), 1);
        let neighbour = Line {
            ink: Rect::new(41, 56, 106, 13),
            ..Default::default()
        };
        let split = split_runs(vec![line, neighbour]);
        assert_eq!(split[0].ink, Rect::new(12, 18, 12, 13));
        assert_eq!(split[1].ink, Rect::new(41, 18, 106, 13));
    }

    #[test]
    fn icons_are_protected_but_clear_type_letters_are_not() {
        let w = 212;
        let h = 38;
        let icon = Rect::new(8, 11, 16, 16);
        let b = Rect::new(32, 12, 142, 14);
        let detector = Rect::new(11, 15, 159, 8);
        for kind in 0..3 {
            let im = RgbImage::from_fn(w, h, |x, y| {
                let on_edge = x == 8 || x == 23 || y == 11 || y == 26;
                let v = if icon.contains(x as i32, y as i32) && (kind != 0 || on_edge) {
                    if kind == 2 && (x + y) % 2 == 0 {
                        [150, 60, 22]
                    } else {
                        [20, 90, 210]
                    }
                } else if b.contains(x as i32, y as i32) && x % 2 == 0 {
                    [20; 3]
                } else {
                    [255; 3]
                };
                Rgb(v)
            });
            let mut mask = GrayImage::new(w, h);
            protect_markers(&im, &[detector], &[], &mut mask);
            assert_eq!(mask.get_pixel(9, 12)[0], if kind == 2 { 0 } else { 255 });
            assert!(indices(b, w as usize).all(|i| mask.as_raw()[i] == 0));
        }
    }

    #[test]
    fn trimmed_cell_separators_survive_without_horizontal_rules() {
        let image = RgbImage::from_fn(180, 17, |x, _| {
            Rgb(if x == 24 || x == 113 {
                [221; 3]
            } else {
                [252; 3]
            })
        });
        let mut grid = GrayImage::new(180, 17);
        let cells = cropped_cells(
            &image,
            &[
                Rect::new(10, 5, 6, 8),
                Rect::new(32, 5, 63, 8),
                Rect::new(119, 5, 44, 8),
            ],
            &mut grid,
        );
        assert_eq!(
            cells,
            vec![
                Rect::new(0, 0, 24, 17),
                Rect::new(25, 0, 88, 17),
                Rect::new(114, 0, 66, 17)
            ]
        );
        assert_eq!(grid.as_raw().iter().filter(|&&x| x != 0).count(), 34);
    }
}
