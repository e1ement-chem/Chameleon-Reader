//! Synthetic, deterministic coordinates for verifying column layout. Each
//! source image is rendered from its own measured font and pen positions.
//! No screen capture, personal files or source-letter recognition are used.
use chameleon::{
    model::{Document, Face, Fit, Line, Reading, Rect, StyleRun, Tuning},
    pixels::{linear_lut, paint_runs_shaped},
    reader::{self, Mode, Page, Quality},
};
use image::{GrayImage, Luma, Rgb, RgbImage};
use serde_json::{Value, json};

const BG: [u8; 3] = [255; 3];
const FG: [u8; 3] = [31, 35, 41];
const HAN: &str = "海船穿过灯火映照的长桥城西的白杨树在清晨的雨里摇晃岸上的行人撑开雨伞向码头走去";
// The period is coprime to the 34-cell line width. Different leading
// glyphs expose their natural bearings at the same projected pen.
const GRID_TEXT: &str = "白鹭飞过雨后的山林沿河有许多低矮的小木屋炊烟慢慢地升起又散成灰色的雾远方的水面上一条渔船正顺风远行";
const STORY: &str = "雨停了，远处的钟声还在水面上回荡。她推开窗，白色的船帆从桥下经过，惊起了岸边几只沉睡的水鸟。风中带着初秋的凉意，街上的几家店铺已经升起了招牌。沿河走了十来分钟，就能看见山脚下那座小小的车站。";
const X: [f64; 8] = [1.5, 0., 2., -1., 0., -2., 1., -1.];
const Y: [i32; 8] = [0, 2, -1, 1, -2, 0, 1, 0];

#[derive(Clone, Copy, Debug)]
enum Style {
    Exact,
    Noisy,
    Stable,
    Columns,
}

fn fixture(style: Style) -> Document {
    let width = if matches!(style, Style::Columns) {
        1280
    } else {
        652
    };
    let height = 477;
    let mut doc = Document {
        source: RgbImage::from_pixel(width, height, Rgb(BG)),
        grid: GrayImage::new(width, height),
        ..Default::default()
    };
    for i in 0..16 {
        add(&mut doc, style, i, false);
        if matches!(style, Style::Columns) {
            add(&mut doc, style, i, true);
        }
    }
    doc
}

fn add(doc: &mut Document, style: Style, i: usize, right: bool) {
    let k = i % 8;
    let exact = matches!(style, Style::Exact | Style::Stable);
    let stable = matches!(style, Style::Stable);
    let single = i < 8;
    let n = if i == 15 {
        7
    } else if k == 0 {
        if single { 32 } else { 33 }
    } else {
        34
    };
    let step = if right { 16. } else { 17.25 };
    let left = if right { 702. } else { 24. };
    let t = if right { 15.5 } else { 17. };
    let base_step = if right { 26.5 } else { 27.625 };
    let frame = if single { 24. } else { 254. };
    let baseline = (frame + base_step * k as f64).round() as i32
        + if stable {
            0
        } else if right {
            -Y[k]
        } else {
            Y[k]
        };
    let wobble = if exact {
        0.
    } else {
        [0., 0.5, 0., 0., 1., 0., 0., 0.][k]
    };
    let size = t + wobble;
    let font = Face::new("Microsoft YaHei", size, 400, 12);
    let origin =
        left + if k == 0 {
            step * if single { 2. } else { 1. }
        } else {
            0.
        } + if stable {
            0.
        } else if right {
            -X[k]
        } else {
            X[k]
        };
    let pitch = step
        + if exact {
            0.
        } else {
            [0.125, 0., 0., 0.25, -0.125, 0., 0., 0.][k]
        };
    let pens: Vec<_> = (0..n)
        .map(|idx| ((origin + idx as f64 * pitch) * 4.).round() / 4.)
        .collect();
    let mut chars = HAN
        .chars()
        .cycle()
        .skip((i * 7) % 19)
        .take(n)
        .collect::<Vec<_>>();
    if i == 15 {
        chars[n - 1] = '。'
    }
    let lut = linear_lut(BG, FG);
    let runs = [StyleRun {
        start: 0,
        end: n,
        face: font.clone(),
        dy: 0,
        lut,
        subpixel: true,
    }];
    let box_y = (frame + base_step * k as f64).round() as i32;
    let zone = Rect::new(
        if right { 662 } else { 0 },
        box_y - 19,
        if right { 618 } else { 646 },
        base_step.floor() as i32,
    );
    let mut rendered = RgbImage::from_pixel(zone.w as u32, zone.h as u32, Rgb(BG));
    paint_runs_shaped(
        &mut rendered,
        zone,
        &chars,
        &pens,
        baseline,
        &runs,
        None,
        false,
        false,
    );
    let ink = rendered
        .enumerate_pixels()
        .filter(|(_, _, p)| p.0 != BG)
        .map(|(x, y, _)| Rect::new(zone.x + x as i32, zone.y + y as i32, 1, 1))
        .reduce(Rect::union)
        .unwrap();
    image::imageops::replace(&mut doc.source, &rendered, zone.x as i64, zone.y as i64);
    doc.lines.push(Line {
        ink,
        zone,
        bg: BG,
        fg: FG,
        fill: RgbImage::from_pixel(ink.w as u32, ink.h as u32, Rgb(BG)),
        erase: GrayImage::from_pixel(ink.w as u32, ink.h as u32, Luma([255])),
        fit: Fit {
            face: font,
            x: origin,
            baseline,
            positions: pens,
            advance: pitch * (n - 1) as f64 + pitch.max(size),
            tracking: pitch - size,
            foreground: FG,
            background: BG,
            lut,
            subpixel: true,
            similarity: 1.,
            exact: if exact {
                1.
            } else {
                [0.84, 0.95, 0.9999, 0.77, 0.99, 1., 1., 0.96][k]
            },
            ..Default::default()
        },
        reading: Reading {
            text: chars.into_iter().collect(),
            score: 1.,
            ..Default::default()
        },
        ..Default::default()
    });
}

fn spread(values: impl Iterator<Item = f64>) -> f64 {
    let (min, max) = values.fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| {
        (a.min(v), b.max(v))
    });
    max - min
}

fn measure(doc: &Document, page: &Page, frame: &RgbImage, ids: &[usize]) -> Value {
    let rows = ids.iter().map(|&i| &page.rows[i]).collect::<Vec<_>>();
    let pens = rows.iter().map(|r| r.positions[0]).collect::<Vec<_>>();
    let end = rows
        .iter()
        .map(|r| r.positions.last().unwrap())
        .copied()
        .collect::<Vec<_>>();
    let baselines = rows.iter().map(|r| r.baseline).collect::<Vec<_>>();
    let line_gaps = baselines
        .windows(2)
        .map(|p| (p[1] - p[0]) as f64)
        .collect::<Vec<_>>();
    let steps = rows
        .iter()
        .map(|r| (*r.positions.last().unwrap() - r.positions[0]) / (r.positions.len() - 1) as f64)
        .collect::<Vec<_>>();
    let mut normal = pens[1..].to_vec();
    normal.sort_by(f64::total_cmp);
    let indent = pens[0] - normal[normal.len() / 2];
    let tail = doc.lines[*ids.last().unwrap()].fit.positions.len() < 10;
    let right_count = ids.len() - usize::from(tail);
    let mut starts = Vec::new();
    let mut stops = Vec::new();
    let mut bearings = Vec::new();
    let mut pitches = Vec::new();
    for &i in ids {
        let row = &page.rows[i];
        let zone = doc.lines[i].zone;
        let dark = |x: i32| {
            (zone.y..zone.bottom()).any(|y| {
                let p = frame[(x as u32, y as u32)];
                (p[0] as i32 + 2 * p[1] as i32 + p[2] as i32) < 4 * 155
            })
        };
        let left = (zone.x..zone.right()).find(|&x| dark(x)).unwrap();
        let right = (zone.x..zone.right()).rev().find(|&x| dark(x)).unwrap() + 1;
        starts.push(left);
        stops.push(right);
        bearings.push(left as f64 - row.positions[0]);
        pitches.extend(row.positions.windows(2).map(|x| x[1] - x[0]));
    }
    json!({"lines":ids,"positions":pens,"last_origins":end,"baselines":baselines,
        "indent":indent,"first_spread":spread(pens[1..].iter().copied()),
        "last_spread":spread(end[..right_count].iter().copied()),
        "y_spread":spread(line_gaps.iter().copied()),
        "x_step_spread":spread(steps.iter().copied()),
        "first_ink":starts,"last_ink":stops,"side_bearings":bearings,
        "first_ink_spread":spread(starts[1..].iter().map(|&x|x as f64)),
        "last_ink_spread":spread(stops[..right_count].iter().map(|&x|x as f64)),
        "mean_steps":steps,"last_short":tail,"letters":rows.iter().map(|r|r.positions.len()).collect::<Vec<_>>(),
        "minimum_step":pitches.iter().copied().fold(f64::INFINITY,f64::min),
        "step_spread":spread(pitches.into_iter())})
}

#[test]
fn align_independent_text_blocks_and_keep_fractional_grid() {
    let output = std::env::var_os("CHAMELEON_COLUMNS").map(std::path::PathBuf::from);
    let mut records = vec![];
    for style in [Style::Exact, Style::Noisy, Style::Columns] {
        let doc = fixture(style);
        let count = if matches!(style, Style::Columns) {
            2
        } else {
            1
        };
        let text = GRID_TEXT.repeat(50).chars().collect::<Vec<_>>();
        let old = reader::paginate(&doc, &text, 0, false);
        let fresh = reader::paginate_adaptive(&doc, &text, 0, false);
        let before = reader::render_with_quality(&doc, &old, Mode::Replace, Quality::Auto);
        let after = reader::render_with_quality(&doc, &fresh, Mode::Replace, Quality::Auto);
        let mut groups = vec![];
        for col in 0..count {
            for section in 0..2 {
                let ids: Vec<_> = (section * 8..section * 8 + 8)
                    .map(|i| i * count + col)
                    .collect();
                let a = measure(&doc, &old, &before, &ids);
                let b = measure(&doc, &fresh, &after, &ids);
                let pitch = if col == 0 { 17.25 } else { 16. };
                assert!(b["first_spread"].as_f64().unwrap() <= 0.5);
                assert!(b["last_spread"].as_f64().unwrap() <= 0.5);
                assert!(b["y_spread"].as_f64().unwrap() <= 1.);
                assert!(b["x_step_spread"].as_f64().unwrap() <= 0.18);
                assert!(
                    (b["indent"].as_f64().unwrap() - pitch * if section == 0 { 2. } else { 1. })
                        .abs()
                        <= 0.55
                );
                assert!(b["minimum_step"].as_f64().unwrap() >= pitch - 0.65);
                let page = &fresh.rows;
                if section == 1 {
                    assert!(page[*ids.last().unwrap()].positions.len() <= 7);
                    let gap = page[ids[0]].baseline - page[ids[0] - count].baseline;
                    assert!(gap >= 34, "lost inter-paragraph gap: {gap}")
                }
                for &i in &ids {
                    let l = &doc.lines[i];
                    let r = &fresh.rows[i];
                    assert!(r.baseline > l.zone.y && r.baseline < l.zone.bottom());
                    assert!(r.positions[0] >= l.zone.x as f64);
                    assert!(*r.positions.last().unwrap() + pitch <= l.zone.right() as f64 + 0.55);
                    assert!(r.positions.windows(2).all(|w| w[0] < w[1]));
                }
                groups.push(json!({"column":col,"section":section,"off":a,"on":b}));
            }
        }
        records.push(json!({"fixture":format!("{style:?}"),"groups":groups}));
        if let Some(dir) = &output {
            std::fs::create_dir_all(dir).unwrap();
            doc.source
                .save(dir.join(format!("{style:?}-source.png")))
                .unwrap();
            let story = STORY.repeat(24).chars().collect::<Vec<_>>();
            for (mode, run) in [
                (
                    "off",
                    reader::paginate as fn(&Document, &[char], usize, bool) -> Page,
                ),
                ("on", reader::paginate_adaptive),
            ] {
                for (name, body) in [("", &text), ("-story", &story)] {
                    let page = run(&doc, body, 0, false);
                    let frame =
                        reader::render_with_quality(&doc, &page, Mode::Replace, Quality::Auto);
                    frame
                        .save(dir.join(format!("{style:?}{name}-{mode}.png")))
                        .unwrap()
                }
            }
        }
    }
    if let Some(dir) = output {
        std::fs::write(
            dir.join("columns.json"),
            serde_json::to_vec_pretty(&records).unwrap(),
        )
        .unwrap();
    }
}

#[test]
fn already_regular_grid_and_source_proof_are_unchanged() {
    let doc = fixture(Style::Stable);
    let text = GRID_TEXT.repeat(20).chars().collect::<Vec<_>>();
    let page = reader::paginate_adaptive(&doc, &text, 0, false);
    let old = reader::paginate(&doc, &text, 0, false);
    for (a, b) in page.rows.iter().zip(&old.rows) {
        assert_eq!(a.positions, b.positions);
        assert_eq!(a.baseline, b.baseline);
    }
    let doc = fixture(Style::Noisy);
    let text = doc
        .lines
        .iter()
        .map(|l| l.text())
        .collect::<Vec<_>>()
        .join("\n")
        .chars()
        .collect::<Vec<_>>();
    let page = reader::paginate_adaptive(&doc, &text, 0, true);
    let old = reader::paginate(&doc, &text, 0, true);
    for (a, b) in page.rows.iter().zip(&old.rows) {
        assert_eq!(a.positions, b.positions);
        assert_eq!(a.baseline, b.baseline);
    }
    assert!(reader::render(&doc, &page, Mode::Proof) == reader::render(&doc, &old, Mode::Proof));
}

#[test]
fn explicit_coordinates_are_not_regularized() {
    let mut doc = fixture(Style::Noisy);
    let i = 2;
    doc.lines[i].tune = Tuning {
        dx: 3,
        dy: 2,
        width: 380,
        tracking: 0.5,
        ..Default::default()
    };
    let page = reader::paginate_adaptive(
        &doc,
        &GRID_TEXT.repeat(20).chars().collect::<Vec<_>>(),
        0,
        false,
    );
    let row = &page.rows[i];
    let l = &doc.lines[i];
    assert_eq!(row.baseline, l.fit.baseline + 2);
    assert!((row.positions[0] - l.fit.x - 3.).abs() < 0.26);
    assert!(row.width <= 380.55)
}

#[test]
fn preserve_titles_notes_lists_and_independent_widths() {
    let mut doc = fixture(Style::Exact);
    let updates = [
        (0, 22., 700, "第一章 小城的故事"),
        (3, 17., 400, "一、等待新资料整理完成后再参加说明会。"),
        (6, 17., 400, "2. 已完成的工作请在周五之前一并提交。"),
        (15, 13., 400, "附注：这里是额外的说明。"),
    ];
    for (index, em, weight, caption) in updates {
        let line = &mut doc.lines[index];
        line.reading.text = caption.into();
        line.fit.face.size = em;
        line.fit.face.weight = weight;
        line.fit.tracking = 0.;
        line.fit.positions = (0..caption.chars().count())
            .map(|j| line.fit.x + em * j as f64)
            .collect();
        line.fit.advance = line.fit.positions.len() as f64 * em;
        line.ink.w = line.fit.advance as i32;
    }
    doc.lines[11].tune.width = 340;
    let text = GRID_TEXT.repeat(20).chars().collect::<Vec<_>>();
    let fresh = reader::paginate_adaptive(&doc, &text, 0, false);
    for (i, _, _, _) in updates {
        let row = &fresh.rows[i];
        assert!(row.adaptive.is_none(), "independent row {i} was included");
        assert_eq!(row.baseline, doc.lines[i].fit.baseline);
        assert_eq!(row.positions[0], doc.lines[i].fit.x)
    }
    assert!(fresh.rows[11].width <= 340.55)
}

#[test]
fn one_row_step_and_whole_page_use_identical_ink_origins() {
    let doc = fixture(Style::Columns);
    let text = GRID_TEXT.repeat(50).chars().collect::<Vec<_>>();
    let all = reader::paginate_adaptive(&doc, &text, 0, false);
    let mut cursor = 0;
    for (i, line) in all.rows.iter().enumerate() {
        let (one, next) = reader::layout_adaptive(&doc, i, &text, cursor, false);
        assert_eq!(one.positions, line.positions);
        assert_eq!(one.text, line.text);
        assert_eq!(one.baseline, line.baseline);
        cursor = next;
    }
    assert_eq!(cursor, all.end)
}

#[test]
fn first_bearing_is_not_a_paragraph_indent() {
    let doc = fixture(Style::Stable);
    let body = &doc.lines[1..7];
    let left_ink = spread(body.iter().map(|line| line.ink.x as f64));
    assert!(
        left_ink >= 1.,
        "fixture needs different visible glyph bearings"
    );
    assert_eq!(spread(body.iter().map(|line| line.fit.x)), 0.);
    let page = reader::paginate_adaptive(
        &doc,
        &GRID_TEXT.repeat(20).chars().collect::<Vec<_>>(),
        0,
        false,
    );
    assert_eq!(
        spread(page.rows[1..7].iter().map(|line| line.positions[0])),
        0.
    )
}

#[test]
fn independently_ended_sentences_keep_their_original_capacities() {
    let mut doc = fixture(Style::Exact);
    doc.lines.truncate(5);
    for (l, count) in doc.lines.iter_mut().zip([20usize, 20, 19, 19, 18]) {
        l.reading.text = HAN.chars().take(count - 1).collect::<String>() + "。";
        l.fit.positions = (0..count).map(|i| l.fit.x + i as f64 * 17.25).collect();
        l.fit.advance = count as f64 * 17.25;
        l.ink.w = (l.fit.advance - 9.).round() as _;
    }
    doc.lines[0].tune.limit = 19;
    let page = reader::paginate_adaptive(
        &doc,
        &GRID_TEXT.repeat(10).chars().collect::<Vec<_>>(),
        0,
        false,
    );
    assert_eq!(
        page.rows
            .iter()
            .map(|r| r.positions.len())
            .collect::<Vec<_>>(),
        [19, 20, 19, 19, 18]
    );
}

#[test]
fn reliable_but_nonuniform_han_cell_offsets_are_remeasured() {
    let mut doc = fixture(Style::Stable);
    for l in &mut doc.lines {
        for (i, pen) in l.fit.positions.iter_mut().enumerate() {
            if i % 6 == 3 {
                *pen += 2.
            }
        }
    }
    let text = GRID_TEXT.repeat(20).chars().collect::<Vec<_>>();
    let page = reader::paginate_adaptive(&doc, &text, 0, false);
    for row in &page.rows {
        assert!(
            row.positions
                .windows(2)
                .all(|p| (17.0..=18.).contains(&(p[1] - p[0])))
        );
    }
}

#[test]
fn measured_spacing_remains_local_preserves_indentation_and_round_trips() {
    use chameleon::reading::{LayoutMode, Reading as Options, Step};
    let mut doc = fixture(Style::Exact);
    measured_mask(&mut doc);
    let mut book = reader::Reader::new(&GRID_TEXT.repeat(110), false);
    let mut options = Options::default();
    options.set_layout_mode(LayoutMode::Measured);
    let p = options.page(&book, &doc, 0);
    let a = Options::default().page(&book, &doc, 0);
    assert!(
        a.rows
            .iter()
            .zip(&p.rows)
            .any(|(x, y)| x.baseline != y.baseline)
    );
    for (row, l) in p.rows.iter().zip(&doc.lines) {
        let m = chameleon::spacing::estimate(l).unwrap();
        assert!(
            m.from_mask && m.reliable,
            "{m:?} {} slots",
            l.fit.positions.len()
        );
        assert_eq!(row.baseline, l.fit.baseline);
        assert!((row.positions[0] - l.fit.x).abs() <= 0.125);
        for (i, &x) in row.positions.iter().enumerate() {
            assert!(
                (x - l.fit.x - i as f64 * m.pitch).abs() <= 0.13,
                "{x} {i} {m:?}"
            );
        }
    }
    let mut points = vec![];
    for _ in 0..6 {
        let page = options.page(&book, &doc, 0);
        points.push((page.start, page.end));
        assert!(options.turn(true, &mut book, &doc, 0, &page));
        assert_eq!(book.offset, page.end);
    }
    for pair in points.into_iter().rev() {
        let page = options.page(&book, &doc, 0);
        assert!(options.turn(false, &mut book, &doc, 0, &page));
        let restored = options.page(&book, &doc, 0);
        assert_eq!((restored.start, restored.end), pair);
    }
    options.step = Step::Single;
    let single = options.page(&book, &doc, 0);
    assert_eq!(single.rows[0].positions, p.rows[0].positions);
    assert_eq!(single.rows[0].text, p.rows[0].text);
    options.step = Step::Row;
    assert!(options.turn(true, &mut book, &doc, 0, &p));
    assert_eq!(book.offset, single.end);
}
#[test]
fn original_keeps_noisy_pens_measured_uses_the_consistent_step() {
    use chameleon::reading::{LayoutMode, Reading as Options};
    let mut d = fixture(Style::Stable);
    measured_mask(&mut d);
    let book = reader::Reader::new(&GRID_TEXT.repeat(30), false);
    for l in &mut d.lines {
        if let Some(x) = l.fit.positions.get_mut(7) {
            *x += 2.25;
        }
        l.fit.exact = 0.985;
    }
    let mut cfg = Options::default();
    cfg.set_layout_mode(LayoutMode::Original);
    let old = cfg.page(&book, &d, 0);
    cfg.set_layout_mode(LayoutMode::Measured);
    let new = cfg.page(&book, &d, 0);
    assert_eq!(old.rows[0].positions[7], d.lines[0].fit.positions[7]);
    let x = &new.rows[0].positions;
    assert!((x[7] - x[0] - 17.25 * 7.).abs() <= 0.13, "{x:?}");
    assert_eq!(
        reader::render(&d, &new, Mode::Proof),
        reader::render(&d, &old, Mode::Proof)
    );
}

// These probes need a genuine ink mask, not just the filled rectangular
// eraser used for the paragraph alignment tests.
fn measured_mask(doc: &mut Document) {
    for l in &mut doc.lines {
        let r = l.ink;
        l.erase = GrayImage::from_fn(r.w as u32, r.h as u32, |x, y| {
            let c = doc.source[(r.x as u32 + x, r.y as u32 + y)];
            Luma([if c.0 == BG { 0 } else { 255 }])
        });
    }
}

#[test]
fn measured_step_composes_with_tracking_in_a_styled_row() {
    use chameleon::reading::{LayoutMode, Reading as Options};
    let mut doc = fixture(Style::Exact);
    measured_mask(&mut doc);
    let line = &mut doc.lines[0];
    let f = &mut line.fit;
    f.runs.push(StyleRun {
        start: 0,
        end: f.positions.len(),
        face: f.face.clone(),
        dy: 0,
        lut: f.lut,
        subpixel: true,
    });
    f.positions[6] += 2.;
    f.tracking = 0.;
    f.exact = 0.98;
    line.tune.tracking = 0.5;
    let mut cfg = Options::default();
    cfg.set_layout_mode(LayoutMode::Measured);
    let book = reader::Reader::new(&GRID_TEXT.repeat(30), false);
    let page = cfg.page(&book, &doc, 0);
    let row = &page.rows[0];
    assert!(row.positions.len() > 20);
    for (i, &x) in row.positions.iter().enumerate() {
        assert!((x - row.positions[0] - 17.75 * i as f64).abs() <= 0.13);
    }
    doc.lines[0].tune.enabled = false;
    assert!(cfg.page(&book, &doc, 0).rows[0].keep);
}
