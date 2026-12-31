//! Geometry-only snapshot of the visible z order. No window titles, process
//! paths, document content, accessibility trees or input hooks are needed.
use super::*;
use windows_sys::Win32::{
    Foundation::RECT,
    Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
};

#[derive(Debug, Clone)]
pub(super) struct Window {
    pub area: Rect,
    pub children: Vec<Rect>,
}

fn visible(h: HWND) -> bool {
    // SAFETY: all HWNDs come from the system enumerators below. If one
    // disappears during the snapshot, the Win32 calls simply report failure.
    unsafe {
        IsWindowVisible(h) != 0
            && IsIconic(h) == 0
            && (GetWindowLongPtrW(h, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT) == 0
    }
}
fn frame(h: HWND) -> Option<Rect> {
    let mut cloaked = 0u32;
    let mut r = RECT::default();
    unsafe {
        // These DWM attributes avoid invisible resize frames and windows
        // parked on another virtual desktop.
        if DwmGetWindowAttribute(
            h,
            DWMWA_CLOAKED as _,
            (&mut cloaked as *mut u32).cast(),
            size_of::<u32>() as _,
        ) >= 0
            && cloaked != 0
        {
            return None;
        }
        if DwmGetWindowAttribute(
            h,
            DWMWA_EXTENDED_FRAME_BOUNDS as _,
            (&mut r as *mut RECT).cast(),
            size_of::<RECT>() as _,
        ) >= 0
            && r.right > r.left
            && r.bottom > r.top
        {
            return Some(Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top));
        }
    }
    super::super::window_rect(h)
}

struct Children {
    clip: Rect,
    rects: Vec<Rect>,
    visited: usize,
}
unsafe extern "system" fn child(h: HWND, p: LPARAM) -> i32 {
    // SAFETY: EnumChildWindows calls the callback synchronously with our
    // original pointer. No reference to it survives the call.
    let s = unsafe { &mut *(p as *mut Children) };
    s.visited += 1;
    if visible(h)
        && let Some(r) = super::super::window_rect(h)
    {
        let r = r.intersect(s.clip);
        if r.w >= 20 && r.h >= 12 && r != s.clip {
            s.rects.push(r);
        }
    }
    i32::from(s.visited < 256)
}

struct Snapshot {
    desktop: Rect,
    windows: Vec<Window>,
    count: usize,
}
unsafe extern "system" fn top(h: HWND, p: LPARAM) -> i32 {
    let s = unsafe { &mut *(p as *mut Snapshot) };
    if !visible(h) || super::super::pid(h) == std::process::id() {
        return 1;
    }
    let Some(area) = frame(h) else { return 1 };
    let area = area.intersect(s.desktop);
    if area.w < 20 || area.h < 12 {
        return 1;
    }
    let mut children = Children {
        clip: area,
        rects: vec![],
        visited: 0,
    };
    if s.count < 2048 {
        unsafe {
            EnumChildWindows(h, Some(child), (&mut children as *mut Children) as isize);
        }
        s.count += children.visited;
    }
    let relative = |r: Rect| r.shifted(-s.desktop.x, -s.desktop.y);
    s.windows.push(Window {
        area: relative(area),
        children: children.rects.into_iter().map(relative).collect(),
    });
    i32::from(s.windows.len() < 120)
}

pub(super) fn visible_windows(desktop: Rect) -> Vec<Window> {
    let mut snapshot = Snapshot {
        desktop,
        windows: vec![],
        count: 0,
    };
    // SAFETY: the stack object stays valid throughout synchronous enumeration.
    unsafe {
        EnumWindows(Some(top), (&mut snapshot as *mut Snapshot) as isize);
    }
    snapshot.windows
}
