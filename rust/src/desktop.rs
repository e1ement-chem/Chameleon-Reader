//! Win32 screen access and the native reader. All coordinates here
//! are physical desktop pixels and may have negative origins.
mod chrome;
mod guard;
mod keys;
mod labels;
pub mod privacy;
mod reader_window;
mod scan_progress;
mod scenes;
mod tracking;
mod visibility;
pub use scan_progress::ScanProgress;
pub use scenes::Placement;
pub use tracking::confirm_reattach;
mod selector;
pub use keys::{Action, Hotkeys, KEY_COUNT, Status, Tray, duplicate_keys, valid_key};
pub use reader_window::{
    DirectAction, DirectFrame, DirectLine, Presentation, ReaderWindow, WheelAccumulator,
    motion_unavailable, wheel_unavailable,
};
pub use selector::{
    select, select_at, select_for_reader, select_quick, select_until_cancelled, select_with_snap,
};

use crate::model::Rect;
use anyhow::{Context, Result, ensure};
use image::RgbImage;
use std::ffi::c_void;
use std::io;
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT, SIZE},
    Graphics::{Dwm::DwmFlush, Gdi::*},
    System::Threading::GetCurrentThreadId,
    UI::{HiDpi::*, WindowsAndMessaging::*},
};
use windows_sys::core::w;

/// Invoke before creating the editor's first window. With a PMv2 manifest
/// the program already has this setting, so access denied is harmless.
pub fn dpi_aware() {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

fn checked(result: i32, operation: &'static str) -> Result<()> {
    if result == 0 {
        return Err(io::Error::last_os_error()).context(operation);
    }
    Ok(())
}

fn handle<T>(ptr: *mut T, operation: &'static str) -> Result<*mut T> {
    if ptr.is_null() || ptr as isize == -1 {
        return Err(io::Error::last_os_error()).context(operation);
    }
    Ok(ptr)
}

fn bounds() -> Rect {
    unsafe {
        Rect::new(
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    }
}

/// The DC is acquired and released on the same thread. Raw HANDLEs intentionally
/// keep these owning objects !Send, including the DIB and the layered window.
struct Screen(HDC);
impl Screen {
    fn new() -> Result<Self> {
        Ok(Self(handle(unsafe { GetDC(null_mut()) }, "无法访问桌面")?))
    }
}
impl Drop for Screen {
    fn drop(&mut self) {
        unsafe {
            ReleaseDC(null_mut(), self.0);
        }
    }
}

/// A top-down 32-bit DIB and the DC into which it is selected.
/// A pixel is a little-endian BGRA u32 with no row padding.
struct Dib {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    ptr: *mut u32,
    w: i32,
    h: i32,
}
impl Dib {
    fn new(screen: &Screen, w: i32, h: i32) -> Result<Self> {
        Self::compatible(screen.0, w, h)
    }
    fn compatible(dc: HDC, w: i32, h: i32) -> Result<Self> {
        ensure!(
            (1..=32768).contains(&w)
                && (1..=32768).contains(&h)
                && i64::from(w) * i64::from(h) <= 150_000_000,
            "选区大小无效或选区过大"
        );
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        // Drop also handles partially constructed DIBs on any error path.
        unsafe {
            let mut dib = Self {
                dc: handle(CreateCompatibleDC(dc), "无法创建图像设备上下文")?,
                bitmap: null_mut(),
                old: null_mut(),
                ptr: null_mut(),
                w,
                h,
            };
            let mut pixels: *mut c_void = null_mut();
            dib.bitmap = handle(
                CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut pixels, null_mut(), 0),
                "无法分配屏幕图像",
            )?;
            dib.ptr = handle(pixels.cast::<u32>(), "屏幕图像为空")?;
            dib.old = handle(SelectObject(dib.dc, dib.bitmap), "无法绑定屏幕图像")?;
            Ok(dib)
        }
    }

    fn snapshot(screen: &Screen, r: Rect) -> Result<Self> {
        Self::capture(screen, r, true)
    }
    fn capture(screen: &Screen, r: Rect, include_layers: bool) -> Result<Self> {
        let dib = Self::new(screen, r.w, r.h)?;
        unsafe {
            DwmFlush();
            checked(
                BitBlt(
                    dib.dc,
                    0,
                    0,
                    r.w,
                    r.h,
                    screen.0,
                    r.x,
                    r.y,
                    if include_layers {
                        SRCCOPY | CAPTUREBLT
                    } else {
                        SRCCOPY
                    },
                ),
                "无法截取选区",
            )?;
            checked(GdiFlush(), "无法同步屏幕图像")?;
        }
        Ok(dib)
    }

    fn pixels(&self) -> &[u32] {
        // SAFETY: DIB allocation above has exactly w*h aligned pixels. All GDI
        // writes are flushed before the caller reads or changes this buffer.
        unsafe { std::slice::from_raw_parts(self.ptr, self.w as usize * self.h as usize) }
    }

    fn pixels_mut(&mut self) -> &mut [u32] {
        unsafe { std::slice::from_raw_parts_mut(self.ptr, self.w as usize * self.h as usize) }
    }

    fn crop(&self, r: Rect) -> Result<RgbImage> {
        ensure!(
            r.x >= 0
                && r.y >= 0
                && r.w > 0
                && r.h > 0
                && r.right() <= self.w
                && r.bottom() <= self.h,
            "截图范围超出桌面"
        );
        let input = self.pixels();
        let mut image = RgbImage::new(r.w as u32, r.h as u32);
        for (j, dst) in image
            .as_mut()
            .chunks_exact_mut(r.w as usize * 3)
            .enumerate()
        {
            let x = (r.y as usize + j) * self.w as usize + r.x as usize;
            for (&pixel, out) in input[x..x + r.w as usize]
                .iter()
                .zip(dst.chunks_exact_mut(3))
            {
                let [b, g, r, _] = pixel.to_le_bytes();
                out.copy_from_slice(&[r, g, b]);
            }
        }
        Ok(image)
    }

    fn set_rgb(&mut self, img: &RgbImage, mask_from: Option<&RgbImage>) -> Result<()> {
        ensure!(
            img.dimensions() == (self.w as u32, self.h as u32),
            "图片尺寸与像素缓冲区不一致"
        );
        if let Some(base) = mask_from {
            ensure!(
                base.dimensions() == img.dimensions(),
                "遮罩和原图尺寸不匹配"
            );
            for ((dest, pixel), original) in self
                .pixels_mut()
                .iter_mut()
                .zip(img.pixels())
                .zip(base.pixels())
            {
                let [r, g, b] = pixel.0;
                *dest = if pixel == original {
                    0
                } else {
                    u32::from_le_bytes([b, g, r, 255])
                };
            }
        } else {
            for (dest, pixel) in self.pixels_mut().iter_mut().zip(img.pixels()) {
                let [r, g, b] = pixel.0;
                *dest = u32::from_le_bytes([b, g, r, 255]);
            }
        }
        Ok(())
    }

    // The whole captured rectangle is normally opaque. Let the underlying
    // app paint each unchecked text box even if it changes during reading.
    fn exclude(&mut self, boxes: &[Rect]) {
        let bounds = Rect::new(0, 0, self.w, self.h);
        let pixels = self.pixels_mut();
        for area in boxes {
            let r = area.intersect(bounds);
            if r.w == 0 {
                continue;
            }
            for y in r.y..r.bottom() {
                let start = y as usize * bounds.w as usize + r.x as usize;
                pixels[start..start + r.w as usize].fill(0);
            }
        }
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            if !self.old.is_null() {
                SelectObject(self.dc, self.old);
            }
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
            DeleteDC(self.dc);
        }
    }
}

pub fn capture(region: Rect) -> Result<RgbImage> {
    ensure!(
        region == region.intersect(bounds()),
        "选区超出屏幕边界，请重新框选"
    );
    let frame = Dib::snapshot(&Screen::new()?, region)?;
    frame.crop(Rect::new(0, 0, region.w, region.h))
}

fn window_at(region: Rect) -> HWND {
    let (x, y) = region.center();
    unsafe {
        let hwnd = WindowFromPoint(POINT { x, y });
        if hwnd.is_null() {
            return hwnd;
        }
        let root = GetAncestor(hwnd, GA_ROOT);
        if root.is_null() { hwnd } else { root }
    }
}

fn window_rect(hwnd: HWND) -> Option<Rect> {
    let mut area = RECT::default();
    if hwnd.is_null() || unsafe { GetWindowRect(hwnd, &mut area) } == 0 {
        return None;
    }
    Some(Rect::new(
        area.left,
        area.top,
        area.right - area.left,
        area.bottom - area.top,
    ))
}

fn pid(hwnd: HWND) -> u32 {
    let mut id = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut id);
    }
    id
}

/// Bind every native picker to the reader's main window. This keeps shell
/// modality, taskbar activation and minimize/restore in the same window group.
pub fn file_picker<T>(editor: isize, show: impl FnOnce(rfd::FileDialog) -> T) -> T {
    use raw_window_handle::{
        DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawWindowHandle,
        Win32WindowHandle, WindowHandle,
    };
    use std::num::NonZeroIsize;
    struct Parent(NonZeroIsize);
    impl HasWindowHandle for Parent {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            let raw = RawWindowHandle::Win32(Win32WindowHandle::new(self.0));
            // SAFETY: this is our live, UI-thread editor. The synchronous
            // dialog is opened before the enclosing UI callback returns.
            Ok(unsafe { WindowHandle::borrow_raw(raw) })
        }
    }
    impl HasDisplayHandle for Parent {
        fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
            Ok(DisplayHandle::windows())
        }
    }
    let picker = rfd::FileDialog::new();
    if let Some(raw) = NonZeroIsize::new(editor)
        && pid(editor as HWND) == std::process::id()
    {
        let _guard = privacy::Modal::start(editor as HWND);
        show(picker.set_parent(&Parent(raw)))
    } else {
        show(picker)
    }
}

/// Bring the given editor or target HWND to the foreground. Windows is free to
/// reject the request if the user has switched applications in the meantime.
pub fn foreground(hwnd: isize) {
    if hwnd != 0 {
        unsafe {
            SetForegroundWindow(hwnd as HWND);
        }
    }
}

// Winit re-applies its cached extended flags when changing topmost level.
// Preserve the user's taskbar preference on this editor HWND only.
unsafe extern "system" fn tray_window_style(
    hwnd: HWND,
    msg: u32,
    wp: usize,
    lp: isize,
    id: usize,
    _: usize,
) -> isize {
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass};
    unsafe {
        if msg == WM_STYLECHANGING && wp as i32 == GWL_EXSTYLE && lp != 0 {
            let change = &mut *(lp as *mut STYLESTRUCT);
            change.styleNew = (change.styleNew & !WS_EX_APPWINDOW) | WS_EX_TOOLWINDOW;
        }
        if msg == WM_SYSCOMMAND && (wp as u32 & 0xfff0) == SC_MINIMIZE {
            ShowWindow(hwnd, SW_HIDE);
            return 0;
        }
        if msg == WM_SYSCOMMAND && (wp as u32 & 0xfff0) == SC_RESTORE && IsWindowVisible(hwnd) == 0
        {
            ShowWindow(
                hwnd,
                if IsIconic(hwnd) != 0 {
                    SW_RESTORE
                } else {
                    SW_SHOW
                },
            );
            return 0;
        }
        if msg == WM_NCDESTROY {
            RemoveWindowSubclass(hwnd, Some(tray_window_style), id);
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

/// Toggle the taskbar button on our own borderless top-level window. Changing
/// a visible window's shell eligibility requires a hide/show transition.
pub fn set_taskbar(hwnd: isize, show: bool) {
    let h = hwnd as HWND;
    if h.is_null() || pid(h) != std::process::id() {
        return;
    }
    use windows_sys::Win32::UI::Shell::{RemoveWindowSubclass, SetWindowSubclass};
    unsafe {
        if show {
            RemoveWindowSubclass(h, Some(tray_window_style), 1);
        } else {
            SetWindowSubclass(h, Some(tray_window_style), 1, 0);
        }
        let old = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
        let flags = if show {
            (old & !WS_EX_TOOLWINDOW) | WS_EX_APPWINDOW
        } else {
            (old & !WS_EX_APPWINDOW) | WS_EX_TOOLWINDOW
        };
        if old == flags {
            return;
        }
        let was_visible = IsWindowVisible(h) != 0 && IsIconic(h) == 0;
        if was_visible {
            ShowWindow(h, SW_HIDE);
        }
        SetWindowLongPtrW(h, GWL_EXSTYLE, flags as isize);
        SetWindowPos(
            h,
            null_mut(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
        if was_visible {
            ShowWindow(h, SW_SHOW);
        }
    }
}

// The optional free-reader rail is a non-activating owned window. Hide
// it at the same time as its owner, even from the hotkey thread.
fn hide_free_rail(h: HWND) {
    unsafe {
        let mut rail = FindWindowExW(
            null_mut(),
            null_mut(),
            windows_sys::core::w!("Chameleon.FreeRail"),
            null(),
        );
        while !rail.is_null() {
            if GetWindow(rail, GW_OWNER) == h && pid(rail) == std::process::id() {
                if GetWindowThreadProcessId(rail, null_mut()) == GetCurrentThreadId() {
                    ShowWindow(rail, SW_HIDE);
                } else {
                    ShowWindowAsync(rail, SW_HIDE);
                }
                break;
            }
            rail = FindWindowExW(
                null_mut(),
                rail,
                windows_sys::core::w!("Chameleon.FreeRail"),
                null(),
            );
        }
    }
}

pub fn hide_editor(hwnd: isize) {
    let h = hwnd as HWND;
    if hwnd == 0 || pid(h) != std::process::id() {
        return;
    }
    hide_free_rail(h);
    unsafe {
        if GetWindowThreadProcessId(h, null_mut()) == GetCurrentThreadId() {
            ShowWindow(h, SW_HIDE);
            DwmFlush();
        } else {
            ShowWindowAsync(h, SW_HIDE);
        }
    }
}

/// Only affect dialogs owned by this process's editor. Use the Windows
/// owner chain even on a desktop where the picker has never been active.
fn editor_popup(editor: isize) -> Option<HWND> {
    let h = editor as HWND;
    if h.is_null() || pid(h) != std::process::id() {
        return None;
    }
    unsafe {
        [GetWindow(h, GW_ENABLEDPOPUP), GetLastActivePopup(h)]
            .into_iter()
            .find(|&p| {
                !p.is_null()
                    && p != h
                    && pid(p) == std::process::id()
                    && GetAncestor(p, GA_ROOTOWNER) == h
            })
    }
}
pub fn cancel_picker(editor: isize) {
    if let Some(modal) = editor_popup(editor) {
        unsafe {
            PostMessageW(modal, WM_CANCELMODE, 0, 0);
            PostMessageW(modal, WM_CLOSE, 0, 0);
        }
    }
}
pub fn show_picker(editor: isize, show: bool) {
    let owner = editor as HWND;
    if owner.is_null() || pid(owner) != std::process::id() {
        return;
    }
    if let Some(h) = editor_popup(editor) {
        unsafe {
            ShowWindowAsync(h, if show { SW_SHOW } else { SW_HIDE });
        }
    }
}

fn tray_only(hwnd: HWND) -> bool {
    unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0 }
}

/// Keep the regular taskbar button only when the user has opted into one.
/// Minimized tool windows otherwise become small title bars on the desktop.
pub fn minimize_editor(hwnd: isize) -> bool {
    let h = hwnd as HWND;
    if hwnd == 0 || pid(h) != std::process::id() {
        return false;
    }
    unsafe {
        if tray_only(h) {
            ShowWindow(h, SW_HIDE);
            return IsWindowVisible(h) == 0;
        }
        if IsIconic(h) == 0 {
            ShowWindow(h, SW_MINIMIZE);
        }
        IsWindowVisible(h) != 0 && IsIconic(h) != 0
    }
}

/// Wake the existing event loop without bringing it to the foreground.
/// Redraw requests alone are coalesced by Windows for invisible HWNDs.
pub fn pulse(hwnd: isize) {
    if hwnd != 0 && pid(hwnd as HWND) == std::process::id() {
        unsafe {
            PostMessageW(hwnd as HWND, WM_PAINT, 0, 0);
        }
    }
}
pub fn park_editor(hwnd: isize) {
    let h = hwnd as HWND;
    if hwnd == 0 || pid(h) != std::process::id() {
        return;
    }
    hide_free_rail(h);
    unsafe {
        if tray_only(h) {
            hide_editor(hwnd);
            // Hidden eframe windows do not receive redraws automatically.
            // Finish the pending UI transaction without revealing any pixels.
            pulse(hwnd);
            return;
        }
        if IsIconic(h) == 0 || IsWindowVisible(h) == 0 {
            if GetWindowThreadProcessId(h, null_mut()) == GetCurrentThreadId() {
                ShowWindow(h, SW_SHOWMINNOACTIVE);
            } else {
                ShowWindowAsync(h, SW_SHOWMINNOACTIVE);
            }
        }
    }
}
pub fn editor_open(hwnd: isize) -> bool {
    let h = hwnd as HWND;
    hwnd != 0 && unsafe { IsWindowVisible(h) != 0 && IsIconic(h) == 0 }
}

pub fn minimized(hwnd: isize) -> bool {
    hwnd != 0 && unsafe { IsIconic(hwnd as HWND) != 0 || IsWindowVisible(hwnd as HWND) == 0 }
}

pub fn restore(hwnd: isize) {
    let h = hwnd as HWND;
    if hwnd == 0 || pid(h) != std::process::id() {
        return;
    }
    unsafe {
        let cmd = if IsIconic(h) != 0 {
            SW_RESTORE
        } else {
            SW_SHOW
        };
        if GetWindowThreadProcessId(h, null_mut()) != GetCurrentThreadId() {
            // Never wait for the editor's message pump from a thread it may
            // be joining. The UI completes the foreground change on receipt.
            ShowWindowAsync(h, cmd);
            PostMessageW(h, WM_PAINT, 0, 0);
            return;
        }
        ShowWindow(h, cmd);
        SetForegroundWindow(h);
        RedrawWindow(
            h,
            null(),
            null_mut(),
            RDW_INVALIDATE | RDW_INTERNALPAINT | RDW_ALLCHILDREN,
        );
    }
}

/// Clicking the launcher a second time should return to the current document.
/// Only a controller belonging to this executable on this desktop qualifies.
pub fn recall_editor() -> bool {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
        },
    };
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let mut last = null_mut();
    let mut path = vec![0u16; 32768];
    // SAFETY: FindWindowEx only visits top-level windows on this desktop.
    // Each process handle is closed before any success or failure branch.
    unsafe {
        loop {
            let h = FindWindowExW(null_mut(), last, w!("Chameleon.Shortcuts"), null());
            if h.is_null() || h == last {
                return false;
            }
            last = h;
            let id = pid(h);
            if id == 0 || id == std::process::id() {
                continue;
            }
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
            if process.is_null() {
                continue;
            }
            let mut len = path.len() as u32;
            let ok = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut len);
            CloseHandle(process);
            if ok == 0
                || exe != std::ffi::OsString::from_wide(&path[..len as usize])
                || pid(h) != id
            {
                continue;
            }
            AllowSetForegroundWindow(id);
            if keys::request_edit(h as isize) {
                return true;
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Anchor {
    hwnd: isize,
    pid: u32,
    original: Rect,
    dpi: u32,
}
impl Anchor {
    /// Only requested when the user explicitly saves a local scene preview.
    pub fn scene_title(self) -> String {
        if !self.alive() {
            return String::new();
        }
        let mut title = [0u16; 192];
        let n =
            unsafe { GetWindowTextW(self.hwnd as HWND, title.as_mut_ptr(), title.len() as i32) };
        String::from_utf16_lossy(&title[..n.max(0) as usize])
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub fn relative(&self, region: Rect) -> Option<Rect> {
        let r = window_rect(self.hwnd as HWND)?;
        Some(region.shifted(-r.x, -r.y))
    }
    pub fn dpi(&self) -> u32 {
        self.dpi
    }

    /// Resolve after hiding the selector so the anchor is always a target app.
    pub fn at(region: Rect) -> Option<Self> {
        let point = |r: Rect| {
            let hwnd = window_at(r);
            let original = window_rect(hwnd)?;
            let id = pid(hwnd);
            if id == 0 || id == std::process::id() {
                return None;
            }
            Some(Self {
                hwnd: hwnd as isize,
                pid: id,
                original,
                dpi: unsafe { GetDpiForWindow(hwnd) },
            })
        };
        Self::for_region(region, point)
    }

    // A tooltip under the centre can belong to a different top-level
    // window. Only fall back to a surrounding window if it contains the
    // selection and at least three inset corners agree on its identity.
    fn for_region(region: Rect, point: impl Fn(Rect) -> Option<Self>) -> Option<Self> {
        let covers = |a: &Anchor| a.original.intersect(region) == region;
        if let Some(owner) = point(region).filter(covers) {
            return Some(owner);
        }
        if region.w < 6 || region.h < 6 {
            return None;
        }
        let corners = [region.x + 2, region.right() - 3].map(|x| {
            [region.y + 2, region.bottom() - 3].map(|y| point(Rect::new(x, y, 1, 1)).filter(covers))
        });
        let hits = || corners.iter().flatten().flatten();
        hits()
            .find(|a| hits().filter(|b| a.same_owner(b)).count() >= 3)
            .copied()
    }

    pub fn alive(&self) -> bool {
        let h = self.hwnd as HWND;
        unsafe { IsWindow(h) != 0 && pid(h) == self.pid }
    }

    pub fn activate(&self) {
        if self.alive() {
            foreground(self.hwnd);
        }
    }

    /// Called only for an explicit workbench action. A minimized target is
    /// not represented on the desktop, so first ask Windows to restore it.
    /// Use the asynchronous API for a potentially busy foreign GUI thread.
    pub fn activate_for_reading(&self) {
        let h = self.hwnd as HWND;
        if self.alive() && unsafe { IsIconic(h) != 0 } {
            unsafe {
                ShowWindowAsync(h, SW_SHOWNOACTIVATE);
            }
        }
        if privacy::input_desktop() {
            self.activate();
        }
    }

    /// Used only for image-verified recovery inside the original client.
    /// A different monitor scale requires a fresh layout.
    fn resized(&self) -> Option<Self> {
        let h = self.hwnd as HWND;
        if !self.alive() || !visibility::visible(h) || unsafe { GetDpiForWindow(h) } != self.dpi {
            return None;
        }
        Some(Self {
            original: window_rect(h)?,
            ..*self
        })
    }

    /// Only translation is safe. A resize or DPI change invalidates the layout.
    pub fn point(&self, region: Rect, foreground: bool) -> Option<(i32, i32)> {
        let h = self.hwnd as HWND;
        if !self.alive() {
            return None;
        }
        unsafe {
            if IsIconic(h) != 0
                || IsWindowVisible(h) == 0
                || (foreground && GetForegroundWindow() != h)
                || GetDpiForWindow(h) != self.dpi
            {
                return None;
            }
        }
        let current = window_rect(h)?;
        if current.w != self.original.w || current.h != self.original.h {
            return None;
        }
        Some((
            region.x + current.x - self.original.x,
            region.y + current.y - self.original.y,
        ))
    }

    /// A smart restore may examine only this foreground application's
    /// visible client area. Never enlarge the search to the virtual desktop.
    pub fn search_bounds(&self) -> Option<Rect> {
        let h = self.hwnd as HWND;
        if !self.alive() || unsafe { GetForegroundWindow() != h || IsIconic(h) != 0 } {
            return None;
        }
        let mut client = RECT::default();
        let mut pt = POINT::default();
        if unsafe { GetClientRect(h, &mut client) } == 0
            || unsafe { ClientToScreen(h, &mut pt) } == 0
        {
            return None;
        }
        let area = Rect::new(
            pt.x,
            pt.y,
            client.right - client.left,
            client.bottom - client.top,
        )
        .intersect(bounds());
        (area.w >= 16 && area.h >= 16 && (area.w as u64 * area.h as u64) <= 25_000_000)
            .then_some(area)
    }
    pub fn same_owner(&self, other: &Anchor) -> bool {
        self.pid == other.pid && self.hwnd == other.hwnd
    }
    /// A full-region safety check for a physical, screen-relative crop.
    /// Reject a moved or resized anchor and any visible top-level window
    /// crossing the selection, even when its centre and each corner still
    /// hit the intended application.
    pub fn unobscured(&self, region: Rect) -> bool {
        visibility::check(self, region)
    }
    pub fn unobstructed(&self, rect: Rect) -> bool {
        self.alive()
            && window_at(rect) == self.hwnd as HWND
            && [rect.x + 2, rect.right() - 3].iter().all(|&x| {
                [rect.y + 2, rect.bottom() - 3]
                    .iter()
                    .all(|&y| window_at(Rect::new(x, y, 1, 1)) == self.hwnd as HWND)
            })
    }
}

/// Independent, non-activating, click-through layered window. No resizing or
/// resampling passes through the UI renderer.
pub struct Overlay {
    hwnd: HWND,
    position: Option<(i32, i32)>,
    visible: bool,
    protected: bool,
}
enum Surface<'a> {
    Replacement {
        base: Option<&'a RgbImage>,
        guard: Option<&'a image::GrayImage>,
    },
    Ink(&'a image::GrayImage, [u8; 3]),
}
impl Overlay {
    pub fn new() -> Result<Self> {
        Self::create(false)
    }
    fn test_card() -> Result<Self> {
        Self::create(true)
    }
    fn create(test: bool) -> Result<Self> {
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOPMOST,
                w!("STATIC"),
                if test {
                    w!("变色龙 · 测试色块")
                } else {
                    w!("变色龙 · 原位覆盖")
                },
                WS_POPUP,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            )
        };
        let hwnd = handle(hwnd, "无法创建覆盖窗口")?;
        let protected = !test && privacy::reader(hwnd);
        Ok(Self {
            hwnd,
            protected,
            position: None,
            visible: false,
        })
    }

    pub fn update(
        &mut self,
        img: &RgbImage,
        x: i32,
        y: i32,
        mask_from: Option<&RgbImage>,
        excluded: &[Rect],
    ) -> Result<()> {
        self.update_with_alpha(
            img,
            (x, y),
            Surface::Replacement {
                base: mask_from,
                guard: None,
            },
            excluded,
            255,
        )
    }

    fn update_with_alpha(
        &mut self,
        img: &RgbImage,
        (x, y): (i32, i32),
        surface: Surface<'_>,
        excluded: &[Rect],
        alpha: u8,
    ) -> Result<()> {
        let screen = Screen::new()?;
        let mut dib = Dib::new(&screen, img.width() as i32, img.height() as i32)?;
        match surface {
            Surface::Replacement { base, guard } => dib.set_layer(img, base, guard, excluded)?,
            Surface::Ink(coverage, color) => dib.set_ink(coverage, color, excluded)?,
        }
        let dst = POINT { x, y };
        let size = SIZE {
            cx: dib.w,
            cy: dib.h,
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: alpha,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            checked(
                UpdateLayeredWindow(
                    self.hwnd,
                    screen.0,
                    &dst,
                    &size,
                    dib.dc,
                    &POINT::default(),
                    0,
                    &blend,
                    ULW_ALPHA,
                ),
                "无法绘制覆盖窗口",
            )?;
        }
        #[cfg(test)]
        guard::checks::published(self.hwnd, &dib, alpha);
        self.position = Some((x, y));
        Ok(())
    }

    pub fn show(&mut self, x: i32, y: i32) -> Result<()> {
        ensure!(self.position.is_some(), "请先生成需要覆盖的图像");
        if self.visible
            && self.position == Some((x, y))
            && unsafe { IsWindowVisible(self.hwnd) != 0 }
        {
            return Ok(());
        }
        unsafe {
            checked(
                SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    x,
                    y,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOSIZE,
                ),
                "无法显示覆盖窗口",
            )?;
        }
        self.position = Some((x, y));
        #[cfg(test)]
        if !self.visible {
            tracking::private::SHOWS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        self.visible = true;
        Ok(())
    }

    pub fn hide(&mut self) {
        if self.visible {
            unsafe {
                ShowWindow(self.hwnd, SW_HIDE);
            }
            #[cfg(test)]
            tracking::private::HIDES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.visible = false;
        }
    }
}
impl Drop for Overlay {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.hwnd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    #[test]
    fn dib_roundtrip_and_mask() {
        let screen = Screen::new().unwrap();
        let mut dib = Dib::new(&screen, 19, 11).unwrap();
        let original = RgbImage::from_fn(19, 11, |x, y| Rgb([x as u8, y as u8, (x * y) as u8]));
        dib.set_rgb(&original, None).unwrap();
        assert_eq!(dib.crop(Rect::new(0, 0, 19, 11)).unwrap(), original);
        assert_eq!(
            dib.crop(Rect::new(4, 3, 8, 6)).unwrap().get_pixel(2, 1),
            original.get_pixel(6, 4)
        );
        assert!(dib.crop(Rect::new(0, 0, 20, 11)).is_err());
        let mut changed = original.clone();
        changed.put_pixel(18, 10, Rgb([250, 20, 30]));
        dib.set_rgb(&changed, Some(&original)).unwrap();
        assert!(dib.pixels()[..208].iter().all(|pixel| *pixel == 0));
        assert_eq!(dib.pixels()[208].to_le_bytes(), [30, 20, 250, 255]);
        dib.set_rgb(&original, None).unwrap();
        dib.exclude(&[Rect::new(-1, 3, 9, 3), Rect::new(30, 0, 4, 10)]);
        for (i, &pixel) in dib.pixels().iter().enumerate() {
            let excluded = (3..6).contains(&(i / 19)) && i % 19 < 8;
            assert_eq!(pixel == 0, excluded);
        }
    }
}

#[cfg(test)]
mod hidden_harness {
    use super::*;
    use std::sync::{Arc, mpsc};
    use std::time::Duration;
    #[test]
    fn native_controller_hidden_lifecycle() {
        let (send, recv) = mpsc::channel();
        let reader = ReaderWindow::new(move || {
            let _ = send.send(());
        })
        .unwrap();
        let host = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("synthetic"),
                WS_POPUP,
                0,
                0,
                80,
                50,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            )
        };
        assert!(!host.is_null());
        let region = Rect::new(12, 10, 50, 27);
        let a = Anchor {
            hwnd: host as isize,
            pid: pid(host),
            original: window_rect(host).unwrap(),
            dpi: unsafe { GetDpiForWindow(host) },
        };
        assert!(a.alive());
        assert!(a.point(region, false).is_none());
        let img = RgbImage::new(50, 27);
        reader.update(img.clone(), region, Some(a), None).unwrap();
        reader.toggle();
        reader
            .update(img.clone(), region, Some(a), Some(Arc::new(img.clone())))
            .unwrap();
        reader.toggle();
        reader.hide();
        assert!(reader.error().is_none());
        reader.update(img.clone(), region, Some(a), None).unwrap();
        unsafe {
            DestroyWindow(host);
        }
        recv.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(reader.error().is_some());
        assert!(reader.error().is_none());
        reader.hide();
        assert!(reader.update(img.clone(), region, Some(a), None).is_err());
        assert!(
            reader
                .update(RgbImage::new(10, 10), region, None, None)
                .is_err()
        );
        reader.hide();
    }
}

#[cfg(test)]
mod owner_checks {
    use super::*;

    #[test]
    fn centre_tooltip_can_yield_to_one_surrounding_window_but_never_two() {
        let area = Rect::new(-150, 100, 110, 90);
        let main = Anchor {
            hwnd: 10,
            pid: 5,
            original: Rect::new(-200, 0, 200, 200),
            dpi: 96,
        };
        let tip = Anchor {
            hwnd: 23,
            original: Rect::new(-130, 115, 65, 35),
            ..main
        };
        let other = Anchor { hwnd: 11, ..main };
        let found = Anchor::for_region(area, |p| Some(if p == area { tip } else { main }));
        assert!(found.is_some_and(|owner| owner.same_owner(&main)));
        assert!(
            Anchor::for_region(area, |p| Some(if p == area {
                tip
            } else if p.x < -100 {
                main
            } else {
                other
            }))
            .is_none()
        );
        assert!(Anchor::for_region(area, |_| Some(tip)).is_none());
        assert!(Anchor::for_region(area, |p| if p == area { Some(main) } else { None }).is_some());
    }
}
