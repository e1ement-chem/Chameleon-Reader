//! Reserve artwork outside fitted text before expanding a line. A checkbox
//! can have a white center, so protect its entire extent, not just dark ink.
use crate::model::{Line, Rect};
use image::{GrayImage, RgbImage};

/// Navigation glyphs can get almost perfect OCR confidence, even when a
/// bookmark outline reads as a character. Require a matching, substantially
/// wider label, horizontal separation, and column evidence for ambiguous ink.
pub(crate) fn artwork(lines: &mut Vec<Line>, grid: &mut GrayImage) {
    let mut icons = vec![];
    for (i, l) in lines.iter().enumerate() {
        let r = l.ink;
        if l.manual
            || r.h < 5
            || r.w < 4
            || r.w > r.h * 2
            || r.h > r.w * 3
            || l.text().chars().count() != 1
        {
            continue;
        }
        let Some(j) = lines
            .iter()
            .enumerate()
            .filter(|(j, label)| {
                let b = label.ink;
                let gap = (r.x - b.right()).max(b.x - r.right());
                *j != i
                    && b.w > 3 * b.h
                    && label.text().chars().count() >= 3
                    && (r.center().1 - b.center().1).abs() <= b.h.max(r.h) / 3
                    && gap >= b.h / 2
                    && r.h <= b.h * 2
                    && b.h <= 3 * r.h
            })
            .min_by_key(|(_, label)| (label.ink.center().0 - r.center().0).abs())
            .map(|(j, _)| j)
        else {
            continue;
        };
        let symbol = l
            .text()
            .chars()
            .all(|c| !c.is_alphanumeric() && !"%$¥#@.,，。:：、".contains(c));
        icons.push((i, j, symbol));
    }
    let mut keep = vec![true; lines.len()];
    for &(i, j, symbol) in &icons {
        let r = lines[i].ink;
        let in_column = icons.iter().any(|&(k, _, mark)| {
            let other = lines[k].ink;
            k != i
                && mark
                && (r.center().0 - other.center().0).abs() <= 4.max(r.w / 3)
                && (0..3).all(|c| lines[k].fg[c].abs_diff(lines[i].fg[c]) < 50)
        });
        if !(symbol && (lines[i].fit.exact < 0.985 || in_column)
            || in_column && lines[i].fit.exact < 0.94)
        {
            continue;
        }
        keep[i] = false;
        for y in r.y..r.bottom() {
            for x in r.x..r.right() {
                grid.get_pixel_mut(x as u32, y as u32)[0] = 255;
            }
        }
        // Release only the artificial halfway partition made by the detector.
        // A real cell boundary or another text region still wins.
        let text = &mut lines[j];
        if text.ink.right() <= r.x && text.zone.right() == (text.ink.right() + r.x) / 2 {
            text.zone.w = r.x - text.zone.x;
        }
    }
    let mut next = keep.into_iter();
    lines.retain(|_| next.next().unwrap_or(true));
}

pub(crate) fn reserve(src: &RgbImage, grid: &mut GrayImage, lines: &mut [Line]) {
    let bounds = Rect::image(src);
    for l in lines {
        let ink = l.ink;
        if l.manual || ink.h < 4 {
            continue;
        }
        // Decorative symbols misread as one very unreliable character should
        // start unchecked. The editor can still explicitly enable them.
        let uncertain = l.fit.exact < 0.60 && (l.reading.score < 0.78 || l.fit.similarity < 0.86);
        let symbol = l.text().chars().all(|c| !c.is_alphanumeric());
        if l.text().chars().count() <= 2
            && ink.w < 3 * ink.h
            && (uncertain || (symbol && l.fit.exact < 0.4))
        {
            l.tune.enabled = false;
        }
        if l.fill.pixels().any(|p| p.0 != l.bg) {
            continue;
        }
        let band = Rect::new(l.zone.x, ink.y - 2, l.zone.w, ink.h + 4)
            .intersect(l.zone)
            .intersect(bounds);
        let foreground = |x: i32, y: i32| {
            let c = src.get_pixel(x as u32, y as u32);
            (0..3).any(|i| c[i].abs_diff(l.bg[i]) > 14)
        };
        let mut x = band.x;
        while x < band.right() {
            if (ink.x..ink.right()).contains(&x) {
                x = ink.right();
                continue;
            }
            if !(band.y..band.bottom()).any(|y| foreground(x, y)) {
                x += 1;
                continue;
            }
            let left = x;
            let mut top = band.bottom();
            let mut bottom = band.y;
            let mut count = 0;
            while x < band.right() && !(ink.x..ink.right()).contains(&x) {
                let mut any = false;
                for y in band.y..band.bottom() {
                    if foreground(x, y) {
                        count += 1;
                        top = top.min(y);
                        bottom = bottom.max(y + 1);
                        any = true
                    }
                }
                if !any {
                    break;
                }
                x += 1;
            }
            if count < 4 || bottom - top < 2 {
                continue;
            }
            let obstacle = Rect::new(left, top, x - left, bottom - top);
            for y in top..bottom {
                for col in left..x {
                    grid.get_pixel_mut(col as u32, y as u32)[0] = 255
                }
            }
            if obstacle.x >= ink.right() && obstacle.x < l.zone.right() {
                // Word paragraph marks can begin inside the last glyph's
                // advance. Reserve visible pixels but retain trailing metrics.
                let stop = obstacle.x.max((l.fit.x + l.fit.advance).ceil() as i32);
                l.zone.w = stop.min(l.zone.right()) - l.zone.x;
            } else if obstacle.right() <= ink.x && obstacle.right() > l.zone.x {
                l.zone.w = l.zone.right() - obstacle.right();
                l.zone.x = obstacle.right();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;
    #[test]
    fn extended_caption_stops_at_icon_and_reserves_its_hollow_center() {
        let mut src = RgbImage::from_pixel(140, 35, Rgb([255; 3]));
        for x in 93..107 {
            for y in 10..24 {
                if x == 93 || x == 106 || y == 10 || y == 23 {
                    src.put_pixel(x, y, Rgb([30, 120, 170]))
                }
            }
        }
        let mut grid = GrayImage::new(140, 35);
        let mut l = Line {
            ink: Rect::new(5, 10, 60, 14),
            zone: Rect::image(&src),
            bg: [255; 3],
            ..Default::default()
        };
        reserve(&src, &mut grid, std::slice::from_mut(&mut l));
        assert_eq!(l.zone.right(), 93);
        assert_eq!(grid.get_pixel(100, 16)[0], 255);
    }
}
