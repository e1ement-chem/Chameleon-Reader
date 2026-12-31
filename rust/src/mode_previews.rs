//! Read-only, native previews for the two home choices. All card text
//! is authored here, independent of the selected book and screen content.
use super::*;
use egui::emath::GuiRounding;
use std::time::Duration;

#[derive(Clone, Copy, Default)]
struct Clock {
    last: f64,
    elapsed: f64,
    checked: Option<f64>,
    motion: bool,
}

fn animations_enabled() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
    };
    let mut enabled = 1i32;
    // SAFETY: SPI_GETCLIENTAREAANIMATION writes one Win32 BOOL.
    unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            (&mut enabled as *mut i32).cast(),
            0,
        ) == 0
            || enabled != 0
    }
}

pub(super) fn elapsed(ui: &Ui) -> f64 {
    let (now, active) = ui.input(|i| {
        (
            i.time,
            i.focused && !i.viewport().minimized.unwrap_or(false),
        )
    });
    // Only one clock and one refresh request per frame across all cards.
    let (elapsed, refresh) = ui.data_mut(|data| {
        let c = data.get_temp_mut_or_default::<Clock>(Id::new("home-animation-clock"));
        if c.checked.is_none_or(|at| now - at > 5.) {
            c.motion = animations_enabled();
            c.checked = Some(now);
        }
        let dt = now - c.last;
        let refresh = active && c.motion && (dt != 0. || now == 0.);
        if refresh && dt > 0. && dt < 0.35 {
            c.elapsed += dt;
        }
        c.last = now;
        (if c.motion { c.elapsed } else { 0. }, refresh)
    });
    if refresh {
        ui.ctx().request_repaint_after(Duration::from_millis(33));
    }
    elapsed
}
pub(super) fn draw(ui: &Ui, area: Rect, mode: usize) {
    if ui.is_rect_visible(area) {
        draw_at(ui, area, mode, elapsed(ui));
    }
}

fn ease(t: f32, start: f32, end: f32) -> f32 {
    let x = ((t - start) / (end - start)).clamp(0., 1.);
    x * x * (3. - 2. * x)
}

fn cursor(p: &Painter, tip: Pos2, down: bool) {
    let c = palette();
    if down {
        p.circle_filled(tip, 8., c.solid.gamma_multiply(0.22));
    }
    let points = [
        (0., 0.),
        (1., 15.),
        (4.7, 12.),
        (8., 19.),
        (11., 17.),
        (7.5, 10.7),
        (13., 10.),
    ]
    .map(|(x, y)| tip + vec2(x, y) * if down { 0.84 } else { 0.95 });
    // Draw a concave arrow as two convex faces, with one shared outline.
    p.add(Shape::convex_polygon(
        vec![points[0], points[1], points[2], points[5], points[6]],
        c.text,
        Stroke::NONE,
    ));
    p.add(Shape::convex_polygon(
        points[2..=5].to_vec(),
        c.text,
        Stroke::NONE,
    ));
    p.add(Shape::closed_line(
        points.to_vec(),
        Stroke::new(1., c.paper),
    ));
}

/// Each pixel belongs to exactly one text layer, including at loop reset.
fn text_layers(b: Rect, x: f32, t: f32) -> (Rect, Rect) {
    let mut original = b;
    let mut novel = b;
    if t < 0.88 {
        original.max.x = x;
        novel.min.x = x;
    } else {
        // Reset a whole row at a time so glyphs never appear sliced in half.
        let row = ((t - 0.88) * (4. / 0.12)).round() as usize;
        let y = lerp(b.y_range(), [0., 0.32, 0.54, 0.735, 1.][row]);
        original.min.y = y;
        novel.max.y = y;
    }
    (original, novel)
}

fn itinerary(columns: usize) -> ([&'static str; 4], [&'static str; 4], usize) {
    match columns {
        19.. => (
            [
                "海滨考察日程",
                "六月八日上午九点，在一楼大厅集合出发。",
                "六月九日下午三点，跟随讲解员参观展览。",
                "六月十日晚上八点，乘坐大巴返回出发地。",
            ],
            [
                "海边的一天",
                "天边透出一线微光，第一艘渔船缓缓靠岸。",
                "斜阳穿过薄薄云层，白鹭贴着水面飞过。",
                "星光洒满整个海湾，岸边小店还亮着灯火。",
            ],
            9,
        ),
        16.. => (
            [
                "周末出行安排",
                "周六上午九点，在一楼大厅集合。",
                "周六下午三点，参观当地博物馆。",
                "周六晚上八点，乘车返回出发地。",
            ],
            [
                "海边的一天",
                "海上晨雾散去，小船陆续回到港口。",
                "斜阳穿过云层，白鹭贴着水面低飞。",
                "岸边灯火渐明，月亮爬上了桅杆。",
            ],
            7,
        ),
        12.. => (
            [
                "周末行程",
                "上午九点，门口集合出发。",
                "下午三点，参观美术馆。",
                "晚上八点，乘车返回。",
            ],
            [
                "海边小镇",
                "晨雾散去，小船回到港口。",
                "斜阳渐低，白鹭飞过水面。",
                "灯火渐明，月亮爬上桅杆。",
            ],
            5,
        ),
        _ => (
            ["行程", "九点，集合。", "三点，看展。", "八点，返程。"],
            ["湖畔", "清晨，雾散。", "午后，风起。", "入夜，灯明。"],
            3,
        ),
    }
}

/// The list numbering and dividers stay put throughout the wipe.
fn substitute(p: &Painter, b: Rect, t: f32, size: f32) {
    let c = palette();
    let pad = (b.width() * 0.056).clamp(11., 24.);
    let left = b.left() + pad;
    let num_width = size * 1.56;
    let max_len = ((b.width() - 2. * pad - num_width) / size).floor() as usize;
    let (source, novel, prefix) = itinerary(max_len);
    let h = b.height();
    let y0 = b.top() + h * 0.19;
    let step = h * 0.19;
    let ink = |i: usize| if i == 0 { c.accent } else { c.text };
    // The static and first frames split at a comma, never through a glyph.
    let mid = left + num_width + size * prefix as f32;
    let progress = ease(t, 0.075, 0.805);
    let offset = (mid - b.center().x).clamp(-b.width() * 0.25, b.width() * 0.25);
    let x = p.round_to_pixel_center(
        lerp(b.x_range(), progress) + 4. * offset * progress * (1. - progress),
    );
    let (original, replacement) = text_layers(b, x.clamp(b.left(), b.right()), t);
    let original = p.with_clip_rect(original);
    let replacement = p.with_clip_rect(replacement);
    for i in 0..4 {
        let pos = if i == 0 {
            pos2(left, y0)
        } else {
            let y = y0 + step * (i as f32 + 0.35);
            p.text(
                pos2(left, y),
                LEFT,
                ["", "1.", "2.", "3."][i],
                reg(size),
                c.accent,
            );
            pos2(left + num_width, y)
        };
        let font = if i == 0 { bold(size + 3.) } else { reg(size) };
        original.text(pos, LEFT, source[i], font.clone(), ink(i));
        replacement.text(pos, LEFT, novel[i], font, ink(i));
    }
    p.hline(
        left..=b.right() - pad,
        y0 + step * 0.69,
        Stroke::new(1., c.border),
    );
    if (0.075..0.805).contains(&t) {
        let top = b.top() + 4.;
        let bottom = b.bottom() - 4.;
        let strength = ease(t, 0.075, 0.125) * (1. - ease(t, 0.755, 0.805));
        let color = c.accent.gamma_multiply(strength);
        p.vline(x, top..=bottom, Stroke::new(5., color.gamma_multiply(0.11)));
        p.vline(x, top..=bottom, Stroke::new(1.6, color));
        for y in [top, bottom] {
            p.circle_filled(pos2(x, y), 2.5, color);
        }
    }
}

/// The sample, the toolbar and the book each have a reserved rectangle.
/// Reuse one font/ink pair for the sample and the completed reading window.
#[derive(Clone, Copy)]
struct Demo {
    base: Rect,
    slide: Vec2,
    header: f32,
    sample_y: f32,
    leading: f32,
    inset: f32,
    size: f32,
    rows: usize,
}

impl Demo {
    fn new(b: Rect, size: f32) -> Self {
        let w = b.width();
        let h = b.height();
        let rows = if h < 142. { 1 } else { 2 };
        let header = (h * 0.15).clamp(21., 31.);
        let leading = (size * 1.62).min(h * 0.135);
        let size = if rows == 1 {
            size.min((h * 0.53 - header) * 0.59)
        } else {
            size.min(leading * 0.70)
        };
        let base = rect(
            b.left() + w * 0.04,
            b.top() + h * 0.386,
            w * 0.816,
            h * 0.53,
        );
        Self {
            base,
            slide: vec2(w * 0.115, h * 0.07),
            header,
            sample_y: b.top() + h * 0.172,
            leading,
            inset: (w * 0.04).clamp(9., 18.),
            size,
            rows,
        }
    }
    fn window(&self, t: f32) -> Rect {
        let x = ease(t, 0.575, 0.725) - ease(t, 0.805, 0.925);
        let y = ease(t, 0.6, 0.735) - ease(t, 0.785, 0.905);
        self.base.translate(self.slide * vec2(x, y))
    }
    fn line_delta(&self, j: usize) -> f32 {
        (j as f32 - (self.rows - 1) as f32 * 0.5) * self.leading
    }
    fn copy(&self) -> ([&'static str; 2], [&'static str; 2]) {
        let cols = ((self.base.width() - self.inset - 36.) / self.size) as usize;
        match (self.rows, cols) {
            (1, 16..) => (
                ["明天下午三点，请到会议室开会。", ""],
                ["我推开窗，街灯在雾里亮了起来。", ""],
            ),
            (1, 13..) => (
                ["项目例会定在周一上午九点。", ""],
                ["风从石桥那边一阵阵吹来。", ""],
            ),
            (1, 11..) => (["周一上午九点例会。", ""], ["风从石桥那边吹来。", ""]),
            (1, _) => (["明早开会。", ""], ["晚风渐凉。", ""]),
            (_, 17..) => (
                [
                    "明天下午三点，在二楼会议室开例会。",
                    "请大家提前准备好本周的进度表。",
                ],
                [
                    "风从河堤那边吹来，掀动半开的书页。",
                    "岸边有人撑起了伞，雨又落了下来。",
                ],
            ),
            (_, 13..) => (
                ["明天下午三点在二楼开例会。", "请提前准备好本周进度表。"],
                ["风吹过窗台，掀动书页。", "远处的街灯一盏盏亮了起来。"],
            ),
            (_, 10..) => (
                ["周一上午九点开会。", "请提前准备好资料。"],
                ["晚风吹动了窗帘。", "街灯一盏盏亮起。"],
            ),
            _ => (["明早开会。", "记得带笔。"], ["风吹过桥。", "岸边灯亮。"]),
        }
    }
}

fn imitation(ui: &Ui, p: &Painter, b: Rect, t: f32, size: f32) {
    let c = palette();
    let d = Demo::new(b, size.min(16.));
    // Snap only the origin, so toolbar icons never appear/disappear when
    // the two edges cross pixel boundaries on fractional DPI monitors.
    let win = Rect::from_min_size(
        d.window(t).min.round_to_pixels(p.pixels_per_point()),
        d.base.size().round_to_pixels(p.pixels_per_point()),
    );
    let (original, novel) = d.copy();
    let picked_ink = c.accent.lerp_to_gamma(c.label, 0.38);
    let picked = if d.size >= 15. {
        bold(d.size)
    } else {
        reg(d.size)
    };
    let left = d.base.left() + d.inset;
    let mut width = 0.0_f32;
    for (i, &text) in original.iter().take(d.rows).enumerate() {
        let source = p.text(
            pos2(left, d.sample_y + d.line_delta(i)),
            LEFT,
            text,
            picked.clone(),
            picked_ink,
        );
        width = width.max(source.width());
    }
    let bounds = Rect::from_center_size(
        pos2(left + width * 0.5, d.sample_y),
        vec2(
            width + 14.,
            d.size * 1.5 + 6. + d.leading * (d.rows - 1) as f32,
        ),
    );
    let select = ease(t, 0.186, 0.327);
    let cover = 1. - ease(t, 0.444, 0.504);
    let tip = bounds.min.lerp(bounds.max, select);
    let header_y = win.top() + d.header * 0.5;
    let mid = header_y + win.height() * 0.5;
    let drag = ease(t, 0.54, 0.57) - ease(t, 0.923, 0.945);
    p.rect(
        win,
        7,
        c.paper,
        Stroke::new(1., c.off.lerp_to_gamma(c.accent, drag)),
        StrokeKind::Inside,
    );
    p.hline(
        (win.left() + 1.)..=(win.right() - 1.),
        win.top() + d.header,
        Stroke::new(1., c.border),
    );
    let ink = c.label;
    let pitch = (win.width() * 0.085).clamp(21., 27.);
    let right = win.right() - pitch * 0.55;
    let tools: &[&str] = match win.width() {
        230.0.. => &["close", "hide", "scan", "fonts", "diag"],
        194.0.. => &["close", "hide", "scan", "fonts"],
        158.0.. => &["close", "hide", "scan"],
        _ => &["close", "scan"],
    };
    let hot = ease(t, 0.012, 0.056) * (1. - ease(t, 0.35, 0.42));
    let mut scan = Pos2::ZERO;
    for (i, &key) in tools.iter().enumerate() {
        let center = pos2(right - i as f32 * pitch, header_y);
        let color = if key == "scan" {
            scan = center;
            p.rect_filled(
                Rect::from_center_size(center, vec2(pitch - 1., d.header - 1.)),
                4,
                c.solid.gamma_multiply(0.125 * hot),
            );
            ink.lerp_to_gamma(c.accent, hot)
        } else {
            ink
        };
        pict(ui, center, key, color);
    }
    let label = if win.width() >= 285. {
        "第二章  风吹河岸    26%"
    } else if win.width() >= 194. {
        "第二章   26%"
    } else {
        "26%"
    };
    pict(ui, pos2(win.left() + 13., header_y), "list", ink);
    p.text(pos2(win.left() + 26., header_y), LEFT, label, reg(11.), ink);

    // Cross the font boundary only when opacity is low. No two versions
    // of the same text ever share a pixel during the transition.
    for (i, &line) in novel.iter().take(d.rows).enumerate() {
        let at = t - i as f32 * 0.013;
        let style = ease(at, 0.35, 0.395) * (1. - ease(at, 0.93, 0.976));
        let color = c.muted.lerp_to_gamma(picked_ink, style);
        let font = if style >= 0.5 {
            picked.clone()
        } else {
            reg((d.size - 1.5).max(10.))
        };
        p.text(
            pos2(win.left() + d.inset, mid + d.line_delta(i)),
            LEFT,
            line,
            font,
            color.gamma_multiply(0.28 + 0.72 * (style * 2. - 1.).abs()),
        );
    }
    for dx in [5., 8.] {
        let at = win.right_bottom() - vec2(3., 3.);
        p.line_segment(
            [at - vec2(dx, 0.), at - vec2(0., dx)],
            Stroke::new(1., c.muted),
        );
    }
    if select > 0. && cover > 0. {
        let selection = Rect::from_min_max(bounds.min, tip);
        p.rect(
            selection,
            3,
            c.solid.gamma_multiply(0.08 * cover),
            Stroke::new(1.2, c.solid.gamma_multiply(cover)),
            StrokeKind::Middle,
        );
    }
    let grab = pos2(win.right() - 21., mid - 3.);
    let aim = scan + vec2(-2., -1.);
    let pointer = aim
        .lerp(tip, ease(t, 0.076, 0.174))
        .lerp(grab, ease(t, 0.448, 0.54))
        .lerp(aim, ease(t, 0.94, 0.998));
    cursor(
        p,
        pointer,
        (0.038..0.078).contains(&t) || (0.186..0.347).contains(&t) || (0.568..0.926).contains(&t),
    );
}

pub(super) fn draw_at(ui: &Ui, area: Rect, mode: usize, elapsed_seconds: f64) {
    if area.width() < 160. || area.height() < 109. {
        return;
    }
    let c = palette();
    let p = ui.painter().with_clip_rect(ui.clip_rect().intersect(area));
    p.rect_filled(area, 8, c.workspace);
    let inset = vec2(
        (area.width() * 0.06).clamp(7., 21.),
        (area.height() * 0.076).clamp(7., 19.),
    );
    let b = area.shrink2(inset).round_to_pixels(p.pixels_per_point());
    p.rect_filled(b, 7, c.paper);
    let size = (b.width() * 0.043)
        .clamp(11., 17.)
        .min((b.height() * 0.125).max(11.));
    match mode {
        0 => substitute(
            &p,
            b,
            (elapsed_seconds / 6.8 + 0.44).rem_euclid(1.) as f32,
            size,
        ),
        _ => imitation(
            ui,
            &p,
            b,
            (elapsed_seconds / 9.6 + 5. / 12.).rem_euclid(1.) as f32,
            size,
        ),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wipe_never_overlays_source_and_replacement() {
        let b = rect(19., 17., 238., 165.);
        for i in 0..=1000 {
            let t = i as f32 / 1000.;
            let (original, replacement) =
                text_layers(b, lerp(b.x_range(), ease(t, 0.075, 0.805)), t);
            assert!(b.contains_rect(original) && b.contains_rect(replacement));
            assert!(!original.intersect(replacement).is_positive());
            assert!((original.area() + replacement.area() - b.area()).abs() < 0.01);
        }
    }
    #[test]
    fn picked_and_dragged_text_never_touch_the_toolbar_or_leave_the_card() {
        for (w, h) in [
            (140., 92.),
            (203., 119.),
            (274., 139.),
            (300., 160.),
            (334., 185.),
            (443., 215.),
            (491., 230.),
        ] {
            let b = rect(4., 2., w, h);
            let d = Demo::new(b, (w * 0.043).clamp(11., 17.).min((h * 0.125).max(11.)));
            let (source, novel) = d.copy();
            for j in 0..d.rows {
                assert!(source[j].chars().count() as f32 * d.size + d.inset + 10. < d.base.width());
                assert!(novel[j].chars().count() as f32 * d.size + d.inset + 26. < d.base.width());
                assert!(d.sample_y + d.line_delta(j) + d.size * 0.75 < d.base.top());
            }
            for i in 0..=1000 {
                let win = d.window(i as f32 / 1000.);
                assert!(b.contains_rect(win));
                let mid = win.center().y + d.header * 0.5;
                let half = d.size * 0.7 + d.line_delta(d.rows - 1);
                assert!(mid - half > win.top() + d.header);
                assert!(mid + half < win.bottom());
            }
            assert_eq!(d.window(0.), d.window(1.));
            assert!(d.window(0.75).left() > d.window(0.).left());
        }
    }

    #[test]
    fn list_wipe_pauses_at_matching_punctuation() {
        for cols in [9, 12, 16, 19] {
            let (source, novel, cut) = itinerary(cols);
            for text in source.iter().skip(1).chain(novel.iter().skip(1)) {
                assert!(text.chars().count() <= cols);
                assert_eq!(text.chars().nth(cut - 1), Some('，'));
            }
        }
    }
}
