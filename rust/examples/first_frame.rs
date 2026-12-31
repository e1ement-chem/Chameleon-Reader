//! Time the actual local OCR worker, including layout and first frame generation.
//! All images are synthetic and no observations contain text.
use anyhow::{Result, ensure};
use chameleon::{
    analysis,
    reader::{self, Mode, Reader},
    reading::Reading,
    review,
};
use serde_json::json;
use std::{fs, path::Path, sync::atomic::AtomicBool, time::Instant};
fn edit_distance(reference: &[char], row: &[char]) -> usize {
    let mut distances = (0..=row.len()).collect::<Vec<_>>();
    for (i, expected) in reference.iter().enumerate() {
        let mut diag = distances[0];
        distances[0] = i + 1;
        for (j, got) in row.iter().enumerate() {
            let prev = distances[j + 1];
            distances[j + 1] = (diag + usize::from(expected != got))
                .min(prev + 1)
                .min(distances[j] + 1);
            diag = prev;
        }
    }
    distances[row.len()]
}

#[derive(Default)]
struct Continuity {
    state: Option<(chameleon::model::Document, reader::Page, image::RgbImage)>,
    checks: usize,
    text_changes: usize,
    pixel_changes: usize,
    compared_pixels: usize,
}
impl Continuity {
    fn add(&mut self, book: &Reader, settings: Reading, mut d: chameleon::model::Document) {
        use chameleon::model::Rect;
        let page = if let Some((old, prior, _)) = &self.state {
            let index = chameleon::reading::carry_tuning(old, &mut d, 0);
            settings.extend_page(book, &d, index, old, prior)
        } else {
            settings.page(book, &d, 0)
        };
        let image = reader::render_with_quality(&d, &page, Mode::Replace, settings.quality);
        if let Some((old, prior, original)) = &self.state {
            for (i, l) in old.lines.iter().enumerate() {
                let Some(before) = prior.rows.get(i).filter(|r| !r.keep && !r.text.is_empty())
                else {
                    continue;
                };
                self.checks += 1;
                if page.rows.get(i).is_none_or(|r| {
                    r.text != before.text
                        || r.positions != before.positions
                        || r.baseline != before.baseline
                }) {
                    self.text_changes += 1;
                }
                let area = l.ink.intersect(Rect::image(&image));
                for y in area.y..area.bottom() {
                    for x in area.x..area.right() {
                        let p = (x as u32, y as u32);
                        self.compared_pixels += 1;
                        self.pixel_changes += usize::from(image[p] != original[p]);
                    }
                }
            }
        }
        self.state = Some((d, page, image));
    }
}

fn main() -> Result<()> {
    let started = Instant::now();
    chameleon::font_index::prewarm();
    let mut ocr = analysis::open_ocr()?;
    let load_ms = started.elapsed().as_millis();
    let mut samples = vec![];
    let progressive = std::env::args().any(|a| a == "--progressive");
    let filter = std::env::args().find_map(|a| a.strip_prefix("--case=").map(str::to_string));
    let record = std::env::args().find_map(|a| a.strip_prefix("--record=").map(str::to_string));
    if let Some(value) = record.as_ref() {
        ensure!(
            !value.is_empty()
                && value
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
        );
        fs::create_dir_all(Path::new("target").join(value))?;
    }
    let mut cache = analysis::RecognitionCache::default();
    let book = Reader::new(include_str!("../assets/sample.txt"), false);
    let long = Reader::new(
        concat!(
            include_str!("../assets/night.txt"),
            include_str!("../assets/sample.txt")
        ),
        false,
    );
    let settings = Reading::default();
    for (name, file, deep) in [
        ("five", "assets/example.png", false),
        ("mixed", "tests/adaptive/desk-100.png", false),
        ("dense", "tests/consistency/tight.png", false),
        ("panel", "target/first-panel.png", false),
        ("panel-deep", "target/first-panel.png", true),
        ("essay", "target/entry-set/essay.png", false),
        ("dark", "target/entry-set/dark.png", false),
        ("inbox", "target/entry-set/inbox.png", false),
        ("weekly", "target/entry-set/weekly.png", false),
        ("fresh-column", "target/entry-set/fresh-column.png", false),
        ("fresh-list", "target/entry-set/fresh-list.png", false),
        ("fresh-code", "target/entry-set/fresh-code.png", false),
        ("fresh-news", "target/entry-set/fresh-news.png", false),
    ] {
        if let Some(case) = filter.as_ref()
            && !case.split(',').any(|s| s == name)
        {
            continue;
        }
        let extended = file.starts_with("target/entry-set/");
        if extended && filter.is_none() {
            continue;
        }
        let book = if extended { &long } else { &book };
        let source = image::open(file)?.into_rgb8();
        let mut milestones = vec![];
        let mut prefixes = vec![];
        let start = Instant::now();
        let mut doc = if progressive {
            cache.begin_read(&mut ocr, source, deep, &AtomicBool::new(false), |d| {
                let p = settings.page(book, &d, 0);
                let img = reader::render_with_quality(&d, &p, Mode::Replace, settings.quality);
                assert!(p.count() > 0 && img != d.source);
                milestones.push((d.lines.len(), start.elapsed().as_millis()));
                prefixes.push(d);
            })?
        } else {
            analysis::analyze(&mut ocr, source, deep, &AtomicBool::new(false), |i, _| {
                milestones.push((i, start.elapsed().as_millis()))
            })?
        };
        let detected_ms = start.elapsed().as_millis();
        review::inspect(&mut doc);
        let page = settings.page(book, &doc, 0);
        let out = reader::render_with_quality(&doc, &page, Mode::Replace, settings.quality);
        let ready_ms = start.elapsed().as_millis();
        ensure!(out != doc.source && page.end > 0);
        if let Some(value) = record.as_ref() {
            let folder = Path::new("target").join(value);
            let proof = reader::render_with_quality(&doc, &page, Mode::Proof, settings.quality);
            proof.save(folder.join(format!("{name}-proof.png")))?;
            out.save(folder.join(format!("{name}-reading.png")))?;
            let lines: Vec<_> = doc.lines.iter().map(|l| {
                json!({"ink":l.ink,"zone":l.zone,"glyphs":l.text().chars().count(), "face":l.fit.face.family, "mode":l.fit.face.mode,
                   "tracking":l.fit.tracking,"advance":l.fit.advance,"size":l.fit.face.size, "weight": l.fit.face.weight, "enabled":l.tune.enabled,
                   "exact":l.fit.exact, "similarity":l.fit.similarity, "baseline":l.fit.baseline, "pens":l.fit.positions})
            }).collect();
            fs::write(
                folder.join(format!("{name}-metrics.json")),
                serde_json::to_vec(&lines)?,
            )?;
        }
        let first_ms = if progressive {
            milestones.first().map_or(ready_ms, |t| t.1)
        } else {
            ready_ms
        };
        let comparison = if extended {
            let expected = fs::read_to_string(Path::new(file).with_extension("txt"))?;
            // Numbered fixtures have a fixed gutter. Score it by pixel
            // conservation independently from the body OCR, because a
            // deliberately skipped label is not a missing body character.
            let (gutter, numbered) = match name {
                "weekly" | "fresh-list" => (50, true),
                "dark" => (63, true),
                "inbox" | "fresh-news" => (32, false),
                _ => (0, false),
            };
            let reference: Vec<_> = expected
                .lines()
                .flat_map(|s| s.chars().skip(if numbered { 3 } else { 0 }))
                .filter(|c| !c.is_whitespace())
                .collect();
            let got: Vec<_> = doc
                .lines
                .iter()
                .filter(|r| !numbered || r.ink.right() > gutter)
                .flat_map(|r| r.text().chars())
                .filter(|c| !c.is_whitespace())
                .collect();
            let changes = edit_distance(&reference, &got);
            let mut changed = 0;
            let mut protected = 0;
            let mut complete = 0;
            let proof = reader::render_with_quality(&doc, &page, Mode::Proof, settings.quality);
            for (x, y, p) in doc.source.enumerate_pixels() {
                if x < gutter as u32 {
                    protected += 1;
                    changed += usize::from(*p != out[(x, y)]);
                }
                complete += usize::from(*p != proof[(x, y)]);
            }
            let visual_rows = expected.lines().count();
            json!({"expected_chars":reference.len(),"read_chars":got.len(),"edits":changes,
                   "visual_rows":visual_rows, "gutter_pixels":protected, "changed_gutter_pixels":changed,
                   "redraw_different":complete})
        } else {
            serde_json::Value::Null
        };
        // Replay the actual progressive documents through live pagination.
        // Do this after timing the engine so verification is not charged to OCR.
        let mut check = Continuity::default();
        if !prefixes.is_empty() {
            for prefix in prefixes {
                check.add(book, settings, prefix);
            }
            check.add(book, settings, doc.clone());
        }
        let continuity = json!({"checked_rows":check.checks,"text_or_position_changes":check.text_changes,
            "checked_pixels":check.compared_pixels,"pixel_changes":check.pixel_changes});
        let timings = json!({"case":name,"comparison":comparison,"continuity":continuity,"rows":doc.lines.len(),"enabled":doc.lines.iter().filter(|r|r.tune.enabled).count(),
            "assigned":page.count(),"first_ms":first_ms,"detection_and_fit_ms":detected_ms,"ready_ms":ready_ms,"milestones":milestones});
        println!(
            "{name}: {detected_ms} ms, {ready_ms} ms total, first four {:?}",
            milestones.iter().take(4).collect::<Vec<_>>()
        );
        samples.push(timings);
    }
    ensure!(!samples.is_empty(), "Unknown case");
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "target/first-frame.json".into());
    ensure!(Path::new(&out).starts_with("target") || Path::new(&out).starts_with("reports"));
    fs::write(
        out,
        serde_json::to_vec_pretty(
            &json!({"version":env!("CARGO_PKG_VERSION"),"load_ms":load_ms,"progressive":progressive,"samples":samples}),
        )?,
    )?;
    Ok(())
}
