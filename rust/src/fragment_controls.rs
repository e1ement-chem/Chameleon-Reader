// Text and protection blocks get their own contextual controls. Styles are
// anchored in character space, icon or image protections in physical pixels.
fn fragment_controls(a: &mut Editor, ui: &mut Ui, r: Rect) -> f32 {
    let Some((start, end)) = a.view.range else {
        return 0.;
    };
    let Some(l) = a.doc.lines.get(a.index) else {
        return 0.;
    };
    let parts = chameleon::reader::display_spans(l, stage::row_for(a, a.index));
    let current = parts.iter().position(|s| s.start <= start && s.end > start);
    let run = current.and_then(|i| parts.get(i));
    let face = run.map_or_else(|| l.face(), |s| s.face.clone());
    let mut color = run.map_or(l.tune.color.unwrap_or(l.fit.foreground), |s| s.color);
    let mut size = face.size;
    let under = run.is_some_and(|s| s.underline);
    let bolded = face.weight >= 600;
    let mut font = face.family.clone();
    let visible = chameleon::reader::segment_pieces(&l.tune.segments, start, end)
        .iter()
        .all(|s| s.transparent);
    let selected = if a.mode == Mode::Replace {
        a.page
            .rows
            .get(a.index)
            .filter(|r| !r.keep)
            .map(|r| r.text.as_str())
            .unwrap_or(l.text())
    } else {
        l.text()
    };
    let text = selected
        .chars()
        .skip(start)
        .take(end - start)
        .collect::<String>();
    let mut pick = None;
    let mut hole = None;
    let mut reset = false;
    let mut split = false;
    let mut toggle = false;
    let mut strong = false;
    let mut underline = false;
    let mut color_edit = false;
    let mut close = false;
    let width = r.width() - 18.;
    ui.painter().rect(
        r,
        9,
        palette().base,
        Stroke::new(1., palette().border),
        StrokeKind::Inside,
    );
    let mut fields = sub_ui(ui, r.shrink2(vec2(9., 5.)), "pieces");
    let ui = &mut fields;
    ui.spacing_mut().item_spacing = vec2(4., 4.);
    ui.horizontal(|ui| {
        let title = format!("选中 {} 字", end - start);
        ui.label(
            RichText::new(&title)
                .font(bold(13.))
                .color(palette().accent),
        )
        .on_hover_text(&text);
        let available = (ui.available_width() - 34.).max(92.);
        ui.scope(|ui| {
            ui.set_max_width(available);
            ComboBox::from_id_salt(("pieces", a.index))
                .truncate()
                .width(available)
                .height(245.)
                .selected_text(if text.is_empty() { title } else { text.clone() })
                .show_ui(ui, |ui| {
                    for (idx, s) in parts.iter().enumerate() {
                        let label = selected
                            .chars()
                            .skip(s.start)
                            .take(s.end - s.start)
                            .collect::<String>();
                        let rgba = Color32::from_rgb(s.color[0], s.color[1], s.color[2]);
                        ui.horizontal(|ui| {
                            let (dot, _) = ui.allocate_exact_size(vec2(12., 12.), Sense::hover());
                            ui.painter().rect(
                                dot,
                                3,
                                rgba,
                                Stroke::new(0.5, palette().border),
                                StrokeKind::Inside,
                            );
                            let mut name = RichText::new(&label);
                            if s.underline {
                                name = name.underline()
                            }
                            if s.face.weight >= 600 {
                                name = name.strong()
                            }
                            let hint = format!(
                                "{}   {:.1} px   字重 {}",
                                raster::localized(&s.face.family),
                                s.face.size,
                                s.face.weight
                            );
                            if ui
                                .add_sized(
                                    [ui.available_width().clamp(160., 270.), 26.],
                                    Button::new(name).truncate().selected(Some(idx) == current),
                                )
                                .on_hover_text(hint)
                                .clicked()
                            {
                                pick = Some((s.start, s.end));
                                ui.close_menu();
                            }
                        });
                    }
                    for (i, icon) in l.icons.iter().enumerate() {
                        if ui
                            .button(format!(
                                "图标 {}    {} × {}",
                                i + 1,
                                icon.rect.w,
                                icon.rect.h
                            ))
                            .clicked()
                        {
                            hole = Some(icon.rect);
                            ui.close_menu()
                        }
                    }
                });
        });
        close = ui
            .add_sized([25., 26.], Button::new("×").frame(false))
            .on_hover_text("结束选段")
            .clicked()
    });
    ui.horizontal(|ui| {
        ui.scope(|ui| {
            let field = (width - 174.).max(82.);
            ui.set_max_width(field);
            ComboBox::from_id_salt(("face-span", a.index))
                .truncate()
                .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                .width((width - 174.).max(82.))
                .height(238.)
                .selected_text(raster::localized(&face.family))
                .show_ui(ui, |ui| {
                    ui.set_min_width(225.);
                    ui.horizontal(|ui| {
                        ui.add_sized(
                            [157., 27.],
                            TextEdit::singleline(&mut a.view.span_font_query).hint_text("搜索字体"),
                        );
                        if ui.selectable_label(a.view.span_mono, "编程").clicked() {
                            a.view.span_mono = !a.view.span_mono;
                        }
                    });
                    let query = a
                        .view
                        .span_font_query
                        .trim()
                        .to_lowercase()
                        .replace([' ', '-'], "");
                    let mut any = false;
                    for (name, local) in raster::families().iter() {
                        if a.view.span_mono && !chameleon::font_index::is_mono(name) {
                            continue;
                        }
                        if !query.is_empty()
                            && ![name, local]
                                .iter()
                                .any(|s| s.to_lowercase().replace([' ', '-'], "").contains(&query))
                        {
                            continue;
                        }
                        any = true;
                        if ui
                            .selectable_value(&mut font, name.clone(), local)
                            .clicked()
                        {
                            a.view.span_font_query.clear();
                            ui.close_menu();
                        }
                    }
                    if !any {
                        ui.label("没有匹配字体");
                    }
                })
                .response
                .on_hover_text(&face.family);
        });
        ui.add_sized(
            [53., 28.],
            DragValue::new(&mut size)
                .speed(0.25)
                .range(4.0..=240.0)
                .max_decimals(2),
        )
        .on_hover_text("字号（像素）");
        strong = ui
            .add_sized(
                [25., 27.],
                Button::new(RichText::new("B").strong()).selected(bolded),
            )
            .on_hover_text("加粗")
            .clicked();
        underline = ui
            .add_sized(
                [25., 27.],
                Button::new(RichText::new("U").underline()).selected(under),
            )
            .on_hover_text("下划线")
            .clicked();
        color_edit = ui.color_edit_button_srgb(&mut color).changed();
    });
    ui.horizontal(|ui| {
        let w = ((width - 12.) / 3.).floor();
        toggle = ui
            .add_sized(
                [w, 30.],
                Button::new(if visible {
                    "恢复覆盖"
                } else {
                    "显示原文"
                })
                .selected(visible),
            )
            .clicked();
        split = ui
            .add_sized([w, 30.], Button::new("单独分段"))
            .on_hover_text("保留选区两端的边界，单击即可再次选中")
            .clicked();
        reset = ui
            .add_sized([w, 30.], Button::new("还原这段"))
            .on_hover_text("去除本段手动样式、拉伸和原文显示")
            .clicked();
    });
    if close {
        a.view.range = None
    } else if let Some(rect) = hole {
        a.view.end_selection();
        a.view.block = Some(a.doc.icon_bounds(rect));
    } else if let Some(slot) = pick {
        a.view.range = Some(slot);
        a.view.focus_line = true;
    } else if toggle {
        stage::toggle(a)
    } else if split
        || reset
        || strong
        || underline
        || color_edit
        || font != face.family
        || size != face.size
    {
        stage::checkpoint(a);
        let line = &mut a.doc.lines[a.index];
        let t = &mut line.tune;
        if reset {
            t.restore_range(start, end);
            a.view.range = None;
        } else if split {
            t.separate(start, end);
            a.notify("已独立分段，点击该段即可再次选中", false);
            a.view.range = None;
        } else {
            t.enabled = true;
            t.style_range(start, end, |s| {
                if strong {
                    s.weight = Some(if bolded { 400 } else { 700 })
                }
                if underline {
                    s.underline = Some(!under)
                }
                if size != face.size {
                    s.size = Some(size)
                }
                if font != face.family {
                    s.family = Some(font.clone())
                }
                if color_edit {
                    s.color = Some(color)
                }
            });
        }
        a.change()
    }
    r.height() + 6.
}
fn block_controls(a: &mut Editor, ui: &mut Ui, r: Rect) -> f32 {
    let Some(mark) = a.view.block else { return 0. };
    let existing = a.doc.holes.iter().position(|&b| b == mark);
    let group = a.doc.icon_group(mark);
    let n = a
        .doc
        .icon_rects()
        .iter()
        .filter(|&&b| b.intersect(mark).area() * 2 >= b.area())
        .count();
    ui.painter().rect(
        r,
        9,
        palette().base,
        Stroke::new(1., palette().border),
        StrokeKind::Inside,
    );
    let y = r.top() + 18.;
    let message = if n > 0 && existing.is_none() {
        format!("已选 {n} 个图标    ·    {} × {}", mark.w, mark.h)
    } else {
        format!("保留原图    ·    {} × {}", mark.w, mark.h)
    };
    label(
        ui,
        pos2(r.left() + 11., y),
        LEFT,
        message,
        bold(13.),
        palette().text,
    );
    if btn(
        ui,
        rect(r.right() - 39., y - 13., 30., 26.),
        "end-icon",
        "close",
        "",
        Kind::Flat,
    )
    .clicked()
    {
        a.view.block = None
    }
    let y = r.bottom() - 36.;
    let pin = rect(r.left() + 8., y, 120., 29.);
    a.view.pin_button = Some(pin);
    if btn(
        ui,
        pin,
        "pin-icon",
        "",
        if existing.is_some() {
            "取消保留"
        } else if group.is_some() {
            "解除分组"
        } else {
            "单独分段"
        },
        Kind::Plain,
    )
    .on_hover_text("图标分别显示原文，中间的字仍可替换")
    .clicked()
    {
        stage::checkpoint(a);
        if let Some(i) = existing {
            a.doc.holes.remove(i);
            a.view.block = None
        } else if let Some(i) = group {
            a.doc.icon_groups.remove(i);
            a.view.block = None
        } else {
            a.doc.protect_group(mark)
        }
        a.change();
    }
    if btn(
        ui,
        rect(r.left() + 136., y, r.width() - 145., 29.),
        "edit-icon",
        "",
        if existing.is_some() {
            "调整范围"
        } else {
            "重新选择"
        },
        Kind::Tint,
    )
    .on_hover_text(if existing.is_some() {
        "拖出要保留的区域"
    } else {
        "从一个橙色图标拖到另一个图标"
    })
    .clicked()
    {
        if existing.is_none() {
            a.view.block = None;
            return r.height() + 6.;
        }
        stage::begin_box(a, true, false);
        a.view.recut = existing;
    }
    r.height() + 6.
}
