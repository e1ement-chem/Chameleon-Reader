//! Guard the pen trajectory of replacement text. An OCR pen may be correct
//! for a compressed comma but too narrow for the Han glyph replacing it.
use crate::{
    model::Face,
    raster::{self, phase_at},
};

#[derive(Clone, Copy)]
pub(super) struct Cell<'a> {
    pub ch: char,
    pub face: &'a Face,
    pub scale: f64,
}
impl Cell<'_> {
    fn ideograph(self) -> bool {
        matches!(self.ch as u32, 0x3400..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x323af)
    }
    // Measure the solid part of the rendered glyph. Two faint antialiasing
    // fringes may legitimately share a column; stem cores should not.
    pub(super) fn core(self, x: f64) -> Option<(i32, i32)> {
        let (origin, phase) = phase_at(x, self.face.subpixel() || self.scale != 1.);
        let tile = raster::at_width(self.face, self.ch as u32, phase, self.scale as f32);
        let mut left = tile.w();
        let mut right = 0;
        for (dx, _, p) in tile.mask.enumerate_pixels() {
            if p[0] as u16 + 2 * p[1] as u16 + p[2] as u16 >= 4 * 100 {
                left = left.min(dx as i32);
                right = right.max(dx as i32 + 1);
            }
        }
        (left < right).then_some((origin + tile.left + left, origin + tile.left + right))
    }

    // A validated, slightly condensed browser grid may be narrower than
    // an integer raster strike. Keep that grid only if both solid glyph
    // outlines fit. The general guard still handles accidental overlaps.
    pub(super) fn fits_grid(self, prev: Self, pen: f64, candidate: f64) -> bool {
        let width = prev.face.size * prev.scale;
        let gap = candidate - pen;
        if !self.ideograph() || !prev.ideograph() || gap < 0.90 * width {
            return false;
        }
        if gap >= width - (width * 0.04).max(0.55) {
            return true;
        }
        // Overlapping bounding boxes can contain disjoint strokes at
        // different heights. Inspect only the physical intersection.
        let tile = |cell: Self, x: f64| {
            let (origin, phase) = phase_at(x, cell.face.subpixel() || cell.scale != 1.);
            let g = raster::at_width(cell.face, cell.ch as u32, phase, cell.scale as f32);
            let box_ = crate::model::Rect::new(origin + g.left, g.top, g.w(), g.h());
            (g, box_)
        };
        let (a, u) = tile(prev, pen);
        let (b, v) = tile(self, candidate);
        if !a.present || !b.present {
            return false;
        }
        let overlap = u.intersect(v);
        let solid =
            |p: &image::Rgb<u8>| u16::from(p[0]) + 2 * u16::from(p[1]) + u16::from(p[2]) >= 4 * 128;
        for y in overlap.y..overlap.bottom() {
            for x in overlap.x..overlap.right() {
                if solid(a.mask.get_pixel((x - u.x) as u32, (y - u.y) as u32))
                    && solid(b.mask.get_pixel((x - v.x) as u32, (y - v.y) as u32))
                {
                    return false;
                }
            }
        }
        true
    }
    pub fn safe_after(
        self,
        prev: Self,
        pen: f64,
        candidate: f64,
        snap: impl Fn(f64) -> f64,
    ) -> f64 {
        if !(prev.ideograph() || self.ideograph())
            || self.ch.is_whitespace()
            || prev.ch.is_whitespace()
        {
            return candidate;
        }
        let em = prev.face.size * prev.scale;
        let width = if prev.ideograph() {
            em
        } else {
            raster::glyph(prev.face, prev.ch, 0.).advance * prev.scale
        };
        // Preserve measured tracking, kerning and fractional pens at normal
        // pitch. Only ambiguous, undersized advances need a glyph lookup.
        let gap = snap(candidate) - pen;
        if gap >= width - (width * 0.04).max(0.55) {
            return candidate;
        }
        let mut x = candidate;
        if prev.ideograph() && self.ideograph() {
            // Retain a narrow intentional adjustment but never compress the
            // column twice because the original punctuation used a half cell.
            x = x.max(pen + em - (0.04 * em).min(0.7));
        }
        if let Some((_, right)) = prev.core(pen) {
            for _ in 0..3 {
                let Some((left, _)) = self.core(snap(x)) else {
                    break;
                };
                if right <= left {
                    break;
                }
                x += (right - left) as f64;
            }
        }
        x
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn condensed_grid_distinguishes_stems_from_antialiasing() {
        let face = Face::new("Microsoft YaHei", 23., 400, 12);
        let glyph = |ch| Cell {
            ch,
            face: &face,
            scale: 1.,
        };
        let a = glyph('夜');
        let b = glyph('风');
        assert!(!b.fits_grid(a, 20., 23.));
        assert!(b.fits_grid(a, 20., 43.));
        // There are sub-pixel phases at which the two raster boxes
        // intersect but disjoint strokes leave room for the next glyph.
        assert!((0..4).any(|q| b.fits_grid(a, 20. + q as f64 / 4., 42. + q as f64 / 4.)));
    }
    #[test]
    fn compressed_slots_cannot_capture_the_next_glyph() {
        let f = Face::new("Microsoft YaHei", 17., 400, 12);
        for scale in [0.5, 1., 1.6] {
            let a = Cell {
                ch: '国',
                face: &f,
                scale,
            };
            let b = Cell {
                ch: '围',
                face: &f,
                scale: 1.,
            };
            for phase in [0., 0.25, 0.5, 0.75] {
                let x = 8. + phase;
                let safe = b.safe_after(a, x, x + 3., |p| (p * 4.).round() / 4.);
                assert!(safe - x >= 16.25 * scale);
                assert!(a.core(x).unwrap().1 <= b.core((safe * 4.).round() / 4.).unwrap().0);
                let normal = x + 17.25 * scale;
                assert_eq!(b.safe_after(a, x, normal, |p| p), normal);
            }
        }
    }
}

#[cfg(test)]
#[test]
fn a_spurious_narrow_pen_reflows_the_row_without_losing_a_scalar() {
    use crate::{
        model::*,
        pixels::linear_lut,
        reader::{Mode, Reader, render},
        reading::Reading as Options,
    };
    use image::{GrayImage, Rgb, RgbImage};
    let mut doc = Document {
        source: RgbImage::from_pixel(164, 96, Rgb([255; 3])),
        grid: GrayImage::new(164, 96),
        ..Default::default()
    };
    for y in [0, 32, 64] {
        let mut l = Line {
            zone: Rect::new(0, y, 164, 32),
            ink: Rect::new(3, y + 3, 145, 20),
            bg: [255; 3],
            fit: Fit {
                face: Face::new("Microsoft YaHei", 17., 400, 12),
                positions: vec![3., 20., 37., 37., 44., 60., 77., 94., 111., 122.],
                baseline: y + 24,
                x: 3.,
                advance: 137.,
                subpixel: true,
                lut: linear_lut([255; 3], [31; 3]),
                ..Default::default()
            },
            ..Default::default()
        };
        l.reading.text = "甲乙丙丁戊己庚辛壬癸".into();
        doc.lines.push(l);
    }
    let reader = Reader::new("田国田国田国田国田国田国田国田国田国田国田国", false);
    let opts = Options::default();
    let page = opts.page(&reader, &doc, 0);
    assert!(
        page.rows
            .iter()
            .all(|r| r.positions.windows(2).all(|p| p[1] - p[0] >= 16.))
    );
    assert_eq!(
        page.rows
            .iter()
            .map(|r| r.text.as_str())
            .collect::<String>(),
        reader.text.iter().collect::<String>()
    );
    let old = Options {
        adaptive_text: false,
        ..opts
    }
    .page(&reader, &doc, 0);
    assert!(old.rows[0].positions.windows(2).any(|p| p[1] - p[0] < 10.));
    assert_eq!(
        render(&doc, &page, Mode::Proof),
        render(&doc, &old, Mode::Proof)
    );
}

#[cfg(test)]
#[test]
fn right_alignment_respects_a_fixed_inline_icon() {
    use crate::{
        model::*,
        reader::{Page, Reader},
        reading::Reading as Options,
    };
    let line = Line {
        zone: Rect::new(0, 0, 280, 32),
        ink: Rect::new(3, 2, 220, 23),
        fit: Fit {
            face: Face::new("Microsoft YaHei", 17., 400, 12),
            positions: vec![4., 21., 38., 55., 100., 117., 134., 151.],
            x: 4.,
            baseline: 21,
            advance: 168.,
            ..Default::default()
        },
        reading: Reading {
            text: "其他文章应该保留".into(),
            ..Default::default()
        },
        icons: vec![InlineIcon {
            at: 4,
            rect: Rect::new(77, 6, 16, 16),
        }],
        tune: Tuning {
            width: 224,
            align: Align::Right,
            ..Tuning::default()
        },
        ..Default::default()
    };
    let doc = Document {
        lines: vec![line],
        ..Default::default()
    };
    let text = Reader::new("相邻文字排成一行", false);
    let Page { rows, .. } = Options::default().page(&text, &doc, 0);
    assert_eq!(rows[0].positions.len(), 8);
    assert!(
        rows[0]
            .positions
            .iter()
            .all(|&x| x + 17. <= 77. || x >= 93.)
    );
}

#[cfg(test)]
#[test]
fn inset_punctuation_cannot_crop_a_replacement_or_hide_the_next_scalar() {
    use crate::{model::*, reader::Reader, reading::Reading as Options};
    // A source starting with an opening quote has its ink to the right
    // of the pen. A capture cropped close to that quote can clip a Han
    // glyph placed at the same pen even though the original was intact.
    let mut doc = Document::default();
    for y in [0, 30] {
        doc.lines.push(Line {
            zone: Rect::new(9, y, 65, 30),
            ink: Rect::new(10, y + 4, 62, 18),
            fit: Fit {
                face: Face::new("Microsoft YaHei", 17., 400, 12),
                x: 5.,
                positions: vec![5., 22., 39., 56.],
                baseline: y + 22,
                advance: 68.,
                subpixel: true,
                ..Default::default()
            },
            reading: Reading {
                text: "「山水」".to_owned(),
                ..Default::default()
            },
            ..Default::default()
        });
    }
    let cfg = Options::default();
    let book = Reader::new("国围田图回国", false);
    let page = cfg.page(&book, &doc, 0);
    assert_eq!(page.end, book.text.len());
    assert_eq!(page.rows[0].text, "国围田");
    assert_eq!(page.rows[1].text, "图回国");
    for (row, l) in page.rows.iter().zip(&doc.lines) {
        for (&pos, ch) in row.positions.iter().zip(row.text.chars()) {
            let (left, right) = Cell {
                ch,
                face: &l.fit.face,
                scale: 1.,
            }
            .core(pos)
            .unwrap();
            assert!(left >= l.zone.x && right <= l.zone.right());
        }
    }
    let mut manual = doc.clone();
    manual.lines[0].tune.dx = 8;
    let page = cfg.page(&book, &manual, 0);
    assert_eq!(page.rows[0].positions[0], 13.);
}
