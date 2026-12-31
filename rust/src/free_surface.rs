//! Window-only appearance for the free reader. Screen samples are reduced to
//! one RGB triplet on a worker; the UI never owns the captured pixels.
use super::*;
use chameleon::desktop::{capture, privacy};
use chameleon::model::Rect as Pixels;
use std::sync::mpsc;
use windows_sys::Win32::{Foundation::RECT, Graphics::Dwm::*, UI::WindowsAndMessaging::*};

#[derive(Default)]
pub(super) struct FrameStyle {
    saved: Vec<(u32, u32)>,
    dark: Option<bool>,
}

fn set(window: isize, id: u32, value: u32) -> bool {
    // The four attributes used below all take one 32-bit value.
    unsafe { DwmSetWindowAttribute(window as _, id, (&value as *const u32).cast(), 4) >= 0 }
}

impl FrameStyle {
    pub(super) fn apply(&mut self, window: isize, dark: bool) {
        if window == 0 || self.dark == Some(dark) {
            return;
        }
        for (id, value, default) in [
            (
                DWMWA_SYSTEMBACKDROP_TYPE,
                DWMSBT_NONE as u32,
                DWMSBT_MAINWINDOW as u32,
            ),
            (
                DWMWA_WINDOW_CORNER_PREFERENCE,
                DWMWCP_DONOTROUND as u32,
                DWMWCP_ROUND as u32,
            ),
            (DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_COLOR_DEFAULT),
            (
                DWMWA_NCRENDERING_POLICY,
                DWMNCRP_DISABLED as u32,
                DWMNCRP_USEWINDOWSTYLE as u32,
            ),
        ] {
            let id = id as u32;
            let mut old = default;
            if self.dark.is_none() && id != DWMWA_NCRENDERING_POLICY as u32 {
                let mut read = 0u32;
                if unsafe {
                    DwmGetWindowAttribute(window as _, id, (&mut read as *mut u32).cast(), 4)
                } >= 0
                {
                    old = read;
                }
            }
            if set(window, id, value) && self.dark.is_none() {
                self.saved.push((id, old));
            }
        }
        self.dark = Some(dark);
    }
    pub(super) fn restore(&self, window: isize) {
        for &(id, value) in self.saved.iter().rev() {
            set(window, id, value);
        }
    }
}

fn rgb(c: Color32) -> [u8; 3] {
    [c.r(), c.g(), c.b()]
}
fn distance(a: [u8; 3], b: [u8; 3]) -> u8 {
    (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap()
}

// Measure the mode, not the mean. A white document with black text should
// yield white paper. A second pass merges neighbouring quantization bins.
fn dominant(samples: &[[u8; 3]]) -> Option<Color32> {
    if samples.is_empty() {
        return None;
    }
    let mut bins = [0u16; 4096];
    let mut best = 0;
    for &[r, g, b] in samples {
        let i = ((r as usize >> 4) << 8) | ((g as usize >> 4) << 4) | (b as usize >> 4);
        bins[i] += 1;
        if bins[i] > bins[best] {
            best = i;
        }
    }
    let mid = [
        (best >> 8) as u8,
        ((best >> 4) & 15) as u8,
        (best & 15) as u8,
    ]
    .map(|n| n * 16 + 8);
    let mut hist = [[0usize; 256]; 3];
    let mut total = 0;
    for &color in samples {
        if distance(color, mid) > 17 {
            continue;
        }
        for i in 0..3 {
            hist[i][color[i] as usize] += 1;
        }
        total += 1;
    }
    if total * 5 < samples.len() {
        return None;
    }
    let [r, g, b] = hist.map(|h| {
        let mut count = 0;
        h.iter()
            .position(|n| {
                count += *n;
                count > total / 2
            })
            .unwrap() as u8
    });
    Some(Color32::from_rgb(r, g, b))
}

/// Place the reader at the point used to open it, not the old top-left
/// corner (usually hundreds of pixels away from the mode button).
pub(super) fn opening_position(hwnd: isize, ctx: &Context, size: Vec2) -> Option<Pos2> {
    use windows_sys::Win32::Graphics::Gdi::*;
    let (screen, point) = ctx.input(|i| {
        let v = i.viewport();
        (
            v.inner_rect.or(v.outer_rect),
            i.pointer.interact_pos().or_else(|| i.pointer.hover_pos()),
        )
    });
    let screen = screen?;
    let chosen = point
        .filter(|p| Rect::from_min_size(Pos2::ZERO, screen.size()).contains(*p))
        .map_or_else(|| screen.center(), |p| screen.min + p.to_vec2());
    let dpi = ctx.pixels_per_point();
    let mut m = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let mut bounds = screen;
    if hwnd != 0 {
        let pt = windows_sys::Win32::Foundation::POINT {
            x: (chosen.x * dpi).round() as i32,
            y: (chosen.y * dpi).round() as i32,
        };
        let display = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
        if unsafe { GetMonitorInfoW(display, &mut m) } != 0 {
            bounds = Rect::from_min_max(
                pos2(m.rcWork.left as f32 / dpi, m.rcWork.top as f32 / dpi),
                pos2(m.rcWork.right as f32 / dpi, m.rcWork.bottom as f32 / dpi),
            );
        }
    }
    Some((chosen - size * 0.5).min(bounds.max - size).max(bounds.min))
}

pub(super) fn reader_pointer(window: isize, dpi: f32, event: Option<Pos2>) -> Option<Pos2> {
    use windows_sys::Win32::Foundation::POINT;
    if window == 0 || !privacy::input_desktop() {
        return event;
    }
    let mut pt = POINT::default();
    let area = window_area(window)?;
    if unsafe { GetCursorPos(&mut pt) } == 0 {
        return event;
    }
    if !area.contains(pt.x, pt.y)
        || unsafe { GetAncestor(WindowFromPoint(pt), GA_ROOT) } != window as _
    {
        return None;
    }
    Some(pos2(
        (pt.x - area.x) as f32 / dpi,
        (pt.y - area.y) as f32 / dpi,
    ))
}

pub(super) fn window_area(window: isize) -> Option<Pixels> {
    let mut r = RECT::default();
    let h = window as _;
    if window != 0
        && unsafe { IsWindowVisible(h) != 0 && IsIconic(h) == 0 && GetWindowRect(h, &mut r) != 0 }
    {
        Some(Pixels::new(
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
        ))
    } else {
        None
    }
}

// The Win32 move/size loop can freeze our painter and only draw an outline.
// Position the undecorated client window directly while winit has mouse capture.
#[derive(Clone, Copy, Debug)]
pub(super) struct Drag {
    edge: [i8; 2],
    start: Rect,
    pressed: Pos2,
    pub moved: bool,
}

fn cursor([x, y]: [i8; 2]) -> CursorIcon {
    match (x, y) {
        (0, 0) => CursorIcon::Grabbing,
        (0, _) => CursorIcon::ResizeVertical,
        (_, 0) => CursorIcon::ResizeHorizontal,
        _ if x == y => CursorIcon::ResizeNwSe,
        _ => CursorIcon::ResizeNeSw,
    }
}
fn edge_at(r: Rect, p: Pos2) -> [i8; 2] {
    let side = |a: f32, b: f32, d: f32| {
        if a < d {
            -1
        } else if b < d {
            1
        } else {
            0
        }
    };
    let left = p.x - r.left();
    let right = r.right() - p.x;
    let up = p.y - r.top();
    let down = r.bottom() - p.y;
    let hit = if left.min(right) < 9. && up.min(down) < 9. {
        9.
    } else {
        5.
    };
    [side(left, right, hit), side(up, down, hit)]
}

fn area_points(hwnd: isize, scale: f32) -> Option<Rect> {
    let r = window_area(hwnd)?;
    Some(rect(
        r.x as f32 / scale,
        r.y as f32 / scale,
        r.w as f32 / scale,
        r.h as f32 / scale,
    ))
}

impl Drag {
    // Anchor to the first press. A left/top edge that has already reached the
    // minimum stays still until the pointer crosses that limit on its return.
    fn target(self, pointer: Pos2) -> Rect {
        let movement = pointer - self.pressed;
        let mut r = self.start;
        if self.edge == [0, 0] {
            return r.translate(movement);
        }
        for i in 0..2 {
            match self.edge[i] {
                -1 => r.min[i] = (r.min[i] + movement[i]).min(r.max[i] - MIN_SIZE[i]),
                1 => r.max[i] = (r.max[i] + movement[i]).max(r.min[i] + MIN_SIZE[i]),
                _ => {}
            }
        }
        r
    }
    pub(super) fn update(&mut self, hwnd: isize, input: &mut RawInput, scale: f32) {
        let Some(event) = input.events.iter().rev().find_map(|e| match e {
            Event::PointerMoved(p)
            | Event::PointerButton {
                pos: p,
                button: PointerButton::Primary,
                pressed: false,
                ..
            } => Some(*p),
            _ => None,
        }) else {
            return;
        };
        let Some(current) = area_points(hwnd, scale) else {
            return;
        };
        let mut point = windows_sys::Win32::Foundation::POINT::default();
        let absolute = if privacy::input_desktop() && unsafe { GetCursorPos(&mut point) } != 0 {
            pos2(point.x as f32 / scale, point.y as f32 / scale)
        } else {
            current.min + event.to_vec2()
        };
        if self.edge == [0, 0]
            && (absolute - self.pressed).length_sq() < 9.
            && current == self.start
        {
            return;
        }
        self.apply(hwnd, current, absolute, scale);
        if let Some(actual) = area_points(hwnd, scale) {
            input.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, actual.size()));
            for event in &mut input.events {
                if let Event::PointerMoved(pos) | Event::PointerButton { pos, .. } = event {
                    *pos += current.min - actual.min;
                }
            }
        }
    }
    fn apply(&mut self, hwnd: isize, current: Rect, absolute: Pos2, scale: f32) {
        let mut dest = self.target(absolute);
        // Leave a full button strip free on at least one edge, even at
        // maximum height and while crossing monitors.
        if let Some(work) = rail::work_area(Pixels::new(
            (dest.left() * scale) as _,
            (dest.top() * scale) as _,
            (dest.width() * scale) as _,
            (dest.height() * scale) as _,
        )) {
            let limit = (work.h as f32 / scale - 2. * HEADER - 1.).max(MIN_SIZE.y);
            if dest.height() > limit {
                if self.edge[1] < 0 {
                    dest.min.y = dest.max.y - limit;
                } else {
                    dest.max.y = dest.min.y + limit;
                }
            }
        }
        self.moved |= dest != self.start;
        if dest == current {
            return;
        }
        let px = |v: f32| (v * scale).round() as i32;
        unsafe {
            SetWindowPos(
                hwnd as _,
                std::ptr::null_mut(),
                px(dest.left()),
                px(dest.top()),
                px(dest.width()),
                px(dest.height()),
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
            );
        }
    }
}

pub(super) fn drag_chapter(
    ui: &Ui,
    hwnd: isize,
    rail: Pixels,
    drag: &mut Option<Drag>,
    chapter: Option<Rect>,
) {
    // interact_pos persists across repaint-only frames and is relative to
    // the moving rail. Apply each raw movement exactly once.
    let (pressed, held, at, origin) = ui.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.events.iter().rev().find_map(|event| match event {
                Event::PointerMoved(p)
                | Event::PointerButton {
                    pos: p,
                    button: PointerButton::Primary,
                    pressed: false,
                    ..
                } => Some(*p),
                _ => None,
            }),
            i.pointer.press_origin(),
        )
    });
    let scale = ui.ctx().pixels_per_point();
    let Some(current) = area_points(hwnd, scale) else {
        return;
    };
    let screen = vec2(rail.x as f32, rail.y as f32) / scale;
    if pressed
        && held
        && let Some(p) = origin.filter(|p| chapter.is_some_and(|r| r.contains(*p)))
    {
        *drag = Some(Drag {
            edge: [0, 0],
            start: current,
            pressed: p + screen,
            moved: false,
        });
    }
    if let Some(d) = drag.as_mut()
        && let Some(cursor) = at
    {
        let absolute = cursor + screen;
        if d.moved || (absolute - d.pressed).length_sq() >= 9. {
            d.apply(hwnd, current, absolute, scale);
        }
    }
    if !held {
        *drag = None;
    }
}

pub(super) fn interact(ui: &Ui, hwnd: isize, view: &mut Pocket, r: Rect) {
    let (press, down, hover, origin) = ui.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.pointer.interact_pos(),
            i.pointer.press_origin(),
        )
    });
    if !down {
        view.drag = None;
    }
    if let Some(drag) = view.drag {
        ui.ctx().set_cursor_icon(cursor(drag.edge));
        // The optional OpenGL backend consumes viewport commands instead of
        // the native pre-paint callback. It still never enters a modal resize.
        if !view.native_drag
            && let Some(p) = hover
        {
            let old = ui.input(|i| i.viewport().outer_rect).unwrap_or(r);
            let next = drag.target(old.min + p.to_vec2());
            if next.min != old.min {
                ui.ctx()
                    .send_viewport_cmd(ViewportCommand::OuterPosition(next.min));
            }
            if next.size() != old.size() {
                ui.ctx()
                    .send_viewport_cmd(ViewportCommand::InnerSize(next.size()));
            }
        }
        return;
    }
    let Some(p) = origin
        .filter(|_| press)
        .or(hover)
        .filter(|p| r.contains(*p))
    else {
        return;
    };
    let edge = edge_at(r, p);
    if edge == [0, 0] {
        ui.ctx().set_cursor_icon(CursorIcon::Grab);
    } else {
        ui.ctx().set_cursor_icon(cursor(edge));
    }
    if press && down {
        let start = area_points(hwnd, ui.ctx().pixels_per_point())
            .or_else(|| ui.input(|i| i.viewport().outer_rect))
            .unwrap_or(r);
        view.drag = Some(Drag {
            edge,
            start,
            pressed: start.min + p.to_vec2(),
            moved: false,
        });
    }
}

fn probe(window: isize, area: Pixels) -> Option<Color32> {
    if !privacy::input_desktop() || window_area(window) != Some(area) {
        return None;
    }
    let mut colors = Vec::with_capacity(1800);
    let mut sample = |r: Pixels| {
        if let Ok(image) = capture(r) {
            let cols = r.w.min(60);
            let rows = r.h.min(30);
            for y in 0..rows {
                for x in 0..cols {
                    let px = (x * 2 + 1) * r.w / (cols * 2);
                    let py = (y * 2 + 1) * r.h / (rows * 2);
                    colors.push(image[(px as u32, py as u32)].0);
                }
            }
        }
    };
    let mut affinity = 0;
    let confirmed = privacy::state().0 == privacy::CaptureState::Verified
        && unsafe { GetWindowDisplayAffinity(window as _, &mut affinity) != 0 }
        && affinity == WDA_EXCLUDEFROMCAPTURE;
    if confirmed {
        let (cx, cy) = area.center();
        let (w, h) = (area.w.min(1100), area.h.min(540));
        sample(Pixels::new(cx - w / 2, cy - h / 2, w, h));
    } else {
        // Capturing through the reading window would feed back our own
        // blended color. Use only narrow strips immediately outside it.
        for r in [
            Pixels::new(area.x, area.y - 6, area.w, 4),
            Pixels::new(area.x, area.bottom() + 2, area.w, 4),
            Pixels::new(area.x - 6, area.y, 4, area.h),
            Pixels::new(area.right() + 2, area.y, 4, area.h),
        ] {
            if window_area(window) != Some(area) {
                return None;
            }
            sample(r);
        }
    }
    dominant(&colors)
}

#[derive(Default)]
pub(super) struct Backdrop {
    area: Option<Pixels>,
    next: Option<Instant>,
    rx: Option<mpsc::Receiver<(Pixels, Option<Color32>)>>,
    pub color: Option<Color32>,
}

impl Backdrop {
    pub(super) fn poll(&mut self, ctx: &Context, window: isize) {
        if window == 0 || !privacy::input_desktop() {
            return;
        }
        let Some(area) = window_area(window) else {
            return;
        };
        let now = Instant::now();
        if self.area != Some(area) {
            self.area = Some(area);
            self.next = Some(now + Duration::from_millis(140));
        }
        if let Some(rx) = self.rx.as_ref() {
            match rx.try_recv() {
                Ok((at, color)) => {
                    if at == area
                        && let Some(c) = color
                        && self.color.is_none_or(|old| distance(rgb(old), rgb(c)) > 3)
                    {
                        self.color = Some(c);
                    }
                    self.rx = None;
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(100));
                    return;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.rx = None,
            }
        }
        if self.next.is_none_or(|t| t <= now) {
            let (tx, rx) = mpsc::channel();
            self.rx = Some(rx);
            self.next = Some(now + Duration::from_millis(1600));
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let color = probe(window, area);
                if tx.send((area, color)).is_ok() {
                    ctx.request_repaint();
                }
            });
        }
        if let Some(next) = self.next {
            ctx.request_repaint_after(next.saturating_duration_since(now));
        }
    }
}

fn contrast(a: Color32, b: Color32) -> f32 {
    let value = |c| {
        let rgb = Rgba::from(c);
        0.2126 * rgb.r() + 0.7152 * rgb.g() + 0.0722 * rgb.b() + 0.05
    };
    let (v, w) = (value(a), value(b));
    v.max(w) / v.min(w)
}
pub(super) fn blend(a: Color32, b: Color32, f: f32) -> Color32 {
    let (a, b) = (rgb(a), rgb(b));
    let [r, g, b] = [0, 1, 2].map(|i| (a[i] as f32 * (1. - f) + b[i] as f32 * f).round() as u8);
    Color32::from_rgb(r, g, b)
}

// Adjust only as far as necessary for the requested contrast. Evaluate the
// result after Windows composites the user's chosen window opacity.
pub(super) fn auto_ink(paper: Color32, opacity: u8, offset: i8) -> Color32 {
    let alpha = f32::from(opacity.clamp(20, 100)) / 100.;
    let ratio = |ink| contrast(paper, blend(paper, ink, alpha));
    let end = if ratio(Color32::BLACK) >= ratio(Color32::WHITE) {
        Color32::BLACK
    } else {
        Color32::WHITE
    };
    let target = 4.55 + f32::from(offset.clamp(-30, 50)) * 0.05;
    if ratio(end) < target {
        return end;
    }
    let (mut a, mut b) = (0., 1.);
    for _ in 0..9 {
        let x = (a + b) * 0.5;
        if ratio(blend(paper, end, x)) < target {
            a = x;
        } else {
            b = x;
        }
    }
    blend(paper, end, b)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actual_background_wins_over_text_and_pictures() {
        for bg in [
            [242, 244, 246],
            [127, 127, 127],
            [36, 37, 39],
            [216, 231, 251],
        ] {
            let mut image = vec![bg; 970];
            image.extend(vec![[34, 22, 19]; 600]);
            image.extend(vec![[235, 151, 28]; 180]);
            assert_eq!(dominant(&image).map(rgb), Some(bg));
        }
        assert!(dominant(&[]).is_none());
    }
    #[test]
    fn subdued_ink_accounts_for_native_opacity() {
        for n in 0..=255 {
            let bg = Color32::from_gray(n);
            let normal = auto_ink(bg, 88, 0);
            let ratio = contrast(bg, blend(bg, normal, 0.88));
            let best = contrast(bg, blend(bg, Color32::BLACK, 0.88))
                .max(contrast(bg, blend(bg, Color32::WHITE, 0.88)));
            assert!(ratio >= best.min(4.5));
            assert!(ratio < 4.8);
            assert!(contrast(bg, blend(bg, auto_ink(bg, 88, -25), 0.88)) <= ratio);
            assert!(contrast(bg, blend(bg, auto_ink(bg, 88, 35), 0.88)) >= ratio);
        }
    }
}
