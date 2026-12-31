use super::super::{Session, visible};
use super::*;
use image::{Rgb, RgbImage};
#[test]
fn edges_negative_origins_and_fractional_dpi() {
    let work = Rect::new(-1920, -280, 1920, 1040);
    for dpi in [96, 102, 120, 144, 192, 288] {
        for src in [
            Rect::new(-1920, -280, 420, 180),
            Rect::new(-210, 610, 215, 140),
            Rect::new(-1560, -6, 1260, 65),
            Rect::new(-1900, -270, 200, 1010),
            Rect::new(-150, -262, 145, 1010),
            Rect::new(-900, 400, 11, 15),
        ] {
            let layout = Layout::place(src, work, dpi).unwrap();
            assert_eq!(layout.rect.intersect(work), layout.rect);
            assert_eq!(layout.rect.intersect(src).area(), 0);
            assert!(!layout.inset);
            for (i, label) in HINTS.iter().enumerate() {
                let r = layout.button(i);
                let (x, y) = r.center();
                assert_eq!(layout.hit(x, y), Some(i));
                assert!(layout.on_path(x + layout.rect.x, y + layout.rect.y));
                if let Some(h) = layout.hint(i, label) {
                    assert_eq!(h.intersect(work), h);
                    assert_eq!(h.intersect(layout.rect).area(), 0);
                }
            }
        }
    }
    assert!(Layout::place(Rect::new(100, 200, 50, 50), work, 96).is_none());
    let inset = Layout::place(work, work, 120).unwrap();
    assert!(inset.inset);
    assert!(!in_top_band(inset.source, (-600, 40)));
    assert!(in_top_band(inset.source, (-100, -278)));
}

#[test]
fn idle_requires_reentry_or_a_new_secondary_press() {
    let area = Rect::new(-820, -170, 580, 100);
    let top = (area.x, area.y + 9);
    let body = (area.x, area.y + 10);
    let mut idle = AutoHide::default();
    let start = Instant::now();
    let mut sample = |ms, point, button| {
        idle.sample(area, Some(point), button, start + Duration::from_millis(ms))
    };
    assert!(!sample(0, body, false));
    assert!(sample(100, top, false));
    assert!(sample(2099, top, false));
    assert!(!sample(2100, top, false));
    assert!(!sample(2101, (top.0 + 1, top.1), false));
    assert!(!sample(2102, body, false));
    assert!(!sample(2200, area.center(), false));
    assert!(sample(2300, top, false));
    assert!(sample(4299, body, false));
    assert!(sample(6298, body, false));
    assert!(!sample(6299, body, false));
    assert!(sample(6300, body, true));
    assert!(!sample(8300, body, true));
    assert!(!sample(8350, body, false));
    assert!(!sample(8400, (area.x - 1, body.1), true));
    assert!(!sample(8410, body, true));
    assert!(!sample(8420, body, false));
    assert!(sample(8430, body, true));
}

#[test]
fn moving_the_crop_under_a_stationary_pointer_cannot_wake_tools() {
    let mut idle = AutoHide::default();
    let now = Instant::now();
    let area = Rect::new(110, 200, 350, 80);
    let cursor = area.center();
    assert!(!idle.sample(area, Some(cursor), false, now));
    let clipped = Rect::new(265, cursor.1, 45, 7);
    assert!(!idle.sample(clipped, Some(cursor), false, now));
    assert!(!idle.sample(clipped, None, false, now));
    assert!(!idle.sample(clipped, Some(cursor), false, now));
    assert!(!idle.sample(clipped, Some((cursor.0, cursor.1 + 1)), false, now));
    assert!(idle.sample(clipped, Some(cursor), false, now));
    assert!(!in_top_band(clipped, (clipped.right(), clipped.y)));
    assert!(!in_top_band(clipped, (clipped.x, clipped.y - 1)));
}

#[test]
fn menu_restarts_idle_only_after_the_verified_view_returns() {
    let mut idle = AutoHide::default();
    let now = Instant::now();
    let source = Rect::new(-405, 100, 280, 600);
    let cursor = Some(source.center());
    idle.secondary(now);
    idle.obscured(now + Duration::from_millis(110));
    let returned = now + Duration::from_secs(8);
    assert!(idle.resume(returned));
    assert!(!idle.resume(returned));
    assert!(idle.sample(source, cursor, false, returned));
    assert!(idle.sample(
        source,
        cursor,
        false,
        returned + Duration::from_millis(1999)
    ));
    assert!(!idle.sample(source, cursor, false, returned + IDLE));
    idle.secondary(returned + IDLE);
    idle.obscured(returned + IDLE + Duration::from_secs(1));
    assert!(!idle.resume(returned + IDLE + IDLE));
    idle.secondary(returned + IDLE + IDLE);
    idle.obscured(returned + IDLE + IDLE);
    assert!(!idle.resume(returned + Duration::from_secs(40)));
}

#[test]
fn hover_priority_and_gutter() {
    let src = Rect::new(100, 200, 680, 230);
    let layout = Layout::place(src, Rect::new(0, 0, 1200, 700), 120).unwrap();
    for y in layout.rect.bottom()..src.y {
        assert!(layout.on_path(680, y));
    }
    assert!(!layout.on_path(10, 10));
    assert!(!layout.on_path(680, src.bottom() + 1));
    for hover in [true, false] {
        for inside in [true, false] {
            assert!(!visible(true, hover, inside));
            assert_eq!(visible(false, hover, inside), !hover || inside);
        }
    }
}

fn paste(canvas: &mut RgbImage, dib: &Dib, x: u32, y: u32) {
    for (i, px) in dib.pixels().iter().enumerate() {
        let [b, g, r, a] = px.to_le_bytes();
        assert!(r <= a && g <= a && b <= a);
        let out = canvas.get_pixel_mut(
            x + (i % dib.w as usize) as u32,
            y + (i / dib.w as usize) as u32,
        );
        for (o, v) in out.0.iter_mut().zip([r, g, b]) {
            *o = v + ((u16::from(*o) * u16::from(255 - a)) / 255) as u8;
        }
    }
}

#[test]
fn composed_controls_are_premultiplied() -> Result<()> {
    let screen = Screen::new()?;
    let mut img = RgbImage::from_pixel(1280, 590, Rgb([239, 244, 247]));
    let work = Rect::new(0, 0, 1920, 1080);
    let mut y = 12;
    for (i, dpi) in [96, 102, 120, 144, 192].into_iter().enumerate() {
        let mut layout =
            Layout::place_for(Rect::new(100, 250, 880, 450), work, dpi, i >= 3).unwrap();
        layout.mode = match i {
            2 => Strip::Books,
            _ => Strip::Read,
        };
        let mut dib = Dib::new(&screen, layout.rect.w, layout.rect.h)?;
        paint::toolbar(
            &mut dib,
            layout,
            Some(i),
            None,
            i == 2,
            [i >= 2, i == 4, false],
        );
        assert_eq!(dib.pixels()[0], 0);
        let x = (img.width() - layout.rect.w as u32) / 2;
        paste(&mut img, &dib, x, y);
        let label = if i == 2 { "下一章" } else { HINTS[i] };
        let tooltip = layout.hint(i, label).unwrap();
        let mut hint = Dib::new(&screen, tooltip.w, tooltip.h)?;
        paint::tooltip(&mut hint, layout.unit, label);
        y += layout.rect.h as u32 + 5;
        paste(
            &mut img,
            &hint,
            x + (layout.button(i).center().0 - tooltip.w / 2).max(0) as u32,
            y,
        );
        y += tooltip.h as u32 + 14;
    }
    if std::env::var_os("CHAMELEON_PREVIEW_BAR").is_some() {
        img.save("target/floatbar.png")?;
    }
    Ok(())
}

// Run only on a noninteractive Win32 desktop. Inject coordinates and pointer
// messages solely into our own test window, without moving the system cursor.
#[test]
#[ignore = "requires a dedicated noninteractive desktop"]
fn isolated_toolbar_session() -> Result<()> {
    assert!(std::env::var_os("CHAMELEON_BAR_DESKTOP").is_some());
    let src = Rect::new(120, 210, 500, 85);
    let image = RgbImage::from_pixel(src.w as _, src.h as _, Rgb([240, 240, 240]));
    let foreground = unsafe { GetForegroundWindow() };
    let mut s = Session::new(src, None, true, true)?;
    s.options.toolbar_on_hover = true;
    s.frame(&image, src, None, None, &[])?;
    s.tick_at(None)?;
    assert!(!s.view.visible);
    // A near miss must not activate a previously unseen hover-only region.
    s.tick_at(Some((src.x + src.w / 2, src.y - 1)))?;
    assert!(s.toolbar.as_ref().unwrap().last.is_none() && !s.view.visible);
    s.tick_at(Some((src.center().0, src.y + 1)))?;
    assert!(s.view.visible);
    let strip = s.toolbar.as_ref().unwrap().strip.hwnd;
    let layout = s.toolbar.as_ref().unwrap().last.unwrap().layout;
    assert_ne!(unsafe { IsWindowVisible(strip) }, 0);
    assert_eq!(
        unsafe { SendMessageW(strip, WM_MOUSEACTIVATE, 0, 0) },
        MA_NOACTIVATE as LRESULT
    );
    assert_eq!(unsafe { GetForegroundWindow() }, foreground);
    let left = layout.rect.x;
    let top = layout.rect.y;
    // Move slowly over every pixel of the gap, then stop over a button.
    let src_x = layout.rect.center().0.clamp(src.x, src.right() - 1);
    if !layout.vertical {
        let a = layout.rect.bottom().min(src.bottom());
        let b = layout.rect.y.max(src.y);
        for y in a..b {
            s.tick_at(Some((src_x, y)))?;
            assert!(s.view.visible && s.toolbar.as_ref().unwrap().strip.visible);
        }
    }
    let parked = Some(layout.rect.center());
    s.toolbar.as_mut().unwrap().idle.last_activity = Some(Instant::now() - Duration::from_secs(4));
    s.tick_at(parked)?;
    s.toolbar.as_mut().unwrap().idle.last_activity = Some(Instant::now() - Duration::from_secs(4));
    s.tick_at(parked)?;
    assert!(s.view.visible && s.toolbar.as_ref().unwrap().strip.visible);
    assert!(!layout.plain);
    assert_eq!(layout.items().count(), ACTIONS.len() - 4);
    assert_eq!(
        layout.items().last().map(|i| ACTIONS[i]),
        Some(Action::CloseReader)
    );
    for i in layout.items() {
        let expected = &ACTIONS[i];
        let (x, y) = layout.button(i).center();
        let cursor = Some((left + x, top + y));
        s.tick_at(cursor)?;
        assert!(s.view.visible, "entering toolbar button {i} hid the reader");
        let bar = s.toolbar.as_mut().unwrap();
        assert_eq!(bar.last.unwrap().hot, Some(i));
        bar.since = Instant::now() - Duration::from_secs(1);
        s.tick_at(cursor)?;
        let bar = s.toolbar.as_mut().unwrap();
        assert!(bar.tip.visible);
        for (input, expected_action) in [
            (WM_LBUTTONDOWN, None),
            (
                WM_LBUTTONUP,
                if i == 2 || layout.disabled(i) {
                    None
                } else {
                    Some(*expected)
                },
            ),
        ] {
            let mut msg = MSG::default();
            unsafe {
                SendMessageW(strip, input, 0, (x | y << 16) as _);
                assert_ne!(PeekMessageW(&mut msg, strip, DOWN, UP, PM_REMOVE), 0);
            }
            assert_eq!(bar.message(&msg), expected_action);
        }
        if i == 2 {
            assert_eq!(bar.mode, Strip::Books);
            bar.choose(0);
        }
        let mut stale = MSG::default();
        assert_eq!(
            unsafe { PeekMessageW(&mut stale, strip, CANCEL, CANCEL, PM_REMOVE) },
            0,
            "normal release must not cancel a subsequent rapid click"
        );
        assert_eq!(unsafe { GetForegroundWindow() }, foreground);
    }
    // Verify both adjacent actions on the actual native strip. Releasing
    // over the neighbouring icon must neither close nor raise the editor.
    let close = layout.items().last().unwrap();
    let editor = close - 1;
    let bar = s.toolbar.as_mut().unwrap();
    let mut press = |button: usize, message| {
        let (x, y) = layout.button(button).center();
        let mut msg = MSG::default();
        unsafe {
            SendMessageW(strip, message, 0, (x | y << 16) as _);
            assert_ne!(PeekMessageW(&mut msg, strip, DOWN, UP, PM_REMOVE), 0);
        }
        let response = bar.message(&msg);
        assert_eq!(unsafe { GetCapture() } == strip, message == WM_LBUTTONDOWN);
        response
    };
    for (start, end, expected) in [
        (close, editor, None),
        (editor, close, None),
        (editor, editor, Some(Action::Edit)),
        (close, close, Some(Action::CloseReader)),
    ] {
        assert_eq!(press(start, WM_LBUTTONDOWN), None);
        assert_eq!(press(end, WM_LBUTTONUP), expected);
        assert_eq!(unsafe { GetForegroundWindow() }, foreground);
    }
    // Exercise the actual secondary surfaces as well as the top-level bar.
    let bar = s.toolbar.as_mut().unwrap();
    assert_eq!(bar.choose(3), Some(Action::Hover));
    assert_eq!(bar.choose(4), Some(Action::Direct));
    assert_eq!(bar.choose(10), None);
    assert_eq!(bar.mode, Strip::Read);
    bar.choose(2);
    assert_eq!(bar.mode, Strip::Books);
    for (idx, a) in [
        Action::PrevChapter,
        Action::NextChapter,
        Action::Contents,
        Action::Find,
        Action::Library,
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(bar.choose(idx + 1), Some(a));
    }
    bar.choose(0);
    bar.set_chapters(Some((1, 3)));
    let mut l = layout;
    l.mode = Strip::Books;
    l.chapters = bar.chapters;
    assert!(l.disabled(1) && !l.disabled(2));
    l.chapters = Some((3, 3));
    assert!(!l.disabled(1) && l.disabled(2));
    // A real transfer of capture to a different HWND still cancels the
    // gesture. A WM_CANCELMODE while pressed must release capture too.
    for transfer in [true, false] {
        let bar = s.toolbar.as_mut().unwrap();
        let (x, y) = layout.button(1).center();
        let mut msg = MSG::default();
        unsafe {
            SendMessageW(strip, WM_LBUTTONDOWN, 0, (x | y << 16) as _);
            assert_ne!(PeekMessageW(&mut msg, strip, DOWN, DOWN, PM_REMOVE), 0);
            assert_eq!(bar.message(&msg), None);
            assert_eq!(bar.pressed, Some(1));
            assert_eq!(GetCapture(), strip);
            if transfer {
                SetCapture(bar.tip.hwnd);
            } else {
                SendMessageW(strip, WM_CANCELMODE, 0, 0);
            }
            assert_ne!(PeekMessageW(&mut msg, strip, CANCEL, CANCEL, PM_REMOVE), 0);
            assert_eq!(bar.message(&msg), None);
            assert_eq!(bar.pressed, None);
            assert_ne!(GetCapture(), strip);
            bar.tip.release();
            assert_eq!(PeekMessageW(&mut msg, strip, CANCEL, CANCEL, PM_REMOVE), 0);
        }
    }
    s.paused = true;
    s.tick_at(Some(src.center()))?;
    assert!(!s.view.visible);
    assert_ne!(unsafe { IsWindowVisible(strip) }, 0);
    s.paused = false;
    s.tick_at(Some(src.center()))?;
    assert!(s.view.visible);
    s.tick_at(Some((0, 0)))?;
    assert!(!s.view.visible);
    assert_eq!(unsafe { IsWindowVisible(strip) }, 0);
    s.options.toolbar_pinned = true;
    s.toolbar
        .as_mut()
        .unwrap()
        .set_progress(s.options, 10, false);
    s.tick_at(Some(src.center()))?;
    let pinned = s.toolbar.as_ref().unwrap().hit_rect().unwrap();
    s.tick_at(Some(pinned.center()))?;
    assert!(s.view.visible);
    s.tick_at(Some((0, 0)))?;
    assert!(!s.view.visible && s.toolbar.as_ref().unwrap().hit_rect().is_none());
    s.options.toolbar_pinned = false;
    s.toolbar
        .as_mut()
        .unwrap()
        .set_progress(s.options, 10, false);
    let narrow = Rect::new(420, 210, 16, 60);
    let bar = s.toolbar.as_mut().unwrap();
    assert!(bar.tick(narrow, Some(narrow.center()), false, true, false, true)?);
    let prev = bar.last.unwrap().layout;
    let side = (prev.rect.x + 26, narrow.y + 15);
    assert!(!bar.tick(narrow, Some(side), false, true, false, true)?);
    assert!(bar.strip.visible);
    assert!(bar.tick(narrow, Some(prev.rect.center()), false, true, false, true)?);
    bar.last_inside = Instant::now() - Duration::from_secs(1);
    assert!(!bar.tick(narrow, Some(side), false, true, false, true)?);
    assert!(!bar.strip.visible);
    drop(s);
    assert_eq!(unsafe { IsWindow(strip) }, 0);
    let mut s = Session::new(src, None, true, false)?;
    s.frame(&image, src, None, None, &[])?;
    s.tick_at(Some(src.center()))?;
    assert!(s.view.visible && s.toolbar.is_none());
    s.tick_at(Some((0, 0)))?;
    assert!(!s.view.visible);
    s.options.hover_delay_ms = 180;
    s.tick_at(Some(src.center()))?;
    assert!(!s.view.visible);
    s.hovering_since = Some(Instant::now() - Duration::from_millis(220));
    s.tick_at(Some(src.center()))?;
    assert!(s.view.visible);
    s.tick_at(Some((src.right(), src.center().1)))?;
    assert!(!s.view.visible && s.hovering_since.is_none());
    s.tick_at(Some(src.center()))?;
    assert!(!s.view.visible);
    Ok(())
}

#[test]
fn tools_use_the_best_edge_before_reducing_size_or_covering_text() {
    let portrait = Rect::new(-520, -200, 520, 1520);
    let narrow = Rect::new(-416, 200, 300, 310);
    let side = Layout::place(narrow, portrait, 192).unwrap();
    assert!(side.vertical && !side.inset && side.unit >= 64);
    let work = Rect::new(-400, 0, 900, 640);
    // Exactly 32 logical pixels fit between the padding and the top edge.
    let close = Rect::new(-400, 46, 900, 594);
    let top = Layout::place(close, work, 96).unwrap();
    assert!(!top.inset && !top.vertical && top.unit == 32);
    assert_eq!(top.rect.intersect(close).area(), 0);
    let full = Layout::place(work, work, 96).unwrap();
    assert!(full.inset && in_top_band(full.source, (-375, 4)));
    assert!(!in_top_band(full.source, (-385, 64)));
}

#[test]
fn quick_options_share_geometry_and_keep_legacy_sample_target() {
    let work = Rect::new(-2100, 0, 2100, 1400);
    for dpi in crate::desktop::labels::checks::DPIS {
        for rect in [
            Rect::new(-1800, 150, 550, 76),
            Rect::new(-1600, 0, 252, 1400),
        ] {
            let mut layout = Layout::place(rect, work, dpi as u32).unwrap();
            let b = layout.rect;
            let (x, y) = layout.button(10).center();
            assert_eq!(layout.hit(x, y).map(|i| ACTIONS[i]), Some(Action::Resample));
            let (x, y) = layout.button(14).center();
            assert_eq!(
                layout.hit(x, y).map(|i| ACTIONS[i]),
                Some(Action::CloseReader)
            );
            for mode in [Strip::Read, Strip::Books] {
                layout.mode = mode;
                assert_eq!(mode.weights().iter().sum::<i32>(), UNITS * 2);
                let area = Rect::new(0, 0, b.w, b.h);
                for i in 0..mode.weights().len() {
                    let button = layout.button(i);
                    assert_eq!(button.intersect(area), button);
                    for j in 0..i {
                        assert_eq!(button.intersect(layout.button(j)).area(), 0)
                    }
                }
            }
            layout.mode = Strip::Read;
            for value in [20u8, 25, 75, 95, 100] {
                layout.sync(super::super::Reading {
                    opacity: value,
                    ..Default::default()
                });
                assert_eq!(
                    (layout.disabled(7), layout.disabled(8), layout.disabled(9)),
                    (value == 20, value == 100, value == 100)
                );
            }
        }
    }
}

#[test]
#[ignore = "only tools/bar_check.py on a private desktop"]
fn isolated_toolbar_discovery_pin_and_quick_options() -> Result<()> {
    assert!(std::env::var_os("CHAMELEON_BAR_DESKTOP").is_some());
    assert!(!crate::desktop::privacy::input_desktop());
    let fg = unsafe { GetForegroundWindow() };
    let src = Rect::new(122, 236, 554, 120);
    let away = Some((0, 0));
    let inside = Some(src.center());
    let top = Some((src.center().0, src.y + 11));
    let mut bar = Toolbar::new()?;
    bar.plain = true;
    let mut read = super::super::Reading {
        wheel: true,
        opacity: 75,
        toolbar_pinned: false,
        toolbar_on_hover: true,
        ..Default::default()
    };
    bar.set_progress(read, 55, false);
    bar.gated_tick(src, None, false, false, true, false)?;
    assert!(bar.strip.visible);
    bar.gated_tick(src, away, false, false, true, false)?;
    assert!(bar.strip.visible);
    assert_eq!(bar.hit_rect().unwrap().intersect(src).area(), 0);
    bar.entered = Some(Instant::now() - Duration::from_secs(3));
    bar.idle.last_activity = bar.entered;
    bar.gated_tick(src, away, false, false, true, false)?;
    assert!(!bar.strip.visible);
    bar.gated_tick(src, inside, false, false, true, false)?;
    assert!(!bar.strip.visible);
    // A quick click can be entirely between two cursor samples. The native
    // route notifies the bar even if the host covers it with a context menu.
    bar.secondary_press();
    bar.obscured();
    bar.hide();
    bar.idle.last_activity = bar.entered;
    bar.gated_tick(src, inside, false, false, true, false)?;
    assert!(bar.strip.visible);
    bar.secondary_press();
    bar.obscured();
    bar.leave(inside);
    bar.hide();
    bar.gated_tick(src, inside, false, false, true, false)?;
    assert!(!bar.strip.visible);
    bar.gated_tick(src, inside, false, false, true, true)?;
    assert!(bar.strip.visible);
    bar.gated_tick(src, top, false, false, true, false)?;
    bar.idle.last_activity = bar.entered;
    bar.gated_tick(src, top, false, false, true, false)?;
    assert!(!bar.strip.visible && !bar.tip.visible);
    bar.gated_tick(src, inside, false, false, true, false)?;
    assert!(!bar.strip.visible);
    for automatic in [true, false] {
        read.toolbar_on_hover = automatic;
        bar.set_progress(read, 55, false);
        bar.gated_tick(src, top, false, false, automatic, false)?;
        assert_eq!(bar.strip.visible, automatic);
        if !automatic {
            bar.gated_tick(src, inside, false, false, false, true)?;
        }
        let original = bar.hit_rect().unwrap();
        let click = |bar: &mut Toolbar, i: usize| {
            let target = bar.last.unwrap().layout.button(i);
            let (x, y) = target.center();
            let mut msg = MSG {
                hwnd: bar.strip.hwnd,
                message: DOWN,
                lParam: ((y << 16) | x) as _,
                ..Default::default()
            };
            assert_eq!(bar.message(&msg), None);
            msg.message = UP;
            bar.message(&msg)
        };
        assert_eq!(click(&mut bar, 11), Some(Action::PinToolbar));
        read.toolbar_pinned = true;
        bar.set_progress(read, 55, false);
        bar.idle.last_activity = bar.entered;
        bar.gated_tick(src, away, false, false, automatic, false)?;
        assert_eq!(bar.hit_rect(), Some(original));
        assert!(bar.last.unwrap().layout.pinned);
        for (i, pick) in [
            (5, Action::CycleStep),
            (6, Action::Wheel),
            (7, Action::OpacityDown),
            (8, Action::OpacityReset),
            (9, Action::OpacityUp),
            (12, Action::Settings),
        ] {
            assert_eq!(click(&mut bar, i), Some(pick));
            assert_eq!(bar.mode, Strip::Read);
        }
        assert_eq!(click(&mut bar, 10), Some(Action::Resample));
        assert_eq!(click(&mut bar, 4), None);
        assert_eq!(bar.mode, Strip::Type);
        bar.gated_tick(src, away, false, false, automatic, false)?;
        for i in 1..=5 {
            let forward = !bar.last.unwrap().layout.vertical;
            assert_eq!(
                click(&mut bar, i),
                Some(Action::Adjust(i as u8 - 1, forward))
            );
        }
        assert_eq!(click(&mut bar, 0), None);
        bar.gated_tick(src, away, false, false, automatic, false)?;
        let b = bar.last.unwrap().layout.button(8);
        let (x, y) = b.shifted(original.x, original.y).center();
        let mut wheel = MSG {
            hwnd: bar.strip.hwnd,
            message: ROLL,
            wParam: 120 << 16,
            lParam: ((y << 16) | (x & 0xffff)) as isize,
            ..Default::default()
        };
        assert_eq!(bar.message(&wheel), Some(Action::OpacityUp));
        wheel.wParam = ((-120i16) as u16 as usize) << 16;
        assert_eq!(bar.message(&wheel), Some(Action::OpacityDown));
        wheel.lParam = 0;
        assert_eq!(bar.message(&wheel), None);
        assert_eq!(click(&mut bar, 0), Some(Action::Previous));
        bar.gated_tick(src, away, false, false, automatic, false)?;
        assert_eq!(click(&mut bar, 11), Some(Action::PinToolbar));
        read.toolbar_pinned = false;
        bar.set_progress(read, 55, false);
        bar.gated_tick(src, away, false, false, automatic, false)?;
        assert!(!bar.strip.visible);
        bar.gated_tick(src, top, false, false, automatic, false)?;
        assert_eq!(bar.strip.visible, automatic);
        bar.hide();
    }
    assert_eq!(unsafe { GetForegroundWindow() }, fg);
    Ok(())
}

#[test]
fn reading_menus_keep_their_anchor_and_actions() {
    let mut layout = Layout::place(
        Rect::new(200, 205, 435, 180),
        Rect::new(0, 0, 1280, 720),
        120,
    )
    .unwrap();
    for mode in [Strip::Read, Strip::Books] {
        layout.mode = mode;
        for i in 0..mode.weights().len() {
            let (x, y) = layout.button(i).center();
            assert_eq!(layout.hit(x, y), Some(i));
            assert!(layout.rect.contains(x + layout.rect.x, y + layout.rect.y));
        }
    }
    assert!(
        !ACTIONS
            .iter()
            .any(|a| matches!(a, Action::Toggle | Action::Compare | Action::Refresh))
    );
    assert!(!ACTIONS.contains(&Action::Reattach));
    assert!(ACTIONS.contains(&Action::Resample) && ACTIONS.contains(&Action::Hover));
}

#[test]
fn native_ui_toolbar_targets_and_opacity_limits() {
    use crate::desktop::labels::checks::DPIS;
    let mut targets = 0usize;
    let work = Rect::new(-2560, -200, 2560, 1440);
    for dpi in DPIS {
        for (vertical, source) in [
            (false, Rect::new(-1450, 300, 700, 200)),
            (true, Rect::new(-1450, -200, 700, 1440)),
        ] {
            for plain in [false, true] {
                let mut layout = Layout::place_for(source, work, dpi as u32, plain).unwrap();
                assert_eq!(layout.vertical, vertical);
                for mode in [Strip::Read, Strip::Books, Strip::Type] {
                    if mode == Strip::Type && !plain {
                        continue;
                    }
                    layout.mode = mode;
                    for i in layout.items() {
                        let b = layout.button(i);
                        targets += 1;
                        for x in [b.x, b.center().0, b.right() - 1] {
                            for y in [b.y, b.center().1, b.bottom() - 1] {
                                assert_eq!(layout.hit(x, y), Some(i));
                            }
                        }
                        assert_ne!(layout.hit(b.right(), b.y), Some(i));
                        assert_ne!(layout.hit(b.x, b.bottom()), Some(i));
                        let hint = layout.hint(i, "翻页与不透明度").unwrap();
                        assert_eq!(hint.intersect(layout.rect).area(), 0);
                        assert_eq!(hint.intersect(work), hint);
                    }
                }
                if !plain {
                    layout.mode = Strip::Read;
                    assert!(layout.items().all(|i| !(7..=10).contains(&i)));
                    continue;
                }
                layout.mode = Strip::Read;
                layout.opacity = 20;
                assert!(layout.disabled(7) && !layout.disabled(9));
                layout.opacity = 100;
                assert!(layout.disabled(9) && !layout.disabled(7));
            }
        }
    }
    if let Some(out) = std::env::var_os("CHAMELEON_NATIVE_UI") {
        let dir = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("verified-targets.txt"), targets.to_string()).unwrap();
    }
}

#[test]
fn native_palette_reading_controls_in_both_orientations() -> Result<()> {
    use crate::desktop::{
        chrome,
        labels::checks::{DPIS, save},
    };
    let work = Rect::new(-2560, -200, 2560, 1440);
    for (level, theme) in [(26, "night"), (248, "day")] {
        chrome::set_dark(level < 124);
        let tone = chrome::current();
        for dpi in DPIS {
            for (axis, source) in [
                ("side", Rect::new(-1450, -200, 700, 1440)),
                ("row", Rect::new(-1450, 300, 700, 200)),
            ] {
                let mut layout = Layout::place(source, work, dpi as u32).unwrap();
                layout.opacity = 85;
                layout.pinned = true;
                let r = Rect::new(0, 0, layout.rect.w, layout.rect.h);
                let mut dib = Dib::compatible(null_mut(), r.w, r.h)?;
                for (which, mode) in [("read", Strip::Read), ("books", Strip::Books)] {
                    layout.mode = mode;
                    paint::toolbar(&mut dib, layout, None, None, false, [true, true, false]);
                    assert_eq!(dib.pixels()[0], 0);
                    for i in 0..mode.weights().len() {
                        let b = layout.button(i);
                        assert!(b.w >= 32 * dpi / 96 && b.h >= 32 * dpi / 96);
                        let visible = (b.y..b.bottom()).any(|y| {
                            (b.x..b.right()).any(|x| {
                                let p = dib.pixels()[(y * r.w + x) as usize];
                                p & 0xffffff != tone.paper
                            })
                        });
                        assert!(visible, "blank button {i} in {mode:?} {axis} {dpi} dpi");
                    }
                    save(&dib, r, &format!("bar-{theme}-{axis}-{which}"), dpi, true);
                }
            }
        }
    }
    Ok(())
}

#[test]
fn native_ui_option_changes_and_initial_state() {
    let mut previous = None;
    assert_eq!(wheel_notice(&mut previous, true), None);
    assert_eq!(wheel_notice(&mut previous, true), None);
    assert_eq!(wheel_notice(&mut previous, false), Some("滚轮已停"));
    assert_eq!(wheel_notice(&mut previous, false), None);
    assert_eq!(wheel_notice(&mut previous, true), Some("滚轮已开启"));
    let mut layout = Layout::place(
        Rect::new(300, 300, 400, 200),
        Rect::new(0, 0, 1200, 800),
        120,
    )
    .unwrap();
    let reading = super::super::Reading {
        opacity: 75,
        wheel: true,
        ..Default::default()
    };
    layout.sync(reading);
    assert!(layout.wheel);
    assert_eq!(layout.opacity, 75);
    let old = layout;
    layout.sync(reading);
    assert_eq!(layout, old);
}

#[test]
#[ignore = "offscreen reader toolbars, optional CHAMELEON_NATIVE_UI output"]
fn native_ui_preview_toolbar() -> Result<()> {
    use crate::desktop::labels::checks::{DPIS, save};
    let work = Rect::new(0, 0, 2560, 1440);
    for dpi in DPIS {
        let mut layout = Layout::place(Rect::new(800, 600, 900, 360), work, dpi as u32).unwrap();
        for (mode, name, i) in [
            (Strip::Read, "toolbar-read", 11),
            (Strip::Type, "toolbar-fonts", 2),
            (Strip::Read, "toolbar-opacity", 8),
            (Strip::Books, "toolbar-books", 4),
        ] {
            layout = Layout::place_for(
                Rect::new(800, 600, 900, 360),
                work,
                dpi as u32,
                name != "toolbar-read",
            )
            .unwrap();
            layout.opacity = 85;
            layout.pinned = true;
            layout.preview = TypePreview {
                family: ['微', '软', '雅', '黑', '\0', '\0', '\0', '\0'],
                values: [160, 400, 5, 8],
                score: Some((986, true)),
            };
            layout.mode = mode;
            let rect = Rect::new(0, 0, layout.rect.w, layout.rect.h);
            let mut dib = Dib::compatible(null_mut(), rect.w, rect.h)?;
            paint::toolbar(&mut dib, layout, Some(i), None, false, [false; 3]);
            save(&dib, rect, name, dpi, true);
        }
        let title = "滚轮调整不透明度";
        let rect = layout.hint(2, title).unwrap();
        let mut dib = Dib::compatible(null_mut(), rect.w, rect.h)?;
        paint::tooltip(&mut dib, layout.unit, title);
        save(
            &dib,
            Rect::new(0, 0, rect.w, rect.h),
            "toolbar-hint",
            dpi,
            true,
        );
    }
    Ok(())
}
