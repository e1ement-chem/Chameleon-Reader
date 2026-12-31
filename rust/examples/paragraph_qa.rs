//! Blind synthetic paragraph probe. The input directory contains one PNG.
//! The caller supplies replacement strings only after the proof is complete.
use anyhow::{Result, ensure};
use chameleon::{
    analysis,
    model::{Document, Rect},
    ocr::Ocr,
    pixels,
    reader::{self, Mode, Page, Quality, Reader},
    reading::{Reading, apply_source_limits},
    review,
};
use image::RgbImage;
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, Write},
    sync::atomic::AtomicBool,
    time::Instant,
};

fn read_back(engine: &mut Ocr, image: &RgbImage, doc: &Document) -> Result<Vec<String>> {
    let mut reads = Vec::new();
    for line in &doc.lines {
        let zone = line.zone.intersect(Rect::image(image));
        let mut area = Rect::default();
        for y in zone.y..zone.bottom() {
            for x in zone.x..zone.right() {
                let p = image[(x as u32, y as u32)];
                if (0..3).any(|c| p[c].abs_diff(line.bg[c]) > 12) {
                    let point = Rect::new(x, y, 1, 1);
                    area = if area.w == 0 {
                        point
                    } else {
                        area.union(point)
                    };
                }
            }
        }
        reads.push(if area.area() == 0 {
            String::new()
        } else {
            engine.read_line(&pixels::crop(image, area))?.0.text
        });
    }
    Ok(reads)
}

fn summarize(page: &Page) -> Value {
    let lines = page
        .rows
        .iter()
        .map(|r| json!({"text":r.text,"kept":r.keep,"clipped":r.clipped,"width":r.width}))
        .collect::<Vec<_>>();
    json!({"lines":lines,"end":page.end,"total":page.total})
}

fn main() -> Result<()> {
    let mut engine = analysis::open_ocr()?;
    let source = image::open("input.png")?.into_rgb8();
    let start = Instant::now();
    let mut doc = analysis::analyze(
        &mut engine,
        source,
        false,
        &AtomicBool::new(false),
        |_, _| {},
    )?;
    review::inspect(&mut doc);
    let elapsed = start.elapsed().as_secs_f64();
    // This extra workflow is the actual "use source character counts"
    // command. Commit its per-line limits before receiving any book text.
    let mut limited = doc.clone();
    let changed = apply_source_limits(&mut limited, true);
    let limits = limited
        .lines
        .iter()
        .map(|l| l.tune.limit)
        .collect::<Vec<_>>();
    ensure!(limited.lines.iter().all(|l| l.tune.literal.is_none()));
    let info=doc.lines.iter().map(|l|{
        let f=&l.fit;
        let spans=f.runs.iter().map(|r|json!([r.start,r.end,r.face.family,r.face.size,r.face.weight,r.face.mode,r.dy,r.lut[255]])).collect::<Vec<_>>();
        json!({
            "ink":l.ink,"zone":l.zone,"text":l.text(),"confidence":l.reading.score,
            "enabled":l.tune.enabled,"reason":l.review.reason,"approximate":l.review.approximate,
            "face":f.face,"x":f.x,"baseline":f.baseline,"advance":f.advance,"tracking":f.tracking,
            "foreground":f.foreground,"paper":l.bg,"fit_exact":f.exact,"error":f.error,
            "styles":spans,"pens":f.positions
        })
    }).collect::<Vec<_>>();
    let proof = reader::render(&doc, &Page::default(), Mode::Proof);
    let different = proof
        .pixels()
        .zip(doc.source.pixels())
        .filter(|(p, q)| p != q)
        .count();
    proof.save("proof.png")?;
    fs::write(
        "analysis.json",
        serde_json::to_vec_pretty(&json!({
            "elapsed_s":elapsed,"different":different,"version":env!("CARGO_PKG_VERSION"),"lines":info,
            "source_limits":limits,"limits_applied":changed
        }))?,
    )?;

    // No target pixels, DOM, reference labels or expected style metadata
    // are ever passed to the Rust process. Freeze recognition before input.
    println!("FITTED");
    io::stdout().flush()?;
    let mut request = String::new();
    io::stdin().read_line(&mut request)?;
    let targets: Vec<String> = serde_json::from_str(&request)?;
    ensure!(!targets.is_empty(), "missing replacements");

    let text = targets.join("\n");
    let reading = Reading::default();
    let book = Reader::new(&reader::decode(text.as_bytes())?, true);
    let from_source = reading.page(&book, &limited, 0);
    reader::render_with_quality(&limited, &from_source, Mode::Replace, Quality::Auto)
        .save("source_limits.png")?;
    let flow = reading.page(&Reader::new(&text, false), &doc, 0);
    let paragraphs = reading.page(&Reader::new(&text, true), &doc, 0);
    for (name, page) in [("flow", &flow), ("paragraphs", &paragraphs)] {
        reader::render_with_quality(&doc, page, Mode::Replace, Quality::Auto)
            .save(format!("{name}.png"))?;
    }

    // Equal character counts, paired by detection order, never by OCR or
    // similarity to an answer. The foreground approval decision is retained.
    for (line, new) in doc.lines.iter_mut().zip(&targets) {
        line.tune.limit = new.chars().count();
        line.tune.literal = Some(new.clone());
    }
    let slots = reader::paginate(&doc, &[], 0, false);
    let t = Instant::now();
    let auto = reader::render_with_quality(&doc, &slots, Mode::Replace, Quality::Auto);
    let render_us = t.elapsed().as_micros();
    auto.save("auto.png")?;
    reader::render_with_quality(&doc, &slots, Mode::Replace, Quality::Match).save("match.png")?;
    let readback = read_back(&mut engine, &auto, &doc)?;
    // Diagnostic only. Never counted as the result of automatic approval.
    for line in &mut doc.lines {
        line.tune.enabled = true;
    }
    let forced = reader::paginate(&doc, &[], 0, false);
    reader::render_with_quality(&doc, &forced, Mode::Replace, Quality::Auto).save("forced.png")?;
    fs::write(
        "outputs.json",
        serde_json::to_vec_pretty(&json!({
            "auto":summarize(&slots),"flow":summarize(&flow),"paragraphs":summarize(&paragraphs),
            "source_limits":summarize(&from_source),
            "auto_readback":readback,"render_us":render_us
        }))?,
    )?;
    Ok(())
}
