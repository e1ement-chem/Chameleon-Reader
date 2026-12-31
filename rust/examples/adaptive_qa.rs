//! Offline adaptive-layout probe. Only a source bitmap is present during
//! OCR. The replacement text arrives on stdin after the proof is frozen.
use anyhow::Result;
use chameleon::{
    analysis,
    model::{Document, Segment},
    reader::{self, Mode, Page, Quality, Reader},
    reading::Reading,
    review,
};
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, Read, Write},
    sync::atomic::AtomicBool,
    time::Instant,
};

fn describe(doc: &Document, page: &Page) -> Value {
    let rows:Vec<_>=doc.lines.iter().enumerate().map(|(i,l)|{
        let f=&l.fit;
        let row=page.rows.get(i);
        let spans:Vec<_>=reader::display_spans(l,row).iter().map(|s|json!([s.start,s.end,s.face,s.color,s.underline])).collect();
        json!({"text":row.map_or(l.text(),|r|r.text.as_str()),"face":f.face,"score":f.exact,
            "positions":row.map_or(&f.positions,|r|&r.positions),"baseline":row.map_or(f.baseline,|r|r.baseline),
            "ink":l.ink,"zone":l.zone,"foreground":f.foreground,"tracking":f.tracking,"spans":spans,
            "keep":row.is_some_and(|r|r.keep),"clipped":row.is_some_and(|r|r.clipped),
            "icons":l.icons.iter().map(|s|s.at).collect::<Vec<_>>(),"enabled":l.tune.enabled,
            "separators":row.map(|r|r.separators.iter().map(|s|(s.at,s.rect)).collect::<Vec<_>>()),
            "adaptive":row.is_some_and(|r|r.adaptive.is_some())})
    }).collect();
    json!({"rows":rows,"end":page.end,"total":page.total})
}

fn controls(
    doc: &Document,
    text: &[char],
    proof: &image::RgbImage,
    ocr: &mut chameleon::ocr::Ocr,
) -> Result<Value> {
    let page = reader::paginate_adaptive(doc, text, 0, true);
    let Some(i) = page
        .rows
        .iter()
        .position(|r| r.adaptive.is_some() && r.separators.is_empty() && r.positions.len() >= 6)
    else {
        return Ok(json!({"eligible":false}));
    };
    let row = &page.rows[i];
    let mut modified = doc.clone();
    let tune = &mut modified.lines[i].tune;
    let color = [201, 62, 44];
    let global = [23, 141, 104];
    let size = row.adaptive_run(0).unwrap().face.size + 1.;
    tune.color = Some(global);
    tune.style_range(0, 2, |s| {
        s.size = Some(size);
        s.weight = Some(700);
        s.family = Some("SimSun".into());
        s.underline = Some(true);
        s.color = Some(color);
    });
    let manual = reader::paginate_adaptive(&modified, text, 0, true);
    let current = &manual.rows[i];
    let spans = reader::display_spans(&modified.lines[i], Some(current));
    let style = spans.first().is_some_and(|s| {
        s.start == 0
            && s.end == 2
            && s.color == color
            && s.underline
            && s.face.size == size
            && s.face.weight == 700
            && s.face.family == "SimSun"
    }) && current
        .adaptive_run(2)
        .is_some_and(|r| r.lut[255] == global);
    let visible = reader::render_with_quality(&modified, &manual, Mode::Replace, Quality::Auto);
    visible.save("manual.png")?;
    let paint = visible
        .enumerate_pixels()
        .filter(|&(x, y, p)| {
            (y as i32) < current.baseline
                && (y as f64) > current.baseline as f64 - size * 1.25
                && (x as f64) >= current.positions[0]
                && (x as f64) < current.positions[2]
                && (0..3).all(|j| p[j].abs_diff(color[j]) < 16)
        })
        .count();
    let unchanged = proof == &reader::render(&modified, &manual, Mode::Proof);
    reader::set_segment(
        &mut modified.lines[i].tune,
        Segment {
            start: 2,
            end: 4,
            percent: 100,
            transparent: true,
        },
    );
    let transparent = reader::paginate_adaptive(&modified, text, 0, true);
    let protected = reader::visible_span(&modified.lines[i], Some(&transparent.rows[i]), 2, 4);
    let preview =
        reader::render_with_quality(&modified, &transparent, Mode::Replace, Quality::Auto);
    let original = protected.area() > 0
        && current.positions == transparent.rows[i].positions
        && (protected.y..protected.bottom()).all(|y| {
            (protected.x..protected.right()).all(|x| {
                let p = (x as u32, y as u32);
                preview[p] == doc.source[p]
            })
        });
    let one = &mut modified.lines[i];
    one.tune = Default::default();
    one.tune.literal = Some(row.text.clone());
    let (pinned, offset) = reader::layout_adaptive(&modified, i, text, 0, true);
    let fixed = pinned.adaptive.is_none() && offset == 0 && pinned.text == row.text;
    let one = &mut modified.lines[i];
    one.tune.literal = None;
    let given = one.text().to_owned();
    analysis::analyze_line(one, &modified.source, ocr, &[], true, Some(given.clone()))?;
    let letters = given.chars().collect::<Vec<_>>();
    let (checked, _) = reader::layout_adaptive(&modified, i, &letters, 0, false);
    let corrected = modified.lines[i].text() == given && checked.adaptive.is_none();
    let book = Reader {
        text: text.to_vec(),
        paragraphs: true,
        ..Default::default()
    };
    let settings = Reading {
        adaptive_text: true,
        ..Default::default()
    };
    let real = settings.page(&book, doc, 0);
    let consistent = real.end == page.end
        && real
            .rows
            .iter()
            .zip(&page.rows)
            .all(|(a, b)| a.positions == b.positions && a.text == b.text);
    Ok(
        json!({"eligible":true,"row":i+1,"span":style,"colored_pixels":paint,"transparent":original,
        "fixed":fixed,"proof_unchanged":unchanged,"corrected_text":corrected,"reading_page":consistent}),
    )
}

fn main() -> Result<()> {
    let mut ocr = analysis::open_ocr()?;
    let image = image::open("source.png")?.into_rgb8();
    let mut doc = analysis::analyze(&mut ocr, image, false, &AtomicBool::new(false), |_, _| {})?;
    review::inspect(&mut doc);
    let proof = reader::render(&doc, &Page::default(), Mode::Proof);
    proof.save("proof.png")?;
    fs::write(
        "source.json",
        serde_json::to_vec_pretty(&describe(&doc, &Page::default()))?,
    )?;
    println!("READY");
    io::stdout().flush()?;
    let mut s = String::new();
    io::stdin().read_to_string(&mut s)?;
    let text = reader::normalize(&s).chars().collect::<Vec<_>>();
    let mut results = json!({});
    for (tag, paginate) in [
        (
            "before",
            reader::paginate as fn(&Document, &[char], usize, bool) -> Page,
        ),
        ("after", reader::paginate_adaptive),
    ] {
        let now = Instant::now();
        let page = paginate(&doc, &text, 0, true);
        let mut summary = describe(&doc, &page);
        let frame = reader::render_with_quality(&doc, &page, Mode::Replace, Quality::Auto);
        summary["elapsed_us"] = json!(now.elapsed().as_micros());
        frame.save(format!("{tag}.png"))?;
        results[tag] = summary;
    }
    let own = doc
        .lines
        .iter()
        .map(|l| l.text())
        .collect::<Vec<_>>()
        .join("\n")
        .chars()
        .collect::<Vec<_>>();
    let compare =
        |page: &Page| reader::render_with_quality(&doc, page, Mode::Replace, Quality::Auto);
    results["same_source"] = json!(
        compare(&reader::paginate(&doc, &own, 0, true))
            == compare(&reader::paginate_adaptive(&doc, &own, 0, true))
    );
    results["proof_unchanged"] = json!(
        proof
            == reader::render(
                &doc,
                &reader::paginate_adaptive(&doc, &text, 0, true),
                Mode::Proof
            )
    );
    results["controls"] = controls(&doc, &text, &proof, &mut ocr)?;
    fs::write("output.json", serde_json::to_vec_pretty(&results)?)?;
    Ok(())
}
