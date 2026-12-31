//! Projection invariants independent of OCR and of the user's books.
use chameleon::{
    model::{Document, Face, Fit, Line, Reading as Source, Rect, StyleRun, Tuning},
    pixels::linear_lut,
    raster::glyph,
    reader::{self, Reader},
    reading::{Reading, Step},
};

fn sample(title: &str, family: &str, size: f64, weight: i32, y: i32) -> Line {
    let font = Face::new(family, size, weight, 12);
    let mut pen = 20.;
    let positions = title
        .chars()
        .map(|c| {
            let x = pen;
            pen += glyph(&font, c, 0.).advance;
            (x * 4_f64).round() / 4.
        })
        .collect();
    let color = [32, 46, 63];
    let bg = [255; 3];
    let ink = Rect::new(20, y - 20, (pen - 20.).ceil() as i32, 26);
    Line {
        ink,
        zone: Rect::new(0, y - 28, 750, 40),
        bg,
        fg: color,
        reading: Source {
            text: title.to_string(),
            score: 1.,
            ..Default::default()
        },
        fit: Fit {
            face: font,
            x: 20.,
            baseline: y,
            positions,
            advance: pen - 20.,
            subpixel: true,
            exact: 1.,
            similarity: 1.,
            error: 0.,
            foreground: color,
            background: bg,
            lut: linear_lut(bg, color),
            ..Default::default()
        },
        ..Default::default()
    }
}
fn bilingual() -> Document {
    let mut line = sample(
        "今天下载 Windows 11 并登录 Word 完成设置。",
        "Microsoft YaHei",
        17.,
        400,
        42,
    );
    let mut pen = line.fit.x;
    let mut runs = Vec::<StyleRun>::new();
    for (i, ch) in line.text().to_string().chars().enumerate() {
        let en = ch.is_ascii();
        let face = if en {
            Face::new("Arial", 15., 400, 13)
        } else {
            line.fit.face.clone()
        };
        line.fit.positions[i] = (pen * 4.).round() / 4.;
        pen += glyph(&face, ch, 0.).advance;
        if let Some(prev) = runs.last_mut()
            && prev.face == face
        {
            prev.end = i + 1;
        } else {
            runs.push(StyleRun {
                start: i,
                end: i + 1,
                face,
                dy: if en { -1 } else { 0 },
                lut: line.fit.lut,
                subpixel: true,
            });
        }
    }
    line.fit.runs = runs;
    line.fit.advance = pen - line.fit.x;
    line.ink = line.zone;
    line.erase =
        image::GrayImage::from_pixel(line.ink.w as u32, line.ink.h as u32, image::Luma([255]));
    line.fill =
        image::RgbImage::from_pixel(line.ink.w as u32, line.ink.h as u32, image::Rgb(line.bg));
    let mut doc = Document {
        source: image::RgbImage::from_pixel(750, 64, image::Rgb(line.bg)),
        grid: image::GrayImage::new(750, 64),
        lines: vec![line],
        ..Default::default()
    };
    doc.source = reader::render(&doc, &reader::Page::default(), reader::Mode::Proof);
    doc
}

#[test]
fn one_editable_sentence_keeps_two_measured_typefaces_after_reflow() {
    use chameleon::reading::LayoutMode;
    let mut doc = bilingual();
    let l = &doc.lines[0];
    assert_eq!(reader::detected_spans(l).len(), 5);
    assert_eq!(reader::effective_spans(l).len(), 1);
    let (main, latin, ink) = reader::line_faces(l);
    assert_eq!(
        (main.family.as_str(), main.size, ink),
        ("Microsoft YaHei", 17., l.fg)
    );
    let latin = latin.unwrap();
    assert_eq!((latin.family.as_str(), latin.size), ("Arial", 15.));
    for mode in [LayoutMode::Adaptive, LayoutMode::Measured] {
        let mut options = Reading::default();
        options.set_layout_mode(mode);
        for input in [
            "Hi 2.5 北",
            "今天 A/B 图文 V2 甲",
            "对照 (C++  /  C#) 资料",
            "Word processing",
            "长风破浪会有时",
        ] {
            let book = Reader::new(input, false);
            let page = options.page(&book, &doc, 0);
            let row = &page.rows[0];
            assert_eq!(row.text, input);
            assert_eq!(reader::display_spans(l, Some(row)).len(), 1, "{input}");
            for (i, c) in input.chars().enumerate() {
                let style = row.adaptive_run(i).unwrap();
                assert_eq!(
                    &style.face,
                    if c.is_ascii() { &latin } else { &main },
                    "{c} in {input}"
                );
            }
            assert!(row.positions.windows(2).all(|s| s[1] > s[0]));
        }
    }
    doc.lines[0].tune.separate(2, 7);
    assert_eq!(reader::effective_spans(&doc.lines[0]).len(), 3);
}

#[test]
fn latin_boundary_spaces_keep_the_original_word_grid_when_words_move() {
    if !["Arial", "Microsoft YaHei"]
        .iter()
        .all(|name| chameleon::raster::families().iter().any(|(n, _)| n == name))
    {
        return;
    }
    // Independent Edge observation. The spaces are outside the 18px
    // Latin spans in a 16px Chinese sentence. An Arial space throughout
    // shifts the second word and every subsequent Han character.
    let mut line = sample(
        "先用 Word 编写，再用 Excel 整理表格。",
        "Microsoft YaHei",
        16.,
        400,
        42,
    );
    line.fit.face.mode = 112;
    line.fit.x = 24.;
    line.fit.positions = vec![
        24., 40., 55.75, 60.875, 77.5, 87.5, 93.5, 104.92, 108.25, 124.25, 140.25, 156.25, 172.25,
        190.76, 193., 205., 214., 223., 233., 236.16, 241.875, 257.875, 273.875, 289.875, 305.875,
    ];
    line.fit.advance = 298.;
    for (start, end, latin) in [
        (0, 3, false),
        (3, 8, true),
        (8, 14, false),
        (14, 20, true),
        (20, 25, false),
    ] {
        line.fit.runs.push(StyleRun {
            start,
            end,
            dy: 0,
            subpixel: true,
            lut: line.fit.lut,
            face: if latin {
                Face::new("Arial", 18., 400, 113)
            } else {
                line.fit.face.clone()
            },
        })
    }
    let doc = Document {
        lines: vec![line],
        ..Default::default()
    };
    let book = Reader::new("从 West 到 East 穿过小镇。", false);
    for measured in [false, true] {
        let page = Reading {
            measured_spacing: measured,
            ..Default::default()
        }
        .page(&book, &doc, 0);
        let r = &page.rows[0];
        assert_eq!(r.text, "从 West 到 East 穿过小镇。");
        assert_eq!(reader::display_spans(&doc.lines[0], Some(r)).len(), 1);
        for (i, pen) in [(2, 44.75), (3, 61.5), (7, 90.25), (9, 111.), (14, 151.75)] {
            assert_eq!(r.positions[i], pen, "index {i}");
        }
    }
}

#[test]
fn coherent_row_and_manual_literal_keep_both_script_families() {
    let mut doc = bilingual();
    doc.lines[0].tune.coherent = true;
    let l = &doc.lines[0];
    let (body, latin, _) = reader::line_faces(l);
    assert_eq!(latin.unwrap().size, body.size);
    for literal in [false, true] {
        let text = "Hi，下雨了。";
        doc.lines[0].tune.literal = literal.then(|| text.to_owned());
        let book = Reader::new(text, false);
        let page = Reading::default().page(&book, &doc, 0);
        assert_eq!(page.end, if literal { 0 } else { book.text.len() });
        let row = &page.rows[0];
        let en = row.adaptive_run(0).unwrap();
        let zh = row.adaptive_run(2).unwrap();
        assert_eq!(en.face.family, "Arial");
        assert_eq!(zh.face.family, "Microsoft YaHei");
        assert_eq!(en.face.size, zh.face.size);
        assert_eq!(en.dy, zh.dy);
        assert_eq!(reader::display_spans(&doc.lines[0], Some(row)).len(), 1);
    }
}

#[test]
fn mixed_refill_paints_actual_glyphs_instead_of_copying_the_frame() {
    let mut doc = bilingual();
    for measured in [false, true] {
        let page = reader::refill_original(&doc, measured);
        assert_eq!(
            (page.rows[0].text.as_str(), page.end),
            (doc.lines[0].text(), doc.lines[0].fit.positions.len())
        );
        assert_eq!(page.rows[0].positions, doc.lines[0].fit.positions);
        assert_eq!(
            reader::display_spans(&doc.lines[0], Some(&page.rows[0])).len(),
            1
        );
        let out = reader::render(&doc, &page, reader::Mode::Replace);
        assert!(out == doc.source);
    }
    doc.lines[0].fit.runs[1].face.weight = 700;
    let page = reader::refill_original(&doc, false);
    assert!(reader::render(&doc, &page, reader::Mode::Replace) != doc.source);
}

#[test]
fn brush_has_its_own_latin_face_and_respects_explicit_emphasis() {
    let mut doc = bilingual();
    let t = &mut doc.lines[0].tune;
    t.coherent = true;
    t.family = "SimSun".into();
    t.size = 16.;
    t.weight = 400;
    t.mode = 12;
    t.latin = Some(Face::new("Calibri", 14., 400, 13));
    t.style_range(3, 5, |s| s.weight = Some(700));
    let text = "你好 Notes 正文".chars().collect::<Vec<_>>();
    let page = reader::paginate_adaptive(&doc, &text, 0, false);
    let row = &page.rows[0];
    let en = row.adaptive_run(3).unwrap();
    assert_eq!(
        (
            en.face.family.as_str(),
            en.face.size,
            en.face.mode,
            en.face.weight
        ),
        ("Calibri", 14., 13, 700)
    );
    assert_eq!(row.adaptive_run(6).unwrap().face.weight, 400);
    let zh = row.adaptive_run(0).unwrap();
    assert_eq!((zh.face.family.as_str(), zh.face.size), ("SimSun", 16.));
    assert_eq!(reader::display_spans(&doc.lines[0], Some(row)).len(), 3);
}

fn article() -> Document {
    let mut mixed = sample(
        "请输入 ABC 最新进度，并确认所有附件已上传。",
        "Microsoft YaHei",
        16.,
        400,
        124,
    );
    let run = |start, end, face: Face, dy| StyleRun {
        start,
        end,
        face,
        dy,
        lut: mixed.fit.lut,
        subpixel: true,
    };
    mixed.fit.runs = vec![
        run(0, 4, mixed.fit.face.clone(), 0),
        run(4, 7, Face::new("Arial", 19., 700, 13), -2),
        run(7, mixed.fit.positions.len(), mixed.fit.face.clone(), 0),
    ];
    Document {
        lines: vec![
            sample("Document and project settings", "Arial", 22., 700, 42),
            sample(
                "每周三的例会请大家提前到场。",
                "Microsoft YaHei",
                16.,
                400,
                82,
            ),
            mixed,
            sample(
                "Open the note and check your local settings.",
                "Arial",
                17.,
                400,
                162,
            ),
            sample(
                "本次会议的记录和附件将统一归档。",
                "Microsoft YaHei",
                16.,
                400,
                202,
            ),
            sample("More details in the help center", "Arial", 13., 400, 242),
        ],
        ..Default::default()
    }
}

#[test]
fn same_column_has_consistent_ink_and_independent_headings() {
    let doc = article();
    let incoming="第一回\n他把书翻了几页。\n“这就是《西游记》吗？”\n她点点头——窗外有风。\n他又等了一会儿……\n（未完）".chars().collect::<Vec<_>>();
    let page = reader::paginate_adaptive(&doc, &incoming, 0, true);
    assert_eq!(page.end, incoming.len());
    for (i, (line, row)) in doc.lines.iter().zip(&page.rows).enumerate() {
        let spans = reader::display_spans(line, Some(row));
        let expected = match i {
            0 => (22., 700),
            5 => (13., 400),
            _ => (16., 400),
        };
        for s in spans {
            assert_eq!((s.face.size, s.face.weight), expected);
            assert_eq!(s.face.family, "Microsoft YaHei");
        }
    }
    assert_eq!(page.rows[2].baseline, 122);
    assert_eq!(doc.lines[2].fit.baseline, 124);
    assert_eq!(doc.lines[2].fit.runs[1].face.weight, 700);
}

#[test]
fn explicit_edits_win_and_a_fixed_line_does_not_consume_text() {
    let mut doc = article();
    let tune = &mut doc.lines[2].tune;
    tune.color = Some([20, 140, 102]);
    tune.dy = 1;
    tune.style_range(1, 4, |s| {
        s.family = Some("SimSun".to_string());
        s.size = Some(18.);
        s.weight = Some(700);
        s.color = Some([195, 72, 39]);
        s.underline = Some(true);
    });
    let text = "她推开门，屋子里一片安静。".chars().collect::<Vec<_>>();
    let (row, end) = reader::layout_adaptive(&doc, 2, &text, 0, false);
    assert_eq!(end, text.len());
    assert_eq!(row.baseline, 123);
    let spans = reader::display_spans(&doc.lines[2], Some(&row));
    assert_eq!(spans[0].color, [20, 140, 102]);
    let middle = spans.iter().find(|s| s.start == 1).unwrap();
    assert_eq!(
        (
            middle.end,
            middle.face.size,
            middle.face.weight,
            middle.color,
            middle.underline
        ),
        (4, 18., 700, [195, 72, 39], true)
    );
    assert_eq!(middle.face.family, "SimSun");
    let line = &mut doc.lines[2];
    line.tune = Tuning {
        literal: Some("固定标题".into()),
        ..Default::default()
    };
    let (fixed, used) = reader::layout_adaptive(&doc, 2, &text, 0, false);
    assert_eq!(fixed.text, "固定标题");
    assert!(fixed.adaptive.is_none());
    assert_eq!(used, 0);
}

#[test]
fn preserve_standalone_glyphs_without_consuming_a_scalar() {
    for (source, at) in [
        ("用户 ｜ 状态", 2),
        ("A / B", 1),
        ("项目 · 内容", 2),
        ("正文 → 链接", 2),
    ] {
        let mut line = sample(source, "Microsoft YaHei", 16., 400, 42);
        line.tune.limit = 4;
        let doc = Document {
            lines: vec![line],
            ..Default::default()
        };
        let book = "高山流水日月明".chars().collect::<Vec<_>>();
        let (row, used) = reader::layout_adaptive(&doc, 0, &book, 0, false);
        assert_eq!(used, 4);
        assert_eq!(row.text, "高山流水");
        assert_eq!(row.separators.len(), 1, "{source}");
        assert_eq!(row.separators[0].at, at);
        assert!(row.positions[at] >= row.separators[0].rect.right() as f64);
        let next = reader::paginate_adaptive(&doc, &book, used, false);
        assert_eq!(next.rows[0].text, "日月明");
        assert_eq!(next.end, book.len());
    }
    for source in [
        "2026 / 12 / 28",
        "3.14 米",
        "A/B 对照",
        "爱丽丝·布朗",
        "和 / 或",
        "read and / or write",
        "提醒：明天请准时到达。",
    ] {
        let doc = Document {
            lines: vec![sample(source, "Microsoft YaHei", 16., 400, 42)],
            ..Default::default()
        };
        let page =
            reader::paginate_adaptive(&doc, &"山河无恙".chars().collect::<Vec<_>>(), 0, false);
        assert!(page.rows[0].separators.is_empty(), "{source}");
    }
}

#[test]
fn page_turns_and_row_steps_share_the_same_projected_measurement() {
    let doc = article();
    let novel = "“你来啦？”她站在门口。天已经黑了——《山海经》还在桌上……".repeat(30);
    for step in [Step::Page, Step::Row, Step::Single] {
        let reading = Reading {
            step,
            adaptive_text: true,
            ..Default::default()
        };
        let mut book = Reader::new(&novel, false);
        let mut copied = String::new();
        let mut offsets = Vec::new();
        loop {
            let page = reading.page(&book, &doc, 2);
            assert_eq!(page.start, book.offset);
            for row in page.rows.iter().filter(|r| !r.keep) {
                copied.push_str(&row.text);
                // The entire final page is visible before the reader stops.
                if step != Step::Page && page.end < book.text.len() {
                    break;
                }
            }
            let old = book.offset;
            if !reading.turn(true, &mut book, &doc, 2, &page) {
                break;
            }
            assert!(book.offset > old);
            offsets.push(old);
        }
        assert_eq!(copied.chars().count(), novel.chars().count(), "{step:?}");
        assert!(copied == novel, "incorrect sequence in {step:?}");
        while let Some(prev) = offsets.pop() {
            let page = reading.page(&book, &doc, 2);
            assert!(reading.turn(false, &mut book, &doc, 2, &page));
            assert_eq!(book.offset, prev);
        }
    }
}

#[test]
fn original_and_matching_scripts_stay_on_measured_grid() {
    let doc = article();
    let original = doc
        .lines
        .iter()
        .map(|l| l.text())
        .collect::<Vec<_>>()
        .join("\n")
        .chars()
        .collect::<Vec<_>>();
    let page = reader::paginate_adaptive(&doc, &original, 0, true);
    let old = reader::paginate(&doc, &original, 0, true);
    assert_eq!(page.end, old.end);
    for (r, s) in page.rows.iter().zip(&old.rows) {
        assert!(r.adaptive.is_none());
        assert_eq!(r.text, s.text);
        assert_eq!(r.positions, s.positions)
    }
    let english = "Local storage and current permissions"
        .chars()
        .collect::<Vec<_>>();
    let (row, _) = reader::layout_adaptive(&doc, 3, &english, 0, false);
    assert!(row.adaptive.is_none());
}

fn intervals(line: &mut Line, styles: &[(usize, f64, i32, i32)]) {
    let mut start = 0;
    for &(end, size, weight, mode) in styles {
        assert!(end > start && end <= line.fit.positions.len());
        line.fit.runs.push(StyleRun {
            start,
            end,
            face: Face::new("Microsoft YaHei", size, weight, mode),
            dy: 0,
            lut: line.fit.lut,
            subpixel: true,
        });
        start = end;
    }
    assert_eq!(start, line.fit.positions.len());
}

#[test]
fn isolated_han_sentence_uses_one_ink_and_respects_explicit_boundaries() {
    let mut l = sample(
        "这辆列车在下午到达，大家无需提前等候。",
        "Microsoft YaHei",
        16.,
        400,
        50,
    );
    intervals(
        &mut l,
        &[
            (5, 16., 400, 12),
            (7, 15., 400, 12),
            (12, 16., 400, 13),
            (14, 15., 400, 13),
            (19, 16., 400, 12),
        ],
    );
    let mut pos = l.fit.x;
    for (i, pen) in l.fit.positions.iter_mut().enumerate() {
        *pen = pos;
        pos += if (5..7).contains(&i) || (12..14).contains(&i) {
            15.
        } else {
            16.
        };
    }
    l.fit.advance = pos - l.fit.x;
    let book = "村口的小河静静地淌过整座老城".chars().collect::<Vec<_>>();
    let mut doc = Document {
        lines: vec![l],
        ..Default::default()
    };
    let project = |d: &Document| reader::paginate_adaptive(d, &book, 0, false);
    let page = project(&doc);
    let line = &doc.lines[0];
    assert_eq!(reader::detected_spans(line).len(), 5);
    assert_eq!(reader::effective_spans(line).len(), 1);
    let row = &page.rows[0];
    assert_eq!(reader::display_spans(line, Some(row)).len(), 1);
    assert_eq!(row.adaptive.as_ref().unwrap().runs.len(), 1);
    assert_eq!(row.adaptive_run(0).unwrap().face, line.fit.face);
    assert!(
        row.positions
            .windows(2)
            .all(|p| (p[1] - p[0] - 16.).abs() < 0.1)
    );
    assert_eq!(page.end, book.len());
    let original = line.text().chars().collect::<Vec<_>>();
    let own = reader::paginate_adaptive(&doc, &original, 0, false);
    assert_eq!(own.rows[0].positions, line.fit.positions);
    assert!(own.rows[0].adaptive.is_none());
    doc.lines[0].tune.separate(3, 6);
    doc.lines[0].tune.style_range(8, 11, |s| {
        s.size = Some(18.);
        s.weight = Some(700);
    });
    let page = project(&doc);
    let spans = reader::display_spans(&doc.lines[0], Some(&page.rows[0]));
    assert!(spans.iter().any(|s| s.start == 3 && s.end == 6));
    assert!(
        spans
            .iter()
            .any(|s| s.start == 8 && s.end == 11 && s.face.size == 18. && s.face.weight == 700)
    );
}

#[test]
fn isolated_weak_strokes_do_not_split_editing_or_change_the_majority_face() {
    let mut line = sample(
        "路过田间的小道，迎面吹来北风。",
        "Microsoft YaHei",
        16.,
        400,
        50,
    );
    intervals(
        &mut line,
        &[
            (1, 16., 700, 13),
            (3, 16., 400, 12),
            (4, 15., 400, 13),
            (9, 16., 400, 12),
            (10, 16., 700, 45),
            (15, 16., 400, 12),
        ],
    );
    line.fit.exact = 0.69;
    line.fit.runs[2].face.family = "SimSun".into();
    line.fit.runs[2].lut = linear_lut(line.bg, [56, 42, 84]);
    let spans = reader::effective_spans(&line);
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0].face, line.fit.face);
    assert_eq!(reader::detected_spans(&line).len(), 6);
    // If the same visual differences belong to deliberate emphasis, the
    // higher-confidence interpretation must keep those edit boundaries.
    line.fit.exact = 1.;
    assert_eq!(reader::effective_spans(&line).len(), 6);
}

#[test]
fn two_high_confidence_rows_share_only_the_paragraph_style() {
    let mut lines = vec![
        sample("第一章 北方的河流", "Microsoft YaHei", 21., 700, 37),
        sample(
            "清晨我从书桌旁站起身来走到窗边向远处眺望",
            "Microsoft YaHei",
            16.,
            400,
            71,
        ),
        sample(
            "群山之间的白雾还没有散去薄薄的云霞遮住了山头",
            "Microsoft YaHei",
            15.,
            400,
            101,
        ),
        sample(
            "会议记录和最新安排已经整理完毕",
            "Microsoft YaHei",
            16.,
            400,
            131,
        ),
    ];
    let shift = 425;
    lines[3].ink.x += shift;
    lines[3].fit.x += shift as f64;
    for p in &mut lines[3].fit.positions {
        *p += shift as f64;
    }
    let doc = Document {
        lines,
        ..Default::default()
    };
    let book = vec!['明'; 128];
    let page = reader::paginate_adaptive(&doc, &book, 0, false);
    let first = page.rows[1].adaptive_run(0).unwrap();
    let second = page.rows[2].adaptive_run(0).unwrap();
    assert_eq!(first.face, second.face);
    assert_eq!(first.lut, second.lut);
    for row in &page.rows[1..=2] {
        assert!(
            row.positions
                .windows(2)
                .all(|p| (p[1] - p[0] - first.face.size).abs() < 0.1)
        );
    }
    assert!(page.rows[0].adaptive.is_none());
    assert!(page.rows[3].adaptive.is_none());
}

#[test]
fn two_sentence_paragraph_keeps_link_and_real_emphasis() {
    use chameleon::model::Underline;
    let mut top = sample(
        "今天的项目安排和会议资料已经全部上传。",
        "Microsoft YaHei",
        16.,
        400,
        41,
    );
    let mut next = sample(
        "参加例会前请预先阅读最新报告并提交意见。",
        "Microsoft YaHei",
        16.,
        400,
        71,
    );
    intervals(
        &mut top,
        &[
            (3, 16., 400, 12),
            (4, 16., 400, 12),
            (5, 16., 400, 13),
            (7, 16., 400, 12),
            (19, 16., 400, 12),
        ],
    );
    let blue = [40, 95, 180];
    for r in &mut top.fit.runs[1..4] {
        r.lut = linear_lut(top.bg, blue);
    }
    top.underlines.push(Underline {
        start: 3,
        end: 7,
        rect: Rect::new(68, 43, 64, 1),
        color: blue,
    });
    intervals(
        &mut next,
        &[(10, 16., 400, 12), (14, 16., 700, 12), (20, 16., 400, 12)],
    );
    let doc = Document {
        lines: vec![top, next],
        ..Default::default()
    };
    let page = reader::paginate_adaptive(&doc, &['桥'; 80], 0, false);
    let first = reader::display_spans(&doc.lines[0], Some(&page.rows[0]));
    assert_eq!(first.len(), 3);
    assert_eq!(
        (
            first[1].start,
            first[1].end,
            first[1].color,
            first[1].underline
        ),
        (3, 7, blue, true)
    );
    let second = reader::display_spans(&doc.lines[1], Some(&page.rows[1]));
    assert_eq!(second.len(), 3);
    assert_eq!(
        (second[1].start, second[1].end, second[1].face.weight),
        (10, 14, 700)
    );
}
