//! Owned, non-activating Win32 toolbar. The reading HWND is never resized to
//! make room for controls. Mouse input and the small egui atlas are independent.
use super::*;
use crate::cpu_painter::Painter;
use chameleon::{desktop::privacy, model::Rect as Pixels};
use std::{
    cell::{Cell, RefCell},
    ptr::{null, null_mut},
    rc::Rc,
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM},
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::WM_MOUSELEAVE,
            Input::KeyboardAndMouse::{
                GetCapture, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
            },
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

fn placement(book: Pixels, work: Pixels, h: i32) -> Pixels {
    let w = book.w.min(work.w);
    let x = book.x.clamp(work.x, work.right() - w);
    let above = book.y - h;
    let below = book.bottom();
    let y = if above >= work.y
        || below + h > work.bottom() && book.y - work.y >= work.bottom() - below
    {
        above
    } else {
        below
    };
    Pixels::new(x, y, w, h)
}

pub(super) fn work_area(r: Pixels) -> Option<Pixels> {
    let mut work = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as _,
        ..Default::default()
    };
    let p = POINT {
        x: r.x + r.w / 2,
        y: r.y + r.h / 2,
    };
    unsafe {
        if GetMonitorInfoW(MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST), &mut work) == 0 {
            return None;
        }
    }
    let bounds = work.rcWork;
    Some(Pixels::new(
        bounds.left,
        bounds.top,
        bounds.right - bounds.left,
        bounds.bottom - bounds.top,
    ))
}

struct Input {
    context: Context,
    events: RefCell<Vec<Event>>,
    scale: Cell<f32>,
    last: Cell<Option<Pos2>>,
    held: Cell<bool>,
    inside: Cell<bool>,
}
impl Input {
    fn send(&self, event: Event) {
        let mut events = self.events.borrow_mut();
        if matches!(event, Event::PointerMoved(_))
            && matches!(events.last(), Some(Event::PointerMoved(_)))
        {
            events.pop();
        }
        events.push(event);
        drop(events);
        self.context.request_repaint();
    }
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // Window creation, message dispatch and destruction all occur on the
    // owning UI thread. Rail holds Input until after GWLP_USERDATA is cleared.
    unsafe {
        let input = GetWindowLongPtrW(h, GWLP_USERDATA) as *const Input;
        if input.is_null() {
            return DefWindowProcW(h, msg, wp, lp);
        }
        let input = &*input;
        let p = pos2(
            lp as i16 as f32 / input.scale.get(),
            (lp >> 16) as i16 as f32 / input.scale.get(),
        );
        match msg {
            WM_MOUSEACTIVATE => MA_NOACTIVATE as _,
            WM_ERASEBKGND => 1,
            WM_MOUSEMOVE => {
                if !input.inside.replace(true) && privacy::input_desktop() {
                    TrackMouseEvent(&mut TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: h,
                        dwHoverTime: 0,
                    });
                }
                // Repainting a layered HWND can post a synthetic move at the
                // same point. Only a genuine displacement extends idle time.
                if input.last.replace(Some(p)) != Some(p) {
                    input.send(Event::PointerMoved(p));
                }
                0
            }
            WM_MOUSELEAVE => {
                input.last.set(None);
                input.inside.set(false);
                if !input.held.get() {
                    input.send(Event::PointerGone)
                }
                0
            }
            WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP => {
                let primary = matches!(msg, WM_LBUTTONDOWN | WM_LBUTTONUP);
                let pressed = matches!(msg, WM_LBUTTONDOWN | WM_RBUTTONDOWN);
                if primary {
                    input.held.set(pressed);
                    if pressed {
                        SetCapture(h);
                    }
                }
                input.send(Event::PointerMoved(p));
                input.send(Event::PointerButton {
                    pos: p,
                    button: if primary {
                        PointerButton::Primary
                    } else {
                        PointerButton::Secondary
                    },
                    pressed,
                    modifiers: Modifiers::NONE,
                });
                if primary && !pressed && GetCapture() == h {
                    ReleaseCapture();
                }
                0
            }
            WM_MOUSEWHEEL => {
                let mut at = POINT {
                    x: lp as i16 as i32,
                    y: (lp >> 16) as i16 as i32,
                };
                if ScreenToClient(h, &mut at) != 0 {
                    input.send(Event::PointerMoved(pos2(
                        at.x as f32 / input.scale.get(),
                        at.y as f32 / input.scale.get(),
                    )));
                }
                input.send(Event::MouseWheel {
                    unit: MouseWheelUnit::Line,
                    delta: vec2(0., (wp >> 16) as i16 as f32 / 120.),
                    modifiers: Modifiers::NONE,
                });
                0
            }
            WM_CAPTURECHANGED | WM_CANCELMODE => {
                if input.held.replace(false) {
                    input.send(Event::PointerButton {
                        pos: pos2(-200., -200.),
                        button: PointerButton::Primary,
                        pressed: false,
                        modifiers: Modifiers::NONE,
                    });
                    input.send(Event::PointerGone);
                }
                0
            }
            WM_CLOSE => 0,
            _ => DefWindowProcW(h, msg, wp, lp),
        }
    }
}

fn popup(owner: isize, input: &Input) -> isize {
    if owner == 0 {
        return 0;
    }
    unsafe {
        let module = GetModuleHandleW(null());
        let name = w!("Chameleon.FreeRail");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: module,
            lpszClassName: name,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let window = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_NOACTIVATE,
            name,
            w!("变色龙 · 自由窗工具栏"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            owner as _,
            null_mut(),
            module,
            null(),
        );
        if !window.is_null() {
            SetWindowLongPtrW(window, GWLP_USERDATA, input as *const Input as isize);
            privacy::auxiliary(window);
        }
        window as isize
    }
}

// The constant alpha applies to the whole independent DIB. Painting a new
// position and its pixels in one call avoids a flash of the previous size.
fn present(window: isize, area: Pixels, alpha: u8, buffer: &[u32]) -> bool {
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as _,
            biWidth: area.w,
            biHeight: -area.h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    };
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return false;
        }
        let mut bits = null_mut();
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bitmap.is_null() {
            DeleteDC(dc);
            return false;
        }
        let prev = SelectObject(dc, bitmap);
        std::ptr::copy_nonoverlapping(buffer.as_ptr(), bits.cast::<u32>(), buffer.len());
        let ok = UpdateLayeredWindow(
            window as _,
            null_mut(),
            &POINT {
                x: area.x,
                y: area.y,
            },
            &SIZE {
                cx: area.w,
                cy: area.h,
            },
            dc,
            &POINT::default(),
            0,
            &BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: alpha,
                AlphaFormat: 0,
            },
            ULW_ALPHA,
        );
        SelectObject(dc, prev);
        DeleteObject(bitmap);
        DeleteDC(dc);
        ok != 0
    }
}

pub(super) struct Rail {
    window: isize,
    input: Rc<Input>,
    ctx: Context,
    painter: Painter,
    pub(super) pixels: Vec<u32>,
    pub(super) shown: Option<Pixels>,
    moving: Option<surface::Drag>,
}

impl Drop for Rail {
    fn drop(&mut self) {
        if self.window != 0 {
            unsafe {
                let h = self.window as HWND;
                if GetWindowLongPtrW(h, GWLP_USERDATA) == Rc::as_ptr(&self.input) as isize {
                    SetWindowLongPtrW(h, GWLP_USERDATA, 0);
                    DestroyWindow(h);
                }
            }
        }
    }
}

impl Rail {
    pub(super) fn new(owner: isize, main: &Context) -> Self {
        let input = Rc::new(Input {
            context: main.clone(),
            events: Default::default(),
            scale: Cell::new(main.pixels_per_point()),
            last: Cell::new(None),
            held: Cell::new(false),
            inside: Cell::new(false),
        });
        let ctx = Context::default();
        let _ = crate::ui::setup(&ctx);
        let window = popup(owner, &input);
        Self {
            window,
            input,
            ctx,
            painter: Default::default(),
            pixels: Vec::new(),
            shown: None,
            moving: None,
        }
    }
    pub(super) fn hide(&mut self) {
        if self.shown.take().is_some() && self.window != 0 {
            unsafe {
                let h = self.window as HWND;
                if GetCapture() == h {
                    ReleaseCapture();
                }
                ShowWindow(h, SW_HIDE);
            }
        }
        self.input.last.set(None);
        self.input.inside.set(false);
        self.input.held.set(false);
        self.moving = None;
        let mut events = self.input.events.borrow_mut();
        events.clear();
        events.push(Event::PointerGone);
    }
    pub(super) fn inside(&self) -> bool {
        let Some(area) = self.shown else { return false };
        if self.input.held.get() {
            return true;
        }
        if self.window == 0 || !privacy::input_desktop() {
            return self.input.inside.get();
        }
        let mut p = POINT::default();
        unsafe {
            GetCursorPos(&mut p) != 0
                && area.contains(p.x, p.y)
                && WindowFromPoint(p) == self.window as _
        }
    }
    pub(super) fn active(&self) -> bool {
        self.shown.is_some()
            && (self.input.held.get()
                || self
                    .input
                    .events
                    .borrow()
                    .iter()
                    .any(|e| !matches!(e, Event::PointerGone)))
    }
    pub(super) fn draw(
        &mut self,
        a: &mut Editor,
        view: &mut Pocket,
        width: f32,
        paper: Color32,
        status_active: bool,
        forward_wheel: &mut f32,
    ) -> Option<tools::Command> {
        let scale = a.ctx.pixels_per_point();
        let owner = a.free_hwnd();
        self.input.scale.set(scale);
        let height = (HEADER * scale).round() as i32;
        let area = if owner == 0 {
            Pixels::new(0, 0, (width * scale).round() as i32, height)
        } else {
            let Some(book) = surface::window_area(owner) else {
                self.hide();
                return None;
            };
            let work = work_area(book)?;
            placement(book, work, height)
        };
        let w = area.w as usize;
        let h = area.h as usize;
        let r = rect(0., 0., w as f32 / scale, h as f32 / scale);
        let mut input = RawInput {
            screen_rect: Some(r),
            events: self.input.events.take(),
            ..Default::default()
        };
        input
            .viewports
            .entry(ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(scale);
        let mut delta = if self.inside() {
            std::mem::take(forward_wheel)
        } else {
            0.
        };
        for event in &input.events {
            if let Event::MouseWheel { delta: step, .. } = event {
                delta += step.y * 120.;
            }
        }
        let mut action = None;
        apply_theme(&self.ctx, a.dark);
        let output = self.ctx.run(input, |ctx| {
            CentralPanel::default()
                .frame(Frame::new().fill(paper))
                .show(ctx, |ui| {
                    if status_active {
                        status(ui, r, a, view);
                    } else {
                        view.tools.moved = self.moving.is_some_and(|d| d.moved);
                        action = view.tools.draw(ui, a, r, paper, &mut delta);
                        surface::drag_chapter(
                            ui,
                            owner,
                            self.shown.unwrap_or(area),
                            &mut self.moving,
                            view.tools.chapter,
                        );
                    }
                });
        });
        if let Some(t) = output
            .viewport_output
            .get(&ViewportId::ROOT)
            .map(|vp| vp.repaint_delay)
            && t < Duration::from_secs(5)
        {
            a.ctx.request_repaint_after(t);
        }
        let mesh = self.ctx.tessellate(output.shapes, scale);
        self.pixels.resize(w * h, 0);
        if self
            .painter
            .paint(
                &mut self.pixels,
                [w, h],
                paper,
                scale,
                &mesh,
                &output.textures_delta,
            )
            .is_err()
        {
            self.hide();
            return action;
        }
        let area = if self.moving.is_some() {
            surface::window_area(owner)
                .and_then(|book| work_area(book).map(|work| placement(book, work, height)))
                .unwrap_or(area)
        } else {
            area
        };
        if self.window != 0 {
            let alpha = (a.config.free.opacity.clamp(20, 100) as u16 * 255 + 50) / 100;
            let hwnd = self.window as HWND;
            if !chameleon::desktop::editor_open(owner)
                || !present(self.window, area, alpha as u8, &self.pixels)
            {
                self.hide();
                return action;
            }
            if unsafe { IsWindowVisible(hwnd) } == 0 && chameleon::desktop::editor_open(owner) {
                unsafe {
                    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                }
            }
        }
        self.shown = Some(area);
        action
    }
    #[cfg(test)]
    pub(super) fn inject(&self, events: Vec<Event>) {
        self.input.events.replace(events);
    }
}

// The preview and end-to-end tests inspect the toolbar's own frame rather
// than adding any synthetic pixels to the live reading surface.
impl Pocket {
    #[allow(dead_code)]
    pub(crate) fn toolbar_pixels(&self) -> Option<(u32, u32, &[u32])> {
        let rail = self.rail.as_ref()?;
        let size = rail.shown?;
        Some((size.w as _, size.h as _, &rail.pixels))
    }
    #[allow(dead_code)]
    pub(crate) fn toolbar_has_score(&self) -> bool {
        self.toolbar_pixels().is_some()
            && self
                .notice
                .as_ref()
                .is_some_and(|(_, s)| s.contains("采样匹配度"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn panel_avoids_text_and_the_work_area_edges() {
        for dpi in [96, 102, 120, 144, 192, 240, 288] {
            let h = (HEADER * dpi as f32 / 96.).round() as i32;
            let work = Pixels::new(-2050, -138, 2040, 1180);
            for y in [work.y, work.y + h - 1, work.y + h, work.bottom() - 204] {
                let book = Pixels::new(-1830, y, 675, 204);
                let b = placement(book, work, h);
                assert_eq!(b.intersect(book).area(), 0);
                assert_eq!(b.intersect(work), b);
                assert_eq!(b.x, book.x);
                assert_eq!(b.w, book.w);
                assert!(b.bottom() == book.y || b.y == book.bottom());
            }
        }
    }
}
