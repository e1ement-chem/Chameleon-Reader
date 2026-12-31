//! Console-only timing probes. Run each test in its own release process and
//! take medians across three launches. No benchmark files are overwritten.
use crate::{
    analysis::{self, RecognitionCache},
    fitting, font_index,
    model::{Document, Face, Rect},
    pixels::{colorize, crop, linear_lut, pixel_scores, row_mask},
    reader::{Mode, paginate, render},
    vision,
};
use image::{GrayImage, RgbImage};
use serde_json::Value;
use std::{
    path::Path,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

fn warm() {
    font_index::prewarm();
    while font_index::status().busy {
        std::thread::sleep(Duration::from_millis(2));
    }
    let state = font_index::status();
    assert!(state.ready, "{state:?}");
    println!("index {state:?}");
}

#[test]
#[ignore = "timing probe for the four fixed, corrected-text groups"]
fn benchmark_fitting_88() {
    measure_groups(false);
}

#[test]
#[ignore = "timing probe for six corrected Chinese paragraphs with adjacent style reuse"]
fn benchmark_paragraphs_36() {
    measure_groups(true);
}

fn measure_groups(paragraph: bool) {
    warm();
    let mut dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fonts");
    if paragraph {
        dir.push("paragraph");
    }
    let cases: Value =
        serde_json::from_slice(&std::fs::read(dir.join("manifest.json")).unwrap()).unwrap();
    let passes = if std::env::var_os("CHAMELEON_BENCH_REPEAT").is_some() {
        2
    } else {
        1
    };
    for pass in 1..=passes {
        println!("pass {pass}");
        let (mut total, mut proof, mut changed, mut elapsed) = (0, 0, 0, 0.);
        for case in cases.as_array().unwrap() {
            let key = case["stem"].as_str().unwrap();
            if !paragraph && !matches!(key, "short-1.0625" | "cjk-1" | "labels-1" | "latin-1.25") {
                continue;
            }
            let source = image::open(dir.join(format!("{key}.png")))
                .unwrap()
                .to_rgb8();
            let target = image::open(dir.join(format!("{key}.target.png")))
                .unwrap()
                .to_rgb8();
            let mut ms = 0.;
            let mut prior = Vec::new();
            for row in case["rows"].as_array().unwrap() {
                let y = row["y"].as_i64().unwrap() as i32;
                let area = Rect::new(
                    0,
                    y,
                    source.width() as i32,
                    row["end"].as_i64().unwrap() as i32 - y,
                );
                let original = crop(&source, area);
                let grid = GrayImage::new(original.width(), original.height());
                let mut line =
                    vision::manual_line(&original, Rect::image(&original), &grid).unwrap();
                line.reading.text = row["source"].as_str().unwrap().to_owned();
                line.reading.score = 1.;
                line.tune.limit = 100;
                let start = Instant::now();
                line.fit = fitting::fit_line(&line, &original, &prior, false);
                ms += start.elapsed().as_secs_f64() * 1000.;
                if paragraph && line.fit.similarity > 0.95 {
                    prior.retain(|f| f != &line.fit.face);
                    prior.insert(0, line.fit.face.clone());
                    prior.truncate(8);
                }
                let paper = line.bg;
                let doc = Document {
                    source: original,
                    lines: vec![line],
                    grid,
                    ..Default::default()
                };
                let next = row["replacement"]
                    .as_str()
                    .unwrap()
                    .chars()
                    .collect::<Vec<_>>();
                let page = paginate(&doc, &next, 0, true);
                let a = pixel_scores(&render(&doc, &page, Mode::Proof), &doc.source, paper).0;
                let b = pixel_scores(
                    &render(&doc, &page, Mode::Replace),
                    &crop(&target, area),
                    paper,
                )
                .0;
                proof += usize::from(a >= 0.99);
                changed += usize::from(b >= 0.99);
                total += 1;
            }
            println!("{key} {ms:.2} ms");
            elapsed += ms;
        }
        println!(
            "total {elapsed:.2} ms, proof >=99% {proof}/{total}, replacement >=99% {changed}/{total}"
        );
        assert_eq!(total, if paragraph { 36 } else { 88 });
        assert_eq!((proof, changed), (total, total));
    }
}

fn frame(name: &str) -> RgbImage {
    let face = Face::new(name, 17., 400, 113);
    let mut source = RgbImage::new(430, 168);
    let lut = linear_lut([247, 248, 250], [38; 3]);
    for (i, text) in [
        "办公室的窗外是一条安静的街道。",
        "我拿着文件沿着长廊继续向前走。",
        "会议室里传来轻声交谈的声音。",
        "桌上放着几本刚刚送到的杂志。",
        "同事正在整理本周的工作记录。",
        "下午的阳光落在白色的纸面上。",
    ]
    .into_iter()
    .enumerate()
    {
        let chars = text.chars().collect::<Vec<_>>();
        let pens = (0..chars.len())
            .map(|n| 8. + 17. * n as f64)
            .collect::<Vec<_>>();
        let mask = row_mask(Rect::new(0, 0, 430, 28), &face, &chars, &pens, 21, true);
        image::imageops::replace(&mut source, &colorize(&mask, &lut), 0, 28 * i as i64);
    }
    source
}

#[test]
#[ignore = "timing probe for three synthetic six-row screenshots"]
fn benchmark_ocr_frames() {
    warm();
    let cached = std::env::var_os("CHAMELEON_BENCH_CACHE").is_some();
    let mut ocr = analysis::open_ocr().unwrap();
    for family in ["MiSans", "Microsoft YaHei", "STZhongsong"] {
        let source = frame(family);
        let mut memory = RecognitionCache::default();
        for pass in 1..=2 {
            let cancel = AtomicBool::new(false);
            let start = Instant::now();
            let doc = if cached {
                memory.analyze(&mut ocr, source.clone(), false, &cancel, |_, _| {})
            } else {
                analysis::analyze(&mut ocr, source.clone(), false, &cancel, |_, _| {})
            }
            .unwrap();
            let ms = start.elapsed().as_secs_f64() * 1000.;
            let exact = pixel_scores(
                &render(&doc, &Default::default(), Mode::Proof),
                &source,
                [247, 248, 250],
            )
            .0;
            println!(
                "{family} cache={cached} pass={pass} {ms:.3} ms, {} rows, exact={exact:.6}",
                doc.lines.len()
            );
        }
    }
}
