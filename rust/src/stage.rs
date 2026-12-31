//! Direct manipulation in source pixel coordinates. Gestures are one history entry.
use super::*;
use chameleon::{model::Segment, reader};
#[path = "preview_surface.rs"]
mod preview_surface;
include!("region_ui.rs");
#[derive(Clone, PartialEq)]
struct Snapshot {
    tuning: Vec<Tuning>,
    holes: Vec<model::Rect>,
    icon_groups: Vec<Vec<model::Rect>>,
    selected: usize,
    range: Option<(usize, usize)>,
}
#[derive(Clone, Copy)]
enum Gesture {
    Pan(Vec2),
    Icons(model::Rect),
    Box,
    Move(i32, i32),
    Left(i32, i32),
    Right(i32),
    Text(usize),
    Stretch(u16, f32),
    Hole(usize, model::Rect),
}
#[derive(Default)]
pub struct Canvas {
    pub settings_tab: usize,
    pub more_keys: bool,
    surface: preview_surface::Surface,
    pub frames_hidden: bool,
    pub score_order: u8,
    pub block: Option<model::Rect>,
    pub recut: Option<usize>,
    pub rail_width: f32,
    pub pocket: Option<super::pocket::Pocket>,
    pub row_boxes: Vec<(usize, Rect)>,
    pub scroll_row: bool,

    pub(super) zoom: f32,
    pan: Vec2,
    drag: Option<(Pos2, Gesture)>,
    pub range: Option<(usize, usize)>,
    pub selected: bool,
    pub drawer: bool,
    pub view_rect: Option<Rect>,
    pub rail_rect: Option<Rect>,
    pub(super) rows: row_tools::State,
    regions: RegionPicker,
    pub(super) font_query: String,
    pub(super) font_filter: usize,
    pub(super) han_fonts: std::collections::HashSet<String>,
    pub record_key: Option<usize>,
    pub recording_shortcut: bool,
    pub unavailable_keys: Vec<Action>,
    pub manual_key: Option<usize>,
    pub seek_preview: Option<usize>,
    pub show_marks: bool,
    pub toc_query: String,
    pub(super) span_font_query: String,
    pub(super) span_mono: bool,
    pub jump_toc: bool,
    pub forget_book: Option<String>,
    pub(super) sample_font: String,
    pub(super) trace_zoom: usize,
    pub(super) trace_line: Option<usize>,
    pub(super) compare: Option<(usize, Vec<TextureHandle>)>,
    pub(super) font_textures: std::collections::HashMap<String, TextureHandle>,
    pub(super) font_stamp: (u64, u32),
    pub(super) focus_line: bool,

    pub last_bounds: Option<(Rect, f32)>,
    pub last_tool: Option<Rect>,
    pub on_screen: Vec<Rect>,
    pub pin_button: Option<Rect>,
    pub score_sort_button: Option<Rect>,
    pub region_button: Option<Rect>,

    before: Option<Snapshot>,
    desktop_session: Option<(Snapshot, Vec<model::Rect>)>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
}
impl Canvas {
    pub fn pixel_view(&mut self) {
        self.zoom = 1.;
        self.pan = Vec2::ZERO;
    }
    #[allow(dead_code)]
    pub fn show_code_fonts(&mut self) {
        self.font_filter = 5;
        self.font_query.clear();
    }
    pub fn show_imports(&mut self) {
        self.font_filter = 3;
        self.font_query.clear();
    }
    pub(super) fn reset_zoom(&mut self) {
        self.zoom = 0.;
        self.pan = Vec2::ZERO;
    }
    pub fn reset(&mut self) {
        self.surface.reset();
        self.block = None;
        self.recut = None;
        self.row_boxes.clear();
        self.rows = Default::default();
        self.region_button = None;
        self.regions = RegionPicker::default();
        self.frames_hidden = false;
        self.scroll_row = false;
        self.seek_preview = None;
        self.sample_font.clear();
        self.zoom = 0.;
        self.pan = Vec2::ZERO;
        self.clear_history();
        self.drag = None;
        self.selected = false;
        self.drawer = false;
        self.range = None;
        self.focus_line = false;
        self.last_bounds = None;
        self.last_tool = None;
        self.on_screen.clear();
    }
    pub fn focus(&mut self, _i: usize) {
        self.rows.clear_tools();
        self.block = None;
        self.range = None;
        self.selected = true;
    }
    pub fn clear_history(&mut self) {
        self.compare = None;
        self.trace_line = None;
        self.undo.clear();
        self.redo.clear();
        self.before = None;
        self.desktop_session = None;
    }
    pub fn load(&mut self, ctx: &Context, img: RgbImage) {
        if img.width() > 0 && img.height() > 0 {
            self.surface.load(ctx, img);
        }
    }
    pub fn end_selection(&mut self) {
        self.rows.clear_tools();
        self.block = None;
        self.recut = None;
        self.selected = false;
        self.drag = None;
        self.last_tool = None;
        self.range = None;
    }
}
fn snapshot(a: &Editor) -> Snapshot {
    Snapshot {
        tuning: a.doc.lines.iter().map(|l| l.tune.clone()).collect(),
        holes: a.doc.holes.clone(),
        icon_groups: a.doc.icon_groups.clone(),
        selected: a.index,
        range: a.view.range,
    }
}
/// Both kinds of reading windows replace the GPU canvas. Keep the source
/// document and undo state, but release caches until the workbench returns.
pub(super) fn release_preview(a: &mut Editor) {
    a.view.surface.reset();
    a.view.compare = None;
    a.view.font_textures.clear();
    a.scan_preview = None;
    chameleon::raster::release_worker_glyphs();
}

/// One desktop reading session becomes one undoable operation in the
/// window. The snapshot never crosses a changed or re-bound document.
pub(crate) fn start_session(a: &mut Editor) {
    a.view.rows.clear_tools();
    release_preview(a);
    a.view.before = None;
    a.view.desktop_session = Some((snapshot(a), a.doc.lines.iter().map(|l| l.ink).collect()));
}
pub(crate) fn finish_session(a: &mut Editor) {
    let Some((mut prior, positions)) = a.view.desktop_session.take() else {
        return;
    };
    if positions.len() > a.doc.lines.len()
        || positions.iter().zip(&a.doc.lines).any(|(r, l)| *r != l.ink)
    {
        a.view.clear_history();
        return;
    }
    // Newly fitted rows were never touched at the beginning of the
    // session. Do not turn their arrival into a synthetic user edit.
    prior.tuning.extend(
        a.doc
            .lines
            .iter()
            .skip(positions.len())
            .map(|l| l.tune.clone()),
    );
    push_if_edited(a, prior);
}
fn push_if_edited(a: &mut Editor, old: Snapshot) {
    let now = snapshot(a);
    if old.tuning.len() == now.tuning.len()
        && (old.tuning != now.tuning
            || old.holes != now.holes
            || old.icon_groups != now.icon_groups)
    {
        a.view.undo.push(old);
        a.view.redo.clear();
        if a.view.undo.len() > 48 {
            a.view.undo.remove(0);
        }
    }
}

pub(super) fn track(a: &mut Editor, ctx: &Context) {
    if a.busy || a.plain_active || a.view.choosing_regions() {
        return;
    }
    if ctx.input(|i| i.pointer.any_pressed()) && a.view.before.is_none() {
        a.view.before = Some(snapshot(a));
    }
    if !ctx.input(|i| i.pointer.any_down())
        && let Some(old) = a.view.before.take()
    {
        push_if_edited(a, old);
    }
}
pub(super) fn checkpoint(a: &mut Editor) {
    if a.view.before.is_none() {
        a.view.before = Some(snapshot(a));
    }
}
pub(super) fn history(a: &mut Editor, redo: bool) {
    let entry = if redo {
        a.view.redo.pop()
    } else {
        a.view.undo.pop()
    };
    let Some(old) = entry else { return };
    if old.tuning.len() != a.doc.lines.len() {
        a.view.clear_history();
        return;
    }
    let now = snapshot(a);
    if redo {
        a.view.undo.push(now)
    } else {
        a.view.redo.push(now)
    }
    for (l, t) in a.doc.lines.iter_mut().zip(old.tuning) {
        l.tune = t
    }
    a.doc.holes = old.holes;
    a.doc.icon_groups = old.icon_groups;
    a.select_line(old.selected);
    a.view.range = old.range;
    a.change();
    a.view.before = None;
}
pub(super) fn begin_box(a: &mut Editor, hole: bool, redraw: bool) {
    if a.selection.is_some() && a.making_hole == hole {
        cancel(a);
        return;
    }
    a.view.block = None;
    a.view.recut = None;
    a.making_hole = hole;
    a.selection = Some(redraw.then_some(a.index));
    a.view.drag = None;
    a.view.range = None;
    a.view.selected = false;
    a.mode = Mode::Source;
    a.dirty = true;
}
pub(super) fn cancel(a: &mut Editor) {
    if a.view.choosing_regions() {
        cancel_regions(a);
        return;
    }
    a.view.rows.clear_tools();
    if a.view.drag.take().is_some()
        && let Some(old) = a.view.before.take()
    {
        for (l, t) in a.doc.lines.iter_mut().zip(old.tuning) {
            l.tune = t;
        }
        a.doc.holes = old.holes;
        a.doc.icon_groups = old.icon_groups;
    }
    a.selection = None;
    a.view.block = None;
    a.view.recut = None;
    a.making_hole = false;
    a.view.range = None;
    a.view.selected = false;
    a.view.drawer = false;
    a.mode = Mode::Replace;
    a.dirty = true;
}
fn zoom(a: &mut Editor, scale: f32, point: Pos2, frame: Rect, delta: f32) {
    let z = (scale * delta).clamp(0.08, 10.);
    a.view.pan += (point - frame.center() - a.view.pan) * (z / scale - 1.);
    a.view.zoom = z;
}
pub(super) fn row_for(a: &Editor, i: usize) -> Option<&reader::Row> {
    a.page
        .visible_field(i)
        .filter(|row| a.mode == Mode::Replace && !row.keep && !row.positions.is_empty())
}
fn original_x(a: &Editor, i: usize, p: f32) -> usize {
    if let Some(row) = row_for(a, i) {
        return row
            .positions
            .partition_point(|x| *x <= p as f64)
            .saturating_sub(1);
    }
    let l = &a.doc.lines[i];
    let n = l.text().chars().count().max(1);
    if l.fit.positions.is_empty() {
        return (((p - l.ink.x as f32) / l.ink.w.max(1) as f32 * n as f32).floor() as usize)
            .min(n - 1);
    }
    l.fit
        .positions
        .partition_point(|x| *x <= p as f64)
        .saturating_sub(1)
        .min(n - 1)
}
pub(super) fn open_range(a: &mut Editor) {
    if let Some(l) = a.doc.lines.get(a.index) {
        let n = row_for(a, a.index).map_or_else(|| l.text().chars().count(), |r| r.positions.len());
        if n == 0 {
            return;
        }
        a.view.range = reader::display_spans(l, row_for(a, a.index))
            .first()
            .map(|s| (s.start, s.end.min(n)))
            .filter(|&(i, j)| i < j && j <= n)
            .or(Some((0, n)));
        a.view.selected = true;
        a.view.focus_line = true;
    }
}
fn selection(a: &Editor) -> Option<Segment> {
    let l = a.doc.lines.get(a.index)?;
    let (start, end) = a.view.range?;
    let pieces = reader::segment_pieces(&l.tune.segments, start, end);
    let uniform = pieces.windows(2).all(|p| p[0].percent == p[1].percent);
    Some(Segment {
        start,
        end,
        percent: pieces
            .first()
            .filter(|_| uniform)
            .map_or(100, |s| s.percent),
        transparent: !pieces.is_empty() && pieces.iter().all(|s| s.transparent),
    })
}
fn apply_span(a: &mut Editor, mut s: Segment) {
    s.percent = s.percent.clamp(25, 300);
    let l = &mut a.doc.lines[a.index];
    l.tune.enabled = true;
    l.tune.separate(s.start, s.end);
    reader::resize_segment(&mut l.tune, &s);
    a.change()
}
pub(super) fn toggle(a: &mut Editor) {
    if let Some(s) = selection(a) {
        let l = &mut a.doc.lines[a.index];
        l.tune.separate(s.start, s.end);
        for mut piece in reader::segment_pieces(&l.tune.segments, s.start, s.end) {
            piece.transparent = !s.transparent;
            reader::set_segment(&mut l.tune, piece)
        }
        l.tune.enabled = true;
        a.change();
    } else if let Some(l) = a.doc.lines.get_mut(a.index) {
        l.tune.enabled = !l.tune.enabled;
        a.change()
    }
}
fn line_box(a: &Editor, i: usize) -> model::Rect {
    let l = &a.doc.lines[i];
    let mut b = l.ink;
    if a.mode == Mode::Replace
        && l.tune.enabled
        && let Some(row) = a.page.visible_field(i).filter(|r| !r.keep)
    {
        if let Some(area) = reader::field_bounds(l, row) {
            return area;
        }
        b.x = (l.fit.x as i32) + l.tune.dx;
        if l.tune.width == 0
            && let Some(p) = row.positions.first()
        {
            b.x = b.x.min(p.round() as i32);
        }
        b.y += l.tune.dy;
        b.w = if l.tune.width > 0 {
            l.tune.width
        } else {
            row.width.ceil().max(l.fit.advance).max(l.ink.w as f64) as i32
        };
    }
    b
}
fn interval(a: &Editor, i: usize) -> model::Rect {
    if i == a.index
        && let Some((first, end)) = a.view.range
    {
        let l = &a.doc.lines[i];
        return reader::visible_span(l, row_for(a, i), first, end);
    }
    line_box(a, i)
}

pub(super) fn available(a: &Editor, redo: bool) -> bool {
    if redo {
        !a.view.redo.is_empty()
    } else {
        !a.view.undo.is_empty()
    }
}
pub(super) fn zoom_step(a: &mut Editor, actual: f32, by: f32) {
    a.view.zoom = (actual * by).clamp(0.08, 10.);
    a.view.pan *= a.view.zoom / actual.max(0.01);
}
pub(super) fn fit(a: &mut Editor) {
    if a.view.zoom == 0. {
        a.view.pixel_view()
    } else {
        a.view.reset_zoom();
    }
}

fn floating(a: &mut Editor, ui: &mut Ui, frame: Rect, active: Rect) {
    let Some(line) = a.doc.lines.get(a.index) else {
        return;
    };
    let piece = selection(a);
    let bad = line.review.reason;
    let enabled = line.tune.enabled;
    let count = a
        .page
        .visible_field(a.index)
        .filter(|r| !r.keep)
        .map_or(line.fit.positions.len(), |r| r.positions.len());
    let width = if piece.is_some() {
        354.
    } else if enabled {
        362.
    } else {
        286.
    };
    let sheet = a.view.last_bounds.map_or(frame, |b| b.0);
    let preferred = if active.top() - frame.top() > 63. {
        active.top() - 56.
    } else {
        active.bottom() + 12.
    };
    // Fit mode already reserves approximately 53 points on each side.
    // Use that gutter before covering a neighbouring text line.
    let above = sheet.top() - frame.top() >= 51.;
    let below = frame.bottom() - sheet.bottom() >= 51.;
    let y = if above && (!below || active.center().y <= sheet.center().y) {
        (sheet.top() - 56.).max(frame.top() + 4.)
    } else if below {
        (sheet.bottom() + 12.).min(frame.bottom() - 48.)
    } else {
        preferred.clamp(frame.top() + 5., frame.bottom() - 49.)
    };
    let r = rect(
        (active.left() - 5.).clamp(
            frame.left() + 5.,
            (frame.right() - width - 5.).max(frame.left() + 5.),
        ),
        y,
        width,
        44.,
    );
    if !frame.intersects(active) {
        return;
    }
    a.view.last_tool = Some(r);
    let mut tools = sub_ui(ui, r.expand(4.), "floating");
    let ui = &mut tools;
    ui.painter().rect_filled(
        r.translate(vec2(0., 3.)).expand(1.),
        12,
        Color32::from_black_alpha(18),
    );
    let bar = Color32::from_rgb(32, 47, 41);
    ui.painter().rect_filled(r, 9, bar);
    ui.interact(r, ui.id().with("toolbar-base"), Sense::click());
    let x = r.left() + 6.;
    let y = r.center().y;
    let tool = |id: &str, key: &str, text: &str, dx: f32, w: f32, on: bool, tip: &str| {
        let b = rect(x + dx, y - 16., w, 32.);
        let res = ui
            .interact(b, ui.id().with(id), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(tip);
        if res.hovered() || on {
            ui.painter().rect_filled(
                b,
                6,
                if on {
                    Color32::from_rgb(26, 108, 82)
                } else {
                    Color32::from_white_alpha(27)
                },
            );
        }
        if key.is_empty() {
            label(ui, b.center(), MID, text, reg(13.), Color32::WHITE)
        } else {
            pict(ui, b.center(), key, Color32::WHITE)
        }
        res.clicked()
    };
    if let Some(mut s) = piece {
        label(
            ui,
            pos2(x + 10., y),
            LEFT,
            format!("选中 {} 字", s.end - s.start),
            reg(12.5),
            palette().paper,
        );
        let mut changed = false;
        if tool("narrow", "minus", "", 76., 29., false, "压窄 5%") {
            s.percent = s.percent.saturating_sub(5);
            changed = true
        }
        if tool(
            "reset",
            "",
            &format!("{}%", s.percent),
            106.,
            53.,
            false,
            "恢复原宽",
        ) {
            s.percent = 100;
            changed = true
        }
        if tool("stretch", "plus", "", 160., 29., false, "拉宽 5%") {
            s.percent += 5;
            changed = true
        }
        if tool(
            "clear",
            "",
            if s.transparent {
                "恢复覆盖"
            } else {
                "显示原文"
            },
            195.,
            82.,
            s.transparent,
            "保留后续字位，透出底层内容",
        ) {
            toggle(a)
        }
        if changed {
            apply_span(a, s)
        }
        if tool("done", "", "完成", 281., 59., false, "收起选段") {
            a.view.range = None;
        }
    } else if enabled {
        label(
            ui,
            pos2(x + 8., y),
            LEFT,
            "字数",
            reg(12.5),
            Color32::from_gray(214),
        );
        let mut value = if line.tune.limit == 0 {
            count
        } else {
            line.tune.limit
        };
        let prev = value;
        if tool("dec", "minus", "", 41., 29., false, "减少本行字数") {
            value = value.saturating_sub(1).max(1)
        }
        if tool(
            "limit",
            "",
            &format!("{value}"),
            72.,
            37.,
            false,
            "恢复自动字数",
        ) {
            value = 0
        }
        if tool("inc", "plus", "", 110., 29., false, "增加本行字数") {
            value = (value + 1).min(10000)
        }
        if value != prev {
            a.doc.lines[a.index].tune.limit = value;
            a.change()
        }
        if tool(
            "span",
            "",
            "分段",
            146.,
            55.,
            false,
            "拖过文字选段，或选择首个样式段",
        ) {
            open_range(a)
        }
        if tool(
            "retain",
            "",
            "显示原文",
            204.,
            77.,
            false,
            "本行不消耗书中文字",
        ) {
            toggle(a)
        }
        if tool(
            "adjust",
            "",
            "微调",
            285.,
            63.,
            a.view.drawer,
            "字体、字距、原文校正",
        ) {
            a.view.drawer = !a.view.drawer;
        }
    } else {
        label(
            ui,
            pos2(x + 8., y),
            LEFT,
            bad.map_or("已保留原文", |b| b.title()),
            reg(13.),
            Color32::from_rgb(255, 210, 139),
        );
        if tool(
            "enable",
            "",
            "仍然覆盖",
            119.,
            86.,
            true,
            "只为这一行手动启用",
        ) {
            toggle(a)
        }
        if tool("check", "", "校正", 211., 59., false, "更正识别文字") {
            a.view.drawer = true
        }
    }
}

pub(super) fn draw(a: &mut Editor, ui: &mut Ui, frame: Rect) {
    let p = ui.painter().with_clip_rect(frame);
    p.rect_filled(frame, 9, palette().workspace);
    if !a.view.surface.ready() {
        return;
    }
    let response = ui.interact(
        frame,
        ui.id().with("workspace-canvas"),
        Sense::click_and_drag(),
    );
    let pointer = ui.ctx().pointer_latest_pos();
    let hover = pointer
        .filter(|pt| response.hovered() && !a.view.last_tool.is_some_and(|b| b.contains(*pt)));
    let ppp = ui.ctx().pixels_per_point();
    let bounds = model::Rect::image(&a.doc.source);
    let size = vec2(bounds.w as _, bounds.h as _);
    if bounds.area() == 0 {
        return;
    }
    let scale = if a.view.zoom > 0. {
        a.view.zoom / ppp
    } else {
        ((frame.width() - 56.) / size.x)
            .min((frame.height() - 106.) / size.y)
            .min(2.0 / ppp)
            .max(0.01)
    };
    if a.view.focus_line
        && let Some(l) = a.doc.lines.get(a.index)
    {
        a.view.focus_line = false;
        let (cx, cy) = l.ink.center();
        a.view.pan = (size * 0.5 - vec2(cx as f32, cy as f32)) * scale;
    }
    let limit = (size * scale + frame.size()) * 0.5 - vec2(57., 56.);
    a.view.pan = a.view.pan.max(-limit).min(limit);
    let origin = frame.center() + a.view.pan - size * scale * 0.5;
    let top = (origin.to_vec2() * ppp).round().to_pos2() / ppp;
    let sheet = Rect::from_min_size(top, (size * scale * ppp).round() / ppp);
    a.view.last_bounds = Some((sheet, scale));
    let map = |b: model::Rect| {
        Rect::from_min_size(
            sheet.min + vec2(b.x as _, b.y as _) * scale,
            vec2(b.w as _, b.h as _) * scale,
        )
    };
    let local = |pt: Pos2| (pt - sheet.min) / scale;
    for (d, t) in [(5., 3), (2., 6), (0., 10)] {
        p.rect_filled(
            sheet.translate(vec2(0., 2.)).expand(d),
            4,
            Color32::from_black_alpha(t),
        );
    }
    a.view.surface.draw(&p, sheet, frame);
    if let Some(pt) = hover {
        let delta = ui.input(|i| i.smooth_scroll_delta.y);
        if delta.abs() > 0.01 && !a.view.regions.dragging() {
            zoom(a, scale * ppp, pt, frame, (delta * 0.005).exp());
        }
    }
    if a.plain_active || a.view.choosing_regions() {
        a.view.on_screen.clear();
        if a.plain_active {
            if response.dragged_by(PointerButton::Primary) {
                a.view.pan += response.drag_delta();
            }
            if response.double_clicked() {
                a.view.reset_zoom()
            }
            response.on_hover_cursor(CursorIcon::Grab);
        } else {
            region_canvas(a, ui, &response, &p, sheet, scale, bounds);
        }
        return;
    }
    let targets: Vec<_> = (0..a.doc.lines.len())
        .map(|i| map(line_box(a, i)))
        .collect();
    let find = |pt: Pos2| {
        targets
            .iter()
            .enumerate()
            .filter(|(_, b)| b.expand(3.).contains(pt))
            .min_by(|(_, b), (_, c)| {
                (b.center().y - pt.y)
                    .abs()
                    .total_cmp(&(c.center().y - pt.y).abs())
            })
            .map(|(i, _)| i)
    };
    let under = hover.and_then(find);
    let icons = a.doc.icon_rects();
    let icon_at = |pt: Pos2| {
        icons
            .iter()
            .find(|&&b| map(b).expand(2.).contains(pt))
            .copied()
    };
    let editing_rows = a.view.rows.brushing() || a.view.rows.grouped();
    let selected =
        a.view.selected && !editing_rows && a.index < a.doc.lines.len() && a.selection.is_none();
    let mut active = if selected {
        map(interval(a, a.index)).expand(3.)
    } else {
        Rect::NOTHING
    };
    let grip = |b: Rect| [b.left_center(), b.right_center()];
    let near = |b: Rect, pt: Pos2| grip(b).iter().position(|v| v.distance(pt) < 8.);
    let move_dot = |r: Rect| r.left_top() - vec2(11., 0.);
    let holes = a.doc.holes.iter().map(|h| map(*h)).collect::<Vec<_>>();
    let hole_at = |pt: Pos2| holes.iter().rposition(|h| h.contains(pt));
    if !a.view.frames_hidden || a.view.block.is_some() {
        for &b in &icons {
            let painted = map(b).expand(1.5);
            p.rect_stroke(
                painted,
                3,
                Stroke::new(1., palette().caution.gamma_multiply(0.64)),
                StrokeKind::Outside,
            );
        }
    }
    if let Some(marker) = a.view.block {
        if let Some(i) = a.doc.icon_group(marker) {
            for &r in &a.doc.icon_groups[i] {
                p.rect_stroke(
                    map(r).expand(3.),
                    3,
                    Stroke::new(1.8, palette().caution),
                    StrokeKind::Outside,
                );
            }
        } else {
            p.rect_stroke(
                map(marker).expand(3.),
                3,
                Stroke::new(1.8, palette().caution),
                StrokeKind::Outside,
            );
        }
    }
    for (i, l) in a.doc.lines.iter().enumerate() {
        if !targets[i].is_positive() {
            continue;
        }
        let b = targets[i].expand(2.);
        let multi = editing_rows && (a.view.rows.marked(i) || a.view.selected && i == a.index);
        if !a.view.frames_hidden {
            let pieces = reader::display_spans(l, row_for(a, i));
            if pieces.len() > 1 {
                for s in pieces {
                    let mark = s.rect;
                    if mark.w > 0 {
                        let r = map(mark);
                        let col = if l.tune.segments.iter().any(|part| {
                            part.transparent && part.start <= s.start && part.end > s.start
                        }) {
                            palette().caution
                        } else {
                            palette().accent
                        };
                        let col =
                            col.gamma_multiply(if selected && a.index == i { 0.75 } else { 0.42 });
                        p.vline(r.left(), b.top()..=b.top() + 4., Stroke::new(1.4, col));
                        p.vline(
                            r.left(),
                            b.bottom() - 4.0..=b.bottom(),
                            Stroke::new(1.4, col),
                        );
                        p.hline(
                            (r.left() + 1.)..=r.right().max(r.left() + 1.),
                            b.bottom(),
                            Stroke::new(1.2, col),
                        );
                    }
                }
            }
        }
        if selected && i == a.index {
            continue;
        }
        let hold = !l.tune.enabled;
        if multi || !a.view.frames_hidden {
            let color = if hold {
                palette().caution
            } else {
                palette().accent
            };
            p.rect(
                b,
                3,
                if multi || under == Some(i) {
                    color.gamma_multiply(if multi { 0.14 } else { 0.09 })
                } else {
                    Color32::TRANSPARENT
                },
                Stroke::new(
                    1.,
                    color.gamma_multiply(if multi || under == Some(i) { 0.9 } else { 0.26 }),
                ),
                StrokeKind::Outside,
            );
            if hold && b.height() >= 12. {
                p.circle_filled(b.left_center() - vec2(6., 0.), 2.6, palette().caution);
            }
        }
        for s in l.tune.segments.iter().filter(|s| s.transparent) {
            let bb = map(reader::visible_span(l, row_for(a, i), s.start, s.end));
            p.hline(
                bb.x_range(),
                bb.bottom(),
                Stroke::new(1.5, palette().caution),
            );
        }
    }
    for (i, b) in a.doc.holes.iter().enumerate() {
        let b = map(*b);
        let over = hover.is_some_and(|pt| hole_at(pt) == Some(i));
        p.rect(
            b,
            2,
            Color32::from_rgba_unmultiplied(241, 158, 58, if over { 50 } else { 13 }),
            Stroke::new(1.2, palette().caution),
            StrokeKind::Outside,
        );
    }
    if selected {
        let ink = if a.doc.lines[a.index].tune.enabled {
            palette().accent
        } else {
            palette().caution
        };
        let fill = if a.view.range.is_some() {
            Color32::from_rgba_unmultiplied(34, 103, 231, 31)
        } else {
            Color32::TRANSPARENT
        };
        p.rect(active, 2, fill, Stroke::new(1.5, ink), StrokeKind::Outside);
        for position in grip(active) {
            p.rect(
                Rect::from_center_size(position, vec2(8., 13.)),
                3,
                palette().paper,
                Stroke::new(1.6, ink),
                StrokeKind::Inside,
            );
        }
        if a.view.range.is_none() {
            p.circle_filled(move_dot(active), 8., ink);
            for d in [-1.8, 1.8] {
                for e in [-3., 0., 3.] {
                    p.circle_filled(move_dot(active) + vec2(d, e), 0.85, palette().paper);
                }
            }
        }
    }
    if let Some(pt) = hover {
        ui.ctx().set_cursor_icon(if a.selection.is_some() {
            CursorIcon::Crosshair
        } else if selected && near(active, pt).is_some() {
            CursorIcon::ResizeHorizontal
        } else if selected && pt.distance(move_dot(active)) < 9. || hole_at(pt).is_some() {
            CursorIcon::Grab
        } else if under.is_some() && a.view.rows.brushing() {
            CursorIcon::PointingHand
        } else if under.is_some() {
            CursorIcon::Text
        } else {
            CursorIcon::Grab
        });
    }
    if !a.view.rows.brushing()
        && response.drag_started_by(PointerButton::Primary)
        && let Some(start) = ui.input(|i| i.pointer.press_origin())
    {
        let action = if a.selection.is_some() {
            Gesture::Box
        } else if ui.input(|i| i.key_down(Key::Space)) {
            Gesture::Pan(a.view.pan)
        } else if selected && let Some(edge) = near(active, start) {
            if let Some(s) = selection(a) {
                Gesture::Stretch(
                    s.percent,
                    if edge == 1 {
                        active.width()
                    } else {
                        -active.width()
                    },
                )
            } else {
                let w = (active.width() / scale - 6. / scale).round().max(4.) as i32;
                if edge == 0 {
                    Gesture::Left(a.doc.lines[a.index].tune.dx, w)
                } else {
                    Gesture::Right(w)
                }
            }
        } else if let Some(i) = hole_at(start) {
            a.view.end_selection();
            a.view.block = Some(a.doc.holes[i]);
            Gesture::Hole(i, a.doc.holes[i])
        } else if let Some(b) = icon_at(start) {
            a.view.end_selection();
            a.view.block = Some(b);
            Gesture::Icons(b)
        } else if selected
            && (start.distance(move_dot(active)) < 10.
                || (ui.input(|i| i.modifiers.alt) && active.contains(start)))
        {
            let t = &a.doc.lines[a.index].tune;
            Gesture::Move(t.dx, t.dy)
        } else if let Some(i) = find(start) {
            a.select_line(i);
            a.view.scroll_row = true;
            let first = original_x(a, i, local(start).x);
            Gesture::Text(first)
        } else {
            Gesture::Pan(a.view.pan)
        };
        a.view.drag = Some((start, action));
        a.view.last_tool = None;
    }
    if let Some((start, gesture)) = a.view.drag
        && let Some(pt) = pointer
    {
        let delta = (pt - start) / scale;
        let dx = delta.x.round() as i32;
        let dy = delta.y.round() as i32;
        match gesture {
            Gesture::Icons(first) => {
                let span = Rect::from_two_pos(start, pt).expand(2.);
                let group = icons
                    .iter()
                    .filter(|&&r| span.intersects(map(r)))
                    .copied()
                    .fold(first, model::Rect::union);
                a.view.block = Some(group);
                p.rect_stroke(
                    map(group).expand(3.),
                    3,
                    Stroke::new(1.8, palette().caution),
                    StrokeKind::Outside,
                );
            }
            Gesture::Pan(base) => {
                a.view.pan = base + (pt - start);
                ui.ctx().set_cursor_icon(CursorIcon::Grabbing)
            }
            Gesture::Box => {
                let b = Rect::from_two_pos(start, pt).intersect(sheet);
                if b.is_positive() {
                    p.rect(
                        b,
                        1,
                        Color32::from_rgba_unmultiplied(37, 99, 235, 23),
                        Stroke::new(1.4, palette().accent),
                        StrokeKind::Inside,
                    );
                    if response.drag_stopped() {
                        let p = local(b.min);
                        let size = b.size() / scale;
                        let mark = model::Rect::new(
                            p.x.round() as _,
                            p.y.round() as _,
                            size.x.round() as _,
                            size.y.round() as _,
                        )
                        .intersect(bounds);
                        if mark.w >= 3 && mark.h >= 3 {
                            a.patch(mark)
                        }
                    }
                }
            }
            Gesture::Text(first) if a.index < a.doc.lines.len() => {
                let l = &a.doc.lines[a.index];
                if !l.text().is_empty() || row_for(a, a.index).is_some() {
                    let end = original_x(a, a.index, local(pt).x);
                    a.view.range = Some((first.min(end), first.max(end) + 1));
                    active = map(interval(a, a.index));
                    p.rect(
                        active,
                        2,
                        Color32::from_rgba_unmultiplied(37, 99, 235, 31),
                        Stroke::new(1.4, palette().accent),
                        StrokeKind::Outside,
                    );
                }
            }
            Gesture::Stretch(original, span) => {
                ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                if let Some(mut seg) = selection(a) {
                    seg.percent = (original as f32 * (1. + (pt.x - start.x) / span))
                        .round()
                        .clamp(25., 300.) as u16;
                    apply_span(a, seg);
                }
            }
            Gesture::Move(..) | Gesture::Left(..) | Gesture::Right(..)
                if a.index < a.doc.lines.len() =>
            {
                let l = &mut a.doc.lines[a.index];
                let t = &mut l.tune;
                let home = l.fit.x.round() as i32;
                let minx = l.zone.x - home;
                let maxx = (l.zone.right() - home - 3).max(minx);
                match gesture {
                    Gesture::Move(x, y) => {
                        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                        t.dx = (x + dx).clamp(minx, maxx);
                        t.dy = (y + dy).clamp(
                            l.zone.y - l.ink.y,
                            (l.zone.bottom() - l.ink.bottom()).max(l.zone.y - l.ink.y),
                        );
                    }
                    Gesture::Left(x, w) => {
                        t.dx = (x + dx).clamp(minx, (x + w - 4).min(maxx).max(minx));
                        t.width = (w + x - t.dx).clamp(3, (l.zone.right() - home - t.dx).max(3));
                    }
                    Gesture::Right(w) => {
                        t.width = (w + dx).clamp(3, (l.zone.right() - home - t.dx).max(3))
                    }
                    _ => {}
                }
                if !matches!(gesture, Gesture::Move(..)) {
                    ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                }
                a.change();
            }
            Gesture::Hole(i, b) if i < a.doc.holes.len() => {
                a.doc.holes[i] = b.shifted(
                    dx.clamp(-b.x, bounds.w - b.right()),
                    dy.clamp(-b.y, bounds.h - b.bottom()),
                );
                a.view.block = Some(a.doc.holes[i]);
                ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                a.change();
            }
            _ => {}
        }
        if response.drag_stopped() || ui.input(|i| !i.pointer.primary_down()) {
            a.view.drag = None;
            ui.ctx().request_repaint();
        }
        if selected && a.index < a.doc.lines.len() {
            let hint = if let Some(seg) = selection(a) {
                format!("{} 字    {}%", seg.end - seg.start, seg.percent)
            } else {
                format!("{} px", line_box(a, a.index).w)
            };
            let r = Rect::from_center_size(active.center_top() - vec2(0., 24.), vec2(105., 29.));
            p.rect_filled(r, 6, palette().text);
            p.text(r.center(), MID, hint, reg(13.), palette().paper);
        }
    } else if let Some(pt) = hover {
        if response.secondary_clicked() && row_tools::cancel(a) {
            ui.ctx().request_repaint();
        } else if response.secondary_clicked() {
            if let Some(h) = hole_at(pt) {
                a.doc.holes.remove(h);
                a.view.block = None;
                a.change()
            } else if let Some(i) = under {
                if !active.contains(pt) || i != a.index {
                    a.select_line(i);
                    a.view.scroll_row = true;
                }
                toggle(a)
            } else {
                cancel(a)
            }
        } else if response.clicked() && a.selection.is_none() {
            if let Some(b) = hole_at(pt).map(|j| a.doc.holes[j]).or_else(|| icon_at(pt)) {
                a.view.end_selection();
                a.view.block = Some(a.doc.icon_bounds(b));
                a.view.drawer = false;
            } else if let Some(i) = under {
                let idx = original_x(a, i, local(pt).x);
                let old = (a.index == i).then_some(a.view.range).flatten();
                let mods = ui.input(|i| i.modifiers);
                if a.view.rows.brushing()
                    || mods.ctrl
                    || mods.command
                    || (mods.shift && old.is_none())
                {
                    row_tools::select(a, i, mods);
                    a.view.scroll_row = true;
                    ui.ctx().request_repaint();
                    a.view.last_tool = None;
                    return;
                }
                a.select_line(i);
                a.view.scroll_row = true;
                if response.double_clicked() {
                    a.view.drawer = true;
                } else {
                    let l = &a.doc.lines[i];
                    let parts = reader::display_spans(l, row_for(a, i));
                    let n = row_for(a, i).map_or(l.fit.positions.len(), |r| r.positions.len());
                    let span = parts.iter().find(|s| s.start <= idx && idx < s.end);
                    if let Some((start, end)) = old.filter(|_| ui.input(|i| i.modifiers.shift)) {
                        a.view.range = Some((start.min(idx), end.max(idx + 1)))
                    } else if l.tune.enabled
                        && let Some(s) = span
                        && (parts.len() > 1 || !l.tune.cuts.is_empty())
                    {
                        a.view.range = Some((s.start, s.end.min(n).max(s.start + 1)));
                    }
                    if a.view.range.is_some() {
                        a.view.drawer = false
                    }
                }
            } else {
                a.view.rows.clear_tools();
                a.view.block = None;
                a.view.selected = false;
                a.view.range = None;
                a.view.drawer = false;
                if response.double_clicked() {
                    a.view.zoom = 0.;
                    a.view.pan = Vec2::ZERO;
                }
            }
        }
    }
    a.view.last_tool = None;
    if a.view.selected
        && !a.view.rows.grouped()
        && !a.view.rows.brushing()
        && a.index < a.doc.lines.len()
        && a.view.drag.is_none()
        && a.selection.is_none()
    {
        let b = map(interval(a, a.index)).expand(3.);
        floating(a, ui, frame, b);
    }
    if a.selection.is_some() {
        let hint = if a.making_hole {
            "拖出需要显示原文的区域"
        } else {
            "拖出一行文字"
        };
        let r = Rect::from_center_size(frame.center_top() + vec2(0., 26.), vec2(240., 32.));
        p.rect_filled(r, 8, palette().text);
        p.text(
            r.center(),
            MID,
            format!("{hint}     Esc 取消"),
            reg(13.),
            palette().paper,
        );
    }
    a.view.on_screen = targets;
}

pub(super) fn fragment_key(a: &mut Editor, ctx: &Context) -> bool {
    if a.plain_active || a.view.choosing_regions() {
        return false;
    }
    let Some((start, end)) = a.view.range else {
        return false;
    };
    if !a.view.selected || ctx.wants_keyboard_input() {
        return false;
    }
    let Some(line) = a.doc.lines.get(a.index) else {
        return false;
    };
    let Some(key) = ctx.input(|i| {
        [Key::B, Key::U, Key::J]
            .into_iter()
            .find(|&k| i.key_pressed(k))
    }) else {
        return false;
    };
    let original = reader::display_spans(line, row_for(a, a.index))
        .into_iter()
        .find(|p| p.start <= start && p.end > start);
    checkpoint(a);
    let t = &mut a.doc.lines[a.index].tune;
    match key {
        Key::J => {
            t.separate(start, end);
            a.notify("已独立分段", false);
        }
        Key::B => {
            let enabled = original.is_some_and(|p| p.face.weight >= 600);
            t.style_range(start, end, |s| {
                s.weight = Some(if enabled { 400 } else { 700 })
            });
        }
        Key::U => {
            let enabled = original.is_some_and(|p| p.underline);
            t.style_range(start, end, |s| s.underline = Some(!enabled));
        }
        _ => return false,
    }
    a.change();
    true
}
pub(super) fn keys(a: &mut Editor, ctx: &Context) {
    if a.view.choosing_regions() {
        region_keys(a, ctx);
        return;
    }
    if ctx.input(|i| i.key_pressed(Key::Escape)) {
        if !row_tools::cancel(a) {
            cancel(a);
        }
        return;
    }
    if ctx.wants_keyboard_input() {
        return;
    }
    let modifiers = ctx.input(|i| i.modifiers);
    if modifiers.alt {
        return;
    }
    if a.plain_active {
        if modifiers.command && ctx.input(|i| i.key_pressed(Key::Enter)) {
            a.start();
        } else if !modifiers.command && ctx.input(|i| i.key_pressed(Key::Num1)) {
            super::set_view(a, Mode::Source)
        } else if !modifiers.command && ctx.input(|i| i.key_pressed(Key::Num3)) {
            super::set_view(a, Mode::Replace)
        }
        return;
    }
    if modifiers.command {
        if ctx.input(|i| i.key_pressed(Key::A)) && !a.view.drawer && a.view.range.is_none() {
            row_tools::select_all(a);
        }
        if ctx.input(|i| i.key_pressed(Key::Z)) {
            history(a, modifiers.shift);
        }
        if ctx.input(|i| i.key_pressed(Key::Y)) {
            history(a, true);
        }
        if ctx.input(|i| i.key_pressed(Key::J)) {
            open_range(a);
        }
        if ctx.input(|i| i.key_pressed(Key::R)) {
            a.capture(true);
        }
        if ctx.input(|i| i.key_pressed(Key::Enter)) {
            a.start();
        }
        return;
    }
    if ctx.input(|i| i.key_pressed(Key::F2)) {
        a.view.frames_hidden = !a.view.frames_hidden;
        if a.view.frames_hidden {
            a.view.end_selection()
        }
    }
    for (key, mode) in [
        (Key::Num1, Mode::Source),
        (Key::Num2, Mode::Proof),
        (Key::Num3, Mode::Replace),
    ] {
        if ctx.input(|i| i.key_pressed(key)) {
            super::set_view(a, mode);
            return;
        }
    }
    if a.doc.lines.is_empty() {
        return;
    }
    if ctx.input(|i| i.key_pressed(Key::ArrowUp) || i.key_pressed(Key::ArrowDown)) {
        let i = if ctx.input(|i| i.key_pressed(Key::ArrowUp)) {
            a.index.saturating_sub(1)
        } else {
            (a.index + 1).min(a.doc.lines.len() - 1)
        };
        a.select_line(i);
        a.view.focus_line = true;
    }
    if ctx.input(|i| i.key_pressed(Key::Delete)) && a.view.selected {
        checkpoint(a);
        toggle(a);
    }
    if ctx.input(|i| i.key_pressed(Key::ArrowLeft) || i.key_pressed(Key::ArrowRight)) {
        let forward = ctx.input(|i| i.key_pressed(Key::ArrowRight));
        if a.view.selected {
            checkpoint(a);
            let d = if forward { 1 } else { -1 };
            if let Some(mut s) = selection(a) {
                s.percent = (s.percent as i32 + d).clamp(25, 300) as u16;
                apply_span(a, s);
            } else {
                let w = line_box(a, a.index).w;
                a.doc.lines[a.index].tune.width = (w + d).max(3);
                a.change();
            }
        } else {
            a.action(if forward {
                Action::Next
            } else {
                Action::Previous
            });
        }
    }
}
