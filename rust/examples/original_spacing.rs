//! Offline probe of source geometry. No CSS parameters or browser reference
//! positions are provided to the analyser. Run tools/original_spacing.py.
use anyhow::{Result, ensure};
use chameleon::{
    analysis, font_index,
    model::{Line, Rect},
    pixels::crop,
    spacing, vision,
};
use image::GrayImage;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};

#[derive(Deserialize)]
struct Data {
    frames: Vec<Frame>,
}
#[derive(Deserialize)]
struct Frame {
    stem: String,
    rows: Vec<Row>,
}
#[derive(Deserialize)]
struct Row {
    source: String,
    #[serde(alias = "y")]
    top: i32,
    end: i32,
}
fn observe(line: &Line) -> Value {
    let start = Instant::now();
    let estimate = if line.text().is_ascii() {
        spacing::estimate_latin(line)
    } else {
        spacing::estimate(line)
    };
    let Some(m) = estimate else {
        return Value::Null;
    };
    json!({"pitch":m.pitch,"tracking":m.tracking,"advance":m.advance,"gap":m.gap,
 "confidence":m.confidence,"samples":m.samples,"reliable":m.reliable,"mask":m.from_mask,
 "us":start.elapsed().as_micros()})
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let output = PathBuf::from(
        args.next()
            .ok_or_else(|| anyhow::anyhow!("Run tools/original_spacing.py"))?,
    );
    let fixtures = PathBuf::from(
        args.next()
            .ok_or_else(|| anyhow::anyhow!("Missing fixture directory"))?,
    );
    let profile = PathBuf::from(std::env::var("LOCALAPPDATA")?);
    ensure!(profile.is_absolute() && profile.join("spacing-estimate-test").is_file());
    font_index::prewarm();
    while font_index::status().busy {
        std::thread::sleep(Duration::from_millis(3));
    }
    let mut ocr = analysis::open_ocr()?;
    let mut results = Vec::new();
    for group in ["fonts", "original-spacing", "spacing", "spacing/holdout"] {
        let dir = fixtures.join(group);
        let raw = fs::read(dir.join("manifest.json"))?;
        let data: Data = if group == "fonts" {
            let mut frames: Vec<Frame> = serde_json::from_slice(&raw)?;
            frames
                .retain(|f| matches!(f.stem.as_str(), "latin-1" | "labels-1.0625" | "latin-1.25"));
            Data { frames }
        } else {
            serde_json::from_slice(&raw)?
        };
        for frame in data.frames {
            let suffix = if group == "fonts" {
                "png"
            } else {
                "source.png"
            };
            let src = image::open(dir.join(format!("{}.{suffix}", frame.stem)))?.into_rgb8();
            for (i, row) in frame.rows.into_iter().enumerate() {
                let region = Rect::new(0, row.top, src.width() as i32, row.end - row.top);
                let source = crop(&src, region);
                let grid = GrayImage::new(source.width(), source.height());
                let fresh = vision::manual_line(&source, Rect::image(&source), &grid).unwrap();
                let mut supplied = fresh.clone();
                analysis::analyze_line(
                    &mut supplied,
                    &source,
                    &mut ocr,
                    &[],
                    false,
                    Some(row.source.clone()),
                )?;
                let mut record = json!({"group":group,"stem":frame.stem,"row":i,"supplied":observe(&supplied),"fit":supplied.fit.exact});
                if group == "original-spacing" {
                    let mut detected = fresh;
                    analysis::analyze_line(&mut detected, &source, &mut ocr, &[], false, None)?;
                    record["ocr"] = observe(&detected);
                    record["ocr_correct"] = json!(detected.text() == row.source);
                    let mut missing = supplied;
                    missing.fit.positions.clear();
                    missing.fit.runs.clear();
                    missing.fit.exact = 0.;
                    missing.fit.tracking = 0.;
                    record["no_pens"] = observe(&missing);
                }
                results.push(record);
            }
            fs::write(&output, serde_json::to_vec(&results)?)?;
        }
    }
    Ok(())
}
