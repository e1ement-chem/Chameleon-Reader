//! Non-activating, DPI-aware controls on their own input surface. Only
//! hints are transparent to input. Reader clicks use a separate surface.
use super::super::{Dib, Screen, checked, handle};
use super::{Action, Rect, paint};
use anyhow::{Context, Result};
use std::{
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
            Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture},
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

// The strip keeps the same footprint when a sub-menu opens. A release
// belongs to the page on which the press began.
pub(super) const ACTIONS: [Action; 15] = [
    Action::Previous,
    Action::Next,
    Action::Contents,
    Action::Hover,
    Action::Direct,
    Action::CycleStep,
    Action::Wheel,
    Action::OpacityDown,
    Action::OpacityReset,
    Action::OpacityUp,
    Action::Resample,
    Action::PinToolbar,
    Action::Settings,
    Action::Edit,
    Action::CloseReader,
];
const HINTS: [&str; ACTIONS.len()] = [
    "上一页",
    "下一页",
    "章节与搜索",
    "移开隐藏",
    "框内编辑",
    "翻页方式",
    "滚轮翻页",
    "降低不透明度",
    "不透明度",
    "提高不透明度",
    "重采样 · 选取其他文字的样式",
    "固定工具栏",
    "打开设置",
    "返回工作台",
    "关闭阅读",
];
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) enum Strip {
    #[default]
    Read,
    Books,
    Type,
}
const UNITS: i32 = 18;
const HOVER_BRIDGE: Duration = Duration::from_millis(90);
const IDLE: Duration = Duration::from_secs(2);

fn in_top_band(source: Rect, (x, y): (i32, i32)) -> bool {
    source.contains(x, y) && (y - source.y) * 10 < source.h
}

enum ContextPress {
    Pressed(Instant),
    Obscured(Instant),
}

#[derive(Default)]
struct AutoHide {
    cursor: Option<(i32, i32)>,
    right_down: bool,
    last_activity: Option<Instant>,
    context: Option<ContextPress>,
}
impl AutoHide {
    fn secondary(&mut self, now: Instant) {
        self.context = Some(ContextPress::Pressed(now));
        self.last_activity = Some(now);
    }
    fn obscured(&mut self, now: Instant) {
        if let Some(ContextPress::Pressed(when)) = self.context
            && now.duration_since(when) < Duration::from_millis(800)
        {
            self.context = Some(ContextPress::Obscured(now));
        }
    }
    fn resume(&mut self, now: Instant) -> bool {
        // A host context menu can obscure the reader for longer than IDLE.
        // Count the two seconds only after the verified crop returns.
        let Some(ContextPress::Obscured(at)) = self.context else {
            return false;
        };
        self.context = None;
        if now.duration_since(at) >= Duration::from_secs(30) {
            return false;
        }
        self.last_activity = Some(now);
        true
    }
    fn sample(
        &mut self,
        source: Rect,
        cursor: Option<(i32, i32)>,
        right_down: bool,
        now: Instant,
    ) -> bool {
        let click = right_down && !self.right_down;
        self.right_down = right_down;
        let active = self
            .last_activity
            .is_some_and(|at| now.duration_since(at) < IDLE);
        let Some(pos) = cursor else {
            return active;
        };
        // Compare both samples in the *current* crop. A stationary pointer
        // must not wake the strip as scrolling moves the top edge across it.
        let previous = self.cursor.replace(pos);
        let arrived = in_top_band(source, pos) && !previous.is_some_and(|p| in_top_band(source, p));
        if click && source.contains(pos.0, pos.1) {
            self.secondary(now);
            return true;
        }
        if arrived || active && previous != cursor {
            self.last_activity = Some(now);
            return true;
        }
        active
    }
}

impl Strip {
    pub(super) fn weights(self) -> &'static [i32] {
        match self {
            Self::Read => &[2, 2, 2, 2, 2, 4, 2, 2, 4, 2, 4, 2, 2, 2, 2],
            Self::Books => &[2, 2, 2, 10, 10, 10],
            Self::Type => &[2, 6, 6, 6, 5, 5, 6],
        }
    }
    pub(super) fn groups(self) -> &'static [usize] {
        match self {
            Self::Read => &[3, 5, 10],
            Self::Books => &[1, 3],
            Self::Type => &[1, 2, 6],
        }
    }
}

#[cfg(test)]
#[path = "checks.rs"]
mod checks;

const DOWN: u32 = WM_APP + 450;
const UP: u32 = WM_APP + 451;
const CANCEL: u32 = WM_APP + 452;
const ROLL: u32 = WM_APP + 453;

pub(super) fn is_pointer_event(msg: u32) -> bool {
    matches!(msg, DOWN | UP | CANCEL | ROLL)
}
pub(super) fn is_wheel_event(msg: u32) -> bool {
    msg == ROLL
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // Windows can send input synchronously while an HWND changes visibility.
    // Defer it to the outer message loop, never borrow the Rust view here.
    unsafe {
        let event = match msg {
            WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
            WM_ERASEBKGND => return 1,
            WM_XBUTTONDOWN | WM_XBUTTONUP | WM_XBUTTONDBLCLK | WM_APPCOMMAND => return 1,
            WM_CONTEXTMENU | WM_MBUTTONDOWN | WM_MBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP => {
                return 0;
            }
            WM_LBUTTONDOWN => DOWN,
            WM_LBUTTONUP => UP,
            WM_MOUSEWHEEL | WM_POINTERWHEEL => ROLL,
            // ReleaseCapture synchronously sends WM_CAPTURECHANGED. Posting
            // that routine release as a later cancel could clear a fresh
            // button press in a burst of queued clicks.
            WM_CAPTURECHANGED if GetWindowLongPtrW(hwnd, GWLP_USERDATA) != 0 => return 0,
            WM_CANCELMODE | WM_CAPTURECHANGED => CANCEL,
            WM_CLOSE => return 0,
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        };
        let wp = super::wheel::wheel_param(msg, wp);
        PostMessageW(hwnd, event, wp, lp);
        0
    }
}

pub(super) fn cursor() -> Option<(i32, i32)> {
    let mut p = POINT::default();
    (unsafe { GetCursorPos(&mut p) } != 0).then_some((p.x, p.y))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct TypePreview {
    pub values: [i32; 4],
    pub family: [char; 8],
    pub score: Option<(u16, bool)>,
}
impl TypePreview {
    pub fn label(&self, i: usize) -> (&'static str, String) {
        match i {
            1 => (
                "字体",
                self.family.iter().take_while(|&&c| c != '\0').collect(),
            ),
            2 => ("字号", format!("{}", f64::from(self.values[0]) / 10.)),
            3 => ("字重", self.values[1].to_string()),
            4 => ("字距", format!("{}", f64::from(self.values[2]) / 10.)),
            5 => ("行距", self.values[3].to_string()),
            _ => (
                "匹配度",
                self.score
                    .map(|(v, _)| {
                        if v == 1000 {
                            "100%".to_string()
                        } else {
                            format!("{:.1}%", f64::from(v) / 10.)
                        }
                    })
                    .unwrap_or_else(|| "—".into()),
            ),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Layout {
    pub rect: Rect,
    pub vertical: bool,
    pub unit: i32,
    pub compact: bool,
    pub plain: bool,
    pub preview: TypePreview,
    pub gap: i32,
    pub pad: i32,
    work: Rect,
    source: Rect,
    inset: bool,
    pub mode: Strip,
    pub step: crate::reading::Step,
    pub wheel: bool,
    pub opacity: u8,
    pub pinned: bool,
    pub chapters: Option<(usize, usize)>,
}

fn fit(a: i32, min: i32, max: i32) -> i32 {
    a.clamp(min, max.max(min))
}

impl Layout {
    fn for_region(source: Rect, pointer: (i32, i32), plain: bool) -> Option<Self> {
        let bounds = RECT {
            left: source.x,
            top: source.y,
            right: source.right(),
            bottom: source.bottom(),
        };
        unsafe {
            let monitor = if source.contains(pointer.0, pointer.1) {
                MonitorFromPoint(
                    POINT {
                        x: pointer.0,
                        y: pointer.1,
                    },
                    MONITOR_DEFAULTTONULL,
                )
            } else {
                MonitorFromRect(&bounds, MONITOR_DEFAULTTONULL)
            };
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if monitor.is_null() || GetMonitorInfoW(monitor, &mut info) == 0 {
                return None;
            }
            let area = info.rcWork;
            let work = Rect::new(
                area.left,
                area.top,
                area.right - area.left,
                area.bottom - area.top,
            );
            let mut dpi = 96;
            let mut dy = 96;
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dy);
            Self::place_for(source, work, dpi, plain)
        }
    }
    #[cfg(test)]
    fn place(source: Rect, work: Rect, dpi: u32) -> Option<Self> {
        Self::place_for(source, work, dpi, true)
    }
    fn place_for(source: Rect, work: Rect, dpi: u32, plain: bool) -> Option<Self> {
        let visible = source.intersect(work);
        if visible.area() <= 0 {
            return None;
        }
        let px = |v: i32| (v * dpi.clamp(72, 480) as i32 + 48) / 96;
        let gap = px(6);
        let pad = px(4);
        let extras = 3 * gap + 2 * pad;
        // Compare both orientations before falling back inside the capture.
        // A narrow portrait monitor may fit a full-sized side rail even
        // when its top edge would force the toolbar down to half size.
        let clearance = (visible.y - work.y).max(work.bottom() - visible.bottom());
        let side = (work.right() - visible.right()).max(visible.x - work.x);
        // Keep targets full size on short high-DPI displays. Only the extra
        // caption space is optional, every command keeps a full hit area.
        let total = if plain { UNITS } else { UNITS - 6 };
        let required = px(32) * total + extras;
        let space = px(32) + gap + 2 * pad;
        let compact = !(clearance >= space && work.w >= required
            || side >= space && work.h >= required)
            && (clearance >= space || side >= space || work.w.max(work.h) < required);
        let units = if compact {
            if plain { 15 } else { 11 }
        } else {
            total
        };
        // On e.g. a 1440px side at 300%, 15 compact buttons fit exactly.
        // Spend the remaining pixels on gutters only after the hit areas fit.
        let length = if clearance >= space && side >= space {
            work.w.max(work.h)
        } else if clearance >= space {
            work.w
        } else if side >= space {
            work.h
        } else {
            work.w.max(work.h)
        };
        let budget = length - px(32) * units;
        let (gap, pad) = if compact && budget < extras {
            let budget = budget.max(0);
            (gap.min(budget / 5), pad.min(budget / 5))
        } else {
            (gap, pad)
        };
        let extras = 3 * gap + 2 * pad;
        let fit_unit = |length: i32, room: i32| {
            px(33)
                .min((length - extras) / units)
                .min(room - gap - 2 * pad)
        };
        let horizontal = fit_unit(work.w, clearance);
        let vertical = fit_unit(work.h, side);
        let unit = if horizontal >= px(32) {
            horizontal
        } else if horizontal.max(vertical) >= 16 {
            horizontal.max(vertical)
        } else {
            px(33)
                .min((work.w.max(work.h) - extras) / units)
                .min(work.w.min(work.h) - 2 * pad)
        };
        if unit < 16 {
            return None;
        }
        let long = units * unit + extras;
        let short = unit + 2 * pad;
        let x = fit(
            visible.right() - long + (long - visible.w).max(0) / 2,
            work.x,
            work.right() - long,
        );
        let y = fit(
            visible.bottom() - long + (long - visible.h).max(0) / 2,
            work.y,
            work.bottom() - long,
        );
        let top = Rect::new(x, visible.y - gap - short, long, short);
        let bottom = Rect::new(x, visible.bottom() + gap, long, short);
        let right = Rect::new(visible.right() + gap, y, short, long);
        let left = Rect::new(visible.x - gap - short, y, short, long);
        let mut rect = if long <= work.w {
            Rect::new(
                x,
                fit(visible.y, work.y, work.bottom() - short),
                long,
                short,
            )
        } else {
            Rect::new(
                fit(visible.right() - short, work.x, work.right() - short),
                y,
                short,
                long,
            )
        };
        let mut inset = true;
        for r in [top, bottom, right, left] {
            if r.intersect(work) == r && r.intersect(source).area() == 0 {
                rect = r;
                inset = false;
                break;
            }
        }
        if rect.intersect(work) != rect {
            return None;
        }
        Some(Self {
            rect,
            vertical: rect.w < rect.h,
            unit,
            compact,
            plain,
            preview: Default::default(),
            gap,
            pad,
            work,
            source,
            inset,
            mode: Strip::Read,
            step: crate::reading::Step::Page,
            wheel: true,
            opacity: 100,
            pinned: false,
            chapters: None,
        })
    }
    pub(super) fn disabled(&self, i: usize) -> bool {
        match self.mode {
            Strip::Type => false,
            Strip::Books => self
                .chapters
                .is_some_and(|(now, total)| (i == 1 && now <= 1) || (i == 2 && now >= total)),
            Strip::Read => {
                (i == 7 && self.opacity == 20) || (matches!(i, 8 | 9) && self.opacity == 100)
            }
        }
    }
    fn sync(&mut self, options: super::Reading) {
        self.pinned = options.toolbar_pinned;
        self.opacity = options.opacity.clamp(20, 100);
        self.step = options.step;
        self.wheel = options.wheel;
    }
    pub fn items(&self) -> impl Iterator<Item = usize> {
        let short = self.mode == Strip::Read && !self.plain;
        (0..self.mode.weights().len()).filter(move |i| !short || !(7..=10).contains(i))
    }
    pub fn button(&self, index: usize) -> Rect {
        let weights: &[i32] = match (self.compact, self.mode) {
            (true, Strip::Read) if !self.plain => &[2, 2, 2, 2, 2, 2, 2, 0, 0, 0, 0, 2, 2, 2, 2],
            (false, Strip::Read) if !self.plain => &[2, 2, 2, 2, 2, 4, 2, 0, 0, 0, 0, 2, 2, 2, 2],
            (true, Strip::Books) if !self.plain => &[2, 2, 2, 6, 5, 5],
            (false, Strip::Books) if !self.plain => &[2, 2, 2, 6, 6, 6],
            (true, Strip::Type) => &[2, 6, 4, 4, 4, 4, 6],
            (true, Strip::Read) => &[2; ACTIONS.len()],
            (true, Strip::Books) => &[2, 2, 2, 8, 8, 8],
            _ => self.mode.weights(),
        };
        let groups = self
            .mode
            .groups()
            .iter()
            .filter(|&&edge| index >= edge)
            .count() as i32;
        let margin = self.pad + (3 - self.mode.groups().len() as i32) * self.gap / 2;
        let before = weights[..index].iter().sum::<i32>();
        let offset = margin + before * self.unit / 2 + groups * self.gap;
        // Derive both edges from the same accumulator at fractional DPI.
        let len = (before + weights[index]) * self.unit / 2 - before * self.unit / 2;
        if self.vertical {
            Rect::new(self.pad, offset, self.unit, len)
        } else {
            Rect::new(offset, self.pad, len, self.unit)
        }
    }
    fn hit(&self, x: i32, y: i32) -> Option<usize> {
        self.items().find(|&i| self.button(i).contains(x, y))
    }
    fn on_path(&self, x: i32, y: i32) -> bool {
        // Bridge the gap without making it clickable. For tiny selections
        // the bar may be wider than the source, so accept diagonal movement.
        let r = self.rect;
        let gutter = if self.vertical {
            Rect::new(
                if r.right() <= self.source.x {
                    r.right()
                } else {
                    r.x - self.gap
                },
                r.y,
                self.gap,
                r.h,
            )
        } else {
            Rect::new(
                r.x,
                if r.bottom() <= self.source.y {
                    r.bottom()
                } else {
                    r.y - self.gap
                },
                r.w,
                self.gap,
            )
        };
        r.contains(x, y) || (!self.inset && gutter.contains(x, y))
    }
    fn hint(&self, index: usize, title: &str) -> Option<Rect> {
        let r = self.rect;
        let (x, y) = self.button(index).shifted(r.x, r.y).center();
        let w = (crate::desktop::labels::width(title, paint::hint_size(self.unit))
            + 18 * self.unit / 33)
            .min(self.work.w);
        let h = (28 * self.unit + 16) / 33;
        let x = fit(x - w / 2, self.work.x, self.work.right() - w);
        let y = fit(y - h / 2, self.work.y, self.work.bottom() - h);
        let candidates = [
            Rect::new(x, r.y - self.gap - h, w, h),
            Rect::new(x, r.bottom() + self.gap, w, h),
            Rect::new(r.x - self.gap - w, y, w, h),
            Rect::new(r.right() + self.gap, y, w, h),
        ];
        let fits = |p: &Rect| p.intersect(self.work) == *p;
        candidates.into_iter().filter(fits).min_by_key(|p| {
            let (a, b) = p.center();
            (
                p.intersect(self.source).area(),
                (a - x - w / 2).abs() + (b - y - h / 2).abs(),
            )
        })
    }
}

struct Popup {
    hwnd: HWND,
    visible: bool,
}
impl Popup {
    fn new(tooltip: bool) -> Result<Self> {
        unsafe {
            let instance = GetModuleHandleW(null());
            let class = WNDCLASSW {
                hInstance: instance,
                lpfnWndProc: Some(proc),
                lpszClassName: w!("Chameleon.Rust.ReaderTools"),
                hCursor: LoadCursorW(null_mut(), IDC_HAND),
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                return Err(io::Error::last_os_error()).context("无法注册阅读工具栏");
            }
            let style = WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
            let name = if tooltip {
                w!("变色龙 · 操作提示")
            } else {
                w!("变色龙 · 阅读工具栏")
            };
            let hwnd = handle(
                CreateWindowExW(
                    style | if tooltip { WS_EX_TRANSPARENT } else { 0 },
                    class.lpszClassName,
                    name,
                    WS_POPUP,
                    0,
                    0,
                    1,
                    1,
                    null_mut(),
                    null_mut(),
                    instance,
                    null(),
                ),
                "无法创建阅读工具栏",
            )?;
            crate::desktop::privacy::auxiliary(hwnd);
            Ok(Self {
                hwnd,
                visible: false,
            })
        }
    }
    fn display(&mut self, rect: Rect, draw: impl FnOnce(&mut Dib)) -> Result<()> {
        self.display_at(rect, 255, draw)
    }
    fn display_at(&mut self, rect: Rect, alpha: u8, draw: impl FnOnce(&mut Dib)) -> Result<()> {
        let screen = Screen::new()?;
        let mut dib = Dib::new(&screen, rect.w, rect.h)?;
        draw(&mut dib);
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
                    &POINT {
                        x: rect.x,
                        y: rect.y,
                    },
                    &SIZE {
                        cx: rect.w,
                        cy: rect.h,
                    },
                    dib.dc,
                    &POINT::default(),
                    0,
                    &blend,
                    ULW_ALPHA,
                ),
                "绘制阅读工具栏失败",
            )?;
            checked(
                SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                ),
                "显示阅读工具栏失败",
            )?;
        }
        self.visible = true;
        Ok(())
    }
    fn hide(&mut self) {
        if self.visible {
            unsafe {
                ShowWindow(self.hwnd, SW_HIDE);
            }
            self.visible = false;
        }
    }
    fn release(&self) {
        unsafe {
            if GetCapture() == self.hwnd {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 1);
                ReleaseCapture();
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            }
        }
    }
}
/// A separate non-interactive tip also works when the toolbar is off.
pub(super) struct SampleTip {
    text: String,
    surface: Option<Popup>,
    shown: Option<Instant>,
    anchor: Option<(Rect, Option<Rect>, u8)>,
}
impl SampleTip {
    pub fn new(text: String) -> Self {
        Self {
            text,
            surface: None,
            shown: None,
            anchor: None,
        }
    }
    pub fn hide(&mut self) {
        if let Some(p) = &mut self.surface {
            p.hide();
        }
        self.anchor = None;
    }
    pub fn tick(&mut self, src: Rect, opacity: u8, bar: Option<Rect>) -> bool {
        let start = self.shown.get_or_insert_with(Instant::now);
        if start.elapsed() >= Duration::from_secs(1) {
            return false;
        }
        if self.anchor == Some((src, bar, opacity)) {
            return true;
        }
        let Some(l) = Layout::for_region(src, src.center(), true) else {
            return false;
        };
        let px = |v: i32| (v * l.unit + 16) / 33;
        let (cx, _) = src.center();
        let width = (crate::desktop::labels::width(&self.text, paint::hint_size(l.unit)) + px(24))
            .min(l.work.w);
        let h = px(30);
        let mut y = src.bottom() + px(6);
        if let Some(bar) = bar
            && bar.y >= src.bottom()
        {
            y = bar.bottom() + px(4);
        }
        if y + h > l.work.bottom() {
            y = src.y - h - px(6);
        }
        let r = Rect::new(
            fit(cx - width / 2, l.work.x, l.work.right() - width),
            fit(y, l.work.y, l.work.bottom() - h),
            width,
            h,
        );
        if self.surface.is_none() {
            self.surface = Popup::new(true).ok();
        }
        let Some(p) = self.surface.as_mut() else {
            return false;
        };
        let alpha = ((u16::from(opacity.clamp(20, 100)) * 255 + 50) / 100) as u8;
        self.anchor = Some((src, bar, opacity));
        p.display_at(r, alpha, |dib| paint::tooltip(dib, l.unit, &self.text))
            .is_ok()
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

#[derive(Clone, Copy, PartialEq, Eq)]
struct PaintState {
    layout: Layout,
    hot: Option<usize>,
    pressed: Option<usize>,
    paused: bool,
    flags: [bool; 3],
}

pub(super) struct Toolbar {
    pub(super) hotkey_labels: Option<std::sync::Arc<[String; crate::desktop::KEY_COUNT]>>,
    pub(super) plain: bool,
    strip: Popup,
    tip: Popup,
    last: Option<PaintState>,
    pressed: Option<usize>,
    since: Instant,
    last_inside: Instant,
    entered: Option<Instant>,
    idle: AutoHide,
    flags: [bool; 3],
    wheel: Option<bool>,
    pub(super) notches: super::wheel::Notches,
    wheel_field: Option<usize>,
    preview: TypePreview,
    progress: Option<(super::Reading, u16, bool)>,
    mode: Strip,
    notice: Option<(String, Instant)>,
    alt_since: Option<Instant>,
    chapters: Option<(usize, usize)>,
}

fn wheel_notice(previous: &mut Option<bool>, enabled: bool) -> Option<&'static str> {
    match previous.replace(enabled) {
        Some(false) if enabled => Some("滚轮已开启"),
        Some(true) if !enabled => Some("滚轮已停"),
        _ => None,
    }
}

impl Toolbar {
    pub(super) fn new() -> Result<Self> {
        Ok(Self {
            hotkey_labels: None,
            plain: false,
            strip: Popup::new(false)?,
            tip: Popup::new(true)?,
            last: None,
            pressed: None,
            since: Instant::now(),
            last_inside: Instant::now(),
            entered: Some(Instant::now()),
            idle: AutoHide::default(),
            flags: [false; 3],
            wheel: None,
            notches: Default::default(),
            wheel_field: None,
            preview: Default::default(),
            progress: None,
            mode: Strip::Read,
            notice: None,
            alt_since: None,
            chapters: None,
        })
    }
    pub(super) fn notice(&mut self, message: String) {
        self.notice = Some((message, Instant::now()));
        self.tip.hide();
    }
    pub(super) fn set_controls(&mut self, controls: Option<&crate::plain::Controls>) {
        if let Some(c) = controls {
            let mut family = ['\0'; 8];
            for (to, src) in family
                .iter_mut()
                .zip(crate::raster::localized(&c.style.face.family).chars())
            {
                *to = src;
            }
            let s = &c.style;
            self.preview = TypePreview {
                values: [
                    (s.face.size * 10.).round() as i32,
                    s.face.weight,
                    (s.tracking * 10.).round() as i32,
                    s.line_gap,
                ],
                family,
                score: c.score().map(|(v, active)| {
                    (
                        if v >= 1. {
                            1000
                        } else {
                            ((v * 1000.).round() as u16).min(999)
                        },
                        active,
                    )
                }),
            };
        }
    }
    pub(super) fn set_chapters(&mut self, v: Option<(usize, usize)>) {
        self.chapters = v;
    }
    pub(super) fn set_options(&mut self, wheel: bool, _compare: bool) {
        if let Some(label) = wheel_notice(&mut self.wheel, wheel) {
            self.notice(label.into());
        }
    }
    pub(super) fn set_progress(&mut self, reading: super::Reading, per_mille: u16, end: bool) {
        let info = Some((reading, per_mille, end));
        if self.progress != info {
            self.tip.hide();
            self.progress = info;
        }
    }
    fn hint(&self, index: usize, _paused: bool) -> String {
        let (r, progress, end) = self.progress.unwrap_or_default();
        match (self.mode, index) {
            (Strip::Books, 1 | 2) if self.chapters.is_some_and(|(_, n)| n < 2) => {
                "没有可切换的章节".into()
            }
            (Strip::Books, 1) if self.chapters.is_some_and(|(i, _)| i <= 1) => "已是第一章".into(),
            (Strip::Books, 2) if self.chapters.is_some_and(|(i, n)| i >= n) => {
                "已是最后一章".into()
            }
            (Strip::Read, 2) if self.chapters.is_some() => {
                let (i, n) = self.chapters.unwrap_or_default();
                if n >= 2 {
                    format!("章节与搜索 · {i}/{n}")
                } else {
                    "章节与搜索".into()
                }
            }
            (Strip::Books, _) => {
                ["返回", "上一章", "下一章", "目录", "搜索正文", "打开书架"][index].into()
            }
            (Strip::Type, 0) => "返回".into(),
            (Strip::Type, 6) => "打开完整样式面板".into(),
            (Strip::Type, i) => {
                let (name, val) = self.preview.label(i);
                format!("{name} {val} · 滚轮或点两侧调整")
            }
            (Strip::Read, 4) if self.plain => "调整字体、字重和间距".into(),
            (Strip::Read, 1) if end && r.step != crate::reading::Step::Page => "已到末行".into(),
            (Strip::Read, 1) if end => "已到末页".into(),
            (Strip::Read, 0 | 1) => {
                let what = if r.step == crate::reading::Step::Page {
                    "页"
                } else {
                    "行"
                };
                format!(
                    "{}一{what}  ·  {:.1}%",
                    if index == 0 { "上" } else { "下" },
                    progress as f32 / 10.
                )
            }
            (Strip::Read, 5) => format!("{} · 点击切换翻页方式", r.step.label()),
            (Strip::Read, 6) => (if r.wheel {
                "关闭滚轮翻页"
            } else {
                "开启滚轮翻页"
            })
            .into(),
            (Strip::Read, 7) if r.opacity <= 20 => "已是最低不透明度".into(),
            (Strip::Read, 7) => "不透明度 −5%".into(),
            (Strip::Read, 8) if r.opacity >= 100 => "不透明度 · 滚轮调整".into(),
            (Strip::Read, 8) => "滚轮调整 · 单击恢复 100%".into(),
            (Strip::Read, 9) if r.opacity >= 100 => "已是最高不透明度".into(),
            (Strip::Read, 9) => "不透明度 +5%".into(),
            (Strip::Read, 11) if r.toolbar_pinned => "取消固定工具栏".into(),
            (Strip::Read, 3) if self.flags[1] => "移开隐藏 · 已开".into(),
            (Strip::Read, 3) => "移开隐藏 · 已关".into(),
            _ => HINTS[index].into(),
        }
    }
    fn choose(&mut self, index: usize) -> Option<Action> {
        let previous = self.mode;
        let picked = match (self.mode, index) {
            (Strip::Read, 2) => {
                self.mode = Strip::Books;
                None
            }
            (Strip::Read, 4) if self.plain => {
                self.mode = Strip::Type;
                None
            }
            (Strip::Read, 7..=10) if !self.plain => None,
            (Strip::Read, i) => Some(ACTIONS[i]),
            (_, 0) => {
                self.mode = Strip::Read;
                None
            }
            (Strip::Type, _) => Some(Action::Edit),
            (Strip::Books, i) => Some(
                [
                    Action::PrevChapter,
                    Action::NextChapter,
                    Action::Contents,
                    Action::Find,
                    Action::Library,
                ][i - 1],
            ),
        };
        if self.mode != previous {
            self.notches.reset();
        }
        self.since = Instant::now();
        self.tip.hide();
        picked
    }
    /// Only a visible toolbar belonging to the current crop extends the
    /// reader. A hidden bar or a bar from before a scroll never wakes it.
    pub(super) fn contains_pointer(&self, source: Rect, cursor: Option<(i32, i32)>) -> bool {
        let Some((x, y)) = cursor else { return false };
        let Some(l) = self
            .last
            .filter(|s| self.strip.visible && s.layout.source == source)
            .map(|s| s.layout)
        else {
            return false;
        };
        if self.pressed.is_some() || l.on_path(x, y) {
            return true;
        }
        // When the capture is narrower than the bar, a diagonal path to
        // the far end may briefly leave both rectangles. Allow that side
        // of the gap only, never a departure in the opposite direction.
        if l.inset || self.last_inside.elapsed() >= HOVER_BRIDGE {
            return false;
        }
        let approach = if l.vertical {
            let edge = if l.rect.right() <= source.x {
                source.x
            } else {
                source.right()
            };
            (x - edge).abs() <= l.unit / 2 + l.gap && (l.rect.y..l.rect.bottom()).contains(&y)
        } else {
            let edge = if l.rect.bottom() <= source.y {
                source.y
            } else {
                source.bottom()
            };
            (y - edge).abs() <= l.unit / 2 + l.gap && (l.rect.x..l.rect.right()).contains(&x)
        };
        approach && !source.contains(x, y)
    }

    pub(super) fn hit_rect(&self) -> Option<Rect> {
        self.last
            .filter(|_| self.strip.visible)
            .map(|v| v.layout.rect)
    }
    /// A compact monitor can force the tool strip or tooltip to overlap the
    /// reading region. Its own visible pixels never prove a document moved.
    pub(super) fn sampling_exclusions(&self) -> [Rect; 2] {
        [
            self.hit_rect().unwrap_or_default(),
            if self.tip.visible {
                crate::desktop::window_rect(self.tip.hwnd).unwrap_or_default()
            } else {
                Rect::default()
            },
        ]
    }
    pub(super) fn secondary_press(&mut self) {
        self.idle.secondary(Instant::now());
    }
    pub(super) fn obscured(&mut self) {
        self.idle.obscured(Instant::now());
    }
    pub(super) fn leave(&mut self, cursor: Option<(i32, i32)>) {
        self.entered = None;
        self.idle = AutoHide {
            cursor,
            right_down: true,
            ..Default::default()
        };
        self.alt_since = None;
    }
    pub(super) fn reading_tick(
        &mut self,
        source: Rect,
        cursor: Option<(i32, i32)>,
        paused: bool,
        hover_only: bool,
        automatic: bool,
    ) -> Result<()> {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN,
        };
        let down = |vk: u16| unsafe { GetAsyncKeyState(vk as i32) < 0 };
        let enabled = cursor.is_some() && crate::desktop::privacy::input_desktop();
        if automatic {
            return self.gated_tick(source, cursor, paused, hover_only, true, false);
        }
        let intentional = enabled
            && cursor.is_some_and(|(x, y)| source.contains(x, y))
            && down(VK_MENU)
            && !down(VK_CONTROL)
            && !down(VK_LWIN)
            && !down(VK_RWIN);
        let reveal = if intentional {
            self.alt_since.get_or_insert_with(Instant::now).elapsed() >= Duration::from_millis(130)
        } else {
            self.alt_since = None;
            false
        };
        self.gated_tick(source, cursor, paused, hover_only, automatic, reveal)
    }
    pub(super) fn gated_tick(
        &mut self,
        source: Rect,
        cursor: Option<(i32, i32)>,
        paused: bool,
        hover_only: bool,
        automatic: bool,
        trigger: bool,
    ) -> Result<()> {
        let on_control = self.contains_pointer(source, cursor);
        if hover_only && !on_control && !cursor.is_some_and(|(x, y)| source.contains(x, y)) {
            self.notice = None;
            self.hide();
            return Ok(());
        }
        let pinned = self
            .progress
            .is_some_and(|(reading, _, _)| reading.toolbar_pinned);
        let now = Instant::now();
        if automatic && self.idle.resume(now) {
            self.entered = Some(now);
        }
        let discover = automatic
            && !hover_only
            && !paused
            && self.entered.is_some_and(|t| now.duration_since(t) < IDLE);
        let active = if automatic {
            self.idle.sample(source, cursor, trigger, now) || on_control
        } else {
            trigger || on_control
        };
        if !pinned && !active && !discover && self.pressed.is_none() {
            self.notice = None;
            self.hide();
            return Ok(());
        }
        self.tick(source, cursor, paused, hover_only, discover, active)?;
        if self.strip.visible && discover && !active {
            self.idle.last_activity = self.entered;
        } else if !self.strip.visible {
            self.idle.last_activity = None;
        }
        Ok(())
    }
    pub(super) fn hide(&mut self) {
        self.notches.reset();
        self.mode = Strip::Read;
        self.tip.hide();
        if self.last.take().is_some() {
            self.strip.release();
            self.pressed = None;
            self.strip.hide();
        }
    }

    // A full-height selection can leave no space outside the reader. Keep
    // these controls above the newly raised, transparent text window.
    pub(super) fn raise_if_inset(&self) -> Result<()> {
        if self.last.is_some_and(|s| s.layout.inset) {
            for popup in [&self.strip, &self.tip].into_iter().filter(|p| p.visible) {
                checked(
                    unsafe {
                        SetWindowPos(
                            popup.hwnd,
                            HWND_TOPMOST,
                            0,
                            0,
                            0,
                            0,
                            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                        )
                    },
                    "无法恢复工具栏层次",
                )?;
            }
        }
        Ok(())
    }

    pub(super) fn tick(
        &mut self,
        source: Rect,
        cursor: Option<(i32, i32)>,
        paused: bool,
        hover_only: bool,
        discover: bool,
        active: bool,
    ) -> Result<bool> {
        let pinned = self
            .progress
            .is_some_and(|(options, _, _)| options.toolbar_pinned);
        let Some((x, y)) = cursor.or_else(|| (pinned || discover).then(|| source.center())) else {
            self.hide();
            return Ok(false);
        };
        self.flags[1] = hover_only;
        let announce = self
            .notice
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() < Duration::from_millis(2000));
        if !announce && self.notice.take().is_some() {
            self.tip.hide()
        }
        let inside = cursor.is_some() && source.contains(x, y);
        let previous = self.last.map(|s| s.layout).filter(|p| p.source == source);
        let over_tools = previous.is_some_and(|p| p.on_path(x, y));
        if inside || over_tools {
            self.last_inside = Instant::now();
        }
        let sticky = self.contains_pointer(source, cursor);
        if !pinned
            && !discover
            && !announce
            && !sticky
            && ((!inside && hover_only) || !source.pad(32, 32).contains(x, y))
        {
            self.hide();
            return Ok(false);
        }
        let mut layout = if let Some(layout) = previous.filter(|_| sticky || pinned) {
            layout
        } else if let Some(layout) = Layout::for_region(source, (x, y), self.plain) {
            layout
        } else {
            self.hide();
            return Ok(inside);
        };
        // Never cover a full-screen selection solely to advertise controls.
        let showing = pinned || discover && !layout.inset;
        if !showing && !active && !announce && !sticky {
            self.hide();
            return Ok(inside);
        }
        layout.mode = self.mode;
        layout.preview = self.preview;
        layout.chapters = self.chapters;
        if let Some((options, _, _)) = self.progress {
            layout.sync(options);
        }
        if self.last.is_some_and(|s| s.layout.rect != layout.rect) {
            self.strip.release();
            self.pressed = None;
        }
        let hot = cursor.and_then(|(cx, cy)| layout.hit(cx - layout.rect.x, cy - layout.rect.y));
        let state = PaintState {
            layout,
            hot,
            pressed: self.pressed,
            paused,
            flags: self.flags,
        };
        if self.last != Some(state) {
            // Crossing from a shown hint to its neighbor updates it immediately.
            let warm = self.tip.visible
                && self
                    .last
                    .is_some_and(|last| last.hot.is_some() && last.layout.mode == layout.mode);
            self.since = if warm {
                Instant::now() - Duration::from_millis(350)
            } else {
                Instant::now()
            };
            self.tip.hide();
            self.strip.display(layout.rect, |dib| {
                paint::toolbar(dib, layout, hot, self.pressed, paused, self.flags)
            })?;
            self.last = Some(state);
        }
        if let Some((label, _)) = &self.notice {
            if !self.tip.visible
                && let Some(rect) = layout.hint(0, label)
            {
                self.tip
                    .display(rect, |dib| paint::tooltip(dib, layout.unit, label))?;
            }
        } else if let Some(index) = hot
            && self.pressed.is_none()
            && !self.tip.visible
            && self.since.elapsed() >= Duration::from_millis(350)
        {
            let mut caption = self.hint(index, paused);
            let slot = match (self.mode, index) {
                (Strip::Read, 0) => Some(2),
                (Strip::Read, 1) => Some(3),
                (Strip::Read, 4) if !self.plain => Some(7),
                (Strip::Read, 13) => Some(5),
                (Strip::Read, 6) => Some(9),
                _ => None,
            };
            if let Some(slot) = slot
                && let Some(ref keys) = self.hotkey_labels
                && !keys[slot].is_empty()
            {
                caption.push_str("   ");
                caption.push_str(&keys[slot]);
            }
            let label = caption.as_str();
            if let Some(rect) = layout.hint(index, label) {
                self.tip
                    .display(rect, |dib| paint::tooltip(dib, layout.unit, label))?;
            }
        }
        Ok(inside || over_tools)
    }
    pub(super) fn owns_window(&self, hwnd: HWND) -> bool {
        hwnd == self.strip.hwnd && self.strip.visible
    }
    pub(super) fn message(&mut self, msg: &MSG) -> Option<Action> {
        if !self.owns_window(msg.hwnd) {
            return None;
        }
        if matches!(msg.message, DOWN | UP | ROLL) {
            self.idle.last_activity = Some(Instant::now());
        }
        if msg.message == ROLL {
            let layout = self.last?.layout;
            if self.mode != layout.mode {
                return None;
            }
            let x = msg.lParam as i16 as i32 - layout.rect.x;
            let y = (msg.lParam >> 16) as i16 as i32 - layout.rect.y;
            let field = match (self.mode, layout.hit(x, y)) {
                (Strip::Read, Some(7..=9)) if self.plain => Some(8),
                (Strip::Type, Some(i @ 1..=5)) => Some(i),
                (Strip::Type, _) => return None,
                _ => None,
            };
            if self.wheel_field != field {
                self.notches.reset();
                self.wheel_field = field;
            }
            if !Rect::new(0, 0, layout.rect.w, layout.rect.h).contains(x, y) {
                return None;
            }
            let wheel = self.notches.add(msg.wParam)?;
            let Some(i) = field else {
                return Some(wheel);
            };
            if self.mode == Strip::Type {
                return Some(Action::Adjust((i - 1) as u8, (msg.wParam >> 16) as i16 > 0));
            }
            // Reading direction does not affect the opacity control.
            let index = if (msg.wParam >> 16) as i16 > 0 { 9 } else { 7 };
            return (!layout.disabled(index)).then_some(ACTIONS[index]);
        }
        let x = msg.lParam as i16 as i32;
        let y = (msg.lParam >> 16) as i16 as i32;
        if self.mode != self.last?.layout.mode {
            return None;
        }
        let hit = self.last?.layout.hit(x, y);
        match msg.message {
            DOWN => {
                self.pressed = hit.filter(|&i| self.last.is_some_and(|v| !v.layout.disabled(i)));
                if self.pressed.is_some() {
                    unsafe {
                        SetCapture(self.strip.hwnd);
                    }
                }
            }
            UP => {
                self.strip.release();
                let start = self.pressed.take()?;
                if hit == Some(start) {
                    if self.last?.layout.disabled(start) {
                        return None;
                    }
                    self.notice = None;
                    if self.mode == Strip::Type && (1..=5).contains(&start) {
                        let l = self.last?.layout;
                        let center = l.button(start).center();
                        let up = if l.vertical {
                            y < center.1
                        } else {
                            x >= center.0
                        };
                        return Some(Action::Adjust((start - 1) as u8, up));
                    }
                    return self.choose(start);
                }
            }
            CANCEL => {
                self.strip.release();
                self.pressed = None;
            }
            _ => {}
        }
        None
    }
}

#[cfg(test)]
#[test]
fn toolbar_only_overlaps_when_monitor_has_no_room_outside() {
    for dpi in [96, 102, 120, 144, 192, 240] {
        for work in [
            Rect::new(0, 0, 1920, 1040),
            Rect::new(-1920, -240, 1920, 1080),
        ] {
            for area in [
                work,
                Rect::new(work.x + 60, work.y, 885, 863),
                Rect::new(work.x, work.y + 260, 1620, 520),
                Rect::new(work.right() - 520, work.y, 520, work.h),
            ] {
                let l = Layout::place(area, work, dpi).unwrap();
                assert_eq!(l.rect.intersect(work), l.rect);
                assert_eq!(l.inset, area == work);
                assert_eq!(l.rect.intersect(area).area() > 0, l.inset);
            }
        }
    }
}
