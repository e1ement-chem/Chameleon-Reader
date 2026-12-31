//! A measurement probe that can also be compiled with the 5.3 source.
//! Never capture a desktop. Use the same repeated Han ink on every active row.
use anyhow::{Result, ensure};
use chameleon::{
    analysis,
    model::{Document, Rect},
    reader::{self, Mode, Page, Quality, Reader},
    reading::Reading,
    review,
};
use image::{Rgb, RgbImage};
use serde_json::{Value, json};
use std::{env, fs, path::Path, sync::atomic::AtomicBool};

fn stats(doc: &Document, page: &Page, img: &RgbImage, blank: &RgbImage, skip_title: bool) -> Value {
    let mut values = vec![];
    let mut all_ink = vec![];
    let mut collisions = 0;
    let mut residue = 0;
    let mut black = 0;
    let mut missing = 0;
    for (i, (l, r)) in doc.lines.iter().zip(&page.rows).enumerate() {
        if r.keep || !l.tune.enabled || r.positions.is_empty() {
            continue;
        }
        let area = l.zone.intersect(Rect::image(img));
        let body = !(skip_title && i == 0);
        let ink = |rgb: Rgb<u8>| (f64::from(l.bg[1]) - f64::from(rgb[1])).max(0.) / 220.;
        let mut mass = 0.;
        let mut old = 0;
        for y in area.y..area.bottom() {
            for x in area.x..area.right() {
                let at = (x as _, y as _);
                mass += ink(img[at]);
                if ink(blank[at]) > 0.08 {
                    old += 1
                }
                if ink(doc.source[at]) > 0.08 {
                    black += 1
                }
            }
        }
        let mut bad = 0;
        let mut min_pitch = 9999_f64;
        for (j, pair) in r.positions.windows(2).enumerate() {
            let advance = pair[1] - pair[0];
            min_pitch = min_pitch.min(advance);
            // These probes use upright, full-em ideographs throughout.
            let em = r.adaptive_run(j).map_or(l.fit.face.size, |s| s.face.size);
            if advance < em * 0.88 {
                bad += 1
            }
        }
        let per_char = mass / r.positions.len() as f64;
        if body {
            all_ink.push(per_char);
            collisions += bad;
            residue += old;
        }
        if per_char < 1. {
            missing += 1
        }
        values.push(json!({"i":i,"body":body,"rgb_mass":per_char,"leftover":old,"fit":l.fit.exact,
            "size":l.fit.face.size,"mode":l.fit.face.mode,"tracking":l.fit.tracking,
            "baseline":r.baseline,"runs":l.fit.runs.len(),"slots":r.positions.len(),"bad":bad,"min_pitch":min_pitch,
            "adaptive":r.adaptive.is_some()}));
    }
    all_ink.sort_by(f64::total_cmp);
    let median = all_ink[all_ink.len() / 2];
    let spread = (all_ink.last().unwrap() - all_ink[0]) / median.max(0.01);
    json!({"rows":values,"spread":spread,"min":all_ink[0],"max":all_ink.last(),"blank_residue":residue,
        "crowded":collisions,"missing":missing,"source_ink":black})
}
fn erase(doc: &Document, page: &Page) -> RgbImage {
    let mut empty = page.clone();
    for r in &mut empty.rows {
        if r.keep {
            continue;
        }
        r.positions.clear();
        r.text.clear();
        r.scales.clear();
        r.adaptive = None;
    }
    reader::render_with_quality(doc, &empty, Mode::Replace, Quality::Auto)
}
fn main() -> Result<()> {
    let args: Vec<_> = env::args_os().collect();
    let input = Path::new(&args[1]);
    let output = Path::new(&args[2]);
    fs::create_dir_all(output)?;
    let mut engine = analysis::open_ocr()?;
    let mut cases = vec![];
    for name in ["notes", "long", "report", "tight"] {
        let src = image::open(input.join(format!("{name}.png")))?.into_rgb8();
        let mut doc =
            analysis::analyze(&mut engine, src, true, &AtomicBool::new(false), |_, _| {})?;
        review::inspect(&mut doc);
        let n = doc.lines.iter().filter(|l| l.tune.enabled).count();
        ensure!(n >= 5, "too few lines");
        let settings = Reading::default();
        let repeated = Reader::new(&"国".repeat(1800), false);
        let page = settings.page(&repeated, &doc, 0);
        let plain = erase(&doc, &page);
        let img = reader::render_with_quality(&doc, &page, Mode::Replace, Quality::Auto);
        img.save(output.join(format!("{name}-ink.png")))?;
        plain.save(output.join(format!("{name}-empty.png")))?;
        let summary = stats(&doc, &page, &img, &plain, name == "report");
        if summary["blank_residue"] != 0 {
            for l in &doc.lines {
                let b = l.zone.intersect(Rect::image(&doc.source));
                for y in b.y..b.bottom() {
                    for x in b.x..b.right() {
                        let pt = (x as u32, y as u32);
                        if l.bg[1].saturating_sub(plain[pt][1]) > 18 {
                            println!(
                                "remain: x={x} y={y} ink={:?} zone={:?} grid={} x/adv={:?} lastpen={:?} last={:?} in={}",
                                l.ink,
                                l.zone,
                                doc.grid[pt][0],
                                l.fit.x + l.fit.advance,
                                l.fit.positions.last(),
                                l.text().chars().last(),
                                l.ink.contains(x, y)
                            );
                        }
                    }
                }
            }
        }
        let book=Reader::new(&"初秋的清晨，少年沿着河岸走到码头。山那边亮起了一盏又一盏灯，渡口的船正缓缓靠岸。他听得有人喊他的名字，便放下行囊，转过身去。".repeat(36),false);
        let book_page = settings.page(&book, &doc, 0);
        let body = reader::render_with_quality(&doc, &book_page, Mode::Replace, Quality::Auto);
        body.save(output.join(format!("{name}-story.png")))?;
        let source = doc
            .lines
            .iter()
            .map(|l| l.text())
            .collect::<Vec<_>>()
            .join("\n");
        let own = Reader::new(&source, true);
        let mut original = doc.clone();
        for l in &mut original.lines {
            l.tune.enabled = true
        }
        let own_page = settings.page(&own, &original, 0);
        let proof = reader::render(&original, &own_page, Mode::Proof);
        let proof_unchanged = proof == reader::render(&original, &book_page, Mode::Proof);
        let mut stress = doc.clone();
        // An explicit boundary stress, reported separately from OCR. Force a
        // short cell, as happens with fitted punctuation or narrow Latin slots.
        for l in &mut stress.lines {
            l.tune.tracking = -3.5;
        }
        let stressed = settings.page(&repeated, &stress, 0);
        let stresstext =
            reader::render_with_quality(&stress, &stressed, Mode::Replace, Quality::Auto);
        let tight = stats(&stress, &stressed, &stresstext, &plain, name == "report");
        stresstext.save(output.join(format!("{name}-stress.png")))?;
        let clean = |p: &Page, r: &Reader| {
            p.rows
                .iter()
                .filter(|row| !row.keep)
                .flat_map(|v| v.text.chars())
                .eq(r.text[..p.end].iter().copied())
        };
        let ok = clean(&page, &repeated)
            && clean(&book_page, &book)
            && clean(&stressed, &repeated)
            && proof_unchanged;
        println!(
            "{name} n={n} spread={} leftover={} compact={} stressed={} text={ok}",
            summary["spread"], summary["blank_residue"], summary["crowded"], tight["crowded"]
        );
        cases.push(json!({"name":name,"ok":ok,"observed":summary,"stress":tight,"enabled":n,"proof_unchanged":proof_unchanged}));
        fs::write(
            output.join("measure.json"),
            serde_json::to_vec_pretty(&json!({"version":env!("CARGO_PKG_VERSION"),"cases":cases}))?,
        )?;
    }
    Ok(())
}
