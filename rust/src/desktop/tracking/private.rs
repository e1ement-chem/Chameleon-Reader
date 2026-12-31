//! Fixture backend compiled only into libtest. No desktop pixels, global
//! input or activation are used. The runner supplies a named private desktop
//! and an allowlist of windows displaying only self-authored test material.
use super::{screen, window};
use crate::desktop::{Anchor, Dib, Rect, checked, pid};
use anyhow::{Context, Result, ensure};
use std::{
    ffi::c_void,
    fs,
    ptr::null_mut,
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};
use windows_sys::Win32::{
    Foundation::{ERROR_INVALID_HANDLE, GetLastError, HWND, SetLastError},
    Graphics::Gdi::*,
    System::Threading::GetCurrentThreadId,
    UI::WindowsAndMessaging::*,
};
#[derive(serde::Deserialize)]
pub(crate) struct Host {
    pub hwnd: isize,
    pub client: isize,
    pub pid: u32,
    pub edge: bool,
}
#[derive(serde::Deserialize)]
pub(crate) struct Plan {
    pub hosts: Vec<Host>,
    pub origin: Rect,
    pub steps: usize,
}
static PLAN: OnceLock<Plan> = OnceLock::new();
pub(crate) static REQUESTS: AtomicUsize = AtomicUsize::new(0);
pub(crate) static READS: AtomicUsize = AtomicUsize::new(0);
pub(crate) static SHOWS: AtomicUsize = AtomicUsize::new(0);
pub(crate) static HIDES: AtomicUsize = AtomicUsize::new(0);
pub(crate) static COVERED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
pub(crate) fn can_follow(owner: Anchor) -> bool {
    !COVERED.load(Ordering::Acquire) && is_fixture(owner)
}
pub(crate) static HOLD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub(crate) static PAINTS: AtomicUsize = AtomicUsize::new(0);
pub(crate) static POINTER: std::sync::Mutex<(i32, i32)> = std::sync::Mutex::new((-30000, -30000));
pub(crate) fn pointer() -> Option<(i32, i32)> {
    PLAN.get().map(|_| *POINTER.lock().unwrap())
}

fn isolated() -> Result<String> {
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
    let name = std::env::var("CHAMELEON_ATTACH_TEST")?;
    ensure!(name.starts_with("ChameleonAttachTest") && name.len() > 45);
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
        String::from_utf16(&actual[..n])? == name && fs::read_to_string("session.txt")? == name
    );
    Ok(name)
}
pub(crate) fn load() -> Result<&'static Plan> {
    isolated()?;
    let plan = serde_json::from_slice(&fs::read("plan.json")?)?;
    ensure!(PLAN.set(plan).is_ok());
    Ok(PLAN.get().unwrap())
}
pub(crate) fn is_fixture(owner: Anchor) -> bool {
    PLAN.get().is_some_and(|p| {
        p.hosts
            .iter()
            .any(|h| owner.pid == h.pid && owner.hwnd == h.hwnd)
    })
}

fn read(host: &Host, crop: Option<(Rect, Anchor)>) -> Result<(Rect, Dib)> {
    READS.fetch_add(1, Ordering::Relaxed);
    let name = isolated()?;
    let h = host.hwnd as HWND;
    ensure!(pid(h) == host.pid && host.pid != 0 && host.pid != std::process::id());
    let mut title = [0u16; 160];
    let mut class = [0u16; 80];
    let n = unsafe { GetWindowTextW(h, title.as_mut_ptr(), 160) };
    let m = unsafe { GetClassNameW(h, class.as_mut_ptr(), 80) };
    ensure!(n > 0 && m > 0 && String::from_utf16(&title[..n as usize])?.starts_with(&name));
    ensure!(
        String::from_utf16(&class[..m as usize])?
            == if host.edge {
                "Chrome_WidgetWin_1"
            } else {
                "ChameleonPrivatePanel"
            }
    );
    let pane = host.client as HWND;
    ensure!(
        pid(pane) == host.pid
            && unsafe { GetAncestor(pane, GA_ROOT) == h && IsWindowVisible(pane) != 0 }
    );
    let client = window::client(pane).context("no test client")?;
    // During a motion check the reader's live toolbar can occupy another
    // part of this fixture. Validate and read only the requested DC crop.
    // Edge's private PrintWindow fallback requires the whole test page.
    let r = crop.map(|p| p.0).filter(|_| !host.edge).unwrap_or(client);
    ensure!(r.intersect(client) == r);
    ensure!(screen::ordinary(h) && r.area() <= 3_000_000);
    // During a motion sample the non-activating input surface deliberately
    // wins WindowFromPoint. Reuse the production visibility check for this
    // already-bound fixture. A new search still requires normal hit testing.
    let a = match crop {
        Some((_, owner)) => owner,
        None => screen::owner_at(r).context("test host is not fully visible")?,
    };
    ensure!(a.hwnd == host.hwnd && a.pid == host.pid);
    let visible = || {
        if crop.is_some() {
            window::visible(Some(a), r) == Some(r)
        } else {
            screen::still_visible(r, a)
        }
    };
    ensure!(visible());
    let dc = unsafe { GetDC(pane) };
    ensure!(!dc.is_null());
    let result = (|| -> Result<Dib> {
        let dib = Dib::compatible(dc, r.w, r.h)?;
        unsafe {
            SetLastError(0);
            if BitBlt(
                dib.dc,
                0,
                0,
                r.w,
                r.h,
                dc,
                r.x - client.x,
                r.y - client.y,
                SRCCOPY,
            ) == 0
            {
                let code = GetLastError();
                ensure!(
                    host.edge && code == ERROR_INVALID_HANDLE && visible(),
                    "private client unavailable: {code}"
                );
                // Inactive desktops do not supply a composited desktop DC.
                // This test-only stand-in is restricted to our visible Edge
                // page. Production never sends a repaint to another app.
                #[link(name = "user32")]
                unsafe extern "system" {
                    fn PrintWindow(h: HWND, dc: HDC, flags: u32) -> i32;
                }
                ensure!(PrintWindow(pane, dib.dc, 1 | PW_RENDERFULLCONTENT) != 0);
                PAINTS.fetch_add(1, Ordering::Relaxed);
            }
            checked(GdiFlush(), "private GDI flush")?;
        }
        Ok(dib)
    })();
    unsafe {
        ReleaseDC(pane, dc);
    }
    ensure!(visible());
    Ok((r, result?))
}
pub(super) fn compose(bounds: Rect, out: &Dib) -> Result<()> {
    isolated()?;
    REQUESTS.fetch_add(1, Ordering::Relaxed);
    for host in &PLAN.get().context("not a test fixture")?.hosts {
        if unsafe { IsWindowVisible(host.hwnd as HWND) } == 0 {
            continue;
        }
        let (area, source) = read(host, None)?;
        checked(
            unsafe {
                BitBlt(
                    out.dc,
                    area.x - bounds.x,
                    area.y - bounds.y,
                    area.w,
                    area.h,
                    source.dc,
                    0,
                    0,
                    SRCCOPY,
                )
            },
            "test client copy",
        )?;
    }
    checked(unsafe { GdiFlush() }, "test client flush")
}
pub(crate) fn crop(owner: Anchor, rect: Rect) -> Result<Dib> {
    let host = PLAN
        .get()
        .context("no test plan")?
        .hosts
        .iter()
        .find(|h| h.hwnd == owner.hwnd && h.pid == owner.pid)
        .context("unapproved test target")?;
    let (area, image) = read(host, Some((rect, owner)))?;
    ensure!(rect.intersect(area) == rect);
    if area == rect {
        return Ok(image);
    }
    let mut crop = Dib::compatible(null_mut(), rect.w, rect.h)?;
    crop.set_rgb(&image.crop(rect.shifted(-area.x, -area.y))?, None)?;
    Ok(crop)
}
