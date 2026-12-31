//! End-to-end regression for failure cases in the v2.0 decoder and line splitter.
use chameleon::{
    analysis,
    pixels::pixel_scores,
    reader::{self, Mode},
};
use std::{path::Path, sync::atomic::AtomicBool};

#[test]
fn stacked_labels_confusables_and_transparent_ink() -> anyhow::Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/verification");
    let mut ocr = analysis::open_ocr()?;
    for name in ["short", "FangSongsmall", "FangSonglabels", "gray"] {
        let image = image::open(root.join(format!("{name}.png")))?.into_rgb8();
        let mut doc =
            analysis::analyze(&mut ocr, image, false, &AtomicBool::new(false), |_, _| {})?;
        let expected: serde_json::Value =
            serde_json::from_slice(&std::fs::read(root.join(format!("{name}.truth.json")))?)?;
        let rows = expected["rows"]
            .as_array()
            .expect("expected [source, replacement] pairs");
        assert_eq!(doc.lines.len(), rows.len(), "{name}");
        for (l, r) in doc.lines.iter_mut().zip(rows) {
            assert_eq!(l.text(), r[0].as_str().unwrap(), "{name}");
            assert!(
                l.tune.enabled && l.fit.exact >= 0.99,
                "{name} {} {}",
                l.text(),
                l.fit.exact
            );
            let new = r[1].as_str().unwrap();
            l.tune.literal = Some(new.to_owned());
            l.tune.limit = new.chars().count();
        }
        let page = reader::paginate(&doc, &[], 0, false);
        let redraw = reader::render(&doc, &page, Mode::Proof);
        let output = reader::render(&doc, &page, Mode::Replace);
        let target = image::open(root.join(format!("{name}_target.png")))?.into_rgb8();
        for (kind, a, b) in [
            ("redraw", &redraw, &doc.source),
            ("replacement", &output, &target),
        ] {
            let (exact, _, _, ink) = pixel_scores(a, b, [255; 3]);
            assert!(ink > 0 && exact >= 0.99, "{name} {kind} {exact:.6}");
        }
    }
    Ok(())
}
