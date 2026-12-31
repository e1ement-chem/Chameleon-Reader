//! An inactive Win32 desktop with our own receiving window. No SendInput
//! or user-level events. The hook is registered there only, then released.
use super::super::{Presentation, Session, pointer};
use super::*;
use anyhow::{Result, ensure};
use image::{Rgb, RgbImage};
use serde_json::json;
use std::{
    ffi::c_void,
    fs,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
        UI::Input::KeyboardAndMouse::{GetCapture, GetFocus},
    },
    core::w,
};
fn isolation() -> Result<()> {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetThreadDesktop(id: u32) -> *mut c_void;
        fn GetUserObjectInformationW(
            h: *mut c_void,
            index: i32,
            info: *mut c_void,
            bytes: u32,
            written: *mut u32,
        ) -> i32;
    }
    let token = std::env::var("CHAMELEON_WHEEL_DESKTOP")?;
    ensure!(token.starts_with("ChameleonWheelTest") && token.len() > 40);
    let mut actual = [0u16; 256];
    unsafe {
        let h = GetThreadDesktop(GetCurrentThreadId());
        ensure!(
            !h.is_null()
                && GetUserObjectInformationW(h, 2, actual.as_mut_ptr().cast(), 512, null_mut())
                    != 0
        );
    }
    let n = actual.iter().position(|&c| c == 0).unwrap_or(actual.len());
    ensure!(
        String::from_utf16(&actual[..n])? == token && fs::read_to_string("session.txt")? == token
    );
    Ok(())
}

type Point = (i32, i32);
fn packed(p: Point) -> LPARAM {
    (p.0 as u16 as isize) | ((p.1 as u16 as isize) << 16)
}
fn wheel(delta: i16) -> WPARAM {
    (delta as u16 as usize) << 16
}
fn hit(p: Point) -> HWND {
    unsafe { WindowFromPoint(POINT { x: p.0, y: p.1 }) }
}
fn host() -> Result<HWND> {
    unsafe {
        let class = WNDCLASSW {
            lpfnWndProc: Some(DefWindowProcW),
            hInstance: GetModuleHandleW(null()),
            lpszClassName: w!("Chameleon.TestWheelHost"),
            ..Default::default()
        };
        ensure!(RegisterClassW(&class) != 0);
        let h = CreateWindowExW(
            WS_EX_NOACTIVATE,
            class.lpszClassName,
            w!("Synthetic sample"),
            WS_VISIBLE | WS_POPUP,
            60,
            80,
            805,
            518,
            null_mut(),
            null_mut(),
            class.hInstance,
            null(),
        );
        ensure!(!h.is_null());
        Ok(h)
    }
}
fn image() -> RgbImage {
    RgbImage::from_fn(526, 126, |x, y| {
        if x % 17 == 0 && y % 15 < 7 {
            Rgb([56, 87, 122])
        } else {
            Rgb([254; 3])
        }
    })
}
#[test]
fn only_the_visible_foreground_region_can_consume_vertical_scroll() {
    let area = Rect::new(-540, 80, 430, 150);
    let t = route::Target {
        area,
        owner: 9,
        controls: Some(Rect::new(-505, 92, 150, 42)),
        input: 17,
        watch_host: false,
        turn: true,
    };
    let p = POINT { x: -510, y: 180 };
    assert!(t.accepts(p, 9, 17, false));
    for (fg, hit, modifier) in [
        (9, 17, true),
        (9, 9, false),
        (0, 0, false),
        (8, 17, false),
        (9, 8, false),
        (8, 8, false),
    ] {
        assert!(!t.accepts(p, fg, hit, modifier));
    }
    assert!(!t.accepts(POINT { x: -501, y: 100 }, 9, 17, false));
    for point in [
        POINT { x: -541, y: 160 },
        POINT { x: -500, y: 79 },
        POINT { x: -110, y: 170 },
        POINT { x: -500, y: 230 },
    ] {
        assert!(!t.accepts(point, 9, 17, false));
    }
}
#[test]
fn old_wheel_epoch_cannot_turn_a_hidden_or_replaced_page() {
    let mut route = Wheel::default();
    let area = Rect::new(1, 2, 300, 50);
    let first = route.simulate(area);
    assert!(route.message(wheel(60), first).is_none());
    route.hide();
    assert!(route.message(wheel(120), first).is_none());
    let next = route.simulate(area);
    assert_ne!(first, next);
    assert!(route.message(wheel(120), first).is_none());
    assert!(route.message(wheel(60), next).is_none());
    assert_eq!(route.message(wheel(60), next), Some((Action::WheelUp, 1)));
    assert_eq!(
        route.message(wheel(-241), next),
        Some((Action::WheelDown, 2))
    );
    assert!(route.message(wheel(-120) | 8, next).is_none());
}

#[test]
#[ignore = "private test desktop via tools/wheel_check.py"]
fn isolated_wheel_delivery() -> Result<()> {
    isolation()?;
    crate::desktop::dpi_aware();
    let host = host()?;
    let focus = unsafe { GetFocus() };
    let area = Rect::new(180, 224, 526, 126);
    let inside = area.center();
    let before = hit(inside);
    ensure!(before == host);
    let mut session = Session::new(area, None, false, true)?;
    let mut reading = Presentation::default();
    reading.reading.wheel = true;
    // This covers the optional Alt-only mode separately from default discovery.
    reading.reading.toolbar_pinned = false;
    reading.reading.toolbar_on_hover = false;
    reading.reading.watch_region = false;
    session.configure(&mut reading)?;
    let source = image();
    let mut text = source.clone();
    text.put_pixel(34, 30, Rgb([0; 3]));
    let preserved = Rect::new(40, 40, 70, 20);
    session.frame(&text, area, None, Some(&source), &[preserved])?;
    session.tick_at(Some(inside))?;
    ensure!(session.view.visible);
    ensure!(
        session
            .toolbar
            .as_ref()
            .is_some_and(|bar| bar.hit_rect().is_none())
    );
    let style = unsafe { GetWindowLongPtrW(session.view.hwnd, GWL_EXSTYLE) } as u32;
    ensure!(style & WS_EX_TRANSPARENT != 0 && style & WS_EX_NOACTIVATE != 0);
    let input = session.input.hwnd;
    let flags = unsafe { GetWindowLongPtrW(input, GWL_EXSTYLE) } as u32;
    ensure!(flags & WS_EX_NOREDIRECTIONBITMAP != 0 && flags & WS_EX_NOACTIVATE != 0);
    ensure!(flags & (WS_EX_TRANSPARENT | WS_EX_LAYERED) == 0);
    ensure!(unsafe { SendMessageW(input, WM_MOUSEACTIVATE, 0, 0) } == MA_NOACTIVATE as isize);
    for p in [
        inside,
        (area.x + 34, area.y + 30),
        (area.x + 84, area.y + 70),
        (area.x, area.y),
        (area.right() - 1, area.bottom() - 1),
    ] {
        let t = hit(p);
        ensure!(
            t == input,
            "missed reading hit at {p:?}: {t:?} != {input:?}"
        );
        ensure!(unsafe { SendMessageW(t, WM_NCHITTEST, 0, packed(p)) } == HTCLIENT as isize);
    }
    for p in [
        (area.x - 1, area.y + 1),
        (area.x + 1, area.bottom()),
        (area.right(), area.y),
        preserved.shifted(area.x, area.y).center(),
    ] {
        ensure!(
            hit(p) == host,
            "intercepted a preserved or outside hit at {p:?}"
        );
    }
    let clipped = Rect::new(area.x + 80, area.y, 205, area.h);
    let gap = Rect::new(0, 80, area.w, 12);
    session.input.regions(vec![
        Rect::new(10, 0, 90, area.h),
        Rect::new(120, 0, 210, area.h),
    ]);
    session
        .input
        .show(session.view.hwnd, area, clipped, Some(gap))?;
    for (x, y, expected) in [
        (79, 30, host),
        (80, 30, input),
        (105, 30, host),
        (120, 30, input),
        (256, 79, input),
        (256, 80, host),
        (256, 92, input),
        (285, 90, host),
    ] {
        ensure!(
            hit((area.x + x, area.y + y)) == expected,
            "wrong zone at {x},{y}"
        );
    }
    session.input.regions(Vec::new());
    session.tick_at(Some(inside))?;
    route::private_callback(area, host as isize, input as isize)?;
    let installed = route::private_pump_test(area)?;
    ensure!(installed, "the isolated wheel hook was not acknowledged");
    let local = packed((inside.0 - area.x, inside.1 - area.y));
    for (down, double, up, key, result) in [
        (WM_LBUTTONDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONUP, 0, 0),
        (WM_RBUTTONDOWN, WM_RBUTTONDBLCLK, WM_RBUTTONUP, 0, 0),
        (WM_MBUTTONDOWN, WM_MBUTTONDBLCLK, WM_MBUTTONUP, 0, 0),
        (WM_XBUTTONDOWN, WM_XBUTTONDBLCLK, WM_XBUTTONUP, 1 << 16, 1),
        (WM_XBUTTONDOWN, WM_XBUTTONDBLCLK, WM_XBUTTONUP, 2 << 16, 1),
    ] {
        for event in [down, double] {
            unsafe {
                ensure!(SendMessageW(input, event, key, local) == result);
                ensure!(GetCapture() == input, "missing capture for {event}");
                SendMessageW(input, WM_MOUSEMOVE, key, packed((-2, area.h + 20)));
                ensure!(SendMessageW(input, up, key, local) == result);
                ensure!(GetCapture().is_null());
            }
        }
    }
    let reveal = |msg: &mut MSG| unsafe {
        PeekMessageW(msg, input, pointer::REVEAL, pointer::REVEAL, PM_REMOVE) != 0
    };
    let mut press = MSG::default();
    ensure!(reveal(&mut press) && reveal(&mut press) && !reveal(&mut press));
    ensure!(unsafe { SendMessageW(input, WM_APPCOMMAND, 0, 0) } == 1);
    let mut delta = MSG {
        hwnd: input,
        message: WM_MOUSEWHEEL,
        wParam: wheel(-120),
        lParam: packed(inside),
        ..Default::default()
    };
    ensure!(session.local_input(&delta) == Some((Action::WheelDown, 1)));
    delta.wParam |= 8;
    ensure!(session.local_input(&delta).is_none());
    ensure!(unsafe { GetFocus() } == focus);
    let serial = session.wheel.simulate(area);
    ensure!(session.wheel.message(wheel(65), serial).is_none());
    ensure!(session.wheel.message(wheel(55), serial) == Some((Action::WheelUp, 1)));
    unsafe {
        SendMessageW(input, WM_LBUTTONDOWN, 1, local);
    }
    session.boss = true;
    session.tick_at(Some(inside))?;
    ensure!(!session.view.visible && session.wheel.message(wheel(-120), serial).is_none());
    ensure!(hit(inside) == host && unsafe { GetCapture() }.is_null());
    session.boss = false;
    session.paused = true;
    session.tick_at(Some(inside))?;
    ensure!(hit(inside) == host);
    session.paused = false;
    session.compare = true;
    session.tick_at(Some(inside))?;
    ensure!(hit(inside) == host);
    session.compare = false;
    session.hover_only = true;
    session.tick_at(Some((area.right() + 2, area.y)))?;
    ensure!(!session.view.visible && hit(inside) == host);
    session.tick_at(Some(inside))?;
    ensure!(session.view.visible && hit(inside) == input);
    let bar = session.toolbar.as_mut().unwrap();
    bar.gated_tick(area, Some(inside), false, true, false, true)?;
    let rect = bar.hit_rect().unwrap();
    bar.gated_tick(area, Some(rect.center()), false, true, false, false)?;
    ensure!(bar.hit_rect().is_some());
    bar.gated_tick(area, Some(inside), false, true, false, false)?;
    ensure!(bar.hit_rect().is_none());
    session.options.wheel = false;
    session.options.toolbar_on_hover = true;
    unsafe {
        SendMessageW(input, WM_RBUTTONDOWN, 2, local);
        SendMessageW(input, WM_RBUTTONUP, 0, local);
    }
    ensure!(reveal(&mut press));
    session.local_input(&press);
    session.tick_at(Some(inside))?;
    let controls = session
        .toolbar
        .as_ref()
        .unwrap()
        .hit_rect()
        .expect("right-click reveal");
    ensure!(hit(controls.center()) != input && hit(controls.center()) != host);
    ensure!(unsafe { GetFocus() } == focus);
    drop(session);
    ensure!(hit(inside) == host);
    ensure!(unsafe { DestroyWindow(host) } != 0);
    fs::write("wheel.json",json!({
        "version":env!("CARGO_PKG_VERSION"),"ok":true,
        "callback_filter_verified":true,"pointer_captured":true,"cutout_passthrough":true,
        "secondary_reveal":true,"unchanged_focus":true,"hook_registered":installed,"hook_removed":true,
        "modifier_guard":true,"inactive_after_boss":true,"alt_only_reveal":true,
        "synthetic_deltas":true
    }).to_string())?;
    Ok(())
}
