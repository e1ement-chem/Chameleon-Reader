//! Mixed captions in local Edge fixtures, with no knowledge of the text
//! or DOM supplied to recognition. Physical coordinates are screen pixels.
use chameleon::{
    analysis,
    model::{Document, Segment},
    pixels::pixel_scores,
    reader::{self, Mode, Page, Quality},
};
use std::{path::Path, sync::atomic::AtomicBool};

fn open(name: &str) -> anyhow::Result<Document> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/inline-detail")
        .join(format!("{name}.png"));
    let img = image::open(path)?.into_rgb8();
    let mut ocr = analysis::open_ocr()?;
    let mut doc = analysis::analyze(&mut ocr, img, false, &AtomicBool::new(false), |_, _| {})?;
    for line in &mut doc.lines {
        line.tune.limit = line.text().chars().count();
        line.tune.literal = Some(line.text().into());
    }
    Ok(doc)
}

#[test]
fn same_ink_vector_art_has_independent_text_on_both_sides() -> anyhow::Result<()> {
    let mut doc = open("mono")?;
    assert_eq!(doc.lines.len(), 7);
    let source = &doc.lines[2];
    assert_eq!(source.text(), "共享资料市场分析季度报告");
    assert_eq!(
        source.icons.iter().map(|m| m.at).collect::<Vec<_>>(),
        [4, 8]
    );
    let spans = reader::detected_spans(source);
    assert_eq!(spans.len(), 3);
    assert_eq!((spans[1].start, spans[1].end), (4, 8));
    assert!(
        source
            .icons
            .iter()
            .all(|m| m.rect.intersect(spans[1].rect).area() == 0)
    );
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/inline-detail");
    let cases: serde_json::Value =
        serde_json::from_slice(&std::fs::read(directory.join("cases.json"))?)?;
    let fixture = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "icons")
        .unwrap();
    for (l, r) in doc
        .lines
        .iter_mut()
        .zip(fixture["rows"].as_array().unwrap())
    {
        assert_eq!(l.text(), r["source"].as_str().unwrap());
        l.tune.literal = Some(r["target"].as_str().unwrap().to_owned());
    }
    let page = reader::paginate(&doc, &[], 0, false);
    let rendered = reader::render_with_quality(&doc, &page, Mode::Replace, Quality::Auto);
    let target = image::open(directory.join("mono.target.png"))?.into_rgb8();
    assert!(pixel_scores(&rendered, &target, [255; 3]).0 >= 0.99);
    Ok(())
}

#[test]
fn wide_baseline_strokes_are_not_inferred_as_underlines() -> anyhow::Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/paragraph-qa/paper-150.png");
    let mut ocr = analysis::open_ocr()?;
    let doc = analysis::analyze(
        &mut ocr,
        image::open(path)?.into_rgb8(),
        false,
        &AtomicBool::new(false),
        |_, _| {},
    )?;
    assert_eq!(doc.lines.len(), 5);
    assert!(doc.lines.iter().all(|l| l.underlines.is_empty()));
    let proof = reader::render(&doc, &Page::default(), Mode::Proof);
    assert!(pixel_scores(&proof, &doc.source, [255; 3]).0 >= 0.99);
    Ok(())
}

#[test]
fn mixed_caption_edits_do_not_change_the_original_or_shift_icons() -> anyhow::Result<()> {
    let mut doc = open("workbench")?;
    assert_eq!(doc.lines.len(), 7);
    let proof = reader::render(&doc, &Page::default(), Mode::Proof);
    assert!(pixel_scores(&proof, &doc.source, [255; 3]).0 >= 0.99);
    let page = reader::paginate(&doc, &[], 0, false);
    for (l, r) in doc.lines.iter().zip(&page.rows) {
        assert!(!r.clipped && !r.keep);
        assert_eq!(r.text, l.text());
        assert_eq!(r.positions, l.fit.positions);
    }
    let source = reader::render_with_quality(&doc, &page, Mode::Replace, Quality::Auto);
    assert!(pixel_scores(&source, &doc.source, [255; 3]).0 >= 0.99);
    let mixed = &mut doc.lines[2];
    mixed.tune.style_range(4, 8, |s| s.weight = Some(700));
    let page = reader::paginate(&doc, &[], 0, false);
    assert!(source == reader::render_with_quality(&doc, &page, Mode::Replace, Quality::Auto));
    let mixed = &mut doc.lines[2];
    mixed.tune.restore_range(4, 8);
    assert_eq!(mixed.text(), "工作空间设计方案与交付清单已整理完毕。");
    let detected = reader::detected_spans(mixed);
    assert_eq!(detected.len(), 3);
    assert_eq!(
        (detected[1].start, detected[1].end, detected[1].face.weight),
        (4, 8, 700)
    );
    assert_eq!(mixed.icons.len(), 1);
    let icon = mixed.icons[0];
    assert_eq!(icon.at, 4);
    assert!(
        detected
            .iter()
            .all(|s| s.rect.intersect(icon.rect).area() == 0)
    );
    let original = reader::segment_rect(mixed, 2, 4);
    assert_eq!(
        original,
        reader::visible_span(mixed, Some(&page.rows[2]), 2, 4)
    );
    assert_eq!(original.w, 32);
    mixed.tune.style_range(2, 6, |s| s.underline = Some(true));
    let decorated = reader::paginate(&doc, &[], 0, false);
    let rendered = reader::render_with_quality(&doc, &decorated, Mode::Replace, Quality::Auto);
    let y = (decorated.rows[2].baseline + 2) as u32;
    for x in original.right()..decorated.rows[2].positions[4] as i32 {
        assert_eq!(rendered[(x as u32, y)], source[(x as u32, y)])
    }
    let mixed = &mut doc.lines[2];
    mixed.tune.restore_range(2, 6);
    mixed.tune.separate(2, 3);
    assert_eq!(reader::effective_spans(mixed).len(), 5);
    assert_eq!(reader::detected_spans(mixed), detected);
    let page = reader::paginate(&doc, &[], 0, false);
    assert!(source == reader::render_with_quality(&doc, &page, Mode::Replace, Quality::Auto));

    let mixed = &mut doc.lines[2];
    mixed.tune.style_range(4, 6, |s| {
        s.family = Some("SimSun".into());
        s.size = Some(14.);
        s.color = Some([180, 32, 55]);
        s.underline = Some(true);
    });
    reader::set_segment(
        &mut mixed.tune,
        Segment {
            start: 7,
            end: 9,
            percent: 80,
            transparent: false,
        },
    );
    let effective = reader::effective_spans(mixed);
    let style = effective.iter().find(|s| s.start == 4).unwrap();
    assert_eq!(
        (style.end, style.face.size, style.face.weight),
        (6, 14., 700)
    );
    assert_eq!(style.face.family, "SimSun");
    assert!(style.underline && style.color == [180, 32, 55]);
    assert!(effective.iter().any(|s| s.start == 7 && s.end == 8));
    assert!(effective.iter().any(|s| s.start == 8 && s.end == 9));
    assert_eq!(reader::detected_spans(mixed), detected);
    let page = reader::paginate(&doc, &[], 0, false);
    let row = &page.rows[2];
    assert!(row.positions[6] < doc.lines[2].fit.positions[6]);
    let edited = reader::render_with_quality(&doc, &page, Mode::Replace, Quality::Auto);
    assert!(source != edited);
    assert!(proof == reader::render(&doc, &page, Mode::Proof));
    for y in icon.rect.y..icon.rect.bottom() {
        for x in icon.rect.x..icon.rect.right() {
            let p = (x as u32, y as u32);
            assert_eq!(edited[p], doc.source[p])
        }
    }
    doc.lines[2].tune.restore_range(0, 100);
    let page = reader::paginate(&doc, &[], 0, false);
    assert!(source == reader::render_with_quality(&doc, &page, Mode::Replace, Quality::Auto));
    Ok(())
}

#[test]
fn separate_rules_can_be_recoloured_hidden_and_shortened() -> anyhow::Result<()> {
    let mut doc = open("links")?;
    assert_eq!(doc.lines.len(), 7);
    assert!(doc.lines.last().unwrap().underlines.is_empty());
    let line = &mut doc.lines[4];
    assert_eq!(line.underlines.len(), 2);
    let (a, b) = (line.underlines[0], line.underlines[1]);
    assert_eq!((a.start, a.end, b.start, b.end), (0, 4, 5, 9));
    line.tune.literal = Some("项目记录与反馈".to_owned());
    line.tune.style_range(0, 2, |s| s.underline = Some(false));
    line.tune
        .style_range(2, 4, |s| s.color = Some([158, 85, 12]));
    let page = reader::paginate(&doc, &[], 0, false);
    let img = reader::render_with_quality(&doc, &page, Mode::Replace, Quality::Auto);
    for x in 0..64 {
        let sample = |left: i32| img[((x + left) as u32, a.rect.y as u32)].0;
        assert_eq!(
            sample(a.rect.x),
            if x < 32 { [255; 3] } else { [158, 85, 12] }
        );
        assert_eq!(sample(b.rect.x), if x < 32 { b.color } else { [255; 3] });
    }
    Ok(())
}
