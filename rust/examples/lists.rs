//! Offline list regression test. All screenshots are synthetic Edge pages.
//!
//! cargo run --release --example lists [-- --save-images]
//!
//! To refresh only the old version's immutable measurements, first run the
//! original probe against copies of *.png (source only) and *.txt in a scratch
//! folder. Pass that folder to this example with --record-baseline <folder>.
//! Scoring always reads expected images after the render has finished.
use anyhow::{Context, Result, ensure};
use chameleon::{
    analysis::{analyze, open_ocr},
    reader::{Mode, paginate, render},
};
use image::RgbImage;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::Instant,
};

#[derive(Deserialize)]
struct Fixture {
    id: String,
    name: String,
    subset: String,
    source: Vec<String>,
    replacement: Vec<String>,
}
#[derive(Deserialize)]
struct Manifest {
    cases: Vec<Fixture>,
}

#[derive(Default, Clone, Copy, Serialize, Deserialize)]
struct Metric {
    ink: u64,
    different: u64,
    exact: f64,
}
impl Metric {
    fn add(&mut self, m: Self) {
        self.ink += m.ink;
        self.different += m.different;
        self.exact = 1. - self.different as f64 / self.ink.max(1) as f64;
    }
}
fn score(actual: &RgbImage, expected: &RgbImage, empty: &RgbImage) -> Result<Metric> {
    ensure!(
        actual.dimensions() == expected.dimensions() && actual.dimensions() == empty.dimensions(),
        "different frame sizes"
    );
    let mut ink = 0u64;
    let mut different = 0u64;
    for ((a, b), bg) in actual.pixels().zip(expected.pixels()).zip(empty.pixels()) {
        ink += u64::from(a != bg || b != bg);
        different += u64::from(a != b)
    }
    ensure!(ink > 0, "blank reference");
    Ok(Metric {
        ink,
        different,
        exact: 1. - different as f64 / ink as f64,
    })
}

#[derive(Default, Serialize, Deserialize)]
struct ResultRow {
    lines: usize,
    detected: usize,
    ocr_correct: usize,
    redraw: Metric,
    replacement: Metric,
    min_line_redraw: f64,
    lines_below_99: usize,
    // Includes changes to icons/rules where neither expected text has ink.
    outside_ink_damage: u64,
}
impl ResultRow {
    fn ok(&self) -> bool {
        self.lines == self.detected
            && self.lines == self.ocr_correct
            && self.redraw.exact >= 0.99
            && self.replacement.exact >= 0.99
            && self.lines_below_99 == 0
            && self.outside_ink_damage == 0
    }
}

#[derive(Default, Serialize)]
struct Aggregate {
    cases: usize,
    passed: usize,
    #[serde(flatten)]
    totals: ResultRow,
}
impl Aggregate {
    fn add(&mut self, row: &ResultRow) {
        let t = &mut self.totals;
        t.min_line_redraw = if self.cases == 0 {
            row.min_line_redraw
        } else {
            t.min_line_redraw.min(row.min_line_redraw)
        };
        self.cases += 1;
        self.passed += usize::from(row.ok());
        t.lines += row.lines;
        t.detected += row.detected;
        t.ocr_correct += row.ocr_correct;
        t.redraw.add(row.redraw);
        t.replacement.add(row.replacement);
        t.outside_ink_damage += row.outside_ink_damage;
        t.lines_below_99 += row.lines_below_99;
    }
}

#[derive(Serialize, Deserialize)]
struct OldLine {
    text: String,
    exact: f64,
}
#[derive(Deserialize)]
struct OldProbe {
    lines: Vec<OldLine>,
}

struct Frames {
    proof: RgbImage,
    output: RgbImage,
    readings: Vec<OldLine>,
}

fn read(path: &Path, key: &str, tag: &str) -> Result<RgbImage> {
    let p = path.join(format!("{key}{tag}.png"));
    Ok(image::open(&p)
        .with_context(|| format!("读取 {}", p.display()))?
        .into_rgb8())
}
fn assess(root: &Path, case: &Fixture, src: &RgbImage, result: &Frames) -> Result<ResultRow> {
    let bg = read(root, &case.id, ".blank")?;
    let reference = read(root, &case.id, ".target")?;
    let readings = &result.readings;
    let redraw = score(&result.proof, src, &bg)?;
    let replacement = score(&result.output, &reference, &bg)?;
    let mut damaged = 0;
    for ((((s, a), b), t), blank) in src
        .pixels()
        .zip(result.proof.pixels())
        .zip(result.output.pixels())
        .zip(reference.pixels())
        .zip(bg.pixels())
    {
        if s == blank && t == blank && (a != blank || b != blank) {
            damaged += 1;
        }
    }
    Ok(ResultRow {
        lines: case.source.len(),
        detected: readings.len(),
        ocr_correct: case
            .source
            .iter()
            .zip(readings)
            .filter(|(expected, row)| **expected == row.text)
            .count(),
        redraw,
        replacement,
        outside_ink_damage: damaged,
        min_line_redraw: readings
            .iter()
            .map(|v| v.exact)
            .reduce(f64::min)
            .unwrap_or(0.),
        lines_below_99: readings.iter().filter(|v| v.exact < 0.99).count(),
    })
}

fn record(root: &Path, manifest: &Manifest, probe: &Path) -> Result<()> {
    let mut history = BTreeMap::new();
    for case in &manifest.cases {
        let key = &case.id;
        let src = read(root, key, "")?;
        ensure!(
            src == read(probe, key, "")?,
            "old screenshot differs for {key}"
        );
        let txt = format!("{key}.txt");
        ensure!(
            fs::read(root.join(&txt))? == fs::read(probe.join(&txt))?,
            "old TXT differs for {key}"
        );
        let result = Frames {
            proof: read(probe, key, ".proof")?,
            output: read(probe, key, ".out")?,
            readings: serde_json::from_slice::<OldProbe>(&fs::read(
                probe.join(format!("{key}.probe.json")),
            )?)?
            .lines,
        };
        history.insert(key, assess(root, case, &src, &result)?);
    }
    fs::write(
        root.join("baseline.json"),
        serde_json::to_vec_pretty(&history)?,
    )?;
    Ok(())
}

fn main() -> Result<()> {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = project.join("tests/lists");
    let manifest: Manifest = serde_json::from_slice(&fs::read(root.join("cases.json"))?)?;
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() == 2 && args[0] == "--record-baseline" {
        return record(&root, &manifest, Path::new(&args[1]));
    }
    let save_images = args.len() == 1 && args[0] == "--save-images";
    ensure!(
        args.is_empty() || save_images,
        "expected --save-images or --record-baseline <directory>"
    );
    let start = Instant::now();
    let mut ocr = open_ocr()?;
    let mut cases = vec![];
    let mut after = Aggregate::default();
    let mut before = Aggregate::default();
    let mut groups = BTreeMap::<String, (Aggregate, Aggregate)>::new();
    let previous: BTreeMap<String, ResultRow> =
        serde_json::from_slice(&fs::read(root.join("baseline.json"))?)?;
    for case in &manifest.cases {
        let stamp = Instant::now();
        let key = &case.id;
        let original = read(&root, key, "")?;
        let text_file = fs::read_to_string(root.join(format!("{key}.txt")))?;
        let words: Vec<_> = text_file.lines().collect();
        ensure!(
            words == case.replacement && words.len() == case.source.len(),
            "invalid list text for {key}"
        );
        let mut doc = analyze(
            &mut ocr,
            original,
            false,
            &AtomicBool::new(false),
            |_, _| {},
        )?;
        // Mirror the desktop editor's fixed text and limit for each cell.
        for (line, &replacement) in doc.lines.iter_mut().zip(&words) {
            line.tune.literal = Some(replacement.to_string());
            line.tune.limit = replacement.chars().count();
        }
        let page = paginate(&doc, &[], 0, false);
        let result = Frames {
            proof: render(&doc, &page, Mode::Proof),
            output: render(&doc, &page, Mode::Replace),
            readings: doc
                .lines
                .iter()
                .map(|l| OldLine {
                    text: l.text().to_string(),
                    exact: l.fit.exact,
                })
                .collect(),
        };
        if save_images {
            let images = project.join("reports/list-rendered");
            fs::create_dir_all(&images)?;
            result.proof.save(images.join(format!("{key}.proof.png")))?;
            result.output.save(images.join(format!("{key}.out.png")))?;
        }
        let row = assess(&root, case, &doc.source, &result)?;
        let old = previous.get(key).context("missing archived comparison")?;
        let group = groups.entry(case.subset.clone()).or_default();
        before.add(old);
        after.add(&row);
        group.0.add(old);
        group.1.add(&row);
        println!(
            "{key}  OCR {}/{}  redraw {}  replacement {}  {}",
            row.ocr_correct,
            row.lines,
            row.redraw.different,
            row.replacement.different,
            if row.ok() { "PASS" } else { "CHECK" }
        );
        cases.push(
            json!({"id":key,"name":case.name,"subset":case.subset,"previous":old,"current":row,
            "ok":row.ok(),"recognized":result.readings,"seconds":stamp.elapsed().as_secs_f64()}),
        );
    }
    let subsets = groups
        .into_iter()
        .map(|(k, (old, new))| (k, json!({"previous":old,"current":new})))
        .collect::<BTreeMap<_, _>>();
    let result = json!({"method":"Offline Edge list crops. RGB equality over output/reference ink union relative to a text-free screenshot, with icons and borders kept. Fixed replacement per cell. Row and tight subsets are crops of the same template rows.",
        "baseline_engine":"Anytext Rust 2.0.0 — original probe",
        "version":env!("CARGO_PKG_VERSION"),"time_seconds":start.elapsed().as_secs_f64(),
        "previous":before,"current":after,"subsets":subsets,"cases":cases,"ok":after.cases==after.passed});
    fs::create_dir_all(project.join("reports"))?;
    fs::write(
        project.join("reports/lists.json"),
        serde_json::to_vec_pretty(&result)?,
    )?;
    println!("{}", serde_json::to_string_pretty(&result["current"])?);
    ensure!(
        after.passed == after.cases,
        "some list samples failed the quality checks"
    );
    Ok(())
}
