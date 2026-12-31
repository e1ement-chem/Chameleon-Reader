//! Synthetic clients on a virtual desktop with a negative origin.
use super::matcher::View;
use super::*;
use image::Rgb;
fn demo() -> Arc<RgbImage> {
    Arc::new(
        image::load_from_memory(include_bytes!("../../../assets/example.png"))
            .unwrap()
            .into_rgb8(),
    )
}
fn search(
    template: &Template,
    frame: &RgbImage,
    area: Rect,
    allow: impl Fn(Rect) -> bool,
) -> Result<Rect> {
    let pixels = frame
        .pixels()
        .map(|p| matcher::packed(p.0))
        .collect::<Vec<_>>();
    template.locate(
        View {
            area,
            pixels: &pixels,
        },
        &AtomicBool::new(false),
        allow,
    )
}
#[test]
fn manual_search_requires_a_unique_complete_target() {
    let source = demo();
    let template = Template::new(source.clone()).unwrap();
    let area = Rect::new(-1400, -360, 2420, 920);
    let mut frame = RgbImage::from_pixel(area.w as _, area.h as _, Rgb([225, 234, 239]));
    image::imageops::replace(&mut frame, &*source, 1632, 191);
    let expected = Rect::new(232, -169, 514, 186);
    assert_eq!(search(&template, &frame, area, |_| true).unwrap(), expected);
    assert!(search(&template, &frame, area, |_| false).is_err());
    image::imageops::replace(&mut frame, &*source, 45, 510);
    assert!(
        search(&template, &frame, area, |_| true)
            .unwrap_err()
            .to_string()
            .contains("多个")
    );
    assert_eq!(
        search(&template, &frame, area, |r| r.x >= 0).unwrap(),
        expected
    );
}

#[test]
fn mixed_text_at_monitor_seams_and_screen_edges() {
    let samples = [
        demo(),
        Arc::new(
            image::load_from_memory(include_bytes!("../../../tests/multiface/office.png"))
                .unwrap()
                .into_rgb8(),
        ),
    ];
    for sample in samples {
        for dpi in [96, 102, 120, 144, 192] {
            let image = Arc::new(image::imageops::resize(
                &*sample,
                sample.width() * dpi / 96,
                sample.height() * dpi / 96,
                image::imageops::FilterType::CatmullRom,
            ));
            let t = Template::new(image.clone()).unwrap();
            let (w, h) = t.size();
            let desktop = Rect::new(-w - 140, -92, w * 2 + 330, h + 382);
            for (x, y) in [(0, 0), (85, 56), (w, 119), (w + 330, 382)] {
                let mut frame =
                    RgbImage::from_pixel(desktop.w as _, desktop.h as _, Rgb([210, 218, 223]));
                image::imageops::replace(&mut frame, &*image, i64::from(x), i64::from(y));
                let result = search(&t, &frame, desktop, |_| true).unwrap();
                assert_eq!(result, Rect::new(desktop.x + x, desktop.y + y, w, h));
            }
        }
    }
}

#[test]
fn partial_crop_blank_source_or_unrelated_text_is_rejected() {
    let img = demo();
    let t = Template::new(img.clone()).unwrap();
    let area = Rect::new(-581, -270, 800, 432);
    for (x, y) in [(-1, 12), (10, -1), (287, 10), (5, 247)] {
        let mut frame = RgbImage::from_pixel(800, 432, Rgb([245; 3]));
        image::imageops::replace(&mut frame, &*img, x, y);
        assert!(search(&t, &frame, area, |_| true).is_err());
    }
    let mut changed = (*img).clone();
    for y in 22..39 {
        for x in 51..72 {
            changed.put_pixel(x, y, Rgb([255; 3]));
        }
    }
    assert!(search(&t, &changed, Rect::image(&changed), |_| true).is_ok());
    let unrelated = image::load_from_memory(include_bytes!("../../../assets/example_target.png"))
        .unwrap()
        .into_rgb8();
    assert!(search(&t, &unrelated, Rect::image(&unrelated), |_| true).is_err());
    assert!(Template::new(Arc::new(RgbImage::from_pixel(402, 85, Rgb([249; 3])))).is_none());
}

#[test]
fn a_sticky_header_within_the_same_window_is_still_clipping() {
    let source = demo();
    let template = Template::new(source.clone()).unwrap();
    for (x, y, w, h) in [
        (0, 0, 514, 1),
        (0, 0, 514, 37),
        (0, 163, 514, 23),
        (501, 0, 13, 186),
        (0, 0, 48, 186),
    ] {
        let mut partial = (*source).clone();
        let strip = RgbImage::from_pixel(w, h, Rgb([68, 74, 89]));
        image::imageops::replace(&mut partial, &strip, x, y);
        assert!(search(&template, &partial, Rect::image(&partial), |_| true).is_err());
    }
}

#[test]
fn dense_background_on_a_large_virtual_display() {
    use image::imageops::{crop_imm, replace};
    let source = demo();
    let single = crop_imm(&*source, 18, 18, 330, 30).to_image();
    let template = Template::new(Arc::new(single.clone())).unwrap();
    let filler = image::load_from_memory(include_bytes!("../../../assets/example_target.png"))
        .unwrap()
        .into_rgb8();
    let area = Rect::new(-2048, -97, 3840, 2160);
    let mut frame = RgbImage::from_pixel(3840, 2160, Rgb([248; 3]));
    for y in (0..2160).step_by(186) {
        for x in (0..3840).step_by(514) {
            replace(&mut frame, &filler, x, y);
        }
    }
    replace(&mut frame, &single, 1911, 412);
    let target = Rect::new(-137, 315, 330, 30);
    assert_eq!(search(&template, &frame, area, |_| true).unwrap(), target);
}

#[test]
fn subpixel_interpolation_needs_a_strong_whole_page_match() {
    use image::imageops::{blur, replace};
    let contents = [
        demo(),
        Arc::new(
            image::load_from_memory(include_bytes!("../../../tests/multiface/office.png"))
                .unwrap()
                .into_rgb8(),
        ),
    ];
    for img in contents {
        let template = Template::new(img.clone()).unwrap();
        let (w, h) = template.size();
        let mut shifted = (*img).clone();
        // Sample one third of a pixel to the left and above an integer
        // coordinate. This approximates fractional browser transforms.
        for (x, y, p) in shifted.enumerate_pixels_mut() {
            let left = x.saturating_sub(1);
            let up = y.saturating_sub(1);
            for c in 0..3 {
                let v = |x, y| u16::from(img[(x, y)][c]);
                p[c] = ((4 * v(x, y) + 2 * v(left, y) + 2 * v(x, up) + v(left, up) + 4) / 9) as u8;
            }
        }
        let area = Rect::new(-269, -129, w + 300, h + 140);
        for sample in [shifted, blur(&*img, 0.70)] {
            let mut frame = RgbImage::from_pixel(area.w as _, area.h as _, Rgb([237; 3]));
            replace(&mut frame, &sample, 141, 48);
            assert_eq!(
                search(&template, &frame, area, |_| true).unwrap(),
                Rect::new(-128, -81, w, h)
            );
        }
    }
}

#[test]
fn local_edits_are_allowed_but_multiple_similar_areas_are_ambiguous() {
    use image::imageops::{blur, brighten, crop_imm, replace};
    let source = demo();
    let edited = image::load_from_memory(include_bytes!("../../../assets/example_target.png"))
        .unwrap()
        .into_rgb8();
    let mut rewritten = (*source).clone();
    replace(
        &mut rewritten,
        &crop_imm(&edited, 0, 18, 514, 30).to_image(),
        0,
        18,
    );
    let mut inserted = (*source).clone();
    replace(
        &mut inserted,
        &crop_imm(&*source, 100, 49, 300, 30).to_image(),
        116,
        49,
    );
    let mut deleted = (*source).clone();
    replace(
        &mut deleted,
        &crop_imm(&*source, 130, 80, 300, 30).to_image(),
        84,
        80,
    );
    let mut nudged = (*source).clone();
    replace(
        &mut nudged,
        &crop_imm(&*source, 0, 110, 400, 30).to_image(),
        2,
        113,
    );
    let mut combined = brighten(&nudged, -16);
    replace(
        &mut combined,
        &crop_imm(&edited, 90, 49, 90, 30).to_image(),
        90,
        49,
    );
    let one_line = Arc::new(crop_imm(&*source, 18, 18, 330, 30).to_image());
    let mut one_change = (*one_line).clone();
    replace(
        &mut one_change,
        &crop_imm(&edited, 110, 18, 63, 30).to_image(),
        92,
        0,
    );
    let single = Template::new(one_line).unwrap();
    assert!(search(&single, &one_change, Rect::image(&one_change), |_| true).is_ok());

    let t = Template::new(source.clone()).unwrap();
    let area = Rect::new(-777, -181, 1260, 512);
    for (case, content) in [
        ("row_rewrite", rewritten),
        ("insertion", inserted),
        ("deletion", deleted),
        ("component_motion", nudged),
        ("contrast_lighter", brighten(&*source, 22)),
        ("contrast_darker", brighten(&*source, -29)),
        ("smoothing", blur(&*source, 0.55)),
        ("mixed", blur(&combined, 0.4)),
    ] {
        let mut frame = RgbImage::from_pixel(1260, 512, Rgb([215, 227, 231]));
        replace(&mut frame, &content, 93, 93);
        let placed = Rect::new(-684, -88, 514, 186);
        assert_eq!(
            search(&t, &frame, area, |_| true).unwrap_or_else(|e| panic!("{case}: {e}")),
            placed,
            "{case}"
        );
        assert!(search(&t, &frame, area, |_| false).is_err());
        replace(&mut frame, &*source, 651, 255);
        assert!(
            search(&t, &frame, area, |_| true)
                .unwrap_err()
                .to_string()
                .contains("多个"),
            "{case}"
        );
    }
}

#[test]
fn recheck_accepts_only_narrow_caret_and_limited_brightness_drift() {
    use image::imageops::{brighten, crop_imm, replace};
    let img = demo();
    let mut stable = brighten(&*img, 10);
    for y in 24..42 {
        stable.put_pixel(155, y, Rgb([0; 3]));
    }
    assert!(screen::stable(&img, &stable));
    assert!(screen::stable(&img, &brighten(&*img, -10)));
    assert!(!screen::stable(&img, &brighten(&*img, -24)));
    replace(
        &mut stable,
        &crop_imm(&*img, 26, 50, 42, 30).to_image(),
        40,
        20,
    );
    assert!(!screen::stable(&img, &stable));
    let mut shifted = (*img).clone();
    replace(&mut shifted, &*img, 1, 0);
    assert!(!screen::stable(&img, &shifted));
}

#[test]
fn only_uniform_blank_carets_or_quantization_preserve_the_layout() {
    let source = demo();
    let noisy = image::imageops::brighten(&*source, -2);
    assert!(screen::same_ink(&source, &noisy));
    let mut caret = noisy.clone();
    for y in 18..38 {
        for x in 410..412 {
            caret.put_pixel(x, y, Rgb([27; 3]));
        }
    }
    assert!(screen::same_ink(&source, &caret));
    assert!(screen::same_ink(&caret, &source));
    caret.put_pixel(410, 25, Rgb([255; 3]));
    assert!(!screen::same_ink(&source, &caret));
    let mut near_ink = (*source).clone();
    for y in 20..41 {
        near_ink.put_pixel(26, y, Rgb([0; 3]));
    }
    assert!(!screen::same_ink(&source, &near_ink));
    let mut edited = (*source).clone();
    edited.put_pixel(42, 29, Rgb([1; 3]));
    assert!(!screen::same_ink(&source, &edited));
    assert!(!screen::same_ink(
        &source,
        &image::imageops::brighten(&*source, -5)
    ));
}

#[test]
fn cancelled_worker_does_not_publish_a_late_match() {
    let (tx, rx) = mpsc::channel();
    let search = Search::run(move |stop| {
        while !stop.load(Ordering::Acquire) {
            thread::yield_now()
        }
        tx.send(()).unwrap();
        Err(SearchFailure::new("cancel"))
    })
    .unwrap();
    assert!(search.poll().is_none());
    drop(search);
    assert!(rx.recv_timeout(Duration::from_secs(2)).is_ok());
}
