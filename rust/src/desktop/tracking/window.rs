//! Physical client geometry and the visible parts of the reading surface.
use super::{Anchor, Rect};
use crate::desktop::{bounds, checked, visibility, window_rect};
use anyhow::Result;
use std::ptr::null_mut;
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::*,
    UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
};

pub(super) fn client(h: HWND) -> Option<Rect> {
    let mut r = RECT::default();
    let mut pt = POINT::default();
    if unsafe { GetClientRect(h, &mut r) == 0 || ClientToScreen(h, &mut pt) == 0 } {
        return None;
    }
    (r.right > r.left && r.bottom > r.top)
        .then(|| Rect::new(pt.x, pt.y, r.right - r.left, r.bottom - r.top))
}

/// Retain the original client offset regardless of page scroll. A move
/// translates the whole rectangle. Only the visible client can receive ink.
pub(crate) fn visible(owner: Option<Anchor>, region: Rect) -> Option<Rect> {
    let Some(anchor) = owner else {
        return Some(region);
    };
    let h = anchor.hwnd as HWND;
    let current = window_rect(h)?;
    if current.w != anchor.original.w
        || current.h != anchor.original.h
        || unsafe { GetDpiForWindow(h) } != anchor.dpi
    {
        return None;
    }
    let visible = region
        .intersect(bounds())
        .intersect(client(h)?)
        .intersect(visibility::painted_frame(h, current));
    let at = Anchor {
        original: current,
        ..anchor
    };
    (visible.area() > 0 && visibility::tracking(&at, visible)).then_some(visible)
}

/// Window regions are relative to the full, untranslated bitmap. The system
/// consumes the HRGN on success and also releases a previous region.
#[derive(Default)]
pub(crate) struct WindowClip(Option<(Rect, Option<Rect>)>);

/// A temporary input highlight should expose a whole line. Stop at
/// whitespace where possible rather than cutting a neighbouring glyph.
pub(crate) fn input_strip(source: &image::RgbImage, (top, bottom): (i32, i32)) -> Rect {
    let w = source.width() as i32;
    let h = source.height() as i32;
    let quiet = |y: i32| {
        let mut count = 0;
        for x in (2..w).step_by(2) {
            let a = source[(x as _, y as _)];
            let b = source[((x - 2) as _, y as _)];
            if (0..3).any(|k| a[k].abs_diff(b[k]) > 24) {
                count += 1;
            }
            if count > 2 {
                return false;
            }
        }
        true
    };
    let first = ((top - 12).max(0)..top)
        .rev()
        .find(|&y| quiet(y))
        .unwrap_or((top - 4).max(0));
    let last = (bottom..(bottom + 12).min(h))
        .find(|&y| quiet(y))
        .map(|y| y + 1)
        .unwrap_or((bottom + 4).min(h));
    Rect::new(0, first, w, last - first)
}
impl WindowClip {
    fn matches(h: HWND, r: Rect, split: bool) -> bool {
        let mut b = RECT::default();
        let kind = unsafe { GetWindowRgnBox(h, &mut b) };
        kind == (if split { COMPLEXREGION } else { SIMPLEREGION })
            && (b.left, b.top, b.right, b.bottom) == (r.x, r.y, r.right(), r.bottom())
    }
    pub(crate) fn update(
        &mut self,
        h: HWND,
        region: Rect,
        visible: Rect,
        gap: Option<Rect>,
    ) -> Result<()> {
        let mut local = visible.shifted(-region.x, -region.y);
        let mut gap = gap.map(|g| g.intersect(local)).filter(|g| g.area() > 0);
        if let Some(g) = gap {
            if g.y == local.y {
                local = Rect::new(local.x, g.bottom(), local.w, local.bottom() - g.bottom());
                gap = None;
            } else if g.bottom() == local.bottom() {
                local.h = g.y - local.y;
                gap = None;
            }
        }
        let target =
            (local != Rect::new(0, 0, region.w, region.h) || gap.is_some()).then_some((local, gap));
        if self.0 == target && target.is_none_or(|(r, g)| Self::matches(h, r, g.is_some())) {
            return Ok(());
        }
        let shape = if let Some((r, gap)) = target {
            let shape = unsafe { CreateRectRgn(r.x, r.y, r.right(), r.bottom()) };
            anyhow::ensure!(!shape.is_null(), "创建阅读可见区域失败");
            if let Some(g) = gap {
                let cut = unsafe { CreateRectRgn(g.x, g.y, g.right(), g.bottom()) };
                let applied =
                    unsafe { !cut.is_null() && CombineRgn(shape, shape, cut, RGN_DIFF) != 0 };
                unsafe {
                    if !cut.is_null() {
                        DeleteObject(cut);
                    }
                }
                if !applied {
                    unsafe {
                        DeleteObject(shape);
                    }
                    anyhow::bail!("调整阅读区域失败");
                }
            }
            shape
        } else {
            null_mut()
        };
        let result = checked(unsafe { SetWindowRgn(h, shape, 1) }, "更新阅读可见区域失败");
        if result.is_err() && !shape.is_null() {
            unsafe {
                DeleteObject(shape);
            }
        }
        result?;
        if let Some((r, g)) = target {
            anyhow::ensure!(
                Self::matches(h, r, g.is_some()),
                "阅读区域裁剪失效，已停止覆盖"
            );
        }
        self.0 = target;
        Ok(())
    }
}
