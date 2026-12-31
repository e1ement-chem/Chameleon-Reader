//! Black-box policy runner for synthetic test screenshots. The input directory
//! contains only numbered PNGs. Expected strings and rectangles are not read.
use anyhow::{Context, Result, ensure};
use chameleon::{
    analysis::{self, RecognitionCache},
    font_index,
    reader::{self, Mode, Quality, Reader},
    review,
};
use image::{ImageBuffer, Luma};
use serde_json::json;
use std::{
    fs,
    path::PathBuf,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

const NOVEL: &str = "清晨的河岸还有薄雾，石桥旁的船夫解开缆绳。小船擦过几片青绿的荷叶，\
木桨在平静的水面画出一道弧线。她把手里的地图折好，望着远处半山腰的白塔。\
沿街的面包店刚刚开门，玻璃窗上已经映出明亮的天光。";

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let input = PathBuf::from(args.next().context("expected input directory")?);
    let out = PathBuf::from(args.next().context("expected new output directory")?);
    ensure!(args.next().is_none(), "usage: policy_check INPUT OUTPUT");
    let mut files = fs::read_dir(input)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    files.sort();
    ensure!(!files.is_empty(), "empty fixture directory");
    ensure!(
        files.iter().all(|p| {
            p.extension().is_some_and(|s| s == "png")
                && p.file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        }),
        "input must contain only numbered PNGs"
    );
    fs::create_dir(&out)?;
    font_index::prewarm();
    review::prepare();
    let mut engine = analysis::open_ocr()?;
    let timer = Instant::now();
    while font_index::status().busy && timer.elapsed() < Duration::from_secs(60) {
        std::thread::sleep(Duration::from_millis(15));
    }
    let fonts = font_index::status();
    ensure!(fonts.ready, "font index unavailable");
    let text = NOVEL.repeat(128);
    let cancel = AtomicBool::new(false);
    for path in files {
        let id = path.file_stem().unwrap().to_string_lossy();
        let source = image::open(&path)?.into_rgb8();
        let (w, h) = source.dimensions();
        let start = Instant::now();
        let mut cache = RecognitionCache::default();
        let mut doc = cache.analyze(&mut engine, source, false, &cancel, |_, _| {})?;
        let before = doc.lines.iter().map(|l| l.tune.enabled).collect::<Vec<_>>();
        review::inspect(&mut doc);
        let page = Reader::new(&text, true).current(&doc);
        let output = reader::render_with_quality(&doc, &page, Mode::Replace, Quality::Auto);
        let elapsed = start.elapsed().as_secs_f64();
        let mut ownership = ImageBuffer::<Luma<u16>, Vec<u16>>::new(w, h);
        let mut collisions = 0;
        let mut events = vec![];
        for (i, (line, row)) in doc.lines.iter().zip(&page.rows).enumerate() {
            let slot = u16::try_from(i + 1)?;
            for (x, y, p) in line.erase.enumerate_pixels() {
                if p[0] == 0 {
                    continue;
                }
                let pixel = ownership.get_pixel_mut(line.ink.x as u32 + x, line.ink.y as u32 + y);
                if pixel[0] != 0 {
                    collisions += 1;
                }
                pixel[0] = slot;
            }
            let f = &line.fit;
            let record = json!({
                "id":slot,"ink":line.ink,"zone":line.zone,
                "text":line.text(),"confidence":line.reading.score,
                "weak_chars":line.reading.scores.iter().filter(|&&s|s<0.48).count(),
                "face":f.face,"exact":f.exact,"similarity":f.similarity,"mae":f.error,
                "before_review":before[i],"enabled":line.tune.enabled,
                "reason":line.review.reason,"coverage":line.review.coverage,
                "approximate":line.review.approximate,"keep":row.keep,
                "output":if row.keep {""}else{row.text.as_str()},"clipped":row.clipped,
            });
            events.push(record);
        }
        ensure!(events.len() == doc.lines.len(), "line/page mismatch");
        let meta = json!({
            "engine":env!("CARGO_PKG_VERSION"),"width":w,"height":h,"seconds":elapsed,
            "frame_cache_hits":cache.reused,"font_faces":fonts.faces,
            "mask_collisions":collisions,"quality":"Auto","deep":false,
            "consumed":page.end,"lines":events
        });
        fs::write(
            out.join(format!("{id}.json")),
            serde_json::to_vec_pretty(&meta)?,
        )?;
        output.save(out.join(format!("{id}.after.png")))?;
        ownership.save(out.join(format!("{id}.mask.png")))?;
        reader::render(&doc, &page, Mode::Proof).save(out.join(format!("{id}.proof.png")))?;
        println!(
            "{id} rows {} automatic {} elapsed {elapsed:.2}s",
            events.len(),
            doc.lines.iter().filter(|l| l.tune.enabled).count()
        );
    }
    Ok(())
}
