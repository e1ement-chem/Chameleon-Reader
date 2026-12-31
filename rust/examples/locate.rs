//! Reproducible, isolated region-seeking exercise. Takes a template PNG and
//! fresh window images. There is no expected position input to the matcher.
use chameleon::{
    analysis,
    locator::LayoutMemory,
    model::{Document, Rect},
    vision,
};
use serde_json::json;
use std::{env, path::PathBuf, sync::atomic::AtomicBool, time::Instant};
fn main() -> anyhow::Result<()> {
    let files = env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    anyhow::ensure!(files.len() > 1, "template and one or more layouts needed");
    let mut ocr = analysis::open_ocr()?;
    let first = image::open(&files[0])?.into_rgb8();
    let doc = analysis::analyze(&mut ocr, first, false, &AtomicBool::new(false), |_, _| {})?;
    let signature = LayoutMemory::from_document(&doc, 96);
    let bounds = Rect::image(&doc.source);
    let guess = Rect::new(24, 40, bounds.w, bounds.h);
    let mut checks = vec![];
    for file in &files[1..] {
        let fresh = image::open(file)?.into_rgb8();
        let now = Instant::now();
        let (lines, _, _) = vision::locate(&fresh, &mut ocr)?;
        let detect = now.elapsed();
        let result = signature.locate(Rect::image(&fresh), &lines, guess, 96);
        checks.push(
            json!({"proposed":result,"detected":lines.len(),"detect_ms":detect.as_secs_f64()*1000.,
            "search_ms":(now.elapsed()-detect).as_secs_f64()*1000.}),
        );
    }
    // Run a negative check with no source text or template marks.
    let empty = LayoutMemory::from_document(&Document::default(), 96);
    assert!(!empty.locate(bounds, &[], guess, 96).confident);
    println!("{}", serde_json::to_string(&checks)?);
    Ok(())
}
