//! Typography uses logical points. OCR and the rasterizer use physical pixels.
use super::*;
use chameleon::plain::{self, Style};
use serde::{Deserialize, Serialize};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetLayeredWindowAttributes, GetWindowLongPtrW, LWA_ALPHA,
    SetLayeredWindowAttributes, SetWindowLongPtrW, WS_EX_LAYERED,
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub style: Style,
    pub opacity: u8,
    pub pinned: bool,
    // The old auto_hide_tools=false was written even for untouched profiles.
    // Only an explicit 7.3 pin keeps the new top strip permanently open.
    pub toolbar_pinned: bool,
    pub auto_paper: bool,
    pub ink_offset: i8,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            style: Style {
                line_gap: 9,
                inset: 0,
                ..Default::default()
            },
            opacity: 88,
            pinned: true,
            toolbar_pinned: false,
            auto_paper: true,
            ink_offset: 0,
        }
    }
}

impl Preferences {
    pub(crate) fn adopt_plain(&mut self, style: &Style, dpi: f64) {
        if *self == Self::default() && *style != Style::default() {
            self.style = scaled(style.clone(), dpi.recip());
        }
    }
    pub(super) fn paper(&self, sample: Option<Color32>) -> Color32 {
        sample
            .filter(|_| self.auto_paper)
            .unwrap_or(palette().paper)
    }
    fn exact_style(&self, sampled: &Style) -> bool {
        self.ink_offset == 0 && self.style == *sampled
    }

    fn ink(&self, paper: Color32) -> Color32 {
        let automatic = || surface::auto_ink(paper, self.opacity, self.ink_offset);
        match self.style.color {
            Some([r, g, b]) if !self.auto_paper || readable([r, g, b], paper) => {
                Color32::from_rgb(r, g, b)
            }
            _ => automatic(),
        }
    }
}

fn scaled(mut style: Style, scale: f64) -> Style {
    style.face.size *= scale;
    if let Some(face) = &mut style.latin {
        face.size *= scale;
    }
    style.line_gap = (f64::from(style.line_gap) * scale).round() as i32;
    style.tracking *= scale;
    style.inset = (f64::from(style.inset) * scale).round() as i32;
    style
}

fn readable(ink: [u8; 3], paper: Color32) -> bool {
    let value = |c: Color32| Rgba::from(c).intensity() + 0.05;
    let a = value(Color32::from_rgb(ink[0], ink[1], ink[2]));
    let b = value(paper);
    a.max(b) / a.min(b) >= 3.0
}

pub fn apply_sample(a: &mut Editor, style: Style) {
    let mut sample = scaled(style, f64::from(a.ctx.pixels_per_point()).recip());
    // A light-on-dark sample must not turn white on a light reading surface.
    let paper = a
        .config
        .free
        .paper(a.view.pocket.as_ref().and_then(|p| p.backdrop.color));
    sample.color = sample.color.filter(|&ink| readable(ink, paper));
    sample.inset = a.config.free.style.inset;
    sample.align = a.config.free.style.align.clone();
    if let Some((applied, _)) = a.free_sample.as_mut() {
        applied.clone_from(&sample);
    }
    a.config.free.style = sample;
    a.config.free.ink_offset = 0;
    if let Some(v) = &mut a.view.pocket {
        v.reset_position(a.reader.offset);
        v.notice = None;
        v.tools.hide();
        v.score = a.free_sample.as_ref().map(|(_, score)| *score);
    }
    a.save();
    a.ctx.request_repaint();
}

pub fn sample_error(a: &mut Editor, msg: impl Into<String>) {
    if let Some(v) = &mut a.view.pocket {
        v.notice = Some((Instant::now() + Duration::from_secs(4), msg.into()));
    }
    a.ctx.request_repaint();
}

/// winit owns the native window. Preserve its other style bits when switching
/// levels, and undo the layer when handing the window back to the workbench.
#[derive(Default)]
pub(super) struct Shade {
    original: Option<(u32, u8, u32)>,
    alpha: Option<u8>,
}

impl Shade {
    pub(super) fn set(&mut self, window: isize, opacity: u8, shown: bool) {
        if window == 0 {
            return;
        }
        let hwnd = window as _;
        // A zero alpha window is excluded from hit testing. A single alpha
        // unit lets the next pointer enter arrive without a global listener.
        let alpha = if shown {
            ((opacity.clamp(20, 100) as u16 * 255 + 50) / 100) as u8
        } else {
            1
        };
        unsafe {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let layered = ex & WS_EX_LAYERED as isize != 0;
            if layered && self.alpha == Some(alpha) {
                return;
            }
            if self.alpha.is_none() && layered {
                let (mut key, mut a, mut flags) = (0, 255, LWA_ALPHA);
                GetLayeredWindowAttributes(hwnd, &mut key, &mut a, &mut flags);
                self.original = Some((key, a, flags));
            }
            if !layered {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex | WS_EX_LAYERED as isize);
            }
            if SetLayeredWindowAttributes(hwnd, 0, alpha, LWA_ALPHA) != 0 {
                self.alpha = Some(alpha);
            } else if !layered {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex);
            }
        }
    }

    pub(super) fn restore(&self, window: isize) {
        if self.alpha.is_none() {
            return;
        }
        let hwnd = window as _;
        unsafe {
            if let Some((key, a, flags)) = self.original {
                SetLayeredWindowAttributes(hwnd, key, a, flags);
            } else {
                let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex & !(WS_EX_LAYERED as isize));
            }
        }
    }
}

#[derive(PartialEq)]
struct Layout {
    style: Style,
    size: [usize; 2],
    start: usize,
    text: usize,
    step: Step,
}

pub(super) struct Page {
    key: Layout,
    texture: TextureHandle,
    next: usize,
    layout: model::Document,
}

fn page_end(text: &[char], page: &chameleon::reader::Page, step: Step) -> usize {
    if step == Step::Row && page.end < text.len() {
        let leading = text[page.start..]
            .iter()
            .take_while(|&&c| c == '\n')
            .count();
        return page.start + leading + page.rows.first().map_or(0, |r| r.text.chars().count());
    }
    // Keep bookmarks at the end of the visible text. The renderer consumes
    // the paragraph separator at the start of the following page.
    if page.end < text.len() && page.end > page.start + 1 && text[page.end - 1] == '\n' {
        page.end - 1
    } else {
        page.end
    }
}

impl Page {
    pub(super) fn previous(&self, book: &chameleon::reader::Reader) -> usize {
        let single;
        let doc = if self.key.step == Step::Row {
            single = model::Document {
                lines: self.layout.lines.first().cloned().into_iter().collect(),
                ..Default::default()
            };
            &single
        } else {
            &self.layout
        };
        let mut lo = 0;
        let mut hi = book.offset;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let page = chameleon::reader::paginate(doc, &book.text, mid, true);
            if page_end(&book.text, &page, Step::Page) < book.offset {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    }
}

pub(super) fn rows(
    ui: &Ui,
    body: Rect,
    book: &chameleon::reader::Reader,
    prefs: &Preferences,
    paper: Color32,
    step: Step,
    cache: &mut Option<Page>,
) -> usize {
    let scale = ui.ctx().pixels_per_point();
    let mut style = scaled(prefs.style.clone(), f64::from(scale));
    let ink = prefs.ink(paper);
    // Cache coverage independently of paper/ink so moving between
    // backgrounds does not repaginate or upload a new page texture.
    style.color = Some([0; 3]);
    let size = (body.size() * scale).round();
    let max = ui.input(|i| i.max_texture_side) as f32;
    let size = [
        size.x.clamp(6., max) as usize,
        size.y.clamp(6., max) as usize,
    ];
    let key = Layout {
        style,
        size,
        start: book.offset,
        text: book.text.as_ptr() as usize,
        step,
    };
    if cache.as_ref().is_none_or(|p| p.key != key) {
        let (w, h) = (size[0] as u32, size[1] as u32);
        let prior = cache
            .take()
            .filter(|p| p.key.style == key.style && p.key.size == size && p.key.step == step);
        let (doc, texture) = if let Some(old) = prior {
            (old.layout, Some(old.texture))
        } else {
            let mut doc = plain::free_layout(w, h, &key.style);
            if let Some(last) = doc.lines.last() {
                // Distribute the sub-line remainder over the two margins.
                // Keep the measured pitch, baseline and all glyphs intact.
                let remainder = (h as i32 - last.zone.bottom() - doc.lines[0].zone.y).max(0);
                let dy = remainder / 2;
                for line in &mut doc.lines {
                    line.ink.y += dy;
                    line.zone.y += dy;
                    line.fit.baseline += dy;
                }
            }
            if step == Step::Single {
                doc.lines.truncate(1);
            }
            (doc, None)
        };
        let page = chameleon::reader::paginate(&doc, &book.text, book.offset, true);
        let next = page_end(&book.text, &page, step);
        let map = plain::ink_mask(&doc, &page, w, h);
        let image = ColorImage {
            size,
            pixels: map
                .as_raw()
                .iter()
                .map(|&a| Color32::from_white_alpha(a))
                .collect(),
        };
        let texture = if let Some(mut texture) = texture {
            texture.set(image, TextureOptions::NEAREST);
            texture
        } else {
            ui.ctx()
                .load_texture("free-page", image, TextureOptions::NEAREST)
        };
        *cache = Some(Page {
            key,
            texture,
            next,
            layout: doc,
        });
    }
    let page = cache.as_ref().unwrap();
    let body = Rect::from_min_size(
        ((body.min.to_vec2() * scale).round() / scale).to_pos2(),
        vec2(size[0] as f32, size[1] as f32) / scale,
    );
    ui.painter().image(
        page.texture.id(),
        body,
        Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
        ink,
    );
    page.next
}

pub(super) fn settings(a: &mut Editor, ctx: &Context) {
    let mut done = false;
    let mut sample = false;
    let prefs = &mut a.config.free;
    let before = prefs.clone();
    let old_step = a.config.reading.step;
    let view = a.view.pocket.as_mut().unwrap();
    let c = palette();
    CentralPanel::default()
        .frame(Frame::new().fill(c.paper))
        .show(ctx, |ui| {
            let r = ui.max_rect().shrink2(vec2(16., 10.));
            let x = r.left();
            let y = r.top();
            let w = r.width();
            let right = r.right();
            let header = rect(x, y, w - 260., 32.);
            if move_area(ui, header, "free-style-move").drag_started() {
                view.normal_origin = None;
            }
            label(
                ui,
                header.left_center(),
                LEFT,
                "阅读样式",
                bold(16.),
                c.text,
            );
            if btn(
                ui,
                rect(right - 254., y, 84., 32.),
                "reset-style",
                "",
                "恢复默认",
                Kind::Flat,
            )
            .clicked()
            {
                let pinned = prefs.pinned;
                *prefs = Preferences {
                    pinned,
                    ..Default::default()
                };
            }
            sample = btn(
                ui,
                rect(right - 163., y, 88., 32.),
                "free-sample",
                "scan",
                "采样",
                Kind::Plain,
            )
            .on_hover_text("框选一段文字，应用它的字体与间距")
            .clicked();
            done = btn(
                ui,
                rect(right - 68., y, 68., 32.),
                "free-done",
                "",
                "完成",
                Kind::Main,
            )
            .clicked();
            let current = prefs.ink(prefs.paper(view.backdrop.color));
            let style = &mut prefs.style;
            let width = (w - 24.) / 2.;
            let second = x + width + 24.;
            let family = rect(x, y + 46., width, 36.);
            plain_panel::pick_family(&mut sub_ui(ui, family, "free-family"), style);
            let row = rect(second, y + 46., width, 36.);
            label(ui, row.left_center(), LEFT, "字色", reg(13.5), c.label);
            let mut ink = style
                .color
                .unwrap_or([current.r(), current.g(), current.b()]);
            let block = rect(row.left() + 58., row.top() + 2., width - 120., 32.);
            let mut color_ui = sub_ui(ui, block, "free-color");
            color_ui.spacing_mut().interact_size = block.size();
            if color_ui
                .color_edit_button_srgb(&mut ink)
                .on_hover_text("选择文字颜色")
                .changed()
            {
                style.color = Some(ink);
                prefs.ink_offset = 0;
            }
            if btn(
                ui,
                rect(right - 56., row.top() + 2., 56., 32.),
                "free-auto-color",
                "",
                "自动",
                if style.color.is_none() {
                    Kind::Tint
                } else {
                    Kind::Flat
                },
            )
            .clicked()
            {
                style.color = None;
            }
            let mut value = |title: &str,
                             x: f32,
                             dy: f32,
                             num: &mut f64,
                             range: std::ops::RangeInclusive<f64>,
                             step: f64| {
                let mut cell = sub_ui(ui, rect(x, y + dy, width, 38.), title);
                plain_panel::value(&mut cell, title, num, range, step, "");
            };
            let old = style.face.size;
            value("字号", x, 91., &mut style.face.size, 6.0..=88., 0.5);
            if old != style.face.size
                && let Some(latin) = &mut style.latin
            {
                latin.size = (latin.size * style.face.size / old.max(1.)).clamp(6., 120.);
            }
            let mut weight = f64::from(style.face.weight);
            value("字重", second, 91., &mut weight, 100.0..=900., 100.);
            if weight.round() as i32 != style.face.weight {
                style.face.weight = weight.round() as i32;
                if let Some(latin) = &mut style.latin {
                    latin.weight = style.face.weight
                }
            }
            value("字距", x, 133., &mut style.tracking, -2.0..=32., 0.5);
            let mut gap = f64::from(style.line_gap);
            value("行距", second, 133., &mut gap, 0.0..=120., 1.);
            style.line_gap = gap.round() as i32;
            let mut pad = f64::from(style.inset);
            value("边距", x, 175., &mut pad, 0.0..=120., 1.);
            style.inset = pad.round() as i32;
            plain_panel::alignment(
                &mut sub_ui(ui, rect(second, y + 175., width, 38.), "free-align"),
                style,
            );
            let back = rect(x, y + 221., width, 34.);
            let res = btn(
                ui,
                back,
                "auto-paper",
                "",
                "",
                if prefs.auto_paper {
                    Kind::Tint
                } else {
                    Kind::Plain
                },
            )
            .on_hover_text("依据窗口下方的背景调整纸色");
            if res.clicked() {
                prefs.auto_paper = !prefs.auto_paper;
            }
            let paper = prefs.paper(view.backdrop.color);
            let swatch =
                Rect::from_center_size(back.left_center() + vec2(17., 0.), Vec2::splat(16.));
            ui.painter().rect(
                swatch,
                4,
                paper,
                Stroke::new(1., c.muted),
                StrokeKind::Inside,
            );
            label(
                ui,
                back.left_center() + vec2(35., 0.),
                LEFT,
                "自动取背景色",
                reg(13.),
                if prefs.auto_paper { c.accent } else { c.text },
            );
            if prefs.auto_paper {
                pict(ui, back.right_center() - vec2(18., 0.), "check", c.accent);
            }
            let adjust = rect(second, y + 220., width, 36.);
            label(
                ui,
                adjust.left_center(),
                LEFT,
                "字色偏移",
                reg(13.),
                c.label,
            );
            let mut slider = sub_ui(ui, adjust.with_min_x(second + 60.), "free-ink-offset");
            slider.spacing_mut().slider_width = slider.available_width() - 46.;
            slider.spacing_mut().interact_size.y = 30.;
            slider.horizontal_centered(|ui| {
                if ui
                    .add(Slider::new(&mut prefs.ink_offset, -30..=50))
                    .on_hover_text("向左更柔和，向右更清晰")
                    .changed()
                {
                    prefs.style.color = None;
                }
            });
            let steps = rect(x, y + 263., width, 36.);
            label(ui, steps.left_center(), LEFT, "翻页", reg(13.5), c.label);
            let mut settings = sub_ui(ui, steps.with_min_x(x + 45.), "free-scroll-steps");
            panels::segments(
                &mut settings,
                "free-step",
                &mut a.config.reading.step,
                &[
                    (Step::Page, "整页"),
                    (Step::Row, "逐行"),
                    (Step::Single, "单行"),
                ],
            );
            let tools = rect(second, y + 263., width, 36.);
            label(
                ui,
                tools.left_center(),
                LEFT,
                "窗口置顶",
                reg(13.5),
                c.label,
            );
            let mut option = sub_ui(ui, tools.with_min_x(second + 71.), "free-window-pin");
            panels::segments(
                &mut option,
                "free-window-level",
                &mut prefs.pinned,
                &[(true, "开"), (false, "关")],
            );
            rule(ui, x, y + 306., w);
            let preview = rect(x, y + 315., w, (r.height() - 316.).max(1.));
            ui.painter().rect_filled(preview, 6, paper);
            rows(
                ui,
                preview.shrink2(vec2(7., 6.)),
                &a.reader,
                prefs,
                paper,
                a.config.reading.step,
                &mut view.page,
            );
            if let Some((base, ratio)) = &a.free_sample {
                let changed = !prefs.exact_style(base);
                let caption = if header.width() >= 184. {
                    format!("采样匹配度 {:.1}%", 100. * ratio)
                } else {
                    format!("{:.1}%", 100. * ratio)
                };
                clip_text(
                    ui,
                    header.with_min_x(x + 76.),
                    &caption,
                    reg(12.),
                    if changed { c.muted } else { c.accent },
                );
            }
        });
    let view = a.view.pocket.as_mut().unwrap();
    if before.pinned != a.config.free.pinned {
        pin(ctx, a.config.free.pinned);
    }
    if before != a.config.free || old_step != a.config.reading.step {
        if before.style != a.config.free.style || old_step != a.config.reading.step {
            view.reset_position(a.reader.offset);
        }
        view.save_style = true;
        ctx.request_repaint();
    }
    if done || sample {
        picker::close(a, false);
        if sample {
            a.sample_free();
        }
    } else if view.save_style && !ctx.input(|i| i.pointer.any_down()) {
        view.save_style = false;
        a.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chameleon::reader::Reader;

    #[test]
    fn old_defaults_auto_hide_without_changing_the_window_level() {
        let legacy: Preferences = serde_json::from_str(
            r#"{"pinned":false,"auto_hide_tools":false,"toolbar_bottom":true,"opacity":64}"#,
        )
        .unwrap();
        assert!(!legacy.toolbar_pinned && !legacy.pinned && legacy.opacity == 64);
        let saved = serde_json::to_string(&Preferences {
            toolbar_pinned: true,
            ..legacy
        })
        .unwrap();
        assert!(!saved.contains("auto_hide_tools") && !saved.contains("toolbar_bottom"));
        assert!(
            serde_json::from_str::<Preferences>(&saved)
                .unwrap()
                .toolbar_pinned
        );
    }

    #[test]
    fn turns_reuse_the_page_surface_without_a_hidden_color_image() {
        let ctx = Context::default();
        let bounds = Rect::from_min_size(Pos2::ZERO, vec2(489., 117.));
        let prefs = Preferences::default();
        let book = Reader::new(&"左侧的一扇窗被推开了。".repeat(512), true);
        let mut cache = None;
        let mut first = None;
        let mut state = book;
        for _ in 0..12 {
            let _ = ctx.run(RawInput::default(), |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    rows(
                        ui,
                        bounds,
                        &state,
                        &prefs,
                        Color32::WHITE,
                        Step::Page,
                        &mut cache,
                    );
                });
            });
            let p = cache.as_ref().unwrap();
            let key = (p.texture.id(), p.layout.lines.as_ptr());
            assert_eq!(*first.get_or_insert(key), key);
            assert!(p.layout.source.is_empty() && p.layout.grid.is_empty());
            assert!(p.next > state.offset);
            state.seek(p.next);
        }
    }
    #[test]
    fn sampled_size_round_trip_keeps_each_script_and_tracking() {
        let mut prefs = Preferences::default();
        prefs.style.face.size = 18.;
        prefs.style.latin = Some(model::Face::new("Arial", 16., 500, 112));
        prefs.style.tracking = 0.75;
        prefs.style.line_gap = 8;
        let physical = scaled(prefs.style.clone(), 1.5);
        assert_eq!(physical.face.size, 27.);
        assert_eq!(physical.latin.as_ref().unwrap().size, 24.);
        assert_eq!(physical.line_gap, 12);
        assert_eq!(scaled(physical, 1. / 1.5), prefs.style);
        let saved = serde_json::to_string(&prefs).unwrap();
        assert_eq!(serde_json::from_str::<Preferences>(&saved).unwrap(), prefs);
        assert!(!readable([248; 3], Color32::WHITE));
        assert!(readable([248; 3], Color32::from_rgb(23, 26, 30)));
    }

    #[test]
    fn manual_type_and_tint_edits_dim_the_last_score() {
        let mut prefs = Preferences::default();
        let original = prefs.style.clone();
        assert!(prefs.exact_style(&original));
        prefs.opacity = 45;
        assert!(prefs.exact_style(&original));
        prefs.style.face.size += 1.;
        assert!(!prefs.exact_style(&original));
        prefs.style = original.clone();
        prefs.ink_offset = -12;
        assert!(!prefs.exact_style(&original));
        assert_eq!(prefs.paper(Some(Color32::GRAY)), Color32::GRAY);
        prefs.auto_paper = false;
        assert_eq!(prefs.paper(Some(Color32::GRAY)), palette().paper);
    }

    #[test]
    fn mixed_text_raster_reuses_the_page_and_reflows_only_when_needed() {
        let ctx = Context::default();
        let body = Rect::from_min_size(pos2(12., 39.), vec2(461., 71.));
        let book = Reader::new(
            &"夜色里，Toby 的台灯投下影子，一行字写着 2026-12-31。".repeat(25),
            true,
        );
        let mut prefs = Preferences::default();
        let mut cache = None;
        let mut render = |prefs: &Preferences| {
            let _ = ctx.run(RawInput::default(), |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    rows(
                        ui,
                        body,
                        &book,
                        prefs,
                        Color32::WHITE,
                        Step::Page,
                        &mut cache,
                    );
                });
            });
            let p = cache.as_ref().unwrap();
            (p.texture.id(), p.next, p.layout.lines.len())
        };
        let first = render(&prefs);
        assert!(first.1 > 40 && first.2 >= 3);
        prefs.opacity = 55;
        assert_eq!(first, render(&prefs));
        prefs.style.tracking = 5.;
        let spaced = render(&prefs);
        assert_ne!(spaced.0, first.0);
        assert!(spaced.1 < first.1);
        prefs.style.line_gap += 16;
        let taller = render(&prefs);
        assert!(taller.1 < spaced.1 && taller.2 < spaced.2);
    }
}
