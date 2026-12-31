// Scratch geometry belongs to the current capture, never to the profile.
use chameleon::regions::valid_rect;
type BoxRect = model::Rect;

#[derive(Default)]
struct RegionPicker {
    saved: Vec<BoxRect>,
    editing: Option<RegionEditor>,
}
impl RegionPicker {
    fn dragging(&self) -> bool {
        self.editing.as_ref().is_some_and(|ed| ed.drag.is_some())
    }
}

#[derive(Clone, Default)]
struct Regions {
    items: Vec<BoxRect>,
    active: Option<usize>,
}
struct RegionEditor {
    state: Regions,
    before: Mode,
    undo: Vec<Regions>,
    redo: Vec<Regions>,
    drag: Option<DragRegion>,
    follow: bool,
}
#[derive(Clone, Copy)]
enum DragRegion {
    Add((i32, i32)),
    Move(usize, BoxRect, (i32, i32)),
    Resize(usize, BoxRect, i8, i8),
    Pan(Pos2, Vec2),
}
impl RegionEditor {
    fn checkpoint(&mut self) {
        self.undo.push(self.state.clone());
        if self.undo.len() > 48 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.follow = true;
    }
    fn history(&mut self, redo: bool) {
        let (from, to) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        if let Some(value) = from.pop() {
            to.push(std::mem::replace(&mut self.state, value));
            self.drag = None;
            self.follow = true;
        }
    }
    fn remove(&mut self, i: usize) {
        if i >= self.state.items.len() {
            return;
        }
        self.checkpoint();
        self.drag = None;
        self.state.items.remove(i);
        self.state.active = self
            .state
            .items
            .len()
            .checked_sub(1)
            .map(|last| i.min(last));
    }
    fn set(&mut self, index: Option<usize>, area: BoxRect) {
        if index.is_some_and(|i| self.state.items[i] == area) {
            return;
        }
        self.checkpoint();
        if let Some(i) = index {
            self.state.items[i] = area;
            self.state.active = Some(i);
        } else {
            self.state.active = Some(self.state.items.len());
            self.state.items.push(area);
        }
    }
    fn reorder(&mut self, from: usize, to: usize) {
        if from == to || from >= self.state.items.len() || to >= self.state.items.len() {
            return;
        }
        self.checkpoint();
        let item = self.state.items.remove(from);
        self.state.items.insert(to, item);
        self.state.active = Some(to);
    }
}
impl Canvas {
    pub fn choosing_regions(&self) -> bool {
        self.regions.editing.is_some()
    }
    pub fn committed_regions(&self) -> &[BoxRect] {
        &self.regions.saved
    }
    pub fn commit_regions(&mut self, items: Vec<BoxRect>) {
        self.regions = RegionPicker {
            saved: items,
            editing: None,
        };
    }
}

pub(super) fn begin_regions(a: &mut Editor) {
    if a.busy || a.doc.source.is_empty() || a.plain_active {
        return;
    }
    if a.view.choosing_regions() {
        cancel_regions(a);
        return;
    }
    a.selection = None;
    a.making_hole = false;
    a.view.end_selection();
    a.view.drawer = false;
    a.view.before = None;
    a.view.focus_line = false;
    let items = a.view.regions.saved.clone();
    a.view.regions.editing = Some(RegionEditor {
        state: Regions {
            items,
            active: None,
        },
        before: a.mode,
        undo: Vec::new(),
        redo: Vec::new(),
        drag: None,
        follow: false,
    });
    a.mode = Mode::Source;
    a.dirty = true;
    a.ctx.request_repaint();
}
fn cancel_regions(a: &mut Editor) {
    if let Some(ed) = a.view.regions.editing.take() {
        a.mode = ed.before;
        a.dirty = true;
        a.ctx.request_repaint();
    }
}
pub(crate) fn submit_regions(a: &mut Editor, read: bool) {
    let Some(ed) = &a.view.regions.editing else {
        return;
    };
    if ed.drag.is_some() || ed.state.items.is_empty() || a.busy {
        return;
    }
    let boxes = ed.state.items.clone();
    if read && a.target.is_some() {
        a.recognize_regions_and_read(boxes)
    } else {
        a.recognize_regions(boxes)
    }
}
fn region_keys(a: &mut Editor, ctx: &Context) {
    let Some(ed) = a.view.regions.editing.as_mut() else {
        return;
    };
    if ctx.input(|i| i.key_pressed(Key::Escape)) {
        if ed.drag.take().is_none() {
            cancel_regions(a)
        }
        return;
    }
    if let Some(from) = ed.state.active
        && ctx.input(|i| i.key_pressed(Key::ArrowUp) || i.key_pressed(Key::ArrowDown))
    {
        let to = if ctx.input(|i| i.key_pressed(Key::ArrowUp)) {
            from.saturating_sub(1)
        } else {
            from + 1
        };
        ed.reorder(from, to);
    } else if ctx.input(|i| i.key_pressed(Key::Enter)) {
        submit_regions(a, ctx.input(|i| i.modifiers.command));
    } else if ctx.input(|i| i.modifiers.command && i.key_pressed(Key::Z)) {
        ed.history(ctx.input(|i| i.modifiers.shift));
    } else if ctx.input(|i| i.modifiers.command && i.key_pressed(Key::Y)) {
        ed.history(true);
    } else if ctx.input(|i| i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace))
        && let Some(i) = ed.state.active
    {
        ed.remove(i);
    }
}

pub(super) fn region_controls(a: &mut Editor, ui: &mut Ui, r: Rect) -> bool {
    let Some(ed) = a.view.regions.editing.as_mut() else {
        return false;
    };
    let y = r.center().y;
    for (i, key, tip, ready) in [
        (0, "undo", "撤销  Ctrl+Z", !ed.undo.is_empty()),
        (1, "redo", "重做  Ctrl+Y", !ed.redo.is_empty()),
    ] {
        let hit = rect(r.left() + 4. + i as f32 * 36., y - 16., 34., 32.);
        if ready {
            if btn(ui, hit, ("region-history", i), key, "", Kind::Flat)
                .on_hover_text(tip)
                .clicked()
            {
                ed.history(i == 1)
            }
        } else {
            pict(ui, hit.center(), key, palette().off)
        }
    }
    let w = if r.width() > 398. { 128. } else { 88. };
    let ok = rect(r.right() - w - 3., y - 17., w, 34.);
    let back = rect(ok.left() - 66., y - 16., 60., 32.);
    let reset = rect(r.left() + 80., y - 16., 52., 32.);
    if back.left() - reset.right() > 4.
        && btn(ui, reset, "region-scale", "", "适应", Kind::Flat)
            .on_hover_text("画布适应窗口")
            .clicked()
    {
        a.view.reset_zoom()
    }
    if btn(ui, back, "region-cancel", "", "取消", Kind::Flat)
        .on_hover_text("放弃本次区域修改  Esc")
        .clicked()
    {
        cancel_regions(a);
    } else if let Some(ed) = a.view.regions.editing.as_ref() {
        let active = !ed.state.items.is_empty();
        let mut area = sub_ui(ui, ok, "region-confirm-slot");
        if !active {
            area.disable()
        }
        if btn(
            &mut area,
            ok,
            "region-confirm",
            "",
            if w >= 120. {
                "重新识别 (Enter)"
            } else {
                "重新识别"
            },
            if active { Kind::Main } else { Kind::Plain },
        )
        .on_hover_text("只替换手动分区  Enter")
        .clicked()
        {
            submit_regions(a, false);
        }
    }
    true
}
pub(super) fn region_list(a: &mut Editor, ui: &mut Ui, r: Rect) {
    let read_key=a.key_hint(8);
    let Some(ed) = a.view.regions.editing.as_mut() else {
        return;
    };
    let c = palette();
    let inner = r.shrink2(vec2(14., 8.));
    let x = inner.left();
    let n = ed.state.items.len();
    label(
        ui,
        pos2(x, inner.top() + 16.),
        LEFT,
        format!("替换顺序  {n}"),
        bold(15.),
        c.text,
    );
    if n > 0
        && btn(
            ui,
            rect(inner.right() - 60., inner.top(), 60., 32.),
            "region-clear",
            "",
            "清空",
            Kind::Flat,
        )
        .on_hover_text("移除全部手选框，可撤销")
        .clicked()
    {
        ed.checkpoint();
        ed.state = Regions::default();
        ed.drag = None;
    }
    clip_text(
        ui,
        rect(x, inner.top() + 35., inner.width(), 25.),
        "框内统一样式，拖动列表调整顺序",
        reg(12.5),
        c.label,
    );
    rule(ui, x, inner.top() + 67., inner.width());
    let footer = inner.bottom() - 40.;
    let area = rect(
        x,
        inner.top() + 75.,
        inner.width(),
        (footer - inner.top() - 85.).max(0.),
    );
    let mut panel = sub_ui(ui, area, "regions");
    let follow = std::mem::take(&mut ed.follow);
    let mut remove = None;
    let mut reorder = None;
    let mut center = None;
    ScrollArea::vertical()
        .id_salt("region-scroll")
        .auto_shrink([false, false])
        .show(&mut panel, |ui| {
            if ed.state.items.is_empty() {
                ui.add_space(20.);
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new("在原图上拖出第一个区域")
                            .font(reg(14.))
                            .color(c.label),
                    );
                });
            }
            for (i, &b) in ed.state.items.iter().enumerate() {
                let (row, _) =
                    ui.allocate_exact_size(vec2(ui.available_width() - 6., 51.), Sense::hover());
                let chosen = ed.state.active == Some(i);
                if chosen && follow {
                    ui.scroll_to_rect(row, None)
                }
                if !ui.is_rect_visible(row) {
                    continue;
                }
                let hit = ui
                    .interact(
                        rect(row.left(), row.top(), row.width() - 36., row.height()),
                        ui.id().with(("region", i)),
                        Sense::click_and_drag(),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand);
                if chosen || hit.hovered() {
                    ui.painter()
                        .rect_filled(row, 7, if chosen { c.tint } else { c.hover });
                }
                let x = row.left() + 10.;
                label(
                    ui,
                    pos2(x, row.top() + 15.),
                    LEFT,
                    format!("区域 {}", i + 1),
                    bold(13.),
                    if chosen { c.accent } else { c.text },
                );
                label(
                    ui,
                    pos2(x + 73., row.top() + 15.),
                    LEFT,
                    format!("{} × {}", b.w, b.h),
                    reg(12.),
                    c.muted,
                );
                let source = a.doc.lines.iter().find(|l| {
                    l.ink.intersect(b).area() * 2 >= l.ink.area() && !l.text().is_empty()
                });
                clip_text(
                    ui,
                    rect(x, row.top() + 26., row.width() - 52., 21.),
                    source.map_or("待识别", |l| l.text()),
                    reg(12.),
                    c.label,
                );
                if hit.clicked() {
                    ed.state.active = Some(i);
                    center = Some(b);
                }
                if (hit.dragged() || hit.drag_stopped())
                    && let Some(cursor) = hit.interact_pointer_pos()
                {
                    let pitch = row.height() + 2.;
                    let target = (i as isize
                        + ((cursor.y - row.center().y) / pitch).round() as isize)
                        .clamp(0, (n - 1) as isize) as usize;
                    if target != i {
                        let y = row.top()
                            + pitch * (target as f32 - i as f32 + if target > i { 1. } else { 0. })
                            - 1.;
                        ui.painter()
                            .hline(row.x_range(), y, Stroke::new(2., c.accent));
                        if hit.drag_stopped() && area.contains(cursor) {
                            reorder = Some((i, target))
                        }
                    }
                    ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                }
                if btn(
                    ui,
                    rect(row.right() - 35., row.center().y - 16., 32., 32.),
                    ("region-delete", i),
                    "close",
                    "",
                    Kind::Flat,
                )
                .on_hover_text("删除此区域  Delete")
                .clicked()
                {
                    remove = Some(i)
                }
                ui.add_space(2.);
            }
        });
    if let Some(i) = remove {
        ed.remove(i)
    }
    if let Some((from, to)) = reorder {
        ed.reorder(from, to)
    }
    if let Some(b) = center
        && let Some((sheet, scale)) = a.view.last_bounds
        && let Some(frame) = a.view.view_rect
    {
        let (x, y) = b.center();
        let point = sheet.min + vec2(x as f32, y as f32) * scale;
        if !frame.shrink(20.).contains(point) {
            a.view.pan += frame.center() - point
        }
    }
    let committed = !a.view.regions.saved.is_empty();
    let can_read = a.target.is_some() && !ed.state.items.is_empty();
    if can_read
        && btn(
            ui,
            rect(inner.right() - 162., footer, 162., 36.),
            "region-read",
            "",
            &format!("识别并阅读 ({read_key})"),
            Kind::Plain,
        )
        .clicked()
    {
        submit_regions(a, true);
        return;
    }
    if committed
        && btn(
            ui,
            rect(x, footer, 100., 36.),
            "region-reset",
            "",
            "重新识别整图",
            Kind::Flat,
        )
        .clicked()
    {
        a.recognize_regions(Vec::new());
    } else if !committed {
        clip_text(
            ui,
            rect(
                x,
                footer,
                inner.width() - if can_read { 168. } else { 0. },
                36.,
            ),
            "右键删框 · ↑ ↓ 排序",
            reg(12.),
            c.muted,
        );
    }
}

fn region_canvas(
    a: &mut Editor,
    ui: &Ui,
    response: &Response,
    p: &Painter,
    sheet: Rect,
    scale: f32,
    bounds: BoxRect,
) {
    let Some(ed) = a.view.regions.editing.as_mut() else {
        return;
    };
    let map = |b: BoxRect| {
        Rect::from_min_size(
            sheet.min + vec2(b.x as _, b.y as _) * scale,
            vec2(b.w as _, b.h as _) * scale,
        )
    };
    let point = |pt: Pos2| {
        let q = (pt - sheet.min) / scale;
        (
            (q.x.round() as i32).clamp(0, bounds.w),
            (q.y.round() as i32).clamp(0, bounds.h),
        )
    };
    let under =
        |ed: &RegionEditor, pt: Pos2| ed.state.items.iter().rposition(|b| map(*b).contains(pt));
    let grip = |b: BoxRect, pt: Pos2| {
        let r = map(b);
        let side = |v: f32, left: f32, right: f32| {
            if (v - left).abs().min((v - right).abs()) > 6. {
                0
            } else if v < (left + right) * 0.5 {
                -1
            } else {
                1
            }
        };
        let (dx, dy) = (
            side(pt.x, r.left(), r.right()),
            side(pt.y, r.top(), r.bottom()),
        );
        (r.expand(6.).contains(pt) && (dx != 0 || dy != 0)).then_some((dx, dy))
    };
    let gesture = |ed: &RegionEditor, pt: Pos2| {
        if ui.input(|i| i.key_down(Key::Space)) || !sheet.expand(6.).contains(pt) {
            return DragRegion::Pan(pt, a.view.pan);
        }
        if !ui.input(|i| i.modifiers.shift) {
            if let Some(i) = ed.state.active
                && let Some(&b) = ed.state.items.get(i)
                && let Some((x, y)) = grip(b, pt)
            {
                return DragRegion::Resize(i, b, x, y);
            }
            if let Some(i) = under(ed, pt) {
                return DragRegion::Move(i, ed.state.items[i], point(pt));
            }
        }
        DragRegion::Add(point(pt))
    };
    if response.drag_started_by(PointerButton::Primary)
        && let Some(start) = ui.input(|i| i.pointer.press_origin())
    {
        ed.drag = Some(gesture(ed, start));
    }
    let pointer = ui.ctx().pointer_latest_pos();
    if let Some(pt) = pointer.filter(|_| response.hovered() || ed.drag.is_some()) {
        ui.ctx()
            .set_cursor_icon(match ed.drag.unwrap_or_else(|| gesture(ed, pt)) {
                DragRegion::Add(..) => CursorIcon::Crosshair,
                DragRegion::Pan(..) | DragRegion::Move(..) => {
                    if ed.drag.is_some() {
                        CursorIcon::Grabbing
                    } else {
                        CursorIcon::Grab
                    }
                }
                DragRegion::Resize(.., 0, _) => CursorIcon::ResizeVertical,
                DragRegion::Resize(.., 0) => CursorIcon::ResizeHorizontal,
                DragRegion::Resize(.., x, y) => {
                    if x == y {
                        CursorIcon::ResizeNwSe
                    } else {
                        CursorIcon::ResizeNeSw
                    }
                }
            });
    }
    if let Some(pt) = response.interact_pointer_pos() {
        if response.secondary_clicked() {
            if let Some(i) = under(ed, pt) {
                ed.remove(i)
            }
        } else if response.clicked() {
            ed.state.active = under(ed, pt);
            ed.follow = true;
        }
    }

    let mut preview = None;
    let mut rejected = None;
    if let Some(drag) = ed.drag
        && let Some(pt) = pointer
    {
        let (x, y) = point(pt);
        let mut index = None;
        let area = match drag {
            DragRegion::Add((x0, y0)) => {
                BoxRect::new(x0.min(x), y0.min(y), (x0 - x).abs(), (y0 - y).abs())
            }
            DragRegion::Move(i, b, (x0, y0)) => {
                index = Some(i);
                b.shifted(
                    (x - x0).clamp(-b.x, bounds.w - b.right()),
                    (y - y0).clamp(-b.y, bounds.h - b.bottom()),
                )
            }
            DragRegion::Resize(i, b, dx, dy) => {
                index = Some(i);
                let left = if dx < 0 { x.min(b.right() - 5) } else { b.x };
                let right = if dx > 0 { x.max(b.x + 5) } else { b.right() };
                let top = if dy < 0 { y.min(b.bottom() - 6) } else { b.y };
                let bottom = if dy > 0 { y.max(b.y + 6) } else { b.bottom() };
                BoxRect::new(left, top, right - left, bottom - top)
            }
            DragRegion::Pan(start, origin) => {
                a.view.pan = origin + (pt - start);
                BoxRect::default()
            }
        };
        if !matches!(drag, DragRegion::Pan(..)) {
            let ok = valid_rect(area, bounds, &ed.state.items, index);
            if response.drag_stopped_by(PointerButton::Primary) {
                if ok {
                    ed.set(index, area)
                } else if area.area() > 0 {
                    rejected = Some(if area.w < 5 || area.h < 6 {
                        "范围太小"
                    } else {
                        "区域不能重叠"
                    });
                }
            } else {
                preview = Some((index, area, ok))
            }
        }
    }
    if response.drag_stopped() || !ui.input(|i| i.pointer.primary_down()) {
        ed.drag = None
    }
    let draw = |b: BoxRect, i: usize, active: bool, ok: bool| {
        let r = map(b);
        let c = palette();
        let fg = if !ok {
            c.caution
        } else if active {
            c.accent
        } else {
            c.label
        };
        p.rect(
            r,
            3,
            fg.gamma_multiply(if active { 0.07 } else { 0.025 }),
            Stroke::new(if active { 1.8 } else { 1.1 }, fg),
            StrokeKind::Inside,
        );
        let origin = if r.left() - 27. >= p.clip_rect().left() {
            r.left_top() - vec2(27., 0.)
        } else if r.top() - 22. >= p.clip_rect().top() {
            r.left_top() - vec2(0., 22.)
        } else {
            r.left_top()
        };
        let tag = Rect::from_min_size(origin, vec2(22., 18.));
        p.rect_filled(tag, 4, c.solid);
        p.text(
            tag.center(),
            MID,
            (i + 1).to_string(),
            bold(12.),
            c.on_solid,
        );
        if active {
            for at in [
                r.left_top(),
                r.right_top(),
                r.left_bottom(),
                r.right_bottom(),
            ] {
                p.rect(
                    Rect::from_center_size(at, vec2(8., 8.)),
                    2,
                    c.paper,
                    Stroke::new(1.5, fg),
                    StrokeKind::Inside,
                );
            }
        }
    };
    for (i, &b) in ed.state.items.iter().enumerate() {
        if preview.is_none_or(|(j, _, _)| j != Some(i)) {
            draw(b, i, ed.state.active == Some(i) && preview.is_none(), true);
        }
    }
    if let Some((i, b, ok)) = preview {
        draw(b, i.unwrap_or(ed.state.items.len()), true, ok);
    }
    if let Some(why) = rejected {
        a.notify(why, false)
    }
}

#[cfg(test)]
mod region_tests {
    use super::*;
    use egui::{Event, Modifiers, RawInput};
    fn frame(a: &mut Editor, events: Vec<Event>, modifiers: Modifiers) {
        let ctx = a.ctx.clone();
        let _ = ctx.run(
            RawInput {
                events,
                modifiers,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1070., 746.))),
                ..Default::default()
            },
            |ctx| {
                if a.dirty {
                    a.refresh()
                }
                crate::ui::show(a, ctx)
            },
        );
    }
    fn drag(a: &mut Editor, p: Pos2, q: Pos2) {
        let btn = |pos, pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        frame(
            a,
            vec![Event::PointerMoved(p), btn(p, true)],
            Modifiers::NONE,
        );
        frame(a, vec![Event::PointerMoved(q)], Modifiers::NONE);
        frame(a, vec![btn(q, false)], Modifiers::NONE);
    }
    fn key(a: &mut Editor, key: Key, modifiers: Modifiers) {
        let event = |pressed| Event::Key {
            key,
            pressed,
            physical_key: None,
            repeat: false,
            modifiers,
        };
        frame(a, vec![event(true), event(false)], modifiers);
    }
    #[test]
    fn manual_regions_support_pointer_resize_move_reorder_undo_cancel_and_rescan() {
        let mut a = Editor::construct(
            Context::default(),
            0,
            None,
            Settings {
                shortcuts: Default::default(),
                ..Default::default()
            },
        )
        .unwrap();
        a.wait_for_books_and_ocr();
        a.home = false;
        for _ in 0..2 {
            frame(&mut a, vec![], Modifiers::NONE)
        }
        let src = a.doc.source.clone();
        let old = a.mode;
        begin_regions(&mut a);
        for _ in 0..2 {
            frame(&mut a, vec![], Modifiers::NONE)
        }
        let (sheet, scale) = a.view.last_bounds.unwrap();
        let pos = |x: f32, y: f32| sheet.min + vec2(x, y) * scale;
        let boxes = |a: &Editor| a.view.regions.editing.as_ref().unwrap().state.items.clone();
        drag(&mut a, pos(12., 17.), pos(412., 77.));
        let first = BoxRect::new(12, 17, 400, 60);
        assert_eq!(boxes(&a), vec![first]);
        drag(&mut a, pos(412., 77.), pos(422., 73.));
        assert_eq!(boxes(&a), vec![BoxRect::new(12, 17, 410, 56)]);
        drag(&mut a, pos(92., 44.), pos(98., 46.));
        assert_eq!(boxes(&a), vec![BoxRect::new(18, 19, 410, 56)]);
        key(&mut a, Key::Z, Modifiers::COMMAND);
        key(&mut a, Key::Z, Modifiers::COMMAND);
        assert_eq!(boxes(&a), vec![first]);
        let second = BoxRect::new(12, 107, 400, 63);
        drag(&mut a, pos(12., 107.), pos(412., 170.));
        assert_eq!(boxes(&a), vec![first, second]);
        drag(&mut a, pos(448., 35.), pos(175., 141.));
        assert_eq!(boxes(&a), vec![first, second], "overlap was accepted");
        key(&mut a, Key::ArrowUp, Modifiers::NONE);
        assert_eq!(boxes(&a), vec![second, first]);
        key(&mut a, Key::Delete, Modifiers::NONE);
        assert_eq!(boxes(&a), vec![first]);
        key(&mut a, Key::Z, Modifiers::COMMAND);
        key(&mut a, Key::Y, Modifiers::COMMAND);
        assert_eq!(boxes(&a), vec![first]);
        key(&mut a, Key::Escape, Modifiers::NONE);
        assert!(!a.view.choosing_regions());
        assert_eq!(old, a.mode);
        assert_eq!(src, a.doc.source);
        assert_eq!(a.doc.lines.len(), 5);
        begin_regions(&mut a);
        for _ in 0..2 {
            frame(&mut a, vec![], Modifiers::NONE)
        }
        drag(&mut a, pos(12., 17.), pos(412., 77.));
        drag(&mut a, pos(12., 107.), pos(412., 170.));
        key(&mut a, Key::Enter, Modifiers::NONE);
        a.wait_for_books_and_ocr();
        assert_eq!(a.view.committed_regions(), &[first, second]);
        assert!(!a.view.choosing_regions());
        assert_eq!(src, a.doc.source);
        assert_eq!(a.doc.lines.len(), 4);
        assert_eq!(a.mode, Mode::Replace);
        begin_regions(&mut a);
        assert_eq!(boxes(&a), vec![first, second]);
        key(&mut a, Key::Escape, Modifiers::NONE);
        assert_eq!(a.view.committed_regions(), &[first, second]);
    }
}
