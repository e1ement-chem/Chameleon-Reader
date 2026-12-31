//! Additional coverage for source glyphs on the physical reading surface.
//! A colour-difference mask alone has holes where old and new glyphs share
//! ink, and around their edges. A small underlying layout shift makes those
//! holes visible. The reference here is always the original measured frame.
use super::{Dib, Presentation, Rect};
use crate::{
    model::{Document, Line},
    reader::{self, Mode, Page},
};
use anyhow::{Result, ensure};
use image::{GrayImage, Luma, RgbImage};
use std::sync::Arc;

#[cfg(test)]
pub(super) mod checks;

// These are three mask operations, not opacity values.
const KEEP: u8 = 0;
const COMPARE: u8 = 128;
const COVER: u8 = 255;
const MARGIN: i32 = 2;

#[test]
fn plain_dib_contains_no_original_pixels_and_preserves_soft_edges() -> Result<()> {
    let mut dib = Dib::compatible(std::ptr::null_mut(), 6, 1)?;
    dib.pixels_mut().fill(0xff77_6644);
    let mask = GrayImage::from_raw(6, 1, vec![0, 1, 128, 255, 255, 0]).unwrap();
    dib.set_ink(&mask, [220, 80, 56], &[Rect::new(4, 0, 1, 1)])?;
    let expected = [
        [0, 0, 0, 0],
        [0, 0, 1, 1],
        [28, 40, 110, 128],
        [56, 80, 220, 255],
        [0, 0, 0, 0],
        [0, 0, 0, 0],
    ];
    for (pixel, bytes) in dib.pixels().iter().zip(expected) {
        assert_eq!(pixel.to_le_bytes(), bytes);
    }
    Ok(())
}

impl Presentation {
    pub fn replacement_guard(doc: &Document, page: &Page, mode: Mode) -> Option<Arc<GrayImage>> {
        Self::replacement_layer(doc, page, mode).0
    }

    /// Explicitly preserved content stays interactive. Grid lines are visual
    /// protection only, so crossing a 1 px rule cannot leak a mouse press.
    pub fn replacement_layer(
        doc: &Document,
        page: &Page,
        mode: Mode,
    ) -> (Option<Arc<GrayImage>>, Vec<Rect>) {
        if mode != Mode::Replace || doc.source.is_empty() {
            let excluded = doc
                .lines
                .iter()
                .filter(|l| !l.tune.enabled)
                .map(|l| l.ink)
                .collect();
            return (None, excluded);
        }
        let mut excluded = Vec::new();
        let (w, h) = doc.source.dimensions();
        let mut guard = None;
        for (i, line) in doc.lines.iter().enumerate() {
            let row = page.rows.get(i);
            if !line.tune.enabled || row.is_none_or(|r| r.keep) {
                excluded.push(line.ink);
                excluded.extend(line.underlines.iter().map(|u| u.rect));
            } else {
                let mask =
                    guard.get_or_insert_with(|| GrayImage::from_pixel(w, h, Luma([COMPARE])));
                add_ink(mask, &doc.source, line);
            }
            excluded.extend(line.icons.iter().map(|icon| icon.rect));
            for segment in line.tune.segments.iter().filter(|s| s.transparent) {
                excluded.push(reader::visible_span(line, row, segment.start, segment.end));
            }
        }
        excluded.extend(
            doc.holes
                .iter()
                .chain(doc.icon_groups.iter().flatten())
                .copied(),
        );
        excluded.extend(
            page.rows
                .iter()
                .flat_map(|r| &r.separators)
                .map(|mark| mark.rect),
        );
        let Some(mut guard) = guard else {
            return (None, excluded);
        };
        // Cutouts have final priority even when two detected zones intersect.
        for r in &excluded {
            retain(&mut guard, *r);
        }
        if doc.grid.dimensions() == (w, h) {
            for (value, &blocked) in guard.as_mut().iter_mut().zip(doc.grid.as_raw()) {
                if blocked != 0 {
                    *value = KEEP
                }
            }
        }
        (Some(Arc::new(guard)), excluded)
    }
}

fn retain(guard: &mut GrayImage, r: Rect) {
    let width = guard.width() as usize;
    let b = r.intersect(Rect::new(0, 0, width as i32, guard.height() as i32));
    if b.area() == 0 {
        return;
    }
    for y in b.y..b.bottom() {
        let i = y as usize * width + b.x as usize;
        guard.as_mut()[i..i + b.w as usize].fill(KEEP);
    }
}

fn add_ink(guard: &mut GrayImage, source: &RgbImage, line: &Line) {
    let b = line.ink;
    if b.w <= 0 || b.h <= 0 || line.erase.dimensions() != (b.w as u32, b.h as u32) {
        return;
    }
    let zone = line.zone.intersect(Rect::image(source));
    if zone.area() == 0 {
        return;
    }
    let has_fill = line.fill.dimensions() == line.erase.dimensions();
    // Work in contiguous runs of physical ink. Never cover the rectangular
    // line box or a gap between words merely because the line is enabled.
    let mut band = |r: Rect| {
        let spread = r.pad(MARGIN, MARGIN).intersect(zone);
        for y in spread.y..spread.bottom() {
            for x in spread.x..spread.right() {
                let pt = (x as u32, y as u32);
                if guard[pt][0] == COVER {
                    continue;
                }
                if !r.contains(x, y) {
                    // Keep an adjacent divider, coloured icon or another
                    // row outside the extension, even before explicit masks.
                    let background = if has_fill {
                        line.fill[(
                            (x - b.x).clamp(0, b.w - 1) as u32,
                            (y - b.y).clamp(0, b.h - 1) as u32,
                        )]
                            .0
                    } else {
                        line.bg
                    };
                    let p = source[pt].0;
                    if (0..3).any(|c| p[c].abs_diff(background[c]) > 4) {
                        continue;
                    }
                }
                guard[pt] = Luma([COVER]);
            }
        }
    };
    for (row, pixels) in line.erase.as_raw().chunks_exact(b.w as usize).enumerate() {
        let mut x = 0;
        while x < pixels.len() {
            if pixels[x] == 0 {
                x += 1;
                continue;
            }
            let start = x;
            while x < pixels.len() && pixels[x] != 0 {
                x += 1
            }
            band(Rect::new(
                b.x + start as i32,
                b.y + row as i32,
                (x - start) as i32,
                1,
            ))
        }
    }
    for u in &line.underlines {
        band(u.rect);
    }
}

impl Dib {
    /// A free-placement page has no original text to erase. Preserve the
    /// glyph alpha in the DIB so even antialias edges blend against the
    /// *current* application, independently of the initial screenshot.
    pub(super) fn set_ink(
        &mut self,
        coverage: &GrayImage,
        color: [u8; 3],
        excluded: &[Rect],
    ) -> Result<()> {
        ensure!(
            coverage.dimensions() == (self.w as u32, self.h as u32),
            "文字范围与阅读区域不一致"
        );
        let [r, g, b] = color;
        for (dst, &a) in self.pixels_mut().iter_mut().zip(coverage.as_raw()) {
            let channel = |v: u8| ((u16::from(v) * u16::from(a) + 127) / 255) as u8;
            *dst = u32::from_le_bytes([channel(b), channel(g), channel(r), a]);
        }
        self.exclude(excluded);
        Ok(())
    }
    pub(super) fn set_layer(
        &mut self,
        rgb: &RgbImage,
        base: Option<&RgbImage>,
        guard: Option<&GrayImage>,
        excluded: &[Rect],
    ) -> Result<()> {
        self.set_rgb(rgb, base)?;
        if let Some(mask) = guard {
            ensure!(
                mask.dimensions() == rgb.dimensions(),
                "原字保护范围与选区不一致"
            );
            for (i, (pixel, &operation)) in
                self.pixels_mut().iter_mut().zip(mask.as_raw()).enumerate()
            {
                match operation {
                    KEEP => *pixel = 0,
                    COVER if *pixel == 0 => {
                        let j = i * 3;
                        let data = rgb.as_raw();
                        *pixel = u32::from_le_bytes([data[j + 2], data[j + 1], data[j], 255]);
                    }
                    _ => {}
                }
            }
        }
        self.exclude(excluded);
        Ok(())
    }
}
