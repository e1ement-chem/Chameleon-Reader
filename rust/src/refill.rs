//! Evaluate OCR → replacement layout → rasterization with the original
//! characters. No book data or screenshots are stored in the score cache.
use crate::{
    model::{Document, Rect, Tuning},
    reader::{self, Mode, Page, Quality},
};
use image::{Rgb, RgbImage};

#[derive(Clone, Copy, Debug, Default, serde::Serialize)]
pub struct Stats {
    pub rows: usize,
    pub clipped: usize,
    pub skipped: usize,
    pub ink: usize,
    pub changed: usize,
}
impl Stats {
    pub fn rate(self) -> Option<f64> {
        (self.ink > 0).then(|| self.changed as f64 / self.ink as f64)
    }
}

pub fn check(doc: &Document, measured: bool, highlight: bool) -> (Stats, RgbImage) {
    let page = reader::refill_original(doc, measured);
    let mut image = reader::render_with_quality(doc, &page, Mode::Replace, Quality::Match);
    let stats = compare(doc, &page, &mut image, highlight);
    (stats, image)
}

// The union contains original ink plus every changed pixel, including
// strokes that extend beyond the original boxes. Paper cannot dilute it.
// A one-bit mask also deduplicates intersecting boxes and explicit cutouts.
pub fn compare(doc: &Document, page: &Page, rendered: &mut RgbImage, highlight: bool) -> Stats {
    let mut stats = Stats::default();
    let bounds = Rect::image(&doc.source);
    assert_eq!(doc.source.dimensions(), rendered.dimensions());
    let mut ink = vec![0u64; (doc.source.len() / 3).div_ceil(64)];
    let at = |x: i32, y: i32| y as usize * bounds.w as usize + x as usize;
    let mut mark = |x: i32, y: i32| {
        if bounds.contains(x, y) {
            let idx = at(x, y);
            ink[idx / 64] |= 1 << (idx % 64);
        }
    };
    for (i, line) in doc.lines.iter().enumerate() {
        if !line.tune.enabled || line.text().is_empty() {
            continue;
        }
        let Some(row) = page.rows.get(i).filter(|r| !r.keep) else {
            stats.skipped += 1;
            continue;
        };
        stats.rows += 1;
        if row.clipped || row.text != line.text() {
            stats.clipped += 1
        }
        for (x, y, p) in line.erase.enumerate_pixels() {
            let (u, v) = (line.ink.x + x as i32, line.ink.y + y as i32);
            if p[0] != 0
                && bounds.contains(u, v)
                && line.fill.get_pixel_checked(x, y) != Some(&doc.source[(u as u32, v as u32)])
            {
                mark(u, v);
            }
        }
        for line in &line.underlines {
            let r = line.rect.intersect(bounds);
            for y in r.y..r.bottom() {
                for x in r.x..r.right() {
                    mark(x, y);
                }
            }
        }
    }
    let mut exclude = |rect: Rect| {
        let r = rect.intersect(bounds);
        for y in r.y..r.bottom() {
            for x in r.x..r.right() {
                let idx = at(x, y);
                ink[idx / 64] &= !(1 << (idx % 64));
            }
        }
    };
    for r in doc.holes.iter().chain(doc.icon_groups.iter().flatten()) {
        exclude(*r)
    }
    for (line, row) in doc.lines.iter().zip(&page.rows) {
        for part in line.tune.segments.iter().filter(|part| part.transparent) {
            exclude(reader::visible_span(line, Some(row), part.start, part.end))
        }
        for icon in line.icons.iter().chain(&row.separators) {
            exclude(icon.rect)
        }
    }
    stats.ink = ink.iter().map(|w| w.count_ones() as usize).sum();
    for (i, (p, q)) in rendered.pixels_mut().zip(doc.source.pixels()).enumerate() {
        if p != q {
            stats.changed += 1;
            if ink[i / 64] & (1 << (i % 64)) == 0 {
                stats.ink += 1
            }
            if highlight {
                *p = Rgb([226, 54, 71]);
            }
        }
    }
    stats
}

#[derive(Default)]
pub struct Cache {
    pub stats: Stats,
    measured: bool,
    tuning: Vec<Tuning>,
    holes: Vec<Rect>,
    icons: Vec<Vec<Rect>>,
}
impl Cache {
    pub fn update(&mut self, doc: &Document, measured: bool, highlight: bool) -> Option<RgbImage> {
        if !highlight
            && self.measured == measured
            && self.holes == doc.holes
            && self.icons == doc.icon_groups
            && self.tuning.iter().eq(doc.lines.iter().map(|l| &l.tune))
        {
            return None;
        }
        let (stats, image) = check(doc, measured, highlight);
        self.stats = stats;
        self.measured = measured;
        self.holes.clone_from(&doc.holes);
        self.icons.clone_from(&doc.icon_groups);
        self.tuning = doc.lines.iter().map(|l| l.tune.clone()).collect();
        highlight.then_some(image)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changed_ink_is_not_diluted_by_paper_or_duplicate_boxes() {
        let mut source = RgbImage::from_pixel(400, 200, Rgb([255; 3]));
        source.put_pixel(30, 12, Rgb([0; 3]));
        source.put_pixel(31, 12, Rgb([20; 3]));
        let grid = image::GrayImage::new(400, 200);
        let line = crate::model::Line {
            ink: Rect::new(30, 12, 2, 1),
            zone: Rect::image(&source),
            erase: image::GrayImage::from_pixel(2, 1, image::Luma([255])),
            fill: RgbImage::from_pixel(2, 1, Rgb([255; 3])),
            reading: crate::model::Reading {
                text: "例".to_owned(),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut doc = Document {
            source,
            grid,
            lines: vec![line.clone(), line],
            ..Default::default()
        };
        let page = Page {
            rows: vec![
                reader::Row {
                    text: "例".into(),
                    ..Default::default()
                };
                2
            ],
            ..Default::default()
        };
        let mut out = doc.source.clone();
        out.put_pixel(35, 11, Rgb([21; 3]));
        let s = compare(&doc, &page, &mut out, false);
        assert_eq!((s.changed, s.ink), (1, 3));
        doc.holes.push(Rect::new(30, 12, 1, 1));
        let s = compare(&doc, &page, &mut out, true);
        assert_eq!((s.changed, s.ink), (1, 2));
        assert_eq!(out[(35, 11)], Rgb([226, 54, 71]));
    }
}
