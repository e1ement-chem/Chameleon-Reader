//! Reading controller QA with in-memory test doubles for the native window
//! and bookmark store. No desktop APIs or real books are used.
use anyhow::{Result, ensure};
use chameleon::{
    desktop::{Action, Presentation},
    model::{Document, Face, Fit, Line, Reading as TextLine, Rect, Segment, Tuning},
    pixels::linear_lut,
    reader::{self, Mode, Page, Reader},
    reading::{Reading, Step},
};
use image::{GrayImage, Rgb, RgbImage};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    sync::{Arc, Mutex},
    time::Instant,
};

#[path = "../src/live.rs"]
#[allow(dead_code)]
mod live;

#[derive(Clone, Copy)]
struct Anchor(bool);
impl Anchor {
    fn point(&self, rect: Rect, foreground: bool) -> Option<(i32, i32)> {
        assert!(foreground);
        self.0.then_some((rect.x, rect.y))
    }
    fn activate(&self) {}
}

#[derive(Default)]
struct ReaderWindow {
    fail: bool,
    lost: bool,
    clipped: bool,
    recoverable: bool,
    pending: RefCell<Option<std::result::Result<(Rect, Anchor), String>>>,
    states: RefCell<Vec<Presentation>>,
}
impl ReaderWindow {
    fn error(&self) -> Option<String> {
        None
    }
    fn suspend(&self) -> Result<()> {
        Ok(())
    }
    fn recover_previous(&self) -> bool {
        self.recoverable
    }
    fn reattach(&self) -> Result<()> {
        Ok(())
    }
    fn take_reattach(&self) -> Option<std::result::Result<(Rect, Anchor), String>> {
        self.pending.borrow_mut().take()
    }
    fn partially_visible(&self) -> bool {
        self.clipped
    }
    fn refresh_blocked(&self) -> bool {
        self.lost || self.clipped
    }
    fn attachment(&self) -> Option<(Rect, Anchor)> {
        None
    }
    fn position_lost(&self) -> bool {
        self.lost
    }
    fn set_boss(&self, _hidden: bool) -> Result<()> {
        Ok(())
    }
    fn present(
        &self,
        bitmap: RgbImage,
        region: Rect,
        _anchor: Option<Anchor>,
        _mask: Option<Arc<RgbImage>>,
        state: Option<Presentation>,
    ) -> Result<()> {
        ensure!(!self.fail, "synthetic presentation failure");
        assert_eq!(Rect::image(&bitmap).shifted(region.x, region.y), region);
        self.states.borrow_mut().push(state.unwrap());
        Ok(())
    }
}
mod workspace {
    use std::cell::RefCell;
    thread_local! {pub static SAVED:RefCell<Vec<usize>>=const{RefCell::new(Vec::new())};}
    pub fn write_progress(_key: &str, offset: usize) {
        SAVED.with_borrow_mut(|s| s.push(offset))
    }
}

fn fixture(limits: &[usize], width: i32, latin: bool) -> Document {
    let h = limits.len() as u32 * 24;
    let mut doc = Document {
        source: RgbImage::from_pixel((width + 8) as u32, h, Rgb([255; 3])),
        grid: GrayImage::new((width + 8) as u32, h),
        ..Default::default()
    };
    for (i, &count) in limits.iter().enumerate() {
        let y = i as i32 * 24;
        let face = Face::new(
            if latin { "Arial" } else { "Microsoft YaHei" },
            16.,
            400,
            12,
        );
        let n = (width / 16).max(1) as usize;
        doc.lines.push(Line {
            zone: Rect::new(0, y, width + 8, 24),
            ink: Rect::new(4, y + 3, width, 18),
            bg: [255; 3],
            fg: [32; 3],
            reading: TextLine {
                text: if latin { "a" } else { "字" }.repeat(n),
                score: 1.,
                ..Default::default()
            },
            tune: Tuning {
                enabled: true,
                limit: count,
                width,
                ..Default::default()
            },
            fit: Fit {
                face,
                x: 4.,
                baseline: y + 18,
                advance: width as f64,
                positions: (0..n).map(|i| 4. + 16. * i as f64).collect(),
                foreground: [32; 3],
                background: [255; 3],
                lut: linear_lut([255; 3], [32; 3]),
                subpixel: true,
                exact: 1.,
                similarity: 1.,
                error: 0.,
                ..Default::default()
            },
            ..Default::default()
        })
    }
    doc
}

fn session(doc: Document, step: Step, text: &str, paragraphs: bool) -> live::Live {
    workspace::SAVED.with_borrow_mut(Vec::clear);
    let options = Reading {
        step,
        wheel: true,
        ..Default::default()
    };
    let reader = Reader::new(text, paragraphs);
    let page = options.page(&reader, &doc, 0);
    live::Live {
        type_controls: None,
        plain_active: false,
        hotkey_labels: None,
        regions: vec![],
        tray: Default::default(),
        hold_reason: None,
        region: Rect::image(&doc.source),
        doc,
        page,
        reader,
        options,
        mode: Mode::Replace,
        view: ReaderWindow::default(),
        anchor: None,
        mask: None,
        paused: false,
        boss: false,
        hover_only: false,
        waiting_for_place: false,
        reattach_started: None,
        pending_rebuild: None,
        remeasured: None,
        deep: false,
        chapter_starts: vec![],
        progress_key: Some("synthetic".into()),
        inbox: live::Mailbox::default(),
        index: 0,
        editing: None,
    }
}

fn consumed(doc: &Document, p: &Page) -> String {
    doc.lines
        .iter()
        .zip(&p.rows)
        .filter(|(l, r)| !r.keep && l.tune.literal.is_none())
        .map(|(_, r)| r.text.as_str())
        .collect()
}

#[test]
fn page_row_and_single_preserve_unicode_and_reverse_exactly() {
    let mut doc = fixture(&[1, 2, 5, 12, 7], 160, false);
    doc.lines[0].tune.enabled = false;
    doc.lines[1].tune.literal = Some("固定".to_string());
    doc.lines[2].tune.segments = vec![Segment {
        start: 2,
        end: 5,
        percent: 150,
        transparent: false,
    }];
    doc.lines[3].tune.segments = vec![Segment {
        start: 0,
        end: 10,
        percent: 75,
        transparent: false,
    }];
    let text = "春山落日 A12.3%，明月照林间。\r\nOpen 53 cases.\n\n天边🌙升起。".repeat(13);
    for step in [Step::Page, Step::Row, Step::Single] {
        for paragraph in [true, false] {
            let options = Reading {
                step,
                ..Default::default()
            };
            let mut book = Reader::new(&text, paragraph);
            let mut pages = Vec::new();
            let mut visible = String::new();
            let mut covered = 0;
            loop {
                let p = options.page(&book, &doc, 3);
                assert_eq!(p.start, book.offset);
                assert!(p.end > p.start && p.end <= book.text.len());
                assert!(p.rows[0].keep);
                assert_eq!(
                    consumed(&doc, &p),
                    book.text[p.start..p.end]
                        .iter()
                        .filter(|&&c| c != '\n')
                        .collect::<String>()
                );
                assert!(p.start <= covered);
                if p.end > covered {
                    visible.extend(book.text[covered..p.end].iter().filter(|&&c| c != '\n'));
                    covered = p.end;
                }
                pages.push((p.start, p.end));
                if !options.turn(true, &mut book, &doc, 3, &p) {
                    break;
                }
                assert!(book.offset > p.start);
                if step == Step::Row {
                    let next = p
                        .rows
                        .iter()
                        .zip(&doc.lines)
                        .find(|(r, l)| !r.keep && l.tune.literal.is_none())
                        .unwrap()
                        .0;
                    assert_eq!(
                        book.text[p.start..book.offset]
                            .iter()
                            .filter(|&&c| c != '\n')
                            .collect::<String>(),
                        next.text
                    );
                } else {
                    assert_eq!(book.offset, p.end)
                }
            }
            assert_eq!(visible, reader::normalize(&text).replace('\n', ""));
            for bounds in pages.into_iter().rev() {
                let p = options.page(&book, &doc, 3);
                assert_eq!((p.start, p.end), bounds);
                assert_eq!(options.turn(false, &mut book, &doc, 3, &p), bounds.0 != 0);
            }
        }
    }
}

#[test]
fn wheel_pause_resume_and_reopen_retain_the_visible_position() {
    let mut live = session(
        fixture(&[4, 6, 3], 160, false),
        Step::Row,
        "一二三四五六七八九十甲乙丙丁戊己庚辛壬癸",
        true,
    );
    live.action(Action::WheelDown).unwrap();
    assert_eq!(live.reader.offset, 4);
    live.action(Action::Toggle).unwrap();
    assert!(live.paused);
    for event in [
        Action::WheelUp,
        Action::WheelDown,
        Action::Next,
        Action::Previous,
    ] {
        live.action(event).unwrap();
        assert_eq!(live.reader.offset, 4);
    }
    live.action(Action::Toggle).unwrap();
    assert!(!live.paused);
    live.action(Action::WheelDown).unwrap();
    assert_eq!(live.reader.offset, 10);
    live.action(Action::WheelUp).unwrap();
    assert_eq!(live.reader.offset, 4);
    assert!(!live.action(Action::Edit).unwrap());
    let progress = workspace::SAVED.with_borrow(Clone::clone);
    assert_eq!(progress, [4, 10, 4]);
    let mut reopened = Reader::new(&live.reader.text.iter().collect::<String>(), true);
    reopened.seek(*progress.last().unwrap());
    let page = live.options.page(&reopened, &live.doc, 0);
    assert_eq!(consumed(&live.doc, &page), consumed(&live.doc, &live.page));
}

#[test]
fn boss_and_lost_positions_preserve_edits_and_progress() {
    use chameleon::desktop::DirectAction as Edit;
    let mut live = session(
        fixture(&[6, 6], 128, false),
        Step::Row,
        "青石桥下有船穿过。小城的夜色很安静。",
        false,
    );
    live.view.lost = true;
    for a in [Action::Next, Action::WheelDown] {
        live.action(a).unwrap();
    }
    assert_eq!(live.reader.offset, 0);
    live.view.lost = false;
    live.view.clipped = true;
    live.action(Action::Direct).unwrap();
    assert!(live.editing.is_none());
    live.view.clipped = false;
    live.action(Action::Direct).unwrap();
    let before = live.doc.lines[0].tune.clone();
    for a in [
        Edit::Bold {
            line: 0,
            start: 2,
            end: 4,
        },
        Edit::Underline {
            line: 0,
            start: 2,
            end: 4,
        },
        Edit::Split {
            line: 0,
            start: 2,
            end: 4,
        },
    ] {
        live.inbox.post(a);
        live.action(Action::DirectInput).unwrap();
    }
    let after = live.doc.lines[0].tune.clone();
    assert_eq!(after.cuts, [2, 4]);
    assert_eq!(after.styles[0].underline, Some(true));
    live.action(Action::Boss).unwrap();
    live.inbox.post(Edit::Reset(0));
    live.action(Action::DirectInput).unwrap();
    assert_eq!(live.doc.lines[0].tune, after);
    live.action(Action::Boss).unwrap();
    live.inbox.post(Edit::Restore {
        line: 0,
        start: 2,
        end: 4,
    });
    live.action(Action::DirectInput).unwrap();
    assert_eq!(live.doc.lines[0].tune, before);
    live.inbox.post(Edit::Undo);
    live.action(Action::DirectInput).unwrap();
    assert_eq!(live.doc.lines[0].tune, after);
    live.inbox.post(Edit::Cancel);
    live.action(Action::DirectInput).unwrap();
    assert_eq!(live.doc.lines[0].tune, before);
}
#[test]
fn invalid_target_blocks_hotkeys_and_wheel_until_focus_returns() {
    let mut live = session(
        fixture(&[2, 4], 90, false),
        Step::Row,
        "山路通往小镇的每一个角落。",
        false,
    );
    live.anchor = Some(Anchor(true));
    live.action(Action::WheelDown).unwrap();
    assert_eq!(live.reader.offset, 2);
    let history = live.reader.history.clone();
    let frames = live.view.states.borrow().len();
    live.anchor = Some(Anchor(false));
    for action in [
        Action::Next,
        Action::Previous,
        Action::WheelUp,
        Action::WheelDown,
    ] {
        assert!(live.action(action).unwrap());
        assert_eq!(live.reader.offset, 2);
        assert_eq!(live.page.start, 2);
        assert_eq!(live.reader.history, history);
    }
    assert_eq!(live.view.states.borrow().len(), frames);
    assert_eq!(workspace::SAVED.with_borrow(Clone::clone), [2]);
    live.anchor = Some(Anchor(true));
    live.action(Action::Next).unwrap();
    assert_eq!(live.page.start, 6);
    assert_eq!(workspace::SAVED.with_borrow(Clone::clone), [2, 6]);
}

#[test]
fn trailing_line_breaks_and_spaces_cannot_create_a_blank_bookmark() {
    for step in [Step::Page, Step::Row, Step::Single] {
        for suffix in ["\n", "\n\n", "\n  \n", "\r\n\t\r\n", "\u{3000}\n"] {
            let body = format!("甲乙\n\n丙丁{suffix}");
            for paragraphs in [true, false] {
                let mut live = session(fixture(&[2], 64, false), step, &body, paragraphs);
                assert_eq!(consumed(&live.doc, &live.page), "甲乙");
                assert!(!live.state().at_end);
                live.action(Action::WheelDown).unwrap();
                assert_eq!(consumed(&live.doc, &live.page), "丙丁");
                assert_eq!(live.page.end, live.reader.text.len());
                assert!(live.state().at_end);
                let last = live.reader.offset;
                for command in [Action::Next, Action::WheelDown] {
                    live.action(command).unwrap();
                    assert_eq!(live.reader.offset, last);
                }
                assert_eq!(workspace::SAVED.with_borrow(Clone::clone), [last]);
                let mut old = Reader::new(&body, paragraphs);
                old.seek(old.text.len() - 1);
                let restored = live.options.page(&old, &live.doc, 0);
                assert_eq!(consumed(&live.doc, &restored), "丁");
            }
        }
    }
}

#[test]
fn indentation_that_fills_the_slot_cannot_hide_the_first_readable_page() {
    for step in [Step::Page, Step::Row, Step::Single] {
        for prefix in ["  ", "\u{3000}\u{3000}", "   \n\n\t ", "\n\n\n"] {
            let mut live = session(
                fixture(&[2], 64, false),
                step,
                &format!("{prefix}甲乙{prefix}丙丁"),
                true,
            );
            assert_eq!(consumed(&live.doc, &live.page), "甲乙");
            live.action(Action::WheelDown).unwrap();
            assert_eq!(consumed(&live.doc, &live.page), "丙丁");
            live.action(Action::WheelUp).unwrap();
            assert_eq!(consumed(&live.doc, &live.page), "甲乙");
        }
    }
    let doc = fixture(&[4], 80, false);
    let book = Reader::new("  甲乙", true);
    assert_eq!(consumed(&doc, &book.current(&doc)), "  甲乙");
}

#[test]
fn unreadable_next_glyph_preserves_the_page_until_the_zone_can_fit_it() {
    for step in [Step::Page, Step::Row, Step::Single] {
        let mut live = session(fixture(&[2], 8, true), step, "ii甲", false);
        assert_eq!(consumed(&live.doc, &live.page), "ii");
        assert!(live.state().at_end);
        for action in [Action::Next, Action::WheelDown] {
            live.action(action).unwrap();
            assert_eq!(live.reader.offset, 0);
            assert_eq!(consumed(&live.doc, &live.page), "ii");
        }
        assert!(workspace::SAVED.with_borrow(Vec::is_empty));
        live.doc = fixture(&[2], 32, true);
        live.region = Rect::image(&live.doc.source);
        live.page = live.options.page(&live.reader, &live.doc, 0);
        assert!(!live.state().at_end);
        live.action(Action::WheelDown).unwrap();
        assert_eq!(live.reader.offset, 2);
        assert_eq!(consumed(&live.doc, &live.page), "甲");
    }
}

#[test]
fn a_failed_presentation_does_not_commit_either_direction() {
    let mut live = session(
        fixture(&[3, 3], 80, false),
        Step::Page,
        "甲乙丙丁戊己庚辛壬癸",
        false,
    );
    live.action(Action::Compare).unwrap();
    let old = consumed(&live.doc, &live.page);
    live.view.fail = true;
    assert!(live.action(Action::Next).is_err());
    assert_eq!(live.reader.offset, 0);
    assert!(live.reader.history.is_empty());
    assert_eq!(live.mode, Mode::Source);
    assert_eq!(consumed(&live.doc, &live.page), old);
    assert!(workspace::SAVED.with_borrow(Vec::is_empty));
    live.view.fail = false;
    live.action(Action::WheelDown).unwrap();
    assert_eq!(live.reader.offset, 6);
    assert_eq!(workspace::SAVED.with_borrow(Clone::clone), [6]);
    live.view.fail = true;
    assert!(live.action(Action::Previous).is_err());
    assert_eq!(live.reader.offset, 6);
    assert_eq!(live.reader.history, [0]);
    assert_eq!(live.page.start, 6);
    assert_eq!(workspace::SAVED.with_borrow(Clone::clone), [6]);
}

#[test]
fn cancelling_direct_edits_restores_pause_comparison_and_navigation_history() {
    use chameleon::desktop::DirectAction as Edit;
    for (compare, paused) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut live = session(
            fixture(&[3, 4], 112, false),
            Step::Row,
            "一二三四五六七八九十甲乙丙丁戊己",
            true,
        );
        live.action(Action::Next).unwrap();
        live.action(Action::Next).unwrap();
        if compare {
            live.action(Action::Compare).unwrap();
        }
        if paused {
            live.action(Action::Toggle).unwrap();
        }
        let start = live.reader.offset;
        let cursor = live.index;
        let mode = live.mode;
        let history = live.reader.history.clone();
        let original = consumed(&live.doc, &live.page);
        let width = live.doc.lines[1].tune.width;
        live.action(Action::Direct).unwrap();
        assert_eq!(live.mode, Mode::Replace);
        assert!(!live.paused);
        assert!(live.inbox.post(Edit::Width {
            line: 1,
            left: 4,
            width: 36
        }));
        live.action(Action::DirectInput).unwrap();
        assert_eq!(live.index, 1);
        assert_eq!(live.doc.lines[1].tune.width, 36);
        assert!(live.reader.history.is_empty());
        assert!(live.inbox.post(Edit::Cancel));
        live.action(Action::DirectInput).unwrap();
        assert!(live.editing.is_none());
        assert_eq!(live.mode, mode);
        assert_eq!(live.paused, paused);
        assert_eq!(live.index, cursor);
        assert_eq!(live.doc.lines[1].tune.width, width);
        assert_eq!(live.reader.offset, start);
        assert_eq!(live.reader.history, history);
        assert_eq!(consumed(&live.doc, &live.page), original);
        let shown = live.view.states.borrow().last().unwrap().clone();
        assert_eq!(shown.compare, compare);
        assert_eq!(shown.paused, paused);
        assert!(shown.direct.is_none());
        if paused {
            live.action(Action::Toggle).unwrap();
        }
        live.action(Action::Previous).unwrap();
        assert_eq!(live.reader.offset, *history.last().unwrap());
    }
}

#[test]
fn finishing_direct_edits_keeps_the_revision_and_returns_to_reading() {
    use chameleon::desktop::DirectAction as Edit;
    let mut live = session(
        fixture(&[4, 6], 112, false),
        Step::Row,
        "江边灯火亮起，微风吹过树林。",
        false,
    );
    live.action(Action::Next).unwrap();
    live.action(Action::Compare).unwrap();
    live.action(Action::Toggle).unwrap();
    live.action(Action::Direct).unwrap();
    live.inbox.post(Edit::Width {
        line: 1,
        left: 4,
        width: 40,
    });
    live.inbox.post(Edit::Done);
    live.action(Action::DirectInput).unwrap();
    assert!(live.editing.is_none());
    assert!(!live.paused);
    assert_eq!(live.mode, Mode::Replace);
    assert_eq!(live.doc.lines[1].tune.width, 40);
    assert_eq!(live.reader.offset, 4);
    assert!(live.reader.history.is_empty());
}

fn audit(what: &str, doc: Document, step: Step, s: &str, paragraphs: bool) -> Value {
    let mut live = session(doc, step, s, paragraphs);
    let mut frames = Vec::new();
    for _ in 0..10 {
        let old = live.reader.offset;
        frames.push(json!({"start":old,"end":live.page.end,"visible":consumed(&live.doc,&live.page).trim().chars().count(),"at_end":live.state().at_end}));
        live.action(Action::WheelDown).unwrap();
        if live.reader.offset == old {
            break;
        }
    }
    let mut reopened = Reader::new(s, paragraphs);
    reopened.seek(live.reader.offset);
    let p = live.options.page(&reopened, &live.doc, 0);
    json!({"scenario":what,"step":format!("{step:?}"),"length":live.reader.text.len(),"frames":frames,
        "saved":workspace::SAVED.with_borrow(Clone::clone),"reopened_visible":consumed(&live.doc,&p).trim().chars().count()})
}

#[test]
#[ignore = "Exploratory audit for the reader controller"]
fn boundaries() {
    let mut rows = vec![];
    for step in [Step::Page, Step::Row, Step::Single] {
        for (case, s) in [
            ("one_lf", "甲乙\n"),
            ("two_lf", "甲乙\n\n"),
            ("spaces", "甲乙\n  \n"),
            ("extra_chapter", "甲乙\n\n丙丁\n\n"),
        ] {
            rows.push(audit(case, fixture(&[2], 64, false), step, s, true));
        }
    }
    rows.push(audit(
        "narrow",
        fixture(&[2], 8, true),
        Step::Page,
        "ii甲",
        false,
    ));
    let mut failure = session(
        fixture(&[3, 3], 80, false),
        Step::Page,
        "甲乙丙丁戊己庚辛壬癸",
        false,
    );
    failure.view.fail = true;
    let result = failure.action(Action::Next);
    rows.push(json!({"scenario":"presentation_failed","error":result.is_err(),"offset":failure.reader.offset,
        "saved":workspace::SAVED.with_borrow(Clone::clone)}));
    println!("FLOW_EDGES {}", json!(rows));
}

fn generate(size: usize, latin: bool) -> String {
    let unit = if latin {
        "The river turns south again. A red boat carrying fresh milk glides under a bridge. "
    } else {
        "雨过天晴，环城步道的树叶上还有水珠。前方 320 米是小桥，远处的灯塔刚刚亮了起来。"
    };
    let mut text = unit.repeat(size / unit.len());
    text.push_str(&"x".repeat(size - text.len()));
    text
}

#[test]
#[ignore = "Measures decoding and pagination, excluding painting and disk access"]
fn long_books() {
    let mut data = Vec::new();
    for latin in [false, true] {
        let mut doc = fixture(&[0; 14], 640, latin);
        doc.lines[0].tune.enabled = false;
        doc.lines[1].tune.literal = Some("固定".into());
        for (i, line) in doc.lines.iter_mut().enumerate().skip(2) {
            line.tune.width -= 23 * (i % 3) as i32;
            line.tune.segments.push(Segment {
                start: 4,
                end: 25,
                percent: if i % 2 == 0 { 75 } else { 130 },
                transparent: false,
            });
        }
        for mib in [2, 10] {
            let text = generate(mib * 1024 * 1024, latin);
            let t = Instant::now();
            let decoded = reader::decode(text.as_bytes()).unwrap();
            let decode = t.elapsed().as_micros();
            let t = Instant::now();
            let mut book = Reader::new(&decoded, false);
            let init = t.elapsed().as_micros();
            drop(decoded);
            for step in [Step::Page, Step::Row, Step::Single] {
                let opts = Reading {
                    step,
                    ..Default::default()
                };
                book.seek(book.text.len() * 7 / 8);
                let mut page = opts.page(&book, &doc, 4);
                let mut durations = Vec::new();
                for _ in 0..24 {
                    let t = Instant::now();
                    assert!(opts.turn(true, &mut book, &doc, 4, &page));
                    page = opts.page(&book, &doc, 4);
                    durations.push(t.elapsed().as_micros());
                    assert_eq!(page.start, book.offset);
                    assert_eq!(
                        consumed(&doc, &page),
                        book.text[page.start..page.end].iter().collect::<String>()
                    );
                }
                durations.sort_unstable();
                let mut resumed = Vec::new();
                let mut misses = 0;
                for _ in 0..5 {
                    let next = book.offset;
                    book.seek(next);
                    let t = Instant::now();
                    assert!(opts.turn(false, &mut book, &doc, 4, &page));
                    let previous = opts.page(&book, &doc, 4);
                    resumed.push(t.elapsed().as_micros());
                    assert!(opts.turn(true, &mut book, &doc, 4, &previous));
                    misses += usize::from(book.offset != next);
                    page = opts.page(&book, &doc, 4);
                }
                resumed.sort_unstable();
                data.push(json!({"step":format!("{step:?}"),"latin":latin,"mib":mib,"scalars":book.text.len(),
                    "decode_us":decode,"reader_us":init,"next_median_us":durations[12],"prev_after_reopen_median_us":resumed[2],"restore_misses":misses}));
            }
        }
    }
    println!("FLOW_LONG {}", json!(data));
}

#[test]
fn failed_manual_update_resumes_a_verified_prior_session_only() {
    let mut live = session(
        fixture(&[4, 4], 115, false),
        Step::Page,
        "春日的清晨我在路边读书，几只飞鸟经过。",
        false,
    );
    live.options.watch_region = true;
    live.view.recoverable = true;
    live.action(Action::Reattach).unwrap();
    *live.view.pending.borrow_mut() = Some(Err("原区域再次变动".into()));
    live.action(Action::ReattachDone).unwrap();
    assert!(!live.waiting_for_place && live.hold_reason.is_none());
    assert!(live.reattach_started.is_none());
    assert_eq!(live.reader.offset, 0);
    live.action(Action::Next).unwrap();
    assert_eq!(live.reader.offset, 8);
    live.waiting_for_place = true;
    live.resume_previous_or_suspend("尚无原位");
    assert!(live.waiting_for_place);
    assert_eq!(live.reader.offset, 8);
}
#[test]
fn attach_commit_stays_valid_across_turns_and_ambiguous_failure() {
    let mut live = session(
        fixture(&[4, 4], 115, false),
        Step::Page,
        "春日的清晨我在路边读书，几只飞鸟经过。",
        false,
    );
    let original = live.region;
    let moved = original.shifted(-903, 210);
    live.waiting_for_place = true;
    live.paused = true;
    live.action(Action::Reattach).unwrap();
    live.action(Action::Next).unwrap();
    assert_eq!(live.reader.offset, 0);
    *live.view.pending.borrow_mut() = Some(Ok((moved, Anchor(true))));
    live.action(Action::ReattachDone).unwrap();
    assert_eq!(live.region, moved);
    assert!(!live.waiting_for_place && !live.paused);
    live.action(Action::Next).unwrap();
    assert_eq!(live.reader.offset, 8);
    live.action(Action::Reattach).unwrap();
    *live.view.pending.borrow_mut() = Some(Err("两个相同的位置".into()));
    assert!(live.action(Action::ReattachDone).unwrap());
    assert!(
        live.hold_reason
            .as_ref()
            .unwrap()
            .contains("两个相同的位置")
    );
    assert!(live.waiting_for_place);
    assert_eq!(live.tray.status(), chameleon::desktop::Status::Waiting);
    assert!(live.reattach_started.is_none());
    assert_eq!(live.region, moved);
    assert_eq!(live.reader.offset, 8);
    live.action(Action::Previous).unwrap();
    assert_eq!(live.reader.offset, 8);
    live.action(Action::Scene).unwrap();
    *live.view.pending.borrow_mut() = Some(Ok((moved, Anchor(true))));
    live.action(Action::ReattachDone).unwrap();
    live.action(Action::Previous).unwrap();
    assert_eq!(live.reader.offset, 0);
}
#[test]
fn toolbar_changes_chapter_and_hover_without_page_drift() {
    let mut live = session(
        fixture(&[2, 4], 96, false),
        Step::Row,
        "夜里路过海边的车站，等一班驶向内陆的火车。",
        false,
    );
    live.chapter_starts = vec![0, 6, 13];
    live.action(Action::NextChapter).unwrap();
    assert_eq!(live.reader.offset, 6);
    assert_eq!(live.state().chapter_info, Some((2, 3)));
    live.action(Action::Hover).unwrap();
    assert_eq!(live.state().hover_only, Some(true));
    assert_eq!(live.reader.offset, 6);
    live.view.fail = true;
    assert!(live.action(Action::NextChapter).is_err());
    live.view.fail = false;
    assert_eq!(live.reader.offset, 6);
    live.action(Action::PrevChapter).unwrap();
    assert_eq!(live.reader.offset, 0);
    live.action(Action::PrevChapter).unwrap();
    assert_eq!(live.reader.offset, 0);
    live.action(Action::Hover).unwrap();
    assert_eq!(live.state().hover_only, Some(false));
    assert_eq!(live.reader.offset, 0);
}

#[test]
fn old_timing_preferences_do_not_survive_in_a_manual_session() {
    let old = serde_json::json!({"auto":true,"interval":1,"tick_ms":80,"characters_per_minute":1800,"wheel":true,"opacity":75});
    let migrated: Reading = serde_json::from_value(old).unwrap();
    let current = serde_json::to_value(migrated).unwrap();
    for name in ["auto", "interval", "tick_ms", "characters_per_minute"] {
        assert!(current.get(name).is_none(), "{name}");
    }
    assert!(migrated.wheel);
    assert_eq!(migrated.opacity, 75);
    let mut live = session(
        fixture(&[3, 4], 100, false),
        Step::Page,
        "长夜尽头，一缕霞光照在江面上。",
        false,
    );
    live.options = migrated;
    for _ in 0..3 {
        live.action(Action::Start).unwrap();
        assert_eq!(live.page.start, 0);
    }
    assert!(workspace::SAVED.with_borrow(Vec::is_empty));
    live.action(Action::Next).unwrap();
    assert_eq!(live.reader.offset, 7);
    assert_eq!(workspace::SAVED.with_borrow(Clone::clone), [7]);
}

#[test]
fn manual_wheel_and_buttons_use_one_page_including_the_partial_last_page() {
    let mut live = session(
        fixture(&[4, 5, 6], 140, false),
        Step::Page,
        "一二三四五六七八九十甲乙丙丁戊己庚辛壬癸一二三四五六七八九十甲乙丙丁戊己庚辛壬癸一二三四五六七八九十",
        false,
    );
    assert_eq!(live.page.end, 15);
    for (event, expected) in [
        (Action::Next, 15),
        (Action::WheelDown, 30),
        (Action::Next, 45),
    ] {
        live.action(event).unwrap();
        assert_eq!(live.reader.offset, expected);
        assert_eq!(live.page.start, expected);
    }
    live.action(Action::WheelUp).unwrap();
    assert_eq!(live.reader.offset, 30);
    live.action(Action::WheelDown).unwrap();
    assert_eq!(live.reader.offset, 45);
    live.action(Action::Wheel).unwrap();
    assert!(!live.options.wheel && !live.state().reading.wheel);
    live.action(Action::WheelDown).unwrap();
    assert_eq!(live.reader.offset, 45);
    live.action(Action::Wheel).unwrap();
    assert!(live.state().reading.wheel);
    live.action(Action::Next).unwrap();
    assert_eq!(live.reader.offset, 45);
    live.action(Action::Previous).unwrap();
    assert_eq!(live.reader.offset, 30);
    live.doc.lines[0].tune.literal = Some("固定".into());
    live.reader.seek(0);
    live.page = live.options.page(&live.reader, &live.doc, 0);
    live.action(Action::Next).unwrap();
    assert_eq!(live.reader.offset, 11);
    live.doc.lines[1].tune.enabled = false;
    live.page = live.options.page(&live.reader, &live.doc, 0);
    live.action(Action::Next).unwrap();
    assert_eq!(live.reader.offset, 17);
}

#[test]
fn wheel_direction_change_after_whole_page_restores_the_previous_page() {
    let mut live = session(
        fixture(&[4, 5, 6], 128, false),
        Step::Page,
        "风吹过屋顶的瓦片，穿过青石巷，给隔壁小院送来淡淡的香味。村子从晨雾里醒来。",
        false,
    );
    live.action(Action::Next).unwrap();
    assert_eq!(live.reader.offset, 15);
    live.action(Action::WheelUp).unwrap();
    assert_eq!(live.reader.offset, 0);
    live.action(Action::WheelDown).unwrap();
    assert_eq!(live.reader.offset, 15);
    live.action(Action::WheelUp).unwrap();
    assert_eq!(live.reader.offset, 0);
}

#[test]
fn boss_invalidates_a_pending_remeasurement_without_turning_the_page() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let mut live = session(
        fixture(&[4, 4], 115, false),
        Step::Page,
        "夜里的月色洒在石板路上，行人匆匆走过。",
        false,
    );
    let token = Arc::new(AtomicBool::new(false));
    live.pending_rebuild = Some(token.clone());
    for a in [Action::Next, Action::WheelDown] {
        live.action(a).unwrap();
    }
    assert_eq!(live.reader.offset, 0);
    live.action(Action::Boss).unwrap();
    assert!(token.load(Ordering::Acquire) && live.boss && live.waiting_for_place);
    assert!(live.pending_rebuild.is_none());
    live.action(Action::ReattachDone).unwrap();
    assert_eq!(live.reader.offset, 0);
}

#[test]
fn search_failure_aborts_an_ocr_job_and_does_not_consume_a_page() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let mut live = session(
        fixture(&[4, 4], 115, false),
        Step::Page,
        "春光明媚的清晨我在街上散步，风从河上吹过来。",
        false,
    );
    live.hover_only = true;
    live.action(Action::Reattach).unwrap();
    assert!(live.reattach_started.is_some());
    live.action(Action::Next).unwrap();
    live.action(Action::Reattach).unwrap();
    let token = Arc::new(AtomicBool::new(false));
    live.pending_rebuild = Some(token.clone());
    *live.view.pending.borrow_mut() = Some(Err("等待排版超时".to_owned()));
    assert!(live.action(Action::ReattachDone).unwrap());
    assert!(live.waiting_for_place);
    assert!(
        live.hold_reason
            .as_ref()
            .is_some_and(|s| s.contains("超时"))
    );
    assert!(token.load(Ordering::Acquire));
    assert!(live.pending_rebuild.is_none() && live.reattach_started.is_none());
    assert_eq!(live.reader.offset, 0);
    live.action(Action::Reattach).unwrap();
    *live.view.pending.borrow_mut() = Some(Ok((live.region.shifted(22, 14), Anchor(true))));
    live.action(Action::ReattachDone).unwrap();
    assert!(live.hover_only && live.reattach_started.is_none());
    live.action(Action::Next).unwrap();
    assert_eq!(live.reader.offset, 8);
}

#[test]
fn growing_a_page_never_drops_or_repeats_text_while_turning_or_hiding() {
    use chameleon::reading::LayoutMode;
    let full = fixture(&[4, 6, 5, 3, 4], 155, false);
    let text = "一二三四五六七八九十甲乙丙丁戊己庚辛壬癸春天的山谷里开满了粉色的花朵。".repeat(9);
    for mode in [
        LayoutMode::Adaptive,
        LayoutMode::Measured,
        LayoutMode::Original,
    ] {
        let mut prefix = full.clone();
        prefix.lines.truncate(1);
        let mut live = session(prefix, Step::Page, &text, false);
        live.options.set_layout_mode(mode);
        let preview = live.state();
        assert_eq!(preview.reading.step, Step::Page);
        live.action(Action::Start).unwrap();
        assert_eq!(live.reader.offset, 0);
        let mut seen = consumed(&live.doc, &live.page);
        live.action(Action::Next).unwrap();
        let anchor = live.page.rows[0].clone();
        assert_eq!(live.reader.offset, 4);
        let mut middle = full.clone();
        middle.lines.truncate(3);
        live.page =
            live.options
                .extend_page(&live.reader, &middle, live.index, &live.doc, &live.page);
        live.doc = middle;
        assert_eq!(live.page.rows[0].text, anchor.text);
        assert_eq!(live.page.rows[0].positions, anchor.positions);
        seen += &consumed(&live.doc, &live.page);
        live.action(Action::WheelDown).unwrap();
        live.action(Action::Boss).unwrap();
        let start = live.reader.offset;
        assert_eq!(start, 19);
        live.page =
            live.options
                .extend_page(&live.reader, &full, live.index, &live.doc, &live.page);
        live.doc = full.clone();
        assert!(live.state().boss);
        assert_eq!(live.reader.offset, start);
        assert_eq!(live.state().reading.step, Step::Page);
        live.action(Action::Boss).unwrap();
        seen += &consumed(&live.doc, &live.page);
        assert_eq!(seen, text.chars().take(live.page.end).collect::<String>());
        live.action(Action::Previous).unwrap();
        assert_eq!(live.reader.offset, 4);
        live.action(Action::Previous).unwrap();
        assert_eq!(live.reader.offset, 0);
    }
}

#[test]
fn completed_rows_respect_editor_confirm_and_cancel() {
    use chameleon::desktop::DirectAction as Edit;
    let full = fixture(&[4, 5, 4, 5, 6], 144, false);
    for finish in [Edit::Done, Edit::Cancel] {
        let mut first = full.clone();
        first.lines.truncate(2);
        let mut live = session(
            first,
            Step::Page,
            &"春江水暖花开，漫山遍野都是新绿。".repeat(7),
            false,
        );
        live.action(Action::Direct).unwrap();
        live.amend(Edit::Width {
            line: 1,
            left: 4,
            width: 61,
        });
        let commit = matches!(finish, Edit::Done);
        assert_eq!(live.doc.lines.len(), 2);
        live.amend(finish);
        let mut complete = full.clone();
        chameleon::reading::carry_tuning(&live.doc, &mut complete, live.index);
        assert_eq!(complete.lines.len(), 5);
        assert_eq!(complete.lines[1].tune.width, if commit { 61 } else { 144 });
    }
}

#[test]
fn toolbar_preference_changes_keep_the_cursor_without_leaking_input() {
    let mut live = session(
        fixture(&[4, 5, 6], 140, false),
        Step::Page,
        "这是本地的读书体验检查。一字一字接着读，切换行数时仍从原来的位置开始。",
        false,
    );
    live.action(Action::Next).unwrap();
    let pos = live.reader.offset;
    assert!(pos > 0);
    assert!(live.options.toolbar_on_hover && !live.options.toolbar_pinned);
    live.action(Action::PinToolbar).unwrap();
    assert!(live.state().reading.toolbar_pinned);
    for mode in [Step::Row, Step::Single, Step::Page] {
        live.action(Action::CycleStep).unwrap();
        assert_eq!(live.state().reading.step, mode);
        assert_eq!(live.reader.offset, pos);
        assert_eq!(live.page.start, pos);
    }
    live.options.opacity = 65;
    live.action(Action::OpacityDown).unwrap();
    assert_eq!(live.options.opacity, 65);
    assert_eq!(live.state().reading.opacity, 100);
    live.plain_active = true;
    for _ in 0..19 {
        live.action(Action::OpacityDown).unwrap();
    }
    assert_eq!(live.state().reading.opacity, 20);
    live.action(Action::OpacityUp).unwrap();
    assert_eq!(live.state().reading.opacity, 25);
    live.action(Action::OpacityReset).unwrap();
    assert_eq!(live.state().reading.opacity, 100);
    live.action(Action::Boss).unwrap();
    live.action(Action::OpacityDown).unwrap();
    assert_eq!(live.options.opacity, 100);
    live.action(Action::Boss).unwrap();
    live.action(Action::PinToolbar).unwrap();
    assert!(live.options.toolbar_on_hover && !live.options.toolbar_pinned);
    assert_eq!(live.reader.offset, pos);
}

#[test]
fn row_scroll_translates_five_different_lines_pixel_for_pixel_in_both_directions() {
    use image::imageops::crop_imm;
    let limits = [4, 8, 6, 3, 7];
    let mut doc = fixture(&limits, 210, false);
    for (i, line) in doc.lines.iter_mut().enumerate() {
        line.tune.color = Some([20 + i as u8 * 30, 68, 118]);
        line.tune.width = [90, 185, 135, 80, 135][i];
        line.tune.size = [15., 18., 16., 17., 14.][i];
        line.tune.weight = if i % 2 == 0 { 400 } else { 700 };
        line.tune.tracking = i as f64 * 0.25;
    }
    let text = "风起青萍之末林间有水溪边石上印着谁人的足迹秋色满园小舟沿岸缓缓而行".repeat(8);
    let mut live = session(doc, Step::Row, &text, false);
    let source = live.doc.clone();
    let mut images = Vec::new();
    for turn in 0..11 {
        let page = live.page.clone();
        let image = reader::render(&live.doc, &page, Mode::Replace);
        for (i, row) in page.rows.iter().enumerate() {
            assert_eq!(row.flow.unwrap().style, (i + turn) % 5);
            assert_eq!(row.text.chars().count(), limits[(i + turn) % 5]);
        }
        let expected = page.rows[0].flow.unwrap().end;
        live.action(Action::WheelDown).unwrap();
        assert_eq!(live.reader.offset, expected);
        let moved = reader::render(&live.doc, &live.page, Mode::Replace);
        if turn == 0
            && let Some(dir) = std::env::var_os("CHAMELEON_SCROLL_REPORT")
        {
            let dir = std::path::PathBuf::from(dir);
            std::fs::create_dir_all(&dir).unwrap();
            image.save(dir.join("row-scroll-before.png")).unwrap();
            moved.save(dir.join("row-scroll-after.png")).unwrap();
        }
        for i in 0..4 {
            assert_eq!(live.page.rows[i].text, page.rows[i + 1].text);
            let width = image.width();
            let old = crop_imm(&image, 0, (i as u32 + 1) * 24, width, 24).to_image();
            let new = crop_imm(&moved, 0, i as u32 * 24, width, 24).to_image();
            assert!(new.pixels().any(|p| p.0 != [255; 3]));
            assert_eq!(old, new, "moved row {i}, turn {turn}");
        }
        images.push((page.start, image));
    }
    for (start, expected) in images.into_iter().rev() {
        live.action(Action::WheelUp).unwrap();
        assert_eq!(start, live.page.start);
        assert_eq!(
            reader::render(&live.doc, &live.page, Mode::Replace),
            expected
        );
    }
    assert_eq!(live.reader.row_turn, 0);
    assert!(
        live.doc
            .lines
            .iter()
            .zip(source.lines)
            .all(|(l, original)| l.tune == original.tune && l.ink == original.ink)
    );
}

#[test]
fn rolling_avoids_prefix_suffix_middle_icons_holes_and_preserved_text() {
    use chameleon::model::InlineIcon;
    let mut doc = fixture(&[12, 7, 8, 11, 4], 192, false);
    let blocks = [
        (0, 0, Rect::new(4, 0, 25, 24)),
        (1, 12, Rect::new(147, 24, 48, 24)),
        (2, 3, Rect::new(51, 48, 39, 24)),
    ];
    for (i, at, rect) in blocks {
        doc.lines[i].icons.push(InlineIcon { at, rect });
    }
    doc.holes.push(Rect::new(85, 72, 16, 24));
    doc.lines[4].tune.segments.push(Segment {
        start: 2,
        end: 4,
        percent: 100,
        transparent: true,
    });
    let mut blocks = blocks.map(|(_, _, rect)| rect).to_vec();
    blocks.extend(doc.holes.clone());
    blocks.push(reader::segment_rect(&doc.lines[4], 2, 4));
    for (i, r) in blocks.iter().enumerate() {
        for y in r.y..r.bottom() {
            for x in r.x..r.right() {
                doc.source[(x as u32, y as u32)] = Rgb([196, 33, 107 + i as u8]);
            }
        }
    }
    let text =
        "石桥之上有灯微微远山之后雨声渐息她捧着一封未读的信望向长街旧巷里传来三两声犬吠".repeat(4);
    let mut live = session(doc, Step::Row, &text, false);
    let mut turns = 0;
    while live.page.end < live.reader.text.len() {
        let old = live.page.clone();
        let rendered = reader::render(&live.doc, &old, Mode::Replace);
        if turns < 2
            && let Some(dir) = std::env::var_os("CHAMELEON_SCROLL_REPORT")
        {
            let dir = std::path::PathBuf::from(dir);
            std::fs::create_dir_all(&dir).unwrap();
            rendered
                .save(dir.join(format!("row-scroll-icons-{turns}.png")))
                .unwrap();
        }
        for (i, r) in blocks.iter().enumerate() {
            for y in r.y..r.bottom() {
                for x in r.x..r.right() {
                    let pos = (x as u32, y as u32);
                    assert_eq!(rendered[pos], live.doc.source[pos]);
                }
            }
            let row = &old.rows[i];
            assert!(!row.keep);
            assert!(
                row.positions
                    .iter()
                    .all(|&x| x + 15. <= r.x as f64 || x >= r.right() as f64 - 1.),
                "row {i}, {r:?}, {:?}",
                row.positions
            );
        }
        assert_eq!(
            consumed(&live.doc, &old),
            live.reader.text[old.start..old.end]
                .iter()
                .collect::<String>()
        );
        live.action(Action::WheelDown).unwrap();
        assert!(live.reader.offset > old.start);
        for i in 0..4 {
            assert_eq!(
                live.page.rows[i].text,
                old.rows[i + 1].text,
                "row {i} turn {turns}"
            );
        }
        turns += 1;
    }
    assert!(turns > 10);
}

#[test]
fn failed_turn_rolls_back_template_and_topmost_single_ignores_edit_focus() {
    let mut doc = fixture(&[4, 6, 3, 5], 150, false);
    doc.lines[0].tune.enabled = false;
    doc.lines.swap(1, 3);
    let options = Reading {
        step: Step::Single,
        ..Default::default()
    };
    let book = Reader::new("白云一片去悠悠青枫浦上不胜愁", false);
    assert_eq!(options.active_row(&doc, 1), Some(3));
    let page = options.page(&book, &doc, 1);
    assert_eq!(page.rows[3].text, "白云一片去悠");
    assert!(page.rows[..3].iter().all(|r| r.keep));
    doc.lines.swap(1, 3);
    let mut live = session(
        doc,
        Step::Row,
        "白云一片去悠悠青枫浦上不胜愁秋雨落在手上",
        false,
    );
    let view = live.page.clone();
    live.view.fail = true;
    assert!(live.action(Action::WheelDown).is_err());
    assert_eq!(live.reader.row_turn, 0);
    assert_eq!(live.reader.offset, 0);
    assert_eq!(live.page.rows[1].text, view.rows[1].text);
    live.view.fail = false;
    live.action(Action::WheelDown).unwrap();
    assert_eq!(live.page.rows[1].text, view.rows[2].text);
}

#[test]
fn row_scroll_preserves_indents_across_mixed_scripts_and_column_boundaries() {
    let mut doc = fixture(&[4, 6, 7, 5, 3, 4], 200, false);
    let n = doc.lines.len() as u32;
    doc.source = RgbImage::from_pixel(440, n * 24, Rgb([255; 3]));
    doc.grid = GrayImage::new(440, n * 24);
    for (i, l) in doc.lines.iter_mut().enumerate() {
        let column = if i < 3 { 0 } else { 220 };
        let indent = if i % 3 == 0 { 26 } else { 0 };
        l.zone.x += column;
        l.ink.x += column + indent;
        l.fit.x += f64::from(column + indent);
        for x in &mut l.fit.positions {
            *x += f64::from(column + indent);
        }
    }
    let raw = "春山，ABC 3.14。\n古渡口，月色如水。林间的 12:30 是新一天的开始！".repeat(13);
    let mut live = session(doc, Step::Row, &raw, true);
    let mut seen = 0;
    while live.page.end < live.reader.text.len() {
        let old = live.page.clone();
        let shown = consumed(&live.doc, &old);
        assert_eq!(
            shown,
            live.reader.text[old.start..old.end]
                .iter()
                .filter(|&&c| c != '\n')
                .collect::<String>()
        );
        live.action(Action::WheelDown).unwrap();
        assert!(live.page.start > old.start);
        for (i, r) in live.page.rows.iter().enumerate().filter(|(_, r)| !r.keep) {
            let style = r.flow.unwrap().style;
            assert_eq!(style / 3, i / 3);
            assert!(
                r.positions
                    .iter()
                    .all(|x| *x >= f64::from(live.doc.lines[i].zone.x)
                        && *x < f64::from(live.doc.lines[i].zone.right()))
            );
            if i < 2 {
                assert_eq!(r.text, old.rows[i + 1].text);
                assert_eq!(r.positions, old.rows[i + 1].positions);
            }
        }
        seen += 1;
    }
    assert!(seen > 30);
}

#[test]
fn row_scroll_phase_survives_history_eviction() {
    let doc = fixture(&[3, 4, 5, 6, 7], 148, false);
    let mut live = session(doc, Step::Row, &"石桥流水风吹双桨".repeat(12), false);
    live.reader.row_turn = 4096;
    live.reader.history = vec![0; 4096];
    live.reader.offset = 3;
    live.page = live.options.page(&live.reader, &live.doc, live.index);
    let prior = live.page.rows[1].text.clone();
    live.action(Action::WheelDown).unwrap();
    assert!(live.reader.history.len() < 4096);
    assert_eq!(live.page.rows[0].text, prior);
    assert_eq!(live.reader.row_turn, 4097);
    live.action(Action::WheelUp).unwrap();
    assert_eq!(live.reader.row_turn, 4096);
    assert_eq!(live.page.rows[1].text, prior);
}

/// Five visual rows, seven OCR boxes; the two-column runs have independent
/// colors, sizes, weights and character limits. Rows 1 and 4 are fragmented.
fn fragment_sheet() -> Document {
    let mut doc = fixture(&[1, 1, 1, 1, 1], 336, false);
    let original = std::mem::take(&mut doc.lines);
    for (i, source) in original.iter().enumerate() {
        let fields: &[(_, _, _)] = match i {
            0 => &[(0, 115, 5), (115, 344, 9)],
            1 => &[(0, 344, 13)],
            2 => &[(0, 344, 16)],
            3 => &[(0, 139, 7), (139, 344, 8)],
            _ => &[(0, 344, 11)],
        };
        for &(x, end, limit) in fields {
            let mut l = source.clone();
            let n = doc.lines.len();
            l.ink.x = x + 5;
            l.ink.w = end - x - 12;
            l.tune.width = l.ink.w;
            l.ink.y += i32::from(x > 0);
            l.zone.x = x;
            l.zone.w = end - x;
            l.fit.x = f64::from(x + 5) + 0.25;
            l.fit.advance = f64::from(l.ink.w);
            l.fit.positions = (0..limit).map(|j| l.fit.x + j as f64 * 16.).collect();
            l.reading.text = "文".repeat(limit);
            l.tune.limit = limit;
            l.tune.size = [16., 14., 15., 17., 14., 16., 19.][n];
            l.tune.weight = if n.is_multiple_of(2) { 700 } else { 400 };
            l.tune.tracking = [0.25, 0., 0., 0.5, 0.25, 0., 0.][n];
            l.tune.color = Some(
                [
                    [21, 87, 182],
                    [56, 75, 93],
                    [16, 125, 89],
                    [23, 37, 63],
                    [165, 39, 65],
                    [56, 75, 93],
                    [98, 67, 131],
                ][n],
            );
            doc.lines.push(l);
        }
    }
    doc
}

#[test]
fn scroll_whole_visual_rows_keep_all_fragments_and_original_pens() {
    let doc = fragment_sheet();
    let text =
        "四月的午后微风绕过旧楼的窗台我在街角的书店等一场春雨。老板正把一封迟来的信塞进书架里。原来那封信写着林间有一条小径。路的尽头是一座白房子。门口那棵树摇落一地金色的叶子"
            .repeat(24);
    let mut live = session(doc, Step::Row, &text, false);
    let cell_indices = [0..2, 2..3, 3..4, 4..6, 6..7];
    let mut history = vec![];
    let mut checked = 0usize;
    let mut different = 0usize;
    for turn in 0..17 {
        let before = live.page.clone();
        let old = reader::render(&live.doc, &before, Mode::Replace);
        let first: String = before.rows[..2].iter().map(|r| r.text.as_str()).collect();
        assert!(!first.is_empty());
        if turn == 0 {
            assert_eq!(first.chars().count(), 14);
        }
        live.action(Action::WheelDown).unwrap();
        let now = &live.page;
        assert_eq!(
            now.start,
            before.start + first.chars().count(),
            "the two OCR boxes share one line"
        );
        let new = reader::render(&live.doc, now, Mode::Replace);
        if turn == 0
            && let Some(dir) = std::env::var_os("CHAMELEON_SCROLL_REPORT")
        {
            let dir = std::path::PathBuf::from(dir);
            std::fs::create_dir_all(&dir).unwrap();
            old.save(dir.join("row70-before.png")).unwrap();
            new.save(dir.join("row70-after.png")).unwrap();
        }
        assert_eq!(
            consumed(&live.doc, now),
            live.reader.text[now.start..now.end]
                .iter()
                .collect::<String>()
        );
        for pair in cell_indices.windows(2) {
            let band = |page: &reader::Page, r: std::ops::Range<usize>| {
                page.rows[r]
                    .iter()
                    .filter(|l| !l.keep)
                    .map(|r| r.text.as_str())
                    .collect::<String>()
            };
            assert_eq!(band(now, pair[0].clone()), band(&before, pair[1].clone()));
        }
        for y in 0..96 {
            for x in 0..new.width() {
                checked += 1;
                different += usize::from(old[(x, y + 24)] != new[(x, y)]);
            }
        }
        history.push((before.start, old));
    }
    assert_eq!(different, 0);
    for (pos, picture) in history.into_iter().rev() {
        live.action(Action::WheelUp).unwrap();
        assert_eq!(live.page.start, pos);
        assert_eq!(
            reader::render(&live.doc, &live.page, Mode::Replace),
            picture
        );
    }
    if let Some(dir) = std::env::var_os("CHAMELEON_SCROLL_REPORT") {
        std::fs::write(
            std::path::PathBuf::from(dir).join("row-flow70.json"),
            json!({
                "scope":"Synthetic 5-row mixed-style fixture with 7 independently detected fields",
                "rows":5,"ocr_boxes":7,"forward_steps":17,"backward_steps":17,
                "compared_pixels":checked,"different_pixels":different,"reversible":true
            })
            .to_string(),
        )
        .unwrap();
    }
}

#[test]
fn scroll_tight_outer_crop_does_not_break_the_style_cycle() {
    let mut doc = fixture(&[3, 6, 8, 4, 9], 224, false);
    doc.lines[0].zone.y = 1;
    doc.lines[0].zone.h = 16;
    doc.lines[4].zone.h = 19;
    doc.lines[4].tune.size = 18.;
    let mut live = session(
        doc,
        Step::Row,
        &"半山细雨湿黄昏，微风掠过门外的柳枝。".repeat(14),
        false,
    );
    for turn in 1..10 {
        let before = live.page.clone();
        live.action(Action::WheelDown).unwrap();
        for i in 0..4 {
            assert_eq!(live.page.rows[i].text, before.rows[i + 1].text);
            assert_eq!(live.page.rows[i].flow.unwrap().style, (turn + i) % 5);
        }
    }
}

#[test]
fn rolling_reuses_the_same_field_layout_and_edits_the_visible_fragment() {
    use chameleon::desktop::DirectAction as Edit;
    let mut live = session(
        fragment_sheet(),
        Step::Row,
        &"一二三四五六七八九十流水春山落日长河".repeat(32),
        false,
    );
    let current = live.page.clone();
    let a = current.rows[2].composed.clone().unwrap();
    let b = current.rows[4].composed.clone().unwrap();
    live.action(Action::WheelDown).unwrap();
    assert!(Arc::ptr_eq(
        &a,
        live.page.rows[0].composed.as_ref().unwrap()
    ));
    assert!(Arc::ptr_eq(
        &b,
        live.page.rows[3].composed.as_ref().unwrap()
    ));
    let shown = live.page.visible_field(5).unwrap();
    assert_eq!(shown.flow.unwrap().style, 5);
    assert_eq!(shown.text, current.rows[5].text);
    assert_eq!(shown.positions, current.rows[5].positions);
    assert_eq!(shown.baseline, current.rows[5].baseline - 24);
    let first = shown.positions[0].round() as i32;
    let pos = live.reader.offset;
    let limit = live.doc.lines[5].tune.limit;
    let original = reader::render(&live.doc, &live.page, Mode::Replace);
    live.action(Action::Direct).unwrap();
    let edit = live.state().direct.unwrap();
    assert_eq!(edit.lines[5].area.x, first);
    assert_eq!(edit.lines[5].area.y, live.doc.lines[5].ink.y - 24);
    assert_eq!(edit.lines[5].cells[0].x, first);
    assert_eq!(edit.lines[5].count, limit);
    assert!(
        edit.lines[5]
            .zone
            .contains(first, live.doc.lines[5].ink.center().1 - 24)
    );
    assert!(live.amend(Edit::Count { line: 5, delta: -1 }));
    assert_eq!(
        live.page.visible_field(5).unwrap().positions.len(),
        limit - 1
    );
    assert_eq!(live.reader.offset, pos);
    assert_eq!(live.reader.row_turn, 1);
    assert_eq!(live.doc.lines[5].tune.limit, limit - 1);
    assert!(live.amend(Edit::Cancel));
    assert_eq!(
        reader::render(&live.doc, &live.page, Mode::Replace),
        original
    );
    let a = live.page.rows[0].composed.clone().unwrap();
    live.action(Action::WheelUp).unwrap();
    assert_eq!(live.reader.offset, 0);
    assert!(Arc::ptr_eq(
        &a,
        live.page.rows[2].composed.as_ref().unwrap()
    ));
}

#[test]
fn backwards_from_a_bookmark_keeps_the_previous_visual_row_as_a_unit() {
    let mut live = session(
        fragment_sheet(),
        Step::Row,
        &"一二三四五六七八九十流水春山落日长河".repeat(32),
        false,
    );
    for offset in [2, 10, 24, 95] {
        live.reader.seek(offset);
        live.page = live.options.page(&live.reader, &live.doc, live.index);
        let given = reader::render(&live.doc, &live.page, Mode::Replace);
        let top = live.page.rows[0].composed.clone().unwrap();
        live.action(Action::WheelUp).unwrap();
        assert!(live.reader.offset < offset);
        assert_eq!(live.page.rows[0].flow.unwrap().end, offset);
        assert!(Arc::ptr_eq(
            &top,
            live.page.rows[2].composed.as_ref().unwrap()
        ));
        live.action(Action::WheelDown).unwrap();
        assert_eq!(live.reader.offset, offset);
        assert_eq!(reader::render(&live.doc, &live.page, Mode::Replace), given);
    }
}
