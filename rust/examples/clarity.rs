//! Controlled replacement renders for tools/clarity.py. No live screen,
//! personal text, OCR corpus, network, or application preferences.
use anyhow::{Context, Result, ensure};
use chameleon::{
    model::{Color, Document, Face, Fit, Line, Reading, Rect, Segment, Tuning},
    pixels::{learn_lut, linear_lut, paint, pixel_scores, row_overlaps},
    reader::{self, Mode, Quality},
};
use image::{GrayImage, Luma, Rgb, RgbImage};
use serde::Deserialize;
use serde_json::json;
use std::{collections::HashMap, fs, path::PathBuf};

#[derive(Deserialize)]
struct Sample {
    id: String,
    family: String,
    size: f64,
    weight: i32,
    mode: i32,
    paper: Color,
    ink: Color,
    left: f64,
    text: String,
    percent: u16,
    #[serde(default)]
    range: Option<[usize; 2]>,
    #[serde(default)]
    change_size: Option<f64>,
    #[serde(default)]
    change_family: Option<String>,
    #[serde(default)]
    estimated_family: Option<String>,
}
const WIDTH: u32 = 920;
const HEIGHT: u32 = 72;
const BASELINE: i32 = 50;

// Use the strongest 4% of source ink, as in ordinary line detection.
// The foreground of a poorly matched transfer can differ substantially.
fn detect_ink(image: &RgbImage, paper: Color) -> Color {
    let distance = |p: Color| {
        (0..3)
            .map(|c| i32::from(p[c].abs_diff(paper[c])).pow(2))
            .sum::<i32>()
    };
    let mut pixels: Vec<_> = image
        .pixels()
        .filter(|p| p.0 != paper)
        .map(|p| (distance(p.0), p.0))
        .collect();
    if pixels.is_empty() {
        return paper;
    }
    let i = ((pixels.len() - 1) * 96).div_ceil(100);
    let threshold = pixels.select_nth_unstable_by_key(i, |p| p.0).1.0;
    let mut hist = HashMap::new();
    for (_, p) in pixels.into_iter().filter(|(d, _)| *d >= threshold) {
        *hist.entry(p).or_insert(0u32) += 1;
    }
    hist.into_iter().max_by_key(|&(p, n)| (n, p)).unwrap().0
}

fn page(s: &Sample) -> Result<(Document, reader::Page)> {
    let area = Rect::new(0, 0, WIDTH as i32, HEIGHT as i32);
    let mut source = RgbImage::from_pixel(WIDTH, HEIGHT, Rgb(s.paper));
    let blank = source.clone();
    let n = s.text.chars().count();
    let reference = if s.text.is_ascii() {
        "Calendar sample 528"
    } else {
        "风吹过河畔轻轻摇曳的芦苇"
    };
    let old: Vec<_> = reference.chars().cycle().take(n).collect();
    let pens: Vec<_> = (0..n).map(|i| s.left + s.size * i as f64).collect();
    let actual = Face::new(&s.family, s.size, s.weight, s.mode);
    let estimate = Face::new(
        s.estimated_family.as_ref().unwrap_or(&s.family),
        s.size,
        s.weight,
        s.mode,
    );
    let (source_coverage, overs) =
        row_overlaps(area, &actual, &old, &pens, BASELINE, actual.subpixel());
    let original = linear_lut(s.paper, s.ink);
    paint(&mut source, &source_coverage, &original, None, &overs);
    let detected = detect_ink(&source, s.paper);
    let (mask, overlap) = row_overlaps(area, &estimate, &old, &pens, BASELINE, estimate.subpixel());
    let lut = if s.estimated_family.is_some() {
        learn_lut(&mask, &source, s.paper, detected)
    } else {
        original
    };
    let mut proof = blank.clone();
    paint(&mut proof, &mask, &lut, None, &overlap);
    let (exact, similarity, error, _) = pixel_scores(&proof, &source, s.paper);
    let segments = if s.percent == 100 {
        vec![]
    } else {
        let [start, end] = s.range.unwrap_or([0, n]);
        vec![Segment {
            start,
            end,
            percent: s.percent,
            transparent: false,
        }]
    };
    let line = Line {
        ink: area,
        zone: area,
        bg: s.paper,
        fg: detected,
        erase: GrayImage::from_pixel(WIDTH, HEIGHT, Luma([255])),
        fill: blank,
        reading: Reading {
            text: old.iter().collect(),
            score: 1.,
            ..Default::default()
        },
        fit: Fit {
            subpixel: estimate.subpixel(),
            face: estimate,
            x: s.left,
            baseline: BASELINE,
            foreground: lut[255],
            background: s.paper,
            lut,
            positions: pens,
            advance: s.size * n as f64,
            exact,
            similarity,
            error,
            ..Default::default()
        },
        tune: Tuning {
            enabled: true,
            literal: Some(s.text.clone()),
            limit: n,
            segments,
            size: s.change_size.unwrap_or(0.),
            family: s.change_family.clone().unwrap_or_default(),
            ..Default::default()
        },
        ..Default::default()
    };
    let doc = Document {
        source,
        lines: vec![line],
        grid: GrayImage::new(WIDTH, HEIGHT),
        ..Default::default()
    };
    let page = reader::paginate(&doc, &[], 0, false);
    ensure!(
        page.rows.len() == 1 && page.rows[0].text == s.text && !page.rows[0].clipped,
        "clipped sample {}",
        s.id
    );
    Ok((doc, page))
}

fn read_back(
    ocr: &mut chameleon::ocr::Ocr,
    atlas: &RgbImage,
    i: usize,
    paper: Color,
) -> Result<String> {
    let mut bounds = Rect::default();
    let offset = i as u32 * HEIGHT;
    for y in offset..offset + HEIGHT {
        for x in 0..WIDTH {
            let p = atlas.get_pixel(x, y);
            if (0..3).any(|c| p[c].abs_diff(paper[c]) > 12) {
                let point = Rect::new(x as i32, y as i32, 1, 1);
                bounds = if bounds.w == 0 {
                    point
                } else {
                    bounds.union(point)
                };
            }
        }
    }
    if bounds.w == 0 {
        return Ok(String::new());
    }
    Ok(ocr
        .read_line(&chameleon::pixels::crop(atlas, bounds))?
        .0
        .text)
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1).map(PathBuf::from);
    let cases: Vec<Sample> =
        serde_json::from_slice(&fs::read(args.next().context("expected sample manifest")?)?)?;
    let output = args.next().context("expected output directory")?;
    let legacy = args.next();
    fs::create_dir_all(&output)?;
    let modes = [
        ("match", Quality::Match),
        ("auto", Quality::Auto),
        ("clear", Quality::Clear),
    ];
    let mut images = modes.map(|_| RgbImage::new(WIDTH, HEIGHT * cases.len() as u32));
    let mut records = Vec::new();
    for (i, s) in cases.iter().enumerate() {
        let (doc, page) = page(s)?;
        let source = reader::render(&doc, &page, Mode::Source);
        let proof = reader::render(&doc, &page, Mode::Proof);
        let diff = reader::render(&doc, &page, Mode::Diff);
        for (k, (_, quality)) in modes.iter().enumerate() {
            for (m, expected) in [
                (Mode::Source, &source),
                (Mode::Proof, &proof),
                (Mode::Diff, &diff),
            ] {
                ensure!(
                    reader::render_with_quality(&doc, &page, m, *quality) == *expected,
                    "diagnostic changed in {}",
                    s.id
                );
            }
            let frame = reader::render_with_quality(&doc, &page, Mode::Replace, *quality);
            ensure!(frame.dimensions() == (WIDTH, HEIGHT));
            image::imageops::replace(&mut images[k], &frame, 0, (i * HEIGHT as usize) as i64);
        }
        let r = &page.rows[0];
        let l = &doc.lines[0];
        records.push(json!({
            "id":s.id,"pens":r.positions,"scales":r.scales,"baseline":r.baseline,
            "family":l.face().family,"proof":l.fit.exact,"size":l.face().size
        }));
    }
    for (i, (name, _)) in modes.iter().enumerate() {
        images[i].save(output.join(format!("{name}.png")))?;
    }
    if let Some(path) = legacy {
        let before = image::open(path)?.into_rgb8();
        ensure!(
            before.dimensions() == images[0].dimensions(),
            "reference frame size changed"
        );
        let mut ocr = chameleon::analysis::open_ocr()?;
        for (i, s) in cases.iter().enumerate() {
            let mut reads = serde_json::Map::new();
            for (name, atlas) in ["v4", "match", "auto", "clear"]
                .into_iter()
                .zip(std::iter::once(&before).chain(images.iter()))
            {
                reads.insert(name.into(), json!(read_back(&mut ocr, atlas, i, s.paper)?));
            }
            records[i]["ocr"] = reads.into();
        }
    }
    let details =
        json!({"width":WIDTH,"height":HEIGHT,"diagnostics_unchanged":true,"rows":records});
    fs::write(output.join("layout.json"), serde_json::to_vec(&details)?)?;
    Ok(())
}
