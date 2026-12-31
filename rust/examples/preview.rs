//! Export only 变色龙's own editor graphics, with the built-in synthetic sample.
#[path = "../src/app.rs"]
mod app;
#[path = "../src/cpu_painter.rs"]
mod cpu_painter;
#[path = "../src/ui.rs"]
mod ui;
use eframe::egui;
use std::time::Duration;

struct Preview {
    editor: app::Editor,
    frame: u32,
    exercise: bool,
    diagnostics: bool,
    gallery: bool,
    row_tools: bool,
    regions_preview: bool,
    free_preview: bool,
    idle: Option<std::time::Instant>,
    cached_ms: u64,
    initial_end: usize,
    round: usize,
    driver: Option<std::thread::JoinHandle<()>>,
    hwnd: isize,
}
const ROUNDS: &[&str] = &[
    "hotkey",
    "tray-sync",
    "tray-post",
    "tray-double",
    "taskbar",
    "relaunch",
    "tray-keyboard",
    "taskbar",
    "tray-sync",
];
// Only the host identity is synthetic. Both images come from the same
// saved, rendered selection as in the production scene list.
fn sample_window(e: &mut app::Editor, i: usize, exe: &str, title: &str) {
    use app::workspace::Preview;
    let item = &mut e.config.scenes[i];
    let mut saved = serde_json::to_value(&item.place).unwrap();
    saved["app"] = exe.into();
    saved["class"] = "Chameleon.Gallery.Host".into();
    item.place = serde_json::from_value(saved).unwrap();
    item.structure = Some(chameleon::locator::LayoutMemory::from_document(&e.doc, 96));
    let old = item.preview_id.unwrap();
    let mut preview = Preview::load(old).unwrap();
    preview.title = title.to_owned();
    item.preview_id = Some(preview.save().unwrap());
    Preview::forget(old).unwrap();
}

fn check_scene_previews(e: &mut app::Editor) {
    use app::workspace::Preview;
    let first = e.config.scenes[0].preview_id.unwrap();
    let preview = Preview::load(first).unwrap();
    assert!(preview.title.contains("哔哩哔哩"));
    let (w, h) = e.doc.source.dimensions();
    assert_eq!(preview.pair.dimensions(), (w, h * 2));
    let before = image::imageops::crop_imm(&preview.pair, 0, 0, w, h).to_image();
    let after = image::imageops::crop_imm(&preview.pair, 0, h, w, h).to_image();
    assert_eq!(before, e.doc.source);
    e.seek(322);
    let replacement = chameleon::reader::render_with_quality(
        &e.doc,
        &e.page,
        chameleon::reader::Mode::Replace,
        e.config.reading.quality,
    );
    assert_eq!(after, replacement);
    assert_ne!(after, before);
    e.seek(114);
    e.set_scene_from_current(0);
    let updated = e.config.scenes[0].preview_id.unwrap();
    assert_ne!(first, updated);
    assert!(Preview::load(first).is_none());
    assert_ne!(Preview::load(updated).unwrap().pair, preview.pair);
    e.remove_scene_preview(0);
    assert!(Preview::load(updated).is_none() && e.config.scenes[0].preview_id.is_none());
    let second = e.config.scenes[1].preview_id.unwrap();
    e.remove_scene(1);
    assert!(Preview::load(second).is_none() && e.config.scenes.len() == 1);
}
impl Preview {
    fn free_input(&self, input: &mut egui::RawInput) {
        use egui::{Event, Key, Modifiers, pos2};
        if self.round == 0 || self.round == 2 {
            input.events.push(Event::PointerMoved(pos2(65., 7.)));
        }
        if self.round == 1 && self.frame <= 2 {
            use windows_sys::{Win32::UI::WindowsAndMessaging::*, core::w};
            let scale = self.editor.ctx.pixels_per_point();
            let packed = ((21. * scale).round() as isize) << 16 | (294. * scale).round() as isize;
            unsafe {
                let h = FindWindowW(w!("Chameleon.FreeRail"), w!("变色龙 · 自由窗工具栏"));
                assert!(!h.is_null() && GetWindow(h, GW_OWNER) == self.hwnd as _);
                SendMessageW(h, WM_MOUSEMOVE, 0, packed);
                if self.frame == 2 {
                    SendMessageW(h, WM_LBUTTONDOWN, 1, packed);
                    SendMessageW(h, WM_LBUTTONUP, 0, packed);
                }
            }
        } else if matches!(self.round, 3 | 5 | 7 | 10) {
            input.events.push(Event::PointerGone);
        } else if self.round == 4 {
            input.events.push(Event::PointerMoved(pos2(88., 53.)));
        } else if self.round == 6 {
            input.events.push(Event::PointerMoved(pos2(
                88.,
                if self.frame == 0 { 60. } else { 21. },
            )));
        } else if self.frame == 0 && matches!(self.round, 2 | 9 | 11) {
            for pressed in [true, false] {
                input.events.push(Event::Key {
                    key: if self.round != 11 {
                        Key::Escape
                    } else {
                        Key::F6
                    },
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                });
            }
        }
    }

    fn free_frame(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        use egui::{ViewportCommand, vec2};
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        let e = &mut self.editor;
        ctx.request_repaint_after(Duration::from_millis(35));
        if self.round == 0 && self.frame == 0 {
            if e.busy || e.hidden() {
                eframe::App::update(e, ctx, frame);
                return;
            }
            e.config.theme = app::Theme::Light;
            e.config.hover_only = false;
            e.config.reading.hover_delay_ms = 0;
            e.config.free = Default::default();
            e.title = "城南旧巷".into();
            e.chapters = vec![(0, "第三章  转角的书店".into())];
            let (measured, confidence) =
                chameleon::plain::measure_sample(&e.doc).expect("sample from built-in page");
            e.free_sample = Some((measured.clone(), confidence));
            ui::pocket::apply_sample(e, measured);
            e.reader = chameleon::reader::Reader::new(
                &"走过长长的石板路，转角的书店还亮着灯。窗台上摆着一只旧闹钟，搪瓷表盘已经泛黄。她推开门，风铃撞出一串清脆的声音。店主从书架后探出头来，笑着朝窗边一指，那里放着一叠刚刚拆封的旧书。".repeat(70),
                true,
            );
            e.reader.seek(e.reader.text.len() / 5);
            ui::pocket::enter(e);
        }
        if self.round == 2 && self.frame == 1 {
            e.config.theme = app::Theme::Dark;
            e.config.free.opacity = 55;
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(319., 98.)));
        }
        if self.round == 3 {
            e.config.hover_only = true;
        }
        if self.round == 5 {
            e.config.hover_only = false;
        }
        if self.frame == 1 && matches!(self.round, 5 | 7 | 10) {
            std::thread::sleep(Duration::from_millis(110));
        }
        if self.frame == 0 && self.round == 8 {
            e.action(chameleon::desktop::Action::Contents);
        }
        eframe::App::update(e, ctx, frame);
        if self.frame == 6 {
            let h = self.hwnd as _;
            let flags = unsafe { GetWindowLongPtrW(h, GWL_EXSTYLE) as u32 };
            let (mut key, mut alpha, mut attr) = (0, 0, 0);
            unsafe { GetLayeredWindowAttributes(h, &mut key, &mut alpha, &mut attr) };
            log(&format!(
                "free frame {} {:?}, native flags {flags:x}, opacity {alpha}",
                self.round,
                ctx.screen_rect().size()
            ));
            assert_eq!(flags & WS_EX_TRANSPARENT, 0);
            use windows_sys::Win32::Graphics::Dwm::{
                DWMWA_NCRENDERING_ENABLED, DwmGetWindowAttribute,
            };
            let mut nc = 0u32;
            if unsafe {
                DwmGetWindowAttribute(
                    h,
                    DWMWA_NCRENDERING_ENABLED as u32,
                    (&mut nc as *mut u32).cast(),
                    4,
                )
            } >= 0
            {
                log(&format!(
                    "free frame {}, nonclient rendering {nc}",
                    self.round
                ));
                if self.round != 11 {
                    assert_eq!(nc, 0);
                }
            }
            if self.round >= 5 {
                use windows_sys::Win32::Foundation::{POINT, RECT};
                let mut rect = RECT::default();
                assert_ne!(unsafe { GetWindowRect(h, &mut rect) }, 0);
                let hit = |y: f32| unsafe {
                    WindowFromPoint(POINT {
                        x: rect.left + 40,
                        y: rect.top + (y * ctx.pixels_per_point()).round() as i32,
                    }) == h
                };
                log(&format!(
                    "header round {} owns header={} body={}",
                    self.round,
                    hit(21.),
                    hit(62.)
                ));
                assert!(hit(21.) && hit(62.));
            }
            if self.round == 11 {
                assert!(e.view.pocket.is_none());
                assert_eq!(flags & (WS_EX_LAYERED | WS_EX_TOPMOST), 0);
                assert!(ctx.screen_rect().width() > 740.);
                self.frame += 1;
                ctx.send_viewport_cmd(ViewportCommand::Close);
                return;
            }
            assert_ne!(flags & WS_EX_TOPMOST, 0);
            assert_ne!(flags & WS_EX_LAYERED, 0);
            assert_eq!(
                alpha,
                match self.round {
                    0 | 1 => 224,
                    3 => 1,
                    _ => 140,
                }
            );
            match self.round {
                0 => assert!((107.0..=111.0).contains(&ctx.screen_rect().height())),
                1 => assert!(ctx.screen_rect().height() >= 330.),
                2 => assert!(ctx.screen_rect().width() < 325. && e.dark),
                _ => {
                    self.frame = 0;
                    self.round += 1;
                    return;
                }
            }
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(Default::default()));
        }
        self.frame += 1;
        if let Some(image) = ctx.input(|i| {
            i.events.iter().find_map(|evt| match evt {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        }) {
            let name = ["free-mode", "free-settings", "free-compact"][self.round];
            let mut pixels = Vec::new();
            if self.round != 1 {
                let (w, _h, toolbar) = self
                    .editor
                    .view
                    .pocket
                    .as_ref()
                    .unwrap()
                    .toolbar_pixels()
                    .expect("detached toolbar");
                assert_eq!(w as usize, image.width());
                for pixel in toolbar {
                    let [_, r, g, b] = pixel.to_be_bytes();
                    pixels.extend([r, g, b, 255]);
                }
            }
            pixels.extend(image.pixels.iter().flat_map(|p| p.to_array()));
            let dest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(format!("reports/{name}.png"));
            image::save_buffer(
                dest,
                &pixels,
                image.width() as _,
                (pixels.len() / (4 * image.width())) as _,
                image::ColorType::Rgba8,
            )
            .unwrap();
            self.frame = 0;
            self.round += 1;
        }
    }

    // All artwork is local. Keep the screen under test entirely outside
    // the system's active desktop and never activate a real capture.
    fn plain_frame(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        use chameleon::{analysis, model::Rect, plain, review};
        use image::{Rgb, RgbImage};
        let e = &mut self.editor;
        if self.frame == 0 {
            match self.round {
                0 => {
                    let page = RgbImage::from_pixel(532, 206, Rgb([254, 254, 254]));
                    e.home = false;
                    e.plain_active = true;
                    e.config.shortcuts = app::Settings::default().shortcuts;
                    e.config.plain = plain::Style::default();
                    e.config.plain.inset = 14;
                    e.config.plain.line_gap = 10;
                    e.target = Some(app::Target {
                        rect: Rect::image(&page),
                        owner: None,
                    });
                    e.doc = plain::document(page, &e.config.plain);
                    e.restyle_plain();
                }
                1 => {
                    let mut ocr = analysis::open_ocr().unwrap();
                    let src =
                        image::load_from_memory(include_bytes!("../tests/multiface/board.png"))
                            .unwrap()
                            .into_rgb8();
                    let mut sample = analysis::analyze(
                        &mut ocr,
                        src,
                        false,
                        &std::sync::atomic::AtomicBool::new(false),
                        |_, _| {},
                    )
                    .unwrap();
                    review::inspect(&mut sample);
                    let (mut style, score) = plain::measure_sample(&sample).expect("source sample");
                    assert!(style.color.is_some());
                    style.inset = e.config.plain.inset;
                    e.plain_sample = Some((style.clone(), score));
                    e.config.plain = style;
                    e.restyle_plain();
                }
                2 => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(752., 440.)));
                    e.doc.source = RgbImage::from_fn(532, 206, |x, y| {
                        let n = ((x + 2 * y) % 120 / 6) as u8;
                        Rgb([22 + n, 26 + n, 33 + n])
                    });
                    e.config.plain.color = None;
                    e.config.reading.opacity = 75;
                    e.restyle_plain();
                }
                _ => unreachable!(),
            }
        }
        eframe::App::update(e, ctx, frame);
        if self.frame == 6 {
            assert!(
                e.plain_active
                    && e.doc
                        .lines
                        .iter()
                        .all(|l| l.manual && l.erase.is_empty() && l.fill.is_empty())
            );
            assert!(e.page.end > 0 && !e.doc.lines.is_empty() && e.reader.offset == 0);
            let (ink, fg) = plain::overlay_ink(&e.doc, &e.page).unwrap();
            assert!(ink.as_raw().iter().any(|&a| a > 0) && ink.as_raw().contains(&0));
            if self.round == 2 {
                assert!(fg[0] > 128);
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
        }
        self.frame += 1;
        if let Some(result) = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        }) {
            let name = ["plain-area", "plain-sample", "plain-compact"][self.round];
            let pixels: Vec<_> = result.pixels.iter().flat_map(|p| p.to_array()).collect();
            let dest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(format!("reports/{name}.png"));
            image::save_buffer(
                dest,
                &pixels,
                result.width() as _,
                result.height() as _,
                image::ColorType::Rgba8,
            )
            .unwrap();
            if self.round == 2 {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
            self.frame = 0;
            self.round += 1;
        }
        ctx.request_repaint_after(Duration::from_millis(35));
    }
}
impl eframe::App for Preview {
    fn raw_input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        if self.free_preview {
            self.free_input(input);
            return;
        }
        if self.regions_preview {
            self.region_input(input);
            return;
        }
        if self.row_tools {
            self.row_action(input);
            return;
        }
        if self.gallery
            && self.round == 3
            && (7..=10).contains(&self.frame)
            && std::env::args().any(|s| s == "--scene-preview")
        {
            let rect = ctx
                .read_response(egui::Id::new(("scene-preview", 0usize)))
                .unwrap()
                .rect;
            let pos = rect.center();
            input.events.push(egui::Event::PointerMoved(pos));
            if self.frame == 8 {
                // Deliver a short click even on an inactive desktop where the
                // interval between two rendered frames may exceed one second.
                for pressed in [true, false] {
                    input.events.push(egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    });
                }
            }
        }
        if self.gallery && self.round == 21 && (9..=12).contains(&self.frame) {
            let pos = ctx.screen_rect().right_bottom() - egui::vec2(126., 39.);
            input.events.push(egui::Event::PointerMoved(pos));
            if self.frame == 10 || self.frame == 11 {
                input.events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: self.frame == 10,
                    modifiers: egui::Modifiers::NONE,
                })
            }
        }
    }
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if self.free_preview {
            self.free_frame(ctx, frame);
            return;
        }
        if std::env::args().any(|s| s == "--plain") {
            self.plain_frame(ctx, frame);
            return;
        }
        if std::env::args().any(|s| s == "--welcome") {
            self.editor.config.shortcuts = app::Settings::default().shortcuts;
        }
        self.editor.update(ctx, frame);
        if self.regions_preview {
            self.region_frame(ctx);
            return;
        }
        if self.row_tools {
            self.row_frame(ctx);
            return;
        }
        if self.idle.is_some() {
            self.idle_frame(ctx);
            return;
        }
        if self.gallery {
            self.gallery_frame(ctx);
            return;
        }
        if !self.editor.busy && !self.editor.hidden() {
            if self.diagnostics && !self.sample_ready() {
                ctx.request_repaint_after(Duration::from_millis(70));
                return;
            }
            self.frame += 1;
            if self.frame == 1 && self.round == 0 && self.exercise {
                assert!(self.editor.keys.failed().is_empty());
            }
            if self.frame == (if self.diagnostics { 28 } else { 4 }) && self.round == 0 {
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
            }
            if self.exercise && self.round > 0 {
                if let Some(driver) = self.driver.take() {
                    driver.join().unwrap();
                }
                assert!(self.initial_end > 0);
                assert_eq!(self.editor.reader.offset, self.initial_end);
                assert!(chameleon::desktop::editor_open(self.hwnd));
                assert!(self.editor.page.rows[1].keep);
                assert_eq!(self.editor.doc.lines[2].tune.limit, 7);
                assert_eq!(self.editor.doc.lines.len(), 5);
                if self.round < ROUNDS.len() {
                    self.begin();
                    return;
                }
                let result = serde_json::json!({"ok":true,"source":"embedded demo","body_char_offset":self.initial_end,"editor_restored":true,"real_desktop_capture":false,"return_paths":ROUNDS,"kept_row":2,"preserved_limit":7});
                std::fs::write(
                    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("reports/editor-flow.json"),
                    result.to_string(),
                )
                .unwrap();
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        let captured = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(img) = captured {
            let rgba: Vec<u8> = img.pixels.iter().flat_map(|v| v.to_array()).collect();
            let target =
                std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(if self.diagnostics {
                    "reports/diagnostics.png"
                } else {
                    if std::env::args().any(|s| s == "--welcome") {
                        "reports/welcome.png"
                    } else {
                        "reports/editor.png"
                    }
                });
            image::save_buffer(
                target,
                &rgba,
                img.width() as _,
                img.height() as _,
                image::ColorType::Rgba8,
            )
            .unwrap();
            if self.exercise {
                use chameleon::model::Rect;
                self.editor.doc.lines[1].tune.enabled = false;
                self.editor.doc.lines[2].tune.limit = 7;
                self.editor.refresh();
                self.initial_end = self.editor.page.end;
                self.editor.target = Some(app::Target {
                    rect: Rect::new(-31000, -31000, 514, 186),
                    owner: None,
                });
                self.begin();
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        if !self.editor.hidden() {
            ctx.request_repaint_after(Duration::from_millis(80));
        }
    }
}

impl Preview {
    // Start with the checked-in five-line example. Draw two areas that
    // deliberately omit its middle line and use the real background OCR job.
    fn region_input(&self, input: &mut egui::RawInput) {
        use egui::{Event, Modifiers, PointerButton, vec2};
        let a = &self.editor;
        if a.busy || a.book_loading {
            return;
        }
        let Some((sheet, scale)) = a.view.last_bounds else {
            return;
        };
        let pos = |x: f32, y: f32| sheet.min + vec2(x, y) * scale;
        let press = |pos, pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        let events = &mut input.events;
        match (self.round, self.frame) {
            (0, 2) => {
                let p = a.view.region_button.expect("manual region action").center();
                events.extend([Event::PointerMoved(p), press(p, true), press(p, false)]);
            }
            (0, 4..=6) | (0, 8..=10) => {
                let (start, end) = if self.frame < 8 {
                    (pos(12., 17.), pos(412., 77.))
                } else {
                    (pos(12., 107.), pos(412., 170.))
                };
                match self.frame % 4 {
                    0 => events.extend([Event::PointerMoved(start), press(start, true)]),
                    1 => events.push(Event::PointerMoved(end)),
                    _ => events.push(press(end, false)),
                }
            }
            (0, 11) => events.push(Event::PointerGone),
            (1, 2) if a.view.choosing_regions() => {
                for pressed in [true, false] {
                    events.push(Event::Key {
                        key: egui::Key::Enter,
                        physical_key: None,
                        repeat: false,
                        pressed,
                        modifiers: Modifiers::NONE,
                    });
                }
            }
            _ => {}
        }
    }

    fn region_frame(&mut self, ctx: &egui::Context) {
        assert!(!chameleon::desktop::privacy::input_desktop());
        ctx.request_repaint_after(Duration::from_millis(30));
        let a = &mut self.editor;
        if a.busy || a.view.last_bounds.is_none() {
            return;
        }
        if self.frame == 0 && self.round == 0 {
            a.config.shortcuts = app::Settings::default().shortcuts;
            a.target = Some(app::Target {
                rect: chameleon::model::Rect::image(&a.doc.source),
                owner: None,
            });
            self.initial_end = a.reader.offset;
        }
        if self.frame == 14 {
            if self.round == 0 {
                assert!(a.view.choosing_regions());
                assert_eq!(a.doc.lines.len(), 5);
            } else {
                assert!(!a.view.choosing_regions(), "{}", a.message);
                assert_eq!(a.view.committed_regions().len(), 2);
                assert_eq!(a.reader.offset, self.initial_end);
                assert_eq!(a.doc.lines.len(), 4);
                assert!(
                    a.doc
                        .lines
                        .iter()
                        .all(|l| l.tune.enabled && l.tune.coherent)
                );
                assert!(a.target.is_some());
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
        }
        self.frame += 1;
        let image = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(image) = image {
            let name = ["regions-edit.png", "regions-result.png"][self.round];
            let pixels: Vec<_> = image.pixels.iter().flat_map(|p| p.to_array()).collect();
            let to = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("reports")
                .join(name);
            image::save_buffer(
                to,
                &pixels,
                image.width() as _,
                image.height() as _,
                image::ColorType::Rgba8,
            )
            .unwrap();
            self.frame = 0;
            self.round += 1;
            if self.round == 2 {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    // All events are local to this eframe instance on the isolated desktop.
    fn row_action(&self, input: &mut egui::RawInput) {
        use egui::{Event, Modifiers, PointerButton, vec2};
        let row = |n| {
            self.editor
                .view
                .row_boxes
                .iter()
                .find(|r| r.0 == n)
                .unwrap()
                .1
        };
        let mut mods = Modifiers::NONE;
        let pos = match (self.round, self.frame) {
            (0, 3) => row(0).left_bottom() + vec2(20., -15.),
            (0, 5) => row(1).right_bottom() - vec2(126., 16.),
            (1, 2) => row(1).min + vec2(97., 16.),
            (1, 4) => {
                mods = Modifiers::COMMAND;
                row(2).min + vec2(97., 16.)
            }
            (2, 2) | (2, 6) => row(0).right_top() + vec2(-16., 16.),
            (2, 4) => row(0).min + vec2(91., 16.),
            (_, 7) => {
                input.events.push(Event::PointerGone);
                return;
            }
            _ => return,
        };
        input.modifiers = mods;
        input.events.push(Event::PointerMoved(pos));
        for pressed in [true, false] {
            input.events.push(Event::PointerButton {
                pos,
                pressed,
                modifiers: mods,
                button: PointerButton::Primary,
            });
        }
    }
    fn row_frame(&mut self, ctx: &egui::Context) {
        assert!(!chameleon::desktop::privacy::input_desktop());
        ctx.request_repaint_after(Duration::from_millis(32));
        let app = &mut self.editor;
        if app.busy || app.view.row_boxes.len() < 3 {
            return;
        }
        if self.frame == 0 && self.round == 0 {
            app.config.shortcuts = app::Settings::default().shortcuts;
            let t = &mut app.doc.lines[0].tune;
            t.color = Some([40, 69, 82]);
            t.style_range(5, 9, |s| {
                s.weight = Some(700);
                s.color = Some([26, 112, 95]);
            });
            app.change();
        }
        if self.frame == 8 {
            assert!(app.view.row_boxes[1].1.top() - app.view.row_boxes[0].1.top() >= 158.);
            if self.round == 0 {
                assert!(app.doc.lines[1].tune.coherent);
            }
            if self.round == 2 {
                assert!(
                    app.doc.lines[1..3]
                        .iter()
                        .all(|l| l.tune.color == Some([40, 69, 82]))
                );
                assert!(app.doc.lines[3].tune.color.is_none());
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
        }
        self.frame += 1;
        let image = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(image) = image {
            let name = ["row-tools", "row-multi", "row-brush"][self.round];
            let pixels: Vec<_> = image.pixels.iter().flat_map(|p| p.to_array()).collect();
            let to = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(format!("reports/{name}.png"));
            image::save_buffer(
                to,
                &pixels,
                image.width() as _,
                image.height() as _,
                image::ColorType::Rgba8,
            )
            .unwrap();
            if self.round == 2 {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else {
                self.round += 1;
                self.frame = 0;
            }
        }
    }

    fn idle_frame(&mut self, ctx: &egui::Context) {
        let state = std::path::PathBuf::from(std::env::var_os("CHAMELEON_IDLE_TEST").unwrap());
        ctx.request_repaint_after(Duration::from_millis(150));
        let e = &mut self.editor;
        if e.busy || chameleon::font_index::status().busy {
            return;
        }
        let elapsed = self.idle.unwrap().elapsed();
        match self.round {
            0 => {
                e.demo();
                self.round = 1
            }
            1 => {
                assert_eq!(e.doc.lines.len(), 5);
                self.idle = Some(std::time::Instant::now());
                std::fs::write(state.join("ready"), app::OCR_IDLE.as_secs().to_string()).unwrap();
                self.round = 2
            }
            2 if elapsed >= app::OCR_IDLE + Duration::from_secs(8) => {
                e.demo();
                self.round = 3;
            }
            3 => {
                let scan = e.scan.as_ref().unwrap();
                assert_eq!(scan.reused, 5);
                self.cached_ms = scan.elapsed_ms;
                self.idle = Some(std::time::Instant::now());
                std::fs::write(state.join("reused"), "5").unwrap();
                self.round = 4
            }
            4 if elapsed >= Duration::from_secs(4) => {
                e.open_path("assets/example_target.png".into());
                self.round = 5
            }
            5 => {
                let scan = e.scan.as_ref().unwrap();
                assert_eq!(scan.reused, 0);
                assert_eq!(e.doc.lines.len(), 5);
                assert!(e.doc.lines.iter().all(|l| l.tune.enabled));
                let result = serde_json::json!({"unchanged_ms":self.cached_ms,"after_reload_ms":scan.elapsed_ms,"different_frame_rows":5,"reused_rows_after_idle":5});
                std::fs::write(state.join("reloaded.json"), result.to_string()).unwrap();
                self.idle = Some(std::time::Instant::now());
                self.round = 6;
            }
            6 if elapsed >= Duration::from_secs(3) => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close)
            }
            _ => {}
        }
    }
    fn gallery_frame(&mut self, ctx: &egui::Context) {
        use app::{Dialog, workspace::SAMPLE as NOVEL};
        use chameleon::model::{Rect, Segment};
        if self.editor.busy {
            return;
        }
        let names = [
            "editor",
            "library",
            "segments",
            "scenes",
            "settings",
            "small",
            "details",
            "lines",
            "fonts",
            "home-entry",
            "proof",
            "row-list",
            "marks",
            "edit-text",
            "compact-library",
            "compact-workbench",
            "compact-details",
            "compact-settings",
            "compact-book",
            "pixel-1x",
            "pixel-source",
            "reading-menu",
            "auto-settings",
            "recent-scene",
            "mini",
            "mini-night",
            "inline-scan",
            "inline-segments",
            "inline-custom",
            "score-order",
            "inline-icons",
            "code-fonts",
            "book-search",
            "shelf-filter",
            "mini-search",
            "classics",
            "long-search",
            "long-mini",
            "novel-adaptive",
            "novel-original",
            "novel-night",
            "dense-example",
            "spacing-measured",
            "spacing-compact",
            "spacing-details",
            "spacing-diagnostics",
            "spacing-original",
            "spacing-latin",
            "spacing-settings",
            "home-light",
            "home-dark",
            "home-compact",
            "reader-light",
            "reader-tweak",
            "reader-dark",
            "reader-compact",
            "shelf-dark",
            "settings-general",
            "settings-dark",
            "settings-turn",
            "settings-keys",
            "settings-advanced",
            "settings-compact",
            "scenes-dark",
            "calibration-dark",
            "home-entry-dark",
            "mini-system-night",
            "reader-full",
            "reader-small",
            "reader-small-dark",
            "advanced-compact",
            "reader-1x",
            "reader-1x-dark",
            "shelf-light",
            "scene-new",
            "reader-buttons",
            "key-conflict",
        ];
        let e = &mut self.editor;
        let scene_test = std::env::args().any(|s| s == "--scene-preview");
        if self.frame == 0 {
            if self.round >= 49 {
                e.config.theme = if matches!(self.round, 50 | 54 | 56 | 58 | 63..=66 | 69 | 72) {
                    app::Theme::Dark
                } else {
                    app::Theme::Light
                };
            }
            match self.round {
                0 => {
                    // The exercise uses isolated test shortcuts. For the product
                    // screenshot, show the actual default key labels.
                    e.config.shortcuts = app::Settings::default().shortcuts;
                    e.open_builtin(NOVEL);
                    e.seek(114);
                    e.kind = "屏幕".into();
                    e.select_line(1);
                    e.target = Some(app::Target {
                        rect: Rect::new(10, 15, 514, 186),
                        owner: None,
                    });
                    e.refresh();
                    if scene_test {
                        e.doc.lines[0].tune.limit = 15;
                        self.round = 3;
                        ctx.request_repaint();
                        return;
                    }
                }
                1 => {
                    e.config.marks.insert(NOVEL.into(), vec![0, 114, 502]);
                    e.dialog = Dialog::Library
                }
                2 => {
                    e.select_line(0);
                    e.view.range = Some((2, 6));
                    chameleon::reader::set_segment(
                        &mut e.doc.lines[0].tune,
                        Segment {
                            start: 2,
                            end: 6,
                            percent: 90,
                            transparent: false,
                        },
                    );
                    e.change();
                    e.dialog = Dialog::None;
                }
                3 => {
                    e.scene_dialog();
                    e.scene_name = "微信读书群".into();
                    e.save_scene();
                    e.seek(322);
                    e.scene_name = "B站评论区".into();
                    e.save_scene();
                    e.scene_notice.clear();
                    sample_window(e, 0, "msedge.exe", "城市漫游 · 哔哩哔哩 - Microsoft Edge");
                    sample_window(e, 1, "Weixin.exe", "微信 · 周末读书群");
                    e.seek(114);
                    e.scene_name = "Edge 02".into();
                    e.active_scene = None;
                }
                4 => e.settings(),
                5 => {
                    e.settings_done(false);
                    e.keys.configure(Default::default()).unwrap();
                    e.config.shortcuts = app::Settings::default().shortcuts;
                    e.dialog = Dialog::None;
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(920., 590.)));
                }
                6 => {
                    e.view.range = None;
                    e.view.drawer = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                        1210., 830.,
                    )));
                }
                7 => {
                    e.view.drawer = false;
                    e.view.selected = false;
                    e.view.end_selection();
                    e.mode = chameleon::reader::Mode::Replace;
                    e.refresh();
                }
                8 => e.dialog = Dialog::Fonts,
                9 => {
                    e.dialog = Dialog::None;
                    e.home = true;
                }
                10 => {
                    e.home = false;
                    e.dialog = Dialog::None;
                    e.view.end_selection();

                    e.mode = chameleon::reader::Mode::Proof;
                    e.refresh();
                }
                11 => {
                    e.dialog = Dialog::None;
                    e.view.end_selection();
                    e.mode = chameleon::reader::Mode::Replace;
                    e.doc.lines[3].tune.enabled = false;
                    e.refresh();
                }
                12 => {
                    e.dialog = Dialog::Library;
                    e.view.show_marks = true;
                }
                13 => e.edit_book(),
                14 => {
                    e.dialog = Dialog::Library;
                    e.book_edit.clear();
                    e.view.show_marks = false;
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(920., 590.)));
                }
                15 => {
                    e.dialog = Dialog::None;
                    e.select_line(2);
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(758., 450.)));
                }
                16 => e.view.drawer = true,
                17 => e.settings(),
                18 => {
                    e.settings_done(false);
                    e.keys.configure(Default::default()).unwrap();
                    e.config.shortcuts = app::Settings::default().shortcuts;
                    e.edit_book()
                }
                19 => {
                    e.dialog = Dialog::None;
                    e.view.reset();
                    e.view.pixel_view();
                    e.view.frames_hidden = true;
                    for line in &mut e.doc.lines {
                        line.tune = Default::default()
                    }
                    e.refresh();
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                        1210., 830.,
                    )));
                }
                20 => {
                    e.view.end_selection();
                    e.mode = chameleon::reader::Mode::Source;
                    e.doc.lines[3].tune.enabled = false;
                    e.refresh();
                }
                21 => {
                    e.mode = chameleon::reader::Mode::Replace;
                    e.view.frames_hidden = false;
                    e.dialog = Dialog::None;
                    e.view.end_selection();
                    e.doc.lines[3].tune.enabled = true;
                    e.config.reading.step = chameleon::reading::Step::Page;
                    e.config.reading.wheel = true;
                    e.refresh();
                }
                22 => {
                    e.view.settings_tab = 1;
                    ctx.memory_mut(|m| m.close_popup());
                    e.settings();
                }
                23 => {
                    e.settings_done(false);
                    e.keys.configure(Default::default()).unwrap();
                    e.config.shortcuts = app::Settings::default().shortcuts;
                    e.config.reading = Default::default();
                    e.doc = Default::default();
                    e.view.reset();
                    e.target = None;
                    e.active_scene = None;
                    e.kind = "未选区".into();
                    e.dirty = true;
                }
                24 => {
                    e.config.theme = app::Theme::Light;
                    ui::pocket::enter(e);
                }
                25 => {
                    e.config.theme = app::Theme::Dark;
                    e.action(chameleon::desktop::Action::Next);
                    assert!(e.reader.offset > 114);
                }
                26 => {
                    e.action(chameleon::desktop::Action::Previous);
                    assert_eq!(e.reader.offset, 114);
                    ui::pocket::leave(e);
                    e.config.theme = app::Theme::Light;
                    e.open_path("tests/inline-detail/workbench.png".into());
                }
                27 => {
                    e.target = Some(app::Target {
                        rect: Rect::new(
                            0,
                            0,
                            e.doc.source.width() as _,
                            e.doc.source.height() as _,
                        ),
                        owner: None,
                    });
                    e.kind = "屏幕".into();
                    e.select_line(2);
                    e.mode = chameleon::reader::Mode::Source;
                    let spans = chameleon::reader::effective_spans(&e.doc.lines[2]);
                    if let Some(s) = spans
                        .iter()
                        .find(|s| s.face.weight >= 600)
                        .or(spans.first())
                    {
                        e.view.range = Some((s.start, s.end));
                    }
                    e.refresh();
                }
                28 => {
                    e.select_line(2);
                    e.view.range = Some((2, 4));
                    e.doc.lines[2].tune.style_range(2, 4, |s| {
                        s.color = Some([15, 113, 92]);
                        s.underline = Some(true);
                        s.weight = Some(700);
                        s.size = Some(18.)
                    });
                    e.change();
                }
                29 => {
                    e.view.end_selection();
                    e.view.score_order = 1;
                    e.mode = chameleon::reader::Mode::Proof;
                    e.refresh();
                }
                31 => {
                    e.dialog = Dialog::Fonts;
                    e.view.show_code_fonts()
                }
                32 => {
                    e.open_builtin(NOVEL);
                    e.seek(114);
                    e.config.marks.insert(NOVEL.into(), vec![0, 114, 502]);
                    e.return_to_reading = true;
                    e.lookup.query = "林芝".into();
                    e.find_book();
                }
                33 => {
                    e.return_to_reading = false;
                    e.lookup.shelf = "西游".into();
                    e.show_toc();
                }
                34 => {
                    ui::pocket::enter(e);
                }
                38 => {
                    ui::pocket::leave(e);
                    e.config
                        .reading
                        .set_layout_mode(chameleon::reading::LayoutMode::Adaptive);
                    e.config.reading.wheel = true;
                    e.config.reading.step = chameleon::reading::Step::Page;
                    e.config.paragraphs = false;
                    e.reader.paragraphs = false;
                    e.seek(e.chapters[6].0 + 68);
                    e.demo_layout(1);
                }
                39 => {
                    e.config
                        .reading
                        .set_layout_mode(chameleon::reading::LayoutMode::Original);
                    e.change();
                }
                41 => {
                    e.view.score_order = 0;
                    e.config
                        .reading
                        .set_layout_mode(chameleon::reading::LayoutMode::Adaptive);
                    e.demo_layout(5);
                }
                40 => {
                    e.config
                        .reading
                        .set_layout_mode(chameleon::reading::LayoutMode::Adaptive);
                    e.demo_layout(2);
                }
                35 => {
                    ui::pocket::leave(e);
                    e.open_builtin("builtin-journey");
                    assert_eq!(e.chapters.len(), 100);
                    let pos = e.chapters[65].0;
                    e.seek(pos);
                    e.show_toc();
                }
                36 => {
                    e.lookup.query = "孙悟空".into();
                    e.find_book()
                }
                37 => {
                    e.open_builtin("builtin-journey");
                    e.seek(e.chapters[6].0);
                    e.config.theme = app::Theme::Light;
                    ui::pocket::enter(e);
                }
                30 => {
                    e.view.end_selection();
                    e.open_path("tests/inline-detail/icons.png".into());
                }
                42 => {
                    e.open_builtin(NOVEL);
                    e.seek(114);
                    e.config.reading = Default::default();
                    e.config
                        .reading
                        .set_layout_mode(chameleon::reading::LayoutMode::Measured);
                    e.reader.paragraphs = false;
                    e.open_path("tests/original-spacing/line-1.0625.source.png".into());
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                        1210., 830.,
                    )));
                }
                43 => {
                    e.config.reading.quality = chameleon::reader::Quality::Clear;
                    e.change();
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(752., 440.)));
                }
                44 => {
                    e.view.drawer = true;
                }
                45 => {
                    e.view.drawer = false;
                    e.dialog = Dialog::Diagnostics;
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                        1210., 830.,
                    )));
                }
                46 => {
                    e.dialog = Dialog::None;
                    e.config
                        .reading
                        .set_layout_mode(chameleon::reading::LayoutMode::Original);
                    e.config.reading.quality = chameleon::reader::Quality::Match;
                    e.change();
                }
                47 => {
                    e.config
                        .reading
                        .set_layout_mode(chameleon::reading::LayoutMode::Measured);
                    e.config.reading.quality = chameleon::reader::Quality::Auto;
                    e.open_path("tests/adaptive/latin-100.png".into());
                }
                48 => {
                    e.view.settings_tab = 3;
                    e.config.shortcuts = app::Settings::default().shortcuts;
                    e.config
                        .reading
                        .set_layout_mode(chameleon::reading::LayoutMode::Measured);
                    e.config.reading.quality = chameleon::reader::Quality::Auto;
                    e.settings();
                }
                49 => {
                    if e.dialog == Dialog::Settings {
                        e.settings_done(false);
                    }
                    e.keys.configure(Default::default()).unwrap();
                    e.config = app::Settings::default();
                    e.config.theme = app::Theme::Light;
                    e.open_builtin(app::workspace::SAMPLE);
                    e.dialog = Dialog::None;
                    e.doc = Default::default();
                    e.view.reset();
                    e.target = None;
                    e.active_scene = None;
                    e.kind = "未选区".into();
                    e.warning = false;
                    e.dirty = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                        1160., 762.,
                    )));
                }
                50 => {}
                51 => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(734., 445.)));
                }
                52 => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                        1160., 762.,
                    )));
                    e.open_builtin("builtin-journey");
                    e.seek(e.chapters[10].0);
                    e.demo_layout(5);
                }
                53 => {
                    e.select_line(2);
                    e.doc.lines[4].tune.enabled = false;
                    e.change();
                }
                54 => {
                    e.demo_layout(2);
                }
                55 => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(798., 487.)));
                    e.demo();
                }
                56 => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                        1160., 762.,
                    )));
                    e.lookup.query.clear();
                    e.view.jump_toc = true;
                    e.dialog = Dialog::Library;
                }
                57..=62 => {
                    e.view.settings_tab = match self.round {
                        59 => 1,
                        60 => 2,
                        61 => 3,
                        _ => 0,
                    };
                    e.settings();
                    if self.round == 62 {
                        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                            736., 458.,
                        )));
                    }
                }
                63 => {
                    e.settings_done(false);
                    e.keys.configure(Default::default()).unwrap();
                    e.config.shortcuts = app::Settings::default().shortcuts;
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                        1160., 762.,
                    )));
                    e.scene_dialog();
                    for name in ["阅读栏", "每周计划", "项目资料"] {
                        e.scene_name = name.to_owned();
                        e.save_scene();
                    }
                    sample_window(e, 0, "msedge.exe", "项目资料 - Microsoft Edge");
                    sample_window(e, 1, "WINWORD.EXE", "每周计划.docx - Word");
                    e.config.scenes[0].auto_mount = true;
                    e.scene_notice.clear();
                }
                64 => {
                    e.dialog = Dialog::None;
                    e.view.end_selection();
                    e.demo_layout(2);
                }
                65 => {
                    e.home = true;
                }
                66 => {
                    e.home = false;
                    e.dialog = Dialog::None;
                    ui::pocket::enter(e);
                }
                67 => {
                    ui::pocket::leave(e);
                    e.open_builtin(NOVEL);
                    e.seek(114);
                    e.demo_layout(1);
                }
                68 => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(600., 356.)));
                    e.select_line(2);
                }
                69 => {}
                70 => {
                    e.view.end_selection();
                }
                71 => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                        1210., 830.,
                    )));
                    e.demo();
                }
                72 => {}
                73 => {
                    e.dialog = Dialog::Library;
                    e.view.jump_toc = true;
                }
                74 => {
                    e.config.scenes.clear();
                    e.target = None;
                    e.scene_dialog();
                }
                75 => {
                    e.dialog = Dialog::None;
                    e.view.end_selection();
                    e.open_path("tests/original-spacing/line-1.0625.source.png".into());
                }
                76 => {
                    e.view.settings_tab = 2;
                    e.settings();
                    e.view.unavailable_keys = vec![chameleon::desktop::Action::Boss];
                }
                _ => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    return;
                }
            }
        }
        if matches!(self.round, 52..=55 | 64 | 67 | 71 | 72 | 75) && self.frame == 2 {
            e.kind = "屏幕".into();
            e.target = Some(app::Target {
                rect: Rect::new(
                    43,
                    82,
                    e.doc.source.width() as _,
                    e.doc.source.height() as _,
                ),
                owner: None,
            });
            e.mode = chameleon::reader::Mode::Replace;
            e.view.show_marks = false;
            e.view.frames_hidden = matches!(self.round, 71 | 72);
            if e.view.frames_hidden {
                e.view.end_selection();
                e.view.pixel_view()
            }
            e.refresh();
        }
        if self.round == 30 && self.frame == 2 {
            if let Some(l) = e.doc.lines.iter().find(|l| l.icons.len() >= 2) {
                e.view.block = Some(l.icons[0].rect.union(l.icons[1].rect))
            }
            e.mode = chameleon::reader::Mode::Source;
            e.refresh();
        }
        if self.round == 34 && self.frame == 8 {
            e.action(chameleon::desktop::Action::Find);
        }
        if matches!(self.round, 42 | 47) && self.frame == 2 && !e.doc.lines.is_empty() {
            e.select_line(usize::from(self.round == 47 && e.doc.lines.len() > 1));
            e.mode = chameleon::reader::Mode::Replace;
            e.refresh();
        }
        if self.round == 8 && self.frame == 23 && chameleon::font_index::status().busy {
            ctx.request_repaint_after(Duration::from_millis(180));
            return;
        }
        self.frame += 1;
        if self.round == 21 && self.frame == 18 {
            std::thread::sleep(Duration::from_millis(110));
        }
        if self.frame == if scene_test { 14 } else { 24 } {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
        }
        let image = ctx.input(|i| {
            i.events.iter().find_map(|e| {
                if let egui::Event::Screenshot { image, .. } = e {
                    Some(image.clone())
                } else {
                    None
                }
            })
        });
        if let Some(img) = image {
            let rgba: Vec<u8> = img.pixels.iter().flat_map(|p| p.to_array()).collect();
            let output = if scene_test {
                let rect = ctx
                    .read_response(egui::Id::new(("scene-preview", 0usize)))
                    .unwrap()
                    .rect;
                assert!(rect.width() > 800. && rect.height() > 170., "{rect:?}");
                "scenes-expanded"
            } else {
                names[self.round]
            };
            let to = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(format!("reports/{output}.png"));
            image::save_buffer(
                to,
                &rgba,
                img.width() as _,
                img.height() as _,
                image::ColorType::Rgba8,
            )
            .unwrap();
            if matches!(self.round, 19 | 20 | 71 | 72) {
                let dpi = ctx.pixels_per_point();
                let (sheet, scale) = e.view.last_bounds.unwrap();
                assert!((scale * dpi - 1.).abs() < 0.0001);
                let x = (sheet.left() * dpi).round() as usize;
                let y = (sheet.top() * dpi).round() as usize;
                let expected = chameleon::reader::render_with_quality(
                    &e.doc,
                    &e.page,
                    e.mode,
                    e.config.reading.quality,
                );
                expected
                    .save(
                        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                            .join(format!("target/ref-{}.png", names[self.round])),
                    )
                    .unwrap();
                let mut checked = 0;
                let mut bad = 0;
                for (u, v, pixel) in expected.enumerate_pixels() {
                    let wanted = *pixel;
                    let p = img[(x + u as usize, y + v as usize)].to_array();
                    checked += 1;
                    if p[..3] != wanted.0 {
                        bad += 1
                    }
                }
                let result = serde_json::json!({"fixture":"synthetic","dpi_scale":dpi,"origin":[x,y],"width":expected.width(),"height":expected.height(),"original":self.round==20,"checked":checked,"rgb_mismatch":bad});
                std::fs::write(
                    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join(format!("reports/{}.json", names[self.round])),
                    result.to_string(),
                )
                .unwrap();
                assert_eq!(bad, 0, "Actual 1:1 screenshot differs from physical layer");
            }
            self.frame = 0;
            self.round += 1;
            if self.round == 4 && scene_test {
                check_scene_previews(e);
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        ctx.request_repaint_after(Duration::from_millis(22));
    }
    fn sample_ready(&mut self) -> bool {
        use chameleon::diagnostics::{self, Scope};
        if self.editor.exporting {
            return false;
        }
        assert!(
            self.editor.archive_error.is_none(),
            "{:?}",
            self.editor.archive_error
        );
        assert!(self.editor.log_error.is_none());
        match self.initial_end {
            0 => {
                assert!(self.editor.archive.is_none());
                assert_eq!(diagnostics::lowest(&self.editor.doc), Some(1));
                self.initial_end = 1;
                self.editor.config.auto_samples = true;
                self.editor.open_path("target/diagnostic-sample.png".into());
                false
            }
            1 => {
                let path = self.editor.archive.as_ref().unwrap();
                assert!(
                    path.file_name()
                        .unwrap()
                        .to_string_lossy()
                        .starts_with("Chameleon-auto-")
                );
                self.editor.select_line(1);
                self.editor.doc.lines[1].tune.literal = Some("TEST-TXT-DO-NOT-EXPORT".into());
                self.initial_end = 2;
                self.editor.save_diagnostics(Scope::Line(1));
                false
            }
            2 => {
                assert!(self.editor.archive.is_some());
                self.initial_end = 3;
                self.editor.save_diagnostics(Scope::Selection);
                false
            }
            _ => {
                assert!(self.editor.archive.is_some());
                self.editor.doc.lines[1].tune.literal = None;
                self.editor.dialog = app::Dialog::Diagnostics;
                true
            }
        }
    }
    fn begin(&mut self) {
        use chameleon::desktop::{self, Action};
        let round = self.round;
        self.frame = 0;
        log(&format!("begin {round} {}", ROUNDS[round]));
        let hwnd = self.hwnd;
        let listener = self.editor.keys.native_handle();
        if round == 1 {
            self.editor.keys.configure(Default::default()).unwrap();
        }
        if round % 2 == 1 {
            self.editor.action(Action::Start)
        } else {
            self.editor.start()
        }
        assert!(self.editor.hidden(), "{}", self.editor.message);
        assert!(desktop::minimized(hwnd));
        self.driver = Some(std::thread::spawn(move || {
            drive_messages(round, hwnd, listener)
        }));
        self.round += 1;
    }
}
// Deliver test messages only to this preview process on a separate test desktop.
// No global keypresses or mouse moves.
fn drive_messages(round: usize, main: isize, listener: isize) {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::{Win32::UI::WindowsAndMessaging::*, core::w};
    let mut owner = 0;
    std::thread::sleep(Duration::from_millis(240));
    unsafe {
        let listener = listener as HWND;
        GetWindowThreadProcessId(listener, &mut owner);
        assert_eq!(owner, std::process::id());
        assert_ne!(IsWindowVisible(main as HWND), 0);
        assert!(chameleon::desktop::minimized(main));
        let overlay = FindWindowW(w!("STATIC"), w!("变色龙 · 原位覆盖"));
        GetWindowThreadProcessId(overlay, &mut owner);
        assert_eq!(owner, std::process::id());
        assert_ne!(IsWindowVisible(overlay), 0);
        log(&format!("minimized with overlay {round}"));
        const TRAY: u32 = WM_APP + 301;
        match ROUNDS[round] {
            "hotkey" => {
                let mut visible = true;
                for id in [4, 4, 1, 1, 3, 2, 3, 5] {
                    assert_ne!(PostMessageW(listener, WM_HOTKEY, 0x4a70 + id, 0), 0);
                    std::thread::sleep(Duration::from_millis(110));
                    if id == 1 {
                        visible = !visible;
                        assert_eq!(IsWindowVisible(overlay) != 0, visible);
                    }
                }
            }
            "tray-sync" => assert_ne!(
                SendMessageTimeoutW(
                    listener,
                    TRAY,
                    1,
                    WM_LBUTTONUP as _,
                    SMTO_ABORTIFHUNG,
                    2000,
                    std::ptr::null_mut()
                ),
                0
            ),
            "tray-post" => assert_ne!(PostMessageW(listener, TRAY, 1, WM_LBUTTONUP as _), 0),
            "tray-double" => assert_ne!(PostMessageW(listener, TRAY, 1, WM_LBUTTONDBLCLK as _), 0),
            "tray-keyboard" => assert_ne!(PostMessageW(listener, TRAY, 1, 0x401), 0),
            "taskbar" => assert_ne!(
                PostMessageW(main as HWND, WM_SYSCOMMAND, SC_RESTORE as _, 0),
                0
            ),
            "relaunch" => assert!(
                std::process::Command::new(std::env::current_exe().unwrap())
                    .arg("--recall-test")
                    .status()
                    .unwrap()
                    .success()
            ),
            _ => unreachable!(),
        }
    }
}
fn log(message: &str) {
    use std::io::Write;
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/editor-check.log");
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(p)
    {
        let _ = writeln!(f, "{message}");
    }
}
fn main() -> eframe::Result {
    std::panic::set_hook(Box::new(|info| log(&info.to_string())));
    log("Preview started");
    chameleon::desktop::dpi_aware();
    if std::env::args().any(|s| s == "--recall-test") {
        assert!(chameleon::desktop::recall_editor());
        return Ok(());
    }
    let options = eframe::NativeOptions {
        // The preview is already quantized in the original 8-bit color space.
        dithering: false,
        viewport: egui::ViewportBuilder::default()
            .with_decorations(false)
            .with_inner_size([1210., 830.]),
        ..Default::default()
    };
    eframe::run_native(
        "变色龙 preview",
        options,
        Box::new(|cc| {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            let RawWindowHandle::Win32(window) = cc.window_handle()?.as_raw() else {
                unreachable!()
            };
            let diagnostics = std::env::args().any(|s| s == "--diagnostics");
            Ok(Box::new(Preview {
                editor: {
                    let mut editor = app::Editor::new(
                        cc,
                        diagnostics.then(|| "target/diagnostic-sample.png".into()),
                    )?;
                    if !diagnostics && !std::env::args().any(|s| s == "--welcome" || s == "--plain")
                    {
                        editor.demo()
                    }
                    editor
                },
                diagnostics,
                idle: std::env::args()
                    .any(|s| s == "--idle")
                    .then(std::time::Instant::now),
                cached_ms: 0,
                gallery: std::env::args().any(|s| s == "--gallery"),
                row_tools: std::env::args().any(|s| s == "--row-tools"),
                regions_preview: std::env::args().any(|s| s == "--regions-preview"),
                free_preview: std::env::args().any(|s| s == "--free-preview"),
                frame: 0,
                exercise: std::env::args().any(|s| s == "--exercise"),
                initial_end: 0,
                round: if std::env::args().any(|s| s == "--hub") {
                    49
                } else if std::env::args().any(|s| s == "--layout-only") {
                    42
                } else if std::env::args().any(|s| s == "--books-only") {
                    32
                } else {
                    0
                },
                driver: None,
                hwnd: window.hwnd.get(),
            }))
        }),
    )
}
