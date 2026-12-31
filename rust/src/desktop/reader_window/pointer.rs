//! The ink bitmap can be completely transparent between characters. A
//! separate input-only popup owns the reading area without touching its
//! pixels, taking keyboard focus or installing a button hook.
use super::{Anchor, Rect, checked};
use crate::desktop::{handle, pid};
use anyhow::{Context, Result};
use std::{
    io,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_CLASS_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM,
        },
        Graphics::Gdi::*,
        System::{
            LibraryLoader::GetModuleHandleW,
            SystemServices::{MK_LBUTTON, MK_MBUTTON, MK_RBUTTON, MK_XBUTTON1, MK_XBUTTON2},
        },
        UI::{
            Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture},
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

pub(super) const REVEAL: u32 = WM_APP + 484;
const BUTTONS: u32 = MK_LBUTTON | MK_RBUTTON | MK_MBUTTON | MK_XBUTTON1 | MK_XBUTTON2;

fn release(hwnd: HWND) {
    unsafe {
        if GetCapture() == hwnd {
            ReleaseCapture();
        }
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_ERASEBKGND => return 1,
            WM_PAINT => {
                ValidateRect(hwnd, null());
            }
            WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
            WM_NCHITTEST => return HTCLIENT as LRESULT,
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_MBUTTONDOWN | WM_MBUTTONDBLCLK
            | WM_RBUTTONDOWN | WM_RBUTTONDBLCLK | WM_XBUTTONDOWN | WM_XBUTTONDBLCLK => {
                if IsWindowVisible(hwnd) != 0 {
                    SetCapture(hwnd);
                    if matches!(msg, WM_RBUTTONDOWN | WM_RBUTTONDBLCLK) {
                        PostMessageW(hwnd, REVEAL, 0, 0);
                    }
                }
            }
            WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP | WM_XBUTTONUP => {
                if wp as u32 & BUTTONS == 0 {
                    release(hwnd);
                }
            }
            WM_CANCELMODE => release(hwnd),
            WM_CAPTURECHANGED | WM_MOUSEMOVE | WM_CONTEXTMENU | WM_CLOSE => {}
            // DefWindowProc maps side buttons to browser back/forward.
            WM_APPCOMMAND => return 1,
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
    matches!(msg, WM_XBUTTONDOWN | WM_XBUTTONUP | WM_XBUTTONDBLCLK) as LRESULT
}

struct Shape(HRGN);
impl Shape {
    fn new(r: Rect) -> Result<Self> {
        handle(
            unsafe { CreateRectRgn(r.x, r.y, r.right(), r.bottom()) },
            "无法创建阅读范围",
        )
        .map(Self)
    }
    fn combine(&self, rect: Rect, op: RGN_COMBINE_MODE) -> Result<()> {
        if rect.area() > 0 {
            let other = Self::new(rect)?;
            checked(
                unsafe { CombineRgn(self.0, self.0, other.0, op) },
                "无法合并阅读范围",
            )?;
        }
        Ok(())
    }
}
impl Drop for Shape {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.0);
        }
    }
}

pub(super) struct Surface {
    pub(super) hwnd: HWND,
    bounds: Option<Rect>,
    clip: Option<(Rect, Option<Rect>)>,
    regions: Vec<Rect>,
    excluded: Vec<Rect>,
}

impl Surface {
    pub(super) fn new() -> Result<Self> {
        let hwnd = unsafe {
            let class = WNDCLASSW {
                style: CS_DBLCLKS,
                hInstance: GetModuleHandleW(null()),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                lpfnWndProc: Some(proc),
                lpszClassName: w!("Chameleon.ReadingInput"),
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                return Err(io::Error::last_os_error()).context("无法注册阅读输入窗口");
            }
            handle(
                CreateWindowExW(
                    WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                    class.lpszClassName,
                    null(),
                    WS_POPUP,
                    0,
                    0,
                    1,
                    1,
                    null_mut(),
                    null_mut(),
                    class.hInstance,
                    null(),
                ),
                "无法创建阅读输入窗口",
            )?
        };
        Ok(Self {
            hwnd,
            bounds: None,
            clip: None,
            regions: Vec::new(),
            excluded: Vec::new(),
        })
    }
    pub(super) fn regions(&mut self, regions: Vec<Rect>) {
        if self.regions != regions {
            self.regions = regions;
            self.clip = None;
        }
    }
    pub(super) fn exclude(&mut self, excluded: &[Rect]) {
        if self.excluded != excluded {
            self.excluded = excluded.to_vec();
            self.clip = None;
        }
    }
    pub(super) fn show(
        &mut self,
        ink: HWND,
        area: Rect,
        visible: Rect,
        gap: Option<Rect>,
    ) -> Result<()> {
        let local = visible.shifted(-area.x, -area.y);
        if self.clip != Some((local, gap)) {
            let shape = if self.regions.is_empty() {
                Shape::new(local)?
            } else {
                let shape = Shape::new(Rect::default())?;
                for r in &self.regions {
                    shape.combine(local.intersect(*r), RGN_OR)?;
                }
                shape
            };
            for &r in self.excluded.iter().chain(gap.as_ref()) {
                shape.combine(local.intersect(r), RGN_DIFF)?;
            }
            checked(
                unsafe { SetWindowRgn(self.hwnd, shape.0, 0) },
                "无法裁剪阅读输入窗口",
            )?;
            std::mem::forget(shape); // SetWindowRgn now owns this HRGN.
            self.clip = Some((local, gap));
        }
        if self.bounds != Some(area) || unsafe { IsWindowVisible(self.hwnd) } == 0 {
            // Immediately below the click-through ink. Inset toolbar buttons
            // and their tooltips stay above both windows.
            checked(
                unsafe {
                    SetWindowPos(
                        self.hwnd,
                        ink,
                        area.x,
                        area.y,
                        area.w,
                        area.h,
                        SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOOWNERZORDER,
                    )
                },
                "无法定位阅读输入窗口",
            )?;
            self.bounds = Some(area);
        }
        Ok(())
    }
    pub(super) fn hide(&mut self) {
        if self.bounds.take().is_some() {
            release(self.hwnd);
            unsafe {
                ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }
    pub(super) fn accepts(&self, msg: &MSG) -> bool {
        self.bounds.is_some() && msg.hwnd == self.hwnd
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        self.hide();
        unsafe {
            DestroyWindow(self.hwnd);
        }
    }
}

/// With inactive-window scrolling enabled Windows can deliver a wheel event
/// to this popup even when paging is off. Return only that wheel message to
/// the verified foreground client's own child under the pointer.
pub(super) fn host_wheel(owner: Anchor, msg: &MSG) {
    let root = owner.hwnd as HWND;
    let (x, y) = super::wheel::point(msg.lParam);
    if !matches!(msg.message, WM_MOUSEWHEEL | WM_MOUSEHWHEEL)
        || unsafe { GetForegroundWindow() } != root
        || !owner.alive()
    {
        return;
    }
    let mut target = root;
    unsafe {
        for _ in 0..32 {
            let mut pt = POINT { x, y };
            if ScreenToClient(target, &mut pt) == 0 {
                return;
            }
            let child = ChildWindowFromPointEx(
                target,
                pt,
                CWP_SKIPDISABLED | CWP_SKIPINVISIBLE | CWP_SKIPTRANSPARENT,
            );
            if child.is_null() || child == target || pid(child) != owner.pid {
                break;
            }
            target = child;
        }
        if GetForegroundWindow() == root
            && GetAncestor(target, GA_ROOT) == root
            && pid(target) == owner.pid
        {
            PostMessageW(target, msg.message, msg.wParam, msg.lParam);
        }
    }
}
