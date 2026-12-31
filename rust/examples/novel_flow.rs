//! Cross-page checks with natural text from all four embedded novels.
//! No screen, user books or user profile required. Run from rust/.
use anyhow::{Result, ensure};
use chameleon::{
    analysis, inline,
    model::{Document, Rect},
    reader::{self, Mode, Page, Quality, Reader},
    reading::{Reading, Step},
    review,
};
use image::RgbImage;
use serde_json::{Value, json};
use std::{
    fs,
    io::{Cursor, Read},
    sync::atomic::AtomicBool,
};
use zip::ZipArchive;

fn han(c: char) -> bool {
    matches!(c as u32,0x3400..=0x9fff|0xf900..=0xfaff|0x20000..=0x323af)
}

#[derive(Default)]
struct Score {
    tested: usize,
    jumps: usize,
    weight: usize,
    size: usize,
    headings: usize,
    bold: usize,
    icons: usize,
    dividers: usize,
    changed: usize,
    leading_marks: usize,
}
impl Score {
    fn read(&mut self, d: &Document, p: &Page, img: &RgbImage, heading: bool) {
        for (i, (l, row)) in d.lines.iter().zip(&p.rows).enumerate() {
            if row.keep || row.text.chars().filter(|&c| han(c)).count() < 3 {
                continue;
            }
            let replacement =
                inline::replacement_runs(&l.fit, &row.text.chars().collect::<Vec<_>>());
            self.leading_marks += usize::from(
                i > 0
                    && row
                        .text
                        .trim_start()
                        .starts_with(|ch: char| "。！？：、；，）》】”’".contains(ch)),
            );
            let mut sizes = vec![];
            let mut weights = vec![];
            for (n, ch) in row.text.chars().enumerate() {
                if !han(ch) {
                    continue;
                }
                let face = if let Some(run) = row.adaptive_run(n) {
                    &run.face
                } else {
                    replacement
                        .iter()
                        .find(|r| n >= r.start && n < r.end)
                        .map_or(&l.fit.face, |r| &r.face)
                };
                sizes.push((face.size * 4.).round() as i32);
                weights.push(face.weight >= 600);
            }
            self.tested += 1;
            let size = sizes.iter().any(|v| *v != sizes[0]);
            let weight = weights.iter().any(|&v| v != weights[0]);
            self.jumps += usize::from(size || weight);
            self.weight += usize::from(weight);
            self.size += usize::from(size);
            if heading && i == 0 {
                self.headings += 1;
                self.bold += usize::from(weights.iter().all(|&x| x));
            }
            for b in l.icons.iter().chain(&row.separators) {
                let area = b.rect.intersect(Rect::image(&d.source));
                for y in area.y..area.bottom() {
                    for x in area.x..area.right() {
                        let (x, y) = (x as u32, y as u32);
                        self.changed +=
                            usize::from(d.source.get_pixel(x, y) != img.get_pixel(x, y));
                    }
                }
            }
            self.icons += l.icons.len();
            self.dividers += row.separators.len();
        }
    }
    fn json(&self) -> Value {
        json!({"evaluated_rows":self.tested,"uneven_rows":self.jumps,"weight_mixed":self.weight,
            "size_mixed":self.size,"heading_rows":self.headings,"bold_headings":self.bold,
            "icons":self.icons,"dividers":self.dividers,"changed_protected_pixels":self.changed,"leading_marks":self.leading_marks})
    }
}

fn full_text(page: &Page, doc: &Document, text: &[char]) -> bool {
    let body: Vec<_> = doc
        .lines
        .iter()
        .zip(&page.rows)
        .filter(|(l, r)| !r.keep && l.tune.literal.is_none())
        .flat_map(|(_, r)| r.text.chars())
        .filter(|c| !c.is_whitespace())
        .collect();
    !body.is_empty()
        && body.iter().copied().eq(text[page.start..page.end]
            .iter()
            .copied()
            .filter(|c| !c.is_whitespace()))
}

fn main() -> Result<()> {
    let mut ocr = analysis::open_ocr()?;
    let mut sources = vec![];
    for name in [
        "desk-100",
        "desk-125",
        "night-100",
        "night-125",
        "dividers-100",
        "dividers-125",
        "han-100",
        "han-125",
    ] {
        let kind = if name.starts_with("han") {
            "novel-flow"
        } else {
            "adaptive"
        };
        let image = image::open(format!("tests/{kind}/{name}.png"))?.into_rgb8();
        let mut doc =
            analysis::analyze(&mut ocr, image, false, &AtomicBool::new(false), |_, _| {})?;
        review::inspect(&mut doc);
        ensure!(doc.lines.len() >= 7);
        sources.push((name, doc))
    }
    let mut bytes = ZipArchive::new(Cursor::new(
        include_bytes!("../assets/books/classics.zip").as_slice(),
    ))?;
    let mut before = Score::default();
    let mut after = Score::default();
    let mut frames = 0;
    let mut reversals = 0;
    let mut page_turns = 0;
    let mut data = vec![];
    for novel in ["peng", "journey", "kingdoms", "dream"] {
        let mut text = String::new();
        bytes
            .by_name(&format!("{novel}.txt"))?
            .read_to_string(&mut text)?;
        let mut reader = Reader::new(&text, false);
        for (name, d) in &sources {
            let old = Reading {
                adaptive_text: false,
                ..Default::default()
            };
            let new = Reading {
                adaptive_text: true,
                step: Step::Page,
                ..Default::default()
            };
            let titles = !name.starts_with("dividers");
            let b = before.jumps;
            let a = after.jumps;
            for start in [0, reader.text.len() / 3, reader.text.len() * 7 / 8] {
                for mode in [Step::Page, Step::Row] {
                    let options = Reading { step: mode, ..new };
                    let mut paths = vec![];
                    reader.seek(start);
                    for _ in 0..4 {
                        let plain = old.page(&reader, d, 0);
                        let page = new.page(&reader, d, 0);
                        ensure!(
                            full_text(&page, d, &reader.text),
                            "text loss {name} {novel} {}",
                            reader.offset
                        );
                        for (model, scores) in [(&plain, &mut before), (&page, &mut after)] {
                            let pixels =
                                reader::render_with_quality(d, model, Mode::Replace, Quality::Auto);
                            if mode == Step::Page
                                && start == 0
                                && reader.offset == 0
                                && novel == "journey"
                            {
                                let slot = if std::ptr::eq(model, &plain) {
                                    "before"
                                } else {
                                    "after"
                                };
                                fs::create_dir_all("target/book-comparison")?;
                                pixels.save(format!("target/book-comparison/{name}-{slot}.png"))?;
                            }
                            scores.read(d, model, &pixels, titles);
                        }
                        frames += 1;
                        paths.push((page.start, page.end));
                        ensure!(options.turn(true, &mut reader, d, 0, &page));
                        if mode == Step::Page {
                            ensure!(reader.offset == page.end, "page gap {novel} {name}");
                            page_turns += 1;
                        }
                    }
                    for _ in 0..4 {
                        let page = new.page(&reader, d, 0);
                        ensure!(options.turn(false, &mut reader, d, 0, &page));
                        let restored = new.page(&reader, d, 0);
                        ensure!(
                            paths.pop() == Some((restored.start, restored.end)),
                            "reverse mismatch {name} {novel}"
                        );
                        reversals += 1;
                    }
                    ensure!(reader.offset == start);
                }
            }
            data.push(
                json!({"book":novel,"source":name,"before":before.jumps-b,"after":after.jumps-a}),
            );
        }
    }
    let ok = before.jumps >= after.jumps
        && after.changed == 0
        && after.headings == after.bold
        && after.leading_marks <= before.leading_marks;
    let stats = json!({"ok":ok,"version":env!("CARGO_PKG_VERSION"),"frames":frames,
        "reverse_steps":reversals,"page_steps":page_turns,"line_steps":frames-page_turns,"book_count":4,"screens":sources.len(),
        "before":before.json(),"after":after.json(),"items":data,
        "scope":"Named in-memory layouts and rendered output. Each row with at least three Han characters is tested for multiple quarter-pixel em sizes or mixed normal and bold weights in the applied style runs. This is not glyph recognition accuracy."});
    fs::create_dir_all("reports")?;
    fs::write(
        "reports/novel-flow.json",
        serde_json::to_vec_pretty(&stats)?,
    )?;
    println!(
        "{frames} positions. Before {}. After {}.",
        before.json(),
        after.json()
    );
    ensure!(ok, "review heading contrast and protected pixels");
    Ok(())
}
