//! Independent, user-directed replacement regions in capture coordinates.
//! Detection and fitting are local to a crop, never to a stitched image.
use crate::{
    analysis::Detection,
    fitting::han,
    model::{Color, Document, Face, Line, Rect, SpanStyle},
    ocr::Ocr,
    pixels::crop,
    reader, review, vision,
};
use anyhow::{Result, ensure};
use image::{GrayImage, Luma, RgbImage, imageops};
use std::sync::atomic::{AtomicBool, Ordering};

/// Validation is shared by the pointer preview and the worker. Touching
/// boxes are allowed, but a pixel can never have two replacement owners.
pub fn valid_rect(rect: Rect, bounds: Rect, existing: &[Rect], except: Option<usize>) -> bool {
    rect.w >= 5
        && rect.h >= 6
        && rect.x >= bounds.x
        && rect.y >= bounds.y
        && rect.x <= bounds.right() - rect.w
        && rect.y <= bounds.bottom() - rect.h
        && existing
            .iter()
            .enumerate()
            .all(|(i, other)| Some(i) == except || rect.intersect(*other).area() == 0)
}

pub fn analyze(
    ocr: &mut Ocr,
    source: RgbImage,
    boxes: &[Rect],
    deep: bool,
    cancel: &AtomicBool,
    mut progress: impl FnMut(usize, usize),
) -> Result<Document> {
    let bounds = Rect::image(&source);
    ensure!(!boxes.is_empty(), "请先框选要替换的区域");
    for (i, &area) in boxes.iter().enumerate() {
        ensure!(
            valid_rect(area, bounds, &boxes[..i], None),
            "请调整第 {} 个区域的范围",
            i + 1
        );
    }
    let active = || {
        ensure!(!cancel.load(Ordering::Acquire), "已取消识别");
        Ok::<(), anyhow::Error>(())
    };
    // Detect all regions before opening the recognition networks. This way
    // adding another box doesn't entail another model unload/reload cycle.
    let mut detected = Vec::with_capacity(boxes.len());
    let mut total = 0;
    progress(0, 0);
    for &area in boxes {
        active()?;
        let pixels = crop(&source, area);
        let mut found = Detection::locate(ocr, &pixels)?;
        // A close crop around a short label can leave too little padding for
        // detection. Keep the user's exact bounds and let the line OCR try it.
        if found.lines.is_empty()
            && let Some(mut line) = vision::manual_line(&pixels, Rect::image(&pixels), &found.grid)
            && line.ink.h >= 5
            && line.ink.w >= 5
        {
            line.manual = false;
            found.lines.push(line);
        }
        total += found.lines.len();
        detected.push(found);
    }
    active()?;
    progress(0, total);
    let mut done = 0;
    let mut result = Document {
        grid: GrayImage::from_pixel(source.width(), source.height(), Luma([255])),
        source,
        ..Default::default()
    };
    for (&area, found) in boxes.iter().zip(detected) {
        active()?;
        let count = found.lines.len();
        if count == 0 {
            continue;
        }
        let mut block = found.analyze(ocr, crop(&result.source, area), deep, cancel, |i, _| {
            progress(done + i, total)
        })?;
        active()?;
        done += count;
        style_group(&mut block.lines);
        imageops::replace(
            &mut result.grid,
            &block.grid,
            i64::from(area.x),
            i64::from(area.y),
        );
        result
            .frames
            .extend(block.frames.into_iter().map(|r| r.shifted(area.x, area.y)));
        for mut line in block.lines {
            translate(&mut line, area);
            result.lines.push(line);
        }
    }
    ensure!(
        result.lines.iter().any(|l| l.tune.enabled),
        "未找到可替换的文字，请调整范围"
    );
    // Keep the order in which the user outlined the blocks, and the normal
    // reading order inside each. Never coalesce lines across the outlines.
    Ok(result)
}

fn translate(l: &mut Line, area: Rect) {
    let shift = |r: Rect| r.shifted(area.x, area.y);
    l.ink = shift(l.ink);
    l.zone = shift(l.zone).intersect(area);
    l.fit.baseline += area.y;
    l.fit.x += f64::from(area.x);
    for pen in &mut l.fit.positions {
        *pen += f64::from(area.x)
    }
    for icon in &mut l.icons {
        icon.rect = shift(icon.rect)
    }
    for rule in &mut l.underlines {
        rule.rect = shift(rule.rect)
    }
}

// The user chose the area explicitly. Honour verified labels and numbers
// even if automatic paragraph selection would skip a short fragment.
fn choose(l: &Line) -> bool {
    use review::Reason;
    match l.review.reason {
        None => true,
        Some(Reason::Artwork | Reason::Unrecognized) => false,
        _ => {
            l.text().chars().any(char::is_alphanumeric)
                && (l.fit.exact >= 0.97 || l.reading.score >= 0.87 && l.text().chars().count() >= 2)
        }
    }
}

struct Sample {
    face: Face,
    color: Color,
    tracking: f64,
    weight: usize,
}
fn representative(samples: &[Sample]) -> Option<&Sample> {
    // Vote by character support, not by rectangle height. An isolated
    // heading inside a manually selected paragraph should not dominate it.
    samples.iter().max_by_key(|s| {
        let votes: usize = samples
            .iter()
            .filter(|other| {
                other.face.family == s.face.family
                    && (other.face.size - s.face.size).abs() <= 0.6
                    && other.face.weight.abs_diff(s.face.weight) <= 100
                    && (0..3).all(|c| other.color[c].abs_diff(s.color[c]) <= 16)
            })
            .map(|o| o.weight)
            .sum();
        (votes, s.weight)
    })
}

fn style_group(lines: &mut [Line]) {
    let mut body = Vec::new();
    let mut western = Vec::new();
    for l in lines.iter_mut() {
        l.review = review::assess(l);
        l.tune.enabled = choose(l);
        l.manual = true;
        if !l.tune.enabled {
            continue;
        }
        let (face, latin, color) = reader::line_faces(l);
        let n = l.text().chars().filter(|&ch| han(ch)).count();
        let letters = l.text().chars().filter(char::is_ascii_alphanumeric).count();
        let sample = |face: Face, chars: usize| Sample {
            face,
            color,
            tracking: l.fit.tracking,
            weight: chars.clamp(1, 64) * (1 + (l.fit.exact.clamp(0., 1.) * 9.).round() as usize),
        };
        if letters > 0 {
            western.push(sample(latin.unwrap_or_else(|| face.clone()), letters));
        }
        if n > 0 || letters == 0 {
            body.push(sample(face, n));
        }
    }
    let latin = representative(&western);
    let Some(main) = representative(&body).or(latin) else {
        return;
    };
    let mut face = main.face.clone();
    if body.is_empty() && !crate::font_index::supports_han_sample(&face.family) {
        face.family = crate::raster::DEFAULT_FONT.into();
    }
    for l in lines.iter_mut().filter(|l| l.tune.enabled) {
        let t = &mut l.tune;
        t.coherent = true;
        t.family.clone_from(&face.family);
        t.size = face.size;
        t.weight = face.weight;
        t.mode = face.mode;
        t.latin = latin.map(|sample| sample.face.clone());
        t.color = Some(main.color);
        t.tracking = main.tracking - l.fit.tracking;
        // Partial underlines are part of the original proof. Keep those
        // measurements intact, but don't underline a random replacement word.
        if !l.underlines.is_empty() {
            t.styles.push(SpanStyle {
                start: 0,
                end: l.fit.positions.len(),
                underline: Some(false),
                ..Default::default()
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::{Mode, Quality};

    #[test]
    fn boundaries_can_touch_but_never_claim_the_same_pixel() {
        let bounds = Rect::new(0, 0, 200, 80);
        let items = [Rect::new(10, 8, 50, 50), Rect::new(60, 10, 18, 25)];
        assert!(valid_rect(Rect::new(60, 35, 48, 20), bounds, &items, None));
        assert!(valid_rect(Rect::new(1, 1, 59, 47), bounds, &items, Some(0)));
        for r in [
            Rect::new(59, 35, 48, 20),
            Rect::new(60, 34, 48, 20),
            Rect::new(-1, 10, 10, 10),
            Rect::new(1, 1, 4, 7),
            Rect::new(100, 15, 101, 40),
        ] {
            assert!(!valid_rect(r, bounds, &items, None))
        }
    }

    #[test]
    fn a_region_shares_one_pair_of_faces_but_keeps_the_original_proof() {
        use crate::{
            model::{Fit, Reading},
            pixels::linear_lut,
        };
        let sample = |text: &str, face: Face, color: Color| {
            let n = text.chars().count();
            Line {
                ink: Rect::new(6, 6, 16 * n as i32, 16),
                zone: Rect::new(0, 0, 360, 28),
                bg: [255; 3],
                fg: color,
                reading: Reading {
                    text: text.into(),
                    score: 1.,
                    ..Default::default()
                },
                fit: Fit {
                    face,
                    foreground: color,
                    background: [255; 3],
                    lut: linear_lut([255; 3], color),
                    exact: 1.,
                    similarity: 1.,
                    x: 6.,
                    baseline: 21,
                    advance: n as f64 * 16.,
                    positions: (0..n).map(|i| 6. + i as f64 * 16.).collect(),
                    ..Default::default()
                },
                ..Default::default()
            }
        };
        let title = Face::new("SimSun", 22., 700, 12);
        let body = Face::new("Microsoft YaHei", 16., 400, 12);
        let latin = Face::new("Arial", 18., 400, 12);
        let mut lines = vec![
            sample("页面标题", title.clone(), [70, 80, 110]),
            sample("今天上午的工作全部完成", body.clone(), [28; 3]),
            sample("下班前请把文件发给同事", body.clone(), [28; 3]),
            sample("Project notes", latin.clone(), [28; 3]),
        ];
        style_group(&mut lines);
        assert!(lines.iter().all(|l| l.tune.enabled && l.tune.coherent));
        for l in &lines {
            assert_eq!(l.face(), body);
            assert_eq!(l.tune.latin.as_ref(), Some(&latin));
            assert_eq!(l.tune.color, Some([28; 3]));
        }
        assert_eq!(lines[0].fit.face, title);
        assert_eq!(lines[3].fit.face, latin);
        let mut other = [sample("页面标题", title.clone(), [70, 80, 110])];
        style_group(&mut other);
        assert_eq!(other[0].face(), title);
        assert!(other[0].tune.latin.is_none());
    }

    #[test]
    fn crop_coordinates_include_style_baselines_icons_and_rules() {
        let mut l = Line {
            ink: Rect::new(7, 6, 60, 17),
            zone: Rect::new(0, 0, 110, 30),
            icons: vec![crate::model::InlineIcon {
                at: 1,
                rect: Rect::new(31, 8, 9, 9),
            }],
            underlines: vec![crate::model::Underline {
                start: 2,
                end: 3,
                rect: Rect::new(46, 22, 15, 1),
                color: [10, 40, 90],
            }],
            ..Default::default()
        };
        l.fit.x = 6.25;
        l.fit.baseline = 21;
        l.fit.positions = vec![6.25, 40.5, 46.];
        let area = Rect::new(127, 73, 93, 30);
        translate(&mut l, area);
        assert_eq!(l.zone, area);
        assert_eq!(l.ink, Rect::new(134, 79, 60, 17));
        assert_eq!(l.fit.positions, vec![133.25, 167.5, 173.]);
        assert_eq!(l.fit.x, 133.25);
        assert_eq!(l.fit.baseline, 94);
        assert_eq!(l.icons[0].rect, Rect::new(158, 81, 9, 9));
        assert_eq!(l.underlines[0].rect, Rect::new(173, 95, 15, 1));
    }

    #[test]
    fn real_ocr_isolates_multiline_and_adjacent_crops_without_touching_other_pixels() -> Result<()>
    {
        let mut ocr = crate::analysis::open_ocr()?;
        let source = image::load_from_memory(include_bytes!("../assets/example.png"))?.into_rgb8();
        let cancel = AtomicBool::new(false);
        let boxes = [
            Rect::new(12, 107, 400, 63),
            Rect::new(12, 17, 400, 60),
            Rect::new(430, 8, 60, 106),
        ];
        let mut changes = vec![];
        let mut doc = analyze(&mut ocr, source.clone(), &boxes, false, &cancel, |i, n| {
            changes.push((i, n))
        })?;
        assert_eq!(changes.first(), Some(&(0, 0)));
        assert_eq!(changes.last(), Some(&(4, 4)));
        assert!(changes.windows(2).all(|w| w[0].0 <= w[1].0));
        assert_eq!(doc.lines.len(), 4);
        assert!(doc.lines[0].text().starts_with("项目上线"));
        assert!(doc.lines[2].text().starts_with("今天上午"));
        for (group, &area) in doc.lines.chunks_exact(2).zip(&boxes) {
            assert_eq!(group[0].face(), group[1].face());
            for l in group {
                assert!(l.manual && l.tune.enabled && l.tune.coherent);
                assert_eq!(area.intersect(l.ink), l.ink);
                assert_eq!(area.intersect(l.zone), l.zone);
            }
        }
        // Force the last glyph against the right edge of each box.
        for l in &mut doc.lines {
            l.tune.width = 500;
        }
        let text = "夜幕降临街边的小店亮起了灯光，走过来的人撑着一把伞。"
            .repeat(8)
            .chars()
            .collect::<Vec<_>>();
        let page = reader::paginate_adaptive(&doc, &text, 0, false);
        let drawn = reader::render_with_quality(&doc, &page, Mode::Replace, Quality::Match);
        let mut changed = [0usize; 2];
        for (x, y, v) in drawn.enumerate_pixels() {
            if *v != source[(x, y)] {
                let i = boxes[..2]
                    .iter()
                    .position(|r| r.contains(x as i32, y as i32))
                    .expect("escaped selection");
                changed[i] += 1;
            }
        }
        assert!(changed.iter().all(|n| *n > 100));
        let adjacent = [Rect::new(6, 15, 176, 32), Rect::new(182, 15, 257, 32)];
        let split = analyze(
            &mut ocr,
            source.clone(),
            &adjacent,
            false,
            &cancel,
            |_, _| {},
        )?;
        assert_eq!(split.lines.len(), 2);
        assert_eq!(split.lines[0].zone.right(), 182);
        assert_eq!(split.lines[1].zone.x, 182);
        assert_eq!(
            split.lines.iter().map(Line::text).collect::<String>(),
            "今天上午的例会将于九点开始，请准时参加。"
        );
        assert!(
            analyze(
                &mut ocr,
                source.clone(),
                &boxes[2..],
                false,
                &cancel,
                |_, _| {}
            )
            .is_err()
        );
        let interrupted = analyze(&mut ocr, source, &boxes, false, &cancel, |_, _| {
            cancel.store(true, Ordering::Release)
        });
        assert!(interrupted.is_err());
        Ok(())
    }
}
