//! Supply only the transcription and a single line of the synthetic Edge
//! screenshot. No DOM coordinates, CSS, or target bitmap enter the fitter.
use anyhow::{Result, ensure};
use chameleon::{
    analysis, font_index,
    model::{Document, Face, Rect},
    pixels::{crop, pixel_scores},
    raster::{glyph, phase_at},
    reader::{self, Mode, Quality, Row},
    vision,
};
use image::{GrayImage, Rgb, RgbImage};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Deserialize)]
struct Set {
    frames: Vec<Frame>,
}
#[derive(Deserialize)]
struct Frame {
    stem: String,
    rows: Vec<Case>,
}
#[derive(Deserialize)]
struct Case {
    top: i32,
    end: i32,
    source: String,
    target: String,
}
const PAPER: [u8; 3] = [255; 3];

fn score(output: &RgbImage, reference: &RgbImage) -> Result<Value> {
    let (exact, _, _, ink) = pixel_scores(output, reference, PAPER);
    let different = output
        .pixels()
        .zip(reference.pixels())
        .filter(|(a, b)| a != b)
        .count();
    let union = output
        .pixels()
        .zip(reference.pixels())
        .filter(|(a, b)| a.0 != PAPER || b.0 != PAPER)
        .count();
    ensure!(
        ink > 0 && ink == union && (exact - (1. - different as f64 / ink as f64)).abs() < 1e-12
    );
    // Give both pictures extra blank margins and re-score. The strict
    // non-paper union count and every component of the score must survive.
    let pad = |src: &RgbImage| {
        let mut canvas = RgbImage::from_pixel(src.width() + 113, src.height() + 37, Rgb(PAPER));
        image::imageops::replace(&mut canvas, src, 47, 13);
        canvas
    };
    ensure!(
        pixel_scores(&pad(output), &pad(reference), PAPER)
            == pixel_scores(output, reference, PAPER)
    );
    Ok(json!({"different":different,"ink":ink,"exact":exact}))
}

/// Margins are the physical space to the first/last visible ink. These are
/// distinct from typographic bearings, which can be negative for LCD ink.
fn margins(image: &RgbImage) -> [u32; 2] {
    let mut left = image.width();
    let mut right = image.width();
    for (x, _, p) in image.enumerate_pixels() {
        if p.0 != PAPER {
            left = left.min(x);
            right = right.min(image.width() - 1 - x);
        }
    }
    [left, right]
}

fn rounded(x: f64) -> f64 {
    (x * 1000000.).round() / 1000000.
}

/// The line score is measured against the independent Edge bitmap. For
/// geometry diagnostics also inspect each positioned native glyph before
/// compositing. Touching projected columns are not necessarily a collision.
fn geometry(face: &Face, row: &Row) -> Value {
    let mut prev = HashSet::new();
    let mut overlaps = 0;
    let mut pairs = 0;
    let mut edges = Vec::new();
    for (i, (&pen, ch)) in row.positions.iter().zip(row.text.chars()).enumerate() {
        let font = row.adaptive_run(i).map_or(face, |s| &s.face);
        let (x, p) = phase_at(pen, font.subpixel());
        let tile = glyph(font, ch, p);
        let mut ink = HashSet::new();
        for (u, v, c) in tile.mask.enumerate_pixels() {
            if u16::from(c[0]) + 2 * u16::from(c[1]) + u16::from(c[2]) >= 4 * 128 {
                ink.insert((x + tile.left + u as i32, tile.top + v as i32));
            }
        }
        if i > 0 {
            pairs += 1;
            overlaps += usize::from(!prev.is_disjoint(&ink));
        }
        edges.push(
            ink.iter()
                .map(|p| p.0)
                .min()
                .zip(ink.iter().map(|p| p.0 + 1).max()),
        );
        prev = ink;
    }
    let gaps = edges
        .windows(2)
        .filter_map(|pair| {
            let (_, r) = pair[0]?;
            let (l, _) = pair[1]?;
            Some(l - r)
        })
        .collect::<Vec<_>>();
    json!({"pairs":pairs,"overlaps":overlaps,"min_projected_gap":gaps.iter().min(),
           "max_projected_gap":gaps.iter().max()})
}

fn measure(
    dir: &Path,
    out: &Path,
    ocr: &mut chameleon::ocr::Ocr,
    results: &mut Vec<Value>,
) -> Result<()> {
    let set: Set = serde_json::from_slice(&fs::read(dir.join("manifest.json"))?)?;
    for frame in set.frames {
        let stem = frame.stem;
        let source = image::open(dir.join(format!("{stem}.source.png")))?.into_rgb8();
        let mut evidence = Vec::new();
        for (i, case) in frame.rows.into_iter().enumerate() {
            let area = Rect::new(0, case.top, source.width() as i32, case.end - case.top);
            let input = crop(&source, area);
            let grid = GrayImage::new(input.width(), input.height());
            let mut line = vision::manual_line(&input, Rect::image(&input), &grid)
                .ok_or_else(|| anyhow::anyhow!("missing {stem} row {i}"))?;
            analysis::analyze_line(&mut line, &input, ocr, &[], false, Some(case.source))?;
            let text = case.target.chars().collect::<Vec<_>>();
            line.tune.limit = text.len();
            let doc = Document {
                source: input,
                lines: vec![line],
                grid,
                ..Default::default()
            };
            let mut opts = chameleon::reading::Reading::default();
            opts.set_layout_mode(chameleon::reading::LayoutMode::Measured);
            let measured = opts.page(&reader::Reader::new(&case.target, false), &doc, 0);
            ensure!(
                measured.rows[0].text == case.target,
                "measured row not complete {stem} {i}"
            );
            let measured =
                reader::render_with_quality(&doc, &measured, Mode::Replace, Quality::Auto);
            let standard = reader::paginate(&doc, &text, 0, false);
            let adaptive = reader::paginate_adaptive(&doc, &text, 0, false);
            ensure!(
                standard.rows[0].text == case.target && adaptive.rows[0].text == case.target,
                "incomplete assignment {stem} row {i}"
            );
            let proof = reader::render_with_quality(&doc, &standard, Mode::Proof, Quality::Match);
            let plain = reader::render_with_quality(&doc, &standard, Mode::Replace, Quality::Match);
            let auto = reader::render_with_quality(&doc, &adaptive, Mode::Replace, Quality::Auto);
            let l = &doc.lines[0];
            let f = &l.fit;
            let [left, right] = margins(&doc.source);
            let edge = f.positions.last().copied().unwrap_or(f.x)
                + glyph(&f.face, l.text().chars().next_back().unwrap(), 0.).advance;
            let mut record = json!({
                "id":format!("{stem}-{i}"),"stem":stem,"row":i,
                "proof":score(&proof,&doc.source)?,
                "source_margins":[left,right],"replacement_margins":margins(&auto),
                "origin":rounded(f.x),"pitch":rounded(f.face.size+f.tracking),
                "tracking":rounded(f.tracking),"first_bearing":rounded(f64::from(left)-f.positions[0]),
                "last_bearing":rounded(edge-f64::from(doc.source.width()-right)),
                "geometry":geometry(&f.face,&adaptive.rows[0])
            });
            record["pens"] = json!(f.positions.iter().map(|&x| rounded(x)).collect::<Vec<_>>());
            evidence.push((area, record, plain, auto, measured));
        }
        // Target pixels are opened strictly after all rows were fitted
        // and all generated bitmaps for this frame have been frozen.
        let target = image::open(dir.join(format!("{stem}.target.png")))?.into_rgb8();
        for (area, mut data, plain, auto, measured) in evidence {
            let reference = crop(&target, area);
            data["target_margins"] = json!(margins(&reference));
            data["standard"] = score(&plain, &reference)?;
            data["measured"] = score(&measured, &reference)?;
            data["adaptive"] = score(&auto, &reference)?;
            auto.save(out.join(format!("{}.png", data["id"].as_str().unwrap())))?;
            results.push(data);
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let output = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or_else(|| anyhow::anyhow!("Run tools/spacing_check.py"))?,
    );
    let fixtures = PathBuf::from(
        std::env::args_os()
            .nth(2)
            .ok_or_else(|| anyhow::anyhow!("Missing fixtures"))?,
    );
    let profile = PathBuf::from(std::env::var("LOCALAPPDATA")?);
    ensure!(
        profile.is_absolute() && profile.join("spacing-test-profile").is_file(),
        "Run with an isolated profile via tools/spacing_check.py"
    );
    fs::create_dir_all(&output)?;
    font_index::prewarm();
    while font_index::status().busy {
        std::thread::sleep(Duration::from_millis(5));
    }
    ensure!(font_index::status().ready);
    let mut ocr = analysis::open_ocr()?;
    let mut rows = vec![];
    measure(&fixtures, &output, &mut ocr, &mut rows)?;
    measure(&fixtures.join("holdout"), &output, &mut ocr, &mut rows)?;
    fs::write(output.join("rows.json"), serde_json::to_vec(&rows)?)?;
    Ok(())
}
