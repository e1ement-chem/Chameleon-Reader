//! Evaluate cross-line transfer on different source and target glyph orders.
//! Intentionally simulate a missing local font. Neither calibration nor
//! rendering receives the target image.
use chameleon::{
    model::{Document, Face, Fit, Line, Reading, Rect, StyleRun},
    pixels::{colorize, linear_lut, row_mask},
    reader::{Mode, Page, Quality, Row, render_with_quality},
};
use image::{GrayImage, Luma, Rgb, RgbImage};
const PITCH: i32 = 20;
const HEIGHT: i32 = 36;
const COUNT: i32 = 8;
const WIDTH: i32 = PITCH * COUNT + 12;
const TEXT: [&str; 2] = ["晓风拂过平静湖水", "山路通向一座古城"];
fn figure(text: [&str; 2]) -> Document {
    let (bg, fg) = ([249, 249, 247], [32, 32, 30]);
    let mut doc = Document {
        source: RgbImage::from_pixel(WIDTH as u32, HEIGHT as u32 * 2, Rgb(bg)),
        grid: GrayImage::new(WIDTH as u32, HEIGHT as u32 * 2),
        ..Default::default()
    };
    let actual = Face::new("Microsoft YaHei", 18., 400, 113);
    let assumed = Face::new("SimSun", 18., 400, 113);
    let lut = linear_lut(bg, fg);
    for (j, line) in text.into_iter().enumerate() {
        let y = j as i32 * HEIGHT;
        let positions: Vec<_> = (0..COUNT).map(|i| (6 + PITCH * i) as f64).collect();
        let chars: Vec<_> = line.chars().collect();
        assert_eq!(chars.len(), COUNT as usize);
        let zone = Rect::new(0, y, WIDTH, HEIGHT);
        let mask = row_mask(zone, &actual, &chars, &positions, y + 24, true);
        let raster = colorize(&mask, &lut);
        image::imageops::replace(&mut doc.source, &raster, 0, y as i64);
        let ink = Rect::new(6, y + 4, COUNT * PITCH, 24);
        let erase = GrayImage::from_fn(ink.w as u32, ink.h as u32, |u, v| {
            Luma([if raster[(u + 6, v + 4)].0 != bg {
                255
            } else {
                0
            }])
        });
        let style = StyleRun {
            face: assumed.clone(),
            start: 0,
            end: COUNT as usize,
            dy: 0,
            lut,
            subpixel: true,
        };
        let fit = Fit {
            face: assumed.clone(),
            foreground: fg,
            background: bg,
            lut,
            positions,
            baseline: y + 24,
            x: 6.,
            advance: (PITCH * COUNT) as f64,
            tracking: 2.,
            exact: 0.25,
            similarity: 0.91,
            subpixel: true,
            uniform_replacement: Some(style.clone()),
            runs: vec![style],
            ..Default::default()
        };
        doc.lines.push(Line {
            ink,
            zone,
            fg,
            bg,
            erase,
            fill: RgbImage::from_pixel(ink.w as _, ink.h as _, Rgb(bg)),
            reading: Reading {
                text: line.into(),
                score: 0.9999,
                ..Default::default()
            },
            fit,
            ..Default::default()
        });
    }
    doc
}
fn page(doc: &Document, text: [&str; 2]) -> Page {
    Page {
        rows: doc
            .lines
            .iter()
            .zip(text)
            .map(|(l, s)| Row {
                text: s.into(),
                positions: l.fit.positions.clone(),
                baseline: l.fit.baseline,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    }
}
#[test]
fn unknown_face_reorders_other_rows_and_never_changes_proof() {
    let doc = figure(TEXT);
    let reordered = ["城古座一向通路山", "水湖静平过拂风晓"];
    let new = page(&doc, reordered);
    let actual = render_with_quality(&doc, &new, Mode::Replace, Quality::Auto);
    let base = render_with_quality(&doc, &new, Mode::Replace, Quality::Clear);
    let expected = figure(reordered);
    let mismatch = |rgb: &RgbImage| {
        rgb.pixels()
            .zip(expected.source.pixels())
            .filter(|(a, b)| a != b)
            .count()
    };
    assert!(mismatch(&base) > 800);
    assert_eq!(mismatch(&actual), 0);
    let proof = render_with_quality(&doc, &new, Mode::Proof, Quality::Auto);
    assert_eq!(
        proof,
        render_with_quality(&doc, &new, Mode::Proof, Quality::Match)
    );
    assert_ne!(proof, doc.source);
}
#[test]
fn slots_with_no_external_donor_cannot_copy_their_own_source() {
    let mut doc = figure(TEXT);
    let original = page(&doc, TEXT);
    let render = |d: &Document, p: &Page, q| render_with_quality(d, p, Mode::Replace, q);
    assert_eq!(
        render(&doc, &original, Quality::Auto),
        render(&doc, &original, Quality::Match)
    );
    let swapped = page(&doc, [TEXT[1], TEXT[0]]);
    doc.lines[0].tune.enabled = false;
    assert_eq!(
        render(&doc, &swapped, Quality::Auto),
        render(&doc, &swapped, Quality::Match)
    );
    doc.lines[0].tune.enabled = true;
    doc.lines[1].reading.score = 0.6;
    assert_eq!(
        render(&doc, &swapped, Quality::Auto),
        render(&doc, &swapped, Quality::Match)
    );
    doc.lines[1].reading.score = 1.;
    doc.lines[0].tune.color = Some([180, 20, 20]);
    doc.lines[1].tune.color = Some([90, 90, 90]);
    assert_eq!(
        render(&doc, &swapped, Quality::Auto),
        render(&doc, &swapped, Quality::Clear)
    );
}
