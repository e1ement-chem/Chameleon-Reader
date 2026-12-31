//! Rendering-only acceptance tests: supply the exact transcription and ink
//! region, just as when a user types a correction into the line inspector.
//! End-to-end OCR is tested separately.
use crate::{
    analysis::{analyze_line, open_ocr},
    model::{Document, Rect},
    ocr::Ocr,
    pixels::{crop, pixel_scores},
    reader::{Mode, paginate, render},
    vision::manual_line,
};
use image::{GrayImage, RgbImage};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::PathBuf};

#[derive(Deserialize)]
struct Group {
    stem: String,
    kind: String,
    rows: Vec<Input>,
}
#[derive(Deserialize)]
struct Input {
    y: i32,
    end: i32,
    source: String,
    replacement: String,
    style: String,
    before_proof: f64,
    before_replacement: f64,
}
fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fonts")
}
fn groups() -> Vec<Group> {
    serde_json::from_slice(&fs::read(root().join("manifest.json")).unwrap()).unwrap()
}

fn measure(ocr: &mut Ocr, group: &Group, index: usize) -> Value {
    let input = &group.rows[index];
    let path = root().join(&group.stem);
    let source = image::open(path.with_file_name(format!("{}.png", group.stem)))
        .unwrap()
        .into_rgb8();
    let rect = Rect::new(0, input.y, source.width() as i32, input.end - input.y);
    let source = crop(&source, rect);
    let grid = GrayImage::new(source.width(), source.height());
    let mut line = manual_line(&source, Rect::image(&source), &grid).unwrap();
    analyze_line(
        &mut line,
        &source,
        ocr,
        &[],
        false,
        Some(input.source.clone()),
    )
    .unwrap();
    line.tune.limit = 100;
    let doc = Document {
        source,
        lines: vec![line],
        grid,
        ..Document::default()
    };
    let page = paginate(
        &doc,
        &input.replacement.chars().collect::<Vec<_>>(),
        0,
        true,
    );
    let proof = render(&doc, &page, Mode::Proof);
    let result = render(&doc, &page, Mode::Replace);
    let reference = image::open(path.with_file_name(format!("{}.target.png", group.stem)))
        .unwrap()
        .into_rgb8();
    let target = crop(&reference, rect);
    let score = |a: &RgbImage, b: &RgbImage| {
        let (exact, _, mae, n) = pixel_scores(a, b, doc.source.get_pixel(0, 0).0);
        json!({"ink":n,"different":((1.-exact)*n as f64).round() as usize,"exact":exact,"mae":mae})
    };
    let f = &doc.lines[0].fit;
    json!({"index":index,"style":input.style,"source":input.source,"replacement":input.replacement,
           "before_redraw":input.before_proof,"before_replacement":input.before_replacement,
           "redraw":score(&proof,&doc.source),"new":score(&result,&target),
           "face":f.face,"origin":f.x,"tracking":f.tracking,"baseline":f.baseline,"logical_ppem":f.latin_ppem})
}

#[test]
fn short_cjk_and_proportional_labels() {
    let cases = groups();
    let mut ocr = open_ocr().unwrap();
    for (name, index) in [
        ("short-1.25", 14),
        ("labels-1.0625", 17),
        ("latin-1", 2),
        ("bold-1.0625", 19),
        ("mixed-1.0625", 5),
    ] {
        let group = cases.iter().find(|g| g.stem == name).unwrap();
        let row = measure(&mut ocr, group, index);
        for field in ["redraw", "new"] {
            assert!(
                row[field]["exact"].as_f64().unwrap() >= 0.99,
                "{name}: {row}"
            );
        }
    }
}

#[test]
fn ordinal_single_digit_fractional_origin() {
    let src = image::load_from_memory(include_bytes!("digit.png"))
        .unwrap()
        .into_rgb8();
    let grid = GrayImage::new(src.width(), src.height());
    let mut l = manual_line(&src, Rect::image(&src), &grid).unwrap();
    l.reading.text = "1".to_owned();
    l.fit = crate::fitting::fit_line(&l, &src, &[], false);
    let doc = Document {
        source: src,
        grid,
        lines: vec![l],
        ..Document::default()
    };
    assert_eq!(render(&doc, &Default::default(), Mode::Proof), doc.source);
}

#[test]
#[ignore = "all 588 isolated font and layout stress cases"]
fn isolated_font_report() {
    let cases = groups();
    let mut records = Vec::new();
    let threads = std::env::var("ANYTEXT_FONT_THREADS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(2usize)
        .clamp(1, 4);
    std::thread::scope(|scope| {
        let mut tasks = vec![];
        for worker in 0..threads {
            let cases = &cases;
            tasks.push(scope.spawn(move || {
                let mut ocr = open_ocr().unwrap();
                let mut rows = vec![];
                for group in cases.iter().skip(worker).step_by(threads) {
                    let results: Vec<_> = (0..group.rows.len())
                        .map(|i| measure(&mut ocr, group, i))
                        .collect();
                    let n = results.len();
                    let pass = |key: &str| {
                        results
                            .iter()
                            .filter(|r| r[key]["exact"].as_f64().unwrap() >= 0.99)
                            .count()
                    };
                    println!(
                        "{} {}/{} proof >=99%, {}/{} replacement >=99%",
                        group.stem,
                        pass("redraw"),
                        n,
                        pass("new"),
                        n
                    );
                    rows.push((group.stem.clone(), group.kind.clone(), results));
                }
                rows
            }));
        }
        for job in tasks {
            records.extend(job.join().unwrap());
        }
    });
    records.sort_by(|a, b| a.0.cmp(&b.0));
    let mut summary = BTreeMap::<String, [u64; 9]>::new();
    let mut measurements = BTreeMap::new();
    for (stem, kind, rows) in records {
        for r in &rows {
            for key in [kind.as_str(), "overall"] {
                let row = summary.entry(key.into()).or_default();
                row[0] += 1;
                for (i, k) in ["redraw", "new"].into_iter().enumerate() {
                    row[1 + i] += u64::from(
                        r[["before_redraw", "before_replacement"][i]]
                            .as_f64()
                            .unwrap()
                            >= 0.99,
                    );
                    row[3 + i] += u64::from(r[k]["exact"].as_f64().unwrap() >= 0.99);
                    row[5 + i * 2] += r[k]["ink"].as_u64().unwrap();
                    row[6 + i * 2] += r[k]["different"].as_u64().unwrap();
                }
            }
        }
        measurements.insert(stem, rows);
    }
    let mut totals = BTreeMap::new();
    for (k, row) in summary {
        let info = json!({"rows":row[0],"baseline_proof_rows_ge99":row[1],"baseline_new_rows_ge99":row[2],
            "proof_rows_ge99":row[3],"new_rows_ge99":row[4],"proof_ink":row[5],"proof_different":row[6],
            "new_ink":row[7],"new_different":row[8]});
        println!("{k} {info}");
        totals.insert(k, info);
    }
    let result = json!({"method":"One corrected text run per Edge row; no OCR or peer hints. Threshold is strict RGB over the union of ink. Historical baseline from 2.0 font-only trials rounded to four decimals.","summary":totals,"groups":measurements});
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("reports/fonts.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, serde_json::to_vec_pretty(&result).unwrap()).unwrap();
}
