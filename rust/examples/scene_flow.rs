//! Exercise production scene restore on an inactive, named desktop.
//! The real controller, worker, layout matcher and persistence run unchanged.
//! The test substitutes a bounded pixel source when Win32 refuses capture
//! and a scripted response instead of a selector. The worker batch also
//! treats the controlled host as foreground without changing OS focus.
#![cfg(not(test))]

extern crate chameleon as product;
extern crate self as chameleon;
pub use product::*;

#[path = "../src/app.rs"]
mod app;
#[path = "../src/cpu_painter.rs"]
mod cpu_painter;
#[path = "../src/ui.rs"]
mod ui;

use anyhow::{Context, Result, ensure};
use eframe::egui;
use image::RgbImage;
use model::{Rect, Segment};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    ffi::c_void,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    System::Threading::GetCurrentThreadId,
    UI::WindowsAndMessaging::*,
};

fn validate() -> Result<PathBuf> {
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
    let expected =
        std::env::var("CHAMELEON_FLOW_DESKTOP").context("Run tools/scene_flow.py first")?;
    ensure!(expected.starts_with("ChameleonSceneFlowTest") && expected.len() > 35);
    let mut name = [0u16; 256];
    let mut written = 0;
    unsafe {
        let h = GetThreadDesktop(GetCurrentThreadId());
        ensure!(
            !h.is_null()
                && GetUserObjectInformationW(
                    h,
                    2,
                    name.as_mut_ptr().cast(),
                    size_of_val(&name) as u32,
                    &mut written
                ) != 0
        )
    }
    let len = name.iter().position(|&v| v == 0).unwrap_or(name.len());
    ensure!(
        String::from_utf16(&name[..len])? == expected,
        "unexpected desktop"
    );
    let root = std::env::current_dir()?;
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").context("missing local profile")?);
    ensure!(
        root.canonicalize()? == local.canonicalize()?
            && fs::read_to_string(root.join("session.txt"))? == expected,
        "not in test sandbox"
    );
    Ok(root)
}

fn log(root: &Path, text: &str) {
    if let Ok(mut out) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(root.join("trace.txt"))
    {
        let _ = writeln!(out, "{text}");
    }
}
fn pid(hwnd: isize) -> u32 {
    let mut p = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd as HWND, &mut p);
    }
    p
}

#[derive(Clone, Debug, Deserialize)]
struct Step {
    id: String,
    mode: String,
    worker: bool,
    probe_error: i32,
    window: Rect,
    target: Rect,
    hwnd: isize,
    primary_hwnd: isize,
    other_hwnd: Option<isize>,
    other_area: Option<Rect>,
    host_pid: u32,
}
impl Step {
    fn visible(&self) -> Result<()> {
        ensure!(
            self.host_pid != std::process::id() && self.host_pid == pid(self.hwnd),
            "sample host ownership changed"
        );
        if self.mode != "reject" {
            let mut rect = RECT::default();
            unsafe {
                ensure!(
                    IsWindowVisible(self.hwnd as HWND) != 0 && IsIconic(self.hwnd as HWND) == 0
                );
                ensure!(GetWindowRect(self.hwnd as HWND, &mut rect) != 0);
            }
            ensure!(
                (rect.left, rect.top, rect.right, rect.bottom)
                    == (
                        self.window.x,
                        self.window.y,
                        self.window.right(),
                        self.window.bottom()
                    ),
                "sample window moved unexpectedly"
            );
        }
        Ok(())
    }
    fn absolute(&self, r: Rect) -> Rect {
        r.shifted(self.window.x, self.window.y)
    }
    fn relative(&self, r: Rect) -> Rect {
        r.shifted(-self.window.x, -self.window.y)
    }
}

#[derive(Default, Clone)]
struct Trace {
    picker: bool,
    suggested: Option<Rect>,
    chosen: Option<Rect>,
    used_real_capture: bool,
    used_image: bool,
    captures: Vec<Rect>,
    foreground_grants: usize,
    moved_after_read: bool,
}
struct Surface {
    step: Step,
    image: RgbImage,
    located: Option<Rect>,
    trace: Trace,
}
impl Surface {
    fn read(&mut self, area: Rect) -> Result<RgbImage> {
        self.step.visible()?;
        ensure!(
            area.intersect(self.step.window) == area,
            "pixel request outside synthetic host"
        );
        let mut source = product::pixels::crop(&self.image, self.step.relative(area));
        // Never fall back to another monitor or desktop. If this machine
        // permits inactive capture, keep even that read inside our host.
        if self.step.probe_error == 0 {
            source = product::desktop::capture(area)?;
            self.trace.used_real_capture = true;
        } else {
            ensure!(self.step.probe_error == 5);
            self.trace.used_image = true;
        }
        Ok(source)
    }
}

static SURFACE: Mutex<Option<Surface>> = Mutex::new(None);

/// Delegate to production Win32 code. The wrapper only allows the worker
/// test batch to grant its private borderless host foreground status. No
/// unrelated window or pixels outside its actual client are accessible.
pub mod desktop {
    use super::{Rect, RgbImage, SURFACE, pid, validate};
    use anyhow::{Context, Result, ensure};
    use product::desktop as win;
    pub use product::desktop::*;
    use std::{
        fs,
        ops::Deref,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::{Duration, Instant},
    };
    use windows_sys::Win32::{
        Foundation::{HWND, POINT, RECT},
        Graphics::Gdi::ClientToScreen,
        UI::WindowsAndMessaging::{GetClientRect, GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN},
    };

    #[derive(Clone, Copy, Debug)]
    pub struct Anchor(win::Anchor);
    impl From<Anchor> for win::Anchor {
        fn from(a: Anchor) -> Self {
            a.0
        }
    }
    impl Deref for Anchor {
        type Target = win::Anchor;
        fn deref(&self) -> &Self::Target {
            &self.0
        }
    }
    impl Anchor {
        pub fn at(r: Rect) -> Option<Self> {
            win::Anchor::at(r).map(Self)
        }
        pub fn point(&self, r: Rect, foreground: bool) -> Option<(i32, i32)> {
            let allowed = foreground && synthetic_active() && self.search_bounds().is_some();
            self.0.point(r, foreground && !allowed)
        }
        pub fn search_bounds(&self) -> Option<Rect> {
            if let Some(r) = self.0.search_bounds() {
                return Some(r);
            }
            let mut guard = SURFACE.lock().ok()?;
            let s = guard.as_mut()?;
            if !s.step.worker {
                return None;
            }
            validate().ok()?;
            s.step.visible().ok()?;
            let h = s.step.hwnd as HWND;
            let mut client = RECT::default();
            let mut origin = POINT::default();
            if unsafe { GetClientRect(h, &mut client) } == 0
                || unsafe { ClientToScreen(h, &mut origin) } == 0
            {
                return None;
            }
            let frame = Rect::new(
                origin.x,
                origin.y,
                client.right - client.left,
                client.bottom - client.top,
            );
            let native = win::Anchor::at(Rect::new(origin.x + 4, origin.y + 4, 6, 6))?;
            let display = unsafe {
                Rect::new(
                    0,
                    0,
                    GetSystemMetrics(SM_CXSCREEN),
                    GetSystemMetrics(SM_CYSCREEN),
                )
            };
            if frame != s.step.window
                || !native.same_owner(&self.0)
                || frame.intersect(display) != frame
            {
                return None;
            }
            s.trace.foreground_grants += 1;
            Some(frame)
        }
    }

    #[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
    #[serde(transparent)]
    pub struct Placement(win::Placement);
    impl Deref for Placement {
        type Target = win::Placement;
        fn deref(&self) -> &Self::Target {
            &self.0
        }
    }
    fn synthetic_active() -> bool {
        SURFACE
            .lock()
            .ok()
            .and_then(|s| {
                s.as_ref().map(|s| {
                    s.step.worker
                        && matches!(s.step.mode.as_str(), "instant" | "mount" | "skip")
                        && s.step.visible().is_ok()
                })
            })
            .unwrap_or(false)
    }
    impl Placement {
        pub fn in_foreground(&self) -> bool {
            self.0.in_foreground() || (self.0.window_bound() && synthetic_active())
        }
        pub fn from_capture(owner: Option<Anchor>, r: Rect) -> Result<Self> {
            win::Placement::from_capture(owner.map(|a| a.0), r).map(Self)
        }
        pub fn resolve_smart(&self, smart: bool) -> Result<(Rect, Option<Anchor>)> {
            let (r, a) = self.0.resolve_smart(smart)?;
            Ok((r, a.map(Anchor)))
        }
    }

    pub fn confirm_reattach(region: Rect, owner: Anchor, img: &RgbImage) -> bool {
        win::confirm_reattach(region, owner.0, img)
    }
    pub struct ReaderWindow(win::ReaderWindow);
    impl Deref for ReaderWindow {
        type Target = win::ReaderWindow;
        fn deref(&self) -> &Self::Target {
            &self.0
        }
    }
    impl ReaderWindow {
        pub fn take_reattach(&self) -> Option<Result<(Rect, Anchor), String>> {
            self.0
                .take_reattach()
                .map(|r| r.map(|(rect, a)| (rect, Anchor(a))))
        }
        pub fn attachment(&self) -> Option<(Rect, Anchor)> {
            self.0.attachment().map(|(r, a)| (r, Anchor(a)))
        }
        pub fn with_tools(
            excluded: Vec<Rect>,
            hover: bool,
            toolbar: bool,
            wake: impl Fn() + Send + 'static,
            command: impl Fn(Action) + Send + 'static,
            direct: impl Fn(DirectAction) + Send + 'static,
        ) -> Result<Self> {
            win::ReaderWindow::with_tools(excluded, hover, toolbar, wake, command, direct).map(Self)
        }
        pub fn present(
            &self,
            rgb: RgbImage,
            r: Rect,
            owner: Option<Anchor>,
            mask: Option<Arc<RgbImage>>,
            options: Option<Presentation>,
        ) -> Result<()> {
            // Inactive desktops do not have a foreground queue. The app
            // has checked the synthetic host's PID/region separately.
            self.0.present(
                rgb,
                r,
                owner.filter(|_| !synthetic_active()).map(|a| a.0),
                mask,
                options,
            )
        }
    }

    pub fn capture(r: Rect) -> Result<RgbImage> {
        let root = validate()?;
        let mut guard = SURFACE.lock().unwrap();
        let s = guard.as_mut().context("external read refused")?;
        let img = s.read(r)?;
        s.trace.captures.push(s.step.relative(r));
        if s.step.worker
            && ((s.step.id == "moved_after_read" && r == s.step.window)
                || (s.step.id == "moved_after_crop" && r != s.step.window))
        {
            let start = Instant::now();
            fs::write(root.join(format!("{}.pending", s.step.id)), b"")?;
            while !root.join(format!("{}.done", s.step.id)).is_file() {
                ensure!(
                    start.elapsed() < Duration::from_secs(4),
                    "test host did not move"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
            s.trace.moved_after_read = s.step.visible().is_err();
            ensure!(s.trace.moved_after_read);
        }
        Ok(img)
    }
    pub fn select_at(
        cancelled: &AtomicBool,
        _snap: bool,
        suggested: Option<Rect>,
    ) -> Result<Option<(Rect, RgbImage)>> {
        validate()?;
        if cancelled.load(Ordering::Acquire) {
            return Ok(None);
        }
        let mut guard = SURFACE.lock().unwrap();
        let s = guard.as_mut().context("external selection refused")?;
        s.trace.picker = true;
        s.trace.suggested = suggested;
        let chosen = match s.step.mode.as_str() {
            "locate" => s.located,
            "rebind" | "manual" => Some(s.step.absolute(s.step.target)),
            "other" => s.step.other_area,
            _ => None,
        };
        let Some(area) = chosen else { return Ok(None) };
        let pixels = if s.step.mode == "other" {
            ensure!(
                pid(s
                    .step
                    .other_hwnd
                    .context("missing alternative synthetic host")?)
                    == s.step.host_pid
            );
            // The deliberately wrong host displays the same unscaled fixture.
            let img = image::load_from_memory(include_bytes!("../assets/example.png"))?.into_rgb8();
            ensure!(img.dimensions() == (area.w as u32, area.h as u32));
            s.trace.used_image = true;
            img
        } else {
            s.read(area)?
        };
        s.trace.chosen = Some(area);
        Ok(Some((area, pixels)))
    }
    pub fn select_for_reader(
        cancel: &AtomicBool,
        snap: bool,
        owner: &mut Option<Anchor>,
    ) -> Result<Option<(Rect, RgbImage)>> {
        let selection = select_quick(cancel, snap)?;
        *owner = selection.as_ref().and_then(|(rect, _)| Anchor::at(*rect));
        Ok(selection)
    }
    pub fn select_quick(cancel: &AtomicBool, snap: bool) -> Result<Option<(Rect, RgbImage)>> {
        ensure!(
            SURFACE
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|s| s.step.mode.starts_with("rebind")),
            "unexpected quick selection"
        );
        select_at(cancel, snap, None)
    }
}

fn row_policy(doc: &model::Document) -> Vec<Value> {
    doc.lines.iter().map(|l|json!({
        "enabled":l.tune.enabled,"limit":l.tune.limit,"dx":l.tune.dx,"dy":l.tune.dy,
        "width":l.tune.width,"segments":l.tune.segments.len(),"protected":l.review.reason.is_some(),
        "has_literal":l.tune.literal.is_some()
    })).collect()
}

struct Active {
    step: Step,
    started: Instant,
    previous_uses: u32,
    prior_scan: Option<String>,
    previous_rows: Vec<Value>,
    before: Option<Rect>,
    observed: Value,
    native_busy: bool,
}

struct Flow {
    editor: app::Editor,
    ocr: Option<ocr::Ocr>,
    folder: PathBuf,
    index: usize,
    total: usize,
    active: Option<Active>,
    finished: bool,
}
impl Flow {
    fn write(&mut self, data: &Value) -> Result<()> {
        let staging = self.folder.join(format!("{}.tmp", self.index));
        fs::write(&staging, serde_json::to_vec_pretty(data)?)?;
        fs::rename(staging, self.folder.join(format!("{}.done", self.index)))?;
        self.index += 1;
        Ok(())
    }

    fn setup(&mut self, step: &Step, image: &RgbImage) -> Result<()> {
        let e = &mut self.editor;
        ensure!(e.doc.lines.len() == 5 && e.config.scenes.is_empty());
        let r = step.absolute(step.target);
        let owner = desktop::Anchor::at(r).context("test host not found")?;
        ensure!(owner.relative(r) == Some(step.target));
        ensure!(product::pixels::crop(image, step.target) == e.doc.source);
        e.target = Some(app::Target {
            rect: r,
            owner: Some(owner),
        });
        e.kind = "屏幕".to_owned();
        e.doc.lines[0].tune.enabled = false;
        e.doc.lines[1].tune.limit = 9;
        e.doc.lines[1].tune.dx = 4;
        e.doc.lines[1].tune.dy = 2;
        e.doc.lines[1].tune.width = 288;
        e.doc.lines[2].tune.segments = vec![Segment {
            start: 1,
            end: 4,
            percent: 95,
            transparent: true,
        }];
        e.doc.lines[3].tune.literal = Some("SYNTHETIC-FIXED-DO-NOT-STORE".into());
        e.doc.holes = vec![Rect::new(427, 41, 36, 9)];
        e.scene_name = "Controlled layout".into();
        e.save_scene();
        ensure!(e.config.scenes.len() == 1, "scene save failed");
        let initial = e.config.scenes[0].name.clone();
        for bad in [" ", "two\nlines", &"字".repeat(33)] {
            e.scene_rename = Some((initial.clone(), bad.into(), false));
            e.rename_scene();
            ensure!(e.scene_rename.is_some() && e.config.scenes[0].name == initial);
        }
        e.scene_rename = Some((initial.clone(), "  我的窗口  ".into(), false));
        e.rename_scene();
        ensure!(e.scene_rename.is_none() && e.active_scene.as_deref() == Some("我的窗口"));
        e.scene_rename = Some(("我的窗口".into(), initial.clone(), false));
        e.rename_scene();
        ensure!(e.active_scene.as_ref() == Some(&initial));
        let scene = &e.config.scenes[0];
        let serialized = serde_json::to_string(scene)?;
        ensure!(
            !serialized.contains("DO-NOT-STORE") && !serialized.contains(e.doc.lines[0].text())
        );
        ensure!(!scene.rows[3].1.enabled && scene.rows[3].1.literal.is_none());
        ensure!(scene.place.area == step.target && scene.place.window_bound());
        let count = scene
            .structure
            .as_ref()
            .context("missing layout memory")?
            .count();
        ensure!(count == 5);
        let result = json!({"id":step.id,"decision":"saved","uses":scene.uses,"rows":scene.rows.len(),
            "saved_relative_rect":scene.place.area,"template_marks":count,"target_dpi":owner.dpi(),
            "rename_verified":true,"literal_dropped":true,"title_and_ocr_absent":true,"scene_file_checked":true});
        let disk: Value = serde_json::from_slice(&fs::read(
            self.folder.parent().unwrap().join("Chameleon/profile.json"),
        )?)?;
        ensure!(disk["scenes"][0] == serde_json::to_value(scene)?);
        self.write(&result)
    }

    fn begin(&mut self, step: Step, image: RgbImage) -> Result<()> {
        if matches!(step.mode.as_str(), "instant" | "mount" | "skip") {
            self.editor.config.restore_direct = true;
            self.editor.config.scenes[0].auto_mount = step.mode != "instant";
        }
        let e = &mut self.editor;
        ensure!(!e.keys.failed().contains(&desktop::Action::Scene));
        ensure!(e.config.scenes.len() == 1);
        e.scene_notice.clear();
        e.dialog = app::Dialog::None;
        e.warning = false;
        e.message.clear();
        let scene = &e.config.scenes[0];
        let before = e.target.map(|t| t.rect);
        let previous_rows = row_policy(&e.doc);
        let previous_uses = scene.uses;
        let mut observed = json!({"id":step.id,"window":step.window,"expected_local":step.target,"mode":step.mode,
            "prior_row_count":scene.rows.len(),"saved_relative_rect":scene.place.area});
        let mut located = None;
        let signature = scene.structure.as_ref();
        ensure!(
            signature.is_none() == step.id.starts_with("legacy_"),
            "unexpected scene memory state"
        );
        let binding = scene.place.resolve_smart(signature.is_some());
        match binding {
            Ok((r, Some(owner))) => {
                let projected = owner.relative(r).context("missing projection")?;
                observed["projected_local"] = json!(projected);
                observed["target_dpi"] = json!(owner.dpi());
                observed["foreground_client_available"] = json!(owner.search_bounds().is_some());
                observed["window_match"] = json!(projected == step.relative(r));
                observed["projection_clear"] = json!(owner.unobscured(r));
                if let Some(signature) = signature
                    && step.mode != "reject"
                    && !step.mode.starts_with("rebind")
                {
                    let known = desktop::Anchor::at(step.absolute(step.target))
                        .context("known target unavailable")?;
                    observed["matching_owner"] = json!(known.same_owner(&owner));
                    if self.ocr.is_none() {
                        self.ocr = Some(analysis::open_ocr()?);
                    }
                    // This is the same detector and geometric matcher as the
                    // production worker. Only the full synthetic client frame
                    // and the real proportional window projection are passed.
                    let (lines, _, _) = vision::locate(&image, self.ocr.as_mut().unwrap())?;
                    let decision =
                        signature.locate(Rect::image(&image), &lines, projected, owner.dpi());
                    let clear = owner.unobscured(step.absolute(decision.area));
                    observed["five_point_clear"] =
                        json!(owner.unobstructed(step.absolute(decision.area)));
                    observed["locator"] = json!(decision);
                    observed["candidate_clear"] = json!(clear);
                    observed["eligible_with_foreground"] = json!(decision.confident && clear);
                    observed["exact_slot"] = json!(decision.area == step.target);
                    if decision.confident && clear {
                        located = Some(step.absolute(decision.area));
                    }
                }
            }
            Err(error) => observed["binding_error"] = json!(error.to_string()),
            _ => anyhow::bail!("unexpected fixed-position result"),
        }
        let mut surface = SURFACE.lock().unwrap();
        *surface = Some(Surface {
            step: step.clone(),
            image,
            located,
            trace: Trace::default(),
        });
        drop(surface);
        self.active = Some(Active {
            step: step.clone(),
            started: Instant::now(),
            previous_uses,
            prior_scan: e.scan.as_ref().map(|scan| scan.id.clone()),
            previous_rows,
            before,
            observed,
            native_busy: false,
        });
        if matches!(step.mode.as_str(), "mount" | "skip") {
            let hwnd = unsafe {
                FindWindowW(
                    std::ptr::null(),
                    windows_sys::core::w!("变色龙 · 场景隔离验证"),
                )
            } as isize;
            ensure!(pid(hwnd) == std::process::id());
            desktop::park_editor(hwnd);
            ensure!(desktop::minimized(hwnd));
            if step.id == "multi_restore" {
                let mut other = e.config.scenes[0].clone();
                other.name = "Shorter panel".into();
                let mut wrong = step.absolute(step.target);
                wrong.h = 42;
                let a = desktop::Anchor::at(wrong).context("missing host")?;
                other.place = desktop::Placement::from_capture(Some(a), wrong)?;
                other.rows[1].1.limit = 40;
                e.config.scenes.insert(0, other);
                e.scene_rename = Some((
                    "Shorter panel".into(),
                    e.config.scenes[1].name.clone(),
                    false,
                ));
                e.rename_scene();
                ensure!(e.scene_rename.is_some() && e.config.scenes[0].name == "Shorter panel");
                e.scene_rename = None;
                e.scene_notice.clear();
            }
            // Passive activation never enters selection or OCR. Check this
            // before the editor can process even one worker callback.
            e.action(desktop::Action::AutoScene);
            ensure!(!e.busy && !e.capturing, "passive focus started OCR");
            let ticket = e.scene_probe.clone();
            e.action(desktop::Action::AutoScene);
            ensure!(
                match (ticket, e.scene_probe.as_ref()) {
                    (Some(a), Some(b)) => std::sync::Arc::ptr_eq(&a, b),
                    (None, None) => true,
                    _ => false,
                },
                "duplicate passive focus queued work"
            );
        } else if step.mode.starts_with("rebind") {
            e.rebind_scene(0);
        } else {
            let listener = e.keys.native_handle();
            ensure!(
                pid(listener) == std::process::id(),
                "not our shortcut controller"
            );
            ensure!(desktop::Action::KEYS[6] == desktop::Action::Scene);
            ensure!(unsafe { PostMessageW(listener as _, WM_HOTKEY, 0x4a70 + 6, 0) } != 0);
        }
        Ok(())
    }

    fn finish_silent(&mut self, active: Active) -> Result<()> {
        let e = &mut self.editor;
        let main = unsafe {
            FindWindowW(
                std::ptr::null(),
                windows_sys::core::w!("变色龙 · 场景隔离验证"),
            )
        } as isize;
        ensure!(pid(main) == std::process::id());
        let raised = desktop::editor_open(main);
        let view = unsafe {
            FindWindowW(
                windows_sys::core::w!("STATIC"),
                windows_sys::core::w!("变色龙 · 原位覆盖"),
            )
        };
        let visible =
            pid(view as isize) == std::process::id() && unsafe { IsWindowVisible(view) != 0 };
        let used = e.config.scenes[0].uses > active.previous_uses;
        let auto = active.step.mode != "instant";
        if auto {
            ensure!(
                !e.busy
                    && !e.capturing
                    && e.scan.as_ref().map(|scan| scan.id.clone()) == active.prior_scan,
                "focus changed the OCR document"
            );
        }
        let intended = active.step.mode != "skip";
        let surface = SURFACE.lock().unwrap().take().context("missing host")?;
        let trace = surface.trace;
        ensure!(!trace.picker, "unexpected selector");
        if active.step.id == "multi_restore" {
            ensure!(
                trace.captures == [active.step.target],
                "multiple scenes: unexpected crop sequence {:?}",
                trace.captures
            );
            ensure!(
                e.config.scenes[0].name == "Controlled layout"
                    && e.config.scenes[1].uses == active.previous_uses
            );
        } else if auto {
            ensure!(
                trace.captures.iter().all(|r| *r == active.step.target),
                "went beyond saved region"
            );
        }
        ensure!(
            !raised && visible == intended && used == intended,
            "{}: editor {raised} visible {visible} used {used} {:?}",
            active.step.id,
            e.message
        );
        e.action(desktop::Action::Edit);
        if intended {
            ensure!(
                e.doc.lines.len() == 5
                    && !e.doc.lines[0].tune.enabled
                    && e.doc.lines[1].tune.limit == 9
            );
            ensure!(e.doc.lines[1].tune.dx == 4 && e.doc.lines[1].tune.dy == 2);
        }
        let result = json!({"id":active.step.id,"mode":active.step.mode,"preview_raised":raised,
            "decision":if used{"reading"}else{"skipped"},"native_reader":visible,
            "uses":e.config.scenes[0].uses,"auto":auto,"prior_scan_preserved": auto && e.scan.as_ref().map(|s|s.id.clone()) == active.prior_scan, "bounded_requests":trace.captures,
            "selection_requested":trace.picker,"duration_ms":active.started.elapsed().as_millis()});
        self.write(&result)
    }
    fn finish(&mut self, active: Active) -> Result<()> {
        let surface = SURFACE
            .lock()
            .unwrap()
            .take()
            .context("missing scenario state")?;
        let s = active.step;
        let trace = surface.trace;
        let e = &self.editor;
        let scene = &e.config.scenes[0];
        let used = scene.uses > active.previous_uses;
        let rejected = e.dialog == app::Dialog::Scenes && !e.scene_notice.is_empty();
        let selected = e.target.map(|t| t.rect);
        let actual = selected.map(|r| s.relative(r));
        let rows = row_policy(&e.doc);
        let unchanged = selected == active.before && active.previous_rows == rows;
        let same_owner = e
            .target
            .and_then(|t| t.owner)
            .and_then(|a| desktop::Anchor::at(s.absolute(s.target)).map(|b| a.same_owner(&b)));
        let decision = if rejected {
            "rejected"
        } else if e.warning {
            "warning"
        } else if trace.picker && trace.chosen.is_none() {
            "cancelled"
        } else if used && trace.picker {
            "confirmed"
        } else if used {
            "restored"
        } else {
            "retained"
        };
        let mut issues = Vec::new();
        if s.mode == "reject" && !rejected {
            issues.push("ambiguous or unavailable target not rejected");
        }
        let located = matches!(s.mode.as_str(), "locate" | "automatic");
        if located && !used {
            issues.push("positive client frame did not restore");
        }
        if located && used && same_owner == Some(false) {
            issues.push("wrong selected host");
        }
        if !used && !unchanged && s.mode != "manual" {
            issues.push("cancel or rejection changed the document");
        }
        if matches!(s.mode.as_str(), "cancel" | "reject" | "rebind_cancel") && used {
            issues.push("usage incremented on cancellation");
        }
        if s.id == "wrong_window_confirmation" && same_owner == Some(false) && used {
            issues.push("confirmation on unrelated window applied the old row settings");
        }
        if s.id == "confirmed_blank" && used && e.doc.lines.is_empty() {
            issues.push("blank confirmation counted as successful scene use");
        }
        if s.id == "prior_minimized"
            && active.observed["matching_owner"] == true
            && s.hwnd != s.primary_hwnd
        {
            issues.push("minimized original silently rebound to another instance");
        }
        if s.id.contains("occlusion") && active.observed["eligible_with_foreground"] == true {
            issues.push("partial obstruction escaped geometry guard");
        }
        if matches!(
            s.id.as_str(),
            "duplicated_block" | "one_line_only" | "panel_missing"
        ) && active.observed["eligible_with_foreground"] == true
        {
            issues.push("unsafe automatic restore candidate");
        }
        let matched_policy = rows.len() == 5
            && rows[0]["enabled"] == false
            && rows[1]["limit"] == 9
            && rows[2]["segments"] == 1
            && rows[3]["has_literal"] == false
            && rows[3]["enabled"] == false;
        if used && (located || s.mode == "rebind") && !matched_policy {
            issues.push("five-row policy missing");
        }
        if used
            && located
            && let Some(r) = actual
        {
            if (r.x - s.target.x).abs() > 4
                || (r.y - s.target.y).abs() > 4
                || (r.w - s.target.w).abs() > 6
                || (r.h - s.target.h).abs() > 6
            {
                issues.push("confirmed selection differs from fixture");
            }
            let wanted = Rect::new(
                (427. * r.w as f64 / 514.).round() as i32,
                (41. * r.h as f64 / 186.).round() as i32,
                (36. * r.w as f64 / 514.).round() as i32,
                (9. * r.h as f64 / 186.).round() as i32,
            );
            if e.doc.holes != [wanted] {
                issues.push("mask area mismatch");
            }
        }
        let mut result = active.observed;
        result["outcome"] = json!({"warnings":issues,"editor_restored":true,
            "scene_active":e.active_scene.as_ref()==Some(&scene.name),
            "previous_uses":active.previous_uses,"current_policy_matched":matched_policy,
            "cancel_preserved_previous":(!used).then_some(unchanged),
            "same_owner_after_confirmation":used.then_some(same_owner),
            "confirmed_relative_rect":used.then_some(actual),
            "app_requested_selector":trace.picker,
            "app_suggested_relative":trace.suggested.map(|r|s.relative(r)),
            "returned_relative":trace.chosen.map(|r|s.relative(r)),
            "simulated_foreground_grants":trace.foreground_grants,
            "app_capture_requests":trace.captures,
            "window_moved_after_read":trace.moved_after_read,
            "pixels_from_synthetic_client":trace.used_image,"pixels_from_private_capture":trace.used_real_capture,
            "native_controller_hidden":active.native_busy,"saved_relative_after":scene.place.area,
            "holes":e.doc.holes,"line_policy":rows,"elapsed_ms":active.started.elapsed().as_millis()});
        result["uses"] = json!(scene.uses);
        result["rows"] = json!(e.doc.lines.len());
        result["decision"] = json!(decision);
        self.write(&result)
    }

    fn advance(&mut self, ctx: &egui::Context) -> Result<()> {
        if self.index >= self.total {
            self.finished = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return Ok(());
        }
        if let Some(active) = self.active.as_ref()
            && matches!(active.step.mode.as_str(), "instant" | "mount" | "skip")
            && ((active.step.mode != "instant" && self.editor.scene_probe.is_none())
                || self.editor.config.scenes[0].uses > active.previous_uses
                || ((active.native_busy || self.editor.warning || !self.editor.message.is_empty())
                    && !self.editor.busy
                    && !self.editor.hidden()))
        {
            let active = self.active.take().unwrap();
            return self.finish_silent(active);
        }
        if let Some(active) = self.active.as_mut() {
            if self.editor.hidden() {
                active.native_busy = true;
                return Ok(());
            }
            if self.editor.busy {
                return Ok(());
            }
            if active.native_busy
                || self.editor.warning
                || self.editor.dialog == app::Dialog::Scenes
                || self.editor.config.scenes[0].uses > active.previous_uses
                || SURFACE
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|f| f.trace.picker)
            {
                let active = self.active.take().unwrap();
                return self.finish(active);
            }
            ensure!(
                active.started.elapsed() < Duration::from_secs(6),
                "no controller response"
            );
            return Ok(());
        }
        if self.editor.hidden() || self.editor.busy {
            return Ok(());
        }
        let file = self.folder.join(format!("{}.json", self.index));
        if !file.is_file() {
            return Ok(());
        }
        let step: Step = serde_json::from_slice(&fs::read(file)?)?;
        step.visible()?;
        let client = image::open(self.folder.join(format!("{}.png", self.index)))?.into_rgb8();
        ensure!(client.dimensions() == (step.window.w as u32, step.window.h as u32));
        log(
            self.folder.parent().unwrap(),
            &format!("starting {}", step.id),
        );
        if step.mode == "save" {
            self.setup(&step, &client)
        } else {
            self.begin(step, client)
        }
    }
}

impl eframe::App for Flow {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.editor.update(ctx, frame);
        if self.finished {
            return;
        }
        if let Err(error) = self.advance(ctx) {
            self.finished = true;
            log(self.folder.parent().unwrap(), &format!("error {error:#}"));
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if !self.editor.hidden() {
            ctx.request_repaint_after(Duration::from_millis(35));
        }
    }
    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        self.editor.on_exit(gl)
    }
}

fn main() -> Result<()> {
    let root = validate()?;
    let stage = std::env::args().nth(1).context("missing stage")?;
    ensure!(matches!(
        stage.as_str(),
        "warm" | "cold" | "worker" | "legacy" | "instant"
    ));
    let folder = root.join(&stage);
    let plan: Value = serde_json::from_slice(&fs::read(folder.join("plan.json"))?)?;
    let total = plan["total"].as_u64().context("empty plan")? as usize;
    let end = folder.join(format!("{}.done", total - 1));
    std::panic::set_hook(Box::new(move |info| log(&root, &info.to_string())));
    desktop::dpi_aware();
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1050., 720.]),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "变色龙 · 场景隔离验证",
        opts,
        Box::new(move |cc| {
            let mut editor = app::Editor::new(cc, None)?;
            editor.demo();
            Ok(Box::new(Flow {
                editor,
                folder,
                index: 0,
                total,
                ocr: None,
                active: None,
                finished: false,
            }))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))?;
    ensure!(end.is_file(), "scenario incomplete");
    Ok(())
}
