#[path = "workspace.rs"]
pub mod workspace;
use crate::ui;
use anyhow::{Context, Result, ensure};
use chameleon::{
    analysis,
    desktop::{self, Action, Anchor, Hotkeys, ReaderWindow},
    diagnostics::{self, Scan, Scope},
    model::{Document, Rect, Tuning},
    reader::{self, Mode, Page, Reader},
    reading::{Reading, Step},
    vision,
};
use eframe::egui;
use image::RgbImage;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};
use workspace::{Book, Scene};
#[path = "books.rs"]
mod books;
#[path = "font_import.rs"]
mod font_import;
#[path = "sonovel.rs"]
pub(crate) mod sonovel;
use books::is_book;

#[derive(Clone, Copy, Serialize, Deserialize, Debug, Default, PartialEq, Eq)]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}
impl Theme {
    pub fn dark(self) -> bool {
        match self {
            Self::Light => false,
            Self::Dark => true,
            Self::System => desktop::privacy::system_dark(),
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub track: bool,
    pub plain: chameleon::plain::Style,
    // Explicit opt-in. Earlier releases wrote direct_after_selection=false
    // even when the user had never chosen a review-first workflow.
    pub review_first: bool,
    #[serde(rename = "capture_plain", skip_serializing)]
    pub(crate) legacy_plain: bool,
    pub restore_direct: bool,
    pub protect_capture: bool,
    pub show_taskbar: bool,
    pub show_tray: bool,
    pub close_to_tray: bool,
    pub download_folder: Option<PathBuf>,
    pub double_ctrl: bool,
    pub theme: Theme,
    #[serde(default)]
    pub(crate) shortcuts_version: u8,
    pub hover_only: bool,
    pub free: ui::pocket::Preferences,
    #[serde(skip_serializing)]
    pub(crate) mini_size: Option<u8>,
    pub toolbar: bool,
    pub snap: bool,
    pub remember_styles: bool,
    pub paragraphs: bool,
    pub remember: bool,
    pub shelf: Vec<Book>,
    pub last_book: Option<String>,
    pub scenes: Vec<Scene>,
    pub deep: bool,
    pub auto_samples: bool,
    #[serde(deserialize_with = "shortcuts_compatible")]
    pub shortcuts: [String; desktop::KEY_COUNT],
    pub reading: Reading,
    pub bookmarks: BTreeMap<String, usize>,
    pub marks: BTreeMap<String, Vec<usize>>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            track: true,
            plain: Default::default(),
            review_first: false,
            legacy_plain: false,
            restore_direct: true,
            protect_capture: true,
            show_taskbar: false,
            show_tray: true,
            close_to_tray: true,
            download_folder: None,
            double_ctrl: false,
            theme: Theme::System,
            shortcuts_version: 4,
            hover_only: false,
            free: Default::default(),
            mini_size: None,
            toolbar: true,
            snap: true,
            remember_styles: true,
            paragraphs: false,
            remember: true,
            shelf: vec![],
            last_book: None,
            scenes: vec![],
            deep: false,
            auto_samples: false,
            shortcuts: Action::KEYS.map(|k| k.default_key().to_owned()),
            reading: Reading {
                wheel: true,
                ..Reading::default()
            },
            bookmarks: BTreeMap::new(),
            marks: BTreeMap::new(),
        }
    }
}
fn shortcuts_compatible<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<[String; desktop::KEY_COUNT], D::Error> {
    let values = Vec::<String>::deserialize(d)?;
    let mut keys = Action::KEYS.map(|a| a.default_key().to_owned());
    // Preserve blank (deliberately disabled) and customized legacy chords.
    let restored = values.len();
    for (key, value) in keys.iter_mut().zip(values) {
        *key = value
    }
    for i in restored..keys.len() {
        // An existing custom chord wins over a newly introduced default.
        if desktop::duplicate_keys(&keys[..=i]) {
            keys[i].clear()
        }
    }
    Ok(keys)
}
fn config_path() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("Chameleon/profile.json")
}
impl Settings {
    fn restore_family_names(&mut self) {
        fn rename(name: &mut String) {
            for (old, full) in [
                ("Chameleon UI SC", "IBM Plex Sans SC"),
                ("Chameleon 975 SC", "LXGW 975 Hei SC"),
            ] {
                if let Some(rest) = name.strip_prefix(old)
                    && (rest.is_empty() || rest.starts_with(' '))
                {
                    *name = format!("{full}{rest}");
                    return;
                }
            }
        }
        for style in std::iter::once(&mut self.plain)
            .chain(std::iter::once(&mut self.free.style))
            .chain(self.scenes.iter_mut().filter_map(|s| s.plain.as_mut()))
        {
            for face in std::iter::once(&mut style.face).chain(style.latin.iter_mut()) {
                rename(&mut face.family);
            }
        }
        for (_, row) in self.scenes.iter_mut().flat_map(|s| &mut s.rows) {
            rename(&mut row.family);
            if let Some(face) = &mut row.latin {
                rename(&mut face.family);
            }
            for fragment in &mut row.styles {
                if let Some(name) = &mut fragment.family {
                    rename(name);
                }
            }
        }
    }
    fn migrate_shortcuts(&mut self) {
        if self.shortcuts_version >= 4 {
            return;
        }
        self.migrate_legacy_shortcuts();
        // The two slots were empty by default. A user mapping wins, and a
        // deliberate clear in this version is never reinstalled.
        for i in [2usize, 3] {
            if self.shortcuts[i].is_empty() {
                self.shortcuts[i] = Action::KEYS[i].default_key().into();
                if desktop::duplicate_keys(&self.shortcuts) {
                    self.shortcuts[i].clear();
                }
            }
        }
        self.shortcuts_version = 4;
    }
    fn migrate_legacy_shortcuts(&mut self) {
        if self.shortcuts_version >= 3 {
            return;
        }
        if self.shortcuts[13].eq_ignore_ascii_case("Ctrl+Alt+Home") {
            let old = std::mem::replace(&mut self.shortcuts[13], Action::Home.default_key().into());
            if desktop::duplicate_keys(&self.shortcuts) {
                self.shortcuts[13] = old;
            }
        }
        if self.shortcuts_version == 2 {
            self.shortcuts_version = 3;
            return;
        }
        // Slot eight previously advanced the timer. Never turn an old
        // automatic-reading binding into an unintended Start command.
        self.shortcuts[8].clear();
        if self.shortcuts_version == 1 {
            self.shortcuts_version = 3;
            return;
        }
        // The old default chords are retired once. Key slots are stable,
        // so disabled, custom and later explicitly re-assigned keys survive.
        for (slot, key) in [
            (1, "Ctrl+Alt+H"),
            (2, "Ctrl+Alt+Left"),
            (3, "Ctrl+Alt+Right"),
            (4, "Ctrl+Alt+F9"),
            (5, "Ctrl+Alt+E"),
            (8, "Ctrl+Alt+Space"),
            (9, "Ctrl+Alt+W"),
            (11, "Ctrl+Alt+X"),
            (12, "Ctrl+Alt+G"),
        ] {
            if self.shortcuts[slot].eq_ignore_ascii_case(key) {
                self.shortcuts[slot].clear();
            }
        }
        self.shortcuts_version = 3;
    }
    fn load() -> Self {
        let path = config_path();
        let mut config = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Self>(&b).ok())
            .unwrap_or_else(|| {
                (|| {
                    let old = path.parent()?.parent()?.join("Anytext/rust.json");
                    let mut v: serde_json::Value =
                        serde_json::from_slice(&std::fs::read(old).ok()?).ok()?;
                    if let Some(keys) = v["shortcuts"].as_array_mut()
                        && keys.len() == 6
                    {
                        keys.push(serde_json::json!(Action::Scene.default_key()))
                    }
                    // A new product profile always starts with diagnostic capture off.
                    v["auto_samples"] = serde_json::Value::Bool(false);
                    serde_json::from_value(v).ok()
                })()
                .unwrap_or_default()
            });
        if let Some(size) = config.mini_size.take()
            && config.free == ui::pocket::Preferences::default()
        {
            config.free.style.face.size = f64::from(size.clamp(8, 72));
        }
        config.migrate_shortcuts();
        config.restore_family_names();
        config.reading.quality = reader::Quality::Match;
        config.reading.adaptive_text = true;
        if config.remember
            && let Some(dir) = path.parent()
            && let Ok(data) = std::fs::read(dir.join("progress.json"))
            && let Ok(progress) = serde_json::from_slice::<serde_json::Value>(&data)
            && let (Some(k), Some(n)) = (progress["key"].as_str(), progress["offset"].as_u64())
        {
            config.bookmarks.insert(k.into(), n as usize);
        }
        config
    }
    fn write(&self) -> Result<()> {
        if cfg!(test) {
            return Ok(());
        }
        workspace::replace_json(&config_path(), &serde_json::to_vec_pretty(self)?)?;
        Ok(())
    }
    fn save(&self) {
        let _ = self.write();
    }

    // Keep book and scene data owned by the live profile. A form edit must
    // not replace bookmarks, import results or an in-flight scene update.
    fn apply_preferences(&mut self, draft: &Self, accept_keys: bool) -> bool {
        let mut changed = false;
        macro_rules! copy_changed { ($($key:ident),+) => {
            $(if self.$key !=draft.$key {self.$key=draft.$key;changed=true;})+
        }}
        copy_changed!(
            track,
            review_first,
            restore_direct,
            protect_capture,
            show_taskbar,
            show_tray,
            close_to_tray,
            double_ctrl,
            theme,
            hover_only,
            toolbar,
            snap,
            remember_styles,
            paragraphs,
            remember,
            deep,
            reading
        );
        if accept_keys && self.shortcuts != draft.shortcuts {
            self.shortcuts.clone_from(&draft.shortcuts);
            changed = true;
        }
        changed
    }
}

#[derive(Clone, Copy)]
pub struct Target {
    pub rect: Rect,
    pub owner: Option<Anchor>,
}
#[derive(Clone, Copy, PartialEq)]
pub enum Dialog {
    None,
    Settings,
    Book,
    Diagnostics,
    Library,
    Scenes,
    Fonts,
    Sources,
    About,
}
#[path = "attachment.rs"]
mod attachment;
enum Job {
    Warm,
    Release,
    Rebuild(attachment::Task),
    Analyze(RgbImage, bool, Option<Target>, bool),
    Patch(Box<Document>, Rect, Option<usize>, bool),
    Correct(Box<Document>, usize, String),
    Archive(Box<Document>, Scan, Scope),
    Locate {
        surface: RgbImage,
        signature: chameleon::locator::LayoutMemory,
        expected: Rect,
        dpi: u32,
        reply: Sender<Result<chameleon::locator::Located, String>>,
        aborted: Arc<AtomicBool>,
    },
    Search(RgbImage, Option<Target>),
    Regions(RgbImage, Vec<Rect>, bool, Option<Target>),
    Sample(RgbImage, bool),
}
enum Event {
    CaptureTest(Arc<AtomicBool>, desktop::privacy::probe::ResultState),
    InstalledFonts(usize, Vec<String>),
    Books(Box<Result<books::Imported, String>>),
    Progress(usize, usize),
    Suggested(bool),
    SceneChecked(Arc<()>, Target, Option<RgbImage>),
    FollowedRefresh(Option<Rect>, bool),
    Key(Action),
    ReaderPreferences,
    Error(String),
    Cancelled,
    Captured(Option<(Target, RgbImage)>, bool),
    Updated(Box<Document>, usize),
    Regions(Box<Document>, Vec<Rect>, Option<Target>),
    Sampled(chameleon::plain::Style, f64),
    Launcher,
    Home,
    Document(Box<Document>, Option<Target>, bool, usize),
    Archived(String, Result<PathBuf, String>),
}
// Reading, scrolling and direct edits require only the measured layout.
// Retain sessions only across work already queued. Warming the detector
// during selection is separate from retaining it after an OCR request.
pub const OCR_IDLE: Duration = Duration::ZERO;
fn worker(
    jobs: Receiver<Job>,
    tx: Sender<Event>,
    ctx: egui::Context,
    cancel: Arc<AtomicBool>,
    hwnd: isize,
) {
    let mut ocr = None;
    let mut warming = false;
    let mut cache = analysis::RecognitionCache::default();
    let send = |event| {
        let _ = tx.send(event);
        if !desktop::editor_open(hwnd) {
            desktop::pulse(hwnd);
        }
        ctx.request_repaint();
    };
    loop {
        let job = if ocr.is_some() {
            let wait = if warming {
                Duration::from_secs(8)
            } else {
                OCR_IDLE
            };
            match jobs.recv_timeout(wait) {
                Ok(job) => job,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    ocr = None;
                    chameleon::raster::release_search_buffers();
                    continue;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        } else {
            let Ok(job) = jobs.recv() else { break };
            job
        };
        warming = matches!(job, Job::Warm);
        if matches!(job, Job::Release) {
            ocr = None;
            chameleon::raster::release_search_buffers();
            continue;
        }
        if warming {
            // Overlap the detector load with dragging a selection. The
            // launcher, shelf and reading controls do not need OCR.
            if ocr.is_none() {
                ocr = analysis::open_ocr()
                    .and_then(|mut engine| {
                        engine.prepare_detector()?;
                        Ok(engine)
                    })
                    .ok();
            }
            continue;
        }
        if let Job::Rebuild(request) = job {
            attachment::rebuild(request, &mut ocr, &mut cache);
            continue;
        }
        if let Job::Locate {
            surface,
            signature,
            expected,
            dpi,
            reply,
            aborted,
        } = job
        {
            let result = (|| -> Result<chameleon::locator::Located> {
                ensure!(!aborted.load(Ordering::Acquire), "已取消场景恢复");
                if ocr.is_none() {
                    ocr = Some(analysis::open_ocr()?)
                }
                // Only run the geometry detector on the bounded visible client.
                // The OCR recognizers and logs receive just the confirmed crop.
                let (blocks, _, _) = vision::locate(&surface, ocr.as_mut().unwrap())?;
                ensure!(!aborted.load(Ordering::Acquire), "已取消场景恢复");
                Ok(signature.locate(Rect::image(&surface), &blocks, expected, dpi))
            })();
            let _ = reply.send(result.map_err(|e| format!("{e:#}")));
            continue;
        }
        if let Job::Archive(doc, scan, scope) = job {
            let result = diagnostics::export(&scan, &doc, scope).map_err(|e| format!("{e:#}"));
            send(Event::Archived(scan.id, result));
            continue;
        }
        let result = (|| -> Result<Event> {
            if ocr.is_none()
                && let Job::Analyze(ref img, deep, target, reuse) = job
                && let Some(mut doc) = cache.matching_frame(img, deep)
            {
                chameleon::review::inspect(&mut doc);
                let reused = doc.lines.len();
                return Ok(Event::Document(Box::new(doc), target, reuse, reused));
            }
            if ocr.is_none() {
                ocr = Some(analysis::open_ocr()?)
            }
            let engine = ocr.as_mut().unwrap();
            match job {
                Job::Release
                | Job::Warm
                | Job::Rebuild(..)
                | Job::Archive(..)
                | Job::Locate { .. } => unreachable!(),
                Job::Regions(img, boxes, deep, target) => {
                    let doc =
                        chameleon::regions::analyze(engine, img, &boxes, deep, &cancel, |i, n| {
                            send(Event::Progress(i, n))
                        })?;
                    Ok(Event::Regions(Box::new(doc), boxes, target))
                }
                Job::Sample(img, deep) => {
                    let doc = analysis::analyze(engine, img, deep, &cancel, |i, n| {
                        send(Event::Progress(i, n))
                    })?;
                    let (style, score) = chameleon::plain::measure_sample(&doc)
                        .context("未采到文字，请框选清晰的正文")?;
                    Ok(Event::Sampled(style, score))
                }
                Job::Search(img, target) => {
                    cache = analysis::RecognitionCache::default();
                    let mut doc = cache.analyze(engine, img, true, &cancel, |i, n| {
                        send(Event::Progress(i, n))
                    })?;
                    chameleon::review::inspect(&mut doc);
                    Ok(Event::Document(Box::new(doc), target, true, 0))
                }
                Job::Analyze(img, deep, target, reuse) => {
                    let mut doc = cache.analyze(engine, img, deep, &cancel, |i, n| {
                        send(Event::Progress(i, n))
                    })?;
                    chameleon::review::inspect(&mut doc);
                    Ok(Event::Document(Box::new(doc), target, reuse, cache.reused))
                }
                Job::Correct(mut doc, i, s) => {
                    let line = &mut doc.lines[i];
                    let t = line.tune.clone();
                    line.tune = Tuning {
                        limit: t.limit,
                        literal: t.literal,
                        enabled: t.enabled,
                        ..Default::default()
                    };
                    analysis::analyze_line(line, &doc.source, engine, &[], true, Some(s))?;
                    let was_held = line.review.reason.is_some() && !line.tune.enabled;
                    line.review = chameleon::review::assess(line);
                    if was_held && line.review.reason.is_none() {
                        line.tune.enabled = true
                    }
                    Ok(Event::Updated(doc, i))
                }
                Job::Patch(mut doc, rect, idx, deep) => {
                    let mut l = if let Some(mut line) =
                        vision::manual_line(&doc.source, rect, &doc.grid)
                    {
                        analysis::analyze_line(&mut line, &doc.source, engine, &[], deep, None)?;
                        line
                    } else {
                        ensure!(
                            idx.is_none() && rect.w >= 5 && rect.h >= 6,
                            "请选中完整的一行和少量背景"
                        );
                        analysis::blank(&doc, rect)
                    };
                    if let Some(i) = idx {
                        l.tune = doc.lines.remove(i).tune
                    } else {
                        doc.lines.retain(|v| {
                            v.ink.intersect(l.ink).area() * 5 < 4 * v.ink.area().min(l.ink.area())
                        })
                    }
                    let ink = l.ink;
                    doc.lines.push(l);
                    vision::reading_order(&mut doc.lines);
                    let i = doc.lines.iter().position(|v| v.ink == ink).unwrap_or(0);
                    Ok(Event::Updated(doc, i))
                }
            }
        })();
        if cancel.load(Ordering::Relaxed) {
            send(Event::Cancelled)
        } else {
            send(result.unwrap_or_else(|e| Event::Error(format!("{e:#}"))))
        }
    }
}

#[path = "live.rs"]
mod live;
use live::{Live, Mailbox};
pub struct Editor {
    pub ctx: egui::Context,
    pub(crate) catalog: sonovel::Catalog,
    pub(crate) lookup: books::Lookup,
    pub return_to_reading: bool,
    hwnd: isize,
    jobs: Sender<Job>,
    rx: Receiver<Event>,
    tx: Sender<Event>,
    pub cancel: Arc<AtomicBool>,
    pub busy: bool,
    pub progress: (usize, usize),
    pub scan_preview: Option<egui::TextureHandle>,
    pub(crate) capturing: bool,
    cancel_capture: Arc<AtomicBool>,
    pub keys: Hotkeys,
    live: Arc<Mutex<Option<Live>>>,
    pub doc: Document,
    pub refill: chameleon::refill::Cache,
    pub target: Option<Target>,
    pub plain_active: bool,
    pub plain_sample: Option<(chameleon::plain::Style, f64)>,
    pub free_sample: Option<(chameleon::plain::Style, f64)>,
    sampling: bool,
    pub home: bool,
    next_plain: bool,
    pending_regions: Vec<Rect>,
    resume_clip: Option<Rect>,
    pub mode: Mode,
    pub page: Page,
    pub reader: Reader,
    pub index: usize,
    pub title: String,
    pub kind: String,
    pub corrected: String,
    pub config: Settings,
    pub draft: Settings,
    pub settings_saved_at: Option<Instant>,
    preferences_pending: bool,
    pub dialog: Dialog,
    pub message: String,
    pending_scan: Option<(Scan, Instant)>,
    // The inline scan is independent of the raster preview used for opening
    // image files and explicitly recalibrating workbench documents.
    pub(crate) inline_scan: bool,
    scan_bar: Option<desktop::ScanProgress>,
    pub(crate) exiting: Arc<AtomicBool>,
    pub(crate) reader_closed: bool,
    pub(crate) live_home: Option<(usize, usize)>,
    pub about_code: Option<egui::TextureHandle>,
    pub enlarge_code: bool,
    pub scan: Option<Scan>,
    pub log_error: Option<String>,
    pub exporting: bool,
    pub archive: Option<PathBuf>,
    pub archive_error: Option<String>,
    pub warning: bool,
    pub view: ui::Canvas,
    pub dirty: bool,
    pub selection: Option<Option<usize>>,
    pub making_hole: bool,
    pub book_edit: String,
    pub book_original: bool,
    pub search_focus: bool,
    pub book_loading: bool,
    // Only the latest explicit reading command survives a short file load.
    // Forget it when the foreground changes, the user cancels or the book fails.
    after_import: Option<(Action, Instant, isize)>,
    after_free: Option<Action>,
    pub adding_fonts: bool,
    pub capture_test: Option<desktop::privacy::probe::ResultState>,
    test_cancel: Arc<AtomicBool>,
    pub book_error: String,
    pub return_position: Option<usize>,
    pub toast: Option<(String, bool, Instant)>,
    pub search: String,
    pub cursor: usize,
    pub scroll_to: bool,
    pub brand: egui::TextureHandle,
    pub book_key: Option<String>,
    pub chapters: Vec<(usize, String)>,
    pub scene_name: String,
    pub scene_notice: String,
    pub scene_confirm: Option<usize>,
    pub scene_rename: Option<(String, String, bool)>,
    pending_scene: Option<Scene>,
    rebind: bool,
    suggested: bool,
    pub active_scene: Option<String>,
    resume_after: bool,
    // Capture and recognition can outlive the hidden editor. Every
    // completion checks for a newer, explicit request to return or hide.
    quiet: bool,
    pub(crate) scene_probe: Option<Arc<()>>,
    create_scene: bool,
    direct_on_capture: bool,
    reopen_on_cancel: bool,
    return_if_cancelled: Arc<AtomicBool>,
    tray: desktop::Tray,
    boss: Arc<AtomicBool>,
    reveal: Arc<AtomicBool>,
    pub dark: bool,
    checked_theme: Instant,
    observed_theme: Theme,

    retry_keys: Instant,
}
impl Editor {
    pub(crate) fn from_window(
        ctx: egui::Context,
        hwnd: isize,
        file: Option<PathBuf>,
    ) -> Result<Self> {
        let mut settings = Settings::load();
        if std::mem::take(&mut settings.legacy_plain) {
            let dpi = unsafe { windows_sys::Win32::UI::HiDpi::GetDpiForWindow(hwnd as _) };
            settings.free.adopt_plain(
                &settings.plain,
                if dpi > 0 { f64::from(dpi) / 96. } else { 1. },
            );
        }
        Self::construct(ctx, hwnd, file, settings)
    }
    pub fn new(cc: &eframe::CreationContext<'_>, file: Option<PathBuf>) -> Result<Self> {
        let hwnd = match cc.window_handle()?.as_raw() {
            RawWindowHandle::Win32(h) => h.hwnd.get(),
            _ => anyhow::bail!("需要 Windows 窗口"),
        };
        Self::from_window(cc.egui_ctx.clone(), hwnd, file)
    }
    #[cfg(test)]
    pub(crate) fn wait_for_books_and_ocr(&mut self) {
        while self.busy || self.book_loading {
            let event = self.rx.recv_timeout(Duration::from_secs(25)).unwrap();
            self.receive(event)
        }
    }
    pub(crate) fn construct(
        ctx: egui::Context,
        hwnd: isize,
        file: Option<PathBuf>,
        config: Settings,
    ) -> Result<Self> {
        desktop::set_taskbar(hwnd, config.show_taskbar);
        let dark = config.theme.dark();
        desktop::privacy::configure(hwnd, config.protect_capture);
        desktop::privacy::frame(hwnd, dark);
        let brand = ui::setup(&ctx);
        ui::apply_theme(&ctx, dark);
        analysis::style_memory::set_enabled(config.remember_styles);
        let (tx, rx) = channel();
        let (jobs, queue) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let (notify, context, stop) = (tx.clone(), ctx.clone(), cancel.clone());
        thread::Builder::new()
            .name("chameleon-ocr".into())
            .stack_size(8 << 20)
            .spawn(move || worker(queue, notify, context, stop, hwnd))?;
        let live: Arc<Mutex<Option<Live>>> = Arc::default();
        let cancel_capture = Arc::new(AtomicBool::new(false));
        let dismiss = cancel_capture.clone();
        let tray = desktop::Tray::default();
        tray.options(
            config.double_ctrl,
            config.scenes.iter().any(|s| s.auto_mount),
            config.show_tray,
        );
        let indicators = tray.clone();
        let boss = Arc::new(AtomicBool::new(false));
        let reveal = Arc::new(AtomicBool::new(false));
        let return_if_cancelled = Arc::new(AtomicBool::new(false));
        let capture_was_open = return_if_cancelled.clone();
        let resume_visible = AtomicBool::new(false);
        let resume_waiting = AtomicBool::new(false);
        let (concealed, bring_back, abandon) = (boss.clone(), reveal.clone(), cancel.clone());
        let (state, notify, context) = (live.clone(), tx.clone(), ctx.clone());
        let relayout = jobs.clone();
        let exiting = Arc::new(AtomicBool::new(false));
        let exit_request = exiting.clone();
        let keys = Hotkeys::with_tray(config.shortcuts.clone(), tray.clone(), move |input| {
            let a = if input == Action::Toggle {
                Action::Boss
            } else {
                input
            };
            // Some graphics drivers stop presenting entirely while the main window
            // is hidden. Process all reading actions without waiting for a UI tick.
            if matches!(a, Action::Home | Action::ShowReader) {
                dismiss.store(true, Ordering::Release);
                bring_back.store(true, Ordering::Release);
                resume_visible.store(false, Ordering::Release);
                resume_waiting.store(false, Ordering::Release);
                concealed.store(false, Ordering::Release);
                desktop::cancel_picker(hwnd);
                if let Some(l) = state.lock().unwrap().as_mut()
                    && l.boss
                {
                    let _ = l.action(Action::Boss);
                }
                let _ = notify.send(if a == Action::Home {
                    Event::Home
                } else {
                    Event::Key(Action::ShowReader)
                });
                desktop::pulse(hwnd);
                context.request_repaint();
                return;
            }
            if matches!(a, Action::Edit | Action::Exit) {
                dismiss.store(true, Ordering::Release);
                bring_back.store(true, Ordering::Release);
                concealed.store(false, Ordering::Release);
            }
            if a != Action::Boss
                && concealed.load(Ordering::Acquire)
                && !matches!(a, Action::Edit | Action::Exit)
            {
                return;
            }
            // A quick exit follows the normal WM_CLOSE path so progress is
            // flushed even while the frame loop is suspended by minimization.
            if a == Action::CloseReader {
                if let Some(live) = state.lock().unwrap().as_mut() {
                    live.cancel_rebuild();
                    let _ = live.view.set_boss(true);
                    let _ = notify.send(Event::Key(a));
                    desktop::pulse(hwnd);
                    context.request_repaint();
                }
                return;
            }
            if a == Action::Exit && hwnd != 0 {
                exit_request.store(true, Ordering::Release);
                use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
                if let Some(live) = state.lock().unwrap().as_mut() {
                    live.cancel_rebuild();
                    let _ = live.view.set_boss(true);
                }
                if unsafe { PostMessageW(hwnd as _, WM_CLOSE, 0, 0) } != 0 {
                    // The compatibility renderer acknowledges a close on its
                    // next frame. A hidden window has no automatic paint.
                    desktop::pulse(hwnd);
                    return;
                }
            }
            if matches!(a, Action::Scene | Action::Reattach)
                && state
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|l| !l.waiting_for_place || l.reattach_started.is_some())
            {
                return;
            }
            let a = if a == Action::Direct
                && state
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|l| l.plain_active)
            {
                Action::Edit
            } else {
                a
            };
            let (handled, followed) = {
                let mut live = state.lock().unwrap();
                let followed = live
                    .as_ref()
                    .filter(|_| a == Action::Refresh)
                    .map(|l| (l.view.tracked_region(), l.view.refresh_blocked()));
                let result = live.as_mut().map(|l| {
                    let a = match a {
                        Action::Scene => Action::Reattach,
                        other => other,
                    };
                    if a == Action::ReattachDone
                        && !l.boss
                        && let Some(frame) = l.view.take_reattach_image()
                    {
                        if let Err(e) = attachment::enqueue(l, &state, &relayout, frame) {
                            l.suspend(&e.to_string());
                        }
                        return Ok(true);
                    }
                    let before = (l.options, l.hover_only);
                    if a == Action::Boss && !l.boss {
                        desktop::hide_editor(hwnd);
                    }
                    let result = l.action(a);
                    if a == Action::Boss && !l.boss && result.is_ok() {
                        desktop::park_editor(hwnd);
                    }
                    if result.is_ok()
                        && ((l.options, l.hover_only) != before || matches!(a, Action::Adjust(..)))
                    {
                        let _ = notify.send(Event::ReaderPreferences);
                        desktop::pulse(hwnd);
                        context.request_repaint();
                    }
                    if let Err(e) = &result
                        && !matches!(a, Action::Edit | Action::Exit)
                    {
                        l.suspend(&e.to_string());
                        return Ok(true);
                    }
                    l.sync_status();
                    if desktop::editor_open(hwnd) {
                        context.request_repaint();
                    }
                    result
                });
                (result, followed)
            };
            if a == Action::Boss && handled.is_none() {
                // A manually minimized window is already out of sight. The
                // hide gesture must never raise it, even after a failed scene.
                if concealed.swap(true, Ordering::AcqRel) {
                    concealed.store(false, Ordering::Release);
                    let waiting = resume_waiting.swap(false, Ordering::AcqRel);
                    indicators.set(if waiting {
                        desktop::Status::Waiting
                    } else {
                        desktop::Status::Ready
                    });
                    if resume_visible.swap(false, Ordering::AcqRel) {
                        bring_back.store(true, Ordering::Release);
                        desktop::restore(hwnd);
                        desktop::show_picker(hwnd, true);
                        context.request_repaint()
                    }
                } else {
                    let status = indicators.status();
                    let busy = matches!(
                        status,
                        desktop::Status::Selecting | desktop::Status::Measuring
                    );
                    resume_visible.store(
                        desktop::editor_open(hwnd)
                            || busy && capture_was_open.load(Ordering::Acquire),
                        Ordering::Release,
                    );
                    resume_waiting.store(status == desktop::Status::Waiting, Ordering::Release);
                    dismiss.store(true, Ordering::Release);
                    if busy {
                        abandon.store(true, Ordering::Release);
                    }
                    indicators.set(desktop::Status::Hidden);
                    desktop::show_picker(hwnd, false);
                    desktop::hide_editor(hwnd);
                    context.request_repaint();
                }
                return;
            }
            if handled.is_none()
                && matches!(
                    a,
                    Action::DirectInput
                        | Action::WheelUp
                        | Action::WheelDown
                        | Action::ReattachDone
                        | Action::Detached
                        | Action::ResumeText
                )
            {
                return;
            }
            // One tray gesture must produce one native restore. If the editor
            // had no active reader, a delayed duplicate Event::Key(Edit)
            // could undo the user's next minimize or boss-key command.
            if a == Action::Edit && hwnd != 0 {
                let _ = notify.send(Event::Launcher);
                indicators.set(desktop::Status::Ready);
                if handled.is_some() {
                    // The UI thread already restores the editor when reclaiming a
                    // live document. A second SW_SHOW posted here can arrive after
                    // the user starts another selection and uncover the editor.
                    desktop::pulse(hwnd);
                } else if desktop::editor_open(hwnd) {
                    desktop::foreground(hwnd)
                } else {
                    desktop::restore(hwnd)
                }
                desktop::show_picker(hwnd, true);
                context.request_repaint();
                return;
            }
            let event = match handled {
                Some(Ok(true)) => return,
                Some(Err(e)) => Event::Error(format!("{e:#}")),
                _ => {
                    if let Some((area, blocked)) = followed {
                        Event::FollowedRefresh(area, blocked)
                    } else {
                        Event::Key(a)
                    }
                }
            };
            let needs_restore = matches!(
                event,
                Event::Error(_) | Event::Key(Action::Edit | Action::Exit)
            ) || desktop::minimized(hwnd)
                && matches!(
                    a,
                    Action::Library | Action::Settings | Action::Contents | Action::Find
                );
            let _ = notify.send(event);
            if matches!(
                a,
                Action::Select
                    | Action::Start
                    | Action::Scene
                    | Action::AutoScene
                    | Action::Remember
                    | Action::Reattach
                    | Action::Resample
                    | Action::Refresh
                    | Action::Direct
            ) {
                desktop::pulse(hwnd)
            } else if needs_restore {
                desktop::restore(hwnd)
            }
            context.request_repaint();
        })?;
        let journey = workspace::classic(workspace::SAMPLE).context("内置书籍目录不完整")?;
        let (mut reader, chapters) = journey.load(config.paragraphs)?;
        if config.remember
            && let Some(&at) = config.bookmarks.get(workspace::SAMPLE)
        {
            reader.seek(at);
        }
        let mut app = Self {
            catalog: sonovel::Catalog::configured(config.download_folder.clone()),
            lookup: Default::default(),
            return_to_reading: false,
            ctx,
            hwnd,
            jobs,
            rx,
            tx,
            cancel,
            busy: false,
            progress: (0, 0),
            scan_preview: None,
            capturing: false,
            cancel_capture,
            keys,
            live,
            doc: Document::default(),
            refill: Default::default(),
            target: None,
            plain_active: false,
            plain_sample: None,
            free_sample: None,
            sampling: false,
            home: false,
            next_plain: false,
            pending_regions: vec![],
            resume_clip: None,
            mode: Mode::Replace,
            page: Page::default(),
            reader,
            index: 0,
            title: journey.name.clone(),
            kind: "示例".into(),
            corrected: String::new(),
            draft: config.clone(),
            settings_saved_at: None,
            preferences_pending: false,
            config,
            dialog: Dialog::None,
            message: String::new(),
            pending_scan: None,
            inline_scan: false,
            scan_bar: None,
            exiting,
            reader_closed: false,
            live_home: None,
            about_code: None,
            enlarge_code: false,
            scan: None,
            log_error: None,
            exporting: false,
            archive: None,
            archive_error: None,
            warning: false,
            view: Default::default(),
            dirty: false,
            selection: None,
            making_hole: false,
            book_edit: String::new(),
            book_original: false,
            search_focus: false,
            book_loading: false,
            after_import: None,
            after_free: None,
            adding_fonts: false,
            capture_test: None,
            test_cancel: Arc::default(),
            book_error: String::new(),
            return_position: None,
            toast: None,
            search: String::new(),
            cursor: 0,
            scroll_to: false,
            brand,
            book_key: Some(workspace::SAMPLE.into()),
            chapters,
            scene_name: String::new(),
            scene_notice: String::new(),
            scene_confirm: None,
            scene_rename: None,
            pending_scene: None,
            rebind: false,
            suggested: false,
            active_scene: None,
            resume_after: false,
            quiet: false,
            scene_probe: None,
            create_scene: false,
            direct_on_capture: false,
            reopen_on_cancel: false,
            return_if_cancelled,
            tray,
            boss,
            reveal,
            dark,
            checked_theme: Instant::now(),
            observed_theme: Theme::System,
            retry_keys: Instant::now(),
        };
        if app.config.remember
            && file.is_none()
            && app.config.last_book.as_deref() == Some(workspace::SAMPLE)
        {
            workspace::write_progress(workspace::SAMPLE, app.reader.offset);
        }
        if app.config.remember
            && file.is_none()
            && let Some(key) = app.config.last_book.as_deref()
            && let Some(b) = app
                .config
                .shelf
                .iter()
                .find(|b| b.key == key && b.path.is_file())
        {
            app.open_path(b.path.clone());
        }
        if file.as_ref().is_some_and(|p| is_book(p)) {
            if let Some(doc) = books::preview_sheet() {
                app.doc = doc;
                app.kind = "示例".into();
                app.select_line(0);
                app.change();
            }
        } else if cfg!(test) && file.is_none() {
            app.demo()
        } else if file.is_none() {
            app.kind = "未选区".into();
        }
        if let Some(path) = file {
            app.open_path(path)
        }
        Ok(app)
    }
    pub fn key_hint(&self, slot: usize) -> String {
        let index = if slot == 12 && self.config.shortcuts[12].is_empty() {
            6
        } else {
            slot
        };
        if let Some(key) = self
            .config
            .shortcuts
            .get(index)
            .filter(|s| !s.trim().is_empty())
            && !self.keys.failed().contains(&Action::KEYS[index])
        {
            return key.trim().to_owned();
        }
        if slot == 8 {
            "Ctrl+Enter".to_owned()
        } else {
            String::new()
        }
    }
    pub fn notify(&mut self, text: impl Into<String>, alert: bool) {
        self.toast = Some((
            text.into(),
            alert,
            Instant::now() + Duration::from_secs(if alert { 7 } else { 3 }),
        ));
        self.ctx.request_repaint();
    }
    pub fn note(&mut self, s: impl Into<String>, alert: bool) {
        self.message = s.into();
        self.warning = alert;
    }
    pub fn demo(&mut self) {
        self.demo_layout(0)
    }
    pub fn demo_layout(&mut self, index: usize) {
        self.home = false;
        const IMAGES: [&[u8]; 6] = [
            include_bytes!("../assets/example.png"),
            include_bytes!("../tests/adaptive/desk-100.png"),
            include_bytes!("../tests/adaptive/night-100.png"),
            include_bytes!("../tests/adaptive/dividers-100.png"),
            include_bytes!("../tests/inline-detail/workbench.png"),
            include_bytes!("../tests/consistency/tight.png"),
        ];
        let Some(data) = IMAGES.get(index) else {
            return;
        };
        self.kind = "示例".into();
        self.dialog = Dialog::None;
        self.active_scene = None;
        let img = image::load_from_memory(data)
            .expect("bundled example")
            .into_rgb8();
        self.submit(Job::Analyze(img, false, None, false))
    }
    fn submit(&mut self, job: Job) {
        if self.busy {
            return;
        }
        chameleon::font_index::prewarm();
        self.cancel.store(false, Ordering::Relaxed);
        self.progress = (0, 0);
        self.selection = None;
        self.making_hole = false;
        let (operation, deep, target) = match &job {
            Job::Analyze(_, deep, t, reuse) => {
                (if *reuse { "refresh" } else { "analyze" }, *deep, *t)
            }
            Job::Regions(_, _, deep, t) => ("regions", *deep, *t),
            Job::Sample(_, deep) => ("sample", *deep, None),
            Job::Patch(_, _, _, deep) => ("manual_box", *deep, self.target),
            Job::Correct(..) => ("corrected", true, self.target),
            Job::Search(_, target) => ("font_search", true, *target),
            Job::Release | Job::Warm | Job::Rebuild(..) | Job::Archive(..) | Job::Locate { .. } => {
                unreachable!()
            }
        };
        let origin = if target.is_some() {
            "screen"
        } else if self.kind == "示例" {
            "demo"
        } else {
            "image"
        };
        let dpi = target.and_then(|t| t.owner).map(|a| a.dpi());
        self.pending_scan = Some((Scan::new(origin, operation, deep, dpi), Instant::now()));
        self.busy = self.jobs.send(job).is_ok();
        if !self.busy {
            self.note("识别线程已退出，请重新启动", true)
        }
    }
    pub fn patch(&mut self, r: Rect) {
        if self.making_hole {
            if let Some(old) = self
                .view
                .recut
                .take()
                .and_then(|i| self.doc.holes.get_mut(i))
            {
                *old = r
            } else {
                self.doc.holes.push(r)
            }
            self.view.block = Some(r);
            self.making_hole = false;
            self.selection = None;
            self.change();
            return;
        }
        if let Some(idx) = self.selection.take() {
            self.submit(Job::Patch(
                Box::new(self.doc.clone()),
                r,
                idx,
                self.config.deep,
            ))
        }
    }
    pub fn search_fonts(&mut self) {
        if self.plain_active {
            return;
        }
        if !self.view.committed_regions().is_empty() {
            self.submit(Job::Regions(
                self.doc.source.clone(),
                self.view.committed_regions().to_vec(),
                true,
                self.target,
            ));
            return;
        }
        if self.busy || self.hidden() || self.doc.source.width() == 0 {
            return;
        }
        self.dialog = Dialog::None;
        self.submit(Job::Search(self.doc.source.clone(), self.target))
    }
    pub fn refit(&mut self) {
        if self.index < self.doc.lines.len() && !self.corrected.trim().is_empty() {
            self.submit(Job::Correct(
                Box::new(self.doc.clone()),
                self.index,
                self.corrected.clone(),
            ))
        }
    }
    pub fn select_line(&mut self, i: usize) {
        self.view.focus(i);
        self.index = i.min(self.doc.lines.len().saturating_sub(1));
        self.corrected = self
            .doc
            .lines
            .get(self.index)
            .map(|l| l.text().to_owned())
            .unwrap_or_default();
    }
    pub fn hidden(&self) -> bool {
        self.capturing || self.live.lock().unwrap().is_some()
    }
    pub fn change(&mut self) {
        self.mode = Mode::Replace;
        if self.config.reading.step == Step::Row {
            self.reader.reflow_here();
        } else {
            self.reader.reset_history();
        }
        self.dirty = true;
    }
    pub fn refresh(&mut self) {
        self.dirty = false;
        if self.live_home.is_none() {
            self.page = self
                .config
                .reading
                .page(&self.reader, &self.doc, self.index);
        }
        if self.doc.source.width() != 0 {
            let marked = if self.plain_active {
                None
            } else {
                self.refill.update(
                    &self.doc,
                    self.config.reading.measured_spacing,
                    self.mode == Mode::Diff,
                )
            };
            let mut out = marked.unwrap_or_else(|| {
                reader::render_with_quality(
                    &self.doc,
                    &self.page,
                    self.mode,
                    self.config.reading.quality,
                )
            });
            if self.plain_active && self.mode == Mode::Replace {
                chameleon::plain::preview_opacity(
                    &self.doc.source,
                    &mut out,
                    self.config.reading.opacity,
                );
                if self.doc.lines.is_empty() {
                    self.note("区域较小，请调小字号或重新框选", true);
                } else {
                    self.warning = false;
                }
            } else if self.mode == Mode::Diff {
                self.note(
                    format!("原文回填后 {} 个笔画像素不同", self.refill.stats.changed),
                    false,
                );
            } else if self.page.rows.iter().any(|r| r.clipped) {
                self.note("行宽不足，已在边界断行。可调整字数或宽度。", true)
            } else if self.doc.lines.is_empty() {
                self.note("没有识别到文字，可手动补框或重新选区。", true)
            } else if self.target.is_none() {
                self.note("当前为示例或导入图片，框选屏幕后可原位阅读。", false)
            } else {
                self.note("已就绪 · 覆盖后点任务栏或托盘图标可取消覆盖", false)
            }
            self.view.load(&self.ctx, out);
        }
        self.ctx.request_repaint();
    }
    pub fn save(&mut self) {
        if self.live_home.is_some() {
            // The active reader writes its own bookmark. The editor has no text.
            self.config.save();
            return;
        }
        self.tray.options(
            self.config.double_ctrl,
            self.config.scenes.iter().any(|s| s.auto_mount),
            self.config.show_tray,
        );
        if let Some(key) = &self.book_key
            && self.config.remember
        {
            self.config
                .bookmarks
                .insert(key.clone(), self.reader.offset);
            workspace::write_progress(key, self.reader.offset);
        }
        self.config.save()
    }
    pub fn open_path(&mut self, path: PathBuf) {
        if is_book(&path) {
            self.open_books(vec![path]);
        } else if !self.busy {
            match image::open(&path) {
                Ok(img) => {
                    self.kind = "图片".into();
                    self.submit(Job::Analyze(img.into_rgb8(), self.config.deep, None, false))
                }
                Err(e) => self.note(format!("无法读取图片 · {e}"), true),
            }
        }
    }
    pub fn file_picker<T>(&self, show: impl FnOnce(rfd::FileDialog) -> T) -> T {
        chameleon::desktop::file_picker(self.hwnd, show)
    }
    pub fn import(&mut self) {
        let paths = self.file_picker(|files| {
            let picker = files
                .add_filter("书籍与文本", &["txt", "epub", "md", "text"])
                .add_filter("纯文本", &["txt", "md", "text"])
                .add_filter("EPUB", &["epub"]);
            if self.config.remember {
                picker.pick_files()
            } else {
                picker.pick_file().map(|path| vec![path])
            }
        });
        if let Some(paths) = paths {
            self.open_books(paths);
        }
    }
    pub fn export(&mut self, original: bool) {
        if let Some(p) = self.file_picker(|picker| {
            picker
                .set_file_name(if original {
                    "Chameleon-original.png"
                } else {
                    "Chameleon.png"
                })
                .add_filter("PNG", &["png"])
                .save_file()
        }) {
            let mode = if original {
                Mode::Source
            } else {
                Mode::Replace
            };
            match reader::render_with_quality(
                &self.doc,
                &self.page,
                mode,
                self.config.reading.quality,
            )
            .save_with_format(p, image::ImageFormat::Png)
            {
                Ok(()) => self.note(
                    if original {
                        "原始选区已保存，仅包含框内的截图"
                    } else {
                        "已导出换文图片"
                    },
                    false,
                ),
                Err(e) => self.note(e.to_string(), true),
            }
        }
    }
    fn scanned(&mut self) {
        let Some((mut scan, started)) = self.pending_scan.take() else {
            return;
        };
        scan.elapsed_ms = started.elapsed().as_millis() as u64;
        self.record_scan(scan)
    }
    fn record_scan(&mut self, scan: Scan) {
        self.archive = None;
        self.archive_error = None;
        self.exporting = false;
        let actual = scan.origin != "demo" && !cfg!(test);
        self.log_error = if actual {
            diagnostics::log_preview(&scan, &self.doc, &self.page, self.config.reading)
                .err()
                .map(|e| format!("{e:#}"))
        } else {
            None
        };
        let automatic = self.automatic_sample(&scan, &self.doc);
        self.scan = Some(scan);
        if automatic {
            self.save_diagnostics(Scope::Automatic);
        }
    }
    fn automatic_sample(&self, scan: &Scan, doc: &Document) -> bool {
        !cfg!(test)
            && scan.origin != "demo"
            && self.config.auto_samples
            && matches!(scan.operation, "analyze" | "refresh")
            && diagnostics::needs_sample(doc)
    }
    pub fn save_diagnostics(&mut self, scope: Scope) {
        if self.exporting || self.busy || self.hidden() || self.scan.is_none() {
            return;
        }
        self.queue_diagnostics(Box::new(self.doc.clone()), scope)
    }
    // Both the editor and a completed progressive scan export the same
    // reviewed source crop. Never take another desktop screenshot here.
    fn queue_diagnostics(&mut self, mut snapshot: Box<Document>, scope: Scope) {
        let Some(mut scan) = self.scan.clone() else {
            return;
        };
        scan.measured_spacing = self.config.reading.measured_spacing;
        self.archive_error = None;
        self.archive = None;
        for l in &mut snapshot.lines {
            if let Some(t) = &mut l.tune.literal {
                t.clear()
            }
        }
        self.exporting = self.jobs.send(Job::Archive(snapshot, scan, scope)).is_ok();
        if !self.exporting {
            self.archive_error = Some("诊断导出线程不可用".to_owned())
        }
    }
    pub fn open_log_dir(&mut self) {
        let open = || -> Result<()> {
            let path = diagnostics::directory()?;
            let explorer = std::env::var_os("WINDIR")
                .map(PathBuf::from)
                .context("无法定位 Windows 目录")?
                .join("explorer.exe");
            std::process::Command::new(explorer).arg(path).spawn()?;
            Ok(())
        };
        if let Err(e) = open() {
            self.archive_error = Some(format!("打开日志目录失败 · {e}"))
        }
    }
    pub fn auto_samples(&mut self, enabled: bool) {
        self.config.auto_samples = enabled;
        self.config.save();
    }
    pub fn paste_text(&mut self, text: &str) {
        self.book_edit = reader::normalize(text);
        self.search.clear();
        self.book_error.clear();
        self.book_original = false;
        self.search_focus = false;
        self.scroll_to = true;
        self.cursor = 0;
        self.dialog = Dialog::Book;
    }
    pub fn edit_book(&mut self) {
        self.book_original = true;
        self.search_focus = true;
        self.cursor = self.reader.offset;
        self.search.clear();
        self.book_error.clear();
        self.book_edit = self.reader.text.iter().collect();
        self.scroll_to = true;
        self.dialog = Dialog::Book;
    }
    pub fn apply_book(&mut self, from: usize) {
        if self.book_edit.trim().is_empty() {
            self.book_error = "请先输入一些文字".into();
            return;
        }
        if self.book_edit.chars().ne(self.reader.text.iter().copied()) {
            self.save();
            self.book_key = None;
            self.title = "自定义文字".to_string();
            self.config.last_book = None;
            self.reader = Reader::new(&self.book_edit, self.config.paragraphs);
            self.chapters = workspace::chapters(&self.reader.text);
            self.after_book_change()
        } else if from != self.reader.offset {
            self.return_position = Some(self.reader.offset)
        }
        self.reader.seek(if from >= self.reader.text.len() {
            0
        } else {
            from
        });
        self.dialog = Dialog::None;
        self.book_edit = String::new();
        self.change();
        self.save()
    }
    pub fn update_shortcut_capture(&mut self) {
        let capturing = self.view.record_key.is_some() || self.view.manual_key.is_some();
        if self.view.recording_shortcut != capturing {
            self.view.recording_shortcut = capturing;
            self.tray.options(
                self.config.double_ctrl && !capturing,
                false,
                self.config.show_tray,
            );
            let keys = if capturing {
                let mut kept: [String; desktop::KEY_COUNT] = Default::default();
                for slot in [10, 13] {
                    if self.view.record_key != Some(slot) && self.view.manual_key != Some(slot) {
                        kept[slot].clone_from(&self.config.shortcuts[slot]);
                    }
                }
                kept
            } else {
                self.config.shortcuts.clone()
            };
            let _ = self.keys.configure(keys);
            if !capturing {
                self.view.unavailable_keys = self.keys.failed().to_vec();
            }
        }
    }
    pub fn check_capture(&mut self) {
        use desktop::privacy::probe::{ResultState, check_area};
        if self.dialog != Dialog::Settings
            || self.capture_test == Some(ResultState::Running)
            || !self.config.protect_capture
        {
            return;
        }
        self.test_cancel.store(true, Ordering::Release);
        self.test_cancel = Arc::default();
        self.capture_test = Some(ResultState::Running);
        let (token, hwnd, dark, tx, ctx) = (
            self.test_cancel.clone(),
            self.hwnd,
            self.dark,
            self.tx.clone(),
            self.ctx.clone(),
        );
        let start = thread::Builder::new()
            .name("chameleon-display-check".into())
            .spawn(move || {
                let outcome = check_area(hwnd, dark, &token);
                if !token.load(Ordering::Acquire) {
                    let _ = tx.send(Event::CaptureTest(token, outcome));
                    ctx.request_repaint();
                }
            });
        if start.is_err() {
            self.capture_test = Some(ResultState::Inconclusive);
        }
    }
    pub fn settings(&mut self) {
        self.test_cancel.store(true, Ordering::Release);
        self.capture_test = None;
        self.view.record_key = None;
        self.view.manual_key = None;
        self.view.unavailable_keys = self.keys.failed().to_vec();
        self.draft = self.config.clone();
        self.settings_saved_at = None;
        self.view.recording_shortcut = false;
        self.dialog = Dialog::Settings
    }
    pub fn close_settings(&mut self, apply: bool) {
        self.settings_done(apply);
        if self.dialog == Dialog::None && self.return_to_reading && self.target.is_some() {
            self.continue_reading();
        }
    }
    fn valid_draft_keys(&self) -> bool {
        self.draft.shortcuts.iter().all(|s| desktop::valid_key(s))
            && !desktop::duplicate_keys(&self.draft.shortcuts)
    }
    pub fn autosave_preferences(&mut self, flush: bool) {
        let ready = self.view.manual_key.is_none() && self.view.record_key.is_none();
        let keys_changed =
            self.config.shortcuts != self.draft.shortcuts && ready && self.valid_draft_keys();
        let before = self.config.reading;
        let paragraphs = self.config.paragraphs;
        let taskbar = self.config.show_taskbar;
        let privacy = self.config.protect_capture;
        let hints = self.config.remember_styles;
        let changed = self.config.apply_preferences(&self.draft, keys_changed);
        if changed {
            if taskbar != self.config.show_taskbar {
                desktop::set_taskbar(self.hwnd, self.config.show_taskbar);
            }
            if privacy != self.config.protect_capture {
                self.test_cancel.store(true, Ordering::Release);
                self.capture_test = None;
                desktop::privacy::configure(self.hwnd, self.config.protect_capture);
            }
            if hints != self.config.remember_styles {
                analysis::style_memory::set_enabled(self.config.remember_styles);
            }
            self.reader.paragraphs = self.config.paragraphs;
            if before.step != self.config.reading.step
                || before.layout_mode() != self.config.reading.layout_mode()
                || paragraphs != self.config.paragraphs
            {
                self.change();
            } else if before.quality != self.config.reading.quality {
                self.dirty = true;
            }
            if keys_changed {
                if let Err(e) = self.keys.configure(self.config.shortcuts.clone()) {
                    self.notify(e.to_string(), true);
                }
                self.view.unavailable_keys = self.keys.failed().to_vec();
            }
            self.tray.options(
                self.config.double_ctrl && !self.view.recording_shortcut,
                false,
                self.config.show_tray,
            );
            self.preferences_pending = true;
            self.ctx.request_repaint();
        }
        if self.preferences_pending && (flush || !self.ctx.input(|i| i.pointer.primary_down())) {
            self.preferences_pending = false;
            match self.config.write() {
                Ok(()) => self.settings_saved_at = Some(Instant::now()),
                Err(e) => self.notify(format!("设置未写入 · {e}"), true),
            }
            self.ctx.request_repaint();
        }
    }
    pub fn settings_done(&mut self, apply: bool) {
        self.test_cancel.store(true, Ordering::Release);
        self.capture_test = None;
        self.view.record_key = None;
        self.view.manual_key = None;
        if apply {
            if !self.valid_draft_keys() {
                self.draft.shortcuts.clone_from(&self.config.shortcuts);
                self.notify("无效组合键已恢复", true);
            }
            self.autosave_preferences(true);
        } else if self.preferences_pending {
            self.config.save();
            self.preferences_pending = false;
        }
        self.view.recording_shortcut = false;
        self.tray.options(
            self.config.double_ctrl,
            self.config.scenes.iter().any(|s| s.auto_mount),
            self.config.show_tray,
        );
        if let Err(e) = self.keys.configure(self.config.shortcuts.clone()) {
            self.notify(e.to_string(), true)
        }
        self.dialog = Dialog::None;
    }
    pub fn seek(&mut self, pos: usize) {
        self.reader.seek(pos);
        self.mode = Mode::Replace;
        self.refresh();
        self.save()
    }
    pub fn create_scene(&mut self) {
        if self.busy || self.hidden() || self.book_loading {
            return;
        }
        self.create_scene = true;
        self.dialog = Dialog::None;
        self.resume_after = false;
        self.capture_target(None, false);
    }
    pub fn recognize_regions_and_read(&mut self, boxes: Vec<Rect>) {
        self.resume_after = self.target.is_some();
        self.recognize_regions(boxes)
    }
    pub fn recognize_regions(&mut self, boxes: Vec<Rect>) {
        if self.busy || self.hidden() || self.plain_active || self.doc.source.is_empty() {
            return;
        }
        let source = self.doc.source.clone();
        self.scan_preview = Some(ui::preview_texture(&self.ctx, &source));
        if boxes.is_empty() {
            self.submit(Job::Analyze(source, self.config.deep, self.target, false));
        } else {
            self.submit(Job::Regions(source, boxes, self.config.deep, self.target));
        }
    }
    pub fn restyle_plain(&mut self) {
        if !self.plain_active || self.hidden() {
            return;
        }
        chameleon::plain::reflow(&mut self.doc, &self.config.plain);
        self.index = 0;
        self.view.end_selection();
        self.view.frames_hidden = true;
        self.change();
        self.save();
    }
    pub(crate) fn free_hwnd(&self) -> isize {
        self.hwnd
    }
    pub fn sample_free(&mut self) {
        if self.view.pocket.is_none()
            || self.busy
            || self.hidden()
            || self.boss.load(Ordering::Acquire)
        {
            return;
        }
        self.sampling = true;
        self.resume_after = false;
        self.capture_target(None, false)
    }
    pub fn sample_plain(&mut self) {
        if !self.plain_active || self.busy || self.hidden() {
            return;
        }
        self.sampling = true;
        self.resume_after = false;
        self.capture_target(None, false)
    }
    pub fn capture(&mut self, reuse: bool) {
        if self.busy || self.hidden() {
            return;
        }
        let prev = if reuse { self.target } else { None };
        if reuse && prev.is_none() {
            return;
        }
        if !reuse {
            self.resume_after = !self.config.review_first;
        }
        self.capture_target(prev, reuse)
    }
    pub fn capture_for_review(&mut self) {
        if !self.busy && !self.hidden() {
            self.resume_after = false;
            self.capture_target(None, false);
        }
    }
    fn capture_target(&mut self, prev: Option<Target>, reuse: bool) {
        if self.boss.load(Ordering::Acquire) {
            return;
        }
        self.scene_probe = None;
        self.scan_bar = None;
        self.inline_scan = false;
        // Only a stored legacy scene can still describe a fixed plain layer.
        self.next_plain = !self.sampling
            && self
                .pending_scene
                .as_ref()
                .map_or(reuse && self.plain_active, |scene| scene.plain.is_some());
        if !self.next_plain {
            chameleon::font_index::prewarm();
        }
        self.return_if_cancelled
            .store(desktop::editor_open(self.hwnd), Ordering::Release);
        self.quiet = self.resume_after;
        self.reveal.store(false, Ordering::Release);
        self.tray.set(desktop::Status::Selecting);
        self.capturing = true;
        if !self.next_plain {
            let _ = self.jobs.send(Job::Warm);
        }
        self.cancel_capture.store(false, Ordering::Release);
        let cancelled = self.cancel_capture.clone();
        let snap = self.config.snap;
        let scene = self.pending_scene.is_some();
        let locator = self
            .pending_scene
            .as_ref()
            .and_then(|s| s.structure.clone());
        let finder = self.jobs.clone();
        self.suggested = false;
        if let Some(owner) = prev.and_then(|p| p.owner) {
            owner.activate()
        }
        desktop::hide_editor(self.hwnd);
        let handoff = !self.sampling && !scene && !self.create_scene;
        let (tx, ctx, hwnd) = (self.tx.clone(), self.ctx.clone(), self.hwnd);
        thread::spawn(move || {
            {
                let wait = Instant::now();
                while desktop::editor_open(hwnd) && wait.elapsed() < Duration::from_millis(500) {
                    thread::sleep(Duration::from_millis(12));
                }
                thread::sleep(Duration::from_millis(42));
            }
            let result = (|| -> Result<Option<(Target, RgbImage)>> {
                if cancelled.load(Ordering::Acquire) {
                    return Ok(None);
                }
                let mut picked_owner = None;
                let (r, img) = if let Some(t) = prev {
                    let mut r = t.rect;
                    if let Some(a) = t.owner {
                        let (x, y) = a
                            .point(r, false)
                            .context("窗口尺寸或缩放已变化，请重新框选。")?;
                        r.x = x;
                        r.y = y;
                        if scene
                            && let Some(rel) = a.relative(r)
                            && let Ok(logs) = diagnostics::directory()
                        {
                            let data = serde_json::json!({"x":rel.x,"y":rel.y,"w":rel.w,"h":rel.h,"target_dpi":a.dpi()});
                            let _ = std::fs::write(
                                logs.join("scene-projection.json"),
                                data.to_string(),
                            );
                        }
                    }
                    let mut confirm = false;
                    if let (Some(signature), Some(owner)) = (locator, t.owner) {
                        confirm = true;
                        if signature.count() > 0
                            && let Some(frame) = owner.search_bounds()
                            && let Ok(surface) = desktop::capture(frame)
                        {
                            let expected = r.shifted(-frame.x, -frame.y);
                            let (reply, rx) = channel();
                            finder
                                .send(Job::Locate {
                                    signature,
                                    surface,
                                    expected,
                                    dpi: owner.dpi(),
                                    reply,
                                    aborted: cancelled.clone(),
                                })
                                .map_err(|_| anyhow::anyhow!("无法启动场景定位"))?;
                            loop {
                                if cancelled.load(Ordering::Acquire) {
                                    return Ok(None);
                                }
                                match rx.recv_timeout(Duration::from_millis(100)) {
                                    Ok(Ok(result)) => {
                                        if result.area.w >= 4 && result.area.h >= 4 {
                                            r = result.area.shifted(frame.x, frame.y);
                                        }
                                        confirm = !result.confident
                                            || owner.search_bounds() != Some(frame)
                                            || !owner.unobscured(r);
                                        break;
                                    }
                                    Ok(Err(_))
                                    | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                                }
                            }
                        }
                        let _ = tx.send(Event::Suggested(confirm));
                    }
                    if confirm {
                        let Some(pair) = desktop::select_at(&cancelled, snap, Some(r))? else {
                            return Ok(None);
                        };
                        pair
                    } else {
                        if let Some(a) = t.owner {
                            ensure!(
                                if scene {
                                    a.unobscured(r)
                                } else {
                                    a.unobstructed(r)
                                },
                                "原选区被遮挡，请移开上层窗口。"
                            );
                        }
                        (r, desktop::capture(r)?)
                    }
                } else {
                    let selected = if handoff {
                        desktop::select_for_reader(&cancelled, snap, &mut picked_owner)?
                    } else {
                        desktop::select_quick(&cancelled, snap)?
                    };
                    let Some(pair) = selected else {
                        return Ok(None);
                    };
                    pair
                };
                let owner = picked_owner.or_else(|| Anchor::at(r));
                if scene && let Some(anchor) = prev.and_then(|target| target.owner) {
                    ensure!(
                        owner.is_some_and(|current| anchor.same_owner(&current)),
                        "请在原窗口内确认选区。需要更换窗口时请点「重新定位」。"
                    );
                    ensure!(
                        anchor.unobscured(r),
                        "选区超出原窗口或被遮挡，请移开上层窗口后重试。"
                    );
                }
                Ok(Some((Target { rect: r, owner }, img)))
            })();
            let evt = match result {
                _ if cancelled.load(Ordering::Acquire) => Event::Captured(None, reuse),
                Ok(c) => Event::Captured(c, reuse),
                Err(e) => Event::Error(format!("{e:#}")),
            };
            let _ = tx.send(evt);
            // The worker must never restore the editor: a hide command
            // might have arrived while the screenshot was being taken.
            desktop::pulse(hwnd);
            ctx.request_repaint();
        });
    }
    pub fn continue_reading(&mut self) {
        if self.busy || self.book_loading || self.capturing {
            return;
        }
        self.return_to_reading = false;
        self.dialog = Dialog::None;
        self.start();
    }
    pub fn start(&mut self) {
        if self.live_home.is_some() {
            self.return_to_target();
            return;
        }
        if self.view.choosing_regions() {
            ui::submit_region_reading(self);
            return;
        }
        if self.home {
            if !self.hidden() && !self.busy {
                self.resume_after = true;
                self.capture_target(None, false);
            }
            return;
        }
        self.begin_reading(false)
    }
    pub fn begin_reading(&mut self, direct: bool) {
        self.open_reader(direct, false)
    }
    pub fn reattach(&mut self) {
        // Legacy blank surfaces have no text template to locate. Their
        // separate resample button remains the only way to start a picker.
        if self.target.is_none() {
            self.notify("暂无可重吸附的选区", false);
            return;
        }
        self.open_reader(false, !self.plain_active)
    }
    fn open_reader(&mut self, direct: bool, relocate: bool) {
        self.scan_bar = None;
        if self.view.choosing_regions() {
            return;
        }
        if direct && self.plain_active {
            self.home = false;
            self.notify("请在右侧调整文字样式", false);
            return;
        }
        self.home = false;
        if self.busy || self.hidden() {
            return;
        }
        self.return_to_reading = false;
        let Some(target) = self.target else {
            if relocate {
                return;
            }
            self.direct_on_capture = direct;
            self.resume_after = true;
            self.capture_target(None, false);
            return;
        };
        if !self.doc.lines.iter().any(|l| l.tune.enabled) && (!direct || self.doc.lines.is_empty())
        {
            if self.doc.lines.is_empty() {
                self.note(
                    if self.plain_active {
                        "区域较小，请调小字号或重新框选"
                    } else {
                        "未发现正文，可手动分区或重新框选。"
                    },
                    true,
                );
            } else {
                self.view.drawer = false;
                self.note("请先在右侧勾选要覆盖的行。", true);
            }
            return;
        }
        if !relocate && self.config.track && target.owner.is_some_and(|a| !a.alive()) {
            self.note("原窗口已关闭，请重新框选。", true);
            return;
        }
        let hwnd = self.hwnd;
        let lost = self.keys.poster();
        // Never use the comparison texture or a stale page as the first
        // reader frame. Pagination is resolved against the current switches.
        self.mode = Mode::Replace;
        self.page = self
            .config
            .reading
            .page(&self.reader, &self.doc, self.index);
        if !direct && self.page.rows.iter().all(|r| r.keep) {
            self.note(
                "当前行宽不足或已到书末。请调整行宽或选择其他阅读位置。",
                true,
            );
            return;
        }
        let inbox = Mailbox::default();
        let input = inbox.clone();
        let signal = self.keys.poster();
        let view = match ReaderWindow::with_tools(
            Vec::new(),
            self.config.hover_only,
            self.config.toolbar,
            move || lost(Action::Detached),
            self.keys.poster(),
            move |message| {
                if input.post(message) {
                    signal(Action::DirectInput)
                }
            },
        ) {
            Ok(view) => view,
            Err(e) => {
                self.note(e.to_string(), true);
                return;
            }
        };
        // Bring the original application forward before the global
        // search, while the workbench still has activation rights. This
        // also uncovers the host if a third window was behind the editor.
        if let Some(owner) = target.owner.filter(|_| !self.quiet) {
            owner.activate_for_reading();
        }
        if self.quiet {
            desktop::park_editor(hwnd);
        } else if !desktop::minimize_editor(hwnd) {
            desktop::restore(hwnd);
            self.note("无法将编辑器最小化，已取消覆盖。", true);
            return;
        }
        if let Some(a) = target.owner.filter(|_| !self.quiet) {
            a.activate()
        }
        self.reader_closed = false;
        ui::start_session(self);
        let mut live = Live {
            type_controls: self.plain_active.then(|| chameleon::plain::Controls {
                style: self.config.plain.clone(),
                sample: self.plain_sample.clone(),
            }),
            plain_active: self.plain_active,
            hotkey_labels: Some(Arc::new(std::array::from_fn(|i| self.key_hint(i)))),
            regions: self.view.committed_regions().to_vec(),
            tray: self.tray.clone(),
            hold_reason: None,
            mode: Mode::Replace,
            options: self.config.reading,
            inbox,
            index: self.index,
            editing: None,
            progress_key: self.book_key.clone().filter(|_| self.config.remember),
            view,
            region: target.rect,
            anchor: target
                .owner
                .filter(|owner| self.config.track && (!relocate || owner.alive())),
            // Identical pixels are transparent, including every unchanged
            // background, blank slot and grid cell in comparison mode.
            mask: Some(Arc::new(self.doc.source.clone())),
            paused: relocate,
            boss: false,
            waiting_for_place: relocate,
            reattach_started: None,
            pending_rebuild: None,
            remeasured: None,
            deep: self.config.deep,
            hover_only: self.config.hover_only,
            chapter_starts: self.chapters.iter().map(|c| c.0).collect(),
            reader: std::mem::take(&mut self.reader),
            doc: std::mem::take(&mut self.doc),
            page: std::mem::take(&mut self.page),
        };
        if direct {
            live.begin_edit()
        }
        // Publish the controller before the very first visible pixel.
        // An immediate hotkey must address this session, including after
        // Escape restored the old selection.
        let result = {
            let mut guard = self.live.lock().unwrap();
            let active = guard.insert(live);
            self.keys.set_reading(true);
            self.tray.pin_result(None);
            active.sync_status();
            active.show_with_clip(self.resume_clip).and_then(|_| {
                active.sync_status();
                if let Some((score, true)) = active.type_controls.as_ref().and_then(|c| c.score()) {
                    active
                        .view
                        .sample_notice(format!("采样匹配度  {}", ui::score_label(Some(score))));
                }
                if relocate {
                    active.begin_search()
                } else {
                    Ok(())
                }
            })
        };
        if let Err(e) = result {
            self.finish_reader(!self.quiet);
            self.note(e.to_string(), true)
        }
    }
    fn stop(&mut self) {
        self.finish_reader(true)
    }
    fn finish_reader(&mut self, reveal: bool) {
        if self.live_home.take().is_some() && reveal {
            self.home = false;
            self.dialog = Dialog::None;
        }
        let live = self.live.lock().unwrap().take();
        if let Some(mut l) = live {
            l.report_search("dismissed", 0);
            l.cancel_rebuild();
            self.keys.set_reading(false);
            self.tray.set(desktop::Status::Ready);
            self.resume_clip = l.view.viewport_clip();
            if let Some((rect, owner)) = l.view.attachment() {
                self.target = Some(Target {
                    rect,
                    owner: Some(owner),
                });
            }
            l.view.hide();
            if let Some(controls) = l.type_controls.take() {
                self.config.plain = controls.style;
            }
            self.tray.set_plain(false);
            self.config.reading = l.options;
            self.config.hover_only = l.hover_only;
            let edited = self.index != l.index || l.remeasured.is_some();
            if l.remeasured.is_some() {
                self.view.clear_history();
                self.view.range = None;
                self.view.block = None;
                self.refill = Default::default();
            }
            self.doc = l.doc;
            self.index = l.index;
            ui::finish_session(self);
            if edited
                || self
                    .doc
                    .lines
                    .get(l.index)
                    .is_some_and(|row| row.text() != self.corrected)
            {
                self.select_line(l.index);
            }
            self.reader = l.reader;
            self.page = l.page;
            self.mode = Mode::Replace;
            self.save();
            // The page transferred from Live already has the current text and
            // cursor. Do not rasterize a workbench that is not being opened.
            if reveal {
                self.refresh();
            } else {
                self.dirty = true;
            }
            if let Some((elapsed, reused)) = l.remeasured {
                let mut scan = Scan::new("screen", "reattach", l.deep, l.anchor.map(|a| a.dpi()));
                scan.elapsed_ms = elapsed;
                scan.reused = reused;
                self.record_scan(scan);
            }
            if let Some(e) = l.hold_reason.or_else(|| l.view.error()) {
                self.note(e, true)
            } else {
                self.note("已保留阅读位置", false);
            }
        }
        if !reveal {
            return;
        }
        self.scene_probe = None;
        self.reopen_on_cancel = false;
        if desktop::editor_open(self.hwnd) {
            desktop::foreground(self.hwnd);
        } else {
            desktop::restore(self.hwnd);
        }
        self.ctx.request_repaint();
    }
    fn show_live_workspace(&mut self, at: (usize, usize)) {
        if self.live_home.is_none() {
            self.home = false;
            self.dialog = Dialog::None;
            self.toast = None;
            self.enlarge_code = false;
            self.scene_probe = None;
            self.ctx.memory_mut(|m| m.close_popup());
        }
        let changed = self.live_home != Some(at);
        self.live_home = Some(at);
        if self.home || self.dialog != Dialog::None {
            return;
        }
        // The reading thread retains the book, history and window handles.
        // Borrowing an image of the page lets the restored workspace stay
        // current without cloning an entire novel or running OCR again.
        let Ok(lock) = self.live.try_lock() else {
            self.ctx.request_repaint();
            return;
        };
        let Some(l) = lock.as_ref() else {
            return;
        };
        if !changed
            && !self.doc.source.is_empty()
            && l.index == self.index
            && l.page.start == self.page.start
            && l.page.end == self.page.end
            && self.doc.lines.len() == l.doc.lines.len()
            && self.doc.holes == l.doc.holes
            && self
                .doc
                .lines
                .iter()
                .zip(&l.doc.lines)
                .all(|(a, b)| a.ink == b.ink && a.tune == b.tune)
        {
            return;
        }
        self.doc = l.doc.clone();
        self.page = l.page.clone();
        self.index = l.index;
        let options = l.options;
        drop(lock);
        self.config.reading = options;
        self.mode = Mode::Replace;
        self.dirty = false;
        self.select_line(self.index);
        let image =
            reader::render_with_quality(&self.doc, &self.page, Mode::Replace, options.quality);
        self.view.load(&self.ctx, image);
    }
    pub(crate) fn waiting_for_target(&self) -> bool {
        self.tray.status() == desktop::Status::Waiting
    }
    pub(crate) fn live_command(&mut self, action: Action) {
        self.return_to_target();
        (self.keys.poster())(action);
    }
    pub(crate) fn reclaim_reader(&mut self) {
        if self.live_home.is_some() {
            self.finish_reader(false);
        }
    }
    pub(crate) fn background(&mut self) {
        if self.dialog == Dialog::Settings {
            self.autosave_preferences(true);
        }
        self.scene_probe = None;
        desktop::hide_editor(self.hwnd);
        self.ctx.memory_mut(|m| m.close_popup());
    }
    pub(crate) fn return_to_target(&mut self) {
        let owner = self.live.lock().unwrap().as_ref().and_then(|l| l.anchor);
        desktop::park_editor(self.hwnd);
        if let Some(anchor) = owner.filter(|a| a.alive()) {
            anchor.activate();
        }
    }
    fn show_home(&mut self) {
        let session = self
            .live
            .lock()
            .unwrap()
            .as_ref()
            .map(|l| (l.reader.offset, l.reader.text.len()));
        if let Some(at) = session {
            self.live_home = Some(at);
            self.dialog = Dialog::None;
            self.home = true;
            desktop::restore(self.hwnd);
            self.ctx.request_repaint();
            return;
        }
        if self.view.pocket.is_some() {
            self.reader_closed = true;
        }
        self.after_free = None;
        self.after_import = None;
        self.return_to_reading = false;
        self.reopen_on_cancel = false;
        self.scene_probe = None;
        self.resume_after = false;
        self.quiet = false;
        self.create_scene = false;
        self.cancel_capture.store(true, Ordering::Release);
        self.reveal.store(true, Ordering::Release);
        if self.busy {
            self.cancel.store(true, Ordering::Release);
        }
        self.scan_bar = None;
        self.enlarge_code = false;
        if self.view.pocket.is_some() {
            ui::pocket::leave(self);
        }
        if self.dialog == Dialog::Settings {
            self.settings_done(true);
        }
        self.finish_reader(false);
        self.dialog = Dialog::None;
        self.home = true;
        self.toast = None;
        self.ctx.memory_mut(|m| m.close_popup());
        self.tray.set(desktop::Status::Ready);
        if !self.boss.load(Ordering::Acquire) {
            desktop::restore(self.hwnd);
            self.ctx.request_repaint();
        }
    }
    fn dispatch_after_import(&mut self, escape: bool) {
        let Some((action, start, window)) = self.after_import else {
            return;
        };
        let current =
            unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() } as isize;
        if escape
            || window != current
            || self.hidden()
            || self.boss.load(Ordering::Acquire)
            || self.cancel_capture.load(Ordering::Acquire)
            || start.elapsed() > Duration::from_secs(3)
        {
            self.after_import = None;
        } else if !self.book_loading && !self.busy {
            self.after_import = None;
            self.action(action);
        }
    }
    pub fn action(&mut self, a: Action) {
        if a == Action::ShowReader {
            desktop::restore(self.hwnd);
            self.ctx.request_repaint();
            return;
        }
        if a == Action::CloseReader {
            self.scene_probe = None;
            if self.live.lock().unwrap().is_some() {
                self.finish_reader(false);
                self.reader_closed = true;
                self.after_free = None;
                self.return_to_reading = false;
                desktop::hide_editor(self.hwnd);
            }
            return;
        }
        if a == Action::Home {
            self.show_home();
            return;
        }
        let a = if a == Action::Scene
            && self.dialog == Dialog::None
            && !self.home
            && self.target.is_some()
            && self.config.shortcuts[12].is_empty()
            && !self.hidden()
        {
            // A delayed WM_HOTKEY may be delivered just after focus moved.
            // Never fall through from a bound workspace into the scene picker.
            Action::Reattach
        } else {
            a
        };
        if a == Action::Resample {
            if self.plain_active && !self.busy && !self.capturing {
                let live = self
                    .live
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|l| l.plain_active && !l.boss);
                if live {
                    self.finish_reader(false);
                    self.resume_after = true;
                    self.sampling = true;
                    self.capture_target(None, false);
                } else if self.dialog == Dialog::None && !self.hidden() {
                    self.sample_plain();
                }
            }
            return;
        }
        if a == Action::Remember {
            self.remember_live();
            return;
        }
        if a == Action::AutoScene {
            self.probe_scene();
            return;
        }
        self.scene_probe = None;
        if self.view.pocket.is_some()
            && matches!(
                a,
                Action::Select | Action::Start | Action::Scene | Action::Reattach
            )
        {
            if !self.busy && !self.capturing {
                // Complete the native resize and topmost change first. Winit
                // can otherwise show the window again after SW_HIDE.
                ui::pocket::leave(self);
                self.after_free = Some(a);
            }
            return;
        }
        if self.view.pocket.is_some() && ui::pocket::action(self, a) {
            return;
        }
        if matches!(a, Action::Exit | Action::Edit) {
            self.after_free = None;
            self.after_import = None;
            if self.capturing {
                self.cancel_capture.store(true, Ordering::Release);
            }
            self.stop();
            if a == Action::Exit {
                self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            return;
        }
        if self.book_loading {
            if matches!(
                a,
                Action::Select | Action::Scene | Action::Direct | Action::Start
            ) && !self.hidden()
                && !self.boss.load(Ordering::Acquire)
            {
                let window =
                    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() }
                        as isize;
                self.cancel_capture.store(false, Ordering::Release);
                self.after_import = Some((a, Instant::now(), window));
            }
            return;
        }
        if self.dialog == Dialog::Settings
            && matches!(
                a,
                Action::Select | Action::Scene | Action::Direct | Action::Start | Action::Library
            )
        {
            self.settings_done(true);
            self.return_to_reading = false;
        }
        if !self.busy
            && !self.capturing
            && matches!(
                self.dialog,
                Dialog::Library
                    | Dialog::Diagnostics
                    | Dialog::Scenes
                    | Dialog::Fonts
                    | Dialog::About
                    | Dialog::Sources
            )
            && matches!(
                a,
                Action::Toggle
                    | Action::Select
                    | Action::Start
                    | Action::Scene
                    | Action::Library
                    | Action::Settings
                    | Action::Refresh
                    | Action::Direct
                    | Action::Reattach
            )
        {
            self.dialog = Dialog::None;
        }
        if !self.busy
            && !self.capturing
            && self.dialog == Dialog::None
            && matches!(
                a,
                Action::Scene
                    | Action::Library
                    | Action::Settings
                    | Action::Refresh
                    | Action::Contents
                    | Action::Find
            )
        {
            let was_reading = self.hidden();
            self.return_to_reading = matches!(
                a,
                Action::Contents | Action::Library | Action::Find | Action::Settings
            ) && self
                .live
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|l| !l.boss && !l.waiting_for_place);
            if a != Action::Scene {
                self.finish_reader(a != Action::Refresh || !was_reading)
            }
            match a {
                Action::Scene => {
                    self.restore_scene(self.scene_for_active_app(), self.config.restore_direct)
                }
                Action::Library => {
                    self.show_shelf_body();
                    self.dialog = Dialog::Library;
                }
                Action::Contents => self.show_toc(),
                Action::Find => self.find_book(),
                Action::Settings => self.settings(),
                Action::Refresh if self.target.is_some() => {
                    self.resume_after = was_reading;
                    self.capture(true)
                }
                _ => {}
            }
            return;
        }
        if self.dialog != Dialog::None || self.capturing {
            return;
        }
        if self.busy {
            return;
        }
        match a {
            Action::Select => {
                self.reopen_on_cancel = self.live.lock().unwrap().as_ref().is_some_and(|l| {
                    !l.boss && !l.waiting_for_place && !l.paused && l.editing.is_none()
                });
                self.finish_reader(false);
                self.capture(false)
            }
            Action::Start | Action::Toggle => self.start(),
            Action::Reattach => self.reattach(),
            Action::PrevChapter | Action::NextChapter => {
                self.change_chapter(a == Action::NextChapter);
            }
            Action::Direct => self.begin_reading(true),
            Action::Wheel => {
                self.config.reading.wheel = !self.config.reading.wheel;
                self.config.save();
                self.ctx.request_repaint();
            }
            Action::Next | Action::Previous => {
                if self.config.reading.turn(
                    a == Action::Next,
                    &mut self.reader,
                    &self.doc,
                    self.index,
                    &self.page,
                ) {
                    self.mode = Mode::Replace;
                    self.refresh();
                    self.save()
                }
            }
            Action::Compare => {
                self.mode = if self.mode == Mode::Source {
                    Mode::Replace
                } else {
                    Mode::Source
                };
                self.refresh()
            }
            _ => {}
        }
    }
    fn resume_sample(&mut self, message: Option<&str>) {
        self.end_capture(false);
        // A cancelled picker leaves the taskbar owner hidden AND iconic.
        // Restore the minimized owner before asking the reader to take over.
        desktop::park_editor(self.hwnd);
        self.start();
        if let Some(l) = self.live.lock().unwrap().as_ref() {
            if let Some(text) = message {
                l.view.sample_notice(text.to_string());
            }
        } else if !self.boss.load(Ordering::Acquire) {
            desktop::restore(self.hwnd);
        }
    }

    fn end_capture(&mut self, lost: bool) {
        self.inline_scan = false;
        self.scan_bar = None;
        if self.capturing || !self.busy {
            let _ = self.jobs.send(Job::Release);
        }
        self.sampling = false;
        self.next_plain = false;
        self.pending_regions.clear();
        self.quiet = false;
        self.create_scene = false;
        self.direct_on_capture = false;
        self.reopen_on_cancel = false;
        self.resume_after = false;
        self.scene_probe = None;
        self.capturing = false;
        self.rebind = false;
        self.pending_scene = None;
        self.pending_scan = None;
        self.busy = false;
        if self.boss.load(Ordering::Acquire) {
            self.tray.set(desktop::Status::Hidden);
        } else if !self.hidden() {
            self.tray.set(if lost {
                desktop::Status::Waiting
            } else {
                desktop::Status::Ready
            });
        }
    }

    fn receive(&mut self, e: Event) {
        if self.boss.load(Ordering::Acquire)
            && matches!(
                e,
                Event::Captured(..)
                    | Event::Regions(..)
                    | Event::Sampled(..)
                    | Event::Document(..)
                    | Event::Error(..)
                    | Event::Cancelled
                    | Event::Updated(..)
            )
        {
            self.end_capture(false);
            return;
        }
        // A deliberate taskbar/launcher return cancels automatic presentation.
        if self.quiet && self.reveal.load(Ordering::Acquire) {
            self.scan_bar = None;
            self.quiet = false;
            self.resume_after = false;
            self.scene_probe = None;
        }
        match e {
            Event::CaptureTest(token, outcome) => {
                if self.dialog == Dialog::Settings
                    && Arc::ptr_eq(&token, &self.test_cancel)
                    && !token.load(Ordering::Acquire)
                {
                    self.capture_test = Some(outcome)
                }
            }
            Event::InstalledFonts(count, errors) => {
                self.adding_fonts = false;
                if count > 0 {
                    self.view.show_imports();
                    self.notify(format!("已添加 {count} 个字体文件，正在更新索引"), false);
                }
                if let Some(first) = errors.first() {
                    self.notify(
                        format!("已添加 {count} 个，{} 个未添加。{first}", errors.len()),
                        true,
                    )
                }
            }
            Event::Books(result) => self.imported(*result),
            Event::Archived(id, result) => {
                if self.scan.as_ref().is_some_and(|scan| scan.id == id) {
                    self.exporting = false;
                    match result {
                        Ok(path) => {
                            self.archive = Some(path);
                            self.note("已保存诊断包 · 点击「诊断」查看文件", false)
                        }
                        Err(error) => {
                            self.archive_error = Some(error.clone());
                            self.note(format!("保存诊断包失败 · {error}"), true)
                        }
                    }
                }
            }
            Event::Home => self.show_home(),
            Event::Launcher => {
                self.scene_probe = None;
                if self.live.lock().unwrap().is_some() {
                    self.finish_reader(true);
                }
                self.scan_bar = None;
                self.after_free = None;
                if self.view.pocket.is_some() {
                    ui::pocket::leave(self);
                    self.home = true;
                }
            }
            Event::ReaderPreferences => {
                let reading = self.live.lock().unwrap().as_ref().map(|l| {
                    (
                        l.options,
                        l.hover_only,
                        l.type_controls.as_ref().map(|c| c.style.clone()),
                    )
                });
                if let Some((options, hover_only, style)) = reading
                    && ((options, hover_only) != (self.config.reading, self.config.hover_only)
                        || style.as_ref().is_some_and(|s| s != &self.config.plain))
                {
                    if let Some(style) = style {
                        self.config.plain = style;
                    }
                    self.config.reading = options;
                    self.config.hover_only = hover_only;
                    // During a live session the reader, not the editor, owns the bookmark.
                    self.config.save();
                }
            }
            Event::Key(a) => self.action(a),
            Event::FollowedRefresh(area, blocked) => {
                if blocked {
                    self.stop();
                    self.notify("选区已部分滚出或位置不确定，请恢复完整画面后再识别。", true)
                } else {
                    if let (Some(target), Some(area)) = (&mut self.target, area) {
                        target.rect = area
                    }
                    self.action(Action::Refresh)
                }
            }
            Event::SceneChecked(tag, target, image) => {
                self.resume_verified_scene(tag, target, image)
            }
            Event::Suggested(needed) => self.suggested = needed,
            Event::Progress(i, n) => {
                self.progress = (i, n);
                if let Some(bar) = &self.scan_bar {
                    bar.update(i, n);
                }
            }
            Event::Cancelled | Event::Captured(None, _) if self.sampling && self.resume_after => {
                self.resume_sample(Some("已保留原样式"));
            }
            Event::Error(_) if self.sampling && self.resume_after => {
                self.resume_sample(Some("未采到文字 · 已保留原样式"));
            }
            Event::Cancelled => {
                self.end_capture(false);
                self.note("已取消识别", false);
            }
            Event::Error(e) if self.sampling && self.view.pocket.is_some() => {
                self.end_capture(false);
                desktop::restore(self.hwnd);
                ui::pocket::sample_error(self, e);
            }
            Event::Error(e) => {
                let background = self.quiet;
                if self.pending_scene.is_some() && !background {
                    self.scene_notice = e.clone();
                    self.dialog = Dialog::Scenes;
                }
                self.end_capture(background);
                if background {
                    desktop::park_editor(self.hwnd)
                } else {
                    self.stop();
                    self.notify(&e, true);
                }
                self.note(e, true)
            }
            Event::Sampled(style, score) if self.sampling && self.view.pocket.is_some() => {
                self.end_capture(false);
                self.free_sample = Some((style.clone(), score));
                ui::pocket::apply_sample(self, style);
            }
            Event::Sampled(mut style, score) => {
                if !self.sampling || !self.plain_active {
                    self.end_capture(false);
                    return;
                }
                let resume = self.resume_after;
                self.end_capture(false);
                style.align = self.config.plain.align.clone();
                style.inset = self.config.plain.inset;
                self.plain_sample = Some((style.clone(), score));
                self.config.plain = style;
                self.restyle_plain();
                if resume {
                    self.resume_sample(None);
                } else {
                    self.notify(
                        format!("采样匹配度  {}", ui::score_label(Some(score))),
                        false,
                    );
                }
            }
            Event::Regions(mut doc, boxes, target) => {
                if self.pending_scene.is_none() {
                    doc.holes.clone_from(&self.doc.holes);
                    doc.restore_icon_groups(&self.doc.icon_groups, 1., 1.);
                }
                self.pending_regions = boxes;
                self.receive(Event::Document(doc, target, false, 0));
            }
            Event::Captured(result, reuse) => {
                self.capturing = false;
                if let Some((t, img)) = result {
                    self.reopen_on_cancel = false;
                    let inline = !reuse
                        && !self.sampling
                        && !self.next_plain
                        && self.pending_scene.is_none()
                        && !self.create_scene
                        && !self.reveal.load(Ordering::Acquire);
                    self.inline_scan = inline;
                    if inline {
                        self.quiet = true;
                    }
                    if self.quiet {
                        desktop::park_editor(self.hwnd);
                        self.tray.set(desktop::Status::Measuring);
                    } else {
                        self.dialog = Dialog::None;
                        desktop::restore(self.hwnd);
                        if self.view.pocket.is_none() {
                            self.scan_preview = Some(ui::preview_texture(&self.ctx, &img));
                        }
                        self.tray.set(desktop::Status::Measuring);
                        self.ctx.request_repaint();
                    }
                    if self.sampling {
                        self.submit(Job::Sample(img, self.config.deep));
                        return;
                    }
                    self.kind = "屏幕".into();
                    if self.next_plain {
                        if let Some(style) =
                            self.pending_scene.as_ref().and_then(|s| s.plain.as_ref())
                        {
                            self.config.plain = style.clone();
                        }
                        let doc = chameleon::plain::document(img, &self.config.plain);
                        self.receive(Event::Document(Box::new(doc), Some(t), false, 0));
                        return;
                    }
                    let boxes = self
                        .pending_scene
                        .as_ref()
                        .map(|s| s.fitted_regions(Rect::image(&img)))
                        .unwrap_or_else(|| {
                            if reuse {
                                self.view.committed_regions().to_vec()
                            } else {
                                Vec::new()
                            }
                        });
                    if !boxes.is_empty() {
                        self.submit(Job::Regions(img, boxes, self.config.deep, Some(t)));
                        return;
                    }
                    self.submit(Job::Analyze(img, self.config.deep, Some(t), reuse));
                    if inline && self.busy && self.hwnd != 0 {
                        self.scan_bar = desktop::ScanProgress::new(
                            t.rect,
                            t.owner,
                            self.cancel.clone(),
                            self.boss.clone(),
                        )
                        .ok();
                    }
                    if !self.busy {
                        self.end_capture(true);
                    }
                } else {
                    let back = self.return_if_cancelled.load(Ordering::Acquire)
                        || self.reveal.load(Ordering::Acquire);
                    let reopen = self.reopen_on_cancel
                        && !back
                        && self.target.is_some_and(|t| {
                            t.owner.is_none_or(|o| o.point(t.rect, true).is_some())
                        });
                    let create = self.create_scene;
                    self.end_capture(false);
                    if create {
                        self.scene_dialog();
                    }
                    if back {
                        desktop::restore(self.hwnd)
                    } else {
                        desktop::park_editor(self.hwnd);
                        if reopen {
                            self.quiet = true;
                            self.start();
                            self.quiet = false;
                        }
                    }
                }
            }
            Event::Document(mut doc, target, reuse, reused) => {
                let inline = std::mem::take(&mut self.inline_scan);
                if inline && self.cancel.load(Ordering::Acquire) {
                    self.end_capture(false);
                    return;
                }
                let review = inline && !self.resume_after && !self.direct_on_capture && self.quiet;
                if inline
                    && !review
                    && self.quiet
                    && !self.direct_on_capture
                    && !doc.lines.iter().any(|l| l.tune.enabled)
                {
                    // Leave the previous editable selection intact on a miss.
                    let mut bar = self.scan_bar.take();
                    self.end_capture(true);
                    if let Some(bar) = bar.as_mut() {
                        bar.fail();
                    }
                    self.scan_bar = bar;
                    self.note("未识别到正文，请重新框选", false);
                    return;
                }
                self.scan_bar = None;
                if let Some((s, _)) = &mut self.pending_scan {
                    s.reused = reused;
                }
                let plain = std::mem::take(&mut self.next_plain);
                let mut focus = 0;
                if reuse {
                    // Preserve the active reading slot when only text or
                    // font candidates changed. Never switch a single-row
                    // reader to an unrelated control without first previewing.
                    if let Some(active) = self.doc.lines.get(self.index) {
                        let best = doc
                            .lines
                            .iter()
                            .enumerate()
                            .filter_map(|(j, line)| {
                                let hit = line.ink.intersect(active.ink).area();
                                let size = line.ink.area().min(active.ink.area()).max(1);
                                (hit * 2 > size).then_some((hit, j))
                            })
                            .max();
                        if let Some((_, j)) = best {
                            focus = j;
                            if self.config.reading.step == Step::Single
                                && !doc.lines[j].tune.enabled
                            {
                                self.resume_after = false
                            }
                        } else if self.config.reading.step == Step::Single {
                            self.resume_after = false
                        }
                    }
                    doc.holes = self.doc.holes.clone();
                    doc.restore_icon_groups(&self.doc.icon_groups, 1., 1.);
                    for l in &mut doc.lines {
                        if let Some(p) = self.doc.lines.iter().find(|o| {
                            o.text() == l.text()
                                && o.ink.intersect(l.ink).area() as f64
                                    > 0.65 * o.ink.area().max(l.ink.area()) as f64
                        }) {
                            let safe = l.review.reason.is_none()
                                || (p.ink == l.ink
                                    && p.review.reason == l.review.reason
                                    && p.fit.exact <= l.fit.exact + 0.005);
                            let was_automatic = p.review.reason.is_some() && !p.tune.enabled;
                            let automatic = l.tune.enabled;
                            l.tune = p.tune.clone();
                            l.tune.enabled = if was_automatic {
                                automatic
                            } else {
                                l.tune.enabled && safe
                            };
                        }
                    }
                }
                if !reuse && self.pending_scene.is_none() {
                    self.active_scene = None;
                }
                let mut scene_note = None;
                if let Some(mut scene) = self.pending_scene.take() {
                    let (hits, matched_focus) = if plain {
                        (scene.rows.len().max(1), Some(0))
                    } else {
                        scene.apply(&mut doc)
                    };
                    if hits == 0 {
                        // Do not consume a scene, replace its binding or start
                        // reading when a suggested area no longer matches.
                        self.resume_after = false;
                        self.rebind = false;
                        self.busy = false;
                        self.pending_scan = None;
                        if !self.quiet {
                            self.dialog = Dialog::Scenes;
                        }
                        self.scene_notice = if doc.lines.is_empty() {
                            "这个位置没有文字。请重新定位到包含正文的区域。".into()
                        } else {
                            "没有对上保存时的行。请重新定位，或框选新区后更新场景。".into()
                        };
                        self.note(self.scene_notice.clone(), true);
                        self.end_capture(true);
                        return;
                    }
                    let step = scene.step.unwrap_or(self.config.reading.step);
                    let missing = step == Step::Single
                        && scene.focus_row.is_some()
                        && matched_focus.is_none_or(|j| {
                            !doc.lines[j].tune.enabled || doc.lines[j].tune.literal.is_some()
                        });
                    if hits * 2 < scene.rows.len() || missing {
                        self.resume_after = false
                    }
                    focus = matched_focus.unwrap_or(0);
                    let mut result = if self.suggested {
                        "已确认位置"
                    } else {
                        "已恢复"
                    };
                    if self.rebind
                        && let Some(target) = target
                    {
                        match Scene::save(&scene.name, target, &doc) {
                            Ok(mut updated) => {
                                updated.plain = scene.plain.clone();
                                updated.regions = self.pending_regions.clone();
                                updated.uses = scene.uses;
                                updated.auto_mount =
                                    scene.auto_mount && updated.place.window_bound();
                                updated.step = scene.step;
                                updated.focus_row = matched_focus;
                                updated.preview(
                                    &doc,
                                    &self.reader,
                                    focus,
                                    Reading {
                                        step,
                                        ..self.config.reading
                                    },
                                    target.owner,
                                );
                                scene = updated;
                                result = "已更新位置";
                            }
                            Err(e) => {
                                self.rebind = false;
                                self.busy = false;
                                self.pending_scan = None;
                                self.resume_after = false;
                                self.dialog = Dialog::Scenes;
                                self.scene_notice = e.to_string();
                                return;
                            }
                        }
                    }
                    self.config.reading.step = step;
                    scene_note = Some(if missing {
                        "选中的单行已变化，请在右侧重新选一行。".into()
                    } else {
                        format!("{result}「{}」 · 匹配 {hits} 行设置", scene.name)
                    });
                    scene.uses = scene.uses.saturating_add(1);
                    if std::mem::take(&mut self.rebind) {
                        let old = self.config.scenes.iter().position(|s| s.name == scene.name);
                        if !self.commit_scene(scene, old) {
                            scene_note = Some(self.scene_notice.clone());
                        }
                    } else {
                        self.active_scene = Some(scene.name.clone());
                        self.config.scenes.retain(|s| s.name != scene.name);
                        self.config.scenes.insert(0, scene);
                        self.save();
                    }
                }

                self.refill = Default::default();
                self.doc = *doc;
                self.reader.reset_history();
                self.plain_active = plain;
                self.home = false;
                if plain {
                    self.kind = "旧版场景".into();
                    self.scan = None;
                    self.pending_scan = None;
                    self.archive = None;
                }
                self.dialog = Dialog::None;
                self.target = target;
                self.resume_clip = None;
                self.select_line(focus);
                self.busy = false;
                self.view.reset();
                self.view
                    .commit_regions(std::mem::take(&mut self.pending_regions));
                self.view.frames_hidden = plain;
                self.view.scroll_row = true;
                self.change();
                let direct = std::mem::take(&mut self.direct_on_capture) && !plain;
                let run = std::mem::take(&mut self.resume_after)
                    && (self.doc.lines.iter().any(|l| l.tune.enabled)
                        || direct && !self.doc.lines.is_empty());
                if run && self.quiet {
                    self.page = self
                        .config
                        .reading
                        .page(&self.reader, &self.doc, self.index);
                    self.dirty = false;
                } else {
                    self.refresh()
                }
                self.scanned();
                if let Some(note) = scene_note {
                    if !self.quiet {
                        self.notify(note.clone(), false);
                    }
                    self.note(note, false)
                }
                if review {
                    self.quiet = false;
                    desktop::restore(self.hwnd);
                    self.tray.set(desktop::Status::Ready);
                }
                if std::mem::take(&mut self.create_scene) {
                    self.scene_dialog();
                }
                if run && !self.boss.load(Ordering::Acquire) {
                    self.begin_reading(direct);
                }
                if self.quiet && !self.hidden() {
                    self.tray.set(desktop::Status::Waiting);
                    if !self.doc.lines.iter().any(|l| l.tune.enabled) {
                        self.note("未识别到可阅读的正文", false);
                    }
                    self.dirty = true;
                }
                self.quiet = false;
                self.scene_probe = None;
            }
            Event::Updated(doc, i) => {
                self.view.clear_history();

                self.refill = Default::default();
                self.doc = *doc;
                self.select_line(i);
                self.busy = false;
                self.change();
                self.refresh();
                self.scanned()
            }
        }
    }
}
impl eframe::App for Editor {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        if self.dark {
            [0.0941, 0.106, 0.1294, 1.]
        } else {
            [1., 1., 1., 1.]
        }
    }
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.update_view(ctx);
    }
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.live_home = None;
        self.catalog.shutdown();
        self.test_cancel.store(true, Ordering::Release);
        self.cancel_capture.store(true, Ordering::Release);
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(mut l) = self.live.lock().unwrap().take() {
            l.cancel_rebuild();
            self.reader = l.reader;
            self.config.reading = l.options;
            self.config.hover_only = l.hover_only;
        }
        self.save();
    }
}
impl Editor {
    pub(crate) fn update_view(&mut self, ctx: &egui::Context) {
        self.poll_catalog();
        if self.catalog.polling() && self.dialog == Dialog::Sources {
            ctx.request_repaint_after(Duration::from_millis(60));
        }
        self.keys.poll_scope();
        self.keys.set_free_reading(
            self.view.pocket.is_some()
                && !self.reader_closed
                && !self.capturing
                && !self.boss.load(Ordering::Acquire),
        );
        if self.view.pocket.is_some()
            && !self.exiting.load(Ordering::Acquire)
            && ctx.input(|i| i.viewport().close_requested())
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ui::pocket::dismiss(self);
            return;
        }
        chameleon::font_index::check_for_updates();
        while self.keys.poll().is_some() {}
        if !self.view.recording_shortcut && !self.keys.failed().is_empty() {
            if self.retry_keys.elapsed() > Duration::from_secs(6) {
                self.retry_keys = Instant::now();
                self.keys.retry_failed();
            }
            if self.keys.retry_pending() {
                ctx.request_repaint_after(Duration::from_millis(120));
            } else {
                self.view.unavailable_keys = self.keys.failed().to_vec();
                ctx.request_repaint_after(Duration::from_secs(7));
            }
        }
        let from_free = self.after_free.is_some();
        while let Ok(e) = self.rx.try_recv() {
            self.receive(e)
        }
        if self.after_free.is_some() && !from_free {
            ctx.request_repaint();
            return;
        }
        if let Some(a) = self.after_free.take()
            && !self.boss.load(Ordering::Acquire)
            && !self.capturing
            && !ctx.input(|i| i.key_pressed(egui::Key::Escape))
        {
            self.action(a);
        }
        if self.after_import.is_some() {
            self.dispatch_after_import(ctx.input(|i| i.key_pressed(egui::Key::Escape)));
        }
        if !self.busy
            && self.scan_preview.take().is_some()
            && !self.hidden()
            && !self.boss.load(Ordering::Acquire)
        {
            self.tray.set(desktop::Status::Ready);
        }
        if self.capturing {
            if !self.reveal.load(Ordering::Acquire) && desktop::editor_open(self.hwnd) {
                desktop::hide_editor(self.hwnd);
            }
            return;
        }
        if self.quiet && self.busy && !desktop::editor_open(self.hwnd) {
            return;
        }
        if self.boss.load(Ordering::Acquire) {
            // The hotkey thread can run while winit is changing levels.
            // A stale visibility update must never unhide an active boss key.
            if desktop::editor_open(self.hwnd) {
                desktop::hide_editor(self.hwnd);
            }
            return;
        }
        let position = match self.live.try_lock() {
            Ok(guard) => guard
                .as_ref()
                .map(|l| (l.reader.offset, l.reader.text.len())),
            Err(_) => {
                ctx.request_repaint_after(Duration::from_millis(20));
                return;
            }
        };
        if let Some(at) = position {
            if !desktop::editor_open(self.hwnd) {
                return;
            }
            self.show_live_workspace(at);
        } else {
            self.live_home = None;
            self.tray.set_resumable(
                self.target.is_some() && self.doc.lines.iter().any(|l| l.tune.enabled),
            );
        }
        if self.reader_closed && desktop::minimized(self.hwnd) {
            return;
        }
        let theme = if self.dialog == Dialog::Settings {
            self.draft.theme
        } else {
            self.config.theme
        };
        if self.observed_theme != theme
            || self.scan_preview.is_none() && self.checked_theme.elapsed() >= Duration::from_secs(2)
            || self.dirty && !self.home
        {
            self.checked_theme = Instant::now();
            self.observed_theme = theme;
            let dark = theme.dark();
            if self.dark != dark {
                self.dark = dark;
                ui::apply_theme(ctx, dark);
                desktop::privacy::frame(self.hwnd, dark);
            }
        }
        if theme == Theme::System && desktop::editor_open(self.hwnd) {
            ctx.request_repaint_after(Duration::from_secs(2));
        }
        if self.view.pocket.is_some() {
            ui::pocket::draw(self, ctx);
            return;
        }
        if self.dirty && !self.home && self.live_home.is_none() {
            self.refresh()
        }
        if self.live_home.is_none()
            && matches!(
                self.dialog,
                Dialog::None
                    | Dialog::Library
                    | Dialog::Scenes
                    | Dialog::Fonts
                    | Dialog::Sources
                    | Dialog::Diagnostics
            )
        {
            let (books, images): (Vec<_>, Vec<_>) = ctx
                .input(|i| i.raw.dropped_files.clone())
                .into_iter()
                .filter_map(|f| f.path)
                .partition(|p| is_book(p));
            self.open_books(books);
            let (fonts, images): (Vec<_>, Vec<_>) =
                images.into_iter().partition(|p| font_import::supported(p));
            if !fonts.is_empty() {
                if self.dialog == Dialog::Fonts {
                    self.add_fonts(fonts)
                } else {
                    self.notify("请在「字体库」中拖入字体文件。", false)
                }
            }
            if let Some(image) = images.into_iter().next() {
                self.open_path(image)
            }
        }
        ui::show(self, ctx);
        if self.dirty && !self.home && self.live_home.is_none() {
            ctx.request_repaint()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event as Input, Modifiers, PointerButton, RawInput, pos2, vec2};
    fn frame(app: &mut Editor, events: Vec<Input>) {
        let raw = RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(1210., 830.),
            )),
            events,
            ..Default::default()
        };
        let ctx = app.ctx.clone();
        let _ = ctx.run(raw, |ctx| {
            if app.dirty {
                app.refresh()
            }
            ui::show(app, ctx)
        });
    }
    fn click(app: &mut Editor, x: f32, y: f32) {
        click_button(app, x, y, PointerButton::Primary)
    }
    fn click_button(app: &mut Editor, x: f32, y: f32, button: PointerButton) {
        let pos = pos2(x, y);
        frame(app, vec![Input::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(
                app,
                vec![Input::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: Modifiers::NONE,
                }],
            );
        }
        frame(app, vec![]);
    }
    fn drag(app: &mut Editor, from: egui::Pos2, to: egui::Pos2) {
        frame(app, vec![Input::PointerMoved(from)]);
        frame(
            app,
            vec![Input::PointerButton {
                pos: from,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            }],
        );
        frame(app, vec![Input::PointerMoved(from.lerp(to, 0.5))]);
        frame(app, vec![Input::PointerMoved(to)]);
        frame(
            app,
            vec![Input::PointerButton {
                pos: to,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }],
        );
        frame(app, vec![]);
    }
    fn undo(app: &mut Editor, redo: bool) {
        let ctx = app.ctx.clone();
        let _ = ctx.run(
            RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(1210., 830.),
                )),
                modifiers: Modifiers::COMMAND,
                events: vec![Input::Key {
                    key: if redo { egui::Key::Y } else { egui::Key::Z },
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::COMMAND,
                }],
                ..Default::default()
            },
            |ctx| ui::show(app, ctx),
        );
        frame(app, vec![]);
    }
    #[test]
    fn icon_groups_and_scored_rows_keep_text_between_icons() {
        let cfg = Settings {
            shortcuts: Default::default(),
            ..Settings::default()
        };
        let mut w = Editor::construct(egui::Context::default(), 0, None, cfg).unwrap();
        wait_job(&mut w);
        check_workspace(&mut w);
        w.open_path("tests/inline-detail/icons.png".into());
        wait_job(&mut w);
        let (sheet, scale) = w.view.last_bounds.unwrap();
        let row = w
            .doc
            .lines
            .iter()
            .find(|l| l.icons.len() == 2)
            .expect("inline icons");
        let (first, last) = (row.icons[0].rect, row.icons[1].rect);
        let pos = |b: Rect| sheet.min + vec2(b.center().0 as f32, b.center().1 as f32) * scale;
        drag(&mut w, pos(first), pos(last));
        let group = first.union(last);
        assert_eq!(w.view.block, Some(group));
        let Some((x, y)) = w.view.pin_button.map(|a| (a.center().x, a.center().y)) else {
            panic!("missing icon controls")
        };
        click(&mut w, x, y);
        assert_eq!(w.doc.icon_groups, vec![vec![first, last]]);
        assert!(w.doc.holes.is_empty());
        let out = reader::render(&w.doc, &w.page, Mode::Replace);
        let changed = |b: Rect| {
            (b.x..b.right()).any(|x| {
                (b.y..b.bottom()).any(|y| {
                    out.get_pixel(x as _, y as _) != w.doc.source.get_pixel(x as _, y as _)
                })
            })
        };
        assert!(!changed(first) && !changed(last));
        assert!(changed(Rect::new(
            first.right(),
            group.y,
            last.x - first.right(),
            group.h
        )));
        let mut copy = w.doc.clone();
        copy.restore_icon_groups(&w.doc.icon_groups, 1., 1.);
        assert_eq!(copy.icon_bounds(last), group);
        copy.restore_icon_groups(&w.doc.icon_groups, 2., 2.);
        assert!(copy.icon_groups.is_empty());
        undo(&mut w, false);
        assert!(w.doc.icon_groups.is_empty());
        undo(&mut w, true);
        assert_eq!(w.doc.icon_bounds(first), group);
        click(&mut w, pos(last).x, pos(last).y);
        assert_eq!(w.view.block, Some(group));
        let order = w.doc.lines.iter().map(|l| l.ink).collect::<Vec<_>>();
        let sort = w.view.score_sort_button.unwrap().center();
        for n in [1, 2, 0] {
            click(&mut w, sort.x, sort.y);
            assert_eq!(w.view.score_order, n);
            assert_eq!(w.doc.lines.iter().map(|l| l.ink).collect::<Vec<_>>(), order);
        }
    }
    #[test]
    fn selected_two_characters_own_their_format_and_hotkeys() {
        let cfg = Settings {
            shortcuts: Default::default(),
            ..Settings::default()
        };
        let mut w = Editor::construct(egui::Context::default(), 0, None, cfg).unwrap();
        wait_job(&mut w);
        check_workspace(&mut w);
        let (sheet, scale) = w.view.last_bounds.unwrap();
        let at = |w: &Editor, i| {
            let b = reader::visible_span(&w.doc.lines[0], w.page.rows.first(), i, i + 1);
            sheet.min + vec2(b.center().0 as f32, b.center().1 as f32) * scale
        };
        let p = at(&w, 3);
        let q = at(&w, 4);
        drag(&mut w, p, q);
        assert_eq!(w.view.range, Some((3, 5)));
        for key in [egui::Key::B, egui::Key::U, egui::Key::J] {
            let ctx = w.ctx.clone();
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        vec2(1210., 830.),
                    )),
                    modifiers: Modifiers::COMMAND,
                    events: vec![Input::Key {
                        key,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::COMMAND,
                    }],
                    ..Default::default()
                },
                |ctx| ui::show(&mut w, ctx),
            );
            frame(&mut w, vec![]);
            assert!(w.dialog == Dialog::None);
        }
        let tune = &w.doc.lines[0].tune;
        assert_eq!(tune.cuts, [3, 5]);
        assert_eq!(tune.styles.len(), 1);
        assert_eq!(tune.styles[0].underline, Some(true));
        assert!(tune.styles[0].weight.is_some());
        w.view.end_selection();
        frame(&mut w, vec![]);
        let target = at(&w, 4);
        click(&mut w, target.x, target.y);
        assert_eq!(w.view.range, Some((3, 5)));
    }
    #[test]
    fn pocket_wheel_stays_in_sync_across_fast_scroll_hide_and_reversal() {
        let cfg = Settings {
            shortcuts: Default::default(),
            ..Settings::default()
        };
        let mut w = Editor::construct(egui::Context::default(), 0, None, cfg).unwrap();
        wait_job(&mut w);
        w.reader = Reader::new(&"一二三四五六七八九十".repeat(160), false);
        w.config.reading.step = Step::Single;

        let ctx = w.ctx.clone();
        ui::pocket::enter(&mut w);
        let tick = |w: &mut Editor, delta: f32, visible: bool| {
            let mut events = vec![if visible {
                Input::PointerMoved(pos2(65., 60.))
            } else {
                Input::PointerGone
            }];
            if delta != 0. {
                events.push(Input::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: vec2(0., delta),
                    modifiers: Modifiers::NONE,
                })
            }
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        vec2(489., 117.),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| ui::pocket::draw(w, ctx),
            );
            w.reader.offset
        };
        assert_eq!(tick(&mut w, -0.5, true), 0);
        let page = tick(&mut w, -0.5, true);
        assert!(page > 0);
        assert_eq!(tick(&mut w, -2., true), 2 * page);
        assert_eq!(tick(&mut w, 0., true), 3 * page);
        assert_eq!(tick(&mut w, 1., true), 2 * page);
        w.config.reading.reverse_wheel = true;
        assert_eq!(tick(&mut w, -1., true), page);
        w.config.hover_only = true;
        assert_eq!(tick(&mut w, 1., false), page);
        assert_eq!(tick(&mut w, -1., true), 0);
        ui::pocket::leave(&mut w);
        assert!(w.view.pocket.is_none());
    }
    #[test]
    fn shelf_classics_keep_chapter_selection_search_and_per_book_progress() {
        let mut w = Editor::construct(
            egui::Context::default(),
            0,
            None,
            Settings {
                shortcuts: Default::default(),
                ..Settings::default()
            },
        )
        .unwrap();
        wait_job(&mut w);
        w.open_builtin(workspace::SAMPLE);
        assert_eq!(w.chapters.len(), 100);
        let near_end = w.chapters[98].0;
        w.seek(near_end);
        assert!(w.change_chapter(true));
        assert!(!w.change_chapter(true));
        assert!(w.change_chapter(false));
        assert_eq!(w.reader.offset, near_end);
        w.toggle_mark(near_end);
        w.load_book(
            "test-only".into(),
            "校验样书".into(),
            include_str!("../assets/night.txt"),
        );
        assert!(w.marks().is_empty());
        assert_eq!(w.chapters.len(), 3);
        w.open_builtin(workspace::SAMPLE);
        assert_eq!(w.reader.offset, near_end);
        assert!(w.marks().contains(&near_end));
        w.lookup.query = "孙悟空".to_owned();
        w.find_book();
        for _ in 0..120 {
            frame(&mut w, vec![]);
            if w.lookup.complete() {
                break;
            }
        }
        assert!(w.lookup.complete() && w.lookup.len() > 10);
        assert!(w.cycle_match(true));
        assert!(w.reader.text[w.reader.offset..].starts_with(&['孙', '悟', '空']));
    }

    #[test]
    fn mini_wheel_and_buttons_share_page_boundaries() {
        let mut e = Editor::construct(
            egui::Context::default(),
            0,
            None,
            Settings {
                shortcuts: Default::default(),
                ..Settings::default()
            },
        )
        .unwrap();
        wait_job(&mut e);
        e.reader = Reader::new(
            "第一行\n第二行比较长\n第三行\n第四行\n第五行\n第六行\n第七行\n第八行\n第九行\n第十行\n第十一行\n第十二行\n第十三行\n第十四行\n第十五行\n第十六行",
            true,
        );
        e.config.reading.step = Step::Page;
        e.config.hover_only = false;
        let ctx = e.ctx.clone();
        ui::pocket::enter(&mut e);
        let tick = |e: &mut Editor| {
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        vec2(489., 117.),
                    )),
                    ..Default::default()
                },
                |ctx| ui::pocket::draw(e, ctx),
            );
        };
        tick(&mut e);
        assert!(ui::pocket::action(&mut e, Action::Next));
        let first_page = e.reader.offset;
        assert!(first_page > 0 && first_page < e.reader.text.len());
        tick(&mut e);
        assert!(ui::pocket::action(&mut e, Action::WheelDown));
        let second_page = e.reader.offset;
        assert!(second_page > first_page);
        tick(&mut e);
        assert!(ui::pocket::action(&mut e, Action::WheelUp));
        assert_eq!(e.reader.offset, first_page);
        tick(&mut e);
        e.action(Action::Next);
        assert_eq!(e.reader.offset, second_page);
        tick(&mut e);
        e.action(Action::WheelUp);
        assert_eq!(e.reader.offset, first_page);
        tick(&mut e);
        e.action(Action::WheelUp);
        assert_eq!(e.reader.offset, 0);
        ui::pocket::leave(&mut e);
    }
    #[test]
    fn canvas_grips_and_history() {
        let cfg = Settings {
            shortcuts: Default::default(),
            ..Settings::default()
        };
        let mut w = Editor::construct(egui::Context::default(), 0, None, cfg).unwrap();
        wait_job(&mut w);
        check_workspace(&mut w);
        let first = w.view.on_screen[0];
        click(&mut w, first.center().x, first.center().y);
        let edge = first.right_center() + vec2(3., 0.);
        drag(&mut w, edge, edge - vec2(56., 0.));
        let narrowed = w.doc.lines[0].tune.width;
        assert!(narrowed > 0 && narrowed < 310, "width {narrowed}");
        undo(&mut w, false);
        assert_eq!(w.doc.lines[0].tune.width, 0);
        undo(&mut w, true);
        assert_eq!(w.doc.lines[0].tune.width, narrowed);
        undo(&mut w, false);
        let (sheet, scale) = w.view.last_bounds.unwrap();
        drag(
            &mut w,
            sheet.min + vec2(42., 32.) * scale,
            sheet.min + vec2(102., 32.) * scale,
        );
        let (start, end) = w.view.range.unwrap();
        assert!(end - start >= 3);
        let interval = reader::visible_span(&w.doc.lines[0], w.page.rows.first(), start, end);
        let h = sheet.min
            + vec2(interval.right() as f32, interval.center().1 as f32) * scale
            + vec2(3., 0.);
        drag(&mut w, h, h + vec2(24., 0.));
        assert!(w.doc.lines[0].tune.segments[0].percent > 100);
        let before = w.page.rows[0].positions.clone();
        let bar = w.view.last_tool.unwrap();
        click(&mut w, bar.left() + 244., bar.center().y);
        assert!(w.doc.lines[0].tune.segments[0].transparent);
        assert_eq!(before, w.page.rows[0].positions);
        undo(&mut w, false);
        assert!(!w.doc.lines[0].tune.segments[0].transparent);
        let area = Rect::new(320, 128, 68, 22);
        w.selection = Some(None);
        w.making_hole = true;
        frame(&mut w, vec![]);
        drag(
            &mut w,
            sheet.min + vec2(area.x as f32, area.y as f32) * scale,
            sheet.min + vec2(area.right() as f32, area.bottom() as f32) * scale,
        );
        assert_eq!(w.doc.holes, vec![area]);
        let mid = sheet.min + vec2(340., 138.) * scale;
        drag(&mut w, mid, mid + vec2(15., -5.) * scale);
        assert_eq!(w.doc.holes, vec![area.shifted(15, -5)]);
        undo(&mut w, false);
        assert_eq!(w.doc.holes, vec![area]);
        undo(&mut w, false);
        assert!(w.doc.holes.is_empty());
    }
    fn check_workspace(app: &mut Editor) {
        assert!(app.view.rail_rect.is_some() && app.view.view_rect.is_some());
        assert_eq!(app.view.on_screen.len(), app.doc.lines.len());
        frame(app, vec![]);
    }
    fn wait_job(app: &mut Editor) {
        app.wait_for_books_and_ocr();
        assert!(!app.warning, "{}", app.message);
        frame(app, vec![]);
        frame(app, vec![]);
    }
    #[test]
    fn shelf_switch_epub_navigation_and_recover_from_bad_file() {
        let cfg = Settings {
            shortcuts: Default::default(),
            ..Settings::default()
        };
        let mut w = Editor::construct(egui::Context::default(), 0, None, cfg).unwrap();
        wait_job(&mut w);
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/reading");
        w.open_path(root.join("fixture.epub"));
        wait_job(&mut w);
        let toc = w.chapters.clone();
        assert_eq!(toc.len(), 3);
        assert_eq!(
            w.reader.text.iter().collect::<String>(),
            include_str!("../tests/reading/fixture.txt")
        );
        assert_eq!(w.config.shelf.len(), 1);
        let key = w.book_key.clone().unwrap();
        let before = w.reader.offset;
        let chapter = toc[1].0;
        assert_eq!(w.reader.text[chapter], 'C');
        w.jump(chapter);
        assert_eq!(w.return_position, Some(before));
        w.dialog = Dialog::Library;
        frame(&mut w, vec![]);
        click(&mut w, 1125., 65.);
        assert_eq!(w.marks(), [chapter]);
        w.open_builtin(workspace::SAMPLE);
        assert!(w.marks().is_empty());
        w.open_path(root.join("fixture.txt"));
        wait_job(&mut w);
        assert_eq!(w.book_key.as_deref(), Some(key.as_str()));
        assert_eq!(w.reader.offset, chapter);
        assert_eq!(w.config.shelf.len(), 1);
        assert_eq!(w.marks(), [chapter]);
        w.open_path(root.join("missing.EPUB"));
        wait_job(&mut w);
        assert_eq!(w.reader.offset, chapter);
        assert!(w.toast.as_ref().unwrap().1);
        w.edit_book();
        w.book_edit = "第一章 编辑\n试读。\n第二章 新书".to_string();
        w.apply_book(0);
        assert_eq!(w.chapters.len(), 2);
        assert_eq!(w.chapters[1].1, "第二章 新书");
        assert!(w.marks().is_empty());
        assert!(
            !serde_json::to_string(&w.config)
                .unwrap()
                .contains("章 新书")
        );
    }
    #[test]
    fn blank_scene_never_displaces_last_document() {
        let cfg = Settings {
            shortcuts: Default::default(),
            ..Settings::default()
        };
        let mut w = Editor::construct(egui::Context::default(), 0, None, cfg).unwrap();
        wait_job(&mut w);
        let target = Target {
            owner: None,
            rect: Rect::new(0, 0, 514, 186),
        };
        w.target = Some(target);
        w.scene_dialog();
        w.save_scene();
        w.active_scene = Some("Earlier".into());
        w.config.scenes[0].uses = 6;
        w.pending_scene = Some(w.config.scenes[0].clone());
        w.resume_after = true;
        w.receive(Event::Document(
            Box::new(Document {
                source: RgbImage::new(514, 186),
                ..Default::default()
            }),
            Some(target),
            false,
            0,
        ));
        assert_eq!(w.config.scenes[0].uses, 6);
        assert_eq!(w.active_scene.as_deref(), Some("Earlier"));
        assert!(w.dialog == Dialog::Scenes && !w.scene_notice.is_empty());
        assert_eq!(w.doc.lines.len(), 5);
        assert!(!w.hidden() && !w.busy && !w.resume_after);
    }
    #[test]
    fn old_full_font_presets_and_shortcut_overrides_survive_migration() {
        let mut old = vec![String::new(); 13];
        old[7] = "Ctrl+O".into();
        let mut cfg: Settings =
            serde_json::from_value(serde_json::json!({"shortcuts":old})).unwrap();
        assert_eq!(cfg.shortcuts[7], "Ctrl+O");
        assert!(cfg.shortcuts[13].is_empty());
        assert_eq!(Settings::default().shortcuts[13], "Ctrl+O");
        cfg.plain.face.family = "Chameleon UI SC".into();
        cfg.free.style.face.family = "Chameleon 975 SC".into();
        cfg.restore_family_names();
        assert_eq!(cfg.plain.face.family, "IBM Plex Sans SC");
        assert_eq!(cfg.free.style.face.family, "LXGW 975 Hei SC");
        cfg.restore_family_names();
        assert_eq!(cfg.free.style.face.family, "LXGW 975 Hei SC");
    }
    #[test]
    fn home_returns_from_all_panels_and_preserves_book_and_canvas() {
        let mut e = Editor::construct(
            egui::Context::default(),
            0,
            None,
            Settings {
                shortcuts: Default::default(),
                ..Default::default()
            },
        )
        .unwrap();
        wait_job(&mut e);
        e.seek(24);
        let original = e.doc.source.clone();
        for dialog in [
            Dialog::Library,
            Dialog::Sources,
            Dialog::About,
            Dialog::Book,
            Dialog::Scenes,
            Dialog::Fonts,
            Dialog::Diagnostics,
            Dialog::Settings,
            Dialog::None,
        ] {
            e.home = false;
            e.dialog = dialog;
            e.return_to_reading = true;
            e.action(Action::Home);
            assert!(e.home && e.dialog == Dialog::None && !e.return_to_reading);
            assert_eq!(e.reader.offset, 24);
            assert_eq!(e.doc.source, original);
        }
        ui::pocket::enter(&mut e);
        e.action(Action::Home);
        assert!(e.home && e.view.pocket.is_none());
        assert_eq!(e.reader.offset, 24);
    }
    #[test]
    fn workbench_reattach_does_not_pick_a_new_region() {
        let mut e = Editor::construct(
            egui::Context::default(),
            0,
            None,
            Settings {
                shortcuts: Default::default(),
                ..Default::default()
            },
        )
        .unwrap();
        wait_job(&mut e);
        // The editor renders an actual five-row workbench in this fixture.
        // Keep the native selector disarmed even if a future button regresses.
        e.boss.store(true, Ordering::Release);
        e.reattach();
        assert!(!e.hidden() && !e.sampling && e.target.is_none());
        assert!(
            e.toast
                .as_ref()
                .is_some_and(|(s, _, _)| s.contains("重吸附"))
        );
        e.toast = None;
        let rect = Rect::new(
            150,
            120,
            e.doc.source.width() as _,
            e.doc.source.height() as _,
        );
        e.target = Some(Target { rect, owner: None });
        for row in &mut e.doc.lines {
            row.tune.enabled = false;
        }
        // Stop at the first reading precondition. A picker or a scene lookup
        // would never reach this diagnostic and must not change the document.
        e.message.clear();
        frame(&mut e, vec![]);
        click(&mut e, 620., 33.);
        assert!(e.message.contains("勾选"), "{}", e.message);
        assert_eq!(e.target.unwrap().rect, rect);
        assert!(!e.hidden() && !e.sampling && !e.busy);
        e.message.clear();
        e.plain_active = true;
        e.reattach();
        assert!(!e.sampling && !e.hidden());
        assert!(e.message.contains("勾选"));
    }
    #[test]
    fn focus_and_late_scene_events_do_not_reopen_or_render_a_hidden_workbench() {
        let mut editor = Editor::construct(
            egui::Context::default(),
            0,
            None,
            Settings {
                shortcuts: Default::default(),
                ..Default::default()
            },
        )
        .unwrap();
        wait_job(&mut editor);
        let context = editor.ctx.clone();
        let tag = Arc::new(());
        editor.scene_probe = Some(tag.clone());
        let prior_scan = editor.scan.as_ref().map(|s| s.id.clone());
        let target = Target {
            rect: Rect::image(&editor.doc.source),
            owner: None,
        };
        editor.action(Action::Home);
        editor.dirty = true;
        assert!(editor.scene_probe.is_none());
        editor.receive(Event::SceneChecked(
            tag,
            target,
            Some(editor.doc.source.clone()),
        ));
        for focused in [false, true, false, true] {
            let input = RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(1080., 730.),
                )),
                focused,
                events: vec![Input::WindowFocused(focused)],
                ..Default::default()
            };
            let _ = context.run(input, |ctx| editor.update_view(ctx));
            assert!(editor.dirty && editor.home && !editor.capturing && !editor.busy);
            assert_eq!(editor.scan.as_ref().map(|s| s.id.clone()), prior_scan);
        }
        editor.home = false;
        let _ = context.run(RawInput::default(), |ctx| editor.update_view(ctx));
        assert!(!editor.dirty);
    }
    #[test]
    fn home_key_migrates_once_and_respects_conflicts() {
        for (previous, other, expected) in [
            ("Ctrl+Alt+Home", "", "Ctrl+O"),
            ("Ctrl+Alt+Home", "Ctrl+O", "Ctrl+Alt+Home"),
            ("Ctrl+Shift+J", "", "Ctrl+Shift+J"),
            ("", "", ""),
        ] {
            let mut cfg = Settings {
                shortcuts_version: 2,
                ..Default::default()
            };
            cfg.shortcuts[13] = previous.to_owned();
            cfg.shortcuts[8] = other.to_owned();
            cfg.migrate_shortcuts();
            assert_eq!(cfg.shortcuts[13], expected);
            assert_eq!(cfg.shortcuts[8], other);
            cfg.shortcuts[13] = "Ctrl+Alt+Home".into();
            cfg.migrate_shortcuts();
            assert_eq!(cfg.shortcuts[13], "Ctrl+Alt+Home");
        }
    }
    #[test]
    fn inverse_ctrl_arrows_migrate_once_without_overwriting_user_choices() {
        let mut settings = Settings {
            shortcuts_version: 3,
            ..Default::default()
        };
        settings.shortcuts[2].clear();
        settings.shortcuts[3].clear();
        settings.migrate_shortcuts();
        assert_eq!(settings.shortcuts[2], "Ctrl+Down");
        assert_eq!(settings.shortcuts[3], "Ctrl+Up");
        settings.shortcuts[3].clear();
        settings.migrate_shortcuts();
        assert!(settings.shortcuts[3].is_empty());
        settings.shortcuts_version = 3;
        settings.shortcuts[2] = "Alt+F15".into();
        settings.shortcuts[5] = "Ctrl+Up".into();
        settings.migrate_shortcuts();
        assert_eq!(settings.shortcuts[2], "Alt+F15");
        assert!(settings.shortcuts[3].is_empty());
    }
    #[test]
    fn caption_behavior_is_independent_of_taskbar_and_tray() {
        let mut cfg = Settings::default();
        assert!(cfg.close_to_tray);
        let mut draft = cfg.clone();
        draft.close_to_tray = false;
        cfg.apply_preferences(&draft, true);
        assert!(!cfg.close_to_tray);
        let data = serde_json::to_vec(&cfg).unwrap();
        let saved: Settings = serde_json::from_slice(&data).unwrap();
        assert!(!saved.close_to_tray && saved.show_tray && !saved.show_taskbar);
    }
    #[test]
    fn migration_retires_only_unmodified_defaults_once() {
        let mut cfg:Settings=serde_json::from_value(serde_json::json!({"shortcuts":[
            "Ctrl+Alt+S","Ctrl+Alt+H","Ctrl+Alt+Left","Ctrl+Alt+Right","Ctrl+Alt+F9","Ctrl+Alt+E",
            "Ctrl+Alt+R","Ctrl+Alt+D","Ctrl+Alt+Space","Ctrl+Alt+W","Alt+Z","Ctrl+Alt+X","Ctrl+Alt+G"
        ]})).unwrap();
        cfg.migrate_shortcuts();
        assert_eq!(cfg.shortcuts, Settings::default().shortcuts);
        assert!(
            !cfg.review_first
                && cfg.restore_direct
                && cfg.protect_capture
                && cfg.reading.toolbar_on_hover
                && !cfg.reading.toolbar_pinned
        );
        cfg.shortcuts[9] = "Ctrl+Alt+W".into();
        cfg.shortcuts[10].clear();
        let mut saved: Settings =
            serde_json::from_value(serde_json::to_value(&cfg).unwrap()).unwrap();
        saved.migrate_shortcuts();
        assert_eq!(saved.shortcuts, cfg.shortcuts);
        let mut custom: Settings =
            serde_json::from_value(serde_json::json!({"shortcuts":["","F22","Ctrl+Alt+Left"]}))
                .unwrap();
        custom.migrate_shortcuts();
        assert_eq!(custom.shortcuts[0], "");
        assert_eq!(custom.shortcuts[1], "F22");
        assert_eq!(custom.shortcuts[2], "Ctrl+Down");
    }
    #[test]
    fn early_commands_expire_and_never_open_a_late_selector() {
        let mut editor = Editor::construct(
            egui::Context::default(),
            0,
            None,
            Settings {
                shortcuts: Default::default(),
                ..Default::default()
            },
        )
        .unwrap();
        wait_job(&mut editor);
        editor.book_loading = true;
        editor.action(Action::Select);
        editor.action(Action::Direct);
        assert_eq!(editor.after_import.unwrap().0, Action::Direct);
        editor.dispatch_after_import(true);
        assert!(editor.after_import.is_none());
        editor.action(Action::Scene);
        editor.after_import.as_mut().unwrap().2 = -1;
        editor.dispatch_after_import(false);
        assert!(editor.after_import.is_none());
        editor.action(Action::Select);
        editor.after_import.as_mut().unwrap().1 = Instant::now() - Duration::from_secs(5);
        editor.dispatch_after_import(false);
        assert!(editor.after_import.is_none());
        editor.action(Action::Select);
        editor.cancel_capture.store(true, Ordering::Release);
        editor.dispatch_after_import(false);
        assert!(editor.after_import.is_none());
        editor.action(Action::Direct);
        editor.boss.store(true, Ordering::Release);
        editor.dispatch_after_import(false);
        assert!(editor.after_import.is_none());
        editor.boss.store(false, Ordering::Release);
        editor.action(Action::Select);
        editor.imported(Err("test import error".into()));
        editor.dispatch_after_import(false);
        assert!(editor.after_import.is_none() && !editor.capturing && !editor.book_loading);
    }
    #[test]
    fn direct_edits_can_be_undone_once_from_the_reading_window() {
        let mut e = Editor::construct(
            egui::Context::default(),
            0,
            None,
            Settings {
                shortcuts: Default::default(),
                ..Default::default()
            },
        )
        .unwrap();
        wait_job(&mut e);
        let old = e.doc.lines[0].tune.clone();
        ui::start_session(&mut e);
        e.doc.lines[0].tune.limit = 8;
        e.doc.lines[2].tune.enabled = false;
        ui::finish_session(&mut e);
        undo(&mut e, false);
        assert_eq!(e.doc.lines[0].tune, old);
        assert!(e.doc.lines[2].tune.enabled);
        undo(&mut e, true);
        assert_eq!(e.doc.lines[0].tune.limit, 8);
        assert!(!e.doc.lines[2].tune.enabled);
    }
    #[test]
    fn workbench_groups_brush_expand_and_undo() {
        let cfg = Settings {
            shortcuts: Default::default(),
            ..Settings::default()
        };
        let mut a = Editor::construct(egui::Context::default(), 0, None, cfg).unwrap();
        wait_job(&mut a);
        check_workspace(&mut a);
        let panel = a.view.rail_rect.unwrap();
        let all = panel.min + vec2(22., 56.);
        let row = |a: &Editor, i: usize| a.view.row_boxes.iter().find(|(j, _)| *j == i).unwrap().1;
        click(&mut a, all.x, all.y);
        assert!(a.doc.lines.iter().all(|l| !l.tune.enabled));
        let one = row(&a, 0).min + vec2(16., 16.);
        click(&mut a, one.x, one.y);
        assert_eq!(a.doc.lines.iter().filter(|l| l.tune.enabled).count(), 1);
        click(&mut a, all.x, all.y);
        assert!(a.doc.lines.iter().all(|l| l.tune.enabled));
        let t = &mut a.doc.lines[0].tune;
        t.weight = 700;
        t.color = Some([35, 85, 125]);
        t.latin = Some(chameleon::model::Face::new("Arial", 14., 600, 12));
        t.separate(0, 4);
        a.doc.lines[1].tune.limit = 12;
        a.doc.lines[1].tune.dx = 2;
        a.doc.lines[1].tune.separate(3, 5);
        a.doc.lines[2].tune.enabled = false;
        a.change();
        frame(&mut a, vec![]);
        let b = row(&a, 0);
        click(&mut a, b.left() + 20., b.bottom() - 15.);
        assert!(row(&a, 1).top() > b.bottom() + 64.);
        click(&mut a, b.left() + 75., b.bottom() + 16.);
        assert_eq!(a.view.range, Some((0, 4)));
        let b = row(&a, 0);
        click(&mut a, b.left() + 100., b.top() + 15.);
        assert!(a.view.range.is_none());
        let b = row(&a, 0);
        click(&mut a, b.right() - 126., b.bottom() - 16.);
        assert!(a.doc.lines[0].tune.coherent);
        let before = a
            .doc
            .lines
            .iter()
            .map(|l| l.tune.clone())
            .collect::<Vec<_>>();
        let b = row(&a, 0);
        click(&mut a, b.right() - 15., b.top() + 16.);
        let b = row(&a, 1);
        click(&mut a, b.left() + 100., b.top() + 15.);
        let t = &a.doc.lines[1].tune;
        assert_eq!(
            (t.weight, t.color, t.latin.as_ref()),
            (700, Some([35, 85, 125]), before[0].latin.as_ref())
        );
        assert_eq!((t.limit, t.dx, &t.cuts), (12, 2, &before[1].cuts));
        assert!(t.coherent);
        undo(&mut a, false);
        assert!(a.doc.lines.iter().map(|l| &l.tune).eq(&before));
        let select = |a: &mut Editor, i: usize, modifiers: Modifiers| {
            let pos = row(a, i).min + vec2(102., 15.);
            frame(a, vec![Input::PointerMoved(pos)]);
            let ctx = a.ctx.clone();
            for pressed in [true, false] {
                let _ = ctx.run(
                    RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            vec2(1210., 830.),
                        )),
                        modifiers,
                        events: vec![Input::PointerButton {
                            pos,
                            pressed,
                            modifiers,
                            button: PointerButton::Primary,
                        }],
                        ..Default::default()
                    },
                    |ctx| ui::show(a, ctx),
                );
            }
            frame(a, vec![]);
        };
        select(&mut a, 1, Modifiers::NONE);
        select(&mut a, 2, Modifiers::COMMAND);
        select(&mut a, 3, Modifiers::COMMAND);
        let b = row(&a, 0);
        click(&mut a, b.right() - 15., b.top() + 15.);
        for i in 1..=3 {
            assert_eq!(a.doc.lines[i].tune.weight, 700, "{i}");
        }
        assert!(!a.doc.lines[2].tune.enabled);
        assert_eq!(a.doc.lines[4].tune, before[4]);
        undo(&mut a, false);
        assert!(a.doc.lines.iter().map(|l| &l.tune).eq(&before));
        select(&mut a, 1, Modifiers::NONE);
        select(&mut a, 3, Modifiers::SHIFT);
        let b = row(&a, 1);
        click(&mut a, b.right() - 126., b.bottom() - 16.);
        assert!(a.doc.lines[1..=3].iter().all(|l| l.tune.coherent));
        assert!(!a.doc.lines[4].tune.coherent);
        a.view.frames_hidden = true;
        a.view.reset();
        assert!(!a.view.frames_hidden);
    }
    #[test]
    fn narrow_row_list_keeps_expanded_segments_clickable_after_scroll() {
        let mut a = Editor::construct(
            egui::Context::default(),
            0,
            None,
            Settings {
                shortcuts: Default::default(),
                ..Settings::default()
            },
        )
        .unwrap();
        wait_job(&mut a);
        // The shelf and app status stay untouched. Extend the test list so
        // a real scroll is needed, and give every row three editable pieces.
        let mut line = a.doc.lines[0].clone();
        line.tune.separate(4, 8);
        a.doc.lines = vec![line; 20];
        a.view.rail_width = 308.;
        a.mode = Mode::Source;
        a.dirty = true;
        frame(&mut a, vec![]);
        let rail = a.view.rail_rect.unwrap();
        assert!((rail.width() - 305.).abs() <= 1.);
        let scroll = |a: &mut Editor, dy: f32| {
            for _ in 0..3 {
                frame(
                    a,
                    vec![
                        Input::PointerMoved(rail.center()),
                        Input::MouseWheel {
                            unit: egui::MouseWheelUnit::Point,
                            delta: vec2(0., dy),
                            modifiers: Modifiers::NONE,
                        },
                    ],
                );
            }
            for _ in 0..30 {
                frame(a, vec![]);
            }
        };
        scroll(&mut a, -175.);
        let (i, row) = a
            .view
            .row_boxes
            .iter()
            .copied()
            .find(|(_, b)| b.top() > rail.top() + 120.)
            .unwrap();
        assert!(i > 4);
        click(&mut a, row.left() + 21., row.bottom() - 16.);
        let after = |a: &Editor, j| {
            a.view
                .row_boxes
                .iter()
                .find(|(idx, _)| *idx == j)
                .unwrap()
                .1
        };
        assert!(after(&a, i + 1).top() > row.bottom() + 89.);
        scroll(&mut a, 94.);
        scroll(&mut a, -94.);
        let row = after(&a, i);
        click(&mut a, row.left() + 99., row.bottom() + 51.);
        assert_eq!(a.index, i);
        assert_eq!(a.view.range, Some((4, 8)));
    }

    #[test]
    fn starts_in_one_editable_workspace_and_keeps_row_tuning() {
        let mut a = Editor::construct(
            egui::Context::default(),
            0,
            None,
            Settings {
                shortcuts: Default::default(),
                ..Default::default()
            },
        )
        .unwrap();
        wait_job(&mut a);
        check_workspace(&mut a);
        let row = a.view.row_boxes[1].1;
        click(&mut a, row.left() + 16., row.top() + 16.);
        assert!(!a.doc.lines[1].tune.enabled && a.page.rows[1].keep);
        let first = a.view.row_boxes[0].1;
        let before = a.page.rows[0].positions.len();
        click(&mut a, first.right() - 80., first.bottom() - 17.);
        assert_eq!(a.doc.lines[0].tune.limit, before - 1);
        assert!(a.page.rows[1].keep);
    }
    #[test]
    fn ordinary_selection_defaults_to_reading_without_an_intermediate_panel() {
        let old: Settings = serde_json::from_str(r#"{"quick_read":true}"#).unwrap();
        assert!(!old.review_first && old.restore_direct);
        let current: Settings = serde_json::from_str(r#"{"direct_after_selection":true}"#).unwrap();
        assert!(!current.review_first);
    }
    #[test]
    fn migration_keeps_user_free_style_and_drops_retired_mode_flag() {
        let mut config: Settings =
            serde_json::from_str(r#"{"capture_plain":true,"plain":{"inset":15}}"#).unwrap();
        assert!(config.legacy_plain);
        config.free.adopt_plain(&config.plain, 1.5);
        assert_eq!(config.free.style.inset, 10);
        config.free.style.inset = 2;
        config.free.adopt_plain(&config.plain, 1.);
        assert_eq!(config.free.style.inset, 2);
        assert!(
            !serde_json::to_string(&config)
                .unwrap()
                .contains("capture_plain")
        );
    }
    #[test]
    fn ctrl_b_is_never_the_library_command() {
        let mut a = Editor::construct(
            egui::Context::default(),
            0,
            None,
            Settings {
                shortcuts: Default::default(),
                ..Default::default()
            },
        )
        .unwrap();
        wait_job(&mut a);
        let key = |a: &mut Editor, shift: bool| {
            let modifiers = Modifiers {
                ctrl: true,
                command: true,
                shift,
                ..Modifiers::default()
            };
            let ctx = a.ctx.clone();
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        vec2(1210., 830.),
                    )),
                    modifiers,
                    events: [true, false]
                        .into_iter()
                        .map(|pressed| Input::Key {
                            key: egui::Key::B,
                            physical_key: None,
                            pressed,
                            repeat: false,
                            modifiers,
                        })
                        .collect(),
                    ..Default::default()
                },
                |ctx| ui::show(a, ctx),
            );
        };
        key(&mut a, false);
        assert!(a.dialog == Dialog::None);
        key(&mut a, true);
        assert!(a.dialog == Dialog::Library);
    }
    #[test]
    fn previously_custom_chord_wins_over_new_default() {
        let old = serde_json::json!({"shortcuts":["Ctrl+Alt+W","","","","","",""]});
        let cfg: Settings = serde_json::from_value(old).unwrap();
        assert_eq!(cfg.shortcuts[0], "Ctrl+Alt+W");
        assert!(!desktop::duplicate_keys(&cfg.shortcuts));
        assert_eq!(cfg.shortcuts[9], "");
        assert_eq!(cfg.shortcuts[7], "Ctrl+Alt+D");
    }
    #[test]
    fn recording_and_pasting_do_not_mutate_unconfirmed_data() {
        let cfg = Settings {
            shortcuts: Default::default(),
            ..Settings::default()
        };
        let mut w = Editor::construct(egui::Context::default(), 0, None, cfg).unwrap();
        wait_job(&mut w);
        let before = w.reader.text.clone();
        frame(
            &mut w,
            vec![Input::Paste("第一章 新书\r\n开始试读。".into())],
        );
        frame(&mut w, vec![]);
        assert!(w.dialog == Dialog::Book);
        assert_eq!(w.book_edit, "第一章 新书\n开始试读。");
        assert_eq!(w.reader.text, before);
        let press = |w: &mut Editor, key, m| {
            for down in [true, false] {
                frame(
                    w,
                    vec![Input::Key {
                        key,
                        physical_key: Some(key),
                        pressed: down,
                        repeat: false,
                        modifiers: m,
                    }],
                );
            }
        };
        press(&mut w, egui::Key::Escape, Modifiers::NONE);
        assert!(w.dialog == Dialog::None);
        assert_eq!(w.reader.text, before);
        w.reader.history = vec![1, 10];
        w.settings();
        frame(&mut w, vec![]);
        w.view.settings_tab = 2;
        frame(&mut w, vec![]);
        frame(&mut w, vec![]);
        let chord = |a: &Editor, key: usize| {
            a.ctx
                .read_response(egui::Id::new(("chameleon-key", key)))
                .unwrap()
                .rect
                .center()
        };
        let b = chord(&w, 0);
        click(&mut w, b.x, b.y);
        assert_eq!(w.view.record_key, Some(0));
        // Avoid a chord likely registered by a user copy of the application.
        let mods = Modifiers {
            ctrl: true,
            alt: true,
            ..Modifiers::NONE
        };
        press(&mut w, egui::Key::F22, mods);
        assert_eq!(w.draft.shortcuts[0], "Ctrl+Alt+F22");
        assert_eq!(w.view.record_key, None);
        let b = chord(&w, 6);
        click(&mut w, b.x, b.y);
        assert_eq!(w.view.record_key, Some(6));
        press(&mut w, egui::Key::F22, mods);
        assert_eq!(w.view.record_key, Some(6));
        assert!(w.draft.shortcuts[6].is_empty());
        press(&mut w, egui::Key::Escape, Modifiers::NONE);
        assert_eq!(w.view.record_key, None);
        assert!(w.dialog == Dialog::Settings);
        w.settings_done(false);
        assert_eq!(w.config.shortcuts[0], "Ctrl+Alt+F22");
        w.settings();
        w.draft.hover_only = true;
        w.settings_done(true);
        assert!(w.config.hover_only);
        assert_eq!(w.reader.history, vec![1, 10]);
    }
    #[test]
    fn scene_title_edits_inline_and_keeps_active_binding() {
        let cfg = Settings {
            shortcuts: Default::default(),
            ..Settings::default()
        };
        let mut w = Editor::construct(egui::Context::default(), 0, None, cfg).unwrap();
        wait_job(&mut w);
        w.target = Some(Target {
            rect: Rect::image(&w.doc.source),
            owner: None,
        });
        w.scene_dialog();
        w.scene_name = "旧名称".to_string();
        w.save_scene();
        let edit = |w: &mut Editor, value: &str, key| {
            frame(w, vec![]);
            let id = egui::Id::new(("scene-name", 0usize));
            let p = w.ctx.read_response(id).unwrap().rect.center();
            click(w, p.x, p.y);
            assert!(w.scene_rename.is_some());
            frame(w, vec![Input::Text(value.to_owned())]);
            frame(
                w,
                vec![Input::Key {
                    key,
                    physical_key: Some(key),
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }],
            );
        };
        edit(&mut w, "不保留", egui::Key::Escape);
        assert_eq!(w.config.scenes[0].name, "旧名称");
        assert!(w.dialog == Dialog::Scenes && w.scene_rename.is_none());
        edit(&mut w, "  B站评论区  ", egui::Key::Enter);
        assert_eq!(w.active_scene.as_deref(), Some("B站评论区"));
        assert_eq!(w.config.scenes[0].name, "B站评论区");
        assert!(w.scene_rename.is_none());
        w.remove_scene(0);
        assert!(w.active_scene.is_none() && w.config.scenes.is_empty());
    }
    #[test]
    fn scene_restores_single_step_and_inspecting_another_line_keeps_the_reader() {
        let mut w = Editor::construct(
            egui::Context::default(),
            0,
            None,
            Settings {
                shortcuts: Default::default(),
                ..Settings::default()
            },
        )
        .unwrap();
        wait_job(&mut w);
        check_workspace(&mut w);
        w.target = Some(Target {
            rect: Rect::new(0, 0, 514, 186),
            owner: None,
        });
        w.config.reading.step = Step::Single;
        w.select_line(3);
        w.refresh();
        w.scene_dialog();
        w.save_scene();
        let scene = w.config.scenes[0].clone();
        assert_eq!(scene.focus_row, Some(0));
        assert_eq!(scene.step, Some(Step::Single));
        w.config.reading.step = Step::Page;
        w.select_line(0);
        w.pending_scene = Some(scene);
        w.receive(Event::Document(Box::new(w.doc.clone()), w.target, false, 5));
        frame(&mut w, vec![]);
        assert_eq!(w.index, 0);
        assert_eq!(w.config.reading.step, Step::Single);
        assert!(!w.page.rows[0].keep);
        assert!(w.page.rows[3].keep);
        w.dialog = Dialog::Diagnostics;
        frame(&mut w, vec![]);
        w.dialog = Dialog::None;
        w.receive(Event::Document(Box::new(w.doc.clone()), w.target, true, 5));
        frame(&mut w, vec![]);
        assert_eq!(w.index, 0);
        assert!(!w.page.rows[0].keep);
        w.select_line(3);
        w.refresh();
        assert_eq!(w.index, 3);
        assert!(!w.page.rows[0].keep && w.page.rows[3].keep);
        let old = w.doc.lines[3].tune.clone();
        assert!(!w.view.frames_hidden);
        frame(
            &mut w,
            vec![Input::Key {
                key: egui::Key::F2,
                physical_key: Some(egui::Key::F2),
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
        );
        assert!(w.view.frames_hidden);
        assert_eq!(w.doc.lines[3].tune, old);
    }
    #[test]
    fn top_metrics_open_the_correct_comparison_without_moving_the_book() {
        let mut w = Editor::construct(
            egui::Context::default(),
            0,
            None,
            Settings {
                shortcuts: Default::default(),
                ..Default::default()
            },
        )
        .unwrap();
        wait_job(&mut w);
        check_workspace(&mut w);
        w.reader.seek(73);
        w.refresh();
        let src = w.doc.source.clone();
        let proof = reader::render(&w.doc, &w.page, Mode::Proof);
        assert_eq!(w.refill.stats.rows, 5);
        let before = w.refill.stats.changed;
        click(&mut w, 1024., 34.);
        assert_eq!(w.mode, Mode::Diff);
        assert_eq!(w.refill.stats.changed, before);
        click(&mut w, 1024., 34.);
        assert_eq!(w.mode, Mode::Replace);
        w.doc.lines[0].tune.dx = 3;
        w.refresh();
        assert!(w.refill.stats.changed > 0);
        click(&mut w, 915., 34.);
        assert!(w.dialog == Dialog::Diagnostics);
        assert_eq!(w.doc.source, src);
        assert_eq!(reader::render(&w.doc, &w.page, Mode::Proof), proof);
        assert_eq!((w.reader.offset, w.page.start), (73, 73));
    }

    #[test]
    fn home_mode_selection_keeps_last_canvas_and_uses_current_keys() {
        let mut w = Editor::construct(
            egui::Context::default(),
            0,
            None,
            Settings {
                shortcuts: Default::default(),
                ..Default::default()
            },
        )
        .unwrap();
        wait_job(&mut w);
        let source = w.doc.source.clone();
        assert_eq!(w.key_hint(8), "Ctrl+Enter");
        assert_eq!(w.key_hint(0), "");
        w.config.shortcuts[8] = "Ctrl+Shift+F21".into();
        w.config.shortcuts[6] = "Alt+F20".into();
        assert_eq!(w.key_hint(8), "Ctrl+Shift+F21");
        assert_eq!(w.key_hint(12), "Alt+F20");
        w.config.shortcuts[12] = "Shift+F17".into();
        assert_eq!(w.key_hint(12), "Shift+F17");
        click(&mut w, 70., 96.);
        assert!(w.home);
        click(&mut w, 905., 345.);
        assert!(w.view.pocket.is_some());
        ui::pocket::leave(&mut w);
        click(&mut w, 71., 142.);
        assert!(!w.home && !w.plain_active);
        assert_eq!(w.doc.source, source);
    }

    #[test]
    fn about_zoom_and_back_keep_the_same_book() {
        let mut w = Editor::construct(
            egui::Context::default(),
            0,
            None,
            Settings {
                shortcuts: Default::default(),
                ..Default::default()
            },
        )
        .unwrap();
        wait_job(&mut w);
        let before = w.reader.offset;
        let source = w.doc.source.clone();
        click(&mut w, 60., 792.);
        assert!(w.dialog == Dialog::About && w.about_code.is_some());
        click(&mut w, 680., 507.);
        assert!(w.enlarge_code);
        click(&mut w, 680., 507.);
        assert!(!w.enlarge_code);
        click(&mut w, 67., 92.);
        assert!(w.home && w.about_code.is_none());
        assert_eq!(before, w.reader.offset);
        assert_eq!(source, w.doc.source);
    }
    #[test]
    fn initial_capture_error_does_not_raise_the_editor() {
        let mut w = Editor::construct(
            egui::Context::default(),
            0,
            None,
            Settings {
                shortcuts: Default::default(),
                ..Settings::default()
            },
        )
        .unwrap();
        wait_job(&mut w);
        let msg = "重吸附未完成，目标被遮挡，请移开窗口";
        let start = w.page.start;
        w.quiet = true;
        w.receive(Event::Error(msg.to_owned()));
        assert!(!w.hidden());
        assert!(w.warning);
        assert_eq!(w.message, msg);
        assert_eq!(w.tray.status(), desktop::Status::Waiting);
        assert!(w.toast.is_none());
        assert_eq!(w.page.start, start);
        assert_eq!(w.doc.lines.len(), 5);
    }
    #[test]
    fn interactive_rows_and_paging() {
        let cfg = Settings {
            shortcuts: Default::default(),
            ..Settings::default()
        };
        let mut w = Editor::construct(egui::Context::default(), 0, None, cfg).unwrap();
        wait_job(&mut w);
        w.load_book(
            "paging-fixture".into(),
            "测量样本".into(),
            include_str!("../assets/sample.txt"),
        );
        w.refresh();
        check_workspace(&mut w);
        assert_eq!(w.doc.lines.len(), 5);
        assert_eq!(w.page.rows[0].positions.len(), 20);
        let bounds = w.view.view_rect.unwrap();
        click(&mut w, 918., 32.);
        assert!(w.dialog == Dialog::Diagnostics);
        click(&mut w, 41., 132.);
        assert!(w.dialog == Dialog::None);
        let center = w.view.on_screen[1].center();
        click_button(&mut w, center.x, center.y, PointerButton::Secondary);
        assert!(w.page.rows[1].keep);
        click_button(&mut w, center.x, center.y, PointerButton::Secondary);
        assert!(!w.page.rows[1].keep);
        let center = w.view.on_screen[0].center();
        click(&mut w, center.x, center.y);
        let bar = w.view.last_tool.unwrap();
        click(&mut w, bar.left() + 60., bar.center().y);
        assert_eq!(w.doc.lines[0].tune.limit, 19);
        assert_eq!(w.page.rows[0].positions.len(), 19);
        assert!(w.page.rows[1].text.starts_with(w.reader.text[19]));
        let end = w.page.end;
        click(&mut w, 992., 795.);
        assert_eq!(w.reader.offset, end);
        click(&mut w, 434., 793.);
        assert_eq!(w.reader.offset, 0);
        let second = w.view.row_boxes.iter().find(|(i, _)| *i == 1).unwrap().1;
        click(&mut w, second.left() + 20., second.top() + 22.);
        assert!(!w.doc.lines[1].tune.enabled && w.page.rows[1].keep);
        click(&mut w, second.left() + 20., second.top() + 22.);
        assert!(!w.page.rows[1].keep);
        click(&mut w, second.right() - 22., second.top() + 39.);
        assert_eq!(w.doc.lines[1].tune.limit, 21);
        let content: Vec<_> = w.doc.lines.iter().map(|l| l.tune.clone()).collect();
        click(&mut w, bounds.left() + 27., bounds.top() - 26.);
        assert_eq!(w.mode, Mode::Source);
        click(&mut w, bounds.left() + 84., bounds.top() - 26.);
        assert_eq!(w.mode, Mode::Proof);
        click(&mut w, bounds.left() + 140., bounds.top() - 26.);
        assert_eq!(w.mode, Mode::Replace);
        assert!(w.doc.lines.iter().map(|l| &l.tune).eq(content.iter()));
        let end_before = w.page.end;
        w.doc.lines[2].fit.exact = 0.4;
        let sort = w.view.score_sort_button.unwrap().center();
        click(&mut w, sort.x, sort.y);
        assert_eq!(w.view.row_boxes[0].0, 2);
        assert_eq!(w.page.end, end_before);
        let sort = w.view.score_sort_button.unwrap().center();
        click(&mut w, sort.x, sort.y);
        assert_eq!(w.view.row_boxes.last().unwrap().0, 2);
        let sort = w.view.score_sort_button.unwrap().center();
        click(&mut w, sort.x, sort.y);
        assert_eq!(w.view.row_boxes[0].0, 0);
        assert_eq!(w.page.end, end_before);
        w.selection = Some(None);
        w.patch(Rect::new(365, 20, 122, 22));
        wait_job(&mut w);
        assert_eq!(w.doc.lines.len(), 6);
        assert!(w.doc.lines[w.index].manual);
        w.doc.lines[w.index].tune.literal = Some("固定文字".into());
        w.change();
        frame(&mut w, vec![]);
        assert_eq!(w.page.rows[w.index].text, "固定文字");
        w.edit_book();
        w.book_edit = "独立源文件，按字符跳转。".to_owned();
        w.apply_book(6);
        frame(&mut w, vec![]);
        assert_eq!(w.reader.offset, 6);
        assert_eq!(w.reader.text[6], '按');
    }
    #[test]
    fn segment_pixels_progress_and_scene_replay() {
        use chameleon::model::Segment;
        let mut e = Editor::construct(
            egui::Context::default(),
            0,
            None,
            Settings {
                shortcuts: Default::default(),
                ..Default::default()
            },
        )
        .unwrap();
        wait_job(&mut e);
        check_workspace(&mut e);
        let original_page = e.reader.current(&e.doc);
        let bitmap = reader::render(&e.doc, &original_page, Mode::Replace);
        let protected = Rect::new(174, 24, 45, 18);
        e.making_hole = true;
        e.selection = Some(None);
        e.patch(protected);
        assert!(!e.busy);
        assert_eq!(e.doc.holes, vec![protected]);
        let with_hole = reader::render(&e.doc, &original_page, Mode::Replace);
        assert_eq!(
            chameleon::pixels::crop(&with_hole, protected),
            chameleon::pixels::crop(&e.doc.source, protected)
        );
        assert_ne!(with_hole, bitmap);
        e.doc.holes.clear();
        let keep = Segment {
            start: 1,
            end: 5,
            percent: 100,
            transparent: true,
        };
        let area = reader::visible_span(&e.doc.lines[0], original_page.rows.first(), 1, 5);
        reader::set_segment(&mut e.doc.lines[0].tune, keep.clone());
        let edited = e.reader.current(&e.doc);
        let after = reader::render(&e.doc, &edited, Mode::Replace);
        assert_eq!(edited.end, original_page.end);
        assert_eq!(edited.rows[0].positions, original_page.rows[0].positions);
        let mut diff = 0;
        for (x, y, pixel) in after.enumerate_pixels() {
            let before = bitmap.get_pixel(x, y);
            if area.contains(x as _, y as _) {
                assert_eq!(pixel, e.doc.source.get_pixel(x, y));
                diff += usize::from(pixel != before);
            } else {
                assert_eq!(pixel, before);
            }
        }
        assert!(diff > 50);
        reader::set_segment(
            &mut e.doc.lines[0].tune,
            Segment {
                start: 2,
                end: 4,
                percent: 150,
                transparent: false,
            },
        );
        assert_eq!(e.doc.lines[0].tune.segments.len(), 3);
        let wide = e.reader.current(&e.doc);
        assert!(wide.rows[0].positions[4] > original_page.rows[0].positions[4] + 12.);
        assert!(wide.rows[0].text.chars().count() < original_page.rows[0].text.chars().count());
        let draw = reader::render(&e.doc, &wide, Mode::Replace);
        assert_ne!(draw, after);
        reader::set_segment(
            &mut e.doc.lines[0].tune,
            Segment {
                start: 1,
                end: 5,
                percent: 60,
                transparent: false,
            },
        );
        let narrow = e.reader.current(&e.doc);
        assert!(narrow.rows[0].positions[4] < original_page.rows[0].positions[4] - 10.);
        reader::set_segment(&mut e.doc.lines[0].tune, keep);
        e.load_book(
            "test-only".into(),
            "校验样书".into(),
            include_str!("../assets/night.txt"),
        );
        e.seek(130);
        e.open_builtin(workspace::SAMPLE);
        e.load_book(
            "test-only".into(),
            "校验样书".into(),
            include_str!("../assets/night.txt"),
        );
        assert_eq!(e.reader.offset, 130);
        assert_eq!(e.chapters.len(), 3);
        let target = Target {
            owner: None,
            rect: Rect::new(15, 15, 514, 186),
        };
        e.target = Some(target);
        e.doc.holes.push(protected);
        e.doc.lines[1].tune.enabled = false;
        e.doc.lines[2].tune.limit = 7;
        e.scene_dialog();
        e.save_scene();
        assert_eq!(e.config.scenes.len(), 1);
        e.pending_scene = Some(e.config.scenes[0].clone());
        e.dialog = Dialog::None;
        let src = e.doc.source.clone();
        e.doc = Document::default();
        e.receive(Event::Captured(Some((target, src)), false));
        wait_job(&mut e);
        assert_eq!(e.config.scenes[0].uses, 1);
        assert_eq!(e.doc.holes, vec![protected]);
        assert!(e.doc.lines[0].tune.segments[0].transparent);
        assert!(e.page.rows[1].keep);
        assert_eq!(e.page.rows[2].positions.len(), 7);
        assert_eq!(e.reader.offset, 130);
        // Real egui pointer input over the sample, from glyph 2 to glyph 6.
        let (source, scale) = e.view.last_bounds.unwrap();
        let left = source.min + vec2(45., 33.) * scale;
        let right = source.min + vec2(105., 33.) * scale;
        frame(&mut e, vec![Input::PointerMoved(left)]);
        frame(
            &mut e,
            vec![Input::PointerButton {
                pos: left,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            }],
        );
        frame(&mut e, vec![Input::PointerMoved(right)]);
        frame(
            &mut e,
            vec![Input::PointerButton {
                pos: right,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }],
        );
        assert!(e.dialog == Dialog::None);
        let selected = e.view.range.unwrap();
        assert!(selected.1 > selected.0 + 2);
        let bar = e.view.last_tool.unwrap();
        click(&mut e, bar.left() + 238., bar.center().y);
        assert!(
            e.doc.lines[0]
                .tune
                .segments
                .iter()
                .any(|s| s.start <= selected.0 && s.end >= selected.1 && s.transparent)
        );
    }

    #[test]
    fn live_window_offscreen() {
        // Use an off-screen window and an embedded screenshot, never the user's
        // active window or global keyboard state.
        let mut engine = analysis::open_ocr().unwrap();
        let source = image::load_from_memory(include_bytes!("../assets/example.png"))
            .unwrap()
            .into_rgb8();
        let doc = analysis::analyze(
            &mut engine,
            source,
            false,
            &AtomicBool::new(false),
            |_, _| {},
        )
        .unwrap();
        let reader = Reader::new(include_str!("../assets/sample.txt"), false);
        let page = reader.current(&doc);
        let view = ReaderWindow::new(|| {}).unwrap();
        let mut live = Live {
            type_controls: None,
            plain_active: false,
            hotkey_labels: None,
            regions: vec![],
            tray: Default::default(),
            hold_reason: None,
            doc,
            reader,
            page,
            view,
            region: Rect::new(-31000, -31000, 514, 186),
            anchor: None,
            mask: None,
            paused: false,
            boss: false,
            hover_only: false,
            waiting_for_place: false,
            reattach_started: None,
            pending_rebuild: None,
            remeasured: None,
            deep: false,
            chapter_starts: vec![],
            progress_key: None,
            mode: Mode::Replace,
            index: 0,
            inbox: Mailbox::default(),
            options: Reading::default(),
            editing: None,
        };
        live.show().unwrap();
        let end = live.page.end;
        assert_eq!(live.page.count(), 96);
        assert_eq!(
            live.reader.text[..end]
                .iter()
                .filter(|c| **c != '\n')
                .count(),
            96
        );
        live.action(Action::Next).unwrap();
        assert_eq!(live.reader.offset, end);
        live.action(Action::Previous).unwrap();
        assert_eq!(live.reader.offset, 0);
        live.action(Action::Compare).unwrap();
        assert_eq!(live.mode, Mode::Source);
        live.action(Action::Toggle).unwrap();
        live.action(Action::Toggle).unwrap();
        live.view.hide();
        assert!(live.view.error().is_none());
    }
}

#[cfg(test)]
#[path = "endurance.rs"]
mod endurance;

#[cfg(test)]
mod plain_flow_tests {
    use super::*;
    use image::Rgb;

    fn editor() -> Editor {
        let mut editor = Editor::construct(
            egui::Context::default(),
            0,
            Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/reading/fixture.txt")),
            Settings {
                shortcuts: Default::default(),
                ..Default::default()
            },
        )
        .unwrap();
        editor.wait_for_books_and_ocr();
        editor.reader.seek(27);
        editor
    }

    fn place(editor: &mut Editor, area: Rect, color: Rgb<u8>) {
        let img = RgbImage::from_pixel(area.w as u32, area.h as u32, color);
        editor.next_plain = true;
        editor.capturing = true;
        editor.receive(Event::Captured(
            Some((
                Target {
                    rect: area,
                    owner: None,
                },
                img.clone(),
            )),
            false,
        ));
        // Completion must be synchronous. No OCR worker, target activation or
        // access to the actual screen is involved in a blank-area capture.
        assert!(!editor.busy && !editor.capturing && editor.plain_active);
        assert!(editor.scan.is_none() && editor.pending_scan.is_none());
        assert_eq!(editor.target.unwrap().rect, area);
        assert_eq!(editor.doc.source, img);
        assert!(
            editor
                .doc
                .lines
                .iter()
                .all(|line| line.text().is_empty() && line.manual)
        );
        assert!(editor.view.frames_hidden);
        assert_eq!(editor.reader.offset, 27);
        assert_eq!(editor.page.start, 27);
        assert!(editor.page.end > 27);
    }

    #[test]
    fn blank_area_scene_preserves_typography_and_reflows_without_ocr() {
        let mut editor = editor();
        place(&mut editor, Rect::new(50, 60, 480, 174), Rgb([249; 3]));
        editor.config.plain.face.size = 18.;
        editor.config.plain.face.weight = 600;
        editor.config.plain.inset = 9;
        editor.config.plain.tracking = 1.25;
        editor.config.plain.line_gap = 8;
        editor.config.plain.color = Some([64, 73, 89]);
        editor.restyle_plain();
        editor.refresh();
        let saved = editor.config.plain.clone();
        let rows = editor.doc.lines.len();
        editor.scene_name = "空白区排版".to_owned();
        editor.save_scene();
        let scene = &editor.config.scenes[0];
        assert_eq!(scene.plain.as_ref(), Some(&saved));
        assert!(!scene.auto_mount && scene.structure.is_none());
        let encoded = serde_json::to_string(scene).unwrap();
        assert!(!encoded.contains("雨夜来信"));
        editor.config.plain = Default::default();
        editor.pending_scene = Some(serde_json::from_str(&encoded).unwrap());
        place(
            &mut editor,
            Rect::new(80, 95, 358, 256),
            Rgb([220, 230, 236]),
        );
        assert_eq!(editor.config.plain, saved);
        assert!(editor.doc.lines.len() > rows);
        assert!(
            editor
                .doc
                .lines
                .iter()
                .all(|l| l.fit.face.size == 18. && l.fg == [64, 73, 89])
        );
    }

    #[test]
    fn free_sampling_only_changes_free_typography() {
        let mut e = editor();
        let area = Rect::new(78, 34, 506, 156);
        place(&mut e, area, Rgb([39, 46, 56]));
        let source = e.doc.source.clone();
        let plain = e.config.plain.clone();
        e.config.free.style.face.size = 27.;
        e.config.free.opacity = 65;
        ui::pocket::enter(&mut e);
        for event in [
            Event::Captured(None, false),
            Event::Error("取样失败".into()),
        ] {
            e.capturing = true;
            e.sampling = true;
            e.receive(event);
            assert!(!e.busy && !e.capturing && !e.sampling && e.view.pocket.is_some());
            assert_eq!(e.config.free.style.face.size, 27.);
        }
        let image = image::load_from_memory(include_bytes!("../assets/example.png"))
            .unwrap()
            .into_rgb8();
        e.capturing = true;
        e.sampling = true;
        let other = Target {
            rect: Rect::image(&image).shifted(791, 152),
            owner: None,
        };
        e.receive(Event::Captured(Some((other, image)), false));
        assert!(e.busy && e.view.pocket.is_some());
        e.wait_for_books_and_ocr();
        assert!(!e.busy && !e.sampling && e.view.pocket.is_some());
        assert_eq!(e.config.free.style.face.size, 16.);
        assert_eq!(e.config.free.opacity, 65);
        ui::pocket::leave(&mut e);
        assert_eq!(e.target.unwrap().rect, area);
        assert_eq!(e.doc.source, source);
        assert_eq!(e.config.plain, plain);
        assert_eq!(e.reader.offset, 27);
    }

    #[test]
    fn capture_brightness_never_controls_the_ui() {
        let mut e = editor();
        e.config.theme = Theme::System;
        e.dark = false;
        place(&mut e, Rect::new(0, 0, 480, 170), Rgb([8, 8, 8]));
        assert!(!e.dark);
        e.dark = true;
        place(&mut e, Rect::new(0, 0, 480, 170), Rgb([251, 250, 248]));
        assert!(e.dark);
    }

    #[test]
    fn sample_reflows_original_target_and_cancel_keeps_its_progress() {
        let mut editor = editor();
        let area = Rect::new(48, 52, 431, 174);
        place(&mut editor, area, Rgb([241, 244, 248]));
        editor.config.plain.face.size = 25.;
        editor.config.plain.align = chameleon::model::Align::Center;
        editor.config.plain.inset = 8;
        editor.restyle_plain();
        editor.refresh();
        let previous = editor.config.plain.clone();
        let original = editor.doc.source.clone();
        let old_end = editor.page.end;
        editor.sampling = true;
        editor.capturing = true;
        editor.receive(Event::Captured(None, false));
        assert!(!editor.sampling && !editor.busy && editor.plain_active);
        assert_eq!(editor.doc.source, original);
        assert_eq!(editor.target.unwrap().rect, area);
        assert_eq!(editor.page.end, old_end);
        assert_eq!(editor.config.plain, previous);
        let external = image::load_from_memory(include_bytes!("../assets/example.png"))
            .unwrap()
            .into_rgb8();
        editor.sampling = true;
        editor.capturing = true;
        let other = Target {
            rect: Rect::image(&external).shifted(690, 260),
            owner: None,
        };
        editor.receive(Event::Captured(Some((other, external)), false));
        assert!(editor.busy && editor.sampling);
        editor.wait_for_books_and_ocr();
        assert!(!editor.sampling && !editor.busy && editor.plain_active);
        editor.refresh();
        assert_eq!(editor.target.unwrap().rect, area);
        assert_eq!(editor.doc.source, original);
        assert_eq!(editor.reader.offset, 27);
        assert_eq!(editor.page.start, 27);
        assert_eq!(editor.config.plain.face.size, 16.);
        assert_eq!(editor.config.plain.align, previous.align);
        assert_eq!(editor.config.plain.inset, previous.inset);
        assert!(editor.config.plain.color.is_some());
        assert!(editor.page.end > old_end);
        assert!(editor.scan.is_none() && editor.pending_scan.is_none());
        let remembered = editor.config.plain.clone();
        editor.sampling = true;
        editor.capturing = true;
        editor.receive(Event::Captured(
            Some((other, RgbImage::new(514, 186))),
            false,
        ));
        editor.wait_for_books_and_ocr();
        assert!(!editor.sampling && !editor.busy && editor.plain_active);
        assert_eq!(editor.target.unwrap().rect, area);
        assert_eq!(editor.doc.source, original);
        assert_eq!(editor.reader.offset, 27);
        assert_eq!(editor.config.plain, remembered);
    }
}
