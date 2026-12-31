//! Inline browser fixture probe, requiring only explicit input screenshots.
use anyhow::Result;
use chameleon::{
    analysis,
    model::Document,
    reader::{self, Mode, Quality},
    review,
};
use serde_json::json;
use std::{fs, path::PathBuf, sync::atomic::AtomicBool, time::Instant};
fn main() -> Result<()> {
    let mut ocr = analysis::open_ocr()?;
    for path in std::env::args_os().skip(1).map(PathBuf::from) {
        let now = Instant::now();
        let img = image::open(&path)?.into_rgb8();
        let mut doc = analysis::analyze(&mut ocr, img, false, &AtomicBool::new(false), |_, _| {})?;
        review::inspect(&mut doc);
        let seconds = now.elapsed().as_secs_f64();
        let proof = reader::render(&doc, &reader::Page::default(), Mode::Proof);
        proof.save(path.with_extension("proof.png"))?;
        let manual = editing(&doc, &path, &proof)?;
        let txt = fs::read_to_string(path.with_extension("txt"))?;
        for (l, body) in doc.lines.iter_mut().zip(txt.lines()) {
            l.tune.literal = Some(body.into());
            l.tune.limit = body.chars().count();
        }
        let page = reader::paginate(&doc, &[], 0, false);
        let meta:Vec<_>=doc.lines.iter().zip(&page.rows).map(|(l,r)|{
            let f=&l.fit;
            let icons=l.icons.iter().map(|i|(i.at,i.rect)).collect::<Vec<_>>();
            let marks=l.underlines.iter().map(|i|(i.start,i.end,i.rect,i.color)).collect::<Vec<_>>();
            let spans=reader::detected_spans(l).iter().map(|s|(s.start,s.end,s.rect,s.face.clone(),s.color,s.underline)).collect::<Vec<_>>();
            json!({"text":l.text(),"positions":f.positions,"face":f.face,"baseline":f.baseline,"advance":f.advance,
            "exact":f.exact,"similarity":f.similarity,"error":f.error,"ink":l.ink,"zone":l.zone,"spans":spans,
            "icons":icons,"underlines":marks,"enabled":l.tune.enabled,"replaced":r.text,"clipped":r.clipped,"new_positions":r.positions})
        }).collect();
        let record = json!({"lines":meta,"seconds":seconds,"editing":manual});
        fs::write(
            path.with_extension("json"),
            serde_json::to_vec_pretty(&record)?,
        )?;
        for (name, quality) in [("auto", Quality::Auto), ("match", Quality::Match)] {
            reader::render_with_quality(&doc, &page, Mode::Replace, quality)
                .save(path.with_extension(format!("{name}.png")))?;
        }
        doc.grid.save(path.with_extension("grid.png"))?;
    }
    Ok(())
}

fn editing(
    original: &Document,
    path: &std::path::Path,
    proof: &image::RgbImage,
) -> Result<serde_json::Value> {
    let mut doc = original.clone();
    for l in &mut doc.lines {
        l.tune.literal = Some(l.text().into());
        l.tune.limit = l.text().chars().count();
    }
    let page = reader::paginate(&doc, &[], 0, false);
    let same = reader::render_with_quality(&doc, &page, Mode::Replace, Quality::Auto);
    same.save(path.with_extension("same.png"))?;
    let mut positions = vec![];
    for (l, r) in doc.lines.iter_mut().zip(&page.rows) {
        let n = l.text().chars().count();
        positions.push(r.text == l.text() && !r.clipped && r.positions == l.fit.positions);
        if n >= 3 {
            l.tune.separate(1, n - 1)
        }
    }
    let divided = reader::paginate(&doc, &[], 0, false);
    let cut_preserves_pixels =
        same == reader::render_with_quality(&doc, &divided, Mode::Replace, Quality::Auto);
    let mut operations = vec![];
    for l in &mut doc.lines {
        let (start, end, add) = l
            .underlines
            .first()
            .map_or((0, l.fit.positions.len().min(2), true), |u| {
                (u.start, u.end, false)
            });
        l.tune.style_range(start, end, |s| {
            s.underline = Some(add);
            if add {
                s.weight = Some(700);
                s.color = Some([190, 60, 30]);
            }
        });
        let effective = reader::effective_spans(l);
        let changed = effective
            .iter()
            .filter(|r| start <= r.start && r.end <= end)
            .collect::<Vec<_>>();
        let applied = changed.first().is_some_and(|s| s.start == start)
            && changed.last().is_some_and(|s| s.end == end)
            && changed.iter().all(|s| {
                s.underline == add && (!add || s.color == [190, 60, 30] && s.face.weight == 700)
            });
        operations.push(json!({"start":start,"end":end,"add":add,"applied":applied}));
    }
    let edited = reader::paginate(&doc, &[], 0, false);
    reader::render_with_quality(&doc, &edited, Mode::Replace, Quality::Auto)
        .save(path.with_extension("edited.png"))?;
    let proof_unchanged = *proof == reader::render(&doc, &edited, Mode::Proof);
    for line in &mut doc.lines {
        line.tune.restore_range(0, line.text().chars().count());
    }
    let reset = reader::paginate(&doc, &[], 0, false);
    let restore_preserves_pixels =
        same == reader::render_with_quality(&doc, &reset, Mode::Replace, Quality::Auto);
    Ok(
        json!({"cut_preserves_pixels":cut_preserves_pixels, "proof_unchanged":proof_unchanged,
      "restore_preserves_pixels":restore_preserves_pixels,"positions":positions, "operations":operations}),
    )
}
