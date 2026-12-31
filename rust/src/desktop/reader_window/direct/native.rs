//! Native surfaces live exclusively on the reader's message thread. The
//! input window has no redirection bitmap at all. Its input region and the
//! premultiplied decoration bitmap are distinct: no 1/255 alpha wash is
//! ever needed over the text in order to make the overlay clickable.
use super::geometry::{Display, Hit, Layout, Point};
use super::state::State;
use super::{DirectAction as Action, DirectFrame, Rect, paint};
use crate::desktop::{Dib, Screen, checked, handle};
use anyhow::{Context, Result, ensure};
use std::{
    collections::VecDeque,
    io,
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_CLASS_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, SIZE,
            WPARAM,
        },
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            Input::KeyboardAndMouse::{
                GetCapture, GetFocus, GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_A,
                VK_B, VK_CONTROL, VK_ESCAPE, VK_J, VK_RETURN, VK_SPACE, VK_U, VK_Z,
            },
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

#[cfg(test)]
#[path = "checks.rs"]
mod checks;

const DOWN: u32 = WM_APP + 500;
const MOVE: u32 = WM_APP + 501;
const UP: u32 = WM_APP + 502;
const RIGHT: u32 = WM_APP + 503;
const KEY: u32 = WM_APP + 504;
const LOST: u32 = WM_APP + 505;
const CLOSE: u32 = WM_APP + 506;
const MORE: u32 = WM_APP + 507;
const FLUSH: u32 = WM_APP + 508;
const RIGHT_END: u32 = WM_APP + 509;
const EDIT_WHEEL: u32 = WM_APP + 510;
const PREVIEW_INTERVAL: Duration = Duration::from_millis(14);
thread_local! {
    // ReleaseCapture synchronously sends WM_CAPTURECHANGED. A posted loss
    // for a *normal* release might arrive during the next toolbar press and
    // cancel it. Only notify the state machine about external capture loss.
    static RELEASING:std::cell::Cell<HWND>=const{std::cell::Cell::new(null_mut())};
}

pub fn is_event(message: u32) -> bool {
    (DOWN..=EDIT_WHEEL).contains(&message)
}

fn keyboard_owner(h: HWND) -> bool {
    // GetFocus is scoped to this message queue. On an inactive desktop no
    // process has global foreground, even when a local window has focus.
    // A different foreground application always wins.
    unsafe {
        let active = GetForegroundWindow();
        GetFocus() == h && IsWindowVisible(h) != 0 && (active == h || active.is_null())
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // Window procedures can reenter while the DWM moves or shows another
    // surface. Defer all state changes to the outer loop with simple values.
    unsafe {
        match msg {
            WM_ERASEBKGND => return 1,
            WM_PAINT => {
                ValidateRect(hwnd, null());
            }
            WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
            WM_NCHITTEST => {
                return if GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT != 0 {
                    HTTRANSPARENT as LRESULT
                } else {
                    HTCLIENT as LRESULT
                };
            }
            WM_SETCURSOR => {
                let id = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
                SetCursor(LoadCursorW(
                    null_mut(),
                    if id == 0 { IDC_ARROW } else { id as _ },
                ));
                return 1;
            }
            WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSEMOVE | WM_RBUTTONDOWN | WM_RBUTTONUP => {
                let mut p = POINT {
                    x: lp as i16 as i32,
                    y: (lp >> 16) as i16 as i32,
                };
                if ClientToScreen(hwnd, &mut p) != 0 {
                    let event = match msg {
                        WM_LBUTTONDOWN => DOWN,
                        WM_LBUTTONUP => UP,
                        WM_RBUTTONDOWN => RIGHT,
                        WM_RBUTTONUP => RIGHT_END,
                        _ => MOVE,
                    };
                    PostMessageW(hwnd, event, p.x as _, p.y as _);
                }
            }
            WM_KEYDOWN if keyboard_owner(hwnd) => {
                let repeat = lp & (1 << 30) != 0;
                let single = matches!(
                    wp as u16,
                    VK_RETURN | VK_ESCAPE | VK_SPACE | VK_A | VK_Z | VK_B | VK_U | VK_J
                );
                if !repeat || !single {
                    PostMessageW(hwnd, KEY, wp, (GetKeyState(VK_CONTROL as i32) < 0) as isize);
                }
            }
            WM_CAPTURECHANGED if RELEASING.get() == hwnd => {}
            WM_CANCELMODE | WM_CAPTURECHANGED => {
                PostMessageW(hwnd, LOST, 0, 0);
            }
            WM_CLOSE => {
                PostMessageW(hwnd, CLOSE, 0, 0);
            }
            WM_MOUSEWHEEL | WM_POINTERWHEEL => {
                let delta = crate::desktop::reader_window::wheel::wheel_param(msg, wp);
                PostMessageW(hwnd, EDIT_WHEEL, delta, lp);
            }
            WM_MOUSEHWHEEL | WM_POINTERHWHEEL | WM_CONTEXTMENU | WM_MBUTTONDOWN | WM_MBUTTONUP => {}
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        0
    }
}

enum Role {
    Input,
    Outline,
    Controls,
    Hint,
}

struct Popup {
    hwnd: HWND,
    visible: bool,
    dib: Option<Dib>,
}
impl Popup {
    fn new(role: Role) -> Result<Self> {
        unsafe {
            let module = GetModuleHandleW(null());
            let class = WNDCLASSW {
                hInstance: module,
                lpfnWndProc: Some(proc),
                lpszClassName: w!("Chameleon.DirectEdit"),
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                return Err(io::Error::last_os_error()).context("注册原位编辑窗口失败");
            }
            let (flags, name) = match role {
                Role::Input => (WS_EX_NOREDIRECTIONBITMAP, w!("变色龙 · 原位编辑")),
                Role::Outline => (WS_EX_LAYERED | WS_EX_TRANSPARENT, w!("变色龙 · 选行标记")),
                Role::Controls => (WS_EX_LAYERED, w!("变色龙 · 行内工具")),
                Role::Hint => (WS_EX_LAYERED | WS_EX_TRANSPARENT, w!("变色龙 · 编辑提示")),
            };
            let hwnd = handle(
                CreateWindowExW(
                    WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | flags,
                    class.lpszClassName,
                    name,
                    WS_POPUP,
                    0,
                    0,
                    1,
                    1,
                    null_mut(),
                    null_mut(),
                    module,
                    null(),
                ),
                "创建原位编辑窗口失败",
            )?;
            crate::desktop::privacy::auxiliary(hwnd);
            Ok(Self {
                hwnd,
                visible: false,
                dib: None,
            })
        }
    }
    fn set_cursor(&self, cursor: *const u16) {
        // Only system cursor IDs from this module are stored in user data.
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, cursor as isize);
            SetCursor(LoadCursorW(null_mut(), cursor));
        }
    }
    fn release(&self) {
        unsafe {
            if GetCapture() == self.hwnd {
                let saved = RELEASING.replace(self.hwnd);
                ReleaseCapture();
                RELEASING.set(saved);
            }
        }
    }
    fn hide(&mut self) {
        self.release();
        if self.visible {
            unsafe {
                ShowWindow(self.hwnd, SW_HIDE);
            }
            self.visible = false;
        }
    }
    fn draw(&mut self, rect: Rect, paint: impl FnOnce(&mut Dib)) -> Result<()> {
        let screen = Screen::new()?;
        if self
            .dib
            .as_ref()
            .is_none_or(|d| d.w != rect.w || d.h != rect.h)
        {
            self.dib = Some(Dib::new(&screen, rect.w, rect.h)?);
        }
        let d = self.dib.as_mut().unwrap();
        paint(d);
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            checked(
                UpdateLayeredWindow(
                    self.hwnd,
                    screen.0,
                    &POINT {
                        x: rect.x,
                        y: rect.y,
                    },
                    &SIZE {
                        cx: rect.w,
                        cy: rect.h,
                    },
                    d.dc,
                    &POINT::default(),
                    0,
                    &blend,
                    ULW_ALPHA,
                ),
                "刷新原位编辑图层失败",
            )?;
        }
        Ok(())
    }
    fn raise(&mut self) -> Result<()> {
        checked(
            unsafe {
                SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOMOVE | SWP_NOSIZE,
                )
            },
            "显示原位编辑图层失败",
        )?;
        self.visible = true;
        Ok(())
    }

    fn cover(&mut self, layout: Layout) -> Result<()> {
        // The window is exactly the selected region plus the current grips,
        // never the rectangular hull joining it to the separate control bar.
        let c = layout.canvas;
        let shape = |area: Rect| {
            let r = area.intersect(c).shifted(-c.x, -c.y);
            handle(
                unsafe { CreateRectRgn(r.x, r.y, r.right(), r.bottom()) },
                "创建行框命中范围失败",
            )
        };
        let combined = shape(layout.source)?;
        let result = (|| -> Result<()> {
            for grip in layout.grips.iter().flatten() {
                let piece = shape(grip.target)?;
                let merged = unsafe { CombineRgn(combined, combined, piece, RGN_OR) };
                unsafe {
                    DeleteObject(piece);
                }
                ensure!(merged != 0, "合并拖动手柄命中范围失败");
            }
            checked(
                unsafe { SetWindowRgn(self.hwnd, combined, 0) },
                "应用行框命中范围失败",
            )
        })();
        // On success the system takes ownership and deletes the old region.
        if result.is_err() {
            unsafe {
                DeleteObject(combined);
            }
        }
        result?;
        checked(
            unsafe {
                SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    c.x,
                    c.y,
                    c.w,
                    c.h,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                )
            },
            "移动原位编辑窗口失败",
        )?;
        self.visible = true;
        Ok(())
    }
}
impl Drop for Popup {
    fn drop(&mut self) {
        self.release();
        unsafe {
            DestroyWindow(self.hwnd);
        }
    }
}

fn monitor_rect(region: Rect) -> RECT {
    RECT {
        left: region.x,
        top: region.y,
        right: region.right(),
        bottom: region.bottom(),
    }
}
fn display_info(monitor: HMONITOR) -> Option<Display> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as _,
        ..Default::default()
    };
    unsafe {
        if monitor.is_null() || GetMonitorInfoW(monitor, &mut info) == 0 {
            return None;
        }
        let r = info.rcWork;
        let work = Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top);
        let (mut dx, mut dy) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        if work.w < 120 || work.h < 48 {
            return None;
        }
        Some(Display {
            work,
            dpi: (dx as i32).clamp(72, 480),
        })
    }
}
fn display_for(region: Rect) -> Option<Display> {
    let monitor = unsafe { MonitorFromRect(&monitor_rect(region), MONITOR_DEFAULTTONULL) };
    display_info(monitor).filter(|m| m.work.intersect(region).area() > 0)
}
unsafe extern "system" fn monitor_part(
    monitor: HMONITOR,
    _: HDC,
    _: *mut RECT,
    context: LPARAM,
) -> i32 {
    // EnumDisplayMonitors invokes the callback synchronously on this thread.
    if let Some(display) = display_info(monitor) {
        unsafe { &mut *(context as *mut Vec<Display>) }.push(display);
    }
    1
}

fn layout_for(region: Rect, state: &State) -> Option<Layout> {
    let primary = display_for(region);
    let single = |d| Layout::place(region, d, &state.frame, state.selection);
    if let Some(display) = primary
        && display.work.intersect(region) == region
    {
        return Some(single(display));
    }
    let mut displays = Vec::<Display>::new();
    unsafe {
        EnumDisplayMonitors(
            null_mut(),
            &monitor_rect(region),
            Some(monitor_part),
            (&mut displays as *mut Vec<Display>) as isize,
        );
    }
    displays.retain(|m| m.work.intersect(region).area() > 0);
    Layout::across(region, &displays, &state.frame, state.selection).or_else(|| primary.map(single))
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct Visible {
    layout: Layout,
    hot: Hit,
    pressed: Option<Hit>,
    flashing: bool,
}

pub struct Direct {
    input: Popup,
    outline: Popup,
    bar: Popup,
    hint: Popup,
    state: State,
    painted: Option<Visible>,
    hint_key: Option<(Rect, String)>,
    dirty: bool,
    previous: Option<(HWND, u32)>,
    pending: VecDeque<Action>,
    preview: Option<Action>,
    sent: Option<Instant>,
    flushing: bool,
    right_press: Option<usize>,
    wheel: crate::desktop::reader_window::wheel::Notches,
    wheel_line: Option<usize>,
}

impl Direct {
    pub fn new(frame: DirectFrame) -> Result<Self> {
        Ok(Self {
            input: Popup::new(Role::Input)?,
            outline: Popup::new(Role::Outline)?,
            bar: Popup::new(Role::Controls)?,
            hint: Popup::new(Role::Hint)?,
            state: State::new(frame),
            painted: None,
            hint_key: None,
            dirty: true,
            previous: None,
            pending: VecDeque::new(),
            preview: None,
            sent: None,
            flushing: false,
            right_press: None,
            wheel: Default::default(),
            wheel_line: None,
        })
    }
    pub fn set(&mut self, frame: DirectFrame) {
        self.dirty |= frame != self.state.frame;
        self.state.update(frame);
    }
    pub fn configure_wheel(&mut self, options: crate::reading::Reading) {
        self.wheel.configure(options);
    }
    pub fn owns_foreground(&self) -> bool {
        let h = unsafe { GetForegroundWindow() };
        h == self.input.hwnd || h == self.bar.hwnd
    }
    fn focus_for_edit(&mut self) {
        // Showing the bar never activates a window. A deliberate click
        // inside this edit surface enables local keyboard navigation.
        if keyboard_owner(self.input.hwnd) {
            return;
        }
        unsafe {
            let old = GetForegroundWindow();
            let pid = crate::desktop::pid(old);
            SetForegroundWindow(self.input.hwnd);
            if self.owns_foreground() || GetForegroundWindow().is_null() {
                if pid != 0 && pid != std::process::id() {
                    self.previous = Some((old, pid));
                }
                SetFocus(self.input.hwnd);
            }
        }
    }
    fn restore_focus(&mut self) {
        if let Some((old, pid)) = self.previous.take()
            && self.owns_foreground()
            && crate::desktop::pid(old) == pid
            && unsafe { IsWindowVisible(old) != 0 && IsIconic(old) == 0 }
        {
            unsafe {
                SetForegroundWindow(old);
            }
        }
    }
    pub fn hide(&mut self) {
        self.wheel.reset();
        self.wheel_line = None;
        if self.painted.take().is_some() {
            self.restore_focus();
            if self.state.interrupt() {
                self.pending.extend(self.preview.take());
                self.pending.push_back(Action::Commit);
                unsafe {
                    PostMessageW(self.input.hwnd, MORE, 0, 0);
                }
            }
            self.hint_key = None;
            self.hint.hide();
            self.bar.hide();
            self.outline.hide();
            self.input.hide();
            self.state.hot(Hit::None);
            self.flushing = false;
            self.sent = None;
            self.preview = None;
            self.right_press = None;
        }
    }
    pub fn tick(&mut self, region: Rect, pointer: Option<Point>) -> Result<()> {
        let Some(layout) = layout_for(region, &self.state) else {
            self.hide();
            return Ok(());
        };
        let display = layout.display;
        let hot = pointer.map_or(Hit::None, |p| layout.hit(p, &self.state.frame));
        self.state.hot(hot);
        let visible = Visible {
            layout,
            hot,
            pressed: self.state.held(),
            flashing: self.state.flashing(),
        };
        if self.dirty || self.painted != Some(visible) {
            let previous = self.painted.map(|p| p.layout);
            let cover = previous.is_none_or(|l| {
                l.canvas != layout.canvas || l.source != layout.source || l.grips != layout.grips
            });
            if cover {
                self.input.cover(layout)?;
            }
            if self.dirty
                || previous != Some(layout)
                || self.painted.is_none_or(|p| {
                    !matches!((p.hot, hot), (Hit::Control(_), Hit::Control(_)))
                        || p.flashing != visible.flashing
                })
            {
                self.outline.draw(layout.canvas, |dib| {
                    paint::outline(dib, layout, &self.state)
                })?;
            }
            self.bar.draw(layout.strip.frame, |dib| {
                paint::strip(dib, layout, &self.state)
            })?;
            if cover || !self.bar.visible {
                self.outline.raise()?;
                self.bar.raise()?;
            }
            self.painted = Some(visible);
            self.dirty = false;
        }
        if self.preview.is_some()
            && !self.flushing
            && self.sent.is_none_or(|at| at.elapsed() >= PREVIEW_INTERVAL)
        {
            self.flushing = unsafe { PostMessageW(self.input.hwnd, FLUSH, 0, 0) != 0 };
        }

        let hint = self.state.hint().and_then(|title| {
            let anchor = match self.state.hover {
                Hit::Control(b) => layout.strip.button(b).center(),
                _ => layout
                    .selected
                    .map_or_else(|| region.center(), |r| r.center()),
            };
            layout
                .strip
                .hint(display, anchor, region, &title)
                .map(|r| (r, title))
        });
        if self.hint_key != hint {
            if let Some((rect, text)) = hint.as_ref() {
                self.hint
                    .draw(*rect, |dib| paint::hint(dib, layout.strip.dpi, text))?;
                self.hint.raise()?;
            } else {
                self.hint.hide();
            }
            self.hint_key = hint;
        }
        Ok(())
    }

    fn end_press(&mut self, actions: Vec<Action>) {
        if let Some(a) = self.preview.take()
            && !actions.iter().any(is_drag)
        {
            self.pending.push_back(a);
        }
        self.sent = None;
        self.pending.extend(actions);
    }

    /// Return at most one command per message. A separate posted queue wake
    /// handles a trailing commit without synchronous cross-thread callbacks.
    pub fn message(&mut self, msg: &MSG) -> Option<Action> {
        if msg.hwnd != self.input.hwnd && msg.hwnd != self.bar.hwnd {
            return None;
        }
        let p = (msg.wParam as i32, msg.lParam as i32);
        if msg.message != MORE {
            let layout = self.painted?.layout;
            let over = self.state.frame.selected;
            let ctl = msg.hwnd == self.bar.hwnd;
            match msg.message {
                EDIT_WHEEL if self.state.held().is_none() && self.right_press.is_none() => {
                    let under = crate::desktop::reader_window::wheel::hit_at(msg.lParam);
                    if under != self.input.hwnd && under != self.bar.hwnd {
                        self.wheel.reset();
                        self.wheel_line = None;
                        return None;
                    }
                    let target = crate::desktop::reader_window::wheel::point(msg.lParam);
                    let line = match layout.hit(target, &self.state.frame) {
                        Hit::Label(i) if under == self.input.hwnd => i,
                        Hit::None => {
                            self.wheel.reset();
                            return None;
                        }
                        _ => self.state.selected(),
                    };
                    if self.wheel_line.replace(line) != Some(line) {
                        self.wheel.reset();
                    }
                    if let Some(direction) = self.wheel.add(msg.wParam) {
                        let button = if direction == crate::desktop::Action::WheelUp {
                            super::geometry::Button::Plus
                        } else {
                            super::geometry::Button::Minus
                        };
                        if line != self.state.selected() {
                            self.pending.push_back(self.state.select(line));
                        }
                        for _ in 0..self.wheel.steps() {
                            self.pending.extend(self.state.button(button));
                        }
                        self.dirty = true;
                    }
                }
                DOWN => {
                    self.wheel.reset();
                    self.focus_for_edit();
                    if self.state.held().is_some() || self.right_press.is_some() {
                        return None;
                    }
                    self.pending.extend(self.state.press(&layout, p));
                    if self.state.held().is_some() {
                        unsafe {
                            SetCapture(msg.hwnd);
                        }
                    }
                    self.dirty = true;
                }
                MOVE => {
                    let hit = self
                        .state
                        .held()
                        .unwrap_or_else(|| layout.hit(p, &self.state.frame));
                    let cursor = match hit {
                        Hit::Move => IDC_SIZEALL,
                        Hit::Left | Hit::Right | Hit::Stretch => IDC_SIZEWE,
                        Hit::Label(_) => IDC_IBEAM,
                        Hit::Control(b) if self.state.active(b) => IDC_HAND,
                        _ => IDC_ARROW,
                    };
                    if ctl {
                        self.bar.set_cursor(cursor)
                    } else {
                        self.input.set_cursor(cursor)
                    }
                    // Keep the freshest drag position. Never queue a long
                    // backlog of expensive row recompositions at high mouse
                    // report rates. Release always flushes the last delta.
                    let old = self.state.selection;
                    let old_icon = self.state.icon_selection;
                    if let Some(action) = self.state.motion(&layout, p) {
                        if self.sent.is_none_or(|t| t.elapsed() >= PREVIEW_INTERVAL) {
                            self.preview = None;
                            self.sent = Some(Instant::now());
                            self.pending.push_back(action);
                        } else {
                            self.preview = Some(action)
                        }
                    }
                    self.dirty |=
                        old != self.state.selection || old_icon != self.state.icon_selection;
                }
                UP => {
                    if ctl {
                        self.bar.release()
                    } else {
                        self.input.release()
                    }
                    let commands = self.state.release(&layout, p);
                    self.end_press(commands);
                    self.dirty = true;
                }
                RIGHT => {
                    self.wheel.reset();
                    if !ctl
                        && self.state.held().is_none()
                        && let Hit::Label(i) = layout.hit(p, &self.state.frame)
                    {
                        self.focus_for_edit();
                        self.right_press = Some(i);
                        unsafe {
                            SetCapture(self.input.hwnd);
                        }
                    }
                }
                RIGHT_END => {
                    if let Some(i) = self.right_press.take() {
                        self.input.release();
                        if layout.hit(p, &self.state.frame) == Hit::Label(i) {
                            self.pending.extend(self.state.right(&layout, p));
                            self.dirty = true;
                        }
                    }
                }
                KEY if keyboard_owner(msg.hwnd) => {
                    if msg.wParam as u16 == VK_ESCAPE {
                        self.preview = None;
                        self.right_press = None;
                        self.state.interrupt();
                        self.bar.release();
                        self.input.release();
                    } else if self.right_press.is_some() {
                        return None;
                    }
                    self.pending
                        .extend(self.state.key(msg.wParam as u16, msg.lParam != 0));
                    self.dirty = true;
                }
                CLOSE => self.pending.push_back(Action::Cancel),
                LOST if unsafe { GetCapture() != msg.hwnd }
                    && ctl == matches!(self.state.held(), Some(Hit::Control(_))) =>
                {
                    self.right_press = None;
                    if self.state.interrupt() {
                        self.end_press(vec![Action::Commit]);
                    }
                    self.dirty = true;
                }
                FLUSH => {
                    self.flushing = false;
                    if let Some(action) = self.preview.take() {
                        self.sent = Some(Instant::now());
                        self.pending.push_back(action);
                    }
                }
                _ => {}
            }
            self.dirty |= self.state.frame.selected != over;
        }
        let out = self.pending.pop_front();
        if !self.pending.is_empty() {
            unsafe {
                PostMessageW(self.input.hwnd, MORE, 0, 0);
            }
        }
        out
    }
}
fn is_drag(action: &Action) -> bool {
    matches!(
        action,
        Action::Move { .. } | Action::Width { .. } | Action::Span { .. } | Action::Resize { .. }
    )
}
impl Drop for Direct {
    fn drop(&mut self) {
        self.hide();
    }
}
