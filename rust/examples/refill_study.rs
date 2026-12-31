//! Feed OCR text back through the normal replacement path. Only reads
//! explicitly named fixture images, never the desktop or any personal settings.
use anyhow::{Context, Result, ensure};
use chameleon::{
    analysis,
    reader::{self, Mode, Quality},
    refill, review,
};
use serde_json::json;
use std::{fs, path::PathBuf, sync::atomic::AtomicBool};

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let out = PathBuf::from(args.next().context("output folder")?);
    let mut args = args.peekable();
    let book = if args.peek().is_some_and(|v| v == "--text") {
        args.next();
        Some(
            reader::decode_owned(fs::read(args.next().context("missing TXT")?)?)?
                .chars()
                .collect::<Vec<_>>(),
        )
    } else {
        None
    };
    let paths = args.map(PathBuf::from).collect::<Vec<_>>();
    ensure!(!paths.is_empty(), "pass at least one fixture PNG");
    let mut ocr = analysis::open_ocr()?;
    let mut results = Vec::new();
    for (idx, path) in paths.iter().enumerate() {
        let dir = out.join(idx.to_string());
        fs::create_dir_all(&dir)?;
        let source = image::open(path)?.to_rgb8();
        let mut doc =
            analysis::analyze(&mut ocr, source, false, &AtomicBool::new(false), |_, _| {})?;
        review::inspect(&mut doc);
        let mixed = |text: &str| {
            text.chars().any(chameleon::fitting::han)
                && text.chars().any(|ch| ch.is_ascii_alphabetic())
        };
        doc.source.save(dir.join("source.png"))?;
        if let Some(text) = &book {
            let replacement = reader::paginate_adaptive(&doc, text, 0, true);
            reader::render_with_quality(&doc, &replacement, Mode::Replace, Quality::Match)
                .save(dir.join("novel.png"))?;
            fs::write(
                dir.join("novel.txt"),
                replacement
                    .rows
                    .iter()
                    .map(|r| r.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n"),
            )?;
        }
        let page = reader::refill_original(&doc, false);
        let mut rendered = reader::render_with_quality(&doc, &page, Mode::Replace, Quality::Match);
        rendered.save(dir.join("refilled.png"))?;
        let stats = refill::compare(&doc, &page, &mut rendered, true);
        rendered.save(dir.join("difference.png"))?;
        let mut mixed_doc = doc.clone();
        for line in &mut mixed_doc.lines {
            line.tune.enabled &= mixed(line.text());
        }
        let mixed_stats = refill::check(&mixed_doc, false, false).0;
        let lines:Vec<_>=doc.lines.iter().zip(&page.rows).map(|(line,r)|{
            let (han,latin,_)=reader::line_faces(line);
            json!({"text":line.text(),"mixed":mixed(line.text()),"kept":r.keep,"clipped":r.clipped,
              "refilled":r.text,"han":han,"latin":latin,
              "source_spans":reader::effective_spans(line).len(),
              "placed_spans":reader::display_spans(line,Some(r)).len()})
        }).collect();
        for line in &mut doc.lines {
            if line.tune.enabled {
                line.tune.dx += 2;
            }
        }
        let shifted = refill::check(&doc, false, false).0;
        let key = format!(
            "{}/{}",
            path.parent()
                .and_then(|p| p.file_name())
                .unwrap_or_default()
                .to_string_lossy(),
            path.file_name().unwrap_or_default().to_string_lossy()
        );
        println!(
            "{key}: {} / {} changed, clipped {}, shifted {} / {}",
            stats.changed, stats.ink, stats.clipped, shifted.changed, shifted.ink
        );
        results.push(
            json!({"case":key,"lines":lines,"all":stats,"mixed":mixed_stats,"shifted":shifted}),
        );
    }
    fs::write(
        out.join("results.json"),
        serde_json::to_vec_pretty(&results)?,
    )?;
    Ok(())
}
