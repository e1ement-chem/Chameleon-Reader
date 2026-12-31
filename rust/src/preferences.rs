// All key capture is restricted to the focused preferences page. Input
// outside the application continues to use the registered Windows chords.
fn key_press(key: Key, m: Modifiers) -> String {
    let mut chord = String::new();
    if m.ctrl {
        chord.push_str("Ctrl+")
    }
    if m.alt {
        chord.push_str("Alt+")
    }
    if m.shift {
        chord.push_str("Shift+")
    }
    chord.push_str(key.name());
    chord
}
pub(super) fn detect_shortcut(a: &mut Editor, ctx: &Context) -> bool {
    if a.dialog != Dialog::Settings {
        return false;
    }
    if let Some(i) = a.view.manual_key
        && ctx.input(|i| !i.focused || i.key_pressed(Key::Escape))
    {
        a.draft.shortcuts[i].clone_from(&a.config.shortcuts[i]);
        a.view.manual_key = None;
        return true;
    }
    let Some(i) = a.view.record_key else {
        return false;
    };
    if !ctx.input(|i| i.focused) {
        a.view.record_key = None;
        return true;
    }
    if let Some((key, m)) = ctx.input(|events| {
        events.events.iter().find_map(|e| {
            if let Event::Key {
                key,
                physical_key,
                pressed: true,
                modifiers,
                repeat: false,
            } = e
            {
                Some((physical_key.unwrap_or(*key), *modifiers))
            } else {
                None
            }
        })
    }) {
        if key == Key::Escape {
            a.view.record_key = None;
            return true;
        }
        let chord = if matches!(key, Key::Backspace | Key::Delete) && m.is_none() {
            String::new()
        } else {
            key_press(key, m)
        };
        if chameleon::desktop::valid_key(&chord) {
            let mut proposed = a.draft.shortcuts.clone();
            proposed[i].clone_from(&chord);
            if let Some(other) = proposed.iter().enumerate().find_map(|(j, other)| {
                (j != i && chameleon::desktop::duplicate_keys(&[other.clone(), chord.clone()]))
                    .then_some(j)
            }) {
                a.notify(
                    format!(
                        "这个组合已用于「{}」，请换一组",
                        Action::KEYS[other].label()
                    ),
                    true,
                );
            } else {
                a.draft.shortcuts = proposed;
                a.view.record_key = None;
                a.toast = None;
            }
        } else {
            a.notify("请同时按住 Ctrl、Alt 或 Shift，也可以单用功能键", true)
        }
    }
    true
}

fn option_row(ui: &mut Ui, on: &mut bool, name: &str) -> Response {
    let c = palette();
    let (r, mut hit) = ui.allocate_exact_size(vec2(ui.available_width(), 42.), Sense::click());
    if ui.is_enabled() {
        hit = hit.on_hover_cursor(CursorIcon::PointingHand);
        if hit.clicked() {
            *on = !*on;
            hit.mark_changed();
        }
        if hit.hovered() {
            ui.painter().rect_filled(r, 7, c.base);
        }
    }
    hit.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), *on, name));
    let track = rect(r.right() - 45., r.center().y - 10., 36., 20.);
    let t = ui
        .ctx()
        .animate_bool_with_time(hit.id.with("switch"), *on, 0.12);
    let fill = if ui.is_enabled() { t } else { 0.45 * t };
    let tint =
        Color32::from(egui::Rgba::from(c.off) * (1. - fill) + egui::Rgba::from(c.solid) * fill);
    ui.painter().rect_filled(track, 10, tint);
    ui.painter().circle_filled(
        track.left_center() + vec2(10. + t * 16., 0.),
        7.6,
        if *on && c.dark {
            c.on_solid
        } else {
            Color32::WHITE
        },
    );
    clip_text(
        ui,
        rect(r.left() + 8., r.top(), r.width() - 64., 42.),
        name,
        reg(14.),
        if ui.is_enabled() { c.text } else { c.muted },
    );
    focus_ring(ui, &hit);
    if hit.gained_focus() {
        hit.scroll_to_me(None);
    }
    hit
}

// A control group has one tab stop. Arrow keys move inside the group,
// without also changing the item that follows it in the focus chain.
fn group_keys(ui: &Ui, focus: &Response, index: usize, n: usize, vertical: bool) -> Option<usize> {
    if !focus.has_focus() {
        return None;
    }
    ui.memory_mut(|m| {
        m.set_focus_lock_filter(
            focus.id,
            EventFilter {
                horizontal_arrows: !vertical,
                vertical_arrows: vertical,
                ..Default::default()
            },
        )
    });
    let (prev, next) = if vertical {
        (Key::ArrowUp, Key::ArrowDown)
    } else {
        (Key::ArrowLeft, Key::ArrowRight)
    };
    ui.input(|i| {
        if i.key_pressed(Key::Home) {
            Some(0)
        } else if i.key_pressed(Key::End) {
            Some(n - 1)
        } else if i.key_pressed(prev) {
            Some((index + n - 1) % n)
        } else if i.key_pressed(next) {
            Some((index + 1) % n)
        } else if i.key_pressed(Key::Enter) || i.key_pressed(Key::Space) {
            Some(index)
        } else {
            None
        }
    })
}

pub(super) fn segments<T: Copy + Eq>(ui: &mut Ui, id: &str, choice: &mut T, items: &[(T, &str)]) {
    let c = palette();
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.), Sense::hover());
    ui.painter().rect_filled(r, 8, c.sidebar);
    let n = items.len();
    let w = (r.width() - 6.) / n as f32;
    let area = |i: usize| rect(r.left() + 3. + i as f32 * w, r.top() + 3., w, 30.);
    let mut index = items
        .iter()
        .position(|(v, _)| *v == *choice)
        .unwrap_or_default();
    let group = ui.id().with(("picker", id));
    let focus = ui.interact(area(index), group, Sense::focusable_noninteractive());
    if let Some(next) = group_keys(ui, &focus, index, n, false) {
        index = next;
        *choice = items[next].0;
        ui.ctx().request_repaint();
    }
    if focus.gained_focus() {
        focus.scroll_to_me(None);
    }
    for (i, &(value, name)) in items.iter().enumerate() {
        let b = area(i);
        let hit = ui.interact(b, group.with(i), Sense::CLICK);
        hit.widget_info(|| {
            WidgetInfo::selected(
                WidgetType::RadioButton,
                ui.is_enabled(),
                value == *choice,
                name,
            )
        });
        if hit.clicked() {
            *choice = value;
            index = i;
            ui.ctx().request_repaint();
        }
        if i == index {
            ui.painter().rect_filled(b, 6, c.paper);
            if focus.has_focus() {
                ui.painter().rect_stroke(
                    b.shrink(1.),
                    6,
                    Stroke::new(1., c.accent),
                    StrokeKind::Inside,
                );
            }
        } else if hit.hovered() {
            ui.painter().rect_filled(b, 6, c.hover);
        }
        let fg = if i == index && ui.is_enabled() {
            c.emphasis
        } else {
            c.label
        };
        let size = if w < 62. { 12. } else { 13. };
        let font = if i == index { bold(size) } else { reg(size) };
        let pos = b.center();
        ui.painter()
            .with_clip_rect(ui.clip_rect().intersect(b))
            .text(pos, MID, name, font, fg);
        if ui.is_enabled() {
            hit.on_hover_cursor(CursorIcon::PointingHand);
        }
    }
}

fn group_name(ui: &mut Ui, title: &str) {
    ui.add_space(12.);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 31.), Sense::hover());
    label(
        ui,
        r.left_center() + vec2(8., 0.),
        LEFT,
        title,
        bold(13.),
        palette().muted,
    );
}

// Leave short value controls at their natural width. Wide choices wrap as
// an entire row under the label if there is no room at the current DPI.
fn control(ui: &mut Ui, title: &str, width: f32, f: impl FnOnce(&mut Ui)) {
    let available = ui.available_width();
    let stacked = available < width.min(268.) + 132.;
    let h = if stacked { 71. } else { 46. };
    let (r, _) = ui.allocate_exact_size(vec2(available, h), Sense::hover());
    let w = if stacked {
        available - 16.
    } else {
        width.min(available - 134.)
    };
    let slot = rect(
        r.right() - 8. - w,
        if stacked {
            r.top() + 29.
        } else {
            r.center().y - 18.
        },
        w,
        36.,
    );
    let caption = rect(
        r.left() + 8.,
        r.top(),
        if stacked {
            r.width() - 16.
        } else {
            slot.left() - r.left() - 20.
        },
        if stacked { 29. } else { h },
    );
    clip_text(ui, caption, title, reg(14.), palette().text);
    let mut child = sub_ui(ui, slot, title);
    child.spacing_mut().item_spacing = vec2(6., 0.);
    child.spacing_mut().interact_size.y = 32.;
    f(&mut child)
}
fn chord_row(
    ui: &mut Ui,
    i: usize,
    conflict: bool,
    s: &mut String,
    record: &mut Option<usize>,
    manual: &mut Option<usize>,
) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.), Sense::hover());
    let y = r.center().y;
    let left_len = (r.width() - 288.).max((r.width() * 0.42).clamp(96., 170.));
    let edit = rect(
        r.left() + left_len,
        y - 16.,
        r.width() - left_len - 35.,
        32.,
    );
    let current = *record == Some(i);
    let action = Action::KEYS[i];
    clip_text(
        ui,
        rect(r.left() + 8., r.top(), left_len - 16., 44.),
        match action {Action::Previous=>"向上滚动", Action::Next=>"向下滚动", _=>action.label()},
        reg(13.5),
        palette().text,
    );
    if *manual == Some(i) {
        let e = ui.put(
            edit,
            TextEdit::singleline(s)
                .hint_text("输入组合键")
                .margin(Margin::symmetric(8, 6)),
        );
        if e.lost_focus() || e.clicked_elsewhere() || !ui.is_rect_visible(edit) {
            *manual = None
        } else if !e.has_focus() {
            e.request_focus();
            e.scroll_to_me(None);
        }
    } else {
        let res = ui
            .interact(edit, Id::new(("chameleon-key", i)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        if res.gained_focus() {
            res.scroll_to_me(None)
        }
        let color = if current {
            palette().accent
        } else if conflict || !chameleon::desktop::valid_key(s) {
            palette().caution
        } else if s.is_empty() {
            palette().muted
        } else {
            palette().label
        };
        ui.painter().rect(
            edit,
            6,
            if current || res.hovered() {
                palette().tint
            } else {
                palette().base
            },
            Stroke::new(
                1.,
                if current {
                    palette().accent
                } else if conflict {
                    palette().caution
                } else {
                    Color32::TRANSPARENT
                },
            ),
            StrokeKind::Inside,
        );
        let caption = if current {
            "请按组合键".to_owned()
        } else if s.is_empty() {
            "未设置".into()
        } else {
            s.replace('+', " + ")
        };
        clip_text(ui, edit.shrink2(vec2(12., 1.)), &caption, reg(12.8), color);
        if res.clicked() {
            *record = if current { None } else { Some(i) };
            *manual = None;
        } else if res.secondary_clicked() {
            *manual = Some(i);
            *record = None
        } else if current && (res.clicked_elsewhere() || !ui.is_rect_visible(edit)) {
            *record = None;
        }
        focus_ring(ui, &res);
        res.on_hover_text(format!(
            "{}    {caption}\n单击录入，右键输入",
            action.label()
        ));
    }
    if !s.is_empty()
        && btn(
            ui,
            rect(r.right() - 32., y - 16., 32., 32.),
            ("unmap", i),
            "close",
            "",
            Kind::Flat,
        )
        .on_hover_text("停用这组快捷键")
        .clicked()
    {
        s.clear();
        *record = None;
        *manual = None
    }
}

const SETTINGS_SECTIONS: [(&str, &str); 4] = [
    ("常用", "settings"),
    ("翻页", "book"),
    ("快捷键", "panel"),
    ("高级", "canvas"),
];
#[derive(Clone, Copy)]
struct SettingsPosition {
    pass: u64,
    active: usize,
    starts: [f32; 4],
    offset: f32,
}
fn active_section(starts: [f32; 4], offset: f32, viewport: f32) -> usize {
    let threshold = offset + (viewport * 0.14).clamp(22., 78.);
    starts
        .partition_point(|top| *top <= threshold)
        .saturating_sub(1)
}
fn settings_page(
    ui: &mut Ui,
    selected: usize,
    mut section: impl FnMut(&mut Ui, usize),
) -> (usize, Rect) {
    use egui::scroll_area::ScrollBarVisibility;
    let c = palette();
    let full = ui.max_rect().intersect(ui.clip_rect());
    let width = full.width().min(1040.);
    let x = full.center().x - width / 2.;
    let compact = width < 642.;
    let menu = if compact {
        78.
    } else {
        (width * 0.162).clamp(110., 154.)
    };
    let gap = if compact { 12. } else { 25. };
    let row = ((full.height() - 90.) / 4.).clamp(24., 48.);
    let nav_item = |i: usize| rect(x, full.top() + 3. + row * i as f32, menu, row - 4.);
    let value_id = ui.id().with("preferences-position");
    let previous = ui
        .ctx()
        .data_mut(|d| d.get_temp::<SettingsPosition>(value_id));
    let pass = ui.ctx().cumulative_pass_nr();
    let selected = selected.min(SETTINGS_SECTIONS.len() - 1);
    let mut jump = previous
        .is_none_or(|p| p.active != selected || pass > p.pass + 1)
        .then_some(selected);
    let nav = ui.interact(
        nav_item(selected),
        ui.id().with("preferences-nav"),
        Sense::focusable_noninteractive(),
    );
    if let Some(index) = group_keys(ui, &nav, selected, 4, true) {
        jump = Some(index);
    }
    let hits = std::array::from_fn::<_, 4, _>(|i| {
        let hit = ui
            .interact(nav_item(i), Id::new(("settings-anchor", i)), Sense::CLICK)
            .on_hover_cursor(CursorIcon::PointingHand);
        hit.widget_info(|| {
            WidgetInfo::selected(
                WidgetType::SelectableLabel,
                true,
                i == selected,
                SETTINGS_SECTIONS[i].0,
            )
        });
        if hit.clicked() {
            jump = Some(i);
        }
        hit
    });
    let right = rect(
        x + menu + gap,
        full.top(),
        width - menu - gap,
        full.height(),
    );
    let mut panel = sub_ui(ui, right, "settings-scroll-panel");
    let style = &mut panel.spacing_mut().scroll;
    style.floating_width = 4.;
    style.bar_width = 10.;
    style.dormant_handle_opacity = 0.18;
    style.active_handle_opacity = 0.35;
    style.interact_handle_opacity = 0.7;
    let mut scroll = ScrollArea::vertical()
        .id_salt("settings-content")
        .scroll_bar_visibility(ScrollBarVisibility::AlwaysVisible)
        .auto_shrink([false, false])
        .drag_to_scroll(false)
        .animated(false);
    if let Some(last) = previous {
        if let Some(index) = jump {
            scroll = scroll.vertical_scroll_offset(last.starts[index]);
        } else if nav.has_focus() || !ui.ctx().wants_keyboard_input() {
            let movement = ui.input(|i| {
                if i.key_pressed(Key::PageUp) {
                    -1.
                } else if i.key_pressed(Key::PageDown) {
                    1.
                } else {
                    0.
                }
            });
            if movement != 0. {
                scroll = scroll.vertical_scroll_offset(
                    (last.offset + movement * right.height() * 0.87).max(0.),
                );
            }
        }
    }
    let rendered = scroll.show(&mut panel, |ui| {
        ui.set_width((ui.available_width() - 15.).max(1.));
        ui.spacing_mut().item_spacing.y = 0.;
        let origin = ui.cursor().top();
        let mut starts = [0.; 4];
        for (i, (name, _)) in SETTINGS_SECTIONS.iter().enumerate() {
            if i > 0 {
                ui.add_space(23.);
                rule(
                    ui,
                    ui.cursor().left() + 8.,
                    ui.cursor().top(),
                    ui.available_width() - 16.,
                );
                ui.add_space(17.);
            }
            starts[i] = ui.cursor().top() - origin;
            let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 46.), Sense::hover());
            label(
                ui,
                head.left_center() + vec2(8., 0.),
                LEFT,
                name,
                bold(18.),
                c.text,
            );
            ui.push_id(("preferences-group", i), |ui| {
                ui.set_width(ui.available_width());
                section(ui, i);
            });
        }
        ui.add_space(16.);
        // Allow the last heading to reach the top even on a tall display.
        ui.expand_to_include_rect(rect(
            ui.cursor().left(),
            origin + starts[3],
            1.,
            right.height(),
        ));
        starts
    });
    let mut state = rendered.state;
    let starts = rendered.inner;
    let viewport = rendered.inner_rect.height();
    let max = (rendered.content_size.y - viewport).max(0.);
    // Preserve a deliberate section jump if resizing or expanding an
    // earlier group reflows content above the current heading.
    if jump.is_none()
        && let Some(last) = previous
        && (last.offset - last.starts[selected]).abs() < 1.
        && (last.offset - state.offset.y).abs() < 1.
        && (last.starts[selected] - starts[selected]).abs() >= 1.
    {
        jump = Some(selected);
    }
    if let Some(i) = jump {
        let target = starts[i].min(max);
        // Heights depend on controls such as expanded hotkeys. On first
        // show, lay out once and repaint at the measured offset before
        // presenting, even when entering directly from a conflict warning.
        if (state.offset.y - target).abs() > 0.5 {
            state.offset.y = target;
            state.store(ui.ctx(), rendered.id);
            ui.ctx()
                .request_discard("position settings at selected section");
        }
    }
    for (available, y, sign) in [
        (state.offset.y, right.top(), 1.),
        (max - state.offset.y, right.bottom(), -1.),
    ] {
        if available > 1. {
            for i in 0..12 {
                let fade = 1. - i as f32 / 12.;
                ui.painter().hline(
                    right.left()..=right.right() - 13.,
                    y + sign * (i as f32 + 0.5),
                    Stroke::new(1., c.paper.gamma_multiply(fade)),
                );
            }
        }
    }
    let active = active_section(starts, state.offset.y, viewport);
    for (i, hit) in hits.iter().enumerate() {
        let (name, icon) = SETTINGS_SECTIONS[i];
        let r = hit.rect;
        let current = active == i;
        if current || hit.hovered() {
            ui.painter()
                .rect_filled(r, 8, if current { c.tint } else { c.hover });
        }
        let color = if current { c.emphasis } else { c.label };
        let font = if current { bold(14.) } else { reg(14.) };
        if compact {
            label(ui, r.center(), MID, name, font, color);
        } else {
            pict(ui, r.left_center() + vec2(22., 0.), icon, color);
            label(ui, r.left_center() + vec2(42., 0.), LEFT, name, font, color);
        }
        if nav.has_focus() && current {
            ui.painter().rect_stroke(
                r.shrink(1.),
                7,
                Stroke::new(1.5, c.accent),
                StrokeKind::Inside,
            );
        }
    }
    ui.ctx().data_mut(|d| {
        d.insert_temp(
            value_id,
            SettingsPosition {
                pass,
                active,
                starts,
                offset: state.offset.y,
            },
        )
    });
    let controls = rect(
        x,
        full.top() + 4. * row + 7.,
        menu,
        full.height() - 4. * row - 7.,
    );
    (active, controls)
}

fn detail(ui: &mut Ui, text: &str, color: Color32) {
    Frame::new()
        .inner_margin(Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(text).font(reg(12.5)).color(color));
        });
}

fn toggle_tools(cfg: &mut Settings, mode: usize) {
    cfg.toolbar = mode != 3;
    cfg.reading.toolbar_on_hover = mode == 0;
    cfg.reading.toolbar_pinned = mode == 1;
}
fn tools_mode(cfg: &Settings) -> usize {
    if !cfg.toolbar {
        3
    } else if cfg.reading.toolbar_pinned {
        1
    } else if cfg.reading.toolbar_on_hover {
        0
    } else {
        2
    }
}

fn common_preferences(a: &mut Editor, ui: &mut Ui) -> bool {
    use crate::app::Theme;
    use chameleon::desktop::{self, privacy};
    use privacy::probe::ResultState;
    let c = palette();
    let cfg = &mut a.draft;
    let mut run_check = false;
    let mut hide_taskbar = !cfg.show_taskbar;
    let mut hide_tray = !cfg.show_tray;
    option_row(ui,&mut hide_taskbar,"隐藏任务栏图标");
    option_row(ui,&mut hide_tray,"隐藏托盘图标");
    cfg.show_taskbar = !hide_taskbar;
    cfg.show_tray = !hide_tray;
    if hide_taskbar && hide_tray {
        let tip=if cfg.shortcuts[13].is_empty()||a.view.unavailable_keys.contains(&Action::Home){
            "再次运行变色龙即可唤回".to_owned()
        }else{
            format!("按 {} 唤回主页",cfg.shortcuts[13])
        };
        detail(ui,&tip,c.muted);
    }
    control(ui,"点击关闭按钮",252.,|ui|{
        segments(ui,"close-to-tray",&mut cfg.close_to_tray,&[(true,"最小化到托盘"),(false,"退出程序")]);
    });
    control(ui, "外观", 288., |ui| {
        segments(
            ui,
            "theme",
            &mut cfg.theme,
            &[
                (Theme::System, "跟随系统"),
                (Theme::Light, "浅色"),
                (Theme::Dark, "深色"),
            ],
        );
    });
    control(ui, "阅读工具栏", 348., |ui| {
        let mut mode = tools_mode(cfg);
        segments(
            ui,
            "toolbar-mode",
            &mut mode,
            &[(0, "自动隐藏"), (1, "固定"), (2, "按住 Alt"), (3, "关闭")],
        );
        if mode != tools_mode(cfg) {
            toggle_tools(cfg, mode);
        }
    });
    option_row(ui, &mut cfg.review_first, "框选后先调整").on_hover_text("识别完成后打开工作台");
    option_row(ui, &mut cfg.restore_direct, "恢复场景后直接阅读");
    option_row(ui, &mut cfg.remember, "记住书架与进度");
    option_row(ui, &mut cfg.hover_only, "移开鼠标隐藏正文");
    if cfg.hover_only {
        control(ui, "移入后等待", 106., |ui| {
            ui.add_sized(
                [ui.available_width(), 32.],
                DragValue::new(&mut cfg.reading.hover_delay_ms)
                    .range(0..=1500)
                    .speed(10.)
                    .suffix(" 毫秒"),
            );
        })
    }
    group_name(ui, "窗口与分享");
    option_row(ui, &mut cfg.track, "跟随窗口，切走时隐藏");
    option_row(ui, &mut cfg.protect_capture, "从截图和录屏中排除")
        .on_hover_text("仅对兼容的采集方式有效");
    let supported = privacy::supported();
    if !cfg.protect_capture {
        detail(ui, "截图或共享可能包含阅读内容", c.caution);
    } else if !supported {
        detail(ui, "此系统不支持排除窗口，共享前请先隐藏", c.caution);
    } else if a.config.protect_capture {
        let (main, overlay, partial) = privacy::state();
        let state = if overlay == privacy::CaptureState::Pending {
            main
        } else {
            overlay
        };
        let message = if partial {
            "部分窗口未能应用保护"
        } else {
            state.label()
        };
        let tint = if state.applied() && !partial {
            c.accent
        } else {
            c.caution
        };
        ui.horizontal_wrapped(|ui| {
            ui.add_space(8.);
            ui.label(RichText::new(message).font(reg(12.5)).color(tint))
                .on_hover_text(format!(
                    "主窗口  {}\n阅读框  {}",
                    main.label(),
                    overlay.label()
                ));
            if ui
                .add_enabled(
                    a.capture_test != Some(ResultState::Running),
                    Button::new("本机自检").frame(false),
                )
                .on_hover_text("只检查本机测试色块，实际共享请在接收端核验")
                .clicked()
            {
                run_check = true
            }
        });
        if let Some(result) = a.capture_test {
            let color = match result {
                ResultState::Excluded => c.accent,
                ResultState::Running => c.label,
                _ => c.caution,
            };
            detail(ui, result.message(), color)
        }
    }
    let watch = cfg.track;
    ui.add_enabled_ui(watch, |ui| {
        option_row(ui, &mut cfg.reading.watch_region, "跟随页面滚动")
            .on_hover_text("框内滚轮默认翻书。关闭「滚轮翻页」后可直接滚动原页面。");
    });
    if !watch {
        detail(ui, "请先开启跟随窗口", c.muted);
    } else if cfg.reading.watch_region && desktop::motion_unavailable() {
        detail(ui, "暂时无法读取底图，请手动重吸附", c.caution);
    }
    run_check
}

fn turn_preferences(cfg: &mut Settings, ui: &mut Ui) {
    use chameleon::desktop;
    control(ui, "翻页方式", 288., |ui| {
        turn_mode(ui, &mut cfg.reading)
    });
    option_row(ui, &mut cfg.paragraphs, "保留段落换行");
    option_row(ui, &mut cfg.reading.wheel, "滚轮翻页")
        .on_hover_text("按住 Ctrl 滚动仍可缩放原页面");
    ui.add_enabled_ui(cfg.reading.wheel, |ui| {
        option_row(ui, &mut cfg.reading.reverse_wheel, "反转滚轮方向");
        control(ui, "每次滚动", 288., |ui| {
            segments(
                ui,
                "wheel-step",
                &mut cfg.reading.wheel_threshold,
                &[(60, "半格"), (120, "一格"), (240, "两格"), (360, "三格")],
            );
        });
    });
    if cfg.reading.wheel && desktop::wheel_unavailable() {
        detail(ui, "系统未允许滚轮监听，可用工具栏翻页", palette().caution);
    }
}

fn shortcuts_preferences(a: &mut Editor, ui: &mut Ui) {
    use chameleon::desktop;
    let c = palette();
    let cfg = &mut a.draft;
    if !a.view.unavailable_keys.is_empty() {
        let busy = a
            .view
            .unavailable_keys
            .iter()
            .map(|k| k.label())
            .collect::<Vec<_>>()
            .join("、");
        detail(ui, &format!("{busy} 的快捷键已被占用"), c.caution);
    }
    let add = |ui: &mut Ui, i: usize, cfg: &mut Settings, view: &mut Canvas| {
        let conflict = view.unavailable_keys.contains(&Action::KEYS[i])
            && cfg.shortcuts[i] == a.config.shortcuts[i];
        chord_row(
            ui,
            i,
            conflict,
            &mut cfg.shortcuts[i],
            &mut view.record_key,
            &mut view.manual_key,
        );
    };
    for i in [10usize, 13, 0, 2, 3, 8, 6, 7] {
        add(ui, i, cfg, &mut a.view)
    }
    option_row(ui, &mut cfg.double_ctrl, "双击 Ctrl 隐藏或恢复")
        .on_hover_text("只判断 Ctrl 状态，不记录键入内容");
    if a.view.record_key.is_some() {
        detail(ui, "Esc 取消，退格键清空", c.muted);
    } else if a.view.manual_key.is_none() && desktop::duplicate_keys(&cfg.shortcuts) {
        detail(ui, "快捷键重复", c.caution);
    } else if a.view.manual_key.is_none() && cfg.shortcuts.iter().any(|s| !desktop::valid_key(s)) {
        detail(ui, "快捷键格式有误", c.caution);
    }
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.), Sense::hover());
    if btn(
        ui,
        rect(r.left(), r.top() + 4., 134., 36.),
        "more-keys",
        "",
        if a.view.more_keys {
            "收起其他快捷键"
        } else {
            "其他全局快捷键"
        },
        Kind::Flat,
    )
    .clicked()
    {
        a.view.more_keys = !a.view.more_keys;
        a.view.record_key = None;
        a.view.manual_key = None;
    }
    if btn(
        ui,
        rect(r.right() - 102., r.top() + 4., 102., 36.),
        "reset-keys",
        "",
        "恢复默认",
        Kind::Flat,
    )
    .on_hover_text("恢复默认快捷键")
    .clicked()
    {
        cfg.shortcuts = Settings::default().shortcuts;
        a.view.record_key = None;
        a.view.manual_key = None;
    }
    if a.view.more_keys {
        for i in [5usize, 9, 12, 11, 4, 1] {
            add(ui, i, cfg, &mut a.view);
        }
    }

}

fn advanced_preferences(cfg: &mut Settings, ui: &mut Ui) {
    let c = palette();
    group_name(ui, "框选与识别");
    option_row(ui, &mut cfg.snap, "智能吸附");
    option_row(ui, &mut cfg.deep, "扩大字体搜索范围").on_hover_text("搜索更多字体会增加识别时间");
    option_row(ui, &mut cfg.remember_styles, "记忆常用字形");
    let info = chameleon::analysis::style_memory::stats();
    ui.horizontal_wrapped(|ui| {
        ui.add_space(8.);
        ui.label(
            RichText::new(format!(
                "已记录 {} / {} 种字形",
                info.entries, info.capacity
            ))
            .font(reg(12.5))
            .color(c.muted),
        )
        .on_hover_text("记录不含文字或截图");
        if ui
            .add_enabled(
                info.entries > 0 || info.bytes > 0,
                Button::new("清空记录").frame(false),
            )
            .clicked()
            && let Err(error) = chameleon::analysis::style_memory::clear()
        {
            ui.colored_label(c.caution, error.to_string());
        }
    });
    if let Some(e) = info.last_error {
        detail(ui, &e, c.caution);
    }
}

pub(super) fn preferences(a: &mut Editor, ui: &mut Ui) {
    let mut run_check = false;
    let (active, controls) = settings_page(ui, a.view.settings_tab, |ui, index| match index {
        0 => run_check = common_preferences(a, ui),
        1 => turn_preferences(&mut a.draft, ui),
        2 => shortcuts_preferences(a, ui),
        _ => advanced_preferences(&mut a.draft, ui),
    });
    a.view.settings_tab = active;
    let button_y = controls.bottom() - 40.;
    if let Some(started) = a.settings_saved_at {
        let duration = std::time::Duration::from_secs(2);
        let elapsed = started.elapsed();
        if elapsed < duration && (!a.return_to_reading || controls.top() + 27. < button_y) {
            let origin = controls.center_top() + vec2(0., 14.);
            pict(ui, origin - vec2(24., 0.), "check", palette().accent);
            label(
                ui,
                origin + vec2(9., 0.),
                MID,
                "已保存",
                reg(12.5),
                palette().accent,
            );
            ui.ctx().request_repaint_after(duration - elapsed);
        }
    }
    if a.return_to_reading
        && controls.height() >= 40.
        && btn(
            ui,
            rect(controls.left(), button_y, controls.width(), 36.),
            "prefs-return",
            if controls.width() >= 108. { "play" } else { "" },
            "返回阅读",
            Kind::Main,
        )
        .clicked()
    {
        a.close_settings(true);
        return;
    }
    if run_check {
        a.check_capture();
    }
    a.update_shortcut_capture();
}

#[cfg(test)]
mod settings_tests {
    use super::*;

    fn context() -> Context {
        let ctx = Context::default();
        let mut fonts = FontDefinitions::default();
        fonts.families.insert(
            FontFamily::Name("strong".into()),
            fonts.families[&FontFamily::Proportional].clone(),
        );
        ctx.set_fonts(fonts);
        ctx
    }

    fn key(key: Key) -> Vec<Event> {
        [true, false]
            .into_iter()
            .map(|pressed| Event::Key {
                key,
                physical_key: Some(key),
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            })
            .collect()
    }

    fn input(size: Vec2, events: Vec<Event>) -> RawInput {
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            events,
            ..Default::default()
        }
    }

    struct Fixture {
        ctx: Context,
        size: Vec2,
        active: usize,
    }
    impl Fixture {
        fn frame(&mut self, events: Vec<Event>) -> SettingsPosition {
            let mut output = None;
            let _ = self.ctx.run(input(self.size, events), |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    self.active = settings_page(ui, self.active, |pane, index| {
                        pane.add_space([320., 258., 482., 145.][index]);
                    })
                    .0;
                    let saved = ui.id().with("preferences-position");
                    output = ctx.data_mut(|d| d.get_temp::<SettingsPosition>(saved));
                });
            });
            output.unwrap()
        }
        fn click(&mut self, to: usize) -> SettingsPosition {
            let at = self
                .ctx
                .read_response(Id::new(("settings-anchor", to)))
                .unwrap()
                .rect
                .center();
            self.frame(vec![Event::PointerMoved(at)]);
            for pressed in [true, false] {
                self.frame(vec![Event::PointerButton {
                    pos: at,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }]);
            }
            self.frame(vec![])
        }
        fn wheel(&mut self, amount: f32) -> SettingsPosition {
            let pos = (self.size * 0.8).to_pos2();
            self.frame(vec![Event::PointerMoved(pos)]);
            self.frame(vec![Event::MouseWheel {
                unit: MouseWheelUnit::Point,
                delta: vec2(0., amount),
                modifiers: Modifiers::NONE,
            }]);
            for _ in 0..45 {
                self.frame(vec![]);
            }
            self.frame(vec![])
        }
    }

    #[test]
    fn first_entry_external_jump_and_last_heading_fit_all_viewports() {
        for size in [vec2(440., 270.), vec2(760., 427.), vec2(1310., 970.)] {
            let mut ui = Fixture {
                ctx: context(),
                size,
                active: 2,
            };
            let f = ui.frame(vec![]);
            assert_eq!(f.active, 2);
            assert!((f.offset - f.starts[2]).abs() <= 1.);
            for i in [3, 1, 0, 2, 0] {
                let f = ui.click(i);
                assert_eq!(
                    f.active, i,
                    "viewport {size:?}, starts {:?}, offset {}",
                    f.starts, f.offset
                );
                assert!((f.offset - f.starts[i]).abs() <= 1.);
            }
            ui.active = 2;
            let t = ui.frame(vec![]);
            assert_eq!(t.active, 2);
            assert!((t.offset - t.starts[2]).abs() <= 1.);
        }
    }

    #[test]
    fn wheel_drives_the_section_highlight_and_clamps_both_ends() {
        let mut view = Fixture {
            ctx: context(),
            size: vec2(760., 430.),
            active: 0,
        };
        assert_eq!(view.frame(vec![]).active, 0);
        let f = view.wheel(-450.);
        assert_eq!(f.active, 1);
        let g = view.wheel(-3000.);
        assert_eq!(g.active, 3);
        assert!(
            (g.offset - g.starts[3]).abs() < 1.,
            "offset {:?}, starts {:?}",
            g.offset,
            g.starts
        );
        let h = view.wheel(3000.);
        assert_eq!(h.active, 0);
        assert_eq!(h.offset, 0.);
    }

    #[test]
    fn one_tab_stop_controls_the_whole_navigation() {
        let mut view = Fixture {
            ctx: context(),
            size: vec2(760., 430.),
            active: 0,
        };
        view.frame(vec![]);
        view.frame(key(Key::Tab));
        view.frame(vec![]);
        assert_eq!(view.frame(key(Key::ArrowDown)).active, 1);
        assert_eq!(view.frame(key(Key::End)).active, 3);
        assert_eq!(view.frame(key(Key::ArrowDown)).active, 0);
        assert_eq!(view.frame(key(Key::ArrowUp)).active, 3);
        assert_eq!(view.frame(key(Key::Home)).active, 0);
    }

    #[test]
    fn options_and_segmented_controls_accept_keyboard_activation() {
        let ctx = context();
        let mut enabled = false;
        let mut mode = 0;
        let mut draw = |events: Vec<Event>, focus: Option<bool>| {
            let _ = ctx.run(input(vec2(460., 280.), events), |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    let toggle = option_row(ui, &mut enabled, "Switch");
                    if let Some(on) = focus {
                        let id = if on {
                            toggle.id
                        } else {
                            ui.id().with(("picker", "test"))
                        };
                        ctx.memory_mut(|m| m.request_focus(id));
                    }
                    segments(
                        ui,
                        "test",
                        &mut mode,
                        &[(0, "One"), (1, "Two"), (2, "Three")],
                    );
                });
            });
            (enabled, mode)
        };
        draw(vec![], Some(true));
        assert_eq!(draw(key(Key::Space), None), (true, 0));
        assert_eq!(draw(key(Key::Enter), None), (false, 0));
        draw(vec![], Some(false));
        draw(vec![], None);
        assert_eq!(draw(key(Key::ArrowRight), None), (false, 1));
        assert_eq!(draw(key(Key::End), None), (false, 2));
        assert_eq!(draw(key(Key::ArrowRight), None), (false, 0));
    }

    #[test]
    fn toolbar_modes_are_mutually_exclusive() {
        let mut cfg = Settings::default();
        for i in [1, 3, 2, 0] {
            toggle_tools(&mut cfg, i);
            assert_eq!(tools_mode(&cfg), i);
            assert_eq!(cfg.toolbar, i != 3);
            assert_eq!(cfg.reading.toolbar_on_hover, i == 0);
            assert_eq!(cfg.reading.toolbar_pinned, i == 1);
        }
    }

    fn real_frame(ctx: &Context, a: &mut Editor, events: Vec<Event>) -> FullOutput {
        ctx.run(input(vec2(764., 444.), events), |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                preferences(a, ui);
                if a.dialog == Dialog::Settings {
                    a.autosave_preferences(false);
                }
            });
        })
    }
    fn real_click(ctx: &Context, a: &mut Editor, at: Pos2) {
        real_frame(ctx, a, vec![Event::PointerMoved(at)]);
        for pressed in [true, false] {
            real_frame(
                ctx,
                a,
                vec![Event::PointerButton {
                    pos: at,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }],
            );
        }
    }
    #[test]
    fn live_preference_click_applies_and_persists_on_reopening() {
        let ctx = Context::default();
        let mut editor = Editor::construct(
            ctx.clone(),
            0,
            None,
            Settings {
                shortcuts: Default::default(),
                ..Settings::default()
            },
        )
        .unwrap();
        editor.wait_for_books_and_ocr();
        editor.settings();
        let shown = |screen: &FullOutput, caption: &str| {
            screen.shapes.iter().find_map(|item| {
                if let Shape::Text(text) = &item.shape
                    && text.galley.text() == caption
                {
                    let center = text.pos + text.galley.rect.center().to_vec2();
                    if item.clip_rect.contains(center) {
                        return Some(center);
                    }
                }
                None
            })
        };
        real_frame(&ctx, &mut editor, vec![]);
        let body = real_frame(&ctx, &mut editor, vec![]);
        let old = editor.config.review_first;
        real_click(&ctx, &mut editor, shown(&body, "框选后先调整").unwrap());
        assert_eq!(editor.config.review_first, !old);
        assert_eq!(editor.draft.review_first, !old);
        assert!(editor.settings_saved_at.is_some());
        let saved = real_frame(&ctx, &mut editor, vec![]);
        assert!(shown(&saved, "已保存").is_some());
        for (caption, mode) in [("固定", 1), ("按住 Alt", 2), ("关闭", 3), ("自动隐藏", 0)]
        {
            let frame = real_frame(&ctx, &mut editor, vec![]);
            real_click(&ctx, &mut editor, shown(&frame, caption).unwrap());
            assert_eq!(tools_mode(&editor.config), mode);
        }
        assert!(!editor.config.show_taskbar && editor.config.show_tray);
        for (label, expected) in [
            ("隐藏托盘图标",(false,false)),
            ("隐藏任务栏图标",(true,false)),
            ("隐藏托盘图标",(true,true)),
            ("隐藏任务栏图标",(false,true))
        ] {
            let layout=real_frame(&ctx,&mut editor,vec![]);
            real_click(&ctx,&mut editor,shown(&layout,label).unwrap());
            assert_eq!((editor.config.show_taskbar,editor.config.show_tray),expected);
        }
        let select = ctx
            .read_response(Id::new(("settings-anchor", 2usize)))
            .unwrap();
        real_click(&ctx, &mut editor, select.rect.center());
        real_frame(&ctx, &mut editor, vec![]);
        assert_eq!(editor.view.settings_tab, 2);
        let key_row = ctx
            .read_response(Id::new(("chameleon-key", 0usize)))
            .unwrap();
        assert!(key_row.rect.center().y > 0. && key_row.rect.center().y < 444.);
        editor.view.manual_key = Some(0);
        editor.draft.shortcuts[0] = "Ctrl+Incomplete".into();
        let _ = ctx.run(input(vec2(764., 444.), key(Key::Escape)), |ctx| {
            assert!(detect_shortcut(&mut editor, ctx));
        });
        assert!(editor.dialog == Dialog::Settings);
        assert!(editor.view.manual_key.is_none());
        assert_eq!(editor.draft.shortcuts, editor.config.shortcuts);
        editor.settings_done(true);
        editor.settings();
        assert_eq!(editor.draft.review_first, !old);
        editor.return_to_reading = true;
        let returned = real_frame(&ctx, &mut editor, vec![]);
        let back = shown(&returned, "返回阅读").unwrap();
        real_click(&ctx, &mut editor, back);
        assert!(editor.dialog == Dialog::None);
    }
}
