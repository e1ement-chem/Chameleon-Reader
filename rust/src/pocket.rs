// A compact, independent view of the same book. Keep its line breaks
// separate from the workbench's layout and preserve the user's original
// window geometry when returning.
use super::*;
use chameleon::reading::Step;
use std::time::{Duration, Instant};
#[path = "books/pocket_picker.rs"]
mod picker;
use picker::Sheet;
#[path = "free_rail.rs"]
mod rail;
#[path = "pocket_style.rs"]
mod style;
#[path = "free_surface.rs"]
mod surface;
#[path = "free_tools.rs"]
mod tools;
pub use style::{Preferences, apply_sample, sample_error};
const MIN_SIZE: Vec2 = vec2(319., 79.);
// The client rectangle always belongs entirely to the book.
const HEADER: f32 = 42.;
const INITIAL_SIZE: Vec2 = vec2(489., 109.);
const ENTRY_TIME: Duration = Duration::from_secs(2);

pub struct Pocket {
    size: Vec2,
    origin: Option<Pos2>,
    zoom: f32,
    maximized: bool,
    next: usize,
    history: Vec<usize>,
    shade: style::Shade,
    frame: surface::FrameStyle,
    backdrop: surface::Backdrop,
    tools: tools::Tools,
    rail: Option<rail::Rail>,
    score: Option<f64>,
    page: Option<style::Page>,
    paused: bool,
    entered: Option<Instant>,
    arrival: Option<Instant>,
    wheel: f32,
    pending: i32,
    wheel_at: Instant,
    sheet: Option<Sheet>,
    normal_size: Vec2,
    last_size: Vec2,
    drag: Option<surface::Drag>,
    native_drag: bool,
    normal_origin: Option<Pos2>,
    save_style: bool,
    notice: Option<(Instant, String)>,
}
impl Pocket {
    fn hide_rail(&mut self) {
        if let Some(rail) = self.rail.as_mut() {
            rail.hide();
        }
    }
}
pub fn enter(a: &mut Editor) {
    if a.hidden() || a.busy || a.book_loading || a.view.pocket.is_some() {
        return;
    }
    a.reader_closed = false;
    stage::release_preview(a);
    let ctx = &a.ctx;
    let zoom = ctx.zoom_factor();
    let opening = surface::opening_position(a.free_hwnd(), ctx, INITIAL_SIZE / zoom);
    let (origin, maximized) = ctx.input(|i| {
        (
            i.viewport().outer_rect.map(|r| r.min),
            i.viewport().maximized.unwrap_or(false),
        )
    });
    a.view.pocket = Some(Pocket {
        size: ctx.screen_rect().size() * zoom,
        origin: origin.map(|p| (p.to_vec2() * zoom).to_pos2()),
        zoom,
        maximized,
        next: a.reader.offset,
        history: vec![],
        shade: Default::default(),
        frame: Default::default(),
        backdrop: Default::default(),
        tools: tools::Tools::opening(),
        rail: None,
        score: None,
        page: None,
        paused: false,
        entered: None,
        arrival: a.config.hover_only.then(Instant::now),
        wheel: 0.,
        pending: 0,
        wheel_at: Instant::now(),
        sheet: None,
        normal_size: Vec2::ZERO,
        last_size: Vec2::ZERO,
        drag: None,
        native_drag: false,
        normal_origin: None,
        save_style: false,
        notice: None,
    });
    ctx.memory_mut(|m| m.close_popup());
    ctx.set_zoom_factor(1.);
    ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
    // Commands in this frame still use the workbench's zoom. The free
    // window uses scale 1 starting from the next egui pass.
    ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(MIN_SIZE / zoom));
    ctx.send_viewport_cmd(ViewportCommand::Decorations(false));
    pin(ctx, a.config.free.pinned);
    ctx.send_viewport_cmd(ViewportCommand::InnerSize(INITIAL_SIZE / zoom));
    if let Some(pos) = opening {
        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos));
    }
    a.dialog = Dialog::None;
    ctx.request_repaint();
}

fn pin(ctx: &Context, pinned: bool) {
    ctx.send_viewport_cmd(ViewportCommand::WindowLevel(if pinned {
        WindowLevel::AlwaysOnTop
    } else {
        WindowLevel::Normal
    }))
}

// Called before viewport layout so the resize frame uses the new
// client rectangle. No old-size texture is stretched over a new-size window.
#[allow(dead_code)] // The optional GL preview does not use the native frame pump.
pub(crate) fn prepare_drag(a: &mut Editor, input: &mut RawInput, scale: f32) {
    let hwnd = a.free_hwnd();
    if let Some(view) = a.view.pocket.as_mut() {
        view.native_drag = true;
        if let Some(drag) = view.drag.as_mut()
            && !view.paused
            && view.sheet.is_none()
            && !a.busy
        {
            drag.update(hwnd, input, scale);
        }
    }
}

pub(crate) fn dismiss(a: &mut Editor) {
    let hwnd = a.free_hwnd();
    if let Some(view) = a.view.pocket.as_mut() {
        // Applying winit's saved window level and size can show a hidden HWND.
        // Defer that part of leave() until the user actually requests the editor.
        view.rail = None;
        chameleon::desktop::hide_editor(hwnd);
        a.reader_closed = true;
        a.return_to_reading = false;
        view.drag = None;
        view.page = None;
        view.sheet = None;
        view.tools.hide();
        view.notice = None;
        view.save_style = false;
        view.backdrop = Default::default();
        chameleon::raster::release_worker_glyphs();
        a.save();
        a.ctx.memory_mut(|m| m.close_popup());
    }
}

pub fn leave(a: &mut Editor) {
    let Some(mut s) = a.view.pocket.take() else {
        return;
    };
    s.rail = None;
    s.shade.restore(a.free_hwnd());
    chameleon::raster::release_worker_glyphs();
    s.frame.restore(a.free_hwnd());
    chameleon::desktop::privacy::frame(a.free_hwnd(), a.dark);
    if s.save_style {
        a.save();
    }
    let ctx = &a.ctx;
    ctx.memory_mut(|m| m.close_popup());
    ctx.send_viewport_cmd(ViewportCommand::WindowLevel(WindowLevel::Normal));
    ctx.send_viewport_cmd(ViewportCommand::Decorations(false));
    ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(vec2(752., 440.).min(s.size)));
    ctx.send_viewport_cmd(ViewportCommand::InnerSize(s.size));
    if let Some(pos) = s.origin {
        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos))
    }
    if s.maximized {
        ctx.send_viewport_cmd(ViewportCommand::Maximized(true))
    }
    ctx.set_zoom_factor(s.zoom);
    if a.return_to_reading {
        a.dialog = Dialog::Library
    }
    a.dirty = true;
    ctx.request_repaint();
}
pub fn action(a: &mut Editor, key: Action) -> bool {
    if a.view.pocket.is_none() {
        return false;
    }
    if matches!(
        key,
        Action::Edit | Action::Library | Action::Settings | Action::Exit
    ) {
        leave(a);
        return false;
    }
    if a.reader_closed {
        return true;
    }
    match key {
        Action::Find | Action::Contents => {
            picker::open(
                a,
                if key == Action::Find {
                    Sheet::Search
                } else {
                    Sheet::Chapters
                },
            );
            return true;
        }
        Action::PrevChapter | Action::NextChapter => {
            if !a.view.pocket.as_ref().is_some_and(|v| v.paused)
                && a.change_chapter(key == Action::NextChapter)
            {
                picker::close(a, true);
            }
            return true;
        }
        _ => {}
    }
    let Some(view) = &mut a.view.pocket else {
        return false;
    };
    match key {
        Action::Previous | Action::Next | Action::WheelUp | Action::WheelDown => {
            if view.paused || view.sheet.is_some() {
                return true;
            }
            let from = a.reader.offset;
            let n = if matches!(key, Action::Next | Action::WheelDown) {
                if view.next <= from || view.next >= a.reader.text.len() {
                    return true;
                }
                view.history.push(from);
                if view.history.len() > 4096 {
                    view.history.drain(..1024);
                }
                view.next
            } else {
                view.history
                    .pop()
                    .unwrap_or_else(|| view.page.as_ref().map_or(from, |p| p.previous(&a.reader)))
            };
            if from == n {
                return true;
            }
            a.reader.seek(n);
            view.next = n;
            a.save()
        }
        Action::Toggle => view.paused = !view.paused,
        _ => return true,
    }
    a.ctx.request_repaint();
    true
}

#[cfg(test)]
#[test]
fn punctuation_stays_attached_to_its_phrase() {
    for (text, width, first) in [
        ("桥头，风起。", 2, "桥"),
        ("甲乙“明天”", 3, "甲乙"),
        ("甲乙。”早", 3, "甲"),
        ("花开。", 3, "花开。"),
        ("嗨！", 1, "嗨"),
    ] {
        let chars = text.chars().collect::<Vec<_>>();
        let end = chameleon::reader::line_end(&chars, 0, width, true);
        assert_eq!(chars[..end].iter().collect::<String>(), first);
    }
}

fn move_area(ui: &Ui, r: Rect, key: &str) -> Response {
    let hit = ui
        .interact(r, ui.id().with(key), Sense::click_and_drag())
        .on_hover_cursor(CursorIcon::Grab);
    if hit.drag_started_by(PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag)
    }
    hit
}

fn pin_icon(ui: &Ui, b: Rect, color: Color32) {
    let c = b.center().round();
    let stroke = Stroke::new(1.5, color);
    let mark = [
        (-4., -6.),
        (4., -6.),
        (2.5, -5.),
        (2.5, -1.),
        (5., 2.),
        (-5., 2.),
        (-2.5, -1.),
        (-2.5, -5.),
        (-4., -6.),
    ];
    ui.painter().add(Shape::line(
        mark.into_iter().map(|(x, y)| c + vec2(x, y)).collect(),
        stroke,
    ));
    ui.painter()
        .line_segment([c + vec2(0., 2.), c + vec2(0., 6.)], stroke);
}

fn status(ui: &Ui, header: Rect, a: &Editor, view: &mut Pocket) {
    let now = Instant::now();
    let paper = a.config.free.paper(view.backdrop.color);
    let ink = surface::auto_ink(paper, a.config.free.opacity, 50);
    let tint = surface::blend(paper, ink, 0.09);
    let b = header.shrink2(vec2(10., 6.));
    if let Some(score) = view.score.take() {
        view.notice = Some((
            now + Duration::from_secs(1),
            format!("采样匹配度  {:.1}%", score * 100.),
        ));
    }
    if a.busy {
        let (done, total) = a.progress;
        let msg = if let Some(percent) = (100 * done).checked_div(total) {
            format!("正在采样   {}%", percent.min(100))
        } else {
            "正在采样".to_string()
        };
        ui.painter().rect_filled(b, 7, tint);
        label(ui, b.center(), MID, msg, reg(13.), ink);
    } else if let Some((until, msg)) = &view.notice {
        if *until > now {
            let width = ui
                .painter()
                .layout_no_wrap(msg.clone(), reg(13.), ink)
                .size()
                .x
                + 26.;
            let b = Rect::from_center_size(b.center(), vec2(width.min(b.width()), b.height()));
            ui.painter().rect_filled(b, 9, tint);
            clip_text(ui, b.shrink2(vec2(13., 0.)), msg, reg(13.), ink);
            ui.ctx().request_repaint_after(*until - now);
        } else {
            view.notice = None;
        }
    }
}

pub fn draw(a: &mut Editor, ctx: &Context) {
    if a.reader_closed {
        if chameleon::desktop::editor_open(a.free_hwnd()) {
            leave(a);
        }
        return;
    }
    if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::O))
        && a.config.shortcuts[13].eq_ignore_ascii_case("Ctrl+O")
    {
        a.action(Action::Home);
        return;
    }
    use std::time::Duration as D;
    let mut exit = false;
    let mut open_style = false;
    let mut sample = false;
    let mut turn = None;
    let now = Instant::now();
    let (hover, active, mut delta) = ctx.input(|i| {
        (
            i.pointer.hover_pos(),
            i.viewport().minimized != Some(true),
            i.events
                .iter()
                .filter_map(|e| match e {
                    Event::MouseWheel {
                        unit,
                        delta,
                        modifiers,
                    } if !modifiers.command && !modifiers.ctrl => Some(
                        delta.y
                            * match unit {
                                MouseWheelUnit::Line => 120.,
                                MouseWheelUnit::Page => a.config.reading.wheel_threshold as f32,
                                MouseWheelUnit::Point => 3.,
                            },
                    ),
                    _ => None,
                })
                .sum::<f32>(),
        )
    });
    let mut view = a.view.pocket.take().unwrap();
    // A resize under a stationary cursor does not always produce a new
    // WM_MOUSEMOVE. Check the real HWND before treating entry as a leave.
    let hover = if a.config.hover_only && active && !a.busy {
        surface::reader_pointer(a.free_hwnd(), ctx.pixels_per_point(), hover)
    } else {
        hover
    };
    let over_tools = view.rail.as_ref().is_some_and(rail::Rail::inside);
    let inside = over_tools || hover.is_some_and(|v| ctx.screen_rect().contains(v));
    let pressed = ctx.input(|i| i.pointer.any_down());
    let ready = if !active || view.paused {
        view.entered = None;
        false
    } else if !a.config.hover_only || pressed {
        true
    } else if inside {
        let delay = D::from_millis(a.config.reading.hover_delay_ms.min(1500) as u64);
        let elapsed = now.duration_since(*view.entered.get_or_insert(now));
        if elapsed < delay {
            ctx.request_repaint_after(delay - elapsed);
        }
        elapsed >= delay
    } else {
        view.entered = None;
        false
    };
    // An explicit F6 launch outside the cursor must remain discoverable.
    // Never expose the book or a sample until the first actual hover.
    if ready
        || !active
        || !a.config.hover_only
        || view
            .arrival
            .is_some_and(|t| now.duration_since(t) >= ENTRY_TIME)
    {
        view.arrival = None;
    }
    if let Some(start) = view.arrival {
        ctx.request_repaint_after(ENTRY_TIME.saturating_sub(now.duration_since(start)));
    }
    let visible = ready || view.paused || view.arrival.is_some();
    view.frame.apply(a.free_hwnd(), a.dark);
    view.shade
        .set(a.free_hwnd(), a.config.free.opacity, visible);
    if view.sheet.is_some() {
        view.hide_rail();
        view.drag = None;
        view.tools.hide();
        a.view.pocket = Some(view);
        picker::draw(a, ctx, ready);
        return;
    }
    if !ready || view.paused {
        view.hide_rail();
    }
    let mut save = false;
    let c = palette();
    if a.config.free.auto_paper && ready && !a.busy {
        view.backdrop.poll(ctx, a.free_hwnd());
    }
    let paper = a.config.free.paper(view.backdrop.color);
    CentralPanel::default()
        .frame(Frame::new().fill(paper))
        .show(ctx, |ui| {
            let r = ui.max_rect();
            if !visible {
                view.tools.leave_area();
                view.drag = None;
                view.wheel = 0.;
                view.pending = 0;
                return;
            }
            if view.arrival.is_some() {
                label(ui, r.center(), MID, "移入阅读", reg(13.), c.label);
                return;
            }
            if view.paused {
                label(
                    ui,
                    r.center(),
                    MID,
                    "已暂停  ·  单击恢复",
                    reg(13.),
                    c.label,
                );
                if move_area(ui, r.shrink(6.), "free-resume").clicked() {
                    turn = Some(Action::Toggle)
                }
                return;
            }
            if view.notice.as_ref().is_some_and(|(until, _)| *until <= now) {
                view.notice = None;
                view.tools.wake(now);
            }
            let status_active = a.busy || view.score.is_some() || view.notice.is_some();
            if view.rail.as_ref().is_some_and(rail::Rail::active) {
                view.tools.wake(now);
            }
            let tools_shown = !status_active
                && view
                    .tools
                    .reveal(ui, hover, r, a.config.free.toolbar_pinned);
            let body = r.shrink2(vec2(14., 4.));
            ui.interact(r.shrink(5.), ui.id().with("free-move"), Sense::drag());
            if r.size() != view.last_size {
                view.history.clear();
                view.last_size = r.size();
            }
            view.next = style::rows(
                ui,
                body,
                &a.reader,
                &a.config.free,
                paper,
                a.config.reading.step,
                &mut view.page,
            );
            if tools_shown || status_active {
                let mut rail = view
                    .rail
                    .take()
                    .unwrap_or_else(|| rail::Rail::new(a.free_hwnd(), ctx));
                let command = rail.draw(a, &mut view, r.width(), paper, status_active, &mut delta);
                view.rail = Some(rail);
                use tools::Command;
                match command {
                    Some(Command::Contents) => turn = Some(Action::Contents),
                    Some(Command::Search) => turn = Some(Action::Find),
                    Some(Command::Sample) => sample = true,
                    Some(Command::Style) => open_style = true,
                    Some(Command::Close) => exit = true,
                    Some(Command::Collapse) => {
                        view.tools.collapse();
                        view.hide_rail();
                        ctx.request_repaint();
                    }
                    Some(Command::Save) => {
                        view.entered =
                            Some(now - D::from_millis(a.config.reading.hover_delay_ms as u64));
                        save = true;
                    }
                    Some(Command::Seek(offset)) => {
                        a.reader.seek(offset);
                        view.reset_position(offset);
                        view.tools.hide();
                        ctx.request_repaint();
                        save = true;
                    }
                    None => {}
                }
            } else {
                view.hide_rail();
            }
            if view.save_style && !pressed {
                save = true;
                view.save_style = false;
            }
            surface::interact(ui, a.free_hwnd(), &mut view, r);
            if !a.busy {
                if delta.abs() > 0.001
                    && !over_tools
                    && hover.is_some_and(|p| r.contains(p))
                    && view.drag.is_none()
                {
                    if now.duration_since(view.wheel_at) > D::from_millis(500)
                        || (view.wheel != 0. && view.wheel.signum() != delta.signum())
                    {
                        view.wheel = 0.;
                    }
                    view.wheel_at = now;
                    view.wheel += delta;
                    let threshold = a.config.reading.wheel_threshold.clamp(40, 480) as f32;
                    let steps = (view.wheel / threshold).trunc().clamp(-120., 120.) as i32;
                    view.wheel %= threshold;
                    let steps = if a.config.reading.reverse_wheel {
                        steps
                    } else {
                        -steps
                    };
                    if steps != 0 && view.pending.signum() != steps.signum() {
                        view.pending = 0
                    }
                    view.pending = (view.pending + steps).clamp(-120, 120);
                }
                if view.pending != 0 && turn.is_none() {
                    turn = Some(if view.pending > 0 {
                        Action::WheelDown
                    } else {
                        Action::WheelUp
                    });
                    view.pending -= view.pending.signum();
                    if view.pending != 0 {
                        ctx.request_repaint();
                    }
                }
                if ctx.input(|i| {
                    i.key_pressed(Key::ArrowRight)
                        || i.key_pressed(Key::PageDown)
                        || i.modifiers.is_none() && i.key_pressed(Key::ArrowDown)
                }) {
                    turn = Some(Action::Next)
                }
                if ctx.input(|i| {
                    i.key_pressed(Key::ArrowLeft)
                        || i.key_pressed(Key::PageUp)
                        || i.modifiers.is_none() && i.key_pressed(Key::ArrowUp)
                }) {
                    turn = Some(Action::Previous)
                }
                if ctx.input(|i| i.modifiers.command && !i.modifiers.alt) {
                    for (key, command) in [
                        (Key::F, Action::Find),
                        (Key::T, Action::Contents),
                        (Key::PageUp, Action::PrevChapter),
                        (Key::PageDown, Action::NextChapter),
                    ] {
                        if ctx.input(|i| i.key_pressed(key)) {
                            turn = Some(command)
                        }
                    }
                    if ctx.input(|i| i.key_pressed(Key::M)) {
                        a.toggle_mark(a.reader.offset)
                    }
                }
                if ctx.input(|i| i.key_pressed(Key::F3)) {
                    if a.lookup.complete() && a.lookup.len() > 0 {
                        a.cycle_match(!ctx.input(|i| i.modifiers.shift));
                        view.reset_position(a.reader.offset);
                    } else {
                        turn = Some(Action::Find)
                    }
                }
            }
        });
    if save {
        a.save()
    }
    let escape = ctx.input(|i| i.key_pressed(Key::Escape))
        && !view.tools.escape()
        && view.drag.take().is_none();
    if sample
        || open_style
        || matches!(turn, Some(Action::Contents | Action::Find))
        || turn.is_some() && !a.config.free.toolbar_pinned
    {
        view.hide_rail();
        view.tools.hide();
    }
    a.view.pocket = Some(view);
    if ctx.input(|i| {
        i.modifiers.command && i.modifiers.shift && !i.modifiers.alt && i.key_pressed(Key::B)
    }) {
        leave(a);
        super::screens::go(a, Dialog::Library)
    } else if exit || escape {
        dismiss(a)
    } else if ctx.input(|i| i.key_pressed(Key::F6)) {
        leave(a)
    } else if open_style {
        picker::open(a, Sheet::Style)
    } else if sample {
        a.sample_free()
    } else if let Some(key) = turn {
        action(a, key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chameleon::{plain::Style, reader::Reader};

    fn draw_frame(a: &mut Editor, size: Vec2, events: Vec<Event>) -> Vec<ViewportCommand> {
        let ctx = a.ctx.clone();
        let out = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                events,
                ..Default::default()
            },
            |ctx| draw(a, ctx),
        );
        out.viewport_output[&ViewportId::ROOT].commands.clone()
    }
    fn drag(a: &mut Editor, start: Pos2, end: Pos2) -> Vec<ViewportCommand> {
        simulate_drag(a, start, end, false)
    }
    fn rail_drag(a: &mut Editor, start: Pos2, end: Pos2) -> Vec<ViewportCommand> {
        simulate_drag(a, start, end, true)
    }
    fn simulate_drag(
        a: &mut Editor,
        start: Pos2,
        end: Pos2,
        on_rail: bool,
    ) -> Vec<ViewportCommand> {
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let mut commands = Vec::new();
        for events in [
            vec![Event::PointerMoved(start)],
            vec![button(start, true)],
            vec![Event::PointerMoved(end)],
            vec![button(end, false)],
        ] {
            if on_rail {
                if a.view.pocket.as_ref().unwrap().toolbar_pixels().is_none() {
                    draw_frame(
                        a,
                        vec2(489., 117.),
                        vec![Event::PointerMoved(pos2(70., 7.))],
                    );
                }
                a.view
                    .pocket
                    .as_ref()
                    .unwrap()
                    .rail
                    .as_ref()
                    .unwrap()
                    .inject(events);
                commands.extend(draw_frame(a, vec2(489., 117.), vec![]));
            } else {
                commands.extend(draw_frame(a, vec2(489., 117.), events));
            }
        }
        commands
    }

    #[test]
    fn home_click_opens_at_pointer_then_only_hides_after_a_real_leave() {
        let mut a = Editor::construct(
            Context::default(),
            0,
            None,
            Settings {
                hover_only: true,
                shortcuts: Default::default(),
                ..Default::default()
            },
        )
        .unwrap();
        a.wait_for_books_and_ocr();
        a.config.reading.hover_delay_ms = 0;
        a.home = true;
        let original = a.doc.source.clone();
        let point = pos2(1034., 314.);
        let screen = Rect::from_min_size(pos2(-1280., 120.), vec2(1210., 830.));
        let ctx = a.ctx.clone();
        let mut pos = None;
        for events in [
            vec![],
            vec![Event::PointerMoved(point)],
            vec![Event::PointerButton {
                pos: point,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            }],
            vec![Event::PointerButton {
                pos: point,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }],
        ] {
            let mut raw = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, screen.size())),
                events,
                ..Default::default()
            };
            let v = raw.viewports.get_mut(&ViewportId::ROOT).unwrap();
            v.inner_rect = Some(screen);
            v.outer_rect = Some(screen);
            let out = ctx.run(raw, |ctx| super::super::show(&mut a, ctx));
            for cmd in &out.viewport_output[&ViewportId::ROOT].commands {
                if let ViewportCommand::OuterPosition(at) = cmd {
                    pos = Some(*at);
                }
            }
        }
        assert!(a.view.pocket.is_some());
        let target = Rect::from_min_size(pos.expect("placement"), INITIAL_SIZE);
        assert!(screen.contains_rect(target) && target.contains(screen.min + point.to_vec2()));
        draw_frame(&mut a, INITIAL_SIZE, vec![Event::PointerGone]);
        let v = a.view.pocket.as_ref().unwrap();
        assert!(
            v.arrival.is_some() && v.page.is_none(),
            "no text before pointer reaches the reader"
        );
        draw_frame(
            &mut a,
            INITIAL_SIZE,
            vec![Event::PointerMoved(pos2(50., 24.))],
        );
        let v = a.view.pocket.as_ref().unwrap();
        assert!(v.arrival.is_none() && v.page.is_some() && v.entered.is_some());
        draw_frame(
            &mut a,
            INITIAL_SIZE,
            vec![Event::PointerMoved(pos2(308., 94.))],
        );
        assert!(a.view.pocket.as_ref().unwrap().entered.is_some());
        draw_frame(&mut a, INITIAL_SIZE, vec![Event::PointerGone]);
        let v = a.view.pocket.as_ref().unwrap();
        assert!(v.entered.is_none() && v.arrival.is_none());
        leave(&mut a);
        assert_eq!(a.doc.source, original);
        assert!(a.dirty);
    }

    #[test]
    fn percent_scrub_and_opacity_drag_do_not_turn_the_page() {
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
        a.reader = Reader::new(&"一二三四五六七八九十".repeat(160), false);
        enter(&mut a);
        let size = vec2(489., 117.);
        a.view.pocket.as_mut().unwrap().backdrop.color = Some(Color32::from_gray(191));
        draw_frame(&mut a, size, vec![Event::PointerMoved(pos2(200., 50.))]);
        let page_end = a.view.pocket.as_ref().unwrap().next;
        let opacity = pos2(362., HEADER / 2.);
        rail_drag(&mut a, opacity, opacity);
        rail_drag(&mut a, pos2(125., HEADER / 2.), pos2(260., HEADER / 2.));
        assert!(
            (58..=63).contains(&a.config.free.opacity),
            "{}%",
            a.config.free.opacity
        );
        assert_eq!(a.reader.offset, 0);
        assert_eq!(a.view.pocket.as_ref().unwrap().next, page_end);
        let accept = pos2(466., HEADER / 2.);
        rail_drag(&mut a, accept, accept);
        let seek = pos2(216., HEADER / 2.);
        rail_drag(&mut a, seek, seek);
        rail_drag(&mut a, pos2(124., HEADER / 2.), pos2(260., HEADER / 2.));
        assert!(
            (770..=855).contains(&a.reader.offset),
            "jumped to {}",
            a.reader.offset
        );
        leave(&mut a);
    }

    #[test]
    fn free_tools_drag_edges_and_style_sample_stay_in_the_reader() {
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
        a.reader = Reader::new(&"屋檐落下一滴雨，门前的钟指向 10:15。".repeat(48), true);
        enter(&mut a);
        let initial = draw_frame(&mut a, vec2(489., 117.), vec![]);
        assert!(
            initial
                .iter()
                .any(|v| matches!(v, ViewportCommand::WindowLevel(WindowLevel::AlwaysOnTop)))
        );
        let body = drag(&mut a, pos2(115., 50.), pos2(145., 59.));
        assert!(
            body.iter()
                .any(|v| matches!(v, ViewportCommand::OuterPosition(p) if *p==pos2(30.,9.)))
        );
        assert!(!body.iter().any(|v| matches!(v, ViewportCommand::StartDrag)));
        let corner = drag(&mut a, pos2(487., 115.), pos2(450., 88.));
        assert!(
            corner
                .iter()
                .any(|v| matches!(v,ViewportCommand::InnerSize(s) if *s==vec2(452.,90.)))
        );
        assert!(
            !corner
                .iter()
                .any(|v| matches!(v, ViewportCommand::BeginResize(_)))
        );
        let pin = pos2(431., HEADER / 2.);
        let commands = rail_drag(&mut a, pin, pin);
        assert!(
            !commands
                .iter()
                .any(|v| matches!(v, ViewportCommand::WindowLevel(_)))
        );
        assert!(a.config.free.pinned && a.config.free.toolbar_pinned);
        let hide = pos2(398., HEADER / 2.);
        rail_drag(&mut a, hide, hide);
        assert!(a.config.hover_only);
        let style = pos2(294., HEADER / 2.);
        rail_drag(&mut a, style, style);
        assert!(a.view.pocket.as_ref().unwrap().sheet == Some(Sheet::Style));
        draw_frame(&mut a, vec2(489., 352.), vec![]);
        picker::close(&mut a, false);
        let original = a.config.plain.clone();
        let mut sample = Style::default();
        sample.face.weight = 700;
        sample.tracking = 1.25;
        sample.latin = Some(model::Face::new("Arial", 14., 500, 112));
        a.free_sample = Some((sample.clone(), 0.973));
        apply_sample(&mut a, sample);
        assert_eq!(a.free_sample.as_ref().unwrap().0, a.config.free.style);
        assert_eq!(a.view.pocket.as_ref().unwrap().score, Some(0.973));
        assert_eq!(a.config.plain, original);
        assert_eq!(a.config.free.style.face.weight, 700);
        assert_eq!(a.config.free.style.tracking, 1.25);
        assert_eq!(a.config.free.style.latin.as_ref().unwrap().family, "Arial");
        assert_eq!(a.reader.offset, 0);
        let start = Instant::now();
        draw_frame(&mut a, vec2(489., 117.), vec![]);
        let (due, label) = a.view.pocket.as_ref().unwrap().notice.as_ref().unwrap();
        assert!(
            label.contains("97.3%")
                && *due >= start + Duration::from_secs(1)
                && *due <= Instant::now() + Duration::from_secs(1)
        );
        action(&mut a, Action::Next);
        assert!(a.reader.offset > 0);
        let next = a.reader.offset;
        leave(&mut a);
        enter(&mut a);
        draw_frame(
            &mut a,
            vec2(489., 117.),
            vec![Event::PointerMoved(pos2(120., 60.))],
        );
        action(&mut a, Action::Previous);
        assert!(a.reader.offset < next);
        leave(&mut a);
        assert!(a.view.pocket.is_none());
    }

    fn book_window() -> Editor {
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
        a.reader = Reader::new(&"一二三四五六七八九十".repeat(150), false);
        enter(&mut a);
        a
    }

    fn key(a: &mut Editor, k: Key) {
        draw_frame(
            a,
            INITIAL_SIZE,
            [true, false]
                .into_iter()
                .map(|pressed| Event::Key {
                    key: k,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                })
                .collect(),
        );
    }

    #[test]
    fn hidden_rail_has_no_gap_and_keeps_real_bookmarks() {
        let mut a = book_window();
        assert!(!a.config.free.toolbar_pinned && !a.config.hover_only);
        draw_frame(&mut a, INITIAL_SIZE, vec![]);
        let rail_end = a.view.pocket.as_ref().unwrap().next;
        assert!(rail_end > 0);
        a.view.pocket.as_mut().unwrap().tools.collapse();
        draw_frame(&mut a, INITIAL_SIZE, vec![]);
        let full = a.view.pocket.as_ref().unwrap().next;
        assert_eq!(full, rail_end);
        key(&mut a, Key::ArrowDown);
        assert_eq!(a.reader.offset, full);
        draw_frame(
            &mut a,
            INITIAL_SIZE,
            vec![Event::PointerMoved(pos2(190., 9.))],
        );
        key(&mut a, Key::ArrowUp);
        assert_eq!(a.reader.offset, 0);
        for step in [Step::Page, Step::Row, Step::Single] {
            a.config.reading.step = step;
            draw_frame(
                &mut a,
                INITIAL_SIZE,
                vec![Event::PointerMoved(pos2(140., 80.))],
            );
            let next = a.view.pocket.as_ref().unwrap().next;
            if step == Step::Page {
                assert_eq!(next, full);
            } else {
                assert!(next > 0 && next < rail_end);
            }
            assert!(action(&mut a, Action::Next));
            assert_eq!(a.reader.offset, next);
            assert!(action(&mut a, Action::Previous));
            assert_eq!(a.reader.offset, 0);
        }
    }

    #[test]
    fn collapse_and_close_only_on_explicit_request() {
        let mut a = book_window();
        let size = vec2(489., 117.);
        draw_frame(&mut a, size, vec![]);
        rail_drag(&mut a, pos2(19., 21.), pos2(19., 21.));
        assert!(a.view.pocket.as_ref().unwrap().tools.chapter.is_none());
        draw_frame(&mut a, size, vec![Event::PointerMoved(pos2(55., 7.))]);
        assert!(a.view.pocket.as_ref().unwrap().tools.chapter.is_some());
        let at = a.reader.offset;
        action(&mut a, Action::Detached);
        assert!(!a.reader_closed && a.view.pocket.is_some());
        rail_drag(&mut a, pos2(460., 21.), pos2(460., 21.));
        assert!(a.reader_closed);
        assert!(a.view.pocket.as_ref().unwrap().page.is_none());
        action(&mut a, Action::Next);
        assert_eq!(at, a.reader.offset);
        a.action(Action::Home);
        assert!(a.view.pocket.is_none() && a.home);
        enter(&mut a);
        assert!(!a.reader_closed);
        draw_frame(&mut a, size, vec![]);
        key(&mut a, Key::Escape);
        assert!(a.reader_closed);
    }

    #[test]
    fn right_click_and_reenter_reveal_without_opacity_or_page_jumps() {
        let mut a = book_window();
        let size = vec2(489., 410.);
        let point = pos2(22., 21.);
        let shown = |a: &Editor| a.view.pocket.as_ref().unwrap().tools.chapter.is_some();
        let pointer = |button, pressed| Event::PointerButton {
            pos: point,
            button,
            pressed,
            modifiers: Modifiers::NONE,
        };
        for _ in 0..2 {
            draw_frame(&mut a, size, vec![Event::PointerMoved(point)]);
        }
        let end = a.view.pocket.as_ref().unwrap().next;
        assert!(shown(&a));
        for pressed in [true, false] {
            a.view
                .pocket
                .as_ref()
                .unwrap()
                .rail
                .as_ref()
                .unwrap()
                .inject(vec![
                    Event::PointerMoved(point),
                    pointer(PointerButton::Primary, pressed),
                ]);
            draw_frame(&mut a, size, vec![]);
        }
        draw_frame(&mut a, size, vec![Event::PointerMoved(pos2(33., 30.))]);
        assert!(!shown(&a));
        assert_eq!(a.view.pocket.as_ref().unwrap().next, end);
        draw_frame(&mut a, size, vec![Event::PointerMoved(pos2(45., 47.))]);
        assert!(!shown(&a));
        draw_frame(&mut a, size, vec![Event::PointerMoved(pos2(45., 40.))]);
        assert!(shown(&a));
        a.view.pocket.as_mut().unwrap().tools.collapse();
        draw_frame(
            &mut a,
            size,
            vec![
                Event::PointerMoved(pos2(55., 66.)),
                Event::PointerMoved(pos2(55., 7.)),
                Event::PointerGone,
            ],
        );
        assert!(shown(&a), "entry was coalesced with a leave");
        a.view.pocket.as_mut().unwrap().tools.collapse();
        let body = pos2(205., 203.);
        draw_frame(&mut a, size, vec![Event::PointerMoved(body)]);
        assert!(!shown(&a));
        for pressed in [true, false] {
            draw_frame(
                &mut a,
                size,
                vec![Event::PointerButton {
                    pos: body,
                    button: PointerButton::Secondary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }],
            );
            assert!(shown(&a));
            let view = a.view.pocket.as_ref().unwrap();
            assert!(view.sheet.is_none());
            assert_eq!(view.next, end);
            assert_eq!(a.reader.offset, 0);
        }
    }

    #[test]
    fn top_rail_and_notices_preserve_every_body_pixel_when_pinned() {
        use crate::cpu_painter::Painter;
        let ctx = Context::default();
        let mut a = Editor::construct(
            ctx.clone(),
            0,
            None,
            Settings {
                shortcuts: Default::default(),
                ..Default::default()
            },
        )
        .unwrap();
        a.wait_for_books_and_ocr();
        a.reader = Reader::new(
            &"一条小路穿过树丛，穿过谷地。远方的灯还亮着。London 10:15\n".repeat(120),
            true,
        );
        a.chapters = vec![(0, "第一章  谷地的灯".into())];
        a.config.free.style.color = Some([45, 45, 45]);
        a.config.free.toolbar_pinned = true;
        enter(&mut a);
        let mut painter = Painter::default();
        let mut report = Vec::new();
        let output = std::env::var_os("CHAMELEON_CPU_REPORT").map(std::path::PathBuf::from);
        for (case, size) in [
            ("initial", INITIAL_SIZE),
            ("minimum", MIN_SIZE),
            ("wide", vec2(780., 230.)),
        ] {
            for scale in [1.0_f32, 1.0625, 1.25, 1.5, 2.] {
                let width = (size.x * scale).round() as usize;
                let height = (size.y * scale).round() as usize;

                let mut frame = |a: &mut Editor, hover: Option<Pos2>| {
                    let mut input = RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                        events: vec![hover.map_or(Event::PointerGone, Event::PointerMoved)],
                        ..Default::default()
                    };
                    input
                        .viewports
                        .entry(ViewportId::ROOT)
                        .or_default()
                        .native_pixels_per_point = Some(scale);
                    let out = ctx.run(input, |ctx| draw(a, ctx));
                    let mut pixels = vec![0; width * height];
                    let mesh = ctx.tessellate(out.shapes, out.pixels_per_point);
                    painter
                        .paint(
                            &mut pixels,
                            [width, height],
                            Color32::WHITE,
                            out.pixels_per_point,
                            &mesh,
                            &out.textures_delta,
                        )
                        .unwrap();
                    pixels
                };
                let view = a.view.pocket.as_mut().unwrap();
                view.tools = Default::default();
                view.notice = None;
                frame(&mut a, None);
                let quiet = frame(&mut a, None);
                let first_end = a.view.pocket.as_ref().unwrap().next;
                assert!(first_end > a.reader.offset);
                let ink = quiet.iter().filter(|&&c| c != quiet[0]).count();
                assert!(ink > 100, "missing text in {case} at {scale}");
                let over_text = frame(&mut a, Some(pos2(55., 58.)));
                let snapshot = |a: &Editor| {
                    let (w, h, pixels) = a
                        .view
                        .pocket
                        .as_ref()
                        .unwrap()
                        .toolbar_pixels()
                        .expect("separate toolbar");
                    assert_eq!(w as usize, width);
                    assert_eq!(h as usize, (HEADER * scale).round() as usize);
                    assert!(pixels.windows(2).any(|p| p[0] != p[1]));
                    pixels.to_vec()
                };
                let open_rail = snapshot(&a);
                let hovering = frame(&mut a, Some(pos2(size.x - 31., HEADER / 2.)));
                a.view.pocket.as_mut().unwrap().score = Some(0.973);
                let notice = frame(&mut a, None);
                let score_rail = snapshot(&a);
                assert_ne!(
                    open_rail, score_rail,
                    "notice missing from detached toolbar"
                );
                for state in [&over_text, &hovering, &notice] {
                    assert_eq!(
                        state.iter().zip(&quiet).filter(|(x, y)| x != y).count(),
                        0,
                        "text moved or erased in {case} at {scale}"
                    );
                }
                assert_eq!(a.reader.offset, 0);
                assert_eq!(a.view.pocket.as_ref().unwrap().next, first_end);
                a.config.free.toolbar_pinned = false;
                let view = a.view.pocket.as_mut().unwrap();
                view.notice = None;
                view.tools.hide();
                let hidden = frame(&mut a, None);
                assert!(a.view.pocket.as_ref().unwrap().toolbar_pixels().is_none());
                assert_eq!(
                    hidden.iter().zip(&quiet).filter(|(x, y)| x != y).count(),
                    0,
                    "hidden bar reflowed {case} at {scale}"
                );
                assert_eq!(a.view.pocket.as_ref().unwrap().next, first_end);
                let (top, bottom) = (
                    hidden
                        .chunks_exact(width)
                        .position(|row| row.iter().any(|&b| b != hidden[0]))
                        .unwrap(),
                    hidden
                        .chunks_exact(width)
                        .rev()
                        .position(|row| row.iter().any(|&b| b != hidden[0]))
                        .unwrap(),
                );
                assert!(
                    top.abs_diff(bottom) <= (4. * scale).ceil() as usize,
                    "uneven margins: {top} / {bottom} at {scale} in {case}"
                );
                a.config.free.toolbar_pinned = true;
                report.push(serde_json::json!({"case":case,"scale":scale,"pixels":height*width,"ink":ink,"independent_rail":true,"changes":0,"end":first_end, "top":top, "bottom":bottom}));
                if scale == 1.0
                    && let Some(dir) = &output
                {
                    std::fs::create_dir_all(dir).unwrap();
                    for (name, img) in [
                        ("open", [open_rail, over_text].concat()),
                        ("closed", hidden),
                        ("notice", [score_rail, notice].concat()),
                    ] {
                        image::RgbImage::from_fn(
                            width as u32,
                            (img.len() / width) as u32,
                            |x, y| {
                                let [_, r, g, b] =
                                    img[y as usize * width + x as usize].to_be_bytes();
                                image::Rgb([r, g, b])
                            },
                        )
                        .save(dir.join(format!("free-header-{case}-{name}.png")))
                        .unwrap();
                    }
                }
            }
        }
        if let Some(dir) = output {
            std::fs::write(
                dir.join("free-header74.json"),
                serde_json::to_vec_pretty(&report).unwrap(),
            )
            .unwrap();
        }
    }
}
