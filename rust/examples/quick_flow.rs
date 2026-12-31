//! Exercise the ordinary tray -> selector result -> real OCR -> overlay path
//! on a noninteractive test desktop. Never request pixels from another app.
#![cfg(not(test))]
extern crate chameleon as product;
extern crate self as chameleon;
pub use product::*;
#[path = "../src/app.rs"]
mod app;
#[path = "../src/cpu_painter.rs"]
mod cpu_painter;
#[path = "../src/native_ui.rs"]
mod native_ui;
fn work_area() -> egui::Vec2 {
    egui::vec2(1320., 940.)
}
#[path = "../src/ui.rs"]
mod ui;
use anyhow::{Result, ensure};
use eframe::egui;
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
    time::Instant,
};

static SAMPLES: AtomicUsize = AtomicUsize::new(0);
fn isolated() -> Result<PathBuf> {
    use windows_sys::Win32::System::{StationsAndDesktops::*, Threading::GetCurrentThreadId};
    let marker = std::env::var("CHAMELEON_QUICK_TEST")?;
    let mut name = [0u16; 128];
    let mut len = 0;
    let ok = unsafe {
        GetUserObjectInformationW(
            GetThreadDesktop(GetCurrentThreadId()),
            UOI_NAME,
            name.as_mut_ptr().cast(),
            size_of_val(&name) as u32,
            &mut len,
        )
    };
    ensure!(
        ok != 0
            && marker.starts_with("ChameleonQuickTest")
            && marker
                == String::from_utf16(&name[..name.iter().position(|&x| x == 0).unwrap_or(0)])?
            && !product::desktop::privacy::input_desktop(),
        "use tools/quick_flow.py on a private desktop"
    );
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap());
    ensure!(fs::read_to_string(dir.join("only-this-desktop.txt"))? == marker);
    Ok(dir)
}
pub mod desktop {
    use crate::{Ordering, SAMPLES, fs, isolated, model::Rect};
    use anyhow::Result;
    use image::RgbImage;
    pub use product::desktop::*;
    use std::sync::atomic::AtomicBool;
    pub fn select_for_reader(
        cancel: &AtomicBool,
        snap: bool,
        owner: &mut Option<Anchor>,
    ) -> Result<Option<(Rect, RgbImage)>> {
        let selection = select_quick(cancel, snap)?;
        *owner = selection.as_ref().and_then(|(rect, _)| Anchor::at(*rect));
        Ok(selection)
    }
    pub fn select_quick(cancel: &AtomicBool, _snap: bool) -> Result<Option<(Rect, RgbImage)>> {
        let root = isolated()?;
        let id = SAMPLES.fetch_add(1, Ordering::AcqRel);
        let img = if id == 0 && root.join("panel.png").is_file() {
            image::open(root.join("panel.png"))?.into_rgb8()
        } else {
            image::load_from_memory(include_bytes!("../assets/example.png"))?.into_rgb8()
        };
        // A repeated crop can complete from cache before the progress
        // window is even needed. Use a fresh scale for mid-scan cancellation.
        let img = if root.join("other-scale").exists() {
            image::imageops::resize(
                &img,
                img.width() * 3 / 2,
                img.height() * 3 / 2,
                image::imageops::FilterType::Triangle,
            )
        } else {
            img
        };
        fs::write(
            root.join(format!("capture-{id}")),
            format!("100 120 {} {}", img.width(), img.height()),
        )?;
        if root.join("cancel-once").is_file() {
            return Ok(None);
        }
        if root.join("delay").is_file() {
            for _ in 0..400 {
                if cancel.load(Ordering::Acquire) {
                    return Ok(None);
                }
                if !root.join("delay").is_file() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        let area = Rect::image(&img).shifted(100, 120);
        let img = if root.join("blank").is_file() {
            RgbImage::from_pixel(img.width(), img.height(), image::Rgb([254; 3]))
        } else {
            img
        };
        Ok(Some((area, img)))
    }
    pub fn select_at(
        _c: &AtomicBool,
        _s: bool,
        _r: Option<Rect>,
    ) -> Result<Option<(Rect, RgbImage)>> {
        anyhow::bail!("unexpected reposition")
    }
    pub fn capture(_r: Rect) -> Result<RgbImage> {
        anyhow::bail!("no live desktop capture in this test")
    }
}
// A separate private test invokes the real shell picker but never selects
// or records a file. It sends messages only to its own application's HWNDs.
struct PickerProbe {
    editor: app::Editor,
    base: PathBuf,
    round: usize,
}
impl eframe::App for PickerProbe {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.editor.update(ctx, frame);
        ctx.request_repaint_after(std::time::Duration::from_millis(40));
        if self.round >= 3 || !self.base.join(format!("request-{}", self.round)).is_file() {
            return;
        }
        isolated().unwrap();
        let none = self.editor.file_picker(|picker| {
            let picker = picker
                .set_directory(self.base.join("test-documents"))
                .set_title(format!("Chameleon private picker {}", self.round))
                .add_filter("Test", &["chameleontest"]);
            match self.round {
                0 => picker.pick_file().is_none(),
                1 => picker.pick_files().is_none(),
                _ => picker
                    .set_file_name("sample.chameleontest")
                    .save_file()
                    .is_none(),
            }
        });
        assert!(none);
        fs::write(
            self.base.join(format!("closed-{}", self.round)),
            b"cancelled",
        )
        .unwrap();
        self.round += 1;
    }
}
// The probe watches only this application's own rendered frames on the
// isolated test desktop. It never obtains a desktop device context.
struct ReviewProbe {
    editor: app::Editor,
    base: PathBuf,
    prior: Option<(usize, usize)>,
    sent: Option<&'static str>,
    sample_test: bool,
    score_shown: Option<Instant>,
    click: Option<(egui::Pos2, bool)>,
}
impl ReviewProbe {
    // Style-sheet controls are in the main viewport. The Python driver
    // sends toolbar input to the separate owned window.
    fn free_input(&mut self, input: &mut egui::RawInput) {
        use egui::{Event, Modifiers, MouseWheelUnit, PointerButton};
        let request = self.base.join("pointer");
        if let Some((pos, wheel)) = self.click.take() {
            input.events.push(Event::PointerMoved(pos));
            if wheel {
                input.events.push(Event::MouseWheel {
                    unit: MouseWheelUnit::Line,
                    delta: egui::vec2(0., -1.),
                    modifiers: Modifiers::NONE,
                });
            } else {
                for pressed in [true, false] {
                    input.events.push(Event::PointerButton {
                        pos,
                        pressed,
                        button: PointerButton::Primary,
                        modifiers: Modifiers::NONE,
                    });
                }
            }
            fs::remove_file(request).unwrap();
        } else if let Ok(s) = fs::read_to_string(request) {
            let mut parts = s.split_whitespace();
            let pos = egui::pos2(
                parts.next().unwrap().parse().unwrap(),
                parts.next().unwrap().parse().unwrap(),
            );
            input.events.push(Event::PointerMoved(pos));
            self.click = Some((pos, parts.next() == Some("wheel")));
        }
    }
    fn free_frame(&mut self, ctx: &egui::Context) {
        let e = &self.editor;
        assert!(!e.plain_active && !e.inline_scan && e.target.is_none());
        let ready = self.base.join("ready");
        if !e.book_loading && !ready.exists() {
            fs::write(ready, serde_json::to_vec(&e.config.free).unwrap()).unwrap();
        }
        if e.view.pocket.is_none() {
            return;
        }
        // Any accidental scroll while editing opacity, or a reader reset
        // on sample/cancel, would lose the nonzero synthetic bookmark.
        assert_eq!(e.reader.offset, e.config.bookmarks["builtin-journey"]);
        let opened = self.base.join("free-opened");
        if !opened.exists() && (ctx.screen_rect().width() - 489.).abs() < 2. {
            fs::write(opened, e.reader.offset.to_string()).unwrap();
        }
        if SAMPLES.load(Ordering::Acquire) == 2 && !e.hidden() && !e.busy {
            let restored = self.base.join("sample-cancelled");
            if !restored.exists() {
                assert!(e.free_sample.is_some());
                fs::write(
                    restored,
                    serde_json::to_vec(&(&e.config.free, e.reader.offset)).unwrap(),
                )
                .unwrap();
            }
        }
        let Some((sample, score)) = &e.free_sample else {
            return;
        };
        let out = self.base.join("applied");
        if !out.exists() {
            assert_eq!(*sample, e.config.free.style);
            assert!(score.is_finite() && *score > 0. && *score <= 1.);
            fs::write(out, serde_json::to_vec(&(score, sample)).unwrap()).unwrap();
        }
        // Count the frames that actually paint the score in the header.
        // The settings sheet also shows the score, but remains open longer.
        let expired = self.base.join("expired");
        if expired.exists() {
            return;
        }
        let shown = e
            .view
            .pocket
            .as_ref()
            .is_some_and(|v| v.toolbar_has_score());
        if shown {
            self.score_shown.get_or_insert_with(Instant::now);
        } else if let Some(started) = self.score_shown {
            fs::write(expired, started.elapsed().as_secs_f64().to_string()).unwrap();
        }
    }
}
impl eframe::App for ReviewProbe {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, input: &mut egui::RawInput) {
        if self.sample_test {
            self.free_input(input);
        }
        if self.editor.inline_scan && self.base.join("cancel-scan").is_file() {
            // The private desktop never receives a real Esc. Use the exact
            // cancellation token written by the native progress window.
            self.editor.cancel.store(true, Ordering::Release);
            fs::remove_file(self.base.join("cancel-scan")).unwrap();
        }
        for (name, key, command) in [
            ("accept", egui::Key::Enter, true),
            ("abort", egui::Key::Escape, false),
            ("free", egui::Key::F6, false),
        ] {
            let flag = self.base.join(name);
            if !flag.is_file() {
                continue;
            }
            fs::remove_file(flag).unwrap();
            let m = egui::Modifiers {
                ctrl: command,
                command,
                ..Default::default()
            };
            input.modifiers = m;
            for pressed in [true, false] {
                input.events.push(egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed,
                    repeat: false,
                    modifiers: m,
                });
            }
        }
    }
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.editor.update(ctx, frame);
        // Only poll when this test drives egui input using private files.
        // Direct reading must finish with its own production wake-ups.
        if self.sample_test || self.editor.config.review_first {
            ctx.request_repaint_after(std::time::Duration::from_millis(30));
        }
        assert!(
            self.editor.scan_preview.is_none(),
            "unexpected full-screen scan preview"
        );
        if self.sample_test {
            self.free_frame(ctx);
            return;
        }
        let e = &self.editor;
        if e.config.review_first
            && e.home
            && e.hidden()
            && !e.busy
            && e.live_home.is_some()
            && e.dialog == app::Dialog::None
            && !self.base.join("at-home").exists()
        {
            // The live layer still owns the measured document. Check its row
            // count after it hands the selection back for the next capture.
            fs::write(self.base.join("at-home"), b"reading").unwrap();
        }
        if e.return_to_reading {
            let name = match e.dialog {
                app::Dialog::Library => Some("shelf"),
                app::Dialog::Settings => Some("prefs"),
                _ => None,
            };
            if let Some(name) = name
                && !self.base.join(name).exists()
            {
                fs::write(self.base.join(name), b"ok").unwrap();
            }
        }
        if let Some(name) = self.sent
            && let Some(image) = ctx.input(|i| {
                i.events.iter().find_map(|x| match x {
                    egui::Event::Screenshot { image, .. } => Some(image.clone()),
                    _ => None,
                })
            })
        {
            let rgba = image
                .pixels
                .iter()
                .flat_map(|p| p.to_array())
                .collect::<Vec<_>>();
            image::save_buffer(
                self.base.join(name),
                &rgba,
                image.width() as u32,
                image.height() as u32,
                image::ColorType::Rgba8,
            )
            .unwrap();
            self.sent = None;
        }
        if e.inline_scan {
            assert!(e.busy && !desktop::editor_open(e.free_hwnd()) && !e.hidden());
            if self.prior != Some(e.progress) {
                use std::io::Write;
                let mut f = fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(self.base.join("progress.txt"))
                    .unwrap();
                let (at, total) = e.progress;
                writeln!(f, "{at} {total}").unwrap();
                self.prior = Some(e.progress);
            }
        } else if self.prior.take().is_some()
            || (!e.busy && e.message.contains("未识别到正文") && self.base.join("blank").exists())
        {
            assert!(!e.busy);
            let sample = SAMPLES.load(Ordering::Acquire) - 1;
            let path = self.base.join(format!("finished-{sample}"));
            if path.exists() {
                return;
            }
            let status = serde_json::json!({
                "rows":e.doc.lines.len(),
                "cancelled":e.cancel.load(Ordering::Acquire),
                "empty":e.message.contains("未识别到正文"),
                "editor":desktop::editor_open(e.free_hwnd()),
                "reader":e.hidden(),
            });
            fs::write(path, status.to_string()).unwrap();
        }
        if e.config.review_first
            && !e.busy
            && !e.hidden()
            && !e.home
            && !e.view.row_boxes.is_empty()
            && !self.base.join("rows").exists()
        {
            assert!(e.target.is_some() && e.view.rail_rect.is_some() && !e.view.frames_hidden);
            assert!(e.view.on_screen.len() == e.doc.lines.len() && !e.doc.lines.is_empty());
            fs::write(self.base.join("rows"), e.doc.lines.len().to_string()).unwrap();
            self.sent = Some("review.png");
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
        }
    }
    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        self.editor.on_exit(gl);
    }
}

fn main() -> Result<()> {
    let root = isolated()?;
    std::panic::set_hook(Box::new(move |p| {
        let _ = fs::write(root.join("panic.txt"), p.to_string());
    }));
    desktop::dpi_aware();
    if isolated()?.join("native-flow").is_file() {
        let vp = egui::ViewportBuilder::default()
            .with_title("Chameleon · Quick probe")
            .with_decorations(false)
            .with_inner_size([1050., 720.])
            .with_visible(false);
        return native_ui::run(vp, None);
    }
    eframe::run_native(
        "Chameleon · Quick probe",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_decorations(false)
                .with_inner_size([1050., 720.]),
            renderer: eframe::Renderer::Glow,
            ..Default::default()
        },
        Box::new(|cc| {
            let editor = app::Editor::new(cc, None)?;
            let base = isolated()?;
            if base.join("test-documents").is_dir() {
                Ok(Box::new(PickerProbe {
                    editor,
                    base,
                    round: 0,
                }) as Box<dyn eframe::App>)
            } else {
                let sample_test = base.join("resample-test").is_file();
                assert_eq!(
                    editor.config.review_first,
                    base.join("review-test").is_file()
                );
                Ok(Box::new(ReviewProbe {
                    editor,
                    base,
                    prior: None,
                    sent: None,
                    sample_test,
                    score_shown: None,
                    click: None,
                }) as Box<dyn eframe::App>)
            }
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}
