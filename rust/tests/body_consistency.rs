//! Synthetic layout replays. These test the composition of measured lines,
//! not OCR accuracy. All text and all pixels are generated locally here.
use chameleon::{
    model::{Document, Face, Fit, InlineIcon, Line, Reading, Rect, Segment, StyleRun, Underline},
    pixels::{linear_lut, paint_runs_shaped},
    reader::{self, Mode, Page, Quality},
};
use image::{GrayImage, Luma, Rgb, RgbImage};
use std::collections::BTreeSet;

const PAPER: [u8; 3] = [255; 3];
const INK: [u8; 3] = [31, 35, 41];
const SOURCE: &str =
    "北方的山路蜿蜒而下林间晨露映着远方的船影天边微亮溪边有一个孩子在静静等待夏天的最后一阵风";
const STORY: &str =
    "路旁有一棵高大的榕树，风吹过的时候，叶子在树梢沙沙作响。雨后的傍晚，河面映出了天边的云彩。";

#[derive(Clone, Copy, Debug)]
enum Fixture {
    Mixed,
    Plain,
    Drift,
    Low,
    Stable,
}

fn synthetic(kind: Fixture, count: usize) -> Document {
    let large = matches!(kind, Fixture::Drift);
    let width = if large {
        861
    } else if count == 6 {
        883
    } else {
        888
    };
    let height = if large {
        33 * count + 4
    } else if count == 6 {
        165
    } else {
        613
    };
    let mut doc = Document {
        source: RgbImage::from_pixel(width, height as u32, Rgb(PAPER)),
        grid: GrayImage::new(width, height as u32),
        ..Default::default()
    };
    let em = if large { 20. } else { 17. };
    let len = if large { 41 } else { 50 };
    for i in 0..count {
        let stable = matches!(kind, Fixture::Stable);
        let low = matches!(kind, Fixture::Low);
        let odd = large && i % 3 == 1;
        let x = if !stable && i % 4 == 0 { 2.25 } else { 2. };
        let pitch = if large {
            19.75
        } else if !stable && i % 3 == 0 {
            17.3125
        } else {
            17.25
        };
        let y = if large {
            22 + i as i32 * 33
        } else if count == 6 {
            [18, 46, 73, 101, 129, 156][i]
        } else {
            20 + i as i32 * 30
        };
        let family = if odd {
            "Microsoft YaHei UI"
        } else {
            "Microsoft YaHei"
        };
        let color = if odd { [39, 45, 51] } else { INK };
        let mode = if odd { 45 } else { 12 };
        let face = Face::new(family, em, if odd { 700 } else { 400 }, mode);
        let score = if stable {
            1.
        } else if low {
            0.71 + i as f64 * 0.01
        } else {
            [0.80, 0.9999, 0.9999, 0.74, 0.9999, 0.93][i % 6]
        };
        let lut = linear_lut(PAPER, color);
        let text = SOURCE.chars().cycle().skip(i).take(len).collect::<Vec<_>>();
        let mut positions = (0..len)
            .map(|k| ((x + k as f64 * pitch) * 4.).round() / 4.)
            .collect::<Vec<_>>();
        if matches!(kind, Fixture::Mixed) && i == 3 {
            // Simulate a bad OCR pen estimate, not a missing book character.
            positions[11] = positions[10]
        }
        let noisy = matches!(kind, Fixture::Mixed | Fixture::Low) && i % 3 == 0;
        let runs = if noisy {
            (0..12)
                .map(|k| {
                    let accent = k % 3 == 1;
                    let mut f = face.clone();
                    if accent {
                        f.weight = 700;
                        f.mode = 45;
                    }
                    StyleRun {
                        start: k * 4,
                        end: if k == 11 { len } else { k * 4 + 4 },
                        face: f,
                        dy: if accent { 1 } else { 0 },
                        lut: if accent {
                            linear_lut(PAPER, [48, 50, 58])
                        } else {
                            lut
                        },
                        subpixel: true,
                    }
                })
                .collect()
        } else if !stable && i % 3 == 1 {
            vec![StyleRun {
                start: 0,
                end: len,
                face: face.clone(),
                dy: 0,
                lut,
                subpixel: true,
            }]
        } else {
            vec![]
        };
        let zone = Rect::new(0, (y - em as i32 - 1).max(0), width as i32, em as i32 + 6);
        let mut line = Line {
            ink: Rect::new(
                2,
                y - em as i32 + 2,
                (len as f64 * pitch).ceil() as i32,
                em as i32 + 2,
            ),
            zone,
            bg: PAPER,
            fg: color,
            fit: Fit {
                face: face.clone(),
                x,
                positions: positions.clone(),
                baseline: y,
                advance: len as f64 * pitch,
                tracking: pitch - em,
                runs,
                exact: score,
                similarity: 0.996,
                lut,
                foreground: color,
                background: PAPER,
                subpixel: true,
                ..Default::default()
            },
            reading: Reading {
                text: text.iter().collect(),
                score: 1.,
                ..Default::default()
            },
            ..Default::default()
        };
        line.erase = GrayImage::from_pixel(line.ink.w as _, line.ink.h as _, Luma([255]));
        line.fill = RgbImage::from_pixel(line.ink.w as _, line.ink.h as _, Rgb(PAPER));
        let original = [StyleRun {
            start: 0,
            end: len,
            face,
            dy: 0,
            lut,
            subpixel: true,
        }];
        let area = Rect::image(&doc.source);
        paint_runs_shaped(
            &mut doc.source,
            area,
            &text,
            &positions,
            y,
            &original,
            None,
            false,
            false,
        );
        doc.lines.push(line)
    }
    doc
}

fn repeated(doc: &Document, quality: Quality, on: bool) -> (Page, RgbImage) {
    let book = vec!['田'; doc.lines.len() * 64];
    let page = if on {
        reader::paginate_adaptive(doc, &book, 0, false)
    } else {
        reader::paginate(doc, &book, 0, false)
    };
    let out = reader::render_with_quality(doc, &page, Mode::Replace, quality);
    (page, out)
}

fn stats(page: &Page, frame: &RgbImage, size: i32) -> serde_json::Value {
    let mut energy = vec![];
    let mut templates = BTreeSet::new();
    let mut phases = BTreeSet::new();
    let mut widths = vec![];
    for row in &page.rows {
        widths.extend(row.positions.windows(2).map(|x| x[1] - x[0]));
        for &pen in &row.positions {
            let mut pixels = vec![];
            let mut sum = 0.;
            let x = pen.round() as i32;
            phases.insert((pen.fract() * 8.).round() as u8);
            // Exclude the one-pixel edge of the next cell.
            for y in row.baseline - size + 2..row.baseline + 3 {
                for p in x + 1..x + size - 1 {
                    let c = frame[(p as u32, y as u32)].0;
                    let density =
                        255. - (0.2126 * c[0] as f64 + 0.7152 * c[1] as f64 + 0.0722 * c[2] as f64);
                    sum += density * density;
                    pixels.extend_from_slice(&c)
                }
            }
            templates.insert(pixels);
            energy.push(sum);
        }
    }
    let (mut average, mut variance) = (0., 0.);
    for (i, &sample) in energy.iter().enumerate() {
        let delta = sample - average;
        average += delta / (i + 1) as f64;
        variance += delta * (sample - average);
    }
    let deviation = (variance / energy.len() as f64).sqrt();
    serde_json::json!({"characters":energy.len(),"phases_eighths":phases,"templates":templates.len(),
        "ink_energy_cv":deviation/average,"minimum_step":widths.into_iter().fold(f64::INFINITY,f64::min)})
}

#[test]
fn repeated_han_coverage_and_progress() {
    let mut checks = vec![];
    let report = std::env::var_os("CHAMELEON_BODY_REPORT").map(std::path::PathBuf::from);
    if let Some(dir) = &report {
        std::fs::create_dir_all(dir).unwrap()
    }
    for (fixture, count) in [
        (Fixture::Mixed, 6),
        (Fixture::Plain, 20),
        (Fixture::Drift, 8),
        (Fixture::Low, 6),
    ] {
        let doc = synthetic(fixture, count);
        let em = doc.lines[0].fit.face.size as i32;
        let (old, prior) = repeated(&doc, Quality::Auto, false);
        let (page, out) = repeated(&doc, Quality::Auto, true);
        let before = stats(&old, &prior, em);
        let after = stats(&page, &out, em);
        eprintln!("{fixture:?} {before} -> {after}");
        let anchor = page.rows[0].adaptive_run(0).unwrap();
        assert_eq!(anchor.face.weight, 400);
        for (i, row) in page.rows.iter().enumerate() {
            let style = row.adaptive.as_ref().expect("body style assigned");
            assert!(
                style
                    .runs
                    .iter()
                    .all(|r| r.face == anchor.face && r.dy == 0 && r.lut == anchor.lut)
            );
            assert_eq!(row.baseline, doc.lines[i].fit.baseline);
            assert!(
                row.positions
                    .windows(2)
                    .all(|p| p[1] - p[0] >= em as f64 - 0.5)
            );
            assert!(!row.keep);
        }
        if em == 17 {
            assert_eq!(after["templates"], 1);
            assert_eq!(after["ink_energy_cv"], 0.);
            for mode in [Quality::Clear, Quality::Match] {
                let (p, img) = repeated(&doc, mode, true);
                assert_eq!(stats(&p, &img, em)["templates"], 1);
                assert_eq!(p.end, page.end)
            }
        } else {
            assert!(
                after["ink_energy_cv"].as_f64().unwrap()
                    < before["ink_energy_cv"].as_f64().unwrap()
            );
        }
        if let Some(dir) = &report {
            for (active, name, frame) in [(false, "off", prior), (true, "on", out)] {
                frame
                    .save(dir.join(format!("{fixture:?}-{name}.png")))
                    .unwrap();
                let book = STORY.repeat(32).chars().collect::<Vec<_>>();
                let page = if active {
                    reader::paginate_adaptive(&doc, &book, 0, false)
                } else {
                    reader::paginate(&doc, &book, 0, false)
                };
                reader::render_with_quality(&doc, &page, Mode::Replace, Quality::Auto)
                    .save(dir.join(format!("{fixture:?}-story-{name}.png")))
                    .unwrap()
            }
        }
        checks.push(serde_json::json!({"fixture":format!("{fixture:?}"),"rows":count,"size":em,"before":before,"after":after}));
    }
    if let Some(dir) = report {
        let data = serde_json::json!({"input":"Synthetic source lines, assumed fit scores and measured pen positions. No original screenshot or OCR. Ink energy is squared luminance contrast within repeated glyph cells.","character":"田","checks":checks});
        std::fs::write(
            dir.join("summary.json"),
            serde_json::to_vec_pretty(&data).unwrap(),
        )
        .unwrap()
    }
}

#[test]
fn original_text_stable_grids_and_explicit_edits_win() {
    let mut doc = synthetic(Fixture::Mixed, 6);
    let same = doc
        .lines
        .iter()
        .map(|l| l.text())
        .collect::<Vec<_>>()
        .join("\n")
        .chars()
        .collect::<Vec<_>>();
    let old = reader::paginate(&doc, &same, 0, true);
    let matching = reader::paginate_adaptive(&doc, &same, 0, true);
    for (a, b) in old.rows.iter().zip(&matching.rows) {
        assert!(b.adaptive.is_none());
        assert_eq!(a.positions, b.positions)
    }
    let (stable, _) = repeated(&synthetic(Fixture::Stable, 6), Quality::Match, true);
    assert!(stable.rows.iter().all(|r| r.adaptive.is_none()));
    let t = &mut doc.lines[2].tune;
    t.style_range(3, 6, |s| {
        s.family = Some("SimSun".into());
        s.size = Some(18.);
        s.weight = Some(700);
        s.color = Some([172, 60, 34]);
    });
    reader::set_segment(
        t,
        Segment {
            start: 7,
            end: 9,
            percent: 100,
            transparent: true,
        },
    );
    let (custom, rendered) = repeated(&doc, Quality::Auto, true);
    let row = &custom.rows[2];
    let style = row.adaptive_run(3).unwrap();
    assert_eq!(
        (
            style.face.family.as_str(),
            style.face.size,
            style.face.weight,
            style.lut[255]
        ),
        ("SimSun", 18., 700, [172, 60, 34])
    );
    let b = reader::visible_span(&doc.lines[2], Some(row), 7, 9);
    for y in b.y..b.bottom() {
        for x in b.x..b.right() {
            assert_eq!(
                doc.source[(x as u32, y as u32)],
                rendered[(x as u32, y as u32)]
            )
        }
    }
}

#[test]
fn short_heading_footnote_and_another_surface_are_independent() {
    let mut doc = synthetic(Fixture::Plain, 10);
    for (index, size, weight, letters) in [(0, 17., 700, 15), (9, 13., 400, 32)] {
        let row = &mut doc.lines[index];
        row.reading.text = SOURCE.chars().take(letters).collect();
        row.fit.positions = (0..letters).map(|i| 2. + size * i as f64).collect();
        row.fit.advance = size * letters as f64;
        row.ink.w = row.fit.advance as i32;
        row.fit.face.size = size;
        row.fit.face.weight = weight;
        row.fit.exact = 1.;
        row.fit.runs.clear();
    }
    let other = &mut doc.lines[4];
    other.bg = [24, 33, 43];
    other.fg = [231, 242, 236];
    other.fit.runs.clear();
    other.fit.foreground = other.fg;
    other.fit.background = other.bg;
    other.fit.lut = linear_lut(other.bg, other.fg);
    let page = reader::paginate_adaptive(&doc, &vec!['诗'; 700], 0, false);
    for i in [0, 4, 9] {
        assert!(
            page.rows[i].adaptive.is_none(),
            "unrelated style affected on row {i}"
        );
    }
    assert!(page.rows[2].adaptive.is_some());
    assert!(page.rows[6].adaptive.is_some());
}

#[test]
fn decorated_lines_receive_body_style_without_losing_their_anchors() {
    let mut doc = synthetic(Fixture::Plain, 6);
    let marked = &mut doc.lines[3];
    marked.fit.baseline += 3;
    marked.fit.face.weight = 700;
    marked.underlines.push(Underline {
        start: 2,
        end: 5,
        rect: Rect::new(37, 103, 51, 1),
        color: [43, 114, 201],
    });
    let illustrated = &mut doc.lines[1];
    illustrated.icons.push(InlineIcon {
        at: 4,
        rect: Rect::new(76, 32, 15, 15),
    });
    for pen in &mut illustrated.fit.positions[4..] {
        *pen += 24.
    }
    illustrated.fit.advance += 24.;
    illustrated.fit.face.weight = 700;
    for part in &mut illustrated.fit.runs {
        part.face.weight = 700;
    }
    let page = reader::paginate_adaptive(&doc, &vec!['星'; 400], 0, false);
    for i in [1, 3] {
        let row = &page.rows[i];
        assert_eq!(row.adaptive_run(0).unwrap().face.weight, 400);
        assert_eq!(row.text.chars().count(), row.positions.len());
    }
    assert!(page.rows[1].positions[4] >= 91.);
    assert!((page.rows[3].baseline - 101).abs() <= 1);
    assert!(
        reader::display_spans(&doc.lines[3], Some(&page.rows[3]))
            .iter()
            .any(|s| s.start == 2 && s.end == 5 && s.underline)
    );
}

#[test]
fn a_paper_coloured_misfit_cannot_erase_the_whole_paragraph() {
    let mut doc = synthetic(Fixture::Low, 6);
    for l in &mut doc.lines {
        l.fit.runs.clear();
        l.fit.foreground = PAPER;
        l.fit.lut = linear_lut(PAPER, PAPER);
    }
    let (page, frame) = repeated(&doc, Quality::Auto, true);
    for row in &page.rows {
        assert_eq!(row.adaptive_run(0).unwrap().lut[255], INK)
    }
    assert!(frame.pixels().filter(|p| p[0] < 160).count() > 500);
}

#[test]
fn dialogue_dashes_and_closing_quotes_keep_their_order_and_cells() {
    let doc = synthetic(Fixture::Mixed, 6);
    let story = "“好久不见。”她低声说道——《竹林里的故事》里也是这样写的……（风声停了）".repeat(25);
    let text: Vec<_> = story.chars().collect();
    let mut offset = 0;
    let mut reconstructed = String::new();
    while offset < text.len() {
        let page = reader::paginate_adaptive(&doc, &text, offset, false);
        assert!(page.end > offset);
        for row in page.rows.iter().filter(|r| !r.keep) {
            assert!(row.positions.windows(2).all(|w| w[1] > w[0]));
            reconstructed.push_str(&row.text)
        }
        offset = page.end;
    }
    assert_eq!(story, reconstructed);
}

#[test]
fn short_paragraph_tails_receive_but_cannot_vote_for_a_new_style() {
    let mut doc = synthetic(Fixture::Plain, 6);
    for (text, color, weight, accepted) in [
        ("就在这里，", INK, 400, true),
        ("他点点头。”", INK, 400, true),
        ("小船还没离岸。", INK, 400, true),
        ("明天。", INK, 400, false),
        ("我还在这里。", [115, 118, 120], 400, false),
        ("第一章 启航。", INK, 400, false),
        ("只看这一行。", INK, 700, false),
        ("二、等候确认。", INK, 400, false),
        ("（三）整理现场。", INK, 400, false),
        ("1. 进度已更新。", INK, 400, false),
        ("备注：填写日期。", INK, 400, false),
        ("下周工作安排", INK, 400, false),
    ] {
        let last = doc.lines.last_mut().unwrap();
        last.reading.text = text.into();
        let n = text.chars().count();
        last.fit.positions = (0..n).map(|i| 2. + 17.25 * i as f64).collect();
        last.fit.runs.clear();
        last.fit.face.mode = 45;
        last.fit.face.weight = weight;
        last.fit.lut = linear_lut(PAPER, color);
        last.fit.foreground = color;
        last.fg = color;
        last.ink.w = (17.25 * n as f64).ceil() as i32;
        last.fit.advance = 17.25 * n as f64;
        let (projected, _) = reader::layout_adaptive(
            &doc,
            5,
            &"书桌上落了一片花瓣。".chars().collect::<Vec<_>>(),
            0,
            false,
        );
        assert_eq!(projected.adaptive.is_some(), accepted, "{text}");
        if accepted {
            assert_eq!(projected.adaptive_run(0).unwrap().face.mode, 12);
            let (stop, n) = reader::layout_adaptive(&doc, 5, &['，', '”'], 0, false);
            assert_eq!(n, 2);
            assert_eq!(stop.adaptive_run(0).unwrap().face.mode, 12);
        }
        let original = text.chars().collect::<Vec<_>>();
        let (same, _) = reader::layout_adaptive(&doc, 5, &original, 0, false);
        assert!(same.adaptive.is_none())
    }
}
