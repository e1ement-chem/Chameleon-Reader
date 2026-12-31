//! Offline investigation of hard screenshots. Writes detailed measurements next to each input.
use anyhow::Result;
use chameleon::{
    analysis,
    reader::{self, Mode},
};
use serde_json::json;
use std::{fs, path::PathBuf, sync::atomic::AtomicBool};
fn main() -> Result<()> {
    let mut engine = analysis::open_ocr()?;
    let mut deep = false;
    for arg in std::env::args_os().skip(1) {
        if arg == "--deep" {
            deep = true;
            continue;
        }
        let path = PathBuf::from(arg);
        let now = std::time::Instant::now();
        let source = image::open(&path)?.into_rgb8();
        let mut doc = analysis::analyze(
            &mut engine,
            source,
            deep,
            &AtomicBool::new(false),
            |_, _| {},
        )?;
        let mut items = vec![];
        let substitute = fs::read_to_string(path.with_extension("txt")).ok();
        let targets: Vec<_> = substitute.as_deref().unwrap_or("").lines().collect();
        for (i, l) in doc.lines.iter_mut().enumerate() {
            let f = &l.fit;
            if let Some(s) = targets.get(i) {
                l.tune.literal = Some(s.to_string());
                l.tune.limit = s.chars().count();
            }
            println!(
                "{:02} {:7.3}% {:>20} {:5.2} {} m{:02} {:4},{:4} {:3}x{:2} {}",
                i,
                f.exact * 100.,
                f.face.family,
                f.face.size,
                f.face.weight,
                f.face.mode,
                l.ink.x,
                l.ink.y,
                l.ink.w,
                l.ink.h,
                l.text()
            );
            items.push(json!({"text":l.text(),"confidence":l.reading.score,"exact":f.exact,"sim":f.similarity,"mae":f.error,"face":f.face,"positions":f.positions,"baseline":f.baseline,"advance":f.advance,"fg":f.foreground,"bg":l.bg,"tracking":f.tracking,"ink":l.ink,"zone":l.zone,"styles":f.runs.len(),"alternatives":l.alternatives.iter().map(|r|&r.text).collect::<Vec<_>>(),"ocr_centers":l.reading.centers,"scores":l.reading.scores,"enabled":l.tune.enabled}));
        }
        let page = reader::paginate(&doc, &[], 0, false);
        let proof = reader::render(&doc, &page, Mode::Proof);
        let diff = proof
            .pixels()
            .zip(doc.source.pixels())
            .filter(|(a, b)| a != b)
            .count();
        proof.save(path.with_extension("proof.png"))?;
        reader::render(&doc, &page, Mode::Diff).save(path.with_extension("diff.png"))?;
        if substitute.is_some() {
            reader::render(&doc, &page, Mode::Replace).save(path.with_extension("out.png"))?
        }
        let summary = json!({"lines":items,"frames":doc.frames,"different":diff,"seconds":now.elapsed().as_secs_f64()});
        fs::write(
            path.with_extension("probe.json"),
            serde_json::to_vec_pretty(&summary)?,
        )?;
        println!(
            "{}  {diff} differences  {:.2}s",
            path.display(),
            now.elapsed().as_secs_f64()
        );
    }
    Ok(())
}
