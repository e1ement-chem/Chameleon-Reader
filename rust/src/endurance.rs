//! Runs only from the private-desktop launcher. No screen capture, global
//! shortcuts, system pointer changes, or real user files are involved.
use super::*;
use chameleon::desktop::DirectAction;
use chameleon::model::Segment;
use chameleon::reader::Quality;
use std::sync::mpsc::{RecvTimeoutError, channel};
use windows_sys::{
    Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowThreadProcessId, IsWindowVisible},
    core::w,
};

fn check_overlay(expected: bool) {
    unsafe {
        let window = FindWindowW(w!("STATIC"), w!("变色龙 · 原位覆盖"));
        if !window.is_null() {
            let mut pid = 0;
            GetWindowThreadProcessId(window, &mut pid);
            assert_eq!(pid, std::process::id());
        }
        assert_eq!(!window.is_null() && IsWindowVisible(window) != 0, expected)
    }
}
fn report(v: &serde_json::Value) {
    let path = config_path().with_file_name("test.json");
    let temp = path.with_extension("next");
    let _ = std::fs::create_dir_all(path.parent().unwrap());
    if std::fs::write(&temp, serde_json::to_vec_pretty(v).unwrap()).is_ok() {
        for _ in 0..5 {
            if std::fs::rename(&temp, &path).is_ok() {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
    panic!("Could not publish endurance checkpoint");
}

#[test]
#[ignore = "run only under tools/soak.py in an isolated desktop"]
fn native_reading_cycles() -> Result<()> {
    ensure!(
        std::env::var_os("CHAMELEON_SOAK_ISOLATED").is_some(),
        "Private desktop required"
    );
    let duration = std::env::var("CHAMELEON_SOAK_SECONDS")?
        .parse::<u64>()?
        .clamp(1, 21600);
    let start = Instant::now();
    let mut engine = analysis::open_ocr()?;
    let img = image::load_from_memory(include_bytes!("../assets/example.png"))?.to_rgb8();
    let mut template =
        analysis::analyze(&mut engine, img, false, &AtomicBool::new(false), |_, _| {})?;
    chameleon::review::inspect(&mut template);
    ensure!(
        template.lines.len() == 5 && template.lines.iter().all(|l| l.tune.enabled),
        "Invalid test data"
    );
    let long = std::env::var("CHAMELEON_LONG_BOOK").is_ok_and(|v| v == "1");
    let text = if long {
        let chapter = chameleon::epub::decode(include_bytes!("../tests/reading/fixture.epub"))?;
        chapter.repeat((10usize * 1024 * 1024).div_ceil(chapter.len()))
    } else {
        include_str!("../assets/night.txt").repeat(20)
    };
    let mut content = Reader::new(&text, false).text;
    let mut restored = 0;
    let mut idle_checks = 0u64;
    let mut cycle = 0usize;
    let mut shown = 0u64;
    let mut commands = 0u64;
    let mut manual_steps = 0u64;
    let mut held = 0u64;
    let mut worst = 0u128;
    let mut warm_worst = 0u128;
    loop {
        let legacy: Reading = serde_json::from_value(serde_json::json!({
            "auto":true, "interval":1,"tick_ms":50, "characters_per_minute":1800
        }))?;
        let opts = Reading {
            step: [Step::Page, Step::Row, Step::Single][cycle % 3],
            quality: [Quality::Auto, Quality::Clear, Quality::Match][(cycle / 3) % 3],
            wheel: cycle % 2 == 1,
            ..legacy
        };
        let mut doc = template.clone();
        doc.lines[3].tune.enabled = false;
        let mut book = Reader {
            text: std::mem::take(&mut content),
            paragraphs: cycle % 2 == 1,
            ..Default::default()
        };
        if long {
            book.seek((cycle * 32771 + 1057) % (book.text.len() - 4096));
        }
        let page = opts.page(&book, &doc, 0);
        let (tx, rx) = channel();
        let failure = tx.clone();
        let inbox = Mailbox::default();
        let input = inbox.clone();
        let view = ReaderWindow::with_tools(
            Vec::new(),
            false,
            cycle % 4 != 2,
            move || {
                let _ = failure.send(Action::Exit);
            },
            move |a| {
                let _ = tx.send(a);
            },
            move |a| {
                input.post(a);
            },
        )?;
        let mut live = Live {
            type_controls: None,
            plain_active: false,
            hotkey_labels: None,
            regions: vec![],
            tray: Default::default(),
            hold_reason: None,
            mask: Some(Arc::new(doc.source.clone())),
            doc,
            reader: book,
            page,
            view,
            region: Rect::new(95, 168, 514, 186),
            anchor: None,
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
            mode: Mode::Replace,
            options: opts,
            inbox,
            index: 0,
            editing: None,
        };
        let initial = Instant::now();
        live.show()?;
        check_overlay(true);
        let first_ms = initial.elapsed().as_millis();
        worst = worst.max(first_ms);
        if cycle >= 6 {
            warm_worst = warm_worst.max(first_ms);
        }
        shown += 1;
        let before = live.reader.offset;
        ensure!(
            matches!(
                rx.recv_timeout(Duration::from_millis(1230)),
                Err(RecvTimeoutError::Timeout)
            ),
            "idle reader emitted a command"
        );
        check_overlay(true);
        ensure!(
            live.reader.offset == before && live.page.start == before,
            "idle page changed"
        );
        idle_checks += 1;
        for _ in 0..2 {
            let old = live.reader.offset;
            live.action(Action::Next)?;
            ensure!(
                live.reader.offset > old && live.page.start == live.reader.offset,
                "manual step not presented"
            );
            manual_steps += 1;
        }
        live.action(Action::Toggle)?;
        check_overlay(false);
        assert!(matches!(
            rx.recv_timeout(Duration::from_millis(1160)),
            Err(RecvTimeoutError::Timeout)
        ));
        held += 1;
        live.action(Action::Toggle)?;
        check_overlay(true);
        shown += 1;
        live.action(Action::Compare)?;
        assert!(matches!(
            rx.recv_timeout(Duration::from_millis(1160)),
            Err(RecvTimeoutError::Timeout)
        ));
        held += 1;
        live.action(Action::Compare)?;
        live.action(Action::Direct)?;
        assert!(live.editing.is_some());
        let original = live.doc.lines[0].tune.clone();
        for i in 0..100 {
            live.inbox.post(DirectAction::Move {
                line: 0,
                dx: i % 7,
                dy: 0,
            });
        }
        commands += 100;
        live.inbox.post(DirectAction::Commit);
        live.action(Action::DirectInput)?;
        assert_eq!(live.doc.lines[0].tune.dx, 99 % 7);
        let controls = [
            DirectAction::Undo,
            DirectAction::Count { line: 0, delta: -1 },
            DirectAction::Toggle(3),
            DirectAction::Width {
                line: 1,
                left: 21,
                width: 235,
            },
            DirectAction::Commit,
            DirectAction::Span {
                line: 0,
                segment: Segment {
                    start: 1,
                    end: 4,
                    percent: 114,
                    transparent: cycle.is_multiple_of(2),
                },
            },
            DirectAction::Commit,
        ];
        for edit in controls {
            live.inbox.post(edit);
            live.action(Action::DirectInput)?;
            commands += 1;
        }
        assert!(live.doc.lines[3].tune.enabled);
        assert!(live.doc.lines[0].tune.limit > 0);
        assert!(matches!(
            rx.recv_timeout(Duration::from_millis(1100)),
            Err(RecvTimeoutError::Timeout)
        ));
        held += 1;
        live.inbox.post(if cycle % 2 == 1 {
            DirectAction::Done
        } else {
            DirectAction::Cancel
        });
        live.action(Action::DirectInput)?;
        assert_eq!(live.doc.lines[0].tune == original, cycle.is_multiple_of(2));
        assert!(live.editing.is_none());
        live.action(Action::Wheel)?;
        if long {
            let offset = live.reader.offset;
            let history = live.reader.history.clone();
            for action in [Action::Toggle, Action::Compare] {
                live.action(action)?;
                let prior = (live.paused, live.mode);
                live.action(Action::Direct)?;
                live.inbox.post(DirectAction::Count { line: 0, delta: 1 });
                live.inbox.post(DirectAction::Cancel);
                live.action(Action::DirectInput)?;
                assert_eq!((live.paused, live.mode), prior);
                assert_eq!(live.reader.offset, offset);
                assert_eq!(live.reader.history, history);
                live.action(action)?;
                restored += 1;
            }
        }
        if !live.options.wheel {
            let old = live.reader.offset;
            live.action(Action::WheelDown)?;
            ensure!(live.reader.offset == old, "wheel advanced while disabled");
            live.action(Action::Wheel)?;
        }
        for _ in 0..8 {
            let old = live.reader.offset;
            live.action(Action::WheelDown)?;
            assert!(live.reader.offset > old);
            live.action(Action::WheelUp)?;
            assert_eq!(live.reader.offset, old);
            commands += 2;
        }
        live.view.hide();
        assert!(live.view.error().is_none());
        content = std::mem::take(&mut live.reader.text);
        drop(live);
        check_overlay(false);
        cycle += 1;
        let elapsed = start.elapsed().as_secs_f64();
        let done = elapsed >= duration as f64;
        report(&serde_json::json!({
            "version":env!("CARGO_PKG_VERSION"),"elapsed_seconds":elapsed,
            "requested_seconds":duration,"cycles":cycle,"presentations_verified":shown,
            "direct_and_wheel_commands":commands,"manual_steps":manual_steps,
            "idle_checks":idle_checks,"suspended_intervals":held,"worst_first_frame_ms":worst,
            "after_warmup_worst_first_frame_ms":warm_worst,
            "synthetic_only":true,"book_bytes":text.len(),"restored_sessions":restored,"finished":done
        }));
        if done {
            break;
        }
    }
    Ok(())
}
