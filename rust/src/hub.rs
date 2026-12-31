//! Navigation and the mode chooser share the editor and its current book.
use super::*;
#[path = "frog.rs"]
mod frog;
#[path = "mode_previews.rs"]
mod mode_previews;
#[path = "welcome.rs"]
pub(super) mod welcome;

fn navigation(a: &mut Editor, ui: &mut Ui, r: Rect) {
    let c = palette();
    let p = ui.painter().clone();
    p.rect_filled(r, 0, c.sidebar);
    p.vline(r.right(), r.y_range(), Stroke::new(1., c.border));
    let wide = r.width() >= 132.;
    let x = if wide { r.left() + 34. } else { r.center().x };
    let mark = Rect::from_center_size(pos2(x, r.top() + 33.), vec2(36., 36.));
    p.image(
        a.brand.id(),
        mark,
        Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
        Color32::WHITE,
    );
    if wide {
        label(
            ui,
            pos2(mark.right() + 10., mark.center().y),
            LEFT,
            "变色龙",
            bold(18.),
            c.text,
        );
    } else {
        label(
            ui,
            pos2(x, mark.bottom() + 13.),
            MID,
            "变色龙",
            bold(13.),
            c.text,
        );
    }
    window_frame::move_area(ui, r, "rail-drag");
    let pitch = if wide { 45. } else { 53. };
    let active_home = a.dialog == Dialog::None && (a.home || a.doc.source.is_empty());
    for (i, (page, glyph, name, tip)) in [
        (Dialog::None, "home", "主页", "选择阅读模式"),
        (Dialog::None, "canvas", "工作台", "返回当前选区"),
        (Dialog::Library, "shelf", "书架", "书架"),
        (Dialog::Sources, "catalog", "书源", "书源搜索"),
        (Dialog::Scenes, "scenes", "场景", "常用场景"),
        (Dialog::Fonts, "fonts", "字体", "管理字体"),
        (Dialog::Settings, "settings", "设置", "偏好设置"),
        (Dialog::About, "info", "关于", "版本、文档与致谢"),
    ]
    .into_iter()
    .enumerate()
    {
        let y = if page == Dialog::About {
            r.bottom() - pitch - 10.
        } else {
            r.top() + if wide { 76. } else { 87. } + pitch * i as f32
        };
        let b = rect(r.left() + 9., y, r.width() - 18., pitch - 5.);
        let res = ui
            .interact(b, ui.id().with(("section", i)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(if i == 0 && !a.key_hint(13).is_empty() {
                format!("唤回主页    {}", a.key_hint(13))
            } else if i == 1 && a.live_home.is_none() && a.doc.source.is_empty() {
                "框选区域并进入工作台".to_owned()
            } else {
                tip.to_owned()
            });
        let active = match i {
            0 => active_home,
            1 => {
                !active_home
                    && matches!(a.dialog, Dialog::None | Dialog::Diagnostics | Dialog::Book)
            }
            _ => a.dialog == page,
        };
        if res.hovered() || active {
            p.rect_filled(
                b,
                8,
                if active {
                    if c.dark {
                        Color32::from_rgb(42, 47, 57)
                    } else {
                        Color32::from_rgb(233, 234, 237)
                    }
                } else {
                    c.hover
                },
            );
        }
        let ink = if active { c.text } else { c.label };
        let y = b.center().y;
        pict(ui, pos2(x, if wide { y } else { y - 9. }), glyph, ink);
        if wide {
            label(
                ui,
                pos2(x + 22., y),
                LEFT,
                name,
                if active { bold(14.) } else { reg(14.) },
                ink,
            );
        } else {
            label(ui, pos2(x, y + 11.), MID, name, reg(12.), ink);
        }
        if page == Dialog::Sources && a.catalog.pending_unseen {
            p.circle_filled(pos2(b.right() - 10., b.top() + 10.), 4., c.accent);
        }
        focus_ring(ui, &res);
        if res.clicked() {
            if a.dialog == Dialog::None && a.view.choosing_regions() {
                stage::cancel(a);
            }
            if page == Dialog::Settings && a.dialog != page {
                a.view.settings_tab = 0;
            }
            if i == 1 && a.live_home.is_some() && !a.home && a.dialog == Dialog::None {
                return;
            }
            if i != 0 && !matches!(page, Dialog::Sources | Dialog::About) {
                a.reclaim_reader();
            }
            screens::go(a, page);
            if a.dialog != page {
                return;
            }
            if i == 0 {
                a.home = true;
            } else if i == 1 {
                a.home = false;
                if a.doc.source.is_empty() {
                    a.home = true;
                    a.capture_for_review();
                    return;
                }
            }
        }
    }
}

// Measure captions after key configuration. Use the same two-level layout
// for all actions on constrained screens instead of clipping long chords.
pub(super) fn work_actions(a: &mut Editor, ui: &mut Ui, area: Rect) {
    let c = palette();
    let end = area.right() - window_frame::CAPTION - 8.;
    let metric_width = if a.plain_active {
        106.
    } else {
        (area.width() * 0.217).clamp(161., 224.)
    };
    let name = if a.plain_active {
        "旧版场景"
    } else {
        "变色龙模式"
    };
    let mode_w = if a.plain_active { 87. } else { 99. };
    label(
        ui,
        pos2(area.left() + 17., area.center().y),
        LEFT,
        name,
        bold(14.),
        c.text,
    );
    let free = end - area.left() - metric_width - 24. - mode_w;
    let active = a.live_home.is_some();
    let waiting = active && a.waiting_for_target();
    let count = if active || a.plain_active { 3 } else { 4 };
    let gap = if free < 560. { 4. } else { 8. };
    let width = ((free - gap * (count - 1) as f32) / count as f32)
        .floor()
        .min(188.);
    let actions = [
        (
            if active && waiting {
                "重吸附"
            } else if active {
                "返回阅读"
            } else {
                "开始阅读"
            },
            if waiting { 12 } else { 8 },
        ),
        ("重新框选", 0),
        if active && a.plain_active {
            ("调整样式", 5)
        } else if active {
            ("悬浮调试", 7)
        } else if a.plain_active {
            (
                if a.plain_sample.is_some() {
                    "重采样"
                } else {
                    "框选采样"
                },
                12,
            )
        } else {
            ("重吸附", 12)
        },
        ("悬浮调试", 7),
    ];
    let names: Vec<_> = actions[..count]
        .iter()
        .map(|&(name, slot)| {
            let chord = if active && slot == 8 {
                "Esc".to_owned()
            } else {
                a.key_hint(slot)
            };
            let suffix = if chord.is_empty() {
                String::new()
            } else {
                format!("({chord})")
            };
            let label = ui
                .painter()
                .layout_no_wrap(name.into(), bold(13.5), c.text)
                .size()
                .x;
            let hint = ui
                .painter()
                .layout_no_wrap(suffix.clone(), reg(11.5), c.muted)
                .size()
                .x;
            (name, suffix, label, hint)
        })
        .collect();
    let stacked = names
        .iter()
        .any(|(_, s, n, k)| !s.is_empty() && n + k + 19. > width);
    for (i, (name, hint, n, k)) in names.into_iter().enumerate() {
        let h = if stacked { 48. } else { 38. };
        let b = rect(
            area.left() + mode_w + 14. + i as f32 * (width + gap),
            area.center().y - h / 2.,
            width,
            h,
        );
        let disabled = !active && !a.plain_active && i == 2 && a.target.is_none();
        let res = if disabled {
            ui.painter()
                .rect(b, 8, c.paper, Stroke::new(1., c.border), StrokeKind::Inside);
            ui.interact(b, ui.id().with("need-screen"), Sense::hover())
        } else {
            btn(
                ui,
                b,
                ("work-action", i),
                "",
                "",
                if i == 0 { Kind::Main } else { Kind::Plain },
            )
        };
        let fg = if disabled {
            c.off
        } else if i == 0 {
            c.on_solid
        } else {
            c.text
        };
        let note = if i == 0 || disabled { fg } else { c.muted };
        if hint.is_empty() {
            label(ui, b.center(), MID, name, bold(13.5), fg);
        } else if stacked {
            label(ui, b.center() - vec2(0., 9.), MID, name, bold(13.), fg);
            ui.painter().with_clip_rect(b).text(
                b.center() + vec2(0., 9.5),
                MID,
                &hint,
                reg((11.5 * (width - 6.) / k.max(1.)).clamp(9., 11.5)),
                note,
            );
        } else {
            let p = b.center() - vec2((n + k + 5.) * 0.5, 0.);
            label(ui, p, LEFT, name, bold(13.5), fg);
            label(ui, p + vec2(n + 5., 0.), LEFT, &hint, reg(11.5), note);
        }
        let tip = if disabled {
            "先框选屏幕".to_owned()
        } else {
            format!("{name} {hint}")
        };
        if res.on_hover_text(tip).clicked() {
            match i {
                0 if waiting => a.live_command(Action::Reattach),
                0 if active => a.return_to_target(),
                1 if active => a.action(Action::Select),
                2 if active && a.plain_active => a.reclaim_reader(),
                2 if active => a.live_command(Action::Direct),
                0 => a.start(),
                1 => a.capture(false),
                2 if a.plain_active => a.sample_plain(),
                2 => a.reattach(),
                _ => a.begin_reading(true),
            }
            return;
        }
    }
    if a.plain_active {
        let p = pos2(end - metric_width * 0.5, area.center().y);
        let value = a.plain_sample.as_ref().map(|(_, v)| *v);
        let stale = a
            .plain_sample
            .as_ref()
            .is_some_and(|(s, _)| s != &a.config.plain);
        label(ui, p - vec2(0., 11.), MID, "采样匹配度", reg(12.), c.muted);
        label(
            ui,
            p + vec2(0., 10.),
            MID,
            score_label(value),
            bold(17.),
            if stale { c.off } else { score_color(value) },
        );
    } else {
        metrics(
            a,
            ui,
            rect(end - metric_width, area.top(), metric_width, area.height()),
        );
    }
}

fn home(a: &mut Editor, ui: &mut Ui, r: Rect) {
    let c = palette();
    let top = r.top() - window_frame::SPACE;
    label(
        ui,
        pos2(r.left() + 24., top + 26.),
        LEFT,
        "追求极致隐藏的阅读器",
        bold(15.),
        c.text,
    );
    rule(ui, r.left(), top + 52., r.width());
    let region = Rect::from_min_max(pos2(r.left(), top + 53.), r.max);
    let w = (region.width() - 60.).min(1080.);
    let x = region.center().x - w * 0.5;
    let compact = region.height() < 592.;
    let gap = if w < 850. { 12. } else { 18. };
    let size = (region.height() * 0.15).clamp(70., 126.);
    let heading = size + 15.;
    let below = if compact { 11. } else { 24. };
    let book_height = 131.;
    let h = (region.height() - heading - below - book_height - 40.).clamp(239., 414.);
    let air = (region.height() - h - heading - below - book_height) * 0.42;
    let y = region.top() + air.max(7.);
    let cy = y + size * 0.5;
    label(
        ui,
        pos2(x, cy),
        LEFT,
        "选择阅读模式",
        bold(if compact { 20. } else { 24. }),
        c.text,
    );
    let mark = Rect::from_center_size(pos2(region.center().x, cy), vec2(size, size));
    frog::draw(ui, mark, mode_previews::elapsed(ui));
    let hint = |title: &str, slot| {
        let shortcut = a.key_hint(slot);
        if shortcut.is_empty() {
            format!("设置{title}")
        } else {
            format!("{title}    {shortcut}")
        }
    };
    let lines = [hint("唤回主页", 13), hint("老板键", 10)];
    let key_w = lines
        .iter()
        .map(|line| {
            ui.painter()
                .layout_no_wrap(line.clone(), reg(13.), c.label)
                .size()
                .x
        })
        .fold(0., f32::max)
        + 24.;
    let key_rect = rect(x + w - key_w, cy - 31., key_w, 62.);
    let key_button = btn(ui, key_rect, "boss-setting", "", "", Kind::Flat);
    for (offset, caption) in [-12., 12.].into_iter().zip(&lines) {
        label(
            ui,
            pos2(key_rect.right() - 11., cy + offset),
            RIGHT,
            caption,
            reg(13.),
            if key_button.hovered() {
                c.accent
            } else {
                c.label
            },
        );
    }
    if key_button.on_hover_text("更改全局快捷键").clicked() {
        a.reclaim_reader();
        a.view.settings_tab = 2;
        screens::go(a, Dialog::Settings);
        return;
    }
    let card_w = (w - gap) / 2.;
    let stage = rect(x, y + heading, w, h);
    for (i, (title, subtitle, icon)) in [
        ("变色龙模式", "框选已有文字，沿用原排版阅读", "scan"),
        ("自由模仿模式", "拖动小窗，采样屏幕上的文字样式", "canvas"),
    ]
    .into_iter()
    .enumerate()
    {
        let area = rect(x + i as f32 * (card_w + gap), stage.top(), card_w, h);
        let active = i == 0;
        let pad = if compact { 13. } else { 18. };
        let action = rect(
            area.left() + pad,
            area.bottom() - pad - if compact { 34. } else { 40. },
            card_w - pad * 2.,
            if compact { 34. } else { 40. },
        );
        let item = Rect::from_min_max(area.min, pos2(area.right(), action.top() - 2.));
        let hit = ui
            .interact(item, ui.id().with(("mode-card", i)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let border = if active {
            c.solid
        } else if hit.hovered() {
            c.muted
        } else {
            c.border
        };
        ui.painter().rect(
            area,
            12,
            c.paper,
            Stroke::new(if active { 1.5 } else { 1. }, border),
            StrokeKind::Inside,
        );
        let text_y = action.top() - if compact { 46. } else { 61. };
        let inner = rect(
            area.left() + 9.,
            area.top() + 9.,
            card_w - 18.,
            text_y - area.top() - if compact { 29. } else { 37. },
        );
        mode_previews::draw(ui, inner, i);
        let start = pos2(area.left() + pad, text_y);
        let ink = if active { c.accent } else { c.text };
        pict(ui, start + vec2(10., 0.), icon, ink);
        label(
            ui,
            start + vec2(28., 0.),
            LEFT,
            title,
            bold(if compact { 15. } else { 17. }),
            ink,
        );
        label(
            ui,
            start + vec2(0., if compact { 23. } else { 27. }),
            LEFT,
            subtitle,
            reg(13.),
            c.label,
        );
        focus_ring(ui, &hit);
        let key = if i == 1 { String::new() } else { a.key_hint(0) };
        let name = if i == 1 {
            "打开自由窗"
        } else {
            "框选阅读"
        };
        let mut caption = name.to_owned();
        if !key.is_empty() {
            let full = format!("{name}    {key}");
            if ui
                .painter()
                .layout_no_wrap(full.clone(), reg(14.), ink)
                .size()
                .x
                < action.width() - 18.
            {
                caption = full;
            }
        }
        if btn(
            ui,
            action,
            ("home-mode", i),
            "",
            &caption,
            if active { Kind::Main } else { Kind::Plain },
        )
        .clicked()
            || hit.clicked()
        {
            a.reclaim_reader();
            if i == 1 {
                pocket::enter(a);
            } else {
                a.home = true;
                a.capture(false);
            }
            return;
        }
    }
    let y = stage.bottom() + below;
    label(ui, pos2(x, y + 17.), LEFT, "当前阅读", bold(16.), c.text);
    if a.live_home.is_some()
        && btn(
            ui,
            rect(stage.right() - 232., y, 114., 34.),
            "back-to-reader",
            "play",
            "返回阅读",
            Kind::Tint,
        )
        .clicked()
    {
        a.return_to_target();
        return;
    }
    if btn(
        ui,
        rect(stage.right() - 107., y, 107., 34.),
        "import-book",
        "plus",
        "导入书籍",
        Kind::Plain,
    )
    .clicked()
    {
        a.reclaim_reader();
        a.import()
    }
    let b = rect(x, y + 42., w, 89.);
    let read = ui
        .interact(b, ui.id().with("current-book"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    ui.painter().rect(
        b,
        10,
        if read.hovered() { c.base } else { c.paper },
        Stroke::new(1., c.border),
        StrokeKind::Inside,
    );
    let cover = rect(x + 14., b.top() + 12., 45., 65.);
    panels::cover(ui, cover, panels::cover_id(a.book_key.as_deref()));
    let col = x + 75.;
    let (offset, total) = a
        .live_home
        .unwrap_or((a.reader.offset, a.reader.text.len()));
    let percent = offset as f32 / total.max(1) as f32;
    let chapter = a
        .chapters
        .iter()
        .rev()
        .find(|(at, _)| *at <= offset)
        .map_or("正文", |(_, s)| s.as_str());
    clip_text(
        ui,
        rect(col, b.top() + 12., w - 223., 24.),
        &a.title,
        bold(15.),
        c.text,
    );
    clip_text(
        ui,
        rect(col, b.top() + 40., w - 252., 23.),
        chapter,
        reg(12.5),
        c.muted,
    );
    let track = rect(col, b.bottom() - 17., w - 229., 4.);
    ui.painter().rect_filled(track, 2, c.border);
    ui.painter().rect_filled(
        rect(col, track.top(), track.width() * percent, 4.),
        2,
        c.solid,
    );
    label(
        ui,
        pos2(b.right() - 119., track.center().y),
        LEFT,
        format!("{:.1}%", 100. * percent),
        reg(12.),
        c.label,
    );
    pict(ui, pos2(b.right() - 25., b.center().y), "next", c.label);
    focus_ring(ui, &read);
    if read.on_hover_text("打开正文，选择起点").clicked() {
        a.reclaim_reader();
        screens::go(a, Dialog::Library)
    }
}

pub(super) fn draw(a: &mut Editor, ui: &mut Ui, r: Rect) {
    let side = if r.width() >= 1140. { 154. } else { 74. };
    navigation(a, ui, rect(r.left(), r.top(), side, r.height()));
    if a.live_home.is_none() && a.hidden() {
        return;
    }
    let main = rect(r.left() + side, r.top(), r.width() - side, r.height());
    let is_home =
        matches!(a.dialog, Dialog::None | Dialog::Book) && (a.home || a.doc.source.width() == 0);
    let editing = matches!(a.dialog, Dialog::None | Dialog::Book) && !is_home;
    let gap = if editing { 2. } else { window_frame::SPACE };
    let rest = rect(
        main.left(),
        main.top() + gap,
        main.width(),
        main.height() - gap,
    );
    if a.dialog == Dialog::About {
        welcome::about(a, ui, main);
    } else if is_home {
        home(a, ui, rest);
    } else {
        page(a, ui, rest);
    }
    if matches!(a.dialog, Dialog::None)
        && (!a.keys.failed().is_empty() || a.warning && !a.view.choosing_regions())
    {
        let failed = !a.keys.failed().is_empty();
        let msg = if a.keys.failed().contains(&Action::Boss) {
            format!("隐藏键 {} 已被占用   更换", a.config.shortcuts[10])
        } else if failed {
            "快捷键被占用   更换".into()
        } else {
            a.message.clone()
        };
        let b = Rect::from_center_size(
            pos2(
                main.center().x,
                if is_home {
                    main.bottom() - 21.
                } else {
                    main.bottom() - BOOK - 70.
                },
            ),
            vec2((main.width() - 60.).min(338.), 32.),
        );
        let hit = ui
            .interact(b, ui.id().with("warning"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        ui.painter().rect_filled(b, 7, palette().base);
        clip_text(
            ui,
            b.shrink2(vec2(13., 0.)),
            &msg,
            reg(12.5),
            palette().caution,
        );
        if hit.clicked() {
            if failed {
                a.view.settings_tab = 2;
                screens::go(a, Dialog::Settings)
            } else {
                a.warning = false
            }
        }
    }
}
