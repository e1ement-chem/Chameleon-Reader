//! Compact book navigation. The user's reading size, zoom and pinned state
//! survive a search. No application switch or second native window is needed.
use super::*;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Sheet {
    Chapters,
    Marks,
    Search,
    Style,
}

impl Pocket {
    pub(super) fn reset_position(&mut self, at: usize) {
        self.history.clear();
        self.pending = 0;
        self.wheel = 0.;
        self.next = at;
    }
}

/// A sheet that opens near the taskbar must still fit on this monitor.
fn contain(hwnd: isize, ctx: &Context, size: Vec2) -> Option<Pos2> {
    use windows_sys::Win32::Graphics::Gdi::*;
    let origin = ctx.input(|i| i.viewport().outer_rect.map(|r| r.min))?;
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as _,
        ..Default::default()
    };
    unsafe {
        let monitor = MonitorFromWindow(hwnd as _, MONITOR_DEFAULTTONEAREST);
        if hwnd == 0 || GetMonitorInfoW(monitor, &mut info) == 0 {
            return None;
        }
    }
    let scale = ctx.pixels_per_point();
    let work = info.rcWork;
    let min = pos2(work.left as f32 / scale, work.top as f32 / scale);
    let max = pos2(work.right as f32 / scale, work.bottom as f32 / scale);
    let pos = origin.min(max - size).max(min);
    if pos == origin {
        return None;
    }
    ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos));
    Some(origin)
}

pub(super) fn open(a: &mut Editor, sheet: Sheet) {
    let hwnd = a.free_hwnd();
    let Some(view) = a.view.pocket.as_mut() else {
        return;
    };
    if view.paused {
        return;
    }
    if view.sheet.is_none() {
        view.normal_size = a.ctx.screen_rect().size();
        let extra = if sheet == Sheet::Style { 84. } else { 0. };
        let size = view.normal_size.max(vec2(489., 352. + extra));
        view.normal_origin = contain(hwnd, &a.ctx, size);
        a.ctx
            .send_viewport_cmd(ViewportCommand::MinInnerSize(vec2(429., 332. + extra)));
        a.ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
    }
    view.sheet = Some(sheet);
    view.pending = 0;
    view.wheel = 0.;
    a.view.jump_toc = true;
    if sheet == Sheet::Search {
        a.lookup.focus = true;
        a.lookup.recenter();
    }
    a.ctx.request_repaint();
}

pub(super) fn close(a: &mut Editor, jumped: bool) {
    let Some(view) = a.view.pocket.as_mut() else {
        return;
    };
    if view.sheet.take().is_some() {
        view.tools.wake(Instant::now());
        a.ctx
            .send_viewport_cmd(ViewportCommand::MinInnerSize(MIN_SIZE));
        a.ctx
            .send_viewport_cmd(ViewportCommand::InnerSize(view.normal_size));
        if let Some(origin) = view.normal_origin.take() {
            a.ctx
                .send_viewport_cmd(ViewportCommand::OuterPosition(origin));
        }
    }
    if jumped {
        view.reset_position(a.reader.offset)
    }
    if std::mem::take(&mut view.save_style) {
        a.save();
    }
    a.ctx.memory_mut(|m| m.close_popup());
    a.ctx.request_repaint();
}

fn locations(a: &mut Editor, ui: &mut Ui, area: Rect, marks: bool) -> Option<usize> {
    let mut panel = sub_ui(ui, area, "location-list");
    let current = a.reader.offset;
    let index = a.chapters.partition_point(|(pos, _)| *pos <= current);
    let (count, first) = if marks {
        (
            a.marks().len(),
            a.marks().partition_point(|&pos| pos < current),
        )
    } else {
        (a.chapters.len(), index.saturating_sub(1))
    };
    if count == 0 {
        label(
            &panel,
            area.center(),
            MID,
            if marks {
                "没有书签"
            } else {
                "没有章节标题，可搜索正文定位"
            },
            reg(13.),
            palette().label,
        );
        return None;
    }
    let mut list = ScrollArea::vertical()
        .id_salt(("location-scroll", marks))
        .auto_shrink([false, false])
        .max_height(area.height());
    let h = 34.;
    if std::mem::take(&mut a.view.jump_toc) {
        list = list.vertical_scroll_offset(
            ((h + panel.spacing().item_spacing.y) * first as f32 - 0.28 * area.height()).max(0.),
        )
    }
    let mut go = None;
    list.show_rows(&mut panel, h, count, |ui, rows| {
        for i in rows {
            let (pos, caption, selected) = if marks {
                let pos = a.marks()[i];
                let title = a
                    .reader
                    .text
                    .iter()
                    .skip(pos)
                    .take(42)
                    .map(|c| if c.is_whitespace() { ' ' } else { *c })
                    .collect::<String>();
                (pos, title, pos == current)
            } else {
                let (pos, title) = &a.chapters[i];
                (*pos, title.clone(), i + 1 == index)
            };
            let (r, res) =
                ui.allocate_exact_size(vec2(ui.available_width() - 6., h), Sense::click());
            if selected || res.hovered() {
                ui.painter().rect_filled(
                    r,
                    7,
                    if selected {
                        palette().tint
                    } else {
                        palette().base
                    },
                );
            }
            clip_text(
                ui,
                rect(r.left() + 11., r.top(), r.width() - 88., r.height()),
                &caption,
                reg(14.),
                if selected {
                    palette().emphasis
                } else {
                    palette().text
                },
            );
            let percent = pos as f64 * 100. / a.reader.text.len().max(1) as f64;
            label(
                ui,
                r.right_center() - vec2(10., 0.),
                RIGHT,
                format!("{percent:.1}%"),
                reg(12.),
                palette().label,
            );
            if res.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                go = Some(pos)
            }
        }
    });
    go
}

pub(super) fn draw(a: &mut Editor, ctx: &Context, ready: bool) {
    if ctx.input(|i| i.key_pressed(Key::Escape)) && !ctx.memory(|m| m.any_popup_open()) {
        close(a, false);
        return;
    }
    if ctx.input(|i| i.key_pressed(Key::F6)) {
        leave(a);
        return;
    }
    let Some(sheet) = a.view.pocket.as_ref().and_then(|p| p.sheet) else {
        return;
    };
    if !ready {
        CentralPanel::default()
            .frame(Frame::new().fill(palette().paper))
            .show(ctx, |ui| {
                if ui
                    .interact(ui.max_rect(), ui.id().with("dismiss"), Sense::click())
                    .clicked()
                {
                    close(a, false)
                }
            });
        ctx.request_repaint_after(Duration::from_millis(90));
        return;
    }
    if sheet == Sheet::Style {
        style::settings(a, ctx);
        return;
    }
    let ctrl = ctx.input(|i| i.modifiers.command && !i.modifiers.alt);
    let mut tab = None;
    let mut go = None;
    let mut found = None;
    let mut done = false;
    let mut mark = ctrl && ctx.input(|i| i.key_pressed(Key::M));
    if ctrl && ctx.input(|i| i.key_pressed(Key::F)) {
        tab = Some(Sheet::Search)
    }
    if ctrl && ctx.input(|i| i.key_pressed(Key::T)) {
        tab = Some(Sheet::Chapters)
    }
    CentralPanel::default()
        .frame(Frame::new().fill(palette().paper))
        .show(ctx, |ui| {
            let area = ui.max_rect().shrink2(vec2(10., 8.));
            let x = area.left();
            let y = area.top();
            for (i, (dest, text)) in [
                (Sheet::Chapters, "目录"),
                (Sheet::Marks, "书签"),
                (Sheet::Search, "搜正文"),
            ]
            .into_iter()
            .enumerate()
            {
                if btn(
                    ui,
                    rect(x + i as f32 * 61., y, 59., 31.),
                    ("tab", i),
                    "",
                    text,
                    if sheet == dest {
                        Kind::Tint
                    } else {
                        Kind::Flat
                    },
                )
                .clicked()
                {
                    tab = Some(dest)
                }
            }
            let end = area.right();
            if a.book_key.is_some() && a.config.remember {
                let active = a.marks().binary_search(&a.reader.offset).is_ok();
                if btn(
                    ui,
                    rect(end - 127., y, 92., 31.),
                    "mark",
                    "bookmark",
                    if active {
                        "移除书签"
                    } else {
                        "添加书签"
                    },
                    Kind::Plain,
                )
                .on_hover_text("当前位置")
                .clicked()
                {
                    mark = true
                }
            }
            if btn(
                ui,
                rect(end - 31., y, 31., 31.),
                "finish",
                "close",
                "",
                Kind::Flat,
            )
            .on_hover_text("收起")
            .clicked()
            {
                done = true
            }
            let bottom = area.bottom() - 32.;
            rule(ui, x, y + 38., area.width());
            let body = rect(x, y + 46., area.width(), bottom - y - 54.);
            if sheet == Sheet::Search {
                found = a.match_panel(ui, body)
            } else {
                go = locations(a, ui, body, sheet == Sheet::Marks)
            }
            for (i, (forward, title, key)) in [
                (false, "上一章", Key::PageUp),
                (true, "下一章", Key::PageDown),
            ]
            .into_iter()
            .enumerate()
            {
                let r = rect(x + i as f32 * 66., bottom, 63., 31.);
                if let Some(pos) = a.adjacent_chapter(forward) {
                    if btn(ui, r, ("chapter", i), "", title, Kind::Plain).clicked()
                        || ctrl && ctx.input(|v| v.key_pressed(key))
                    {
                        go = Some(pos);
                    }
                } else {
                    label(ui, r.center(), MID, title, reg(13.), palette().muted)
                }
            }
            if let Some(at) = a.return_position
                && btn(
                    ui,
                    rect(x + 138., bottom, 90., 31.),
                    "previous",
                    "",
                    "返回跳转前",
                    Kind::Flat,
                )
                .clicked()
            {
                go = Some(at)
            }
            if btn(
                ui,
                rect(end - 86., bottom, 86., 31.),
                "read",
                "",
                "继续阅读",
                Kind::Tint,
            )
            .clicked()
            {
                done = true
            }
        });
    if mark {
        a.toggle_mark(a.reader.offset)
    }
    if let Some(index) = found {
        if a.open_match(index) {
            close(a, true)
        }
    } else if let Some(pos) = go {
        a.jump(pos);
        close(a, true)
    } else if let Some(sheet) = tab {
        open(a, sheet)
    } else if done {
        close(a, false)
    }
}
