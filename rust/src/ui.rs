//! Immediate-mode desktop editor. Source and line coordinates stay in physical
//! pixels; logical screen points are used only while drawing the controls.
#[path = "panels.rs"]
mod panels;
#[path = "plain_panel.rs"]
mod plain_panel;
use crate::app::{Dialog, Editor, Settings};
use chameleon::{
    desktop::Action,
    diagnostics::{self, Scope},
    model::{self, Align as TextAlign, Tuning},
    raster::{self, MODES},
    reader::Mode,
};
use eframe::egui::{self, *};
use image::RgbImage;
use std::sync::atomic::Ordering;
#[path = "hub.rs"]
mod hub;
#[path = "pocket.rs"]
pub mod pocket;
#[path = "screens.rs"]
mod screens;
#[path = "stage.rs"]
mod stage;
#[path = "window_frame.rs"]
mod window_frame;
pub use stage::Canvas;
pub(crate) fn submit_region_reading(a: &mut Editor) {
    stage::submit_regions(a, true);
}
pub(crate) use stage::{finish_session, start_session};

#[path = "palette.rs"]
mod palette;
pub use palette::install as apply_theme;
use palette::palette;
const LEFT: Align2 = Align2::LEFT_CENTER;
const MID: Align2 = Align2::CENTER_CENTER;
const RIGHT: Align2 = Align2::RIGHT_CENTER;
fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("strong".into()))
}
fn reg(size: f32) -> FontId {
    FontId::proportional(size)
}
fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w.max(0.), h.max(0.)))
}
fn label(ui: &Ui, p: Pos2, align: Align2, s: impl AsRef<str>, font: FontId, color: Color32) {
    ui.painter().text(p, align, s.as_ref(), font, color);
}
fn clip_text(ui: &Ui, r: Rect, text: &str, font: FontId, color: Color32) {
    let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, color);
    job.wrap.max_width = r.width();
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = ui.fonts(|f| f.layout_job(job));
    p.galley(
        pos2(r.left(), r.center().y - galley.size().y / 2.),
        galley,
        color,
    );
}
fn surface(ui: &Ui, r: Rect, color: Color32) {
    ui.painter().rect_filled(r, 9, color);
}
fn rule(ui: &Ui, x: f32, y: f32, w: f32) {
    ui.painter()
        .hline(x..=x + w, y, Stroke::new(1., palette().border));
}
fn sub_ui(ui: &mut Ui, r: Rect, id: &str) -> Ui {
    let mut child = ui.new_child(
        UiBuilder::new()
            .id_salt(id)
            .max_rect(r)
            .layout(Layout::top_down(Align::Min)),
    );
    child.set_clip_rect(r.intersect(ui.clip_rect()));
    child
}
fn im(rgb: &RgbImage) -> ColorImage {
    ColorImage::from_rgb([rgb.width() as usize, rgb.height() as usize], rgb.as_raw())
}
/// Bounded texture of the confirmed selection for the progress screen.
/// Keep this separate from the editable document until recognition succeeds.
pub fn preview_texture(ctx: &Context, image: &RgbImage) -> TextureHandle {
    let pixels = if image.width() > 1600 || image.height() > 1000 {
        let scale = (1600. / image.width() as f64).min(1000. / image.height() as f64);
        im(&image::imageops::thumbnail(
            image,
            (image.width() as f64 * scale).round().max(1.) as u32,
            (image.height() as f64 * scale).round().max(1.) as u32,
        ))
    } else {
        im(image)
    };
    ctx.load_texture("confirmed-selection", pixels, TextureOptions::LINEAR)
}

// FontData::from_owned makes epaint clone the whole TTC when building its
// glyph backend. A font can contain tens of MiB of mostly unused outlines.
// Share read-only file pages across every scale, window and editor instance.
mod interface_fonts {
    use std::{
        fs::{File, OpenOptions},
        os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
        path::Path,
        sync::OnceLock,
    };
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Memory::{CreateFileMappingW, FILE_MAP_READ, MapViewOfFile, PAGE_READONLY},
    };
    struct Resident {
        bytes: std::borrow::Cow<'static, [u8]>,
        _file: Option<File>,
    }
    fn map(path: &Path) -> Option<Resident> {
        // Allow read and replacement, never share a mutable view of the
        // mapped file. Keep the read lease for the entire static lifetime.
        const READ_DELETE: u32 = 1 | 4;
        let file = OpenOptions::new()
            .read(true)
            .share_mode(READ_DELETE)
            .open(path)
            .ok()?;
        let len = usize::try_from(file.metadata().ok()?.len()).ok()?;
        if len == 0 || len > isize::MAX as usize {
            return None;
        }
        // SAFETY: four fixed font slots below own the views until process
        // exit. Closing the mapping handle does not invalidate a mapped view.
        let bytes = unsafe {
            let section = CreateFileMappingW(
                file.as_raw_handle(),
                std::ptr::null(),
                PAGE_READONLY,
                0,
                0,
                std::ptr::null(),
            );
            if section.is_null() {
                return None;
            }
            let view = MapViewOfFile(section, FILE_MAP_READ, 0, 0, len);
            CloseHandle(section);
            if view.Value.is_null() {
                return None;
            }
            std::slice::from_raw_parts(view.Value.cast::<u8>(), len)
        };
        Some(Resident {
            bytes: bytes.into(),
            _file: Some(file),
        })
    }
    pub(super) fn load(slot: usize, path: &Path) -> Option<eframe::egui::FontData> {
        static FONTS: [OnceLock<Option<Resident>>; 5] = [const { OnceLock::new() }; 5];
        let resident = FONTS[slot]
            .get_or_init(|| {
                map(path).or_else(|| {
                    // Cloud or redirected font folders may not support mapping.
                    Some(Resident {
                        bytes: std::fs::read(path).ok()?.into(),
                        _file: None,
                    })
                })
            })
            .as_ref()?;
        Some(eframe::egui::FontData::from_static(resident.bytes.as_ref()))
    }
}

fn focus_ring(ui: &Ui, res: &Response) {
    if res.has_focus() && !res.is_pointer_button_down_on() {
        ui.painter().rect_stroke(
            res.rect.shrink(1.),
            6,
            Stroke::new(1.5, palette().accent),
            StrokeKind::Inside,
        );
    }
}

pub fn setup(ctx: &egui::Context) -> TextureHandle {
    apply_theme(ctx, false);
    ctx.options_mut(|o| o.zoom_with_keyboard = false);
    let mut fonts = FontDefinitions::default();
    let mut normal = fonts.families[&FontFamily::Proportional].clone();
    let mut strong = normal.clone();
    let font_dir = std::path::PathBuf::from(
        std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into()),
    )
    .join("Fonts");
    for (slot, (prefix, file)) in [
        ("normal", "msyh.ttc"),
        ("bold", "msyhbd.ttc"),
        ("song", "simsun.ttc"),
    ]
    .into_iter()
    .enumerate()
    {
        if let Some(data) = interface_fonts::load(slot, &font_dir.join(file)) {
            fonts.font_data.insert(prefix.into(), data.into());
            if prefix == "song" {
                normal.push(prefix.into());
                strong.push(prefix.into());
            } else {
                if prefix == "normal" {
                    normal.insert(0, prefix.into());
                }
                strong.insert(0, prefix.into());
            }
        }
    }
    if !fonts.font_data.contains_key("normal")
        && let Some(path) = chameleon::font_index::bundled_path()
        && let Some(data) = interface_fonts::load(3, &path)
    {
        fonts.font_data.insert("noto".into(), data.into());
        normal.push("noto".into());
        strong.push("noto".into());
    }
    if let Some(data) = interface_fonts::load(4, &font_dir.join("seguisym.ttf")) {
        fonts.font_data.insert("symbols".into(), data.into());
        normal.push("symbols".into());
        strong.push("symbols".into());
    }
    fonts
        .families
        .insert(FontFamily::Proportional, normal.clone());
    fonts.families.insert(FontFamily::Monospace, normal);
    fonts
        .families
        .insert(FontFamily::Name("strong".into()), strong);
    ctx.set_fonts(fonts);
    let img = image::load_from_memory(include_bytes!("../chameleon.png"))
        .unwrap()
        .into_rgba8();
    ctx.load_texture(
        "brand",
        ColorImage::from_rgba_unmultiplied([img.width() as _, img.height() as _], img.as_raw()),
        TextureOptions::LINEAR,
    )
}

fn pict(ui: &Ui, p: Pos2, key: &str, c: Color32) {
    let pen = Stroke::new(1.55, c);
    let pt = |x, y| p + vec2(x, y);
    let line = |a, b| {
        ui.painter().line_segment([a, b], pen);
    };
    let draw = ui.painter();
    match key {
        "home" => {
            for (a, b) in [
                ((-8., -1.), (0., -8.)),
                ((0., -8.), (8., -1.)),
                ((-7., -2.), (-7., 7.)),
                ((7., -2.), (7., 7.)),
                ((-7., 7.), (-2., 7.)),
                ((2., 7.), (7., 7.)),
                ((-2., 7.), (-2., 1.)),
                ((-2., 1.), (2., 1.)),
                ((2., 1.), (2., 7.)),
            ] {
                line(pt(a.0, a.1), pt(b.0, b.1));
            }
        }
        "locate" => {
            draw.circle_stroke(p, 6.5, pen);
            draw.circle_filled(p, 2., c);
            for sign in [-1., 1.] {
                line(pt(0., sign * 9.), pt(0., sign * 5.));
                line(pt(sign * 9., 0.), pt(sign * 5., 0.));
            }
        }
        "chapter-prev" | "chapter-next" => {
            let d = if key == "chapter-prev" { -1. } else { 1. };
            line(pt(d * 6., -6.), pt(d * 6., 6.));
            line(pt(-4. * d, -5.), pt(2. * d, 0.));
            line(pt(2. * d, 0.), pt(-4. * d, 5.));
        }
        "bookmark" => {
            draw.add(Shape::closed_line(
                vec![
                    pt(-5.8, -7.),
                    pt(5.8, -7.),
                    pt(5.8, 7.),
                    pt(0., 3.5),
                    pt(-5.8, 7.),
                ],
                pen,
            ));
        }
        "pen" => {
            draw.add(Shape::closed_line(
                vec![
                    pt(-7., 7.),
                    pt(-6., 3.),
                    pt(4.5, -7.5),
                    pt(7.5, -4.5),
                    pt(-3., 6.),
                ],
                pen,
            ));
            line(pt(1.8, -4.8), pt(4.8, -1.8));
        }
        "book" => {
            for d in [-1., 1.] {
                draw.add(Shape::closed_line(
                    vec![
                        pt(0., -5.),
                        pt(3. * d, -6.5),
                        pt(7.5 * d, -6.5),
                        pt(7.5 * d, 5.),
                        pt(3. * d, 5.),
                        pt(0., 6.5),
                    ],
                    pen,
                ));
            }
        }
        "clock" => {
            draw.circle_stroke(p, 7.5, pen);
            line(pt(0., -4.), pt(0., 0.));
            line(pt(0., 0.), pt(3., 2.));
        }
        "split" => {
            line(pt(0., -8.), pt(0., 8.));
            for d in [-1., 1.] {
                draw.add(Shape::line(
                    vec![
                        pt(3. * d, -6.),
                        pt(7. * d, -6.),
                        pt(7. * d, 6.),
                        pt(3. * d, 6.),
                    ],
                    pen,
                ));
            }
        }

        "panel" => {
            draw.rect_stroke(
                rect(p.x - 8., p.y - 7., 16., 14.),
                3,
                pen,
                StrokeKind::Inside,
            );
            line(pt(-2., -6.), pt(-2., 6.));
        }
        "canvas" => {
            draw.rect_stroke(
                rect(p.x - 8., p.y - 7., 16., 12.),
                2,
                pen,
                StrokeKind::Inside,
            );
            line(pt(0., 5.), pt(0., 7.));
            line(pt(-4., 7.), pt(4., 7.));
        }
        "fonts" => {
            line(pt(-7., -6.), pt(6., -6.));
            line(pt(0., -6.), pt(0., 7.));
            line(pt(-3., 7.), pt(3., 7.));
            line(pt(-7., -6.), pt(-7., -3.));
            line(pt(6., -6.), pt(6., -3.));
        }
        "hide" | "eye" => {
            let path = vec![
                pt(-8., 0.),
                pt(-5., -3.5),
                pt(0., -5.),
                pt(5., -3.5),
                pt(8., 0.),
                pt(5., 3.5),
                pt(0., 5.),
                pt(-5., 3.5),
            ];
            draw.add(Shape::closed_line(path, pen));
            draw.circle_stroke(p, 1.8, pen);
            if key == "hide" {
                line(pt(-7., -7.), pt(7., 7.))
            }
        }
        "lock" => {
            draw.rect_stroke(
                rect(p.x - 6., p.y - 1., 12., 9.),
                2,
                pen,
                StrokeKind::Inside,
            );
            draw.rect_stroke(
                rect(p.x - 3.7, p.y - 7., 7.4, 7.5),
                3,
                pen,
                StrokeKind::Inside,
            );
        }
        "undo" | "redo" => {
            let d = if key == "undo" { 1. } else { -1. };
            draw.add(Shape::line(
                vec![
                    pt(-6. * d, -3.),
                    pt(3. * d, -3.),
                    pt(6. * d, -1.),
                    pt(6. * d, 3.),
                    pt(3. * d, 5.),
                    pt(-3. * d, 5.),
                ],
                pen,
            ));
            line(pt(-6. * d, -3.), pt(-2. * d, -7.));
            line(pt(-6. * d, -3.), pt(-2. * d, 1.));
        }
        "addbox" | "hole" => {
            draw.rect_stroke(
                rect(p.x - 7., p.y - 7., 14., 14.),
                2,
                pen,
                StrokeKind::Inside,
            );
            if key == "hole" {
                for x in -1..=1 {
                    let x = x as f32 * 4.;
                    line(pt(x - 2., 4.), pt(x + 2., -4.));
                }
            } else {
                line(pt(0., -4.), pt(0., 4.));
                line(pt(-4., 0.), pt(4., 0.));
            }
        }
        "list" => {
            for y in [-5., 0., 5.] {
                draw.circle_filled(pt(-7., y), 1., c);
                line(pt(-3., y), pt(7., y));
            }
        }
        "diag" => {
            draw.circle_stroke(pt(-2., -2.), 5.5, pen);
            line(pt(2., 2.), pt(7., 7.));
        }
        "refresh" => {
            let path = (0..26)
                .map(|i| {
                    let t = i as f32 * 0.206 - 0.53;
                    pt(t.cos() * 6., t.sin() * 6.)
                })
                .collect();
            draw.add(Shape::line(path, pen));
            line(pt(5., -3.), pt(5., -7.));
            line(pt(5., -3.), pt(1., -3.));
        }
        "close" => {
            line(pt(-5., -5.), pt(5., 5.));
            line(pt(-5., 5.), pt(5., -5.));
        }
        "move" => {
            line(pt(-7., 0.), pt(7., 0.));
            line(pt(0., -7.), pt(0., 7.));
            for d in [-1., 1.] {
                for q in [-1., 1.] {
                    line(pt(q * 7., 0.), pt(q * 4., d * 2.));
                    line(pt(0., q * 7.), pt(d * 2., q * 4.));
                }
            }
        }

        "shelf" => {
            for x in [-7., -2.] {
                draw.rect_stroke(
                    rect(p.x + x, p.y - 7., 4., 14.),
                    1.,
                    pen,
                    StrokeKind::Inside,
                );
            }
            line(pt(4., -6.), pt(7., 6.));
            line(pt(-6., 3.), pt(-4., 3.));
        }
        "scenes" => {
            for x in [-7., 1.] {
                for y in [-7., 1.] {
                    draw.rect_stroke(
                        rect(p.x + x, p.y + y, 6.5, 6.5),
                        1.8,
                        pen,
                        StrokeKind::Inside,
                    );
                }
            }
        }
        "scan" => {
            for x in [-1., 1.] {
                for y in [-1., 1.] {
                    let a = pt(7. * x, 7. * y);
                    line(a, pt(3. * x, 7. * y));
                    line(a, pt(7. * x, 3. * y));
                }
            }
            line(pt(-8., 0.), pt(8., 0.));
        }
        "open" => {
            draw.rect_stroke(
                Rect::from_center_size(pt(0., 1.), vec2(13., 15.)),
                2.,
                pen,
                StrokeKind::Inside,
            );
            for y in [-2., 1., 4.] {
                line(pt(-3., y), pt(3., y))
            }
        }
        "play" => {
            draw.add(Shape::convex_polygon(
                vec![pt(-4., -6.), pt(6., 0.), pt(-4., 6.)],
                c,
                Stroke::NONE,
            ));
        }
        "catalog" => {
            draw.circle_stroke(pt(-1.8, -1.8), 6.2, pen);
            line(pt(2.8, 2.8), pt(8., 8.));
        }
        "info" => {
            draw.circle_stroke(p, 8., pen);
            draw.circle_filled(pt(0., -3.6), 1.1, c);
            line(pt(0., -0.6), pt(0., 4.));
        }
        "settings" => {
            for (x, y) in [(-2.5, -4.), (2.5, 4.)] {
                line(pt(-8., y), pt(x - 2.5, y));
                line(pt(x + 2.5, y), pt(8., y));
                draw.circle_stroke(pt(x, y), 2.5, pen);
            }
        }
        "prev" | "next" => {
            let sign = if key == "prev" { -1. } else { 1. };
            line(pt(-2.5 * sign, -5.), pt(2.5 * sign, 0.));
            line(pt(2.5 * sign, 0.), pt(-2.5 * sign, 5.));
        }
        "more" => {
            for x in [-6., 0., 6.] {
                draw.circle_filled(pt(x, 0.), 1.5, c);
            }
        }
        "paint-format" => {
            draw.rect_stroke(
                Rect::from_center_size(pt(-1., -5.), vec2(13., 6.)),
                1.7,
                pen,
                StrokeKind::Inside,
            );
            line(pt(5., -5.), pt(8., -5.));
            line(pt(8., -5.), pt(8., 0.));
            line(pt(8., 0.), pt(0., 1.));
            line(pt(0., 1.), pt(0., 3.));
            draw.rect_filled(Rect::from_center_size(pt(0., 5.5), vec2(3.4, 6.)), 1.5, c);
        }
        "row-down" => {
            line(pt(-5., -2.5), pt(0., 2.5));
            line(pt(0., 2.5), pt(5., -2.5));
        }
        "outline" => {
            draw.rect_stroke(
                Rect::from_center_size(p, vec2(17., 13.)),
                2.,
                pen,
                StrokeKind::Inside,
            );
            for y in [-2., 2.] {
                line(pt(-5., y), pt(5., y));
            }
        }
        "plus" => {
            line(pt(-5., 0.), pt(5., 0.));
            line(pt(0., -5.), pt(0., 5.));
        }
        "minus" => line(pt(-5., 0.), pt(5., 0.)),
        "check" => {
            line(pt(-4., 0.), pt(-1., 3.));
            line(pt(-1., 3.), pt(4., -3.))
        }
        _ => {}
    }
}
#[derive(Clone, Copy)]
enum Kind {
    Flat,
    Plain,
    Tint,
    Main,
    Active,
}
fn btn(
    ui: &mut Ui,
    r: Rect,
    id: impl std::hash::Hash,
    key: &str,
    caption: &str,
    kind: Kind,
) -> Response {
    let res = ui
        .interact(r, ui.id().with(id), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    let h = res.hovered() && ui.is_enabled();
    let (bg, fg, border) = match kind {
        Kind::Main => (
            if h { palette().active } else { palette().solid },
            palette().on_solid,
            Color32::TRANSPARENT,
        ),
        Kind::Plain => (
            if h { palette().base } else { palette().paper },
            palette().text,
            palette().border,
        ),
        Kind::Tint => (
            if h { palette().hover } else { palette().tint },
            palette().accent,
            Color32::TRANSPARENT,
        ),
        Kind::Flat => (
            if h {
                palette().hover
            } else {
                Color32::TRANSPARENT
            },
            if h { palette().accent } else { palette().label },
            Color32::TRANSPARENT,
        ),
        Kind::Active => (palette().paper, palette().accent, Color32::TRANSPARENT),
    };
    let fill = if res.is_pointer_button_down_on() {
        if matches!(kind, Kind::Main) {
            palette().active
        } else {
            palette().tint
        }
    } else {
        bg
    };
    let hover = ui
        .ctx()
        .animate_bool_with_time(res.id.with("hover"), h, 0.1);
    let fill = if matches!(kind, Kind::Flat) && !res.is_pointer_button_down_on() {
        palette().hover.gamma_multiply(hover)
    } else {
        fill
    };
    ui.painter()
        .rect(r, 7, fill, Stroke::new(1., border), StrokeKind::Inside);
    focus_ring(ui, &res);
    let mut x = r.center();
    if !key.is_empty() {
        let w = if caption.is_empty() {
            0.
        } else {
            ui.painter()
                .layout_no_wrap(caption.to_string(), reg(13.), fg)
                .size()
                .x
                + 7.
        };
        pict(ui, x - vec2(w / 2., 0.), key, fg);
        if w > 0. {
            x.x += 11.;
        }
    }
    if !caption.is_empty() {
        let mut local = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
        if !ui.is_enabled() {
            local.set_opacity(0.55);
        }
        local.text(
            x,
            MID,
            caption,
            if matches!(kind, Kind::Main | Kind::Active) {
                bold(13.)
            } else {
                reg(13.)
            },
            fg,
        );
    }
    res
}
fn confirmed_enter(ui: &Ui) -> bool {
    ui.input(|i| i.key_pressed(Key::Enter) && !i.events.iter().any(|v| matches!(v, Event::Ime(_))))
}

fn field(ui: &mut Ui, title: &str) {
    ui.label(RichText::new(title).size(12.5).color(palette().label));
}
fn choice<T: PartialEq + Clone>(
    ui: &mut Ui,
    key: &str,
    current: &mut T,
    options: impl IntoIterator<Item = (T, String)>,
) {
    let all: Vec<_> = options.into_iter().collect();
    let caption = all
        .iter()
        .find(|(v, _)| v == current)
        .map_or("", |(_, s)| s);
    ComboBox::from_id_salt(key)
        .width(ui.available_width())
        .height(260.)
        .selected_text(caption)
        .truncate()
        .show_ui(ui, |ui| {
            for (v, s) in all {
                ui.selectable_value(current, v, s);
            }
        });
}
fn numeric<N: egui::emath::Numeric>(ui: &mut Ui, num: &mut N, min: N, max: N, speed: f64) {
    ui.add_sized(
        [ui.available_width(), 30.],
        DragValue::new(num)
            .range(min..=max)
            .speed(speed)
            .max_decimals(3),
    );
}
include!("inspect.rs");
fn modal(a: &mut Editor, ctx: &egui::Context) {
    let dialog = a.dialog;
    if dialog != Dialog::Book {
        return;
    }
    let mut close = false;
    let mut from = None;
    let frame = Frame::new()
        .fill(palette().paper)
        .corner_radius(13)
        .inner_margin(22)
        .shadow(ctx.style().visuals.popup_shadow);
    let resp = Modal::new(Id::new(("modal", dialog as u8)))
        .frame(frame)
        .show(ctx, |ui| {
            let width = (ui.ctx().screen_rect().width() - 98.).clamp(426., 650.);
            ui.set_width(width);
            ui.horizontal(|ui| {
                ui.label(RichText::new("编辑与粘贴").font(bold(17.)));
                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .button("清空草稿")
                        .on_hover_text("只清空这次输入，关闭后仍可返回原书")
                        .clicked()
                    {
                        a.paste_text("")
                    }
                    if a.book_original {
                        ui.add(
                            Label::new(RichText::new(&a.title).size(13.).color(palette().label))
                                .truncate(),
                        );
                    }
                });
            });
            ui.add_space(8.);
            {
                let mut go = false;
                ui.horizontal(|ui| {
                    let search = ui.add_sized(
                        [width - 125., 34.],
                        TextEdit::singleline(&mut a.search)
                            .hint_text("输入章节或内容查找")
                            .margin(Margin::symmetric(8, 5)),
                    );
                    if a.search_focus {
                        search.request_focus()
                    }
                    if search.changed() {
                        a.book_error.clear()
                    }
                    if ui.button("查找下一处").clicked()
                        || (search.lost_focus() && confirmed_enter(ui))
                    {
                        let skip = a
                            .book_edit
                            .char_indices()
                            .nth(a.cursor + 1)
                            .map_or(a.book_edit.len(), |(i, _)| i);
                        if !a.search.is_empty()
                            && let Some(n) = a.book_edit[skip..]
                                .find(&a.search)
                                .map(|n| n + skip)
                                .or_else(|| a.book_edit.find(&a.search))
                        {
                            a.cursor = a.book_edit[..n].chars().count();
                            a.book_error.clear();
                            go = true;
                        } else {
                            a.book_error = "没有找到对应内容".into()
                        }
                    }
                });
                if !a.book_error.is_empty() {
                    ui.colored_label(palette().caution, &a.book_error);
                }
                let count = if a.book_original {
                    a.reader.text.len()
                } else {
                    a.book_edit.chars().count()
                };
                let height = (ctx.screen_rect().height() - 270.).clamp(220., 410.);
                if count > 150_000 {
                    let start = a.cursor.saturating_sub(100);
                    let part: Vec<char> = if a.book_original {
                        a.reader
                            .text
                            .get(start..)
                            .unwrap_or_default()
                            .iter()
                            .take(850)
                            .copied()
                            .collect()
                    } else {
                        a.book_edit.chars().skip(start).take(850).collect()
                    };
                    let from = (a.cursor - start).min(part.len());
                    let end = (from + a.search.chars().count().max(1)).min(part.len());
                    let mut job = egui::text::LayoutJob::default();
                    for (slice, active) in [
                        (&part[..from], false),
                        (&part[from..end], true),
                        (&part[end..], false),
                    ] {
                        job.append(
                            &slice.iter().collect::<String>(),
                            0.,
                            TextFormat {
                                font_id: reg(15.),
                                color: if active {
                                    palette().emphasis
                                } else {
                                    palette().text
                                },
                                background: if active {
                                    palette().tint
                                } else {
                                    Color32::TRANSPARENT
                                },
                                ..Default::default()
                            },
                        );
                    }
                    field(ui, "长文仅预览当前位置，可查找或拖动字位。");
                    let mut scroll = ScrollArea::vertical()
                        .id_salt("long-sample")
                        .max_height(height - 65.);
                    if go || a.scroll_to {
                        scroll = scroll.vertical_scroll_offset(0.)
                    }
                    scroll.show(ui, |ui| {
                        ui.label(job);
                    });
                    a.scroll_to = false;
                    ui.add(Slider::new(&mut a.cursor, 0..=count.saturating_sub(1)).text("字位"));
                } else {
                    ScrollArea::vertical()
                        .id_salt("textscroll")
                        .max_height(height)
                        .show(ui, |ui| {
                            let id = Id::new("text-book");
                            let mut edit = TextEdit::multiline(&mut a.book_edit)
                                .id(id)
                                .desired_width(width - 14.)
                                .desired_rows(18)
                                .font(reg(15.))
                                .margin(10)
                                .show(ui);
                            if edit.response.changed() {
                                a.book_original = false;
                                a.book_error.clear()
                            }
                            if go || a.scroll_to {
                                let cur = egui::text::CCursor::new(a.cursor);
                                let sel = egui::text::CCursorRange::two(
                                    cur,
                                    egui::text::CCursor::new(
                                        (a.cursor + if go { a.search.chars().count() } else { 0 })
                                            .min(count),
                                    ),
                                );
                                edit.state.cursor.set_char_range(Some(sel));
                                edit.state.store(ui.ctx(), id);
                                if !a.search_focus {
                                    edit.response.request_focus();
                                }
                                ui.scroll_to_rect(
                                    edit.galley
                                        .pos_from_cursor(&edit.galley.from_ccursor(cur))
                                        .translate(edit.galley_pos.to_vec2()),
                                    Some(egui::Align::Center),
                                );
                                a.scroll_to = false;
                            } else if let Some(range) = edit.cursor_range {
                                a.cursor = range
                                    .primary
                                    .ccursor
                                    .index
                                    .min(range.secondary.ccursor.index)
                            }
                        });
                    ui.label(
                        RichText::new(format!(
                            "光标位置 {} / {} 字    修改仅在当前阅读中生效",
                            a.cursor, count
                        ))
                        .color(palette().label),
                    );
                }
            }

            ui.add_space(6.);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    a.search_focus = false;
                    let title = if a.cursor > 0 {
                        "从光标处阅读"
                    } else {
                        "使用这段文字"
                    };
                    if ui
                        .add(
                            Button::new(
                                RichText::new(title)
                                    .font(bold(13.))
                                    .color(palette().on_solid),
                            )
                            .fill(palette().solid)
                            .min_size(vec2(120., 34.)),
                        )
                        .clicked()
                    {
                        from = Some(a.cursor)
                    }
                    if a.cursor > 0 && ui.button("从头阅读").clicked() {
                        from = Some(0)
                    }
                    if ui.button("取消").clicked() {
                        close = true
                    }
                });
            });
        });
    if let Some(offset) = from {
        a.apply_book(offset);
        return;
    }
    if (close || resp.should_close()) && dialog == a.dialog {
        a.dialog = Dialog::None;
        a.book_edit.clear();
    }
}

include!("ui_shell.rs");
