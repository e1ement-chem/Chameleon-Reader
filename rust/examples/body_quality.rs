//! Offline cross-version probe used by tools/body_quality.py.
//! Uses four synthetic Edge screenshots through the full OCR pipeline, then
//! nine supplied-metadata controls to isolate weak and inconsistent fits.
//! The same fresh sentence is projected on each line so ink mass and edge
//! measurements compare identical characters, including punctuation.
use anyhow::{Result, ensure};
use chameleon::{
    analysis, font_index,
    model::{Document, Face, Fit, Line, Reading, Rect, StyleRun, Tuning},
    pixels::{self, crop},
    reader::{self, Mode, Quality},
};
use image::{GrayImage, Luma, Rgb, RgbImage};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::Duration,
};

const PAPER: [u8; 3] = [255; 3];
const INK: [u8; 3] = [31, 35, 41];
const SOURCE: &str = "今天整理了项目记录，不同小组交来的材料已经存入文档。";
const TARGET: &str = "“海风慢慢地吹来，”他说，“天就要亮了。”";
const N: usize = 6;
const W: i32 = 600;
const H: i32 = 36;
fn lane(j: usize) -> Rect {
    Rect::new(0, j as i32 * H, W, H)
}
fn figure(size: f64, tracking: f64, group: &str) -> Document {
    let mut doc = Document {
        source: RgbImage::from_pixel(W as _, (H * N as i32) as _, Rgb(PAPER)),
        grid: GrayImage::new(W as _, (H * N as i32) as _),
        ..Default::default()
    };
    let trueface = Face::new("Microsoft YaHei", size, 400, 12);
    let chars = SOURCE.chars().collect::<Vec<_>>();
    let lut = pixels::linear_lut(PAPER, INK);
    for j in 0..N {
        let exact = match group {
            "trusted" => true,
            "weak" => false,
            _ => j % 2 == 0,
        };
        let split = !exact && j >= 3;
        let base = lane(j).y + 26;
        let x = 13.25;
        let pitch = size + tracking;
        let positions = (0..chars.len())
            .map(|i| x + i as f64 * pitch)
            .collect::<Vec<_>>();
        let (mask, overs) = pixels::draw_mask(
            lane(j),
            &trueface,
            &chars,
            &positions,
            base,
            true,
            true,
            false,
        );
        let mut render = RgbImage::from_pixel(W as _, H as _, Rgb(PAPER));
        pixels::paint(&mut render, &mask, &lut, None, &overs);
        let (mut left, mut top, mut right, mut bottom) = (W, H, 0, 0);
        for (x, y, p) in render.enumerate_pixels() {
            if p.0 != PAPER {
                left = left.min(x as i32);
                top = top.min(y as i32);
                right = right.max(x as i32 + 1);
                bottom = bottom.max(y as i32 + 1);
            }
        }
        let ink = Rect::new(left, lane(j).y + top, right - left, bottom - top);
        let erase = GrayImage::from_fn(ink.w as _, ink.h as _, |x, y| {
            Luma([u8::from(render[(left as u32 + x, top as u32 + y)].0 != PAPER) * 255])
        });
        image::imageops::replace(&mut doc.source, &render, 0, lane(j).y as i64);
        let mut runs = Vec::new();
        if split {
            for n in 0..12 {
                let alt = n % 4 == 1;
                let face = Face {
                    weight: if alt { 700 } else { 400 },
                    ..trueface.clone()
                };
                let paint = if alt {
                    pixels::linear_lut(PAPER, [46, 50, 56])
                } else {
                    lut
                };
                runs.push(StyleRun {
                    start: n * 2,
                    end: if n == 11 { chars.len() } else { (n + 1) * 2 },
                    face,
                    dy: 0,
                    lut: paint,
                    subpixel: true,
                });
            }
        }
        let score = if exact {
            0.999
        } else {
            [0.735, 0.752, 0.771, 0.793, 0.750, 0.799][j]
        };
        let fit = Fit {
            face: trueface.clone(),
            foreground: INK,
            background: PAPER,
            lut,
            x,
            baseline: base,
            positions,
            tracking,
            exact: score,
            error: if exact { 0.02 } else { 1.4 },
            quality: 0.996,
            similarity: 0.998,
            subpixel: true,
            runs,
            advance: pitch * chars.len() as f64,
            ..Default::default()
        };
        let tune = Tuning {
            limit: TARGET.chars().count(),
            ..Default::default()
        };
        doc.lines.push(Line {
            ink,
            zone: lane(j),
            fg: INK,
            bg: PAPER,
            erase,
            fill: RgbImage::from_pixel(ink.w as _, ink.h as _, Rgb(PAPER)),
            reading: Reading {
                text: SOURCE.into(),
                score: 0.998,
                ..Default::default()
            },
            fit,
            tune,
            ..Default::default()
        });
    }
    doc
}
fn stats(im: &RgbImage, bg: [u8; 3], fg: [u8; 3]) -> Value {
    let level = |x: u32, y: u32| {
        let p = im[(x, y)];
        let a = [0, 1, 2].map(|k| (bg[k] as f64 - p[k] as f64) / (bg[k] as f64 - fg[k] as f64));
        ((a[0] + a[1] + a[2]) / 3., (a[0] - a[2]).abs())
    };
    let mut mass = 0.;
    let mut core = 0;
    let mut energy = 0.;
    let mut gradient = 0.;
    let mut chroma = 0;
    for y in 0..im.height() {
        for x in 0..im.width() {
            let (a, ch) = level(x, y);
            mass += a;
            energy += a * a;
            if a > 0.85 {
                core += 1;
            }
            if ch > 0.02 {
                chroma += 1;
            }
            if x > 0 {
                gradient += (a - level(x - 1, y).0).powi(2)
            }
            if y > 0 {
                gradient += (a - level(x, y - 1).0).powi(2)
            }
        }
    }
    let round = |v: f64| (v * 10000.).round() / 10000.;
    json!({"mass":round(mass),"core":core,"energy":round(energy/mass.max(1.)),"gradient":round(gradient/mass.max(1.)),"chroma":chroma})
}

fn measure(
    doc: &Document,
    id: &str,
    expected_rows: usize,
    paper: [u8; 3],
    ink: [u8; 3],
    output: &Path,
) -> Result<Value> {
    ensure!(
        doc.lines.len() == expected_rows,
        "{id} expected {expected_rows} source rows, found {}",
        doc.lines.len()
    );
    let text = (TARGET.to_owned() + "\n")
        .repeat(expected_rows)
        .chars()
        .collect::<Vec<_>>();
    let page = reader::paginate_adaptive(doc, &text, 0, true);
    for mode in [Mode::Proof, Mode::Diff, Mode::Source] {
        let reference = reader::render_with_quality(doc, &page, mode, Quality::Match);
        ensure!(
            reference == reader::render_with_quality(doc, &page, mode, Quality::Auto),
            "{id} changed the reference view"
        );
    }
    let im = reader::render_with_quality(doc, &page, Mode::Replace, Quality::Auto);
    let clear = reader::render_with_quality(doc, &page, Mode::Replace, Quality::Clear);
    let matched = reader::render_with_quality(doc, &page, Mode::Replace, Quality::Match);
    let mut strips = RgbImage::from_pixel(440, 30 * expected_rows as u32, Rgb(paper));
    let mut details = vec![];
    let mut unique = std::collections::BTreeSet::new();
    for (i, (line, row)) in doc.lines.iter().zip(&page.rows).enumerate() {
        ensure!(
            line.tune.enabled && !row.keep && row.text == TARGET && !row.positions.is_empty(),
            "{id} row {} did not receive the complete test sentence",
            i + 1
        );
        // Translation only. The crop keeps the observed pen phase and
        // relative baseline. Do not resample, scale or recolour any pixels.
        let box_ = Rect::new(
            row.positions[0].floor() as i32 - 3,
            row.baseline - 22,
            440,
            30,
        );
        let rect = box_.intersect(line.zone).intersect(Rect::image(&im));
        ensure!(rect.area() > 0);
        let normalized = |image: &RgbImage| {
            let mut tile = RgbImage::from_pixel(440, 30, Rgb(paper));
            image::imageops::replace(
                &mut tile,
                &crop(image, rect),
                i64::from(rect.x - box_.x),
                i64::from(rect.y - box_.y),
            );
            tile
        };
        let tile = normalized(&im);
        image::imageops::replace(&mut strips, &tile, 0, i as i64 * 30);
        details.push(json!({
            "auto":stats(&tile,paper,ink),
            "clear":stats(&normalized(&clear),paper,ink),
            "match":stats(&normalized(&matched),paper,ink),
            "projected":row.adaptive.is_some(),
            "fit":(line.fit.exact*10000.).round()/10000.,
            "source_runs":line.fit.runs.len(),
        }));
        unique.insert(tile.into_raw());
    }
    ensure!(details.len() == expected_rows);
    strips.save(output.join(format!("{id}.png")))?;
    Ok(json!({"id":id,"rows":details,"distinct":unique.len()}))
}

fn main() -> Result<()> {
    let output = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or_else(|| anyhow::anyhow!("Run tools/body_quality.py"))?,
    );
    let samples = PathBuf::from(
        std::env::args_os()
            .nth(2)
            .ok_or_else(|| anyhow::anyhow!("Missing fixtures"))?,
    );
    let profile = PathBuf::from(std::env::var("LOCALAPPDATA")?);
    ensure!(
        profile.is_absolute() && profile.join("body-qa-profile").is_file(),
        "Use a fresh test profile via tools/body_quality.py"
    );
    fs::create_dir_all(&output)?;
    font_index::prewarm();
    while font_index::status().busy {
        std::thread::sleep(Duration::from_millis(3));
    }
    ensure!(font_index::status().ready);
    let mut ocr = analysis::open_ocr()?;
    let mut groups = vec![];
    for name in ["notes", "long", "report", "tight"] {
        let source = image::open(samples.join(format!("{name}.png")))?.to_rgb8();
        let doc = analysis::analyze(&mut ocr, source, false, &AtomicBool::new(false), |_, _| {})?;
        let (bg, fg) = if name == "report" {
            ([250, 249, 249], [31; 3])
        } else {
            (PAPER, INK)
        };
        groups.push(measure(
            &doc,
            name,
            if name == "notes" { 6 } else { 12 },
            bg,
            fg,
            &output,
        )?);
    }
    for (size, tracking) in [(17., 0.25), (17., 0.3125), (20., -0.25)] {
        for group in ["mixed", "weak", "trusted"] {
            let id = format!("{group}-{size}-{tracking:+}");
            groups.push(measure(
                &figure(size, tracking, group),
                &id,
                N,
                PAPER,
                INK,
                &output,
            )?);
        }
    }
    fs::write(
        output.join("details.json"),
        serde_json::to_vec_pretty(&groups)?,
    )?;
    Ok(())
}
