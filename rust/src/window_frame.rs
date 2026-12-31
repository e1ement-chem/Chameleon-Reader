//! Window controls integrated in the client area. Command dispatch uses the
//! native window manager for dragging and sizing, including negative monitors.
use super::*;

pub(super) const CAPTION: f32 = 120.;
pub(super) const SPACE: f32 = 36.;

fn maximized(ui: &Ui) -> bool {
    ui.input(|i| i.viewport().maximized.unwrap_or(false))
}

pub(super) fn drag(ui: &Ui, r: Rect) {
    let area = rect(r.left() + 4., r.top() + 4., r.width() - CAPTION - 8., SPACE);
    move_area(ui, area, "window-drag")
}
pub(super) fn move_area(ui: &Ui, area: Rect, key: &str) {
    let hit = ui.interact(area, Id::new(key), Sense::click_and_drag());
    if hit.double_clicked() {
        ui.ctx()
            .send_viewport_cmd(ViewportCommand::Maximized(!maximized(ui)));
    } else if hit.drag_started_by(PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }
}

pub(super) fn controls(ui: &Ui, r: Rect, to_tray: bool) -> bool {
    let mut hide = false;
    let max = maximized(ui);
    let c = palette();
    for (i, title) in [
        "最小化",
        if max { "还原" } else { "最大化" },
        if to_tray {
            "最小化到托盘"
        } else {
            "退出程序"
        },
    ]
    .into_iter()
    .enumerate()
    {
        let b = rect(r.right() - CAPTION + 38. * i as f32, r.top() + 4., 38., 34.);
        let res = ui
            .interact(b, Id::new(("caption", i)), Sense::click())
            .on_hover_text(title);
        let mut color = c.label;
        if res.hovered() {
            let fill = if i == 2 {
                color = Color32::WHITE;
                Color32::from_rgb(194, 55, 54)
            } else {
                c.hover
            };
            ui.painter().rect_filled(b.shrink2(vec2(1., 0.)), 6, fill);
        }
        let center = b.center().round();
        let pen = Stroke::new(1.2, color);
        let line = |a: Vec2, t: Vec2| ui.painter().line_segment([center + a, center + t], pen);
        match i {
            0 => {
                line(vec2(-5., 0.), vec2(5., 0.));
            }
            1 => {
                let size = if max { 9. } else { 11. };
                let icon = Rect::from_center_size(center, Vec2::splat(size));
                if max {
                    ui.painter().rect_stroke(
                        icon.translate(vec2(1., -1.)),
                        2,
                        pen,
                        StrokeKind::Inside,
                    );
                    ui.painter().rect_filled(
                        icon.translate(vec2(-1., 1.)),
                        2,
                        if res.hovered() { c.hover } else { c.paper },
                    );
                }
                ui.painter().rect_stroke(
                    if max {
                        icon.translate(vec2(-1., 1.))
                    } else {
                        icon
                    },
                    2,
                    pen,
                    StrokeKind::Inside,
                );
            }
            _ => {
                line(vec2(-5., -5.), vec2(5., 5.));
                line(vec2(-5., 5.), vec2(5., -5.));
            }
        }
        focus_ring(ui, &res);
        if res.clicked() && i == 2 && to_tray {
            hide = true;
        } else if res.clicked() {
            ui.ctx().send_viewport_cmd(match i {
                0 => ViewportCommand::Minimized(true),
                1 => ViewportCommand::Maximized(!max),
                _ => ViewportCommand::Close,
            });
        }
    }
    resize_edges(ui, r);
    hide
}

pub(super) fn resize_edges(ui: &Ui, r: Rect) {
    if maximized(ui) {
        return;
    }
    use egui::viewport::ResizeDirection::*;
    let w = r.width();
    let h = r.height();
    let x = r.left();
    let y = r.top();
    for (dir, cursor, b) in [
        (
            North,
            CursorIcon::ResizeVertical,
            rect(x + 9., y, w - 18., 4.),
        ),
        (
            South,
            CursorIcon::ResizeVertical,
            rect(x + 9., r.bottom() - 5., w - 18., 5.),
        ),
        (
            West,
            CursorIcon::ResizeHorizontal,
            rect(x, y + 9., 5., h - 18.),
        ),
        (
            East,
            CursorIcon::ResizeHorizontal,
            rect(r.right() - 5., y + 9., 5., h - 18.),
        ),
        (NorthWest, CursorIcon::ResizeNwSe, rect(x, y, 9., 9.)),
        (
            NorthEast,
            CursorIcon::ResizeNeSw,
            rect(r.right() - 9., y, 9., 9.),
        ),
        (
            SouthWest,
            CursorIcon::ResizeNeSw,
            rect(x, r.bottom() - 9., 9., 9.),
        ),
        (
            SouthEast,
            CursorIcon::ResizeNwSe,
            rect(r.right() - 9., r.bottom() - 9., 9., 9.),
        ),
    ] {
        let edge = ui
            .interact(b, Id::new(("resize", dir as u8)), Sense::drag())
            .on_hover_cursor(cursor);
        if edge.drag_started_by(PointerButton::Primary) {
            ui.ctx()
                .send_viewport_cmd(ViewportCommand::BeginResize(dir));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn dispatch(start: Pos2, end: Pos2) -> Vec<ViewportCommand> {
        let ctx = Context::default();
        let _brand = crate::ui::setup(&ctx);
        let event = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let mut commands = Vec::new();
        for events in [
            vec![],
            vec![Event::PointerMoved(start), event(start, true)],
            vec![Event::PointerMoved(end)],
            vec![event(end, false)],
        ] {
            let out = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(980., 650.))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                        let r = ui.max_rect();
                        drag(ui, r);
                        controls(ui, r, false);
                    });
                },
            );
            commands.extend(
                out.viewport_output[&ViewportId::ROOT]
                    .commands
                    .iter()
                    .cloned(),
            );
        }
        commands
    }

    #[test]
    fn frameless_caption_commands_and_corners_are_independent() {
        for (i, x) in [879., 917., 955.].into_iter().enumerate() {
            let p = pos2(x, 20.);
            let cmd = dispatch(p, p);
            assert_eq!(
                cmd.iter()
                    .filter(|v| matches!(
                        v,
                        ViewportCommand::Close
                            | ViewportCommand::Maximized(_)
                            | ViewportCommand::Minimized(_)
                    ))
                    .count(),
                1
            );
            assert!(cmd.iter().any(|v| matches!(
                (i, v),
                (0, ViewportCommand::Minimized(true))
                    | (1, ViewportCommand::Maximized(true))
                    | (2, ViewportCommand::Close)
            )));
        }
        let drag = dispatch(pos2(400., 22.), pos2(425., 31.));
        assert!(drag.iter().any(|v| matches!(v, ViewportCommand::StartDrag)));
        let edge = dispatch(pos2(979., 648.), pos2(948., 608.));
        assert!(edge.iter().any(|v| matches!(
            v,
            ViewportCommand::BeginResize(egui::viewport::ResizeDirection::SouthEast)
        )));
    }
}
