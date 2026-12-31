//! End-to-end editor check. Run through tools/live_check.py only. The app,
//! the hotkey controller and the native reader are real; all inputs are the
//! built-in demo, a synthetic target, and local messages to this process.
#![cfg(not(test))]

#[path = "../src/app.rs"]
mod app;
#[path = "../src/cpu_painter.rs"]
mod cpu_painter;
#[path = "../src/ui.rs"]
mod ui;

use anyhow::{Context, Result, bail, ensure};
use chameleon::{
    desktop::{self, Action, DirectFrame},
    model::{Rect, Segment, Tuning},
    reader::{self, Mode, Page},
    reading::{Reading, Step},
};
use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde_json::{Value, json};
use std::{
    ffi::c_void,
    fs,
    io::Write,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, POINT, RECT},
        Graphics::Gdi::{
            GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
            ScreenToClient,
        },
        System::Threading::GetCurrentThreadId,
        UI::{
            Input::KeyboardAndMouse::{VK_ESCAPE, VK_RETURN},
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

type Point = (i32, i32);
const HOTKEY_BASE: usize = 0x4a70;
const REOPEN_OFFSET: usize = 73;

fn private_session() -> Result<PathBuf> {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetThreadDesktop(id: u32) -> *mut c_void;
        fn GetUserObjectInformationW(
            h: *mut c_void,
            index: i32,
            info: *mut c_void,
            bytes: u32,
            written: *mut u32,
        ) -> i32;
    }
    let expected = std::env::var("CHAMELEON_LIVE_DESKTOP")
        .context("Run tools/live_check.py on a private desktop")?;
    ensure!(expected.starts_with("ChameleonLiveTest") && expected.len() > 30);
    let mut buffer = [0u16; 256];
    let mut written = 0;
    unsafe {
        let desktop = GetThreadDesktop(GetCurrentThreadId());
        ensure!(!desktop.is_null());
        ensure!(
            GetUserObjectInformationW(
                desktop,
                2,
                buffer.as_mut_ptr().cast(),
                size_of_val(&buffer) as u32,
                &mut written
            ) != 0
        );
    }
    let end = buffer.iter().position(|&x| x == 0).unwrap_or(buffer.len());
    ensure!(
        String::from_utf16(&buffer[..end])? == expected,
        "not the test desktop"
    );
    let profile = PathBuf::from(std::env::var_os("LOCALAPPDATA").context("missing test profile")?);
    ensure!(profile.canonicalize()? == std::env::current_dir()?.canonicalize()?);
    ensure!(fs::read_to_string(profile.join("session.txt"))? == expected);
    Ok(profile)
}

fn log(root: &Path, msg: &str) {
    if let Ok(mut out) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(root.join("trace.txt"))
    {
        let _ = writeln!(out, "{msg}");
    }
}

fn owned(h: HWND) -> bool {
    let mut pid = 0;
    if h.is_null() {
        return false;
    }
    unsafe {
        GetWindowThreadProcessId(h, &mut pid);
    }
    pid == std::process::id()
}
fn post(h: HWND, message: u32, wp: usize, lp: isize) -> Result<()> {
    ensure!(owned(h), "refused message to non-test window");
    ensure!(
        unsafe { PostMessageW(h, message, wp, lp) } != 0,
        "PostMessageW failed for {message}"
    );
    Ok(())
}
fn rect(h: HWND) -> Result<Rect> {
    ensure!(owned(h));
    let mut r = RECT::default();
    ensure!(
        unsafe { GetWindowRect(h, &mut r) } != 0,
        "cannot locate test popup"
    );
    Ok(Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top))
}

fn synthetic_target(case: Case, w: i32, h: i32) -> Result<Rect> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTONEAREST);
        ensure!(
            GetMonitorInfoW(monitor, &mut info) != 0,
            "no display for test desktop"
        );
    }
    let work = info.rcWork;
    ensure!(
        work.right - work.left > w + 20 && work.bottom - work.top > h + 100,
        "display is smaller than this fixture"
    );
    let (x, y) = match case {
        Case::Count => (work.left, work.top),
        Case::Cancel => (work.right - w, work.bottom - h),
        Case::Undo => (work.left, work.bottom - h),
        Case::WheelSingle => (work.right - w, work.top),
        _ => (
            (work.right + work.left - w) / 2,
            (work.bottom + work.top - h) / 2,
        ),
    };
    Ok(Rect::new(x, y, w, h))
}

fn wait_for<T>(label: &str, mut test: impl FnMut() -> Option<T>) -> Result<T> {
    let begin = Instant::now();
    loop {
        if let Some(result) = test() {
            return Ok(result);
        }
        ensure!(
            begin.elapsed() < Duration::from_secs(5),
            "timed out waiting for {label}"
        );
        sleep(12)
    }
}
fn sleep(ms: u64) {
    thread::sleep(Duration::from_millis(ms));
}

#[derive(Clone, Copy, Debug)]
enum Layer {
    Reader,
    Input,
    Bar,
    ReadingInput,
    Hint,
}
impl Layer {
    fn window(self) -> Option<HWND> {
        let (class, name) = match self {
            Self::Reader => (w!("STATIC"), w!("变色龙 · 原位覆盖")),
            Self::Input => (w!("Chameleon.DirectEdit"), w!("变色龙 · 原位编辑")),
            Self::Bar => (w!("Chameleon.DirectEdit"), w!("变色龙 · 行内工具")),
            Self::ReadingInput => (w!("Chameleon.ReadingInput"), std::ptr::null()),
            Self::Hint => (w!("Chameleon.DirectEdit"), w!("变色龙 · 编辑提示")),
        };
        let hwnd = unsafe { FindWindowW(class, name) };
        (owned(hwnd) && unsafe { IsWindowVisible(hwnd) } != 0).then_some(hwnd)
    }
    fn wait(self) -> Result<HWND> {
        wait_for(&format!("visible {self:?}"), || self.window())
    }
    fn gone(self) -> Result<()> {
        wait_for(&format!("hidden {self:?}"), || {
            self.window().is_none().then_some(())
        })
    }
}

fn packed((x, y): Point) -> isize {
    ((x as u16 as u32) | ((y as u16 as u32) << 16)) as isize
}
fn hit(h: HWND, p: Point) -> bool {
    owned(h) && unsafe { WindowFromPoint(POINT { x: p.0, y: p.1 }) } == h
}
fn pointer(h: HWND, msg: u32, p: Point) -> Result<()> {
    ensure!(owned(h));
    let mut pt = POINT { x: p.0, y: p.1 };
    ensure!(unsafe { ScreenToClient(h, &mut pt) } != 0);
    post(
        h,
        msg,
        usize::from(msg == WM_LBUTTONDOWN || msg == WM_MOUSEMOVE),
        packed((pt.x, pt.y)),
    )
}
fn click(h: HWND, p: Point) -> Result<()> {
    ensure!(hit(h, p), "test click missed expected control at {p:?}");
    pointer(h, WM_LBUTTONDOWN, p)?;
    pointer(h, WM_LBUTTONUP, p)
}
fn drag(h: HWND, start: Point, end: Point, steps: i32) -> Result<()> {
    ensure!(hit(h, start), "drag origin not on edit surface");
    pointer(h, WM_LBUTTONDOWN, start)?;
    for i in 1..steps {
        let x = start.0 + (end.0 - start.0) * i / steps;
        let y = start.1 + (end.1 - start.1) * i / steps;
        pointer(h, WM_MOUSEMOVE, (x, y))?;
        if i == steps / 2 {
            sleep(85)
        }
    }
    pointer(h, WM_LBUTTONUP, end)?;
    sleep(140);
    Ok(())
}

#[derive(Clone, Copy, Debug)]
enum Control {
    Minus,
    Plus,
    Value,
    Visibility,
    All,
    Undo,
    Cancel,
    Done,
}
impl Control {
    fn press(self) -> Result<()> {
        self.send()?;
        sleep(100);
        Ok(())
    }
    fn send(self) -> Result<()> {
        // Sample centres in the real rendered tool window, scaled to its
        // measured size. No private model methods or command queue writes.
        let hwnd = Layer::Bar.wait()?;
        let r = rect(hwnd)?;
        let compact = r.w < 7 * r.h;
        let (w, h) = if compact { (332, 90) } else { (595, 48) };
        let (x, y) = match self {
            Self::Minus => (137, 24),
            Self::Plus => (226, 24),
            Self::Value => (181, 24),
            Self::Visibility => (286, 24),
            Self::All => {
                if compact {
                    (34, 66)
                } else {
                    (353, 24)
                }
            }
            Self::Undo => {
                if compact {
                    (133, 66)
                } else {
                    (452, 24)
                }
            }
            Self::Cancel => {
                if compact {
                    (242, 66)
                } else {
                    (505, 24)
                }
            }
            Self::Done => {
                if compact {
                    (296, 66)
                } else {
                    (558, 24)
                }
            }
        };
        let point = (r.x + x * r.w / w, r.y + y * r.h / h);
        click(hwnd, point).with_context(|| format!("press {self:?}"))?;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Case {
    First,
    Count,
    Cancel,
    Span,
    AcrossScales,
    Width,
    Undo,
    Move,
    Escape,
    KeepOne,
    All,
    WheelPage,
    WheelRow,
    WheelSingle,
    WheelEdit,
    Manual,
    EndOfBook,
    Burst,
    UndoBudget,
    RestoreAuto,
    PauseInEdit,
    ReturnInEdit,
    Rapid,
    FromEditor,
    Reopen,
}
const CASES: [Case; 24] = [
    Case::First,
    Case::Count,
    Case::Cancel,
    Case::Span,
    Case::AcrossScales,
    Case::Width,
    Case::Undo,
    Case::Move,
    Case::Escape,
    Case::KeepOne,
    Case::All,
    Case::WheelPage,
    Case::WheelRow,
    Case::WheelSingle,
    Case::WheelEdit,
    Case::Manual,
    Case::EndOfBook,
    Case::Burst,
    Case::UndoBudget,
    Case::RestoreAuto,
    Case::PauseInEdit,
    Case::ReturnInEdit,
    Case::Rapid,
    Case::FromEditor,
];
impl Case {
    fn step(self) -> Step {
        match self {
            Self::WheelRow => Step::Row,
            Self::WheelSingle => Step::Single,
            _ => Step::Page,
        }
    }
    fn initial_line(self) -> usize {
        match self {
            Self::Width | Self::Undo | Self::Move | Self::Escape => 3,
            Self::AcrossScales => 2,
            Self::Burst | Self::WheelSingle | Self::UndoBudget | Self::RestoreAuto => 1,
            _ => 0,
        }
    }
}

struct Driver {
    post_reader: Box<dyn Fn(Action) + Send>,
    profile: PathBuf,
    main: isize,
    keys: isize,
    case: Case,
    area: Rect,
    frame: DirectFrame,
    next: usize,
    second_page: usize,
    initial: usize,
    started: Instant,
}
impl Driver {
    fn hotkey(&self, action: Action) -> Result<()> {
        let id = Action::KEYS
            .iter()
            .position(|&a| a == action)
            .context("missing action")?;
        // Only allow actions that cannot capture the desktop or open a target.
        ensure!(matches!(
            action,
            Action::Direct
                | Action::Boss
                | Action::Wheel
                | Action::Toggle
                | Action::Next
                | Action::Previous
                | Action::Edit
        ));
        post(self.keys as HWND, WM_HOTKEY, HOTKEY_BASE + id, 0)
    }
    fn progress(&self) -> Option<usize> {
        let bytes = fs::read(self.profile.join("Chameleon/progress.json")).ok()?;
        let value: Value = serde_json::from_slice(&bytes).ok()?;
        if value["key"] != app::workspace::SAMPLE {
            return None;
        }
        value["offset"].as_u64().map(|n| n as usize)
    }
    fn expect(&self, offset: usize) -> Result<()> {
        wait_for(&format!("book offset {offset}"), || {
            (self.progress() == Some(offset)).then_some(())
        })
    }
    fn hold(&self, offset: usize, ms: u64) -> Result<()> {
        let now = Instant::now();
        while now.elapsed() < Duration::from_millis(ms) {
            if let Some(n) = self.progress() {
                ensure!(n == offset, "unexpected advancement {offset} to {n}")
            }
            sleep(24);
        }
        self.expect(offset)
    }
    fn cell(&self, row: usize, cell: usize) -> Point {
        self.frame.lines[row].cells[cell]
            .shifted(self.area.x, self.area.y)
            .center()
    }
    fn open(&self) -> Result<HWND> {
        self.hotkey(Action::Direct)?;
        self.check_open()
    }
    fn check_open(&self) -> Result<HWND> {
        let h = Layer::Input.wait()?;
        Layer::ReadingInput.gone()?;
        Layer::Bar.wait()?;
        ensure!(
            hit(h, self.cell(self.frame.selected, 3)),
            "the selected row did not gain an input layer"
        );
        Ok(h)
    }
    fn check_closed(&self) -> Result<()> {
        Layer::Input.gone()?;
        Layer::Bar.gone()?;
        Layer::Reader.wait()?;
        Layer::ReadingInput.wait()?;
        ensure!(
            desktop::minimized(self.main),
            "opening the workbench ended reading"
        );
        Ok(())
    }
    fn cell_click(&self, h: HWND, row: usize) -> Result<()> {
        click(h, self.cell(row, 2))?;
        sleep(100);
        Ok(())
    }
    fn width(&self, h: HWND, delta: i32) -> Result<()> {
        let r = self.frame.lines[3].area.shifted(self.area.x, self.area.y);
        let (x, y) = (r.right() + 5, r.center().1);
        // The grip reaches beyond the data box. At high DPI a slightly
        // larger inset keeps the point centred on the side handle.
        let scale = rect(Layer::Bar.wait()?)?;
        let factor = if scale.w < 7 * scale.h {
            scale.h as f64 / 90.
        } else {
            scale.h as f64 / 48.
        };
        let x = x - 5 + (factor * 5.).round() as i32;
        drag(h, (x, y), (x + delta, y), 24)?;
        Ok(())
    }
    fn move_row(&self, h: HWND) -> Result<()> {
        let row = self.frame.lines[3].area.shifted(self.area.x, self.area.y);
        let bar = rect(Layer::Bar.wait()?)?;
        let ratio = if bar.w < 7 * bar.h {
            bar.h as f64 / 90.
        } else {
            bar.h as f64 / 48.
        };
        let x = row.x - (5. * ratio).round() as i32 - (15. * ratio).round() as i32;
        let y = row.center().1;
        drag(h, (x, y), (x + 9, y + 2), 33)
    }
    // The interactive input desktop is never used by this QA process.
    // Exercise the real notch accumulator and reader dispatch separately
    // from native hook registration and hit testing in wheel_check.py.
    fn wheel_edit(&self) -> Result<Value> {
        self.hotkey(Action::Wheel)?;
        Layer::ReadingInput.wait()?;
        let input = self.open()?;
        (self.post_reader)(Action::WheelDown);
        self.hold(0, 90)?;
        self.cell_click(input, 2)?;
        Control::Minus.press()?;
        Control::Cancel.press()?;
        self.check_closed()?;
        Layer::ReadingInput.wait()?;
        (self.post_reader)(Action::WheelDown);
        self.expect(self.next)?;
        self.hotkey(Action::Wheel)?;
        Ok(
            json!({"direct_hotkey":true,"wheel_suspended_during_edit":true,
                    "wheel_restored_after_cancel":true,"offset":self.next}),
        )
    }
    fn wheel(&self) -> Result<Value> {
        self.hotkey(Action::Wheel)?;
        let reader = Layer::Reader.wait()?;
        let input = Layer::ReadingInput.wait()?;
        if self.case == Case::WheelSingle {
            // Editing row 2 must not move the single visible line or its input surface.
            ensure!(hit(input, self.cell(0, 3)));
            ensure!(!hit(input, self.cell(1, 3)));
        } else {
            ensure!(hit(input, self.cell(self.frame.selected, 3)));
        }
        ensure!(!hit(reader, self.area.center()));
        let mut wheel = desktop::WheelAccumulator::default();
        let mut notch = |delta: i16| {
            if let Some(a) = wheel.add((delta as u16 as usize) << 16) {
                for _ in 0..wheel.steps() {
                    (self.post_reader)(a);
                }
            }
        };
        for _ in 0..3 {
            notch(-30)
        }
        self.hold(0, 190)?;
        notch(-30);
        self.expect(self.next)?;
        notch(120);
        self.expect(0)?;
        notch(-240);
        wait_for("double wheel", || {
            self.progress().filter(|&v| v > self.next)
        })?;
        notch(240);
        self.expect(0)?;
        self.hotkey(Action::Boss)?;
        Layer::Reader.gone()?;
        Layer::ReadingInput.gone()?;
        notch(-120);
        self.hold(0, 90)?;
        self.hotkey(Action::Boss)?;
        Layer::Reader.wait()?;
        notch(-120);
        self.expect(self.next)?;
        self.hotkey(Action::Wheel)?;
        notch(120);
        self.hold(self.next, 90)?;
        self.hotkey(Action::Wheel)?;
        notch(120);
        self.expect(0)?;
        notch(-120);
        self.expect(self.next)?;
        Ok(
            json!({"step":self.case.step().label(),"wheel_offsets":[0,self.next,0,self.next],
            "high_resolution_deltas":[-30,-30,-30,-30],"coalesced_two_notches":true,
            "wheel_hidden_by_boss":true,"partial_scroll_held":true,"no_input_pad":true,
            "input":"private notch accumulator plus native action messages"}),
        )
    }
    fn manual(&self) -> Result<Value> {
        // This process starts from a legacy profile that requested a
        // one-second turn. Repeatedly wait beyond that period, then use
        // explicit key commands, including after hiding and editing.
        self.hold(self.initial, 1300)?;
        self.open()?;
        self.hold(self.initial, 1240)?;
        Control::Cancel.press()?;
        self.check_closed()?;
        self.hotkey(Action::Toggle)?;
        Layer::Reader.gone()?;
        self.hold(self.initial, 1240)?;
        self.hotkey(Action::Toggle)?;
        Layer::Reader.wait()?;
        self.hold(self.initial, 1240)?;
        self.hotkey(Action::Next)?;
        self.expect(self.next)?;
        self.hold(self.next, 1260)?;
        self.hotkey(Action::Previous)?;
        self.expect(self.initial)?;
        self.hotkey(Action::Next)?;
        self.expect(self.next)?;
        self.hotkey(Action::Next)?;
        self.expect(self.second_page)?;
        self.hold(self.second_page, 1260)?;
        Ok(json!({
            "legacy_idle_verified":true,"idle_unchanged":true,
            "suspended_during_edit":true,"suspended_while_hidden":true,
            "manual_offsets":[self.initial,self.next,self.initial,self.next,self.second_page],
            "manual_unit":"page"
        }))
    }

    fn repeated_entry(&self) -> Result<Value> {
        use windows_sys::Win32::System::Threading::{
            GR_GDIOBJECTS, GR_USEROBJECTS, GetCurrentProcess, GetGuiResources,
        };
        let counters = || unsafe {
            let me = GetCurrentProcess();
            (
                GetGuiResources(me, GR_GDIOBJECTS),
                GetGuiResources(me, GR_USEROBJECTS),
            )
        };
        const CYCLES: usize = 32;
        let mut samples = vec![];
        for cycle in 0..=CYCLES {
            let input = self.open()?;
            let row = self.cell(self.frame.selected, 3);
            let bar = Layer::Bar.wait()?;
            if cycle % 2 == 1 {
                Control::Minus.send()?;
                Control::Cancel.send()?;
            } else {
                Control::Done.send()?;
            }
            self.check_closed()?;
            wait_for("destroyed editor tools", || {
                (unsafe { IsWindow(input) == 0 && IsWindow(bar) == 0 }).then_some(())
            })?;
            ensure!(!hit(input, row));
            if cycle % 8 == 0 {
                sleep(80);
                samples.push(counters());
            }
        }
        let (gdi0, user0) = samples[0];
        let (gdi1, user1) = *samples.last().unwrap();
        ensure!(gdi0 > 0 && user0 > 0);
        // Startup caches can differ by a few handles. A leak on each
        // entry would grow this count by at least one handle per cycle.
        ensure!(
            gdi1.saturating_sub(gdi0) < CYCLES as u32
                && user1.saturating_sub(user0) < CYCLES as u32,
            "unexpected handle growth {samples:?}"
        );
        Ok(json!({"warmup":1,"open_close_cycles":CYCLES,
            "handle_sample_spacing":8,"samples_gdi_user":samples,
            "gdi_delta":i64::from(gdi1)-i64::from(gdi0),
            "user_delta":i64::from(user1)-i64::from(user0),
            "cancelled_uncommitted_counts":CYCLES/2}))
    }

    fn exercise(&self) -> Result<Value> {
        private_session()?;
        if self.case == Case::FromEditor {
            self.hotkey(Action::Direct)?
        }
        let overlay = Layer::Reader.wait()?;
        let visible_ms = self.started.elapsed().as_secs_f64() * 1000.;
        ensure!(
            rect(overlay)? == self.area,
            "reader did not materialize at the requested rectangle"
        );
        ensure!(desktop::minimized(self.main));
        ensure!(unsafe { GetWindowLongPtrW(overlay, GWL_EXSTYLE) as u32 } & WS_EX_TRANSPARENT != 0);
        self.expect(self.initial)?;
        let mut details = match self.case {
            Case::First => {
                (self.post_reader)(Action::Remember);
                wait_for("no-window scene save", || {
                    let cfg: serde_json::Value = serde_json::from_slice(
                        &fs::read(self.profile.join("Chameleon/profile.json")).ok()?,
                    )
                    .ok()?;
                    (cfg["scenes"].as_array()?.len() == 1).then_some(())
                })?;
                ensure!(desktop::minimized(self.main));
                (self.post_reader)(Action::Remember);
                self.hold(0, 90)?;
                // A deliberately blank/stale editor Page cannot advance. The
                // first live show must repaginate before any further command.
                self.hotkey(Action::Boss)?;
                Layer::Reader.gone()?;
                self.hotkey(Action::Next)?;
                self.hold(0, 150)?;
                self.hotkey(Action::Boss)?;
                Layer::Reader.wait()?;
                self.open()?;
                self.hotkey(Action::Boss)?;
                Layer::Reader.gone()?;
                Layer::Bar.gone()?;
                Layer::Input.gone()?;
                self.hotkey(Action::Boss)?;
                self.check_open()?;
                Control::Cancel.press()?;
                self.check_closed()?;
                self.hotkey(Action::Next)?;
                self.expect(self.next)?;
                self.hotkey(Action::Previous)?;
                self.expect(0)?;
                self.hotkey(Action::Toggle)?;
                Layer::Reader.gone()?;
                self.hotkey(Action::Toggle)?;
                Layer::Reader.wait()?;
                json!({"tray_scene_saved":true,"first_page_end":self.next,"next_then_previous":true,"hide_then_restore":true,"boss_hides_all_edit_layers":true,"boss_blocks_progress":true})
            }
            Case::Count => {
                let input = self.open()?;
                self.cell_click(input, 1)?;
                Control::Minus.press()?;
                let hint = Layer::Hint.wait()?;
                ensure!(owned(hint));
                Control::Plus.press()?;
                Control::Minus.press()?;
                Control::Done.press()?;
                self.check_closed()?;
                json!({"count_popup":true,"button_deltas":[-1,1,-1],"commit":"button"})
            }
            Case::Cancel => {
                let input = self.open()?;
                self.cell_click(input, 3)?;
                Control::Minus.press()?;
                Control::Visibility.press()?;
                Control::Cancel.press()?;
                self.check_closed()?;
                json!({"reverted_count_and_visibility":true})
            }
            Case::Span => {
                let input = self.open()?;
                self.cell_click(input, 2)?;
                drag(input, self.cell(2, 6), self.cell(2, 2), 12)?;
                post(
                    input,
                    WM_MOUSEWHEEL,
                    120usize << 16,
                    packed(self.cell(2, 3)),
                )?;
                sleep(175);
                Control::Visibility.press()?;
                self.hotkey(Action::Direct)?;
                self.check_closed()?;
                json!({"span_range":[2,7],"percent":105,"transparent":true,"commit":"shortcut"})
            }
            Case::AcrossScales => {
                let input = self.open()?;
                drag(input, self.cell(2, 1), self.cell(2, 9), 32)?;
                Control::Visibility.press()?;
                Control::Done.press()?;
                self.check_closed()?;
                json!({"span_range":[1,10],"affected_runs":3,"retained_percentages":[100,105,100]})
            }
            Case::Width => {
                let input = self.open()?;
                self.width(input, 14)?;
                post(input, WM_KEYDOWN, VK_RETURN as _, 0)?;
                self.check_closed()?;
                json!({"width_increase_px":14,"commit":"Enter"})
            }
            Case::Undo => {
                let input = self.open()?;
                self.width(input, 26)?;
                Control::Undo.press()?;
                Control::Done.press()?;
                self.check_closed()?;
                json!({"undo_complete_gesture":true})
            }
            Case::Move => {
                let input = self.open()?;
                self.move_row(input)?;
                Control::Done.press()?;
                self.check_closed()?;
                json!({"move_dx":9,"move_dy":2,"drag_steps":33})
            }
            Case::Escape => {
                let input = self.open()?;
                self.cell_click(input, 0)?;
                Control::Minus.press()?;
                post(input, WM_KEYDOWN, VK_ESCAPE as _, 0)?;
                self.check_closed()?;
                json!({"escape_rolls_back":true})
            }
            Case::KeepOne => {
                let input = self.open()?;
                let p = self.cell(4, 4);
                ensure!(hit(input, p));
                pointer(input, WM_RBUTTONDOWN, p)?;
                pointer(input, WM_RBUTTONUP, p)?;
                sleep(140);
                Control::Done.press()?;
                self.check_closed()?;
                json!({"row_5_kept":true,"gesture":"right click"})
            }
            Case::All => {
                self.open()?;
                Control::All.press()?;
                Control::All.press()?;
                Control::Undo.press()?;
                Control::Done.press()?;
                self.check_closed()?;
                json!({"all_on_then_all_off_then_undo":true})
            }
            Case::WheelPage | Case::WheelRow | Case::WheelSingle => self.wheel()?,
            Case::WheelEdit => self.wheel_edit()?,
            Case::Manual => self.manual()?,
            Case::EndOfBook => {
                self.hold(self.initial, 1150)?;
                self.hotkey(Action::Next)?;
                self.hold(self.initial, 180)?;
                json!({"end_offset_held":self.initial})
            }
            Case::Burst => {
                self.open()?;
                for _ in 0..10 {
                    Control::Minus.send()?;
                    Control::Plus.send()?;
                }
                Control::Minus.send()?;
                Control::Done.send()?;
                self.check_closed()?;
                json!({"count_clicks":21,"net_delta":-1,"inter_click_sleep_ms":0})
            }
            Case::UndoBudget => {
                self.open()?;
                for _ in 0..55 {
                    Control::Plus.send()?;
                }
                // Wait for the editor to receive its new history state.
                sleep(400);
                for _ in 0..55 {
                    Control::Undo.send()?;
                }
                Control::Done.send()?;
                self.check_closed()?;
                json!({"increments":55,"undo_clicks":55,"undo_steps":50,"retained_increment":5})
            }
            Case::RestoreAuto => {
                self.open()?;
                Control::Value.press()?;
                Control::Done.press()?;
                self.check_closed()?;
                json!({"restored_automatic_count":true})
            }
            Case::PauseInEdit => {
                let input = self.open()?;
                self.cell_click(input, 0)?;
                self.hotkey(Action::Toggle)?;
                Layer::Input.gone()?;
                Layer::Bar.gone()?;
                Layer::Reader.gone()?;
                Layer::ReadingInput.gone()?;
                // Both registered hide shortcuts resume the exact active mode.
                // Until Done, the edit layer alone must own the pointer.
                self.hotkey(Action::Toggle)?;
                self.check_open()?;
                Control::Done.press()?;
                self.check_closed()?;
                json!({"paused_from_active_editor":true,"resumed_editor":true,"resumed_reading_input":true})
            }
            Case::ReturnInEdit => {
                let input = self.open()?;
                self.cell_click(input, 0)?;
                ensure!(Layer::Bar.window().is_some());
                json!({"return_during_active_edit":true})
            }
            Case::Rapid => self.repeated_entry()?,
            Case::FromEditor => {
                let input = self.check_open()?;
                self.cell_click(input, 1)?;
                Control::Plus.press()?;
                Control::Cancel.press()?;
                self.check_closed()?;
                json!({"edit_from_editor":true,"cancelled":true})
            }
            Case::Reopen => {
                self.hotkey(Action::Next)?;
                self.expect(self.next)?;
                self.hotkey(Action::Previous)?;
                self.expect(self.initial)?;
                json!({"restored_without_seek":true,"progress":[self.initial,self.next,self.initial]})
            }
        };
        details["start_to_visible_hwnd_check_ms"] = json!((visible_ms * 100.).round() / 100.);
        details["case"] = json!(format!("{:?}", self.case));
        details["visible_on_requested_rect"] = json!(true);
        details["placement"] = json!(match self.case {
            Case::Count => "top-left",
            Case::Cancel => "bottom-right",
            Case::Undo => "bottom-left",
            Case::WheelSingle => "top-right",
            _ => "center",
        });
        let returned = match self.case {
            Case::Rapid => {
                // Alt+Tab may restore the top-level owner on Windows. It must
                // never replace the live session with a busy editor.
                for _ in 0..3 {
                    post(self.main as HWND, WM_SYSCOMMAND, SC_RESTORE as usize, 0)?;
                    sleep(140);
                    ensure!(
                        desktop::editor_open(self.main) && Layer::Reader.window() == Some(overlay),
                        "activation interrupted the reader"
                    );
                    post(self.main as HWND, WM_SYSCOMMAND, SC_MINIMIZE as usize, 0)?;
                    wait_for("home minimize", || {
                        desktop::minimized(self.main).then_some(())
                    })?;
                }
                details["incidental_activations_ignored"] = json!(3);
                self.hotkey(Action::Edit)?;
                "editor shortcut after activation"
            }
            Case::FromEditor => {
                post(self.keys as HWND, WM_APP + 301, 1, WM_LBUTTONUP as isize)?;
                wait_for("home from tray", || {
                    desktop::editor_open(self.main).then_some(())
                })?;
                sleep(160);
                ensure!(
                    Layer::Reader.window() == Some(overlay),
                    "tray activation destroyed the session"
                );
                self.hotkey(Action::Edit)?;
                "tray home then explicit editor"
            }
            _ => {
                self.hotkey(Action::Edit)?;
                "editor shortcut"
            }
        };
        details["return_via"] = json!(returned);
        Ok(details)
    }
}

struct InFlight {
    driver: thread::JoinHandle<Result<Value>>,
    tuning: Vec<Tuning>,
    offset: usize,
    index: usize,
    elapsed: Instant,
    kept_pens: Option<Vec<Vec<f64>>>,
}

struct Fixture {
    profile: PathBuf,
    hwnd: isize,
    editor: app::Editor,
    active: Option<InFlight>,
    records: Vec<Value>,
    start_after: Instant,
    startup: Instant,
    startup_ms: u128,
    changed: usize,
    finished: bool,
    reopen: bool,
}

impl Fixture {
    fn begin(&mut self, case: Case, ctx: &egui::Context) -> Result<()> {
        let e = &mut self.editor;
        ensure!(!e.hidden() && !e.busy && desktop::editor_open(self.hwnd));
        ensure!(
            e.keys.failed().is_empty(),
            "private test chords were not registered"
        );
        ensure!(
            e.doc.lines.len() == 5
                && e.doc
                    .lines
                    .iter()
                    .enumerate()
                    .all(|(i, l)| l.tune.enabled != (case == Case::All && i == 4)),
            "unexpected actionable demo lines, got {} / {}",
            e.doc.lines.iter().filter(|l| l.tune.enabled).count(),
            e.doc.lines.len()
        );
        ensure!(e.book_key.as_deref() == Some(app::workspace::SAMPLE));
        let screen = Rect::image(&e.doc.source);
        let area = synthetic_target(case, screen.w, screen.h)?;
        e.target = Some(app::Target {
            rect: area,
            owner: None,
        });
        e.kind = "屏幕".into();
        e.dialog = app::Dialog::None;
        e.config.toolbar = !matches!(
            case,
            Case::Manual
                | Case::WheelPage
                | Case::WheelRow
                | Case::WheelSingle
                | Case::WheelEdit
                | Case::EndOfBook
        );
        e.config.hover_only = false;
        e.config.reading = Reading {
            wheel: false,
            step: case.step(),
            ..e.config.reading
        };
        e.select_line(case.initial_line());
        let initial = match case {
            Case::EndOfBook => e.reader.text.len().saturating_sub(12),
            Case::FromEditor | Case::Reopen => REOPEN_OFFSET,
            _ => 0,
        };
        if self.reopen {
            ensure!(
                e.reader.offset == REOPEN_OFFSET && e.page.start == REOPEN_OFFSET,
                "initial bookmark not restored on startup"
            );
            self.startup_ms = self.startup.elapsed().as_millis();
            e.refresh();
        } else {
            e.seek(initial);
        }
        let frame = DirectFrame::build(&e.doc, &e.page, e.index, false);
        let next = if case.step() == Step::Row {
            let first = e
                .page
                .rows
                .iter()
                .find(|r| !r.keep)
                .context("no active row")?;
            let n = first
                .flow
                .context("row scroll is missing its source bounds")?
                .end;
            let visible = |ch: &char| !ch.is_whitespace();
            ensure!(
                e.reader.text[initial..n]
                    .iter()
                    .copied()
                    .filter(visible)
                    .eq(first.text.chars().filter(visible)),
                "row text has changed"
            );
            n
        } else {
            e.page.end
        };
        if case.step() == Step::Single {
            ensure!(e.page.rows.iter().filter(|r| !r.keep).count() == 1 && !e.page.rows[0].keep);
        }
        ensure!(next > initial && (next == e.reader.text.len()) == (case == Case::EndOfBook));
        let mut tuning: Vec<_> = e.doc.lines.iter().map(|l| l.tune.clone()).collect();
        let mut index = e.index;
        let mut offset = initial;
        let mut kept_pens = None;
        match case {
            Case::First => {
                self.startup_ms = self.startup.elapsed().as_millis();
                let reference = reader::render_with_quality(
                    &e.doc,
                    &e.page,
                    Mode::Replace,
                    e.config.reading.quality,
                );
                self.changed = reference
                    .pixels()
                    .zip(e.doc.source.pixels())
                    .filter(|(a, b)| a != b)
                    .count();
                ensure!(self.changed > 500, "expected nonempty replacement fixture");
                e.mode = Mode::Source;
                e.page = Page::default();
            }
            Case::Count => {
                index = 1;
                tuning[1].limit = frame.lines[1].count - 1;
            }
            Case::Span => {
                index = 2;
                tuning[2].cuts = vec![2, 7];
                tuning[2].segments = vec![Segment {
                    start: 2,
                    end: 7,
                    percent: 105,
                    transparent: true,
                }];
            }
            Case::AcrossScales => {
                ensure!(tuning[2].segments.len() == 1);
                let seg = |start, end, percent| Segment {
                    start,
                    end,
                    percent,
                    transparent: true,
                };
                tuning[2].cuts = vec![1, 2, 7, 10];
                tuning[2].segments = vec![seg(1, 2, 100), seg(2, 7, 105), seg(7, 10, 100)];
                kept_pens = Some(
                    e.page
                        .rows
                        .iter()
                        .map(|r| r.positions.clone())
                        .collect::<Vec<_>>(),
                );
            }
            Case::Width => {
                let row = &frame.lines[3];
                ensure!(
                    row.zone.right() - row.area.right() >= 14,
                    "not enough space to test drag"
                );
                tuning[3].dx = row.area.x - e.doc.lines[3].fit.x.round() as i32;
                tuning[3].width = row.area.w + 14;
            }
            Case::Move => {
                tuning[3].dx += 9;
                tuning[3].dy += 2;
            }
            Case::KeepOne => {
                index = 4;
                tuning[4].enabled = false;
            }
            Case::All => {
                tuning[4].enabled = true;
            }
            Case::Burst => {
                ensure!(tuning[1].limit >= 2);
                tuning[1].limit -= 1;
            }
            Case::UndoBudget => tuning[1].limit += 5,
            Case::RestoreAuto => tuning[1].limit = 0,
            Case::Manual => {
                let second =
                    reader::paginate_adaptive(&e.doc, &e.reader.text, next, e.reader.paragraphs);
                offset = second.end;
                ensure!(
                    next == e.page.end && e.page.rows.iter().filter(|r| !r.keep).count() > 1,
                    "manual turn must advance the entire page"
                );
                ensure!(offset > next && offset < e.reader.text.len());
            }
            Case::WheelPage | Case::WheelRow | Case::WheelSingle | Case::WheelEdit => offset = next,
            _ => {}
        }
        let main = self.hwnd;
        log(&self.profile, &format!("begin {case:?}"));
        let elapsed = Instant::now();
        let worker = Driver {
            post_reader: Box::new(e.keys.poster()),
            profile: self.profile.clone(),
            main,
            keys: e.keys.native_handle(),
            area,
            frame,
            case,
            next,
            second_page: offset,
            initial,
            started: elapsed,
        };
        if case != Case::FromEditor {
            e.start();
            ensure!(
                e.hidden() && desktop::minimized(main),
                "could not start demo reading: {}",
                e.message
            );
        }
        let refresh = ctx.clone();
        let driver = thread::spawn(move || {
            let result = worker.exercise();
            if let Err(e) = &result {
                log(&worker.profile, &format!("{case:?} failed: {e:#}"));
                if desktop::minimized(main) {
                    let _ = post(main as HWND, WM_SYSCOMMAND, SC_RESTORE as usize, 0);
                }
            }
            refresh.request_repaint();
            result
        });
        self.active = Some(InFlight {
            driver,
            tuning,
            index,
            offset,
            elapsed,
            kept_pens,
        });
        Ok(())
    }
    fn verify(&mut self, case: Case, active: InFlight) -> Result<()> {
        let mut observed = active
            .driver
            .join()
            .map_err(|_| anyhow::anyhow!("driver panicked"))??;
        let editor = &self.editor;
        ensure!(
            !editor.hidden() && desktop::editor_open(self.hwnd),
            "editor did not reopen"
        );
        ensure!(
            editor.mode == Mode::Replace,
            "editor returned outside replacement view"
        );
        ensure!(
            editor.index == active.index,
            "wrong selected row {} / expected {}",
            editor.index,
            active.index
        );
        ensure!(editor.doc.lines.len() == active.tuning.len());
        for (i, (line, wanted)) in editor.doc.lines.iter().zip(&active.tuning).enumerate() {
            ensure!(
                line.tune == *wanted,
                "row {i} mismatch. Observed {:?}, expected {wanted:?}",
                line.tune
            );
        }
        ensure!(
            editor.reader.offset == active.offset && editor.page.start == active.offset,
            "returned offset {} / {} expected {}",
            editor.reader.offset,
            editor.page.start,
            active.offset
        );
        ensure!(editor.page.end > editor.page.start);
        ensure!(
            editor.config.bookmarks.get(app::workspace::SAMPLE) == Some(&active.offset),
            "bookmark not preserved"
        );
        for layer in [Layer::Input, Layer::Bar, Layer::ReadingInput, Layer::Reader] {
            ensure!(layer.window().is_none(), "leaked popup {layer:?}");
        }
        if case == Case::Count {
            ensure!(editor.page.rows[1].positions.len() == editor.doc.lines[1].tune.limit);
        }
        if case == Case::KeepOne {
            ensure!(editor.page.rows[4].keep);
        }
        if let Some(pens) = active.kept_pens {
            ensure!(
                editor
                    .page
                    .rows
                    .iter()
                    .map(|r| &r.positions)
                    .eq(pens.iter()),
                "transparent edit moved later slots"
            );
            observed["page_positions_unchanged"] = json!(true);
        }
        observed["ok"] = json!(true);
        observed["duration_ms"] = json!(active.elapsed.elapsed().as_millis());
        observed["returned_offset"] = json!(editor.reader.offset);
        observed["selected_row"] = json!(editor.index + 1);
        observed["row_2_limit"] = json!(editor.doc.lines[1].tune.limit);
        observed["row_3_segment_count"] = json!(editor.doc.lines[2].tune.segments.len());
        observed["row_4_width"] = json!(editor.doc.lines[3].tune.width);
        self.records.push(observed);
        log(&self.profile, &format!("pass {case:?}"));
        self.start_after = Instant::now() + Duration::from_millis(125);
        Ok(())
    }
    fn step(&mut self, ctx: &egui::Context) -> Result<()> {
        if self.editor.live_home.is_some() && desktop::editor_open(self.hwnd) {
            ensure!(
                !self.editor.home
                    && self.editor.dialog == app::Dialog::None
                    && self.editor.doc.lines.len() == 5
                    && self.editor.view.rail_rect.is_some(),
                "The running reader did not open its original workspace"
            );
        }
        if self.editor.busy || self.editor.hidden() {
            return Ok(());
        }
        let rounds = if self.reopen {
            &[Case::Reopen][..]
        } else {
            &CASES[..]
        };
        if self.records.len() == rounds.len() {
            let output = json!({
                "version":env!("CARGO_PKG_VERSION"),
                "ok":true,"source":"built-in synthetic five-line demo",
                "application":"Editor::new + demo + Editor::start + ReaderWindow",
                "owner":"none","synthetic_target":true,"real_desktop_capture":false,
                "desktop_switch":false,"global_input":false,"messages_own_process_only":true,
                "clean_editor_ready_ms":self.startup_ms,
                "preflight_replacement_different_pixels":(!self.reopen).then_some(self.changed),
                "first_frame_observation":"native visible state, bounds and pagination only",
                "hotkey_slots":{"edit":7,"start":8,"wheel":9},
                "cases":self.records
            });
            fs::write(
                self.profile.join(if self.reopen {
                    "reopen.json"
                } else {
                    "live.json"
                }),
                serde_json::to_vec_pretty(&output)?,
            )?;
            self.finished = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return Ok(());
        }
        let case = rounds[self.records.len()];
        if let Some(pending) = self.active.as_ref() {
            if pending.driver.is_finished() {
                let active = self.active.take().unwrap();
                self.verify(case, active)
                    .with_context(|| format!("return check {case:?}"))?;
            }
        } else if Instant::now() >= self.start_after {
            self.begin(case, ctx)?;
        }
        Ok(())
    }
}

impl eframe::App for Fixture {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.editor.update(ctx, frame);
        if self.finished {
            return;
        }
        if let Err(e) = self.step(ctx) {
            log(&self.profile, &format!("editor check failed: {e:#}"));
            self.finished = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if !self.editor.hidden() {
            ctx.request_repaint_after(Duration::from_millis(25));
        }
    }
    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        self.editor.on_exit(gl)
    }
}

fn main() -> Result<()> {
    let dir = private_session()?;
    let reopen = std::env::args().any(|s| s == "--reopen");
    let failure = dir.clone();
    std::panic::set_hook(Box::new(move |info| log(&failure, &info.to_string())));
    desktop::dpi_aware();
    for (i, expected, key) in [
        (7, Action::Direct, "Ctrl+Alt+D"),
        (8, Action::Start, ""),
        (9, Action::Wheel, ""),
    ] {
        ensure!(Action::KEYS[i] == expected && expected.default_key().eq_ignore_ascii_case(key));
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1130., 770.]),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    let profile = dir.clone();
    let startup = Instant::now();
    eframe::run_native(
        "变色龙 · 私有桌面验证",
        options,
        Box::new(move |cc| {
            let RawWindowHandle::Win32(w) = cc.window_handle()?.as_raw() else {
                unreachable!()
            };
            let mut editor = app::Editor::new(cc, None)?;
            assert!(
                editor.config.shortcuts[8].is_empty(),
                "legacy turn key was reassigned"
            );
            editor.demo();
            Ok(Box::new(Fixture {
                profile,
                hwnd: w.hwnd.get(),
                editor,
                active: None,
                records: vec![],
                start_after: Instant::now() + Duration::from_millis(350),
                startup,
                startup_ms: 0,
                changed: 0,
                finished: false,
                reopen,
            }))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))?;
    if !dir
        .join(if reopen { "reopen.json" } else { "live.json" })
        .is_file()
    {
        bail!("integration checks did not complete")
    }
    Ok(())
}
