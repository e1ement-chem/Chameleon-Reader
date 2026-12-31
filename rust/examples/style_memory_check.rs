//! Offline, one-process-per-case probe. Run via tools/style_memory_check.py.
//! Only reads the synthetic Edge fixtures. No desktop windows or capture.
use anyhow::{Result, ensure};
use chameleon::{
    analysis::{self, RecognitionCache, style_memory},
    font_index,
    model::{Document, Rect},
    pixels::{crop, pixel_scores},
    reader::{Mode, paginate, render},
    vision,
};
use image::{GrayImage, RgbImage};
use serde::Deserialize;
use serde_json::json;
use std::{
    env, fs,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

#[derive(Deserialize)]
struct Group {
    stem: String,
    rows: Vec<Row>,
}

#[derive(Deserialize)]
struct Row {
    y: i32,
    end: i32,
    source: String,
    replacement: String,
}

fn check_profile() -> Result<()> {
    let root = PathBuf::from(env::var("LOCALAPPDATA")?);
    ensure!(
        root.is_absolute()
            && root
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|name| name.starts_with("chameleon-style-"))
            && root.join("isolated-test-profile").is_file(),
        "Run via tools/style_memory_check.py with its isolated test profile"
    );
    Ok(())
}

// Ephemeral checks for byte-identical renderings of these test fixtures.
// These are sent to the driver on stdout only, never to the style cache.
fn compare(a: &RgbImage, b: &RgbImage) -> (u64, f64) {
    let mut h = DefaultHasher::new();
    a.as_raw().hash(&mut h);
    (h.finish(), pixel_scores(a, b, b.get_pixel(0, 0).0).0)
}

fn main() -> Result<()> {
    check_profile()?;
    let args: Vec<_> = env::args().collect();
    ensure!(args.len() == 3);
    let group = args[1].as_str();
    let enabled = args[2] == "on";
    style_memory::set_enabled(enabled);
    font_index::prewarm();
    while font_index::status().busy {
        std::thread::sleep(Duration::from_millis(2));
    }
    ensure!(font_index::status().ready);
    let before = style_memory::stats();
    let mut ocr = analysis::open_ocr()?;
    let mut dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fonts");
    if !matches!(group, "latin_seed" | "latin_new" | "suite" | "suite88") {
        dir.push("paragraph");
    }
    let cases: Vec<Group> = serde_json::from_slice(&fs::read(dir.join("manifest.json"))?)?;
    let mut rows = Vec::new();
    let mut total = Duration::ZERO;
    for case in cases {
        let name = case.stem.as_str();
        let selected = match group {
            "latin_seed" | "latin_new" => name == "latin-1.25",
            "suite88" => matches!(name, "short-1.0625" | "cjk-1" | "labels-1" | "latin-1.25"),
            "wrong_seed" => name == "yahei17",
            "wrong" => name == "deng17",
            "clear" | "status" => false,
            "seed" | "new" | "ocr_seed" | "ocr_new" | "suite" => true,
            _ => anyhow::bail!("invalid case"),
        };
        if !selected {
            continue;
        }
        let mut src = image::open(dir.join(format!("{name}.png")))?.into_rgb8();
        let mut target = image::open(dir.join(format!("{name}.target.png")))?.into_rgb8();
        if group == "latin_new" {
            std::mem::swap(&mut src, &mut target);
        }
        if group.starts_with("ocr_") {
            let first = group == "ocr_seed";
            let y = if first { 0 } else { case.rows[0].end };
            let end = if first {
                case.rows[0].end
            } else {
                src.height() as i32
            };
            let frame = crop(&src, Rect::new(0, y, src.width() as i32, end - y));
            let mut memory = RecognitionCache::default();
            let cancel = AtomicBool::new(false);
            let start = Instant::now();
            let doc = memory.analyze(&mut ocr, frame, false, &cancel, |_, _| {})?;
            let time = start.elapsed();
            ensure!(memory.reused == 0);
            total += time;
            let proof = render(&doc, &Default::default(), Mode::Proof);
            let expected = case
                .rows
                .iter()
                .filter(|r| r.y >= y && r.end <= end)
                .map(|r| r.source.as_str())
                .collect::<Vec<_>>();
            let correct = doc
                .lines
                .iter()
                .zip(expected)
                .filter(|(l, s)| l.text() == *s)
                .count();
            rows.push(
                json!({"id":name, "detected":doc.lines.len(), "correct":correct,
                "proof":compare(&proof,&doc.source), "us":time.as_micros()}),
            );
            continue;
        }
        for (i, row) in case.rows.into_iter().enumerate() {
            if (i == 0 && matches!(group, "new" | "wrong"))
                || (i != 0 && matches!(group, "seed" | "wrong_seed"))
                || (i > 1 && group == "wrong")
            {
                continue;
            }
            let area = Rect::new(0, row.y, src.width() as i32, row.end - row.y);
            let source = crop(&src, area);
            let grid = GrayImage::new(source.width(), source.height());
            let mut line = vision::manual_line(&source, Rect::image(&source), &grid)
                .ok_or_else(|| anyhow::anyhow!("missing fixture row {name} {i}"))?;
            let (text, other) = if group == "latin_new" {
                (row.replacement, row.source)
            } else {
                (row.source, row.replacement)
            };
            let old_hits = style_memory::stats().hits;
            let start = Instant::now();
            analysis::analyze_line(&mut line, &source, &mut ocr, &[], false, Some(text))?;
            let time = start.elapsed();
            total += time;
            let hit = style_memory::stats().hits > old_hits;
            line.tune.limit = 100;
            let doc = Document {
                source,
                grid,
                lines: vec![line],
                ..Default::default()
            };
            let page = paginate(&doc, &other.chars().collect::<Vec<_>>(), 0, true);
            let proof = render(&doc, &page, Mode::Proof);
            let new = render(&doc, &page, Mode::Replace);
            let f = &doc.lines[0].fit;
            rows.push(
                json!({"id":format!("{name}/{i}"),"face":f.face, "tracking":f.tracking, "hit":hit,
                "proof":compare(&proof,&doc.source),"replacement":compare(&new,&crop(&target,area)),
                "us":time.as_micros()}),
            );
        }
    }
    if group == "clear" {
        style_memory::clear()?;
    }
    let s = style_memory::stats();
    ensure!(
        s.enabled == enabled && s.last_error.is_none() && s.entries <= s.capacity && s.bytes <= 984,
        "{s:?}"
    );
    println!(
        "{}",
        json!({"group":group, "enabled":enabled, "loaded":before.entries,
        "entries":s.entries, "bytes":s.bytes,"hits":s.hits,"attempts":s.attempts,
        "ms": total.as_secs_f64()*1000.,"rows":rows})
    );
    Ok(())
}
