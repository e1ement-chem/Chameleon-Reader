//! Verify the interactive application's automatic policy independently from
//! the raw font accuracy benchmark. A weak redraw alone cannot veto clear text.
use chameleon::{analysis, font_index, model::Document, reader, review};
use image::RgbImage;
use std::{
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};
fn sample() -> RgbImage {
    image::load_from_memory(include_bytes!("../assets/example.png"))
        .unwrap()
        .into_rgb8()
}
#[test]
fn unchanged_rows_are_reused_and_readable_blurred_text_is_enabled() {
    let cancel = AtomicBool::new(false);
    font_index::prewarm();
    let mut engine = analysis::open_ocr().unwrap();
    let origin = Instant::now();
    while font_index::status().busy && origin.elapsed() < Duration::from_secs(60) {
        std::thread::sleep(Duration::from_millis(40));
    }
    let mut cache = analysis::RecognitionCache::default();
    let mut calls = Vec::new();
    let mut run = |cache: &mut analysis::RecognitionCache, image: RgbImage| -> Document {
        let now = Instant::now();
        let mut doc = cache
            .analyze(&mut engine, image, false, &cancel, |_, _| {})
            .unwrap();
        review::inspect(&mut doc);
        calls.push((now.elapsed().as_secs_f64() * 1000., cache.reused));
        doc
    };
    let mut source = sample();
    let clean = run(&mut cache, source.clone());
    assert_eq!(clean.lines.len(), 5);
    assert!(clean.lines.iter().all(|l| l.tune.enabled));
    let snapshot = cache.matching_frame(&source, false).unwrap();
    assert_eq!(snapshot.lines.len(), 5);
    assert!(cache.matching_frame(&source, true).is_none());
    let mut updated = source.clone();
    updated.get_pixel_mut(0, 0).0[0] ^= 1;
    assert!(cache.matching_frame(&updated, false).is_none());
    let same = run(&mut cache, source.clone());
    assert_eq!(cache.reused, 5);
    let text: Vec<_> = include_str!("../assets/sample.txt").chars().collect();
    let rendered = |doc: &Document| {
        let page = reader::paginate(doc, &text, 0, false);
        reader::render(doc, &page, reader::Mode::Replace)
    };
    assert_eq!(rendered(&clean), rendered(&same));
    let row = image::imageops::crop_imm(&source, 0, 44, 514, 32).to_image();
    image::imageops::replace(&mut source, &image::imageops::blur(&row, 0.75), 0, 44);
    let edited = run(&mut cache, source.clone());
    assert_eq!(edited.lines.len(), 5);
    assert_eq!(cache.reused, 4);
    assert!(edited.lines[1].review.reason.is_none());
    assert!(edited.lines[1].review.approximate);
    assert!(edited.lines[1].tune.enabled);
    let page = reader::paginate(&edited, &text, 0, false);
    assert!(!page.rows[1].keep);
    assert_ne!(
        image::imageops::crop_imm(&rendered(&edited), 0, 44, 514, 32).to_image(),
        image::imageops::crop_imm(&source, 0, 44, 514, 32).to_image()
    );
    println!("Frame timings and reused rows {calls:?}");
    cancel.store(true, std::sync::atomic::Ordering::Release);
    assert!(
        cache
            .analyze(&mut engine, source, false, &cancel, |_, _| {})
            .is_err()
    );
}
