//! Single root viewport. Reuse the same egui input/IME/clipboard integration
//! as the accelerated frontend, without owning an OpenGL context or swapchain.
use crate::{app::Editor, cpu_painter::Painter};
use anyhow::{Context as _, Result, ensure};
use eframe::{
    App as _,
    egui::{self, Color32, ViewportId},
};
use egui_winit::{
    State,
    winit::{
        application::ApplicationHandler,
        event::WindowEvent,
        event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
        window::{Window, WindowId},
    },
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use windows_sys::Win32::{Foundation::HWND, Graphics::Gdi::*};

struct Frame {
    window: Window,
    handle: isize,
    input: State,
    editor: Editor,
    painter: Painter,
    pixels: Vec<u32>,
}
struct Run {
    viewport: egui::ViewportBuilder,
    book: Option<PathBuf>,
    ctx: egui::Context,
    frame: Option<Box<Frame>>,
    due: Option<Instant>,
    error: Option<anyhow::Error>,
}

impl Run {
    fn create(&mut self, host: &ActiveEventLoop) -> Result<()> {
        let ctx = &self.ctx;
        let window =
            egui_winit::create_window(ctx, host, &self.viewport.clone().with_visible(false))?;
        let hwnd = match window.window_handle()?.as_raw() {
            RawWindowHandle::Win32(raw) => raw.hwnd.get(),
            _ => anyhow::bail!("未找到 Windows 窗口"),
        };
        let mut input = State::new(
            ctx.clone(),
            ViewportId::ROOT,
            host,
            Some(window.scale_factor() as f32),
            window.theme(),
            Some(8192),
        );
        egui_winit::update_viewport_info(
            input
                .egui_input_mut()
                .viewports
                .entry(ViewportId::ROOT)
                .or_default(),
            ctx,
            &window,
            true,
        );
        let editor = Editor::from_window(ctx.clone(), hwnd, self.book.take())?;
        self.frame = Some(Box::new(Frame {
            window,
            handle: hwnd,
            input,
            editor,
            painter: Painter::default(),
            pixels: Vec::new(),
        }));
        self.draw(host, true)?;
        Ok(())
    }
    fn draw(&mut self, host: &ActiveEventLoop, initial: bool) -> Result<()> {
        self.due = None;
        let Some(f) = self.frame.as_mut() else {
            return Ok(());
        };
        let window = &f.window;
        let ctx = &self.ctx;
        let mut input = f.input.take_egui_input(window);
        crate::ui::pocket::prepare_drag(&mut f.editor, &mut input, ctx.pixels_per_point());
        let info = input.viewports.entry(ViewportId::ROOT).or_default();
        egui_winit::update_viewport_info(info, ctx, window, false);
        let mut output = ctx.run(input, |ctx| f.editor.update_view(ctx));
        f.input
            .handle_platform_output(window, output.platform_output);
        if let Some(mut vp) = output.viewport_output.remove(&ViewportId::ROOT) {
            if !f.editor.config.show_taskbar {
                vp.commands.retain(|cmd| {
                    if matches!(cmd, egui::ViewportCommand::Minimized(true)) {
                        chameleon::desktop::hide_editor(f.handle);
                        false
                    } else {
                        true
                    }
                });
            }
            let mut metadata = egui::ViewportInfo::default();
            egui_winit::process_viewport_commands(
                ctx,
                &mut metadata,
                vp.commands,
                window,
                &mut Default::default(),
            );
            if metadata.close_requested() {
                host.exit();
                return Ok(());
            }
            if let Some(when) = Instant::now().checked_add(vp.repaint_delay) {
                self.due = Some(when);
            }
        }
        // Invisible windows need not receive WM_PAINT. Keep a finite deadline
        // only while the background queue is expected to finish an operation.
        if f.editor.capturing
            || f.editor.busy
            || f.editor.book_loading
            || f.editor.catalog.polling()
            || f.editor.scene_probe.is_some()
        {
            let flush = Instant::now() + Duration::from_millis(45);
            self.due = Some(self.due.map_or(flush, |next| next.min(flush)));
        }
        let size = window.inner_size();
        let [w, h] = [size.width as usize, size.height as usize];
        if (!initial && !chameleon::desktop::editor_open(f.handle))
            || w == 0
            || h == 0
            || output.shapes.is_empty()
        {
            // Preserve texture updates from background work, but never paint
            // a hidden window or hold a monitor-sized framebuffer in the tray.
            f.pixels = Vec::new();
            f.painter.paint(
                &mut [],
                [0, 0],
                Color32::BLACK,
                output.pixels_per_point,
                &[],
                &output.textures_delta,
            )?;
            return Ok(());
        }
        let primitives = ctx.tessellate(output.shapes, output.pixels_per_point);
        let clear = if f.editor.dark {
            Color32::from_rgb(24, 27, 33)
        } else {
            Color32::WHITE
        };
        let len = w.checked_mul(h).context("窗口尺寸过大")?;
        if f.pixels.capacity() > len * 2 {
            f.pixels = vec![0; len];
        } else {
            f.pixels.resize(len, 0);
        }
        f.painter.paint(
            &mut f.pixels,
            [w, h],
            clear,
            output.pixels_per_point,
            &primitives,
            &output.textures_delta,
        )?;
        if initial {
            window.set_visible(true);
        }
        put(f.handle as HWND, &f.pixels, w, h)?;
        Ok(())
    }

    fn schedule(&mut self, when: Instant) {
        self.due = Some(self.due.map_or(when, |t| t.min(when)));
    }
}
fn put(hwnd: HWND, buffer: &[u32], width: usize, height: usize) -> Result<()> {
    ensure!(
        buffer.len() == width * height && width <= i32::MAX as usize && height <= i32::MAX as usize
    );
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: this is the calling UI thread's own client area. The slice
    // contains exactly the top-down BGRX scanlines described by the header.
    unsafe {
        let dc = GetDC(hwnd);
        if !dc.is_null() {
            SetDIBitsToDevice(
                dc,
                0,
                0,
                width as u32,
                height as u32,
                0,
                0,
                0,
                height as u32,
                buffer.as_ptr().cast(),
                &info,
                DIB_RGB_COLORS,
            );
            ReleaseDC(hwnd, dc);
        }
    }
    Ok(())
}
impl ApplicationHandler<Instant> for Run {
    fn resumed(&mut self, host: &ActiveEventLoop) {
        if self.frame.is_none()
            && let Err(e) = self.create(host)
        {
            self.error = Some(e);
            host.exit();
        }
    }
    fn user_event(&mut self, _: &ActiveEventLoop, when: Instant) {
        self.schedule(when);
    }
    fn window_event(&mut self, host: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(f) = self.frame.as_mut() else { return };
        if id != f.window.id() {
            return;
        }
        if matches!(event, WindowEvent::CloseRequested)
            && f.editor.view.pocket.is_some()
            && !f.editor.exiting.load(std::sync::atomic::Ordering::Acquire)
        {
            crate::ui::pocket::dismiss(&mut f.editor);
            self.schedule(Instant::now());
            return;
        }
        if matches!(event, WindowEvent::CloseRequested | WindowEvent::Destroyed) {
            host.exit();
            return;
        }
        let response = f.input.on_window_event(&f.window, &event);
        if response.repaint
            || matches!(
                event,
                WindowEvent::RedrawRequested | WindowEvent::Resized(_) | WindowEvent::Moved(_)
            )
        {
            self.schedule(Instant::now());
        }
    }
    fn about_to_wait(&mut self, host: &ActiveEventLoop) {
        if self.due.is_some_and(|t| t <= Instant::now())
            && let Err(e) = self.draw(host, false)
        {
            self.error = Some(e);
            host.exit();
            return;
        }
        host.set_control_flow(self.due.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }
    fn exiting(&mut self, _: &ActiveEventLoop) {
        if let Some(mut f) = self.frame.take() {
            f.editor.on_exit(None);
        }
    }
}

pub(crate) fn run(mut viewport: egui::ViewportBuilder, book: Option<PathBuf>) -> Result<()> {
    let host = EventLoop::<Instant>::with_user_event().build()?;
    let bridge = host.create_proxy();
    let ctx = egui::Context::default();
    ctx.set_request_repaint_callback(move |hint| {
        if hint.delay != Duration::MAX
            && let Some(at) = Instant::now().checked_add(hint.delay)
        {
            let _ = bridge.send_event(at);
        }
    });
    if let Some(size) = viewport.inner_size {
        viewport.position = Some(((super::work_area() - size) * 0.5).to_pos2());
    }
    let mut runner = Run {
        viewport,
        book,
        ctx,
        frame: None,
        due: None,
        error: None,
    };
    host.run_app(&mut runner)?;
    runner.error.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Dialog, Settings, Theme};
    use chameleon::reader::Mode;

    #[test]
    fn software_frames_preserve_original_and_replacement_pixels() {
        let ctx = egui::Context::default();
        let mut editor = Editor::construct(
            ctx.clone(),
            0,
            None,
            Settings {
                shortcuts: Default::default(),
                theme: Theme::Light,
                ..Default::default()
            },
        )
        .unwrap();
        editor.wait_for_books_and_ocr();
        let mut painter = Painter::default();
        let mut pixels = vec![];
        let report = std::env::var_os("CHAMELEON_CPU_REPORT").map(std::path::PathBuf::from);
        let mut captures = Vec::new();
        for (key, scale, mode) in [
            ("home", 1.0, None),
            ("sources", 1., None),
            ("about", 1., None),
            ("about-zoom", 1., None),
            ("about-compact", 1., None),
            ("original", 1.0, Some(Mode::Source)),
            ("reading", 1.0, Some(Mode::Replace)),
            ("reading125", 1.25, Some(Mode::Replace)),
            ("reading150", 1.5, Some(Mode::Replace)),
            ("settings", 1., None),
        ] {
            editor.home = mode.is_none();
            editor.view.reset();
            editor.view.pixel_view();
            editor.view.frames_hidden = true;
            if key == "sources" {
                editor.dialog = Dialog::Sources;
            }
            if key.starts_with("about") {
                editor.dialog = Dialog::About;
                editor.enlarge_code = key == "about-zoom";
            } else if key == "original" {
                editor.dialog = Dialog::None;
            }
            if key == "settings" {
                editor.settings();
                assert!(editor.dialog == Dialog::Settings);
            }
            editor.mode = mode.unwrap_or(Mode::Replace);
            editor.refresh();
            let size = if key == "about-compact" {
                egui::vec2(890., 565.)
            } else {
                egui::vec2(1210., 830.)
            };
            let [width, height] = [
                (size.x * scale).round() as usize,
                (size.y * scale).round() as usize,
            ];
            pixels.resize(width * height, 0);
            for _ in 0..5 {
                let mut input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    focused: false,
                    ..Default::default()
                };
                input
                    .viewports
                    .entry(ViewportId::ROOT)
                    .or_default()
                    .native_pixels_per_point = Some(scale);
                let frame = ctx.run(input, |ctx| editor.update_view(ctx));
                let ppp = frame.pixels_per_point;
                let mesh = ctx.tessellate(frame.shapes, ppp);
                painter
                    .paint(
                        &mut pixels,
                        [width, height],
                        Color32::WHITE,
                        ppp,
                        &mesh,
                        &frame.textures_delta,
                    )
                    .unwrap();
            }
            let img = image::RgbImage::from_fn(width as u32, height as u32, |x, y| {
                let [_, r, g, b] = pixels[y as usize * width + x as usize].to_be_bytes();
                image::Rgb([r, g, b])
            });
            if let Some(root) = &report {
                std::fs::create_dir_all(root).unwrap();
                img.save(root.join(format!("cpu-{key}.png"))).unwrap();
            }
            if key.starts_with("about") {
                assert!(editor.about_code.is_some());
            }
            if let Some(mode) = mode {
                let (sheet, zoom) = editor.view.last_bounds.unwrap();
                assert!((zoom * scale - 1.).abs() < 0.0001);
                let x = (sheet.left() * scale).round() as u32;
                let y = (sheet.top() * scale).round() as u32;
                let expected = chameleon::reader::render_with_quality(
                    &editor.doc,
                    &editor.page,
                    mode,
                    editor.config.reading.quality,
                );
                let mismatches = expected
                    .enumerate_pixels()
                    .filter(|&(u, v, p)| img.get_pixel(u + x, v + y) != p)
                    .count();
                assert_eq!(mismatches, 0, "{key} must be exact");
                captures.push(serde_json::json!({"frame":key,"scale":scale,"checked":expected.width()*expected.height(),"rgb_mismatch":mismatches}));
            }
        }
        if let Some(root) = report {
            std::fs::write(
                root.join("cpu-frames.json"),
                serde_json::to_vec_pretty(&captures).unwrap(),
            )
            .unwrap();
        }
    }
}
