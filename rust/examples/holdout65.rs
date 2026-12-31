//! Original PNG and replacement lines are the only layout inputs.
//! Edge supplies a separate reference image to the scoring tool.
use anyhow::{Context, Result};
use chameleon::{
    analysis, inline,
    reader::{self, Mode, Page, Quality},
    review,
};
use serde_json::json;
use std::{fs, path::PathBuf, sync::atomic::AtomicBool};

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let input = PathBuf::from(args.next().context("source")?);
    let txt = fs::read_to_string(PathBuf::from(args.next().context("replacement")?))?;
    let target: Vec<_> = txt.lines().collect();
    let out = PathBuf::from(args.next().context("output")?);
    fs::create_dir_all(&out)?;
    let mut ocr = analysis::open_ocr()?;
    let mut doc = analysis::analyze(
        &mut ocr,
        image::open(input)?.to_rgb8(),
        false,
        &AtomicBool::new(false),
        |_, _| {},
    )?;
    review::inspect(&mut doc);
    let mut page = Page::default();
    let mut report = vec![];
    let mut original = Page::default();
    for (i, l) in doc.lines.iter().enumerate() {
        let sentence = target.get(i).copied().unwrap_or("");
        let chars = sentence.chars().collect::<Vec<_>>();
        let (row, n) = reader::layout_adaptive(&doc, i, &chars, 0, true);
        let (same, m) =
            reader::layout_adaptive(&doc, i, &l.text().chars().collect::<Vec<_>>(), 0, true);
        original.rows.push(same);
        original.end += m;
        let actual: Vec<_> = row.text.chars().collect();
        let fallback = inline::replacement_runs(&l.fit, &actual);
        let src: Vec<_> = l
            .text()
            .chars()
            .enumerate()
            .map(|(j, c)| {
                let style = l.fit.runs.iter().find(|s| s.start <= j && s.end > j);
                let face = style.map_or(&l.fit.face, |s| &s.face);
                json!({
                    "char": c,
                    "face": face,
                    "x": l.fit.positions.get(j),
                    "dy": style.map_or(0,|s|s.dy)
                })
            })
            .collect();
        let drawn: Vec<_> = actual
            .iter()
            .enumerate()
            .map(|(j, c)| {
                let style = row
                    .adaptive_run(j)
                    .or_else(|| fallback.iter().find(|s| s.start <= j && s.end > j));
                let face = style.map_or(&l.fit.face, |s| &s.face);
                json!({
                    "char": c,
                    "face": face,
                    "x": row.positions.get(j),
                    "dy": style.map_or(0,|s|s.dy),
                    "scale": row.scales.get(j)
                })
            })
            .collect();
        let source_spans = reader::effective_spans(l).len();
        let drawn_spans = reader::display_spans(l, Some(&row)).len();
        report.push(json!({
            "line": i+1,
            "ocr": l.text(),
            "requested": sentence,
            "result": row.text,
            "enabled": l.tune.enabled,
            "keep": row.keep,
            "clipped": row.clipped,
            "adaptive": row.adaptive.is_some(),
            "source_face": l.fit.face,
            "raw_runs": l.fit.runs.len(),
            "source": src,
            "drawn": drawn,
            "source_y": l.fit.baseline,
            "y": row.baseline,
            "source_spans": source_spans,
            "drawn_spans": drawn_spans
        }));
        println!("line {}  {source_spans} -> {drawn_spans}", i + 1);
        page.rows.push(row);
        page.end += n;
    }
    reader::render_with_quality(&doc, &page, Mode::Replace, Quality::Match)
        .save(out.join("actual.png"))?;
    reader::render_with_quality(&doc, &original, Mode::Replace, Quality::Match)
        .save(out.join("refill.png"))?;
    reader::render_with_quality(&doc, &page, Mode::Proof, Quality::Match)
        .save(out.join("proof.png"))?;
    fs::write(out.join("report.json"), serde_json::to_vec_pretty(&report)?)?;
    Ok(())
}
