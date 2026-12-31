//! A frozen virtual desktop, drawn directly with GDI. This function owns its
//! message loop so it can run on a worker independently of the editor.
mod density;
mod layout;
mod paint;
mod review;
mod snap;
#[cfg(test)]
mod tests;
use super::{Dib, Screen, bounds, checked, handle};
use crate::model::Rect;
use anyhow::{Context, Result};
use image::RgbImage;
use std::io;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::Win32::{
    Foundation::{ERROR_CLASS_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM},
    Graphics::{Dwm::DwmFlush, Gdi::*},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::*,
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, GetCapture, ReleaseCapture, SetCapture, SetFocus, VK_BACK,
            VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_MENU, VK_R, VK_RETURN, VK_RIGHT, VK_SHIFT,
            VK_TAB, VK_UP,
        },
        WindowsAndMessaging::*,
    },
};
use windows_sys::core::w;

const CANCEL: u32 = WM_APP + 101;

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // Synchronously sent system notifications can interrupt painting or mouse
    // capture. Defer all cleanup until the message loop has regained control.
    unsafe {
        match msg {
            WM_ERASEBKGND | WM_SETCURSOR => 1,
            WM_CAPTURECHANGED if GetWindowLongPtrW(hwnd, GWLP_USERDATA) == 1 => 0,
            WM_DISPLAYCHANGE | WM_CANCELMODE | WM_CAPTURECHANGED | WM_CLOSE => {
                PostMessageW(hwnd, CANCEL, 0, 0);
                0
            }
            WM_ACTIVATEAPP if wp == 0 => {
                PostMessageW(hwnd, CANCEL, 0, 0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

struct Popup(HWND);
impl Popup {
    fn new(area: Rect) -> Result<Self> {
        unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(proc),
                style: CS_DBLCLKS,
                hInstance: GetModuleHandleW(null()),
                lpszClassName: w!("Chameleon.Selection"),
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                return Err(io::Error::last_os_error()).context("注册选区窗口失败");
            }
            let hwnd = handle(
                CreateWindowExW(
                    WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                    class.lpszClassName,
                    w!("变色龙 · 框选文字"),
                    WS_POPUP,
                    area.x,
                    area.y,
                    area.w,
                    area.h,
                    null_mut(),
                    null_mut(),
                    class.hInstance,
                    null(),
                ),
                "创建选区窗口失败",
            )?;
            crate::desktop::privacy::auxiliary(hwnd);
            let window = Self(hwnd);
            checked(
                SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    area.x,
                    area.y,
                    area.w,
                    area.h,
                    SWP_SHOWWINDOW,
                ),
                "无法显示选区窗口",
            )?;
            SetForegroundWindow(hwnd);
            SetFocus(hwnd);
            InvalidateRect(hwnd, null(), 0);
            Ok(window)
        }
    }
}
impl Drop for Popup {
    fn drop(&mut self) {
        unsafe {
            if GetCapture() == self.0 {
                ReleaseCapture();
            }
            DestroyWindow(self.0);
            DwmFlush();
        }
    }
}

struct ThreadDpi(DPI_AWARENESS_CONTEXT);
impl Drop for ThreadDpi {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                SetThreadDpiAwarenessContext(self.0);
            }
        }
    }
}

struct Scene {
    quick: bool,
    wait_modifier_release: bool,
    source: Dib,
    dim: Dib,
    back: Dib,
    bounds: Rect,
    start: Option<(i32, i32)>,
    cursor: (i32, i32),
    enabled: bool,
    held: bool,
    dragging: bool,
    hover: Vec<snap::Candidate>,
    index: usize,
    monitor: Rect,
    dpi: i32,
    last_probe: Option<(i32, i32)>,
    locked: bool,
    remainder: i32,
    density: Option<density::Density>,
    windows: Vec<layout::Window>,
    review: Option<review::Review>,
    restore_hint: bool,
}
impl Scene {
    fn snapshot(bounds: Rect, enabled: bool) -> Result<Self> {
        let screen = Screen::new()?;
        let source = Dib::snapshot(&screen, bounds)?;
        let mut point = POINT::default();
        unsafe {
            GetCursorPos(&mut point);
        }
        let mut scene = Self::new(&screen, source, bounds, point, enabled)?;
        if enabled {
            scene.windows = layout::visible_windows(bounds);
        }
        Ok(scene)
    }
    fn new(
        screen: &Screen,
        source: Dib,
        bounds: Rect,
        point: POINT,
        enabled: bool,
    ) -> Result<Self> {
        let mut dim = Dib::new(screen, bounds.w, bounds.h)?;
        let back = Dib::new(screen, bounds.w, bounds.h)?;
        for (&pixel, shade) in source.pixels().iter().zip(dim.pixels_mut()) {
            let [b, g, r, _] = pixel.to_le_bytes();
            let tint = |v: u8, t: u16| ((u16::from(v) * 5 + t * 3) / 8) as u8;
            *shade = u32::from_le_bytes([tint(b, 31), tint(g, 27), tint(r, 10), 0]);
        }
        Ok(Self {
            density: enabled.then(|| density::Density::new(source.pixels(), source.w, source.h)),
            windows: vec![],
            review: None,
            restore_hint: false,
            locked: false,
            remainder: 0,
            source,
            dim,
            back,
            bounds,
            start: None,
            cursor: (
                (point.x - bounds.x).clamp(0, bounds.w),
                (point.y - bounds.y).clamp(0, bounds.h),
            ),
            enabled,
            held: false,
            quick: false,
            wait_modifier_release: false,
            dragging: false,
            hover: vec![],
            index: 0,
            monitor: Rect::new(0, 0, bounds.w, bounds.h),
            dpi: 96,
            last_probe: None,
        })
    }

    fn rect(&self) -> Option<Rect> {
        let (ax, ay) = self.start?;
        let (x, y) = self.cursor;
        Some(Rect::new(
            ax.min(x),
            ay.min(y),
            (ax - x).abs(),
            (ay - y).abs(),
        ))
    }

    fn position(&self, lp: LPARAM) -> (i32, i32) {
        // Use the event's coordinates. GetCursorPos can be one or several
        // mouse-moves ahead when the first drag event is dispatched.
        let x = lp as i16 as i32;
        let y = (lp >> 16) as i16 as i32;
        (x.clamp(0, self.bounds.w), y.clamp(0, self.bounds.h))
    }

    fn paint(&mut self, hwnd: HWND) -> Result<()> {
        let mut ps = PAINTSTRUCT::default();
        unsafe {
            let hdc = handle(BeginPaint(hwnd, &mut ps), "选区画面不可用")?;
            let result = self.compose().and_then(|()| {
                checked(
                    BitBlt(
                        hdc,
                        0,
                        0,
                        self.bounds.w,
                        self.bounds.h,
                        self.back.dc,
                        0,
                        0,
                        SRCCOPY,
                    ),
                    "显示选区画面失败",
                )
            });
            EndPaint(hwnd, &ps);
            result
        }
    }

    fn can_snap(&self) -> bool {
        self.enabled && !self.held
    }
    fn hovered(&self) -> Option<Rect> {
        self.hover
            .get(self.index)
            .filter(|_| self.can_snap())
            .map(|h| h.area)
    }
    fn selection(&self) -> Option<Rect> {
        if let Some(r) = self.review {
            return Some(r.area);
        }
        if !self.dragging {
            return self.hovered();
        }
        let raw = self.rect()?;
        if !self.can_snap() {
            return Some(raw);
        }
        // A manual drag can cross display boundaries. Do not clip to the
        // active monitor and do not move a corner across a monitor seam.
        if raw.intersect(self.monitor) != raw {
            return Some(raw);
        }
        Some(self.image().drag(raw))
    }

    fn image(&self) -> snap::Image<'_> {
        snap::Image {
            bits: self.source.pixels(),
            width: self.bounds.w,
            clip: self.monitor,
            dpi: self.dpi,
        }
    }

    fn chain(&self, point: (i32, i32)) -> Vec<snap::Candidate> {
        self.image()
            .hierarchy(point, &self.windows, self.density.as_ref())
    }

    fn find_candidates(&mut self) {
        let (x, y) = self.cursor;
        if self.dragging || self.review.is_some() || !self.can_snap() {
            return;
        }
        if let Some((a, b)) = self.last_probe
            && let Some(area) = self.hovered()
        {
            let tolerance = if self.locked {
                (self.dpi * 46) / 96
            } else {
                (self.dpi * 4) / 96
            };
            let margin = if self.locked { (self.dpi * 5) / 96 } else { 1 };
            if (a - x).abs().max((b - y).abs()) <= tolerance
                && area.pad(margin, margin).contains(x, y)
            {
                return;
            }
        }
        self.hover = self.chain(self.cursor);
        self.last_probe = Some(self.cursor);
        self.remainder = 0;
        self.locked = false;
        self.index = 0;
        // A compact control is the default target. Its text can still be
        // reached with a notch down, without a sideways jump on expansion.
        if let Some(i) = self.hover.iter().position(|c| {
            c.kind == snap::Type::Control
                && c.area.h <= self.dpi * 64 / 96
                && c.area.w <= self.dpi * 980 / 96
        }) {
            self.index = i;
        }
    }

    fn cycle(&mut self, smaller: bool) {
        if !self.can_snap() || self.start.is_some() {
            return;
        }
        if let Some(r) = self.review {
            if r.pressed().is_some() || !r.area.contains(self.cursor.0, self.cursor.1) {
                return;
            }
            if self.hovered() != Some(r.area) {
                // A manual or adjusted rectangle is itself a stable level to
                // which the user can return after inspecting larger parents.
                let mut branch = self.chain(self.cursor);
                if branch.is_empty() {
                    branch.push(snap::Candidate {
                        area: self.monitor,
                        kind: snap::Type::Screen,
                    });
                }
                branch.retain(|c| {
                    c.area != r.area
                        && (r.area.intersect(c.area) == r.area
                            || r.area.intersect(c.area) == c.area)
                });
                self.index = branch.partition_point(|c| c.area.area() < r.area.area());
                branch.insert(
                    self.index,
                    snap::Candidate {
                        area: r.area,
                        kind: snap::Type::Manual,
                    },
                );
                self.hover = branch;
            }
        }
        if self.hover.is_empty() {
            if smaller {
                return;
            }
            self.hover.push(snap::Candidate {
                area: self.monitor,
                kind: snap::Type::Screen,
            });
            self.index = 0;
        } else if smaller {
            self.index = self.index.saturating_sub(1);
        } else {
            self.index = (self.index + 1).min(self.hover.len() - 1);
        }
        self.locked = true;
        self.last_probe = Some(self.cursor);
        if let Some(review) = &mut self.review {
            review.area = self.hover[self.index].area;
        }
    }

    fn wheel(&mut self, delta: i32) {
        if self.remainder.signum() != delta.signum() {
            self.remainder = 0;
        }
        self.remainder += delta;
        while self.remainder.abs() >= 120 {
            let direction = self.remainder.signum();
            self.remainder -= direction * 120;
            self.cycle(direction < 0);
        }
    }

    fn track(&mut self, point: (i32, i32), hwnd: HWND) {
        self.cursor = point;
        let (x, y) = point;
        if !self.monitor.contains(x, y) || self.last_probe.is_none() {
            let mut screen = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let pointer = POINT {
                x: x + self.bounds.x,
                y: y + self.bounds.y,
            };
            unsafe {
                let mon = MonitorFromPoint(pointer, MONITOR_DEFAULTTONEAREST);
                if GetMonitorInfoW(mon, &mut screen) != 0 {
                    let r = screen.rcMonitor;
                    self.monitor = Rect::new(
                        r.left - self.bounds.x,
                        r.top - self.bounds.y,
                        r.right - r.left,
                        r.bottom - r.top,
                    )
                    .intersect(Rect::new(0, 0, self.bounds.w, self.bounds.h));
                }
                let (mut dx, mut dy) = (0, 0);
                if GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) < 0 {
                    dx = GetDpiForWindow(hwnd);
                }
                self.dpi = dx.clamp(96, 480) as i32;
            }
            self.last_probe = Some(self.cursor);
            self.hover.clear();
            self.index = 0;
        }
        if let Some(mut r) = self.review {
            r.adjust(point, &self.image(), self.bounds, self.can_snap(), self.dpi);
            self.review = Some(r);
        } else if let Some((a, b)) = self.start {
            if (x - a).abs().max((y - b).abs()) >= 4 {
                self.dragging = true;
            }
        } else {
            self.find_candidates();
        }
    }
    fn modifiers(&mut self) -> bool {
        let held = unsafe {
            GetAsyncKeyState(VK_CONTROL as i32) < 0 || GetAsyncKeyState(VK_MENU as i32) < 0
        };
        if self.wait_modifier_release {
            self.wait_modifier_release = held;
            return false;
        }
        if !self.enabled || self.held == held {
            return false;
        }
        self.held = held;
        if self.start.is_none() {
            self.find_candidates()
        }
        true
    }
    fn release(&mut self, hwnd: HWND) {
        unsafe {
            if GetCapture() == hwnd {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 1);
                ReleaseCapture();
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
        }
    }

    fn run(&mut self, window: &Popup, cancelled: &AtomicBool) -> Result<Option<Rect>> {
        let hwnd = window.0;
        // A tray click or a relaunch may arrive while GetMessageW is idle.
        // The timer is owned by the popup and goes away with DestroyWindow.
        anyhow::ensure!(
            unsafe { SetTimer(hwnd, 1, 70, None) } != 0,
            "无法启动框选计时器"
        );
        // Do not briefly show the precision loupe just because the user
        // is still releasing the Ctrl+Alt portion of the global shortcut.
        self.wait_modifier_release = self.quick
            && unsafe {
                GetAsyncKeyState(VK_CONTROL as i32) < 0 && GetAsyncKeyState(VK_MENU as i32) < 0
            };
        self.track(self.cursor, hwnd);
        self.modifiers();
        self.update_cursor();
        let mut double_click = None::<(i32, i32)>;
        let mut dismissing = false;
        let mut msg = MSG::default();
        loop {
            let status = unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) };
            if status < 0 {
                return Err(io::Error::last_os_error()).context("读取框选事件失败");
            }
            if status == 0 || cancelled.load(Ordering::Acquire) {
                return Ok(None);
            }
            if msg.hwnd == hwnd {
                // A context menu is often triggered by the release. Keep
                // the selector alive and capture the pointer until the whole
                // right click has been consumed, even during a drag.
                if matches!(msg.message, WM_RBUTTONDOWN | WM_RBUTTONDBLCLK) {
                    dismissing = true;
                    unsafe {
                        SetCapture(hwnd);
                    }
                    continue;
                }
                if dismissing {
                    if msg.message == WM_RBUTTONUP {
                        self.release(hwnd);
                        return Ok(None);
                    }
                    if (WM_MOUSEMOVE..=WM_MOUSEHWHEEL).contains(&msg.message)
                        || matches!(msg.message, WM_KEYDOWN | WM_KEYUP)
                    {
                        continue;
                    }
                }
                if self.modifiers() {
                    unsafe {
                        InvalidateRect(hwnd, null(), 0);
                    }
                }
                match msg.message {
                    WM_PAINT => {
                        self.paint(hwnd)?;
                        continue;
                    }
                    WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                        self.track(self.position(msg.lParam), hwnd);
                        double_click = (msg.message == WM_LBUTTONDBLCLK
                            && self.review.is_some_and(|r| {
                                matches!(
                                    r.hit(self.cursor),
                                    review::Hit::Move | review::Hit::Edge(..)
                                )
                            }))
                        .then_some(self.cursor);
                        self.begin();
                        unsafe {
                            SetCapture(hwnd);
                        }
                    }
                    WM_MOUSEMOVE => self.track(self.position(msg.lParam), hwnd),
                    WM_LBUTTONUP => {
                        self.track(self.position(msg.lParam), hwnd);
                        let quick = self.quick
                            && self.review.is_none()
                            && self.start.is_some()
                            && unsafe { GetAsyncKeyState(VK_SHIFT as i32) >= 0 };
                        let action = self.finish();
                        self.release(hwnd);
                        if quick && let Some(r) = self.review.as_ref().map(|review| review.area) {
                            return Ok(Some(r));
                        }
                        // Consume both halves of the second click. Releasing
                        // the selector on button-down would leak the trailing
                        // button-up to whichever application is underneath.
                        if double_click.take().is_some_and(|(x, y)| {
                            (x - self.cursor.0).abs().max((y - self.cursor.1).abs()) < 4
                        }) {
                            return Ok(self.selection());
                        }
                        match action {
                            Some(review::Action::Confirm) => return Ok(self.selection()),
                            Some(review::Action::Cancel) => return Ok(None),
                            Some(review::Action::Reset) => self.reset(),
                            _ => {}
                        }
                    }
                    WM_KEYDOWN | WM_SYSKEYDOWN if msg.wParam == VK_ESCAPE as usize => {
                        return Ok(None);
                    }
                    WM_KEYDOWN if msg.wParam == VK_RETURN as usize => {
                        if let Some(r) = self.selection().filter(|r| r.w >= 4 && r.h >= 4) {
                            return Ok(Some(r));
                        }
                    }
                    WM_KEYDOWN if msg.wParam == VK_TAB as usize => {
                        self.cycle(unsafe { GetAsyncKeyState(VK_SHIFT as i32) < 0 });
                    }
                    WM_KEYDOWN
                        if matches!(msg.wParam as u16, VK_R | VK_BACK) && self.review.is_some() =>
                    {
                        double_click = None;
                        self.release(hwnd);
                        self.reset();
                    }
                    WM_KEYDOWN
                        if self.arrows(
                            msg.wParam as u16,
                            if unsafe { GetAsyncKeyState(VK_SHIFT as i32) < 0 } {
                                10
                            } else {
                                1
                            },
                        ) => {}
                    WM_MOUSEWHEEL => self.wheel((msg.wParam >> 16) as i16 as i32),
                    WM_SYSKEYUP | WM_SYSKEYDOWN if msg.wParam == VK_MENU as usize => continue,
                    CANCEL => return Ok(None),
                    _ => {
                        unsafe {
                            TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                        continue;
                    }
                }
                self.update_cursor();
                unsafe {
                    InvalidateRect(hwnd, null(), 0);
                }
                continue;
            }
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

pub fn select() -> Result<Option<(Rect, RgbImage)>> {
    select_until_cancelled(&AtomicBool::new(false))
}

pub fn select_until_cancelled(cancelled: &AtomicBool) -> Result<Option<(Rect, RgbImage)>> {
    select_with_snap(cancelled, true)
}

pub fn select_with_snap(cancelled: &AtomicBool, snap: bool) -> Result<Option<(Rect, RgbImage)>> {
    select_at(cancelled, snap, None)
}
pub fn select_quick(cancelled: &AtomicBool, snap: bool) -> Result<Option<(Rect, RgbImage)>> {
    select_impl(cancelled, snap, None, true, None)
}
/// Resolve the actual owner when the mouse is released, not after OCR or an app switch.
pub fn select_for_reader(
    cancelled: &AtomicBool,
    snap: bool,
    owner: &mut Option<super::Anchor>,
) -> Result<Option<(Rect, RgbImage)>> {
    select_impl(cancelled, snap, None, true, Some(owner))
}
pub fn select_at(
    cancelled: &AtomicBool,
    snap: bool,
    suggested: Option<Rect>,
) -> Result<Option<(Rect, RgbImage)>> {
    select_impl(cancelled, snap, suggested, false, None)
}
fn select_impl(
    cancelled: &AtomicBool,
    snap: bool,
    suggested: Option<Rect>,
    quick: bool,
    owner: Option<&mut Option<super::Anchor>>,
) -> Result<Option<(Rect, RgbImage)>> {
    if cancelled.load(Ordering::Acquire) {
        return Ok(None);
    }
    let _dpi = ThreadDpi(unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)
    });
    let bounds = bounds();
    let mut scene = Scene::snapshot(bounds, snap)?;
    scene.quick = quick;
    // Leave the desktop before resolving the target application's HWND.
    if cancelled.load(Ordering::Acquire) {
        return Ok(None);
    }
    let selected = {
        let popup = Popup::new(bounds)?;
        if let Some(r) = suggested
            .map(|r| r.intersect(bounds))
            .filter(|r| r.w >= 4 && r.h >= 4)
        {
            let local = r.shifted(-bounds.x, -bounds.y);
            let cursor = scene.cursor;
            scene.track(local.center(), popup.0);
            scene.review = Some(review::Review::new(local, scene.monitor, scene.dpi));
            scene.restore_hint = true;
            scene.cursor = cursor;
        }
        let selection = scene.run(&popup, cancelled)?;
        if let (Some(local), Some(owner)) = (selection, owner)
            && !cancelled.load(Ordering::Acquire)
        {
            // Keep the foreground popup alive until the handoff. Moving it out of
            // the virtual desktop lets WindowFromPoint see the selected window.
            let hwnd = popup.0;
            let moved = unsafe {
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    bounds.x - 2,
                    bounds.y - 2,
                    1,
                    1,
                    SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOREDRAW,
                )
            } != 0;
            if moved {
                *owner = super::Anchor::at(local.shifted(bounds.x, bounds.y));
                if let Some(anchor) = owner.as_ref()
                    && unsafe { GetForegroundWindow() } == hwnd
                    && !cancelled.load(Ordering::Acquire)
                {
                    anchor.activate();
                }
            }
        }
        selection
    };
    if let Some(local) = selected {
        Ok(Some((
            local.shifted(bounds.x, bounds.y),
            scene.source.crop(local)?,
        )))
    } else {
        Ok(None)
    }
}

#[cfg(test)]
mod hidden_selector {
    use super::*;
    use image::{Rgb, RgbImage};
    #[test]
    fn reverse_drag_with_negative_origin() {
        let area = Rect::new(-600, -200, 400, 300);
        let dc = Screen::new().unwrap();
        let mut dib = Dib::new(&dc, area.w, area.h).unwrap();
        let mut dim = Dib::new(&dc, area.w, area.h).unwrap();
        let original = RgbImage::from_fn(area.w as u32, area.h as u32, |x, y| {
            Rgb([x as u8, y as u8, 130])
        });
        dib.set_rgb(&original, None).unwrap();
        dim.set_rgb(&original, None).unwrap();
        let mut scene = Scene {
            density: None,
            windows: vec![],
            review: None,
            restore_hint: false,
            locked: false,
            remainder: 0,
            source: dib,
            dim,
            back: Dib::new(&dc, area.w, area.h).unwrap(),
            bounds: area,
            start: None,
            cursor: (0, 0),
            enabled: false,
            held: false,
            quick: false,
            wait_modifier_release: false,
            dragging: true,
            hover: vec![],
            index: 0,
            monitor: Rect::new(0, 0, 400, 300),
            dpi: 96,
            last_probe: None,
        };
        scene.start = Some(scene.position((240 << 16) | 380));
        scene.cursor = scene.position((120 << 16) | 90);
        let crop = scene.rect().unwrap();
        assert_eq!(crop, Rect::new(90, 120, 290, 120));
        assert_eq!(crop.shifted(area.x, area.y), Rect::new(-510, -80, 290, 120));
        scene.compose().unwrap();
        let image = scene.source.crop(crop).unwrap();
        assert_eq!(*image.get_pixel(0, 0), Rgb([90, 120, 130]));
    }
}
