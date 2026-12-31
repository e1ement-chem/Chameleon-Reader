//! Persistent type settings and an OCR-free reading surface. The source
//! is used for the workbench preview only. The native layer receives ink.
use crate::{
    model::{Align, Color, Document, Face, Fit, Line, Rect, Tuning},
    pixels::linear_lut,
    raster, reader, spacing,
};
use image::{GrayImage, RgbImage};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Style {
    pub face: Face,
    pub latin: Option<Face>,
    pub color: Option<Color>,
    pub tracking: f64,
    pub line_gap: i32,
    pub inset: i32,
    pub align: Align,
}
impl Default for Style {
    fn default() -> Self {
        Self {
            face: Face::new(raster::DEFAULT_FONT, 16., 400, 112),
            latin: None,
            color: None,
            tracking: 0.,
            line_gap: 6,
            inset: 6,
            align: Align::Left,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Controls {
    pub style: Style,
    pub sample: Option<(Style, f64)>,
}
impl Controls {
    pub fn score(&self) -> Option<(f64, bool)> {
        self.sample
            .as_ref()
            .map(|(original, value)| (*value, *original == self.style))
    }
    /// The rail and the in-place controls edit the same physical-pixel style.
    pub fn adjust(&mut self, field: u8, up: bool) -> bool {
        let dir = if up { 1 } else { -1 };
        let prior = self.style.clone();
        let s = &mut self.style;
        match field {
            0 => {
                let all = raster::families();
                let len = all.len() as i32;
                let first = all
                    .iter()
                    .position(|(name, _)| *name == s.face.family)
                    .map_or(if up { -1 } else { 0 }, |i| i as i32);
                for n in 1..=len {
                    let (family, _) = &all[(first + dir * n).rem_euclid(len) as usize];
                    if crate::font_index::supports_han_sample(family) {
                        s.face.family.clone_from(family);
                        s.latin = None;
                        break;
                    }
                }
            }
            1 => {
                s.face.size = (s.face.size + f64::from(dir)).clamp(6., 120.);
                if let Some(latin) = &mut s.latin {
                    latin.size =
                        (latin.size * s.face.size / prior.face.size.max(1.)).clamp(6., 120.);
                }
            }
            2 => {
                s.face.weight = (s.face.weight + dir * 100).clamp(100, 900);
                if let Some(latin) = &mut s.latin {
                    latin.weight = s.face.weight;
                }
            }
            3 => s.tracking = (s.tracking + f64::from(dir) * 0.5).clamp(-2., 32.),
            4 => s.line_gap = (s.line_gap + dir).clamp(0, 120),
            _ => return false,
        }
        *s != prior
    }
}

pub fn document(source: RgbImage, style: &Style) -> Document {
    let grid = GrayImage::new(source.width(), source.height());
    let mut doc = Document {
        source,
        grid,
        ..Default::default()
    };
    reflow(&mut doc, style);
    doc
}

pub fn reflow(doc: &mut Document, style: &Style) {
    let bg = doc.source.get_pixel_checked(0, 0).map_or([0; 3], |p| p.0);
    let fg = style.color.unwrap_or_else(|| auto_color(&doc.source));
    doc.lines = slots(Rect::image(&doc.source), style, bg, fg);
}

/// A synthetic line has neither original glyphs nor any RGB fill. Ordinary
/// hand-drawn OCR boxes keep their measured source mask and follow the
/// standard replacement path.
pub(crate) fn is_slot(line: &Line) -> bool {
    line.manual
        && line.fill.is_empty()
        && line.erase.is_empty()
        && line.text().is_empty()
        && line.fit.positions.is_empty()
}

pub(crate) fn script_face<'a>(line: &'a Line, base: &'a Face, c: char) -> &'a Face {
    if (c as u32) <= 0x024f
        && let Some(latin) = &line.tune.latin
    {
        latin
    } else {
        base
    }
}

/// Pick representative body text even when the sample includes a heading,
/// isolated button labels or decoration. Spacing comes only from this sample.
pub fn sample(doc: &Document) -> Option<Style> {
    measure_sample(doc).map(|(style, _)| style)
}

/// The score and the style must refer to the same representative line.
pub fn measure_sample(doc: &Document) -> Option<(Style, f64)> {
    let mut candidates: Vec<_> = doc
        .lines
        .iter()
        .filter(|l| {
            !l.fit.positions.is_empty()
                && l.text().chars().any(char::is_alphanumeric)
                && l.fit.face.size.is_finite()
                && l.fit.face.size >= 5.
                && !matches!(
                    l.review.reason,
                    Some(crate::review::Reason::Artwork | crate::review::Reason::Unrecognized)
                )
        })
        .collect();
    if candidates.is_empty() {
        return None;
    }
    candidates.sort_by(|a, b| a.fit.face.size.total_cmp(&b.fit.face.size));
    let size = candidates[(candidates.len() - 1) / 2].fit.face.size;
    let row = candidates
        .iter()
        .copied()
        .filter(|l| (l.fit.face.size - size).abs() <= size * 0.15)
        .max_by_key(|l| {
            (
                l.tune.enabled,
                l.fit.positions.len().min(24),
                (l.fit.exact * 1_000.) as i32,
            )
        })?;
    let (face, latin, ink) = reader::line_faces(row);
    let tracking = spacing::estimate(row)
        .filter(|m| m.reliable)
        .map_or(row.fit.tracking, |m| m.tracking)
        + row.tune.tracking;
    let mut pitch = Vec::new();
    candidates.retain(|l| {
        l.fit.face.family == row.fit.face.family
            && (l.fit.face.size - size).abs() <= size * 0.15
            && l.ink.x < row.ink.right()
            && row.ink.x < l.ink.right()
    });
    candidates.sort_by_key(|l| l.fit.baseline);
    for pair in candidates.windows(2) {
        let step = pair[1].fit.baseline - pair[0].fit.baseline;
        if (size * 0.85..=size * 3.).contains(&(step as f64)) {
            pitch.push(step)
        }
    }
    pitch.sort_unstable();
    let leading = pitch
        .get(pitch.len().saturating_sub(1) / 2)
        .map_or((size * 0.38).round() as i32, |step| {
            step - size.round() as i32
        });
    let score = crate::diagnostics::exact(row)?.clamp(0., 1.);
    Some((
        Style {
            face,
            latin,
            color: Some(ink),
            tracking: tracking.clamp(-2., 32.),
            line_gap: leading.clamp(0, 120),
            ..Default::default()
        },
        score,
    ))
}

/// Transparent pixels have one alpha channel. Use the sampled family's
/// grayscale rasterizer, so edges can be composited over changing colours.
fn gray(mut face: Face) -> Face {
    face.mode = match face.mode {
        13 | 113 | 5 => 113,
        36 | 37 | 44 | 45 | 145 => 145,
        _ => 112,
    };
    face.weight = face.weight.clamp(1, 999);
    face
}

fn preferred_cjk() -> String {
    if crate::font_index::supports_han_sample(raster::DEFAULT_FONT) {
        raster::DEFAULT_FONT.to_owned()
    } else {
        raster::catalog()
            .bundle_names
            .get("Noto Sans SC")
            .cloned()
            .unwrap_or_else(|| "Noto Sans SC".into())
    }
}

fn measure(face: &Face, chars: &str) -> (i32, i32) {
    let (mut up, mut down) = (0, 0);
    for ch in chars.chars() {
        let g = raster::glyph(face, ch, 0.);
        if g.present {
            up = up.max(-g.top);
            down = down.max(g.h() + g.top);
        }
    }
    (up, down)
}

pub fn auto_color(source: &RgbImage) -> Color {
    let mut histogram = [0usize; 256];
    let count = source.len() / 3;
    let mut sampled = 0;
    for p in source.pixels().step_by((count / 4096).max(1)) {
        let level =
            (54 * usize::from(p[0]) + 183 * usize::from(p[1]) + 19 * usize::from(p[2])) / 256;
        histogram[level] += 1;
        sampled += 1;
    }
    if histogram[..122].iter().sum::<usize>() * 2 > sampled {
        [226, 230, 235]
    } else {
        [39, 44, 50]
    }
}

/// Free reading does not have a source image. The size describes the
/// drawing area, while paper and ink colors are applied when compositing.
pub fn free_layout(width: u32, height: u32, style: &Style) -> Document {
    Document {
        lines: slots(
            Rect::new(0, 0, width as i32, height as i32),
            style,
            [0; 3],
            [0; 3],
        ),
        ..Default::default()
    }
}

fn slots(area: Rect, style: &Style, bg: Color, fg: Color) -> Vec<Line> {
    if area.w < 5 || area.h < 5 {
        return Vec::new();
    }
    let mut face = gray(style.face.clone());
    let mut latin = style.latin.clone().map(gray);
    if !crate::font_index::supports_han_sample(&face.family) {
        if latin.is_none() && raster::glyph(&face, 'A', 0.).present {
            latin = Some(face.clone())
        }
        face.family = preferred_cjk();
    }
    let requested = face.size.clamp(6., 120.);
    let max_size = (area.w - 1).min(area.h).max(4) as f64;
    let mut size = requested.min(max_size);
    let (up, height) = loop {
        face.size = size;
        if let Some(l) = &mut latin {
            l.size = (style.latin.as_ref().map_or(requested, |x| x.size) * size / requested)
                .clamp(4., max_size);
        }
        let (a, b) = measure(&face, "国田风高。，“”");
        let (c, d) = measure(latin.as_ref().unwrap_or(&face), "AjgQ()");
        let (asc, desc) = (a.max(c), b.max(d));
        let height = size.ceil() as i32;
        let exact = height.max(asc + desc);
        if exact <= area.h || size <= 4. {
            break (asc + (exact - asc - desc) / 2, exact.min(area.h));
        }
        size = (size - 1.).max(4.);
    };
    let pad_x = style
        .inset
        .clamp(0, ((area.w - size.ceil() as i32 - 1) / 2).max(0));
    let pad_y = style.inset.clamp(0, (area.h - height) / 2);
    let pitch = (size.round() as i32 + style.line_gap.clamp(0, 120)).max(height);
    let tracking = style.tracking.clamp(-2., 32.);
    (pad_y..=area.h - pad_y - height)
        .step_by(pitch as usize)
        .map(|top| {
            let rect = Rect::new(pad_x, top, area.w - pad_x * 2, height);
            Line {
                manual: true,
                ink: rect,
                zone: rect,
                bg,
                fg,
                fit: Fit {
                    face: face.clone(),
                    x: rect.x as f64,
                    advance: rect.w as f64,
                    foreground: fg,
                    background: bg,
                    lut: linear_lut(bg, fg),
                    baseline: top + up,
                    subpixel: face.subpixel(),
                    tracking,
                    ..Default::default()
                },
                tune: Tuning {
                    align: style.align.clone(),
                    latin: latin.clone(),
                    ..Default::default()
                },
                ..Default::default()
            }
        })
        .collect()
}

pub fn overlay_ink(doc: &Document, page: &reader::Page) -> Option<(Arc<GrayImage>, Color)> {
    let first = doc.lines.first().filter(|l| is_slot(l))?;
    let map = ink_mask(doc, page, doc.source.width(), doc.source.height());
    Some((Arc::new(map), first.fg))
}

/// Render grayscale coverage without a source RGB buffer or grid mask.
pub fn ink_mask(doc: &Document, page: &reader::Page, width: u32, height: u32) -> GrayImage {
    let mut map = GrayImage::new(width, height);
    let bounds = Rect::new(0, 0, width as i32, height as i32);
    for (line, row) in doc.lines.iter().zip(&page.rows) {
        if row.keep || !line.tune.enabled {
            continue;
        }
        let zone = line.zone.intersect(bounds);
        for (c, &pen) in row.text.chars().zip(&row.positions) {
            if c.is_whitespace() {
                continue;
            }
            let face = script_face(line, &line.fit.face, c);
            let (x, phase) = raster::phase_at(pen, face.subpixel());
            let g = raster::glyph(face, c, phase);
            let tile = Rect::new(x + g.left, row.baseline + g.top, g.w(), g.h());
            let clip = zone.intersect(tile);
            for y in clip.y..clip.bottom() {
                for x in clip.x..clip.right() {
                    let ink = g.mask[((x - tile.x) as u32, (y - tile.y) as u32)][1] as u16;
                    if ink == 0 {
                        continue;
                    }
                    let a = &mut map[(x as u32, y as u32)][0];
                    *a = (ink + ((255 - ink) * u16::from(*a) + 127) / 255) as u8;
                }
            }
        }
    }
    for hole in &doc.holes {
        let r = hole.intersect(bounds);
        for y in r.y..r.bottom() {
            for x in r.x..r.right() {
                map[(x as u32, y as u32)][0] = 0;
            }
        }
    }
    map
}

pub(crate) fn preview(source: &RgbImage, mask: &GrayImage, color: Color) -> RgbImage {
    let mut out = source.clone();
    for (pixel, &alpha) in out.pixels_mut().zip(mask.as_raw()) {
        if alpha == 0 {
            continue;
        }
        let a = u16::from(alpha);
        pixel.0 = std::array::from_fn(|k| {
            ((u16::from(pixel[k]) * (255 - a) + u16::from(color[k]) * a + 127) / 255) as u8
        });
    }
    out
}

pub fn preview_opacity(source: &RgbImage, preview: &mut RgbImage, opacity: u8) {
    let alpha = u16::from(opacity.clamp(20, 100));
    if alpha == 100 {
        return;
    }
    for (pixel, bg) in preview.pixels_mut().zip(source.pixels()) {
        pixel.0 = std::array::from_fn(|k| {
            ((u16::from(pixel[k]) * alpha + u16::from(bg[k]) * (100 - alpha) + 50) / 100) as u8
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reading::{Reading, Step};
    use image::Rgb;

    fn book() -> reader::Reader {
        reader::Reader::new(
            &"门前的雨停了，Alice 把书放在 Stone 那一页。".repeat(50),
            false,
        )
    }

    #[test]
    fn free_page_needs_no_background_images_and_matches_native_ink() {
        for (w, h) in [(489, 117), (1200, 740), (319, 79)] {
            let style = Style {
                color: Some([0; 3]),
                ..Default::default()
            };
            let doc = free_layout(w, h, &style);
            assert!(doc.source.is_empty() && doc.grid.is_empty());
            let reference = document(RgbImage::new(w, h), &style);
            let page = Reading::default().page(&book(), &doc, 0);
            let original = Reading::default().page(&book(), &reference, 0);
            assert_eq!(page.end, original.end);
            let mask = overlay_ink(&reference, &original).unwrap().0;
            assert_eq!(ink_mask(&doc, &page, w, h), *mask);
        }
    }
    #[test]
    fn blank_background_has_glyphs_but_no_ocr_or_erase() {
        for dark in [false, true] {
            let source = RgbImage::from_pixel(477, 187, Rgb([if dark { 26 } else { 248 }; 3]));
            let mut doc = document(source.clone(), &Style::default());
            assert!(doc.lines.len() >= 6);
            assert!(doc.lines.iter().all(|l| l.erase.is_empty()
                && l.fill.is_empty()
                && l.text().is_empty()
                && l.tune.enabled));
            let page = Reading::default().page(&book(), &doc, 0);
            let (map, fg) = overlay_ink(&doc, &page).unwrap();
            assert_eq!(fg[0] > 128, dark);
            assert_eq!(reader::render(&doc, &page, reader::Mode::Source), source);
            assert_eq!(reader::render(&doc, &page, reader::Mode::Proof), source);
            assert_eq!(
                reader::render(&doc, &page, reader::Mode::Replace),
                preview(&source, &map, fg)
            );
            assert!(map.as_raw().iter().filter(|&&a| a > 0).count() > 900);
            assert!(map.as_raw().iter().any(|a| (1..=254).contains(a)));
            assert!(map.as_raw().iter().filter(|&&a| a == 0).count() > 40000);
            doc.holes.push(doc.lines[1].zone);
            let (kept, _) = overlay_ink(&doc, &page).unwrap();
            let hole = doc.lines[1].zone;
            assert!(
                kept.enumerate_pixels()
                    .all(|(x, y, p)| !hole.contains(x as _, y as _) || p[0] == 0)
            );
            assert_ne!(kept, map);
        }
    }

    #[test]
    fn new_style_keeps_page_anchor_and_never_drops_a_line() {
        let mut doc = document(RgbImage::new(378, 165), &Style::default());
        let mut b = book();
        b.seek(78);
        let options = Reading::default();
        let initial = options.page(&b, &doc, 0);
        let position = b.offset;
        let style = Style {
            face: Face::new("Arial", 21., 700, 13),
            line_gap: 11,
            tracking: 2.,
            inset: 7,
            align: Align::Right,
            color: Some([245, 249, 252]),
            ..Style::default()
        };
        reflow(&mut doc, &style);
        assert!(
            doc.lines
                .windows(2)
                .all(|w| w[1].fit.baseline - w[0].fit.baseline == 32)
        );
        assert_eq!(doc.lines[0].tune.latin.as_ref().unwrap().family, "Arial");
        assert_ne!(doc.lines[0].fit.face.family, "Arial");
        let changed = options.page(&b, &doc, 0);
        assert!(changed.end < initial.end && changed.end > position);
        assert_eq!(changed.start, position);
        assert_eq!(
            changed
                .rows
                .iter()
                .map(|r| r.text.as_str())
                .collect::<String>(),
            b.text[position..changed.end].iter().collect::<String>()
        );
        for step in [Step::Page, Step::Single, Step::Row] {
            let opts = Reading { step, ..options };
            let before = opts.page(&b, &doc, 0);
            assert!(opts.turn(true, &mut b, &doc, 0, &before));
            assert!(b.offset > position);
            let after = opts.page(&b, &doc, 0);
            assert!(opts.turn(false, &mut b, &doc, 0, &after));
            assert_eq!(b.offset, position);
        }
        let copy: Style = serde_json::from_str(&serde_json::to_string(&style).unwrap()).unwrap();
        assert_eq!(copy, style);
    }

    #[test]
    fn sample_uses_body_and_its_line_pitch() {
        let mut doc = Document::default();
        assert!(sample(&doc).is_none());
        for (size, baseline) in [(26., 32), (17., 60), (17., 89), (17., 118)] {
            let mut line = Line {
                ink: Rect::new(18, baseline - 15, 237, 19),
                bg: [255; 3],
                fg: [37, 46, 58],
                fit: Fit {
                    face: Face::new(raster::DEFAULT_FONT, size, 500, 112),
                    x: 18.,
                    baseline,
                    tracking: 1.,
                    positions: (0..8).map(|i| 18. + (size + 1.) * i as f64).collect(),
                    foreground: [37, 46, 58],
                    background: [255; 3],
                    lut: linear_lut([255; 3], [37, 46, 58]),
                    ..Default::default()
                },
                ..Default::default()
            };
            line.reading.text = "文字样式字体采样".to_owned();
            doc.lines.push(line);
        }
        let style = sample(&doc).unwrap();
        assert_eq!(style.face.size, 17.);
        assert_eq!(style.face.weight, 500);
        assert_eq!(style.line_gap, 12);
        assert_eq!(style.color, Some([37, 46, 58]));
        assert!((style.tracking - 1.).abs() < 0.1);
    }

    #[test]
    fn score_references_the_measured_style_and_does_not_imply_custom_matches() {
        let style = Style::default();
        let mut controls = Controls {
            style: style.clone(),
            sample: Some((style, 0.983)),
        };
        for field in 1..=4 {
            assert!(controls.adjust(field, true));
            assert_eq!(controls.score(), Some((0.983, false)));
            assert!(controls.adjust(field, false));
            assert_eq!(controls.score(), Some((0.983, true)));
        }
        assert!(controls.adjust(0, true));
        assert!(crate::font_index::supports_han_sample(
            &controls.style.face.family
        ));
        assert_eq!(controls.score(), Some((0.983, false)));
    }
    #[test]
    fn preview_honors_alpha_without_coloring_clear_pixels() {
        let source = RgbImage::from_fn(362, 105, |x, y| Rgb([(x % 240) as u8, (y * 2) as u8, 245]));
        let doc = document(
            source.clone(),
            &Style {
                color: Some([12, 20, 32]),
                ..Default::default()
            },
        );
        let page = Reading::default().page(&book(), &doc, 0);
        let (map, ink) = overlay_ink(&doc, &page).unwrap();
        let mut output = preview(&source, &map, ink);
        preview_opacity(&source, &mut output, 45);
        for ((source, actual), a) in source.pixels().zip(output.pixels()).zip(map.pixels()) {
            for c in 0..3 {
                let target = source[c] as f64
                    + (ink[c] as f64 - source[c] as f64) * 0.45 * a[0] as f64 / 255.;
                assert!((target - actual[c] as f64).abs() < 1.);
            }
            if a[0] == 0 {
                assert_eq!(source, actual)
            }
        }
    }

    #[test]
    fn tiny_and_short_selections_fit_in_their_bounds() {
        for (w, h) in [
            (0, 0),
            (5, 5),
            (16, 12),
            (23, 16),
            (58, 18),
            (85, 22),
            (340, 24),
            (721, 31),
        ] {
            let doc = document(
                RgbImage::new(w, h),
                &Style {
                    face: Face::new(raster::DEFAULT_FONT, 120., 900, 13),
                    inset: 20,
                    ..Default::default()
                },
            );
            assert_eq!(doc.lines.is_empty(), w == 0);
            let bounds = Rect::image(&doc.source);
            assert!(doc.lines.iter().all(|l| bounds.intersect(l.zone) == l.zone));
            let page = Reading::default().page(&book(), &doc, 0);
            if w >= 16 {
                assert!(page.end > 0, "{w}x{h} selection");
            }
        }
    }
}
