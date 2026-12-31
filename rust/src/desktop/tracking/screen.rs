//! One-shot, compositor-visible search surface. All monitor coordinates
//! remain physical, including negative origins. Never print or query the
//! backing contents of windows behind the visible desktop.
use super::{matcher::View, window::client};
#[cfg(not(test))]
use crate::desktop::Screen;
use crate::desktop::{Anchor, Dib, Rect, bounds, checked, handle, pid, visibility, window_rect};
use anyhow::{Context, Result, ensure};
use image::RgbImage;
use std::{
    collections::HashSet,
    ptr::null_mut,
    sync::atomic::{AtomicBool, Ordering},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, RECT},
    Graphics::{Dwm::DwmFlush, Gdi::*},
    UI::WindowsAndMessaging::*,
};

struct Region(HRGN);
impl Region {
    fn new(r: Rect) -> Result<Self> {
        Ok(Self(handle(
            unsafe { CreateRectRgn(r.x, r.y, r.right(), r.bottom()) },
            "创建搜索区域失败",
        )?))
    }
    fn combine(&self, other: &Region, operation: i32) -> Result<i32> {
        let status = unsafe { CombineRgn(self.0, self.0, other.0, operation) };
        ensure!(status != 0, "无法裁剪可见窗口区域");
        Ok(status)
    }
    fn contains(&self, r: Rect) -> bool {
        Self::new(r).is_ok_and(|candidate| {
            candidate
                .combine(self, RGN_DIFF)
                .is_ok_and(|s| s == NULLREGION)
        })
    }
    fn shift(&self, x: i32, y: i32) -> Result<()> {
        checked(unsafe { OffsetRgn(self.0, x, y) }, "无法转换搜索坐标")
    }
}
impl Drop for Region {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.0);
        }
    }
}

unsafe extern "system" fn monitor(_: HMONITOR, _: HDC, b: *mut RECT, p: LPARAM) -> i32 {
    if b.is_null() {
        return 0;
    }
    // SAFETY: the system invokes this synchronously; both references are
    // valid only for this callback. The caller owns the combined region.
    let area = unsafe { *b };
    let displays = unsafe { &*(p as *const Region) };
    let part = Rect::new(
        area.left,
        area.top,
        area.right - area.left,
        area.bottom - area.top,
    );
    i32::from(
        Region::new(part)
            .and_then(|r| displays.combine(&r, RGN_OR))
            .is_ok(),
    )
}

pub(super) fn ordinary(h: HWND) -> bool {
    can_match(h, false)
}
fn can_match(h: HWND, bound: bool) -> bool {
    if h.is_null() || !visibility::visible(h) {
        return false;
    }
    let id = pid(h);
    if id == 0 || id == std::process::id() {
        return false;
    }
    let mut affinity = 0;
    unsafe {
        let flags = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
        if flags & WS_EX_LAYERED != 0 {
            let (mut key, mut alpha, mut attr) = (0, 0, 0);
            if GetLayeredWindowAttributes(h, &mut key, &mut alpha, &mut attr) == 0
                || attr != LWA_ALPHA
                || alpha != 255
            {
                return false;
            }
        }
        // Affinity readback is not guaranteed on non-layered windows.
        // The compatibility path is restricted to the user's already
        // bound, visible foreground client. Keep desktop-wide search strict.
        let known = GetWindowDisplayAffinity(h, &mut affinity) != 0;
        h != GetShellWindow()
            && h != GetDesktopWindow()
            && GetAncestor(h, GA_ROOT) == h
            && flags & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT) == 0
            && (known || bound && flags & WS_EX_LAYERED == 0 && GetForegroundWindow() == h)
            && affinity == WDA_NONE
    }
}

/// Subtract every higher window, including unapproved windows, before
/// granting a lower client any part of the destination bitmap. A custom
/// shape can narrow the grant but can never reveal pixels below the host.
fn permitted(desktop: Rect, wh: (i32, i32), only: Option<Anchor>) -> Result<Region> {
    let remaining = Region::new(Rect::default())?;
    let allowed = Region::new(Rect::default())?;
    let shape = Region::new(Rect::default())?;
    let mut seen = HashSet::new();
    checked(
        unsafe {
            EnumDisplayMonitors(
                null_mut(),
                null_mut(),
                Some(monitor),
                (&remaining as *const Region) as isize,
            )
        },
        "无法读取显示器布局",
    )?;
    let mut h = unsafe { GetTopWindow(null_mut()) };
    while !h.is_null() {
        ensure!(
            seen.len() < 4096 && seen.insert(h),
            "窗口层次有变化，请重试"
        );
        if visibility::visible(h) && !crate::desktop::privacy::own_transparent_excluded(h) {
            let raw = window_rect(h).context("窗口已变化，请重试")?;
            let frame = visibility::painted_frame(h, raw).intersect(desktop);
            if frame.area() > 0 {
                if only.is_none_or(|a| a.hwnd == h as isize)
                    && frame.w >= wh.0
                    && frame.h >= wh.1
                    && can_match(h, only.is_some())
                    && let Some(area) = client(h).map(|c| c.intersect(frame))
                    && area.w >= wh.0
                    && area.h >= wh.1
                {
                    let part = Region::new(area)?;
                    if unsafe { GetWindowRgn(h, shape.0) } != 0 {
                        shape.shift(raw.x, raw.y)?;
                        part.combine(&shape, RGN_AND)?;
                    }
                    if part.combine(&remaining, RGN_AND)? != NULLREGION {
                        allowed.combine(&part, RGN_OR)?;
                    }
                }
                if remaining.combine(&Region::new(frame)?, RGN_DIFF)? == NULLREGION {
                    break;
                }
            }
        }
        if only.is_some_and(|a| a.hwnd == h as isize) {
            break;
        }
        h = unsafe { GetWindow(h, GW_HWNDNEXT) };
    }
    Ok(allowed)
}

pub(super) struct Snapshot {
    area: Rect,
    pixels: Dib,
    mask: Region,
}
impl Snapshot {
    pub fn capture(wh: (i32, i32), cancel: &AtomicBool) -> Result<Self> {
        Self::grab(bounds(), wh, None, cancel)
    }
    pub(super) fn bound(owner: Anchor, cancel: &AtomicBool) -> Result<Self> {
        let area = client(owner.hwnd as HWND)
            .context("窗口不可见")?
            .intersect(bounds())
            .intersect(visibility::painted_frame(
                owner.hwnd as HWND,
                owner.original,
            ));
        ensure!(
            area.w >= 6 && area.h >= 5 && i64::from(area.w) * i64::from(area.h) <= 25_000_000,
            "窗口大小不匹配"
        );
        Self::grab(area, (6, 5), Some(owner), cancel)
    }
    fn grab(area: Rect, wh: (i32, i32), only: Option<Anchor>, cancel: &AtomicBool) -> Result<Self> {
        let current = || {
            !cancel.load(Ordering::Acquire)
                && only.map_or_else(|| area == bounds(), super::eligible)
        };
        ensure!(current(), "窗口已变化");
        #[cfg(not(test))]
        let dc = Screen::new()?;
        let mut pixels = Dib::compatible(null_mut(), area.w, area.h)?;
        pixels.pixels_mut().fill(0);
        // The overlay thread has already hidden all of its own surfaces.
        unsafe {
            DwmFlush();
        }
        let mask = permitted(area, wh, only)?;
        mask.shift(-area.x, -area.y)?;
        let region = unsafe { SelectClipRgn(pixels.dc, mask.0) };
        ensure!(
            region != 0 && region != NULLREGION,
            "没有可见且允许匹配的窗口"
        );
        ensure!(current(), "窗口已变化");
        #[cfg(not(test))]
        Self::blit(&pixels, dc.0, area)?;
        #[cfg(test)]
        {
            let source = if let Some(owner) = only {
                super::private::crop(owner, area)?
            } else {
                let mut source = Dib::compatible(null_mut(), area.w, area.h)?;
                source.pixels_mut().fill(0);
                super::private::compose(area, &source)?;
                source
            };
            Self::blit(&pixels, source.dc, Rect::new(0, 0, area.w, area.h))?;
        }
        ensure!(current(), "显示器布局已变化，请重试");
        mask.shift(area.x, area.y)?;
        ensure!(!cancel.load(Ordering::Acquire), "重吸附已取消");
        let confirmed = permitted(area, wh, only)?;
        Self::retain_visible(area, &pixels, &mask, &confirmed)?;
        Ok(Self { area, pixels, mask })
    }
    /// The private test desktop supplies a controlled DIB source. It uses
    /// the same clipped Win32 blit and synchronization as a live display.
    fn blit(pixels: &Dib, source: HDC, area: Rect) -> Result<()> {
        unsafe {
            checked(
                BitBlt(
                    pixels.dc,
                    0,
                    0,
                    area.w,
                    area.h,
                    source,
                    area.x,
                    area.y,
                    SRCCOPY | CAPTUREBLT,
                ),
                "无法获取当前可见画面",
            )?;
            checked(GdiFlush(), "无法同步当前画面")
        }
    }
    fn retain_visible(area: Rect, pixels: &Dib, mask: &Region, confirmed: &Region) -> Result<()> {
        // A changing system popup on another monitor must not invalidate
        // an otherwise stable target. Only retain the intersection of both
        // grants. Discard superseded pixels before the matcher sees them.
        if unsafe { EqualRgn(mask.0, confirmed.0) } == 0 {
            let revoked = Region::new(Rect::default())?;
            revoked.combine(mask, RGN_OR)?;
            if revoked.combine(confirmed, RGN_DIFF)? != NULLREGION {
                revoked.shift(-area.x, -area.y)?;
                unsafe {
                    checked(SelectClipRgn(pixels.dc, revoked.0), "无法裁剪过期区域")?;
                    checked(
                        PatBlt(pixels.dc, 0, 0, area.w, area.h, BLACKNESS),
                        "无法移除过期区域",
                    )?;
                    checked(GdiFlush(), "无法同步过期区域")?;
                }
            }
            ensure!(
                mask.combine(confirmed, RGN_AND)? != NULLREGION,
                "可见窗口已变化，请重试"
            );
        }
        Ok(())
    }
    pub fn view(&self) -> View<'_> {
        View {
            area: self.area,
            pixels: self.pixels.pixels(),
        }
    }
    pub fn allows(&self, r: Rect) -> bool {
        self.mask.contains(r)
    }
    pub fn crop(&self, r: Rect) -> Result<RgbImage> {
        ensure!(self.allows(r), "区域不完整");
        self.pixels.crop(r.shifted(-self.area.x, -self.area.y))
    }
}

pub(super) fn owner_at(r: Rect) -> Option<Anchor> {
    let owner = Anchor::at(r)?;
    let h = owner.hwnd as HWND;
    (ordinary(h) && client(h).is_some_and(|c| c.intersect(r) == r) && owner.unobscured(r))
        .then_some(owner)
}

#[test]
fn changing_an_unrelated_window_preserves_only_stably_visible_pixels() -> Result<()> {
    // Both source and destination are offscreen bitmaps, with a virtual
    // negative monitor origin. No desktop or other process is sampled.
    let area = Rect::new(-74, -30, 106, 66);
    let before = Region::new(Rect::new(-54, -29, 86, 64))?;
    let after = Region::new(Rect::new(-74, -30, 92, 42))?;
    let mut source = Dib::compatible(null_mut(), area.w, area.h)?;
    source.pixels_mut().fill(0x001229ab);
    let mut dest = Dib::compatible(null_mut(), area.w, area.h)?;
    dest.pixels_mut().fill(0);
    before.shift(-area.x, -area.y)?;
    checked(unsafe { SelectClipRgn(dest.dc, before.0) }, "test clip")?;
    Snapshot::blit(&dest, source.dc, Rect::new(0, 0, area.w, area.h))?;
    before.shift(area.x, area.y)?;
    Snapshot::retain_visible(area, &dest, &before, &after)?;
    let shot = Snapshot {
        area,
        mask: before,
        pixels: dest,
    };
    let common = Rect::new(-54, -29, 72, 41);
    assert!(shot.allows(common));
    assert!(!shot.allows(common.shifted(-1, 0)));
    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            assert_eq!(
                shot.view().at(x, y),
                if common.contains(x, y) { 0x1229ab } else { 0 }
            );
        }
    }
    Ok(())
}

pub(crate) fn still_visible(r: Rect, owner: Anchor) -> bool {
    let h = owner.hwnd as HWND;
    owner.alive()
        && can_match(h, true)
        && client(h).is_some_and(|c| c.intersect(r) == r)
        && owner.unobscured(r)
}

pub(super) fn read_visible(rect: Rect, owner: Anchor) -> Result<RgbImage> {
    ensure!(still_visible(rect, owner), "目标已移动或被遮挡");
    #[cfg(not(test))]
    let crop = Dib::snapshot(&Screen::new()?, rect)?;
    #[cfg(test)]
    let crop = super::private::crop(owner, rect)?;
    ensure!(still_visible(rect, owner), "目标已移动或被遮挡");
    crop.crop(Rect::new(0, 0, rect.w, rect.h))
}

/// Strict temporal stability, distinct from the looser manual search.
/// A small uniform brightness change and a narrow blinking caret are safe.
/// Do not accept a second change to the text, scaling or layout.
pub(super) fn stable(a: &RgbImage, b: &RgbImage) -> bool {
    if a.dimensions() != b.dimensions() || a.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    let mut levels = Vec::new();
    let step = (a.len() / 3 / 997).max(1);
    for (p, q) in a.pixels().zip(b.pixels()).step_by(step) {
        levels.push(q[1] as i16 - p[1] as i16);
    }
    let mid = levels.len() / 2;
    let shift = *levels.select_nth_unstable(mid).1;
    if shift.abs() > 12 {
        return false;
    }
    let mut changed = 0;
    let mut area = Rect::default();
    for ((x, y, p), q) in a.enumerate_pixels().zip(b.pixels()) {
        if (0..3).all(|c| {
            p[c].abs_diff(q[c]) <= 10
                || ((p[c] as i16 + shift).clamp(0, 255) - q[c] as i16).abs() <= 6
        }) {
            continue;
        }
        changed += 1;
        let r = Rect::new(x as i32, y as i32, 1, 1);
        area = if changed == 1 { r } else { area.union(r) };
        if changed > 128 || area.w.max(area.h) > 72 || area.w.min(area.h) > 3 {
            return false;
        }
    }
    true
}

/// A deep layout may take seconds. Reuse the immutable original only
/// when every pixel differs by at most two levels, or an isolated solid
/// insertion caret appeared/disappeared on an otherwise flat background.
/// A caret touching any stroke or a change to the paper requires relayout.
pub(super) fn same_ink(a: &RgbImage, b: &RgbImage) -> bool {
    if a.dimensions() != b.dimensions() || a.is_empty() {
        return false;
    }
    let close = |p: &image::Rgb<u8>, q: &image::Rgb<u8>| (0..3).all(|c| p[c].abs_diff(q[c]) <= 2);
    let mut span = Rect::default();
    let mut changed = 0;
    for ((x, y, p), q) in a.enumerate_pixels().zip(b.pixels()) {
        if close(p, q) {
            continue;
        }
        let next = Rect::new(x as i32, y as i32, 1, 1);
        span = if changed == 0 { next } else { span.union(next) };
        if span.w > 2 || span.h > 64 {
            return false;
        }
        changed += 1;
    }
    if changed == 0 {
        return true;
    }
    let around = span.pad(2, 2);
    if span.h < 8 || span.area() != changed || around.intersect(Rect::image(a)) != around {
        return false;
    }
    let bg = &a[(around.x as u32, around.y as u32)];
    let pos = (span.x as u32, span.y as u32);
    let (flat, ink) = if close(bg, &a[pos]) { (a, b) } else { (b, a) };
    let caret = &ink[pos];
    if (0..3).all(|c| bg[c].abs_diff(caret[c]) < 48) {
        return false;
    }
    for y in around.y..around.bottom() {
        for x in around.x..around.right() {
            let p = (x as u32, y as u32);
            if !close(&flat[p], bg) || !close(&ink[p], if span.contains(x, y) { caret } else { bg })
            {
                return false;
            }
        }
    }
    true
}
