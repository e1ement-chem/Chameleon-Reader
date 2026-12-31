//! Optional local check of one Win32 capture path. Only run on an explicit
//! Settings click. Both reference layers contain generated, opaque shapes
//! inside this app's own client area. No sample is written to disk.
use super::{CaptureState, input_desktop, pid, set, supported};
use crate::{
    desktop::{Dib, Overlay, Screen, visibility, window_rect},
    model::Rect,
};
use image::{Rgb, RgbImage};
use std::{
    ptr::null_mut,
    sync::atomic::{AtomicBool, Ordering},
};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::ClientToScreen,
    UI::WindowsAndMessaging::*,
};
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResultState {
    Running,
    Excluded,
    Visible,
    Masked,
    Unsupported,
    Inconclusive,
}
impl ResultState {
    pub fn message(self) -> &'static str {
        match self {
            Self::Running => "正在对比测试色块…",
            Self::Excluded => "本机截图只看到了底图。其他共享方式仍需单独检查。",
            Self::Visible => "本机截图包含测试层。共享前请先隐藏。",
            Self::Masked => "截图出现黑块，没有还原底图。共享前请先隐藏。",
            Self::Unsupported => "系统未能开启截图排除。",
            Self::Inconclusive => "未得到有效对照。保持窗口在前台后重试。",
        }
    }
}
const WIDTH: i32 = 160;
const HEIGHT: i32 = 44;

fn sample(dark: bool, top: bool) -> RgbImage {
    let colors = match (dark, top) {
        (true, false) => [[35, 41, 45], [78, 98, 101]],
        (true, true) => [[38, 83, 72], [115, 192, 169]],
        (false, false) => [[209, 217, 215], [136, 149, 146]],
        (false, true) => [[146, 192, 180], [34, 114, 92]],
    };
    RgbImage::from_fn(WIDTH as _, HEIGHT as _, |x, y| {
        let ink = if top {
            (x / 16 + y / 11) % 2 == 0
        } else {
            y % 11 < 4
        };
        Rgb(colors[ink as usize])
    })
}
fn matches(a: &RgbImage, b: &RgbImage) -> bool {
    a.dimensions() == b.dimensions()
        && !a.is_empty()
        && a.as_raw()
            .iter()
            .zip(b.as_raw())
            .filter(|(p, q)| p.abs_diff(**q) > 12)
            .count()
            * 100
            < a.len()
}
fn evaluate(base: &RgbImage, visible: &RgbImage, after: &RgbImage) -> ResultState {
    if matches(base, visible) || base.dimensions() != after.dimensions() {
        return ResultState::Inconclusive;
    }
    if matches(base, after) {
        ResultState::Excluded
    } else if matches(visible, after) {
        ResultState::Visible
    } else if after.as_raw().iter().all(|&v| v < 6) {
        ResultState::Masked
    } else {
        ResultState::Inconclusive
    }
}

fn active(main: HWND, cancel: &AtomicBool) -> bool {
    !cancel.load(Ordering::Acquire)
        && !main.is_null()
        && pid(main) == std::process::id()
        && input_desktop()
        && unsafe {
            GetForegroundWindow() == main && IsWindowVisible(main) != 0 && IsIconic(main) == 0
        }
}
fn zone(main: HWND) -> Option<Rect> {
    let mut client = RECT::default();
    let mut p = POINT::default();
    if unsafe { GetClientRect(main, &mut client) == 0 || ClientToScreen(main, &mut p) == 0 }
        || client.right < WIDTH + 60
        || client.bottom < HEIGHT + 60
    {
        return None;
    }
    let r = Rect::new(
        p.x + (client.right - WIDTH) / 2,
        p.y + (client.bottom - HEIGHT) / 2,
        WIDTH,
        HEIGHT,
    );
    (r.intersect(crate::desktop::bounds()) == r).then_some(r)
}

// Reject z-order changes instead of reading anything in front of this
// deliberately opaque test card. Both overlays are click-through.
fn clear(base: HWND, front: Option<HWND>, r: Rect) -> bool {
    let mut h = unsafe { GetTopWindow(null_mut()) };
    let mut seen = false;
    for _ in 0..1024 {
        if h.is_null() {
            return false;
        }
        if h == base {
            return seen == front.is_some() && visibility::visible(h) && window_rect(h) == Some(r);
        }
        if Some(h) == front {
            if !visibility::visible(h) || window_rect(h) != Some(r) {
                return false;
            }
            seen = true;
        } else if visibility::visible(h) && window_rect(h).is_none_or(|b| b.intersect(r).area() > 0)
        {
            return false;
        }
        h = unsafe { GetWindow(h, GW_HWNDNEXT) };
    }
    false
}
fn attempt(main: HWND, dark: bool, cancel: &AtomicBool) -> Option<ResultState> {
    if !active(main, cancel) {
        return None;
    }
    let area = zone(main)?;
    let mut base = Overlay::test_card().ok()?;
    let mut layer = Overlay::test_card().ok()?;
    let paper = sample(dark, false);
    let top = sample(dark, true);
    let read = |bg: HWND, fg: Option<HWND>| -> Option<RgbImage> {
        let ready = || active(main, cancel) && zone(main) == Some(area) && clear(bg, fg, area);
        if !ready() {
            return None;
        }
        let snap = Dib::snapshot(&Screen::new().ok()?, area).ok()?;
        if !ready() {
            return None;
        }
        snap.crop(Rect::new(0, 0, WIDTH, HEIGHT)).ok()
    };
    if set(base.hwnd, false) != CaptureState::Disabled
        || set(layer.hwnd, false) != CaptureState::Disabled
    {
        return None;
    }
    base.update(&paper, area.x, area.y, None, &[]).ok()?;
    base.show(area.x, area.y).ok()?;
    let a = read(base.hwnd, None)?;
    if !matches(&a, &paper) {
        return None;
    }
    layer.update(&top, area.x, area.y, None, &[]).ok()?;
    layer.show(area.x, area.y).ok()?;
    let b = read(base.hwnd, Some(layer.hwnd))?;
    if !matches(&b, &top) {
        return None;
    }
    if !set(layer.hwnd, true).applied() {
        return Some(ResultState::Unsupported);
    }
    let c = read(base.hwnd, Some(layer.hwnd))?;
    Some(evaluate(&a, &b, &c))
}
pub fn check_area(hwnd: isize, dark: bool, cancel: &AtomicBool) -> ResultState {
    if !supported() {
        return ResultState::Unsupported;
    }
    attempt(hwnd as HWND, dark, cancel).unwrap_or(ResultState::Inconclusive)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distinct_controls_are_required_for_a_capture_verdict() {
        for dark in [true, false] {
            let a = sample(dark, false);
            let b = sample(dark, true);
            let black = RgbImage::new(WIDTH as _, HEIGHT as _);
            let other = RgbImage::from_pixel(WIDTH as _, HEIGHT as _, Rgb([77, 42, 255]));
            assert_eq!(evaluate(&a, &b, &a), ResultState::Excluded);
            assert_eq!(evaluate(&a, &b, &b), ResultState::Visible);
            assert_eq!(evaluate(&a, &b, &black), ResultState::Masked);
            assert_eq!(evaluate(&a, &b, &other), ResultState::Inconclusive);
            assert_eq!(evaluate(&a, &a, &a), ResultState::Inconclusive);
        }
        let abort = AtomicBool::new(true);
        assert_ne!(check_area(0, true, &abort), ResultState::Excluded);
    }

    #[test]
    #[ignore = "requires tools/affinity_check.py on a fresh, inactive desktop"]
    fn isolated_two_layer_control() -> anyhow::Result<()> {
        use anyhow::ensure;
        use windows_sys::Win32::System::{StationsAndDesktops::*, Threading::GetCurrentThreadId};
        let mut name = [0u16; 128];
        let mut len = 0;
        ensure!(
            unsafe {
                GetUserObjectInformationW(
                    GetThreadDesktop(GetCurrentThreadId()),
                    UOI_NAME,
                    name.as_mut_ptr().cast(),
                    size_of_val(&name) as u32,
                    &mut len,
                )
            } != 0
        );
        let name = String::from_utf16(&name[..name.iter().position(|&v| v == 0).unwrap_or(0)])?;
        ensure!(
            !input_desktop()
                && name.starts_with("ChameleonAffinityTest")
                && name == std::fs::read_to_string("private.txt")?
        );
        let area = Rect::new(96, 140, WIDTH, HEIGHT);
        let mut base = Overlay::test_card()?;
        let mut layer = Overlay::test_card()?;
        let paper = sample(false, false);
        let overlay = sample(false, true);
        let mut captures = 0;
        let mut refused = false;
        let mut read = |primary: HWND, top: Option<HWND>| -> anyhow::Result<Option<RgbImage>> {
            ensure!(!input_desktop() && clear(primary, top, area));
            let pixels = Screen::new().and_then(|dc| Dib::snapshot(&dc, area));
            if let Ok(pixels) = pixels {
                ensure!(clear(primary, top, area));
                captures += 1;
                Ok(Some(pixels.crop(Rect::new(0, 0, WIDTH, HEIGHT))?))
            } else {
                refused = true;
                Ok(None)
            }
        };
        ensure!(set(base.hwnd, false) == CaptureState::Disabled);
        base.update(&paper, area.x, area.y, None, &[])?;
        base.show(area.x, area.y)?;
        let a = read(base.hwnd, None)?;
        layer.update(&overlay, area.x, area.y, None, &[])?;
        layer.show(area.x, area.y)?;
        let b = read(base.hwnd, Some(layer.hwnd))?;
        let mut modes = vec![];
        for enabled in [true, false, true] {
            let status = set(layer.hwnd, enabled);
            let mut actual = 0u32;
            ensure!(unsafe { GetWindowDisplayAffinity(layer.hwnd, &mut actual) } != 0);
            ensure!(if enabled {
                status == CaptureState::Verified && actual == 17
            } else {
                status == CaptureState::Disabled && actual == 0
            });
            modes.push(actual);
        }
        let c = read(base.hwnd, Some(layer.hwnd))?;
        let verdict = match (a, b, c) {
            (Some(a), Some(b), Some(c)) if matches(&a, &paper) && matches(&b, &overlay) => {
                evaluate(&a, &b, &c)
            }
            _ => ResultState::Inconclusive,
        };
        layer.hide();
        base.hide();
        ensure!(modes == [17, 0, 17]);
        std::fs::write("affinity.json",serde_json::json!({
            "version":env!("CARGO_PKG_VERSION"),"ok":true,"readbacks":modes,"capture_attempts":3,
            "readable_controls":captures,"desktop_dc_unavailable":refused,"actual_visual_result":format!("{verdict:?}"),
            "scope":"The OS display-affinity setting was read back on two test-owned layers on an inactive desktop. No inference about third-party sharing software."
        }).to_string())?;
        Ok(())
    }
}
