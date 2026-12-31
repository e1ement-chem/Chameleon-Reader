//! In-memory local diagnostic. Print scores and counters only, never file paths,
//! screenshots, OCR strings, individual glyphs, or per-character coordinates.
use anyhow::{Result, ensure};
use chameleon::{
    analysis::{self, RecognitionCache},
    desktop, font_index, review,
};
use serde_json::json;
use std::{
    io::{Cursor, Read},
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};
fn main() -> Result<()> {
    desktop::dpi_aware();
    let mut args = std::env::args_os().skip(1);
    let file = args
        .next()
        .ok_or_else(|| anyhow::anyhow!("pass a local diagnostic ZIP"))?;
    let flags: Vec<_> = args.collect();
    let deep = flags.iter().any(|s| s == "--deep");
    let study = flags.iter().any(|s| s == "--study");
    let mut zip = zip::ZipArchive::new(std::fs::File::open(file)?)?;
    let mut data = vec![];
    zip.by_name("source.png")?
        .take(48 * 1024 * 1024)
        .read_to_end(&mut data)?;
    let (w, h) = image::ImageReader::with_format(Cursor::new(&data), image::ImageFormat::Png)
        .into_dimensions()?;
    ensure!(
        w > 0 && h > 0 && w <= 16384 && h <= 16384 && w * h <= 16_777_216,
        "invalid dimensions"
    );
    let src = image::load_from_memory_with_format(&data, image::ImageFormat::Png)?.into_rgb8();
    font_index::prewarm();
    let mut engine = analysis::open_ocr()?;
    let start = Instant::now();
    while font_index::status().busy && start.elapsed() < Duration::from_secs(40) {
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut cache = RecognitionCache::default();
    let cancel = AtomicBool::new(false);
    let mut measurements = vec![];
    let mut validation = serde_json::Value::Null;
    for pass in 0..2 {
        let begin = Instant::now();
        let mut doc = cache.analyze(&mut engine, src.clone(), deep, &cancel, |_, _| {})?;
        review::inspect(&mut doc);
        let result: Vec<_> = doc
            .lines
            .iter()
            .enumerate()
            .map(|(i, l)| {
                json!({
                    "row":i+1,"original_redraw":l.fit.exact, "pixel_similarity":l.fit.similarity,
                    "automatic_replace":l.tune.enabled, "kept_reason":l.review.reason,
                    "has_uniform_ink":l.fit.uniform_replacement.is_some(),
                    "font_class":match l.fit.face.family.as_str() {
                        "Microsoft YaHei"|"Microsoft YaHei UI"|"SimSun"|"DengXian"|"SimHei"|"KaiTi"|"FangSong"|"Arial"|"Segoe UI"|"Calibri"|"Microsoft JhengHei"|"Times New Roman"|"MiSans"|"PingFang SC"|"Source Han Sans SC"|"Source Han Sans CN"|"HarmonyOS Sans SC" => l.fit.face.family.as_str(),
                        s if font_index::is_bundled(s)=>"bundled",
                        _=>"other"
                    },
                    "weight":l.fit.face.weight, "mode":l.fit.face.mode, "size":l.fit.face.size, "tracking":l.fit.tracking,
                    "conf":l.reading.score,"style_runs":l.fit.runs.len(), "foreground_est":l.fg,"foreground_fit":l.fit.foreground,
                    "contrast": (0..3).map(|j|l.fg[j].abs_diff(l.bg[j])).max(),
                    "lcd":l.erase.enumerate_pixels().filter(|(x,y,m)|{
                        let p=doc.source[(l.ink.x as u32+x,l.ink.y as u32+y)];
                        m[0]!=0 && p[0].abs_diff(p[2])>20
                    }).count() as f64/l.erase.pixels().filter(|m|m[0]!=0).count().max(1) as f64,
                    "ink_colors":l.erase.enumerate_pixels().filter(|(_,_,m)|m[0]!=0).map(|(x,y,_)|doc.source[(l.ink.x as u32+x,l.ink.y as u32+y)].0).collect::<std::collections::HashSet<_>>().len(),
                    "background_flat":l.fill.pixels().all(|p|p.0==l.bg),
                    "is_mixed":!l.text().is_ascii()&&l.text().chars().any(|c|c.is_ascii_alphanumeric())
                })
            })
            .collect();
        measurements.push(json!({"elapsed_ms":begin.elapsed().as_secs_f64()*1000.,"reused":cache.reused,"results":result}));
        if study && pass == 0 {
            use chameleon::reader::{Mode, Page, Quality, Row, render_with_quality};
            let rows = doc
                .lines
                .iter()
                .map(|l| {
                    let f = &l.fit;
                    Row {
                        text: l.text().into(),
                        positions: f.positions.clone(),
                        baseline: f.baseline,
                        keep: f.uniform_replacement.is_none(),
                        ..Default::default()
                    }
                })
                .collect();
            let page = Page {
                rows,
                ..Default::default()
            };
            let before = render_with_quality(&doc, &page, Mode::Replace, Quality::Clear);
            let after = render_with_quality(&doc, &page, Mode::Replace, Quality::Auto);
            let mut abs = [0i64; 2];
            let mut exact = [0u64; 2];
            let mut n = 0;
            for ((a, b), orig) in before.pixels().zip(after.pixels()).zip(src.pixels()) {
                if a == b {
                    continue;
                }
                n += 1;
                for (j, p) in [a, b].into_iter().enumerate() {
                    exact[j] += u64::from(p == orig);
                    for k in 0..3 {
                        abs[j] += i64::from(p[k].abs_diff(orig[k]))
                    }
                }
            }
            let fitted = render_with_quality(&doc, &page, Mode::Replace, Quality::Match);
            let mut all = 0;
            let mut correct = [0u64; 3];
            let mut total = [0i64; 3];
            for l in &doc.lines {
                if l.fit.uniform_replacement.is_none() {
                    continue;
                }
                let region = l
                    .ink
                    .pad(3, 3)
                    .intersect(l.zone)
                    .intersect(chameleon::model::Rect::image(&src));
                for y in region.y..region.bottom() {
                    for x in region.x..region.right() {
                        let p = (x as u32, y as u32);
                        if src[p].0 == l.bg
                            && before[p].0 == l.bg
                            && after[p].0 == l.bg
                            && fitted[p].0 == l.bg
                        {
                            continue;
                        }
                        all += 1;
                        for (j, s) in [before[p], after[p], fitted[p]].into_iter().enumerate() {
                            correct[j] += u64::from(s == src[p]);
                            for k in 0..3 {
                                total[j] += i64::from(s[k].abs_diff(src[p][k]))
                            }
                        }
                    }
                }
            }
            validation = json!({"on_different_pixels_only":n,"absolute_rgb_before_after":abs,"fully_correct_before_after":exact,
              "all_ink_union":all,"full_area_absolute_rgb_clear_adaptive_match":total,"full_area_exact_clear_adaptive_match":correct});
        }
    }
    println!(
        "{}",
        serde_json::to_string_pretty(
            &json!({"version":env!("CARGO_PKG_VERSION"),"deep":deep,"measurements":measurements,"study":validation})
        )?
    );
    Ok(())
}
