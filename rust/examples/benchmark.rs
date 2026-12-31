//! Offline pixel regression test, using the production OCR, fitter and page renderer.
//!
//! cargo run --release --example benchmark [-- --save-images] [--deep]
//! All inputs are fixed screenshots. The desktop subgroup measures new Rust renders
//! against original application screenshots, not a live on-screen capture.

use anyhow::{Context, Result, ensure};
use chameleon::{
    analysis::{analyze, open_ocr},
    model::{Color, Line},
    ocr::Ocr,
    reader::{Mode, paginate, render},
};
use image::{Rgb, RgbImage};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashMap, fs, path::Path, sync::atomic::AtomicBool, time::Instant};

#[derive(Deserialize)]
struct Manifest {
    texts: HashMap<String, TextPair>,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct TextPair {
    source: Vec<String>,
    replacement: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    source: String,
    text: String,
    target: Option<String>,
    background: Option<Background>,
    repeat: Option<usize>,
    independent_scale: Option<f64>,
    #[serde(default)]
    desktop_source: bool,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Background {
    File(String),
    Solid(Color),
}

#[derive(Default, Serialize, Clone, Copy)]
struct Score {
    ink: u64,
    different: u64,
    absolute_error_sum: u64,
    maximum: u8,
}

impl Score {
    fn add(&mut self, other: Self) {
        self.ink += other.ink;
        self.different += other.different;
        self.absolute_error_sum += other.absolute_error_sum;
        self.maximum = self.maximum.max(other.maximum);
    }
    fn exact(self) -> f64 {
        1. - self.different as f64 / self.ink.max(1) as f64
    }
    fn json(self) -> Value {
        let mut value = json!(self);
        value["exact"] = json!(self.exact());
        value
    }
}

/// Count all channel differences but divide by the union of changed pixels.
/// This also catches remnants of deleted characters outside the new text.
fn score(actual: &RgbImage, reference: &RgbImage, paper: &RgbImage, start: u32, end: u32) -> Score {
    let mut stats = Score::default();
    let stride = actual.width() as usize * 3;
    let range = start as usize * stride..end as usize * stride;
    let a = &actual.as_raw()[range.clone()];
    let b = &reference.as_raw()[range.clone()];
    let blank = &paper.as_raw()[range];
    for ((a, b), bg) in a
        .chunks_exact(3)
        .zip(b.chunks_exact(3))
        .zip(blank.chunks_exact(3))
    {
        if a != bg || b != bg {
            stats.ink += 1;
        }
        if a != b {
            stats.different += 1;
            for i in 0..3 {
                let delta = a[i].abs_diff(b[i]);
                stats.absolute_error_sum += u64::from(delta);
                stats.maximum = stats.maximum.max(delta);
            }
        }
    }
    stats
}

struct Measurement {
    report: Value,
    expected: usize,
    ocr: usize,
    redraw: Score,
    replacement: Option<Score>,
    reflow: usize,
    ok: bool,
}

#[derive(Default)]
struct Summary {
    lines: usize,
    ocr: usize,
    redraw: Score,
    replacement_lines: usize,
    replacement: Score,
    reflow: usize,
    cases: usize,
    passed: usize,
}

impl Summary {
    fn add(&mut self, m: &Measurement) {
        self.cases += 1;
        self.passed += usize::from(m.ok);
        self.lines += m.expected;
        self.ocr += m.ocr;
        self.redraw.add(m.redraw);
        if let Some(stats) = m.replacement {
            self.replacement_lines += m.expected;
            self.reflow += m.reflow;
            self.replacement.add(stats);
        }
    }

    fn json(&self) -> Value {
        json!({
            "cases":self.cases,"passed":self.passed,"ok":self.passed==self.cases,
            "lines":self.lines,"ocr_correct":self.ocr,"reflow_correct":self.reflow,
            "replacement_lines":self.replacement_lines,
            "totals":{"redraw":self.redraw.json(),"replacement":self.replacement.json()}
        })
    }
}

fn boundaries(lines: &[Line], height: u32, scale: Option<f64>) -> Vec<u32> {
    let mut cuts = vec![0];
    for (index, pair) in lines.windows(2).enumerate() {
        let y = if let Some(zoom) = scale {
            (42. + index as f64 * 32.) * zoom
        } else {
            pair.iter()
                .map(|l| l.ink.y as f64 * 0.5 + l.ink.h as f64 * 0.25)
                .sum()
        };
        cuts.push(
            (y.round_ties_even() as u32)
                .min(height)
                .max(*cuts.last().unwrap()),
        );
    }
    cuts.push(height);
    cuts
}

fn measure(
    ocr: &mut Ocr,
    case: &Case,
    texts: &TextPair,
    root: &Path,
    save: Option<&Path>,
    deep: bool,
) -> Result<Measurement> {
    let load = |path: &str| -> Result<RgbImage> {
        let im = image::open(root.join(path)).with_context(|| format!("读取样本 {path}"))?;
        Ok(im.to_rgb8())
    };
    let source = load(&case.source)?;
    let start = Instant::now();
    let mut doc = analyze(ocr, source, deep, &AtomicBool::new(false), |_, _| {})?;
    let elapsed = start.elapsed().as_secs_f64();
    let repeat = case.repeat.unwrap_or(1);
    let orig: Vec<&str> = (0..repeat)
        .flat_map(|_| texts.source.iter().map(String::as_str))
        .collect();
    let desired: Vec<&str> = (0..repeat)
        .flat_map(|_| texts.replacement.iter().flatten().map(String::as_str))
        .collect();
    ensure!(
        desired.is_empty() == case.target.is_none()
            && (desired.is_empty() || desired.len() == orig.len()),
        "无效的测试文本或目标图"
    );
    for (l, text) in doc.lines.iter_mut().zip(&desired) {
        // Use the same explicit per-line limits as the original test harness.
        l.tune.limit = if case.independent_scale.is_some() {
            40
        } else {
            text.chars().count()
        };
    }
    let book: Vec<char> = desired.join("\n").chars().collect();
    let page = paginate(&doc, &book, 0, true);
    let proof = render(&doc, &page, Mode::Proof);
    let actual = case
        .target
        .as_ref()
        .map(|_| render(&doc, &page, Mode::Replace));
    if let Some(dir) = save {
        fs::create_dir_all(dir)?;
        proof.save(dir.join("proof.png"))?;
        if let Some(im) = &actual {
            im.save(dir.join("output.png"))?;
        }
    }

    // Reference bitmaps are deliberately read only after the output is complete.
    let target = case.target.as_deref().map(load).transpose()?;
    let (w, h) = doc.source.dimensions();
    let empty = match &case.background {
        Some(Background::File(path)) => load(path)?,
        Some(Background::Solid(color)) => RgbImage::from_pixel(w, h, Rgb(*color)),
        None => RgbImage::from_pixel(w, h, Rgb([255; 3])),
    };
    for im in [Some(&proof), Some(&empty), actual.as_ref(), target.as_ref()]
        .into_iter()
        .flatten()
    {
        ensure!(im.dimensions() == (w, h), "图像尺寸不一致");
    }
    let redraw = score(&proof, &doc.source, &empty, 0, h);
    let replacement = actual
        .as_ref()
        .zip(target.as_ref())
        .map(|(a, b)| score(a, b, &empty, 0, h));
    let expected = orig.len();
    let ocr = doc
        .lines
        .iter()
        .zip(&orig)
        .filter(|(l, text)| l.text() == **text)
        .count();
    let reflow = page
        .rows
        .iter()
        .zip(&desired)
        .filter(|(r, text)| r.text == **text)
        .count();
    let mut ok = doc.lines.len() == expected
        && ocr == expected
        && reflow == desired.len()
        && redraw.ink > 0
        && redraw.exact() >= 0.99
        && replacement.is_none_or(|s| s.ink > 0 && s.exact() >= 0.99);
    let cuts = boundaries(&doc.lines, h, case.independent_scale);
    let mut details = Vec::new();
    for (i, line) in doc.lines.iter().enumerate() {
        let f = &line.fit;
        let (top, bottom) = (cuts[i], cuts[i + 1]);
        let proof_score = score(&proof, &doc.source, &empty, top, bottom);
        ok &= proof_score.exact() >= 0.99;
        let mut row = json!({
            "line":i+1,"text":line.text(),"family":f.face.family,"size":f.face.size,
            "weight":f.face.weight,"renderer":f.face.mode,"x":f.x,"baseline":f.baseline,
            "tracking":f.tracking,"ink_bounds":line.ink,"redraw":proof_score.json()
        });
        if let Some((out, reference)) = actual.as_ref().zip(target.as_ref()) {
            let sub = score(out, reference, &empty, top, bottom);
            row["replacement"] = sub.json();
            row["new_text"] = json!(page.rows[i].text);
            ok &= sub.exact() >= 0.99;
        }
        if !f.runs.is_empty() {
            row["runs"]=Value::Array(f.runs.iter().map(|run|{
                let [r,g,b]=run.lut[255];
                json!({"start":run.start,"end":run.end,"font":run.face.family,"weight":run.face.weight,"color":format!("#{r:02x}{g:02x}{b:02x}")})
            }).collect());
        }
        details.push(row);
    }
    let mut report = json!({
        "name":case.name,"source":case.source,"target":case.target,"desktop_source":case.desktop_source,
        "independent":case.independent_scale.is_some(),"seconds":elapsed,
        "expected_lines":expected,"lines":doc.lines.len(),"ocr_correct":ocr,
        "redraw":redraw.json(),"details":details,"ok":ok,
    });
    if let Some(stats) = replacement {
        report["replacement"] = stats.json();
        report["reflow_correct"] = json!(reflow);
    }
    Ok(Measurement {
        report,
        expected,
        ocr,
        redraw,
        replacement,
        reflow,
        ok,
    })
}

fn main() -> Result<()> {
    let mut deep = false;
    let mut images = false;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--deep" => deep = true,
            "--save-images" => images = true,
            _ => anyhow::bail!(
                "usage: cargo run --release --example benchmark [-- --save-images] [--deep]"
            ),
        }
    }
    let project = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = project.parent().unwrap();
    let output = project.join("reports");
    let manifest: Manifest = serde_json::from_str(include_str!("../tests/cases.json"))?;
    let start = Instant::now();
    let mut ocr = open_ocr()?;
    let mut all = Summary::default();
    let mut main = Summary::default();
    let mut independent = Summary::default();
    let mut desktop = Summary::default();
    let mut samples = Vec::new();
    for (i, case) in manifest.cases.iter().enumerate() {
        let texts = manifest.texts.get(&case.text).context("缺少测试输入")?;
        let subdir = output.join("rendered").join(i.to_string());
        let measured = measure(
            &mut ocr,
            case,
            texts,
            root,
            images.then_some(subdir.as_path()),
            deep,
        )
        .with_context(|| format!("验证 {} 失败", case.name))?;
        println!(
            "{:02} {} OCR {}/{}  重绘差异 {}  换文差异 {}  {}",
            i + 1,
            case.name,
            measured.ocr,
            measured.expected,
            measured.redraw.different,
            measured
                .replacement
                .map_or("—".into(), |s| s.different.to_string()),
            if measured.ok { "PASS" } else { "FAIL" }
        );
        all.add(&measured);
        if case.independent_scale.is_some() {
            independent.add(&measured)
        } else {
            main.add(&measured)
        }
        if case.desktop_source {
            desktop.add(&measured);
        }
        samples.push(measured.report);
    }
    let mut report = all.json();
    report["duration_seconds"] = json!(start.elapsed().as_secs_f64());
    report["engine"] = json!(concat!("变色龙 ", env!("CARGO_PKG_VERSION")));
    report["mode"] = json!("offline screenshot pairs");
    report["deep"] = json!(deep);
    report["samples"] = Value::Array(samples);
    report["suites"] = json!({"main":main.json(),"independent":independent.json(),"desktop_sources":desktop.json()});
    fs::create_dir_all(&output)?;
    let filename = "pixels.json";
    fs::write(
        output.join(filename),
        serde_json::to_string_pretty(&report)?,
    )?;
    println!("{}", serde_json::to_string_pretty(&all.json())?);
    ensure!(
        all.cases == all.passed,
        "部分样本低于阈值，详见 rust/reports/{filename}"
    );
    Ok(())
}
