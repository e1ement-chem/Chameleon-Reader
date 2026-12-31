//! Tiny click-through indicator for the interval between selecting and reading.
//! Its thread owns the Win32 objects and never reads the selected pixels.
use super::{Anchor, Dib, Rect, checked, chrome, handle, labels::Caption, privacy};
use anyhow::{Context, Result, ensure};
use std::{
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, POINT, RECT, SIZE},
        Graphics::Gdi::*,
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE},
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

/// One indicator per interactive capture. Dropping waits for the small layer
/// to disappear before the real text overlay, a new selection or a preview.
pub struct ScanProgress {
    send: mpsc::Sender<Command>,
    worker: Option<JoinHandle<()>>,
}

const OPACITY: u8 = 205;
const FAILURE_DURATION: Duration = Duration::from_millis(1400);
enum Command {
    Update(Status),
    Stop,
}
#[derive(Clone, Copy, Default)]
struct Status {
    progress: Option<u8>,
    failed: Option<Instant>,
}

impl ScanProgress {
    pub fn new(
        area: Rect,
        owner: Option<impl Into<Anchor>>,
        cancel: Arc<AtomicBool>,
        boss: Arc<AtomicBool>,
    ) -> Result<Self> {
        ensure!(area.w > 0 && area.h > 0, "无效的选区");
        #[cfg(test)]
        ensure!(!privacy::input_desktop(), "原生进度验证必须在隔离桌面运行");
        let target = Target {
            area,
            owner: owner.map(Into::into),
            foreground: unsafe { GetForegroundWindow() } as isize,
        };
        let (send, receive) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("scan-progress".into())
            .spawn(move || {
                // Avoid a visible flash on cached or cancelled frames.
                let mut value = Status::default();
                let delay = Instant::now() + Duration::from_millis(58);
                while value.failed.is_none() && Instant::now() < delay {
                    if !poll(
                        &receive,
                        &mut value,
                        delay.saturating_duration_since(Instant::now()),
                    ) {
                        return;
                    }
                }
                if boss.load(Ordering::Acquire) || cancel.load(Ordering::Acquire) {
                    return;
                }
                if let Ok(mut popup) = Popup::new() {
                    popup.run(target, receive, value, &cancel, &boss);
                }
            })
            .context("无法启动识别进度提示")?;
        Ok(Self {
            send,
            worker: Some(worker),
        })
    }

    pub fn update(&self, done: usize, total: usize) {
        let _ = self.send.send(Command::Update(Status {
            progress: percentage(done, total),
            failed: None,
        }));
    }
    /// End measurement without bringing up the main window. The handle
    /// may be retained until the next action: the HWND retires itself.
    pub fn fail(&mut self) {
        let _ = self.send.send(Command::Update(Status {
            progress: None,
            failed: Some(Instant::now()),
        }));
    }
}
impl Drop for ScanProgress {
    fn drop(&mut self) {
        let _ = self.send.send(Command::Stop);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn percentage(done: usize, total: usize) -> Option<u8> {
    (done.min(total) as u128 * 100)
        .checked_div(total as u128)
        .map(|p| p as u8)
}

fn poll(rx: &mpsc::Receiver<Command>, value: &mut Status, timeout: Duration) -> bool {
    let first = match rx.recv_timeout(timeout) {
        Ok(next) => next,
        Err(mpsc::RecvTimeoutError::Timeout) => return true,
        Err(mpsc::RecvTimeoutError::Disconnected) => return false,
    };
    // The terminal message wins even if a late measurement is still queued.
    for command in std::iter::once(first).chain(rx.try_iter()) {
        match command {
            Command::Update(n) if value.failed.is_none() => *value = n,
            Command::Update(_) => (),
            Command::Stop => return false,
        }
    }
    true
}

struct Target {
    area: Rect,
    owner: Option<Anchor>,
    foreground: isize,
}

impl Target {
    fn placement(&mut self, failed: bool) -> Option<Layout> {
        let fg = unsafe { GetForegroundWindow() } as isize;
        let area = if let Some(owner) = self.owner {
            // A user may select text in a visible, inactive window. In that
            // case accept the initial foreground until it changes.
            if fg == owner.hwnd {
                self.foreground = owner.hwnd;
            } else if fg != self.foreground {
                return None;
            }
            let (x, y) = owner.point(self.area, false)?;
            Rect::new(x, y, self.area.w, self.area.h)
        } else {
            if fg != self.foreground {
                return None;
            }
            self.area
        };
        let rect = RECT {
            left: area.x,
            top: area.y,
            right: area.right(),
            bottom: area.bottom(),
        };
        unsafe {
            let monitor = MonitorFromRect(&rect, MONITOR_DEFAULTTONULL);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if monitor.is_null() || GetMonitorInfoW(monitor, &mut info) == 0 {
                return None;
            }
            let (mut dpi, mut vertical) = (96, 96);
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut vertical);
            let r = info.rcMonitor;
            let bounds = Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top);
            Layout::fit(area.intersect(bounds), dpi, failed)
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Layout {
    window: Rect,
    track: Rect,
    text: Option<Rect>,
    font: i32,
}

impl Layout {
    fn fit(area: Rect, dpi: u32, failed: bool) -> Option<Self> {
        if area.w < 1 || area.h < 1 {
            return None;
        }
        let px = |n: i32| ((n * dpi.clamp(72, 480) as i32 + 48) / 96).max(1);
        let caption = area.w >= px(105) && area.h >= px(if failed { 22 } else { 48 });
        if failed && !caption {
            let side = px(18).min(area.w).min(area.h);
            let r = Rect::new(
                area.x + (area.w - side) / 2,
                area.bottom() - side - px(3).min(area.h - side),
                side,
                side,
            );
            return Some(Self {
                window: r,
                track: Rect::new(0, 0, side, side),
                text: None,
                font: px(12),
            });
        }
        let h = if caption {
            px(20)
        } else {
            px(6).min((area.h / 3).max(1))
        };
        let w = px(if caption { 152 } else { 92 }).min(area.w - 2 * px(6).min(area.w / 10));
        let y = area.bottom() - h - px(if caption { 4 } else { 2 }).min((area.h - h) / 2);
        let window = Rect::new(area.x + (area.w - w) / 2, y, w, h);
        let inset = if caption {
            px(10)
        } else {
            px(2).min((h - 1) / 2).min((w - 1) / 2)
        };
        let tail = if caption { px(45) } else { inset };
        let height = if caption {
            px(4)
        } else {
            (h - 2 * inset).max(1)
        };
        let track = Rect::new(inset, (h - height) / 2, w - inset - tail, height);
        Some(Self {
            window,
            track,
            text: caption.then_some(Rect::new(w - tail, 0, tail - px(5), h)),
            font: px(12),
        })
    }
}

struct Popup {
    hwnd: HWND,
    image: Option<Dib>,
    shown: Option<(Layout, Mark)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    Percent(u8),
    Waiting(u8),
    Failed,
}

impl Popup {
    fn new() -> Result<Self> {
        let hwnd = handle(
            unsafe {
                CreateWindowExW(
                    WS_EX_NOACTIVATE
                        | WS_EX_TOOLWINDOW
                        | WS_EX_LAYERED
                        | WS_EX_TRANSPARENT
                        | WS_EX_TOPMOST,
                    w!("STATIC"),
                    w!("变色龙 · 识别进度"),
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
            },
            "无法建立识别进度提示",
        )?;
        privacy::auxiliary(hwnd);
        Ok(Self {
            hwnd,
            image: None,
            shown: None,
        })
    }

    fn run(
        &mut self,
        mut target: Target,
        rx: mpsc::Receiver<Command>,
        mut value: Status,
        cancel: &AtomicBool,
        boss: &AtomicBool,
    ) {
        let mut motion = 1i32;
        unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                (&mut motion as *mut i32).cast(),
                0,
            );
        }
        let start = Instant::now();
        let mut message = MSG::default();
        loop {
            unsafe {
                while PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    if matches!(message.message, WM_QUIT | WM_CLOSE) {
                        return;
                    }
                    DispatchMessageW(&message);
                }
            }
            if cancel.load(Ordering::Acquire) || boss.load(Ordering::Acquire) {
                return;
            }
            if value
                .failed
                .is_some_and(|at| at.elapsed() >= FAILURE_DURATION)
            {
                return;
            }
            if let Some(layout) = target.placement(value.failed.is_some()) {
                // Only observe Esc while the indicator is present, and never
                // look at the input desktop from a disconnected test session.
                if privacy::input_desktop() && unsafe { GetAsyncKeyState(VK_ESCAPE as i32) } < 0 {
                    cancel.store(true, Ordering::Release);
                    return;
                }
                let mark = match (value.progress, value.failed) {
                    (_, Some(_)) => Mark::Failed,
                    (Some(percent), _) => Mark::Percent(percent),
                    _ => {
                        let period = if motion == 0 { 3.6 } else { 1.6 };
                        let phase = start.elapsed().as_secs_f32() * std::f32::consts::TAU / period;
                        Mark::Waiting(((1. - phase.cos()) * 127.5).round() as u8)
                    }
                };
                if self.display(layout, mark).is_err() {
                    return;
                }
            } else if self.shown.take().is_some() {
                unsafe {
                    ShowWindow(self.hwnd, SW_HIDE);
                }
            }
            if !poll(&rx, &mut value, Duration::from_millis(25)) {
                return;
            }
        }
    }

    fn display(&mut self, layout: Layout, mark: Mark) -> Result<()> {
        if self.shown == Some((layout, mark)) {
            return Ok(());
        }
        let r = layout.window;
        if self.image.as_ref().is_none_or(|d| (d.w, d.h) != (r.w, r.h)) {
            self.image = Some(Dib::compatible(null_mut(), r.w, r.h)?);
        }
        let image = self.image.as_mut().unwrap();
        paint(image, layout, mark);
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: OPACITY,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            checked(
                UpdateLayeredWindow(
                    self.hwnd,
                    null_mut(),
                    &POINT { x: r.x, y: r.y },
                    &SIZE { cx: r.w, cy: r.h },
                    image.dc,
                    &POINT::default(),
                    0,
                    &blend,
                    ULW_ALPHA,
                ),
                "无法刷新进度",
            )?;
            if self.shown.is_none() {
                checked(
                    SetWindowPos(
                        self.hwnd,
                        HWND_TOPMOST,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    ),
                    "无法显示进度",
                )?;
            }
        }
        self.shown = Some((layout, mark));
        Ok(())
    }
}
impl Drop for Popup {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.hwnd);
        }
    }
}

fn capsule(d: &mut Dib, r: Rect, color: u32) {
    let half = r.h as f32 * 0.5;
    let width = r.w as f32 * 0.5;
    let radius = half.min(width);
    let [_, red, green, blue] = color.to_be_bytes();
    let stride = d.w;
    let pixels = d.pixels_mut();
    for y in 0..r.h {
        for x in 0..r.w {
            let dx = ((x as f32 + 0.5 - width).abs() - width + radius).max(0.);
            let dy = ((y as f32 + 0.5 - half).abs() - half + radius).max(0.);
            let alpha =
                ((radius + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0., 1.) * 255.).round() as u32;
            let pixel = &mut pixels[((y + r.y) * stride + x + r.x) as usize];
            let old = pixel.to_le_bytes();
            let rgb = [blue, green, red, 255];
            *pixel = u32::from_le_bytes(std::array::from_fn(|c| {
                ((u32::from(rgb[c]) * alpha + u32::from(old[c]) * (255 - alpha) + 127) / 255) as u8
            }));
        }
    }
}

fn paint(d: &mut Dib, layout: Layout, mark: Mark) {
    d.pixels_mut().fill(0);
    capsule(d, Rect::new(0, 0, d.w, d.h), chrome::current().tip);
    if mark == Mark::Failed {
        let caption = Rect::new(0, 0, d.w, d.h);
        if d.h < 10 || d.w < 10 {
            capsule(d, caption, chrome::DARK.yellow);
            return;
        }
        Caption {
            text: if layout.text.is_some() {
                "未识别到正文"
            } else {
                "!"
            },
            size: layout.font,
            bold: false,
            ink: chrome::TIP_TEXT,
            align: DT_CENTER,
        }
        .draw(d.pixels_mut(), caption.w, caption);
        return;
    }
    let mut track = layout.track;
    if let Some(caption) = layout.text {
        if let Mark::Percent(percent) = mark {
            Caption {
                text: &format!("{percent}%"),
                size: layout.font,
                bold: false,
                ink: chrome::TIP_TEXT,
                align: DT_CENTER,
            }
            .draw(d.pixels_mut(), layout.window.w, caption);
        } else {
            track.w = d.w - 2 * track.x;
        }
    }
    capsule(d, track, 0x596575);
    let mut indicator = track;
    match mark {
        Mark::Percent(n) => {
            indicator.w = (track.w * i32::from(n) + 50) / 100;
            if n > 0 {
                indicator.w = indicator.w.max(1);
            }
        }
        Mark::Failed => return,
        Mark::Waiting(t) => {
            indicator.w = (track.w / 3).max(1);
            indicator.x += (track.w - indicator.w) * i32::from(t) / 255;
        }
    }
    capsule(d, indicator, chrome::DARK.accent);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_indicators_stay_inside_the_capture_at_every_scale() {
        for dpi in [72, 96, 102, 120, 144, 192, 240, 288, 384, 480] {
            for w in [
                1, 2, 4, 7, 10, 13, 20, 25, 50, 86, 103, 105, 151, 152, 164, 300, 567, 800, 4096,
            ] {
                for h in [1, 2, 3, 4, 8, 12, 18, 22, 23, 42, 48, 64, 81, 260, 2160] {
                    for failed in [false, true] {
                        let selection = Rect::new(-1308, -91, w, h);
                        let l = Layout::fit(selection, dpi, failed).unwrap();
                        let absolute = l.window;
                        assert!(absolute.w >= 1 && absolute.h >= 1);
                        assert_eq!(absolute, absolute.intersect(selection));
                        let local = Rect::new(0, 0, absolute.w, absolute.h);
                        assert!(l.track.w > 0 && l.track.h > 0);
                        assert_eq!(l.track, local.intersect(l.track));
                        if let Some(text) = l.text {
                            assert_eq!(text, local.intersect(text));
                            assert_eq!(text.intersect(l.track).area(), 0);
                        }
                    }
                }
            }
        }
        let regular = Layout::fit(Rect::new(0, 0, 1024, 600), 96, false).unwrap();
        assert_eq!(regular.window, Rect::new(436, 576, 152, 20));
        let line = Layout::fit(Rect::new(10, 100, 527, 15), 96, false).unwrap();
        assert!(line.text.is_none() && line.window.h <= 5);
        assert!(Layout::fit(Rect::default(), 96, false).is_none());
    }

    #[test]
    fn numeric_display_never_rounds_to_completion_early() {
        assert_eq!(percentage(0, 0), None);
        assert_eq!(percentage(0, 14), Some(0));
        assert_eq!(percentage(3, 5), Some(60));
        assert_eq!(percentage(1, 3), Some(33));
        assert_eq!(percentage(999, 1000), Some(99));
        assert_eq!(percentage(102, 100), Some(100));
        assert_eq!(percentage(usize::MAX - 1, usize::MAX), Some(99));
        let (tx, rx) = mpsc::channel();
        let mut current = Status::default();
        for i in 1..=48 {
            tx.send(Command::Update(Status {
                progress: percentage(i, 48),
                failed: None,
            }))
            .unwrap();
        }
        assert!(poll(&rx, &mut current, Duration::ZERO));
        assert_eq!(current.progress, Some(100));
        let at = Instant::now();
        tx.send(Command::Update(Status {
            progress: None,
            failed: Some(at),
        }))
        .unwrap();
        tx.send(Command::Update(Status {
            progress: Some(100),
            failed: None,
        }))
        .unwrap();
        assert!(poll(&rx, &mut current, Duration::ZERO));
        assert_eq!(current.failed, Some(at));
        tx.send(Command::Stop).unwrap();
        assert!(!poll(&rx, &mut current, Duration::ZERO));
    }

    #[test]
    fn premultiplied_pixels_and_measured_fill_are_consistent() -> Result<()> {
        for dpi in [96, 102, 120, 144, 192, 240, 288] {
            for (width, height) in [(514, 186), (60, 23), (400, 1), (1, 1), (13, 9)] {
                for state in [
                    Mark::Percent(0),
                    Mark::Waiting(127),
                    Mark::Percent(60),
                    Mark::Percent(100),
                    Mark::Failed,
                ] {
                    let layout =
                        Layout::fit(Rect::new(0, 0, width, height), dpi, state == Mark::Failed)
                            .unwrap();
                    let r = layout.window;
                    let mut dib = Dib::compatible(null_mut(), r.w, r.h)?;
                    paint(&mut dib, layout, state);
                    assert!(dib.pixels().iter().any(|v| *v != 0));
                    for &pixel in dib.pixels() {
                        let [b, g, r, a] = pixel.to_le_bytes();
                        assert!(b <= a && g <= a && r <= a);
                    }
                    if r.w >= 12 && r.h >= 12 {
                        assert_eq!(dib.pixels()[0], 0);
                    }
                    if width == 514 && state == Mark::Percent(60) {
                        let track = layout.track;
                        let fill = |fraction: i32| {
                            let x = track.x + track.w * fraction / 100;
                            let y = track.y + track.h / 2;
                            dib.pixels()[(y * r.w + x) as usize] & 0xffffff
                        };
                        assert_eq!(fill(40), chrome::DARK.accent);
                        assert_eq!(fill(80), 0x596575);
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn synthetic_progress_sample() -> Result<()> {
        let Some(out) = std::env::var_os("CHAMELEON_PROGRESS_REPORT") else {
            return Ok(());
        };
        let root = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&root)?;
        let example =
            image::load_from_memory(include_bytes!("../../assets/example.png"))?.into_rgb8();
        let selection = Rect::image(&example);
        for (name, state) in [
            ("scan-progress", Mark::Percent(60)),
            ("scan-waiting", Mark::Waiting(110)),
            ("scan-failed", Mark::Failed),
        ] {
            let layout = Layout::fit(selection, 96, state == Mark::Failed).unwrap();
            let r = layout.window;
            let mut dib = Dib::compatible(null_mut(), r.w, r.h)?;
            paint(&mut dib, layout, state);
            let mut picture = if state == Mark::Failed {
                image::RgbImage::from_pixel(
                    example.width(),
                    example.height(),
                    image::Rgb([242, 246, 248]),
                )
            } else {
                example.clone()
            };
            for (i, px) in dib.pixels().iter().enumerate() {
                let x = r.x + i as i32 % r.w;
                let y = r.y + i as i32 / r.w;
                let dest = picture.get_pixel_mut(x as u32, y as u32);
                let [b, g, r, a] = px.to_le_bytes();
                let alpha = u32::from(a) * u32::from(OPACITY);
                for (old, src) in dest.0.iter_mut().zip([r, g, b]) {
                    *old = ((u32::from(src) * u32::from(OPACITY) * 255
                        + u32::from(*old) * (65025 - alpha)
                        + 32512)
                        / 65025) as u8;
                }
            }
            assert_ne!(picture, example);
            picture.save(root.join(format!("{name}.png")))?;
        }
        Ok(())
    }

    #[test]
    #[ignore = "use a separate, non-input Win32 test desktop"]
    fn isolated_scan_progress_lifecycle() -> Result<()> {
        assert!(!privacy::input_desktop());
        assert!(std::env::var_os("CHAMELEON_SCAN_DESKTOP").is_some());
        struct Host(HWND);
        impl Drop for Host {
            fn drop(&mut self) {
                unsafe {
                    DestroyWindow(self.0);
                }
            }
        }
        let mut monitor = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        unsafe {
            let primary = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
            assert_ne!(GetMonitorInfoW(primary, &mut monitor), 0);
        }
        let work = monitor.rcMonitor;
        let w = (work.right - work.left - 124).clamp(150, 480);
        let h = (work.bottom - work.top - 110).clamp(85, 224);
        let area = Rect::new(work.left + 34, work.top + 41, w, h);
        let host = Host(handle(
            unsafe {
                CreateWindowExW(
                    WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                    w!("BUTTON"),
                    w!("Scan test host"),
                    WS_POPUP,
                    area.x,
                    area.y,
                    area.w,
                    area.h,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null(),
                )
            },
            "无法建立受控窗口",
        )?);
        let foreground = unsafe { GetForegroundWindow() };
        unsafe {
            ShowWindow(host.0, SW_SHOWNOACTIVATE);
        }
        let owner = Anchor {
            hwnd: host.0 as isize,
            pid: std::process::id(),
            original: super::super::window_rect(host.0).unwrap(),
            dpi: unsafe { super::super::GetDpiForWindow(host.0) },
        };
        assert_eq!(owner.original, area);
        let wait = |name: &str, ok: &dyn Fn() -> bool| {
            let began = Instant::now();
            while !ok() {
                assert!(began.elapsed() < Duration::from_secs(4), "timeout: {name}");
                thread::sleep(Duration::from_millis(5));
            }
        };
        let bar = || unsafe {
            let top = FindWindowW(w!("STATIC"), w!("变色龙 · 识别进度"));
            if !top.is_null() && super::super::pid(top) == std::process::id() {
                top
            } else {
                null_mut()
            }
        };
        let shown = || !bar().is_null() && unsafe { IsWindowVisible(bar()) != 0 };
        let cancel = Arc::new(AtomicBool::new(false));
        let boss = Arc::new(AtomicBool::new(false));
        let make = || ScanProgress::new(area, Some(owner), cancel.clone(), boss.clone());
        let task = make()?;
        wait("indeterminate progress", &shown);
        let first = bar();
        let rect = super::super::window_rect(first).unwrap();
        assert_eq!(rect.intersect(area), rect);
        let flags = unsafe { GetWindowLongPtrW(first, GWL_EXSTYLE) } as u32;
        for style in [
            WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW,
            WS_EX_TRANSPARENT,
            WS_EX_LAYERED,
        ] {
            assert_ne!(flags & style, 0);
        }
        let (x, y) = rect.center();
        assert_eq!(unsafe { WindowFromPoint(POINT { x, y }) }, host.0);
        for n in 0..=20 {
            task.update(n, 20);
        }
        let moved = area.shifted(52, 17);
        unsafe {
            SetWindowPos(
                host.0,
                null_mut(),
                moved.x,
                moved.y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        wait("same owner moved", &|| {
            super::super::window_rect(first) == Some(rect.shifted(52, 17))
        });
        unsafe {
            ShowWindow(host.0, SW_HIDE);
        }
        wait("owner hidden", &|| !shown());
        unsafe {
            SetWindowPos(
                host.0,
                null_mut(),
                area.x,
                area.y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
        wait("owner restored", &shown);
        drop(task);
        assert!(bar().is_null());
        let mut times = vec![];
        for trigger in [&cancel, &boss] {
            let mut task = make()?;
            task.update(1, 5);
            wait("pending", &shown);
            if Arc::ptr_eq(trigger, &boss) {
                task.fail();
            }
            let t = Instant::now();
            trigger.store(true, Ordering::Release);
            wait("job cancelled or hidden", &|| bar().is_null());
            times.push(t.elapsed().as_millis() as u64);
            drop(task);
            trigger.store(false, Ordering::Release);
        }
        let mut task = make()?;
        wait("started", &shown);
        let t = Instant::now();
        task.fail();
        wait("brief failure expired", &|| bar().is_null());
        let expired = t.elapsed().as_millis() as u64;
        assert!((1400..=2300).contains(&expired));
        drop(task);
        assert_eq!(unsafe { GetForegroundWindow() }, foreground);
        if let Some(dir) = std::env::var_os("CHAMELEON_PROGRESS_REPORT") {
            let report = serde_json::json!({
                "ok":true,"version":env!("CARGO_PKG_VERSION"),
                "private_desktop":true,"real_screen_capture":false,
                "selection":area,"indicator":rect,"opacity":OPACITY,
                "click_through":true,"focus_unchanged":true,"relocation_verified":true,
                "hidden_with_owner":true,"drop_synchronous":true,
                "cancel_ms":times[0],"boss_ms":times[1],"failed_ms":expired,
            });
            std::fs::write(
                std::path::PathBuf::from(dir).join("scan-progress.json"),
                serde_json::to_vec_pretty(&report)?,
            )?;
        }
        Ok(())
    }
}
