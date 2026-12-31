//! Check a scene's entire capture rectangle against the visible Win32
//! stacking order. A toolbar crossing one line can miss all five sample
//! points. Only inspect native geometry and opacity, never other windows'
//! titles, content or application-specific data.
use super::{Anchor, HWND, RECT, Rect, bounds, pid, window_rect};
use std::{collections::HashSet, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::LPARAM,
    Graphics::{
        Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
        Gdi::*,
    },
    UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
};

fn native(r: Rect) -> RECT {
    RECT {
        left: r.x,
        top: r.y,
        right: r.right(),
        bottom: r.bottom(),
    }
}

pub(super) fn visible(h: HWND) -> bool {
    // A cloaked HWND can still carry WS_VISIBLE (for example another
    // virtual desktop). Systems without the DWM attribute use Win32 flags.
    unsafe {
        if h.is_null() || IsWindowVisible(h) == 0 || IsIconic(h) != 0 {
            return false;
        }
        let mut value = 0u32;
        DwmGetWindowAttribute(
            h,
            DWMWA_CLOAKED as _,
            (&mut value as *mut u32).cast(),
            size_of_val(&value) as _,
        ) < 0
            || value == 0
    }
}

pub(super) fn painted_frame(h: HWND, raw: Rect) -> Rect {
    let mut frame = RECT::default();
    // Avoid the invisible resize padding around normal Windows 10/11 windows.
    let ok = unsafe {
        DwmGetWindowAttribute(
            h,
            DWMWA_EXTENDED_FRAME_BOUNDS as _,
            (&mut frame as *mut RECT).cast(),
            size_of_val(&frame) as _,
        )
    };
    if ok >= 0 && frame.right > frame.left && frame.bottom > frame.top {
        let r = Rect::new(
            frame.left,
            frame.top,
            frame.right - frame.left,
            frame.bottom - frame.top,
        );
        if r.intersect(raw) == r {
            return r;
        }
    }
    raw
}

struct Region(HRGN);
impl Region {
    fn new(r: Rect) -> Option<Self> {
        let h = unsafe { CreateRectRgn(r.x, r.y, r.right(), r.bottom()) };
        (!h.is_null()).then_some(Self(h))
    }
    fn remove(&self, other: &Self) -> i32 {
        unsafe { CombineRgn(self.0, self.0, other.0, RGN_DIFF) }
    }
}
impl Drop for Region {
    fn drop(&mut self) {
        // Only locally-created copies, never HRGNs owned by another HWND.
        unsafe {
            DeleteObject(self.0);
        }
    }
}

unsafe extern "system" fn display(_: HMONITOR, _: HDC, rect: *mut RECT, param: LPARAM) -> i32 {
    if rect.is_null() {
        return 0;
    }
    // SAFETY: EnumDisplayMonitors invokes this synchronously, passing the
    // caller's still-live region and the current monitor's clipped rectangle.
    let whole = unsafe { &*(param as *const Region) };
    let m = unsafe { *rect };
    let Some(part) = Region::new(Rect::new(m.left, m.top, m.right - m.left, m.bottom - m.top))
    else {
        return 0;
    };
    i32::from(whole.remove(&part) != 0)
}

fn on_monitors(area: Rect) -> bool {
    // The virtual desktop can contain gaps between physical displays.
    let Some(remaining) = Region::new(area) else {
        return false;
    };
    let screen = native(area);
    let mut empty = RECT::default();
    unsafe {
        EnumDisplayMonitors(
            null_mut(),
            &screen,
            Some(display),
            (&remaining as *const Region) as isize,
        ) != 0
            && GetRgnBox(remaining.0, &mut empty) == NULLREGION
    }
}

fn covers(h: HWND, area: Rect, raw: Rect, shape: &Region) -> bool {
    if area.intersect(painted_frame(h, raw)) != area {
        return false;
    }
    // Win32 returns ERROR for ordinary rectangular windows with no HRGN.
    match unsafe { GetWindowRgn(h, shape.0) } {
        0 => true,
        NULLREGION => false,
        _ => {
            Region::new(area.shifted(-raw.x, -raw.y)).is_some_and(|r| r.remove(shape) == NULLREGION)
        }
    }
}

fn overlaps(h: HWND, area: Rect, shape: &Region) -> bool {
    if !visible(h) {
        return false;
    }
    let Some(raw) = window_rect(h) else {
        return true;
    };
    if raw.intersect(area).area() == 0 {
        return false;
    }
    let style = unsafe { GetWindowLongPtrW(h, GWL_EXSTYLE) } as u32;
    if style & WS_EX_LAYERED != 0 {
        if style & WS_EX_TRANSPARENT != 0 && pid(h) == std::process::id() {
            return false;
        }
        let (mut key, mut alpha, mut flags) = (0, 255, 0);
        if unsafe { GetLayeredWindowAttributes(h, &mut key, &mut alpha, &mut flags) } != 0
            && flags & LWA_ALPHA != 0
            && alpha == 0
        {
            return false;
        }
        // WS_EX_TRANSPARENT alone does not establish visual transparency.
        // Treat unknown per-pixel alpha conservatively.
    }
    let shared = painted_frame(h, raw).intersect(area);
    if shared.area() == 0 {
        return false;
    }
    match unsafe { GetWindowRgn(h, shape.0) } {
        0 => true,
        NULLREGION => false,
        _ => unsafe { RectInRegion(shape.0, &native(shared.shifted(-raw.x, -raw.y))) != 0 },
    }
}

pub(super) fn check(owner: &Anchor, r: Rect) -> bool {
    clear(owner, r, false)
}

// The reader's own controls and optional wheel pad deliberately participate
// in hit testing. Do not confuse them with windows obstructing its host.
pub(super) fn tracking(owner: &Anchor, r: Rect) -> bool {
    clear(owner, r, true)
}

fn reader_layer(h: HWND) -> bool {
    if pid(h) != std::process::id() {
        return false;
    }
    let flags = unsafe { GetWindowLongPtrW(h, GWL_EXSTYLE) } as u32;
    flags & WS_EX_TOOLWINDOW != 0 && flags & (WS_EX_LAYERED | WS_EX_NOREDIRECTIONBITMAP) != 0
}

fn clear(owner: &Anchor, r: Rect, reading: bool) -> bool {
    let h = owner.hwnd as HWND;
    let min = if reading { 1 } else { 4 };
    if r.w < min
        || r.h < min
        || !owner.alive()
        || !visible(h)
        || r.intersect(bounds()) != r
        || !on_monitors(r)
    {
        return false;
    }
    let (Some(raw), Some(scratch)) = (window_rect(h), Region::new(Rect::default())) else {
        return false;
    };
    // A fresh anchor is created for every restore, after projection.
    // If the host moves during capture the stale rectangle may still be
    // entirely inside it. Reject that crop rather than applying old pixels
    // at the wrong client offset.
    if raw != owner.original
        || unsafe { GetDpiForWindow(h) } != owner.dpi
        || !covers(h, r, raw, &scratch)
        || (!reading && !owner.unobstructed(r))
    {
        return false;
    }
    // Walk only top-level siblings above this specific owner. Fail closed
    // if a moving Z order cycles or if the original target disappears.
    let mut visited = HashSet::new();
    let mut prev = h;
    loop {
        let other = unsafe { GetWindow(prev, GW_HWNDPREV) };
        if other.is_null() {
            break;
        }
        if other == h
            || visited.len() >= 4096
            || !visited.insert(other)
            || (!(reading && reader_layer(other)) && overlaps(other, r, &scratch))
        {
            return false;
        }
        prev = other;
    }
    owner.alive() && visible(h) && window_rect(h) == Some(raw) && (reading || owner.unobstructed(r))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn region_subtraction_preserves_a_thin_gap_between_monitors() {
        let left = Region::new(Rect::new(-500, -10, 500, 300)).unwrap();
        let right = Region::new(Rect::new(1, -10, 640, 300)).unwrap();
        let area = Region::new(Rect::new(-20, 0, 40, 15)).unwrap();
        assert_ne!(area.remove(&left), NULLREGION);
        assert_ne!(area.remove(&right), NULLREGION);
        let gap = Region::new(Rect::new(0, 0, 1, 15)).unwrap();
        assert_eq!(area.remove(&gap), NULLREGION);
    }
}
