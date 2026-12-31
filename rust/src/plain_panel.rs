//! Styling controls for the free-placement reading mode.
use super::*;
use chameleon::plain::{self, Style};

fn key(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '-' | '_' | '·'))
        .collect()
}

pub(super) fn pick_family(ui: &mut Ui, style: &mut Style) {
    let color = palette();
    let (b, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.), Sense::hover());
    let title = raster::localized(&style.face.family);
    let open = btn(ui, b, "plain-font", "", "", Kind::Plain).on_hover_text(&title);
    clip_text(
        ui,
        b.shrink2(vec2(12., 0.)).with_max_x(b.right() - 32.),
        &title,
        reg(13.5),
        color.text,
    );
    pict(
        ui,
        pos2(b.right() - 17., b.center().y),
        "row-down",
        color.muted,
    );
    let amount = (ui.ctx().screen_rect().bottom() - b.bottom() - 72.).clamp(104., 224.);
    let query_id = open.id.with("query");
    popup(
        ui,
        &open,
        "plain-families",
        false,
        (b.width() - 14.).max(120.),
        |ui| {
            let mut query = ui
                .data_mut(|d| d.remove_temp::<String>(query_id))
                .unwrap_or_default();
            if open.clicked() {
                query.clear()
            }
            let edit = ui.add_sized(
                [ui.available_width(), 32.],
                TextEdit::singleline(&mut query).hint_text("搜索字体"),
            );
            if open.clicked() {
                edit.request_focus()
            }
            let search = key(&query);
            let choices = raster::families();
            let mut rows: Vec<_> = choices
                .iter()
                .filter(|(family, label)| {
                    search.is_empty()
                        || key(family).contains(&search)
                        || key(label).contains(&search)
                        || chameleon::font_index::matches_context(family, &search)
                        || chameleon::font_index::web_alternative(family, &search)
                })
                .collect();
            let preferred = [
                raster::DEFAULT_FONT,
                "SimSun",
                "DengXian",
                "KaiTi",
                "Noto Sans SC",
                "Segoe UI",
                "Arial",
            ];
            rows.sort_by_key(|(family, _)| {
                preferred
                    .iter()
                    .position(|p| p.eq_ignore_ascii_case(family))
                    .unwrap_or(preferred.len())
            });
            let enter = ui.input(|input| {
                input.key_pressed(Key::Enter)
                    && !input.events.iter().any(|e| matches!(e, Event::Ime(_)))
            });
            let mut pick = if enter && !search.is_empty() {
                rows.first().map(|(name, _)| name.clone())
            } else {
                None
            };
            if rows.is_empty() {
                field(ui, "没有匹配的字体");
            }
            ui.spacing_mut().item_spacing = vec2(0., 2.);
            ScrollArea::vertical()
                .id_salt(("plain-families", &search))
                .auto_shrink([false, true])
                .max_height(amount)
                .show_rows(ui, 32., rows.len(), |ui, range| {
                    for i in range {
                        let (name, local) = rows[i];
                        let current = style.face.family == *name;
                        let (r, _) =
                            ui.allocate_exact_size(vec2(ui.available_width(), 32.), Sense::hover());
                        let title = raster::localized(name);
                        let item = btn(
                            ui,
                            r,
                            ("plain-family", i),
                            "",
                            "",
                            if current { Kind::Tint } else { Kind::Flat },
                        );
                        clip_text(
                            ui,
                            r.shrink2(vec2(9., 0.)),
                            &title,
                            reg(13.),
                            if current { color.accent } else { color.text },
                        );
                        if item
                            .on_hover_text(if local == name {
                                title
                            } else {
                                format!("{title}    {name}")
                            })
                            .clicked()
                        {
                            pick = Some(name.clone())
                        }
                    }
                });
            if let Some(name) = pick {
                style.face.family = name;
                style.latin = None;
                ui.memory_mut(|m| m.close_popup());
                open.request_focus();
            }
            ui.data_mut(|d| d.insert_temp(query_id, query));
        },
    );
}

fn row(ui: &mut Ui, title: &str, f: impl FnOnce(&mut Ui)) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.), Sense::hover());
    label(ui, r.left_center(), LEFT, title, reg(13.5), palette().label);
    let mut child = sub_ui(
        ui,
        rect(r.left() + 76., r.top() + 1., r.width() - 76., 36.),
        title,
    );
    child.spacing_mut().item_spacing = vec2(5., 0.);
    child.spacing_mut().interact_size.y = 32.;
    f(&mut child);
}

pub(super) fn alignment(ui: &mut Ui, style: &mut Style) {
    row(ui, "对齐", |ui| {
        let mut option = match style.align {
            TextAlign::Left => 0,
            TextAlign::Center => 1,
            TextAlign::Right => 2,
        };
        panels::segments(
            ui,
            "plain-align",
            &mut option,
            &[(0, "左"), (1, "中"), (2, "右")],
        );
        style.align = match option {
            1 => TextAlign::Center,
            2 => TextAlign::Right,
            _ => TextAlign::Left,
        };
    });
}
pub(super) fn value(
    ui: &mut Ui,
    label: &str,
    val: &mut f64,
    range: std::ops::RangeInclusive<f64>,
    step: f64,
    suffix: &str,
) {
    row(ui, label, |ui| {
        let r = ui.available_rect_before_wrap();
        let lo = *range.start();
        let hi = *range.end();
        for (sign, icon, x) in [(-1., "minus", r.left()), (1., "plus", r.right() - 34.)] {
            let b = rect(x, r.center().y - 16., 34., 32.);
            if btn(ui, b, icon, icon, "", Kind::Flat)
                .on_hover_text(format!("{label} {:+}", sign * step))
                .clicked()
            {
                *val = (*val + step * sign).clamp(lo, hi);
            }
        }
        ui.put(
            r.shrink2(vec2(36., 2.)),
            DragValue::new(val)
                .range(range)
                .speed(step / 4.)
                .suffix(suffix)
                .max_decimals(if step >= 1. { 0 } else { 2 }),
        );
    })
}

pub(super) fn show(a: &mut Editor, ui: &mut Ui, area: Rect) {
    let c = palette();
    let mut pane = sub_ui(ui, area.shrink2(vec2(16., 8.)), "plain-panel");
    let ui = &mut pane;
    let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.), Sense::hover());
    label(ui, head.left_center(), LEFT, "文字样式", bold(15.), c.text);
    if let Some((reference, score)) = &a.plain_sample {
        let stale = reference != &a.config.plain;
        let r = rect(
            head.left() + 68.,
            head.top(),
            (head.width() - 165.).max(40.),
            head.height(),
        );
        clip_text(
            ui,
            r,
            &score_label(Some(*score)),
            bold(12.),
            if stale {
                c.off
            } else {
                score_color(Some(*score))
            },
        );
        ui.interact(r, ui.id().with("plain-score"), Sense::hover())
            .on_hover_text(if stale {
                "已手动调整，显示上次采样值"
            } else {
                "采样匹配度"
            });
    }
    let baseline = a.config.plain.clone();
    let opacity = a.config.reading.opacity;
    if btn(
        ui,
        rect(head.right() - 97., head.top() + 3., 97., 34.),
        "plain-reset",
        "refresh",
        "恢复默认",
        Kind::Flat,
    )
    .on_hover_text("恢复默认文字样式和不透明度")
    .clicked()
    {
        a.config.plain = Style::default();
        a.config.reading.opacity = 100;
    }
    let pending_id = ui.id().with("plain-dirty");
    let pending = ui.data(|d| d.get_temp::<bool>(pending_id)).unwrap_or(false);
    let style = &mut a.config.plain;
    ScrollArea::vertical()
        .id_salt("plain-options")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 5.;
            ui.add_space(8.);
            field(ui, "字体");
            pick_family(ui, style);
            if let Some(latin) = &style.latin {
                let (r, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 24.), Sense::hover());
                let desc = format!(
                    "英文  {}   {} px",
                    raster::localized(&latin.family),
                    latin.size
                );
                clip_text(ui, r, &desc, reg(12.), c.muted);
                ui.interact(r, ui.id().with("paired"), Sense::hover())
                    .on_hover_text(desc);
            }
            ui.add_space(4.);
            let old_size = style.face.size;
            value(ui, "字号", &mut style.face.size, 6.0..=120., 0.5, " px");
            if old_size != style.face.size
                && let Some(latin) = &mut style.latin
            {
                latin.size = (latin.size * style.face.size / old_size.max(1.)).clamp(6., 120.);
            }
            let mut weight = f64::from(style.face.weight);
            value(ui, "字重", &mut weight, 100.0..=900., 100., "");
            if weight.round() as i32 != style.face.weight {
                style.face.weight = weight.round() as i32;
                if let Some(latin) = &mut style.latin {
                    latin.weight = style.face.weight
                }
            }
            value(ui, "字距", &mut style.tracking, -2.0..=32., 0.5, " px");
            let mut gap = f64::from(style.line_gap);
            value(ui, "行距", &mut gap, 0.0..=120., 1., " px");
            style.line_gap = gap.round() as i32;
            let mut pad = f64::from(style.inset);
            value(ui, "边距", &mut pad, 0.0..=120., 1., " px");
            style.inset = pad.round() as i32;
            alignment(ui, style);
            row(ui, "字色", |ui| {
                ui.horizontal_centered(|ui| {
                    let mut ink = style
                        .color
                        .unwrap_or_else(|| a.doc.lines.first().map_or([39, 44, 50], |l| l.fg));
                    ui.spacing_mut().interact_size = vec2(40., 32.);
                    if ui
                        .color_edit_button_srgb(&mut ink)
                        .on_hover_text("选择文字颜色")
                        .changed()
                    {
                        style.color = Some(ink);
                    }
                    let (b, _) = ui.allocate_exact_size(vec2(51., 32.), Sense::hover());
                    if btn(
                        ui,
                        b,
                        "auto",
                        "",
                        "自动",
                        if style.color.is_none() {
                            Kind::Tint
                        } else {
                            Kind::Flat
                        },
                    )
                    .on_hover_text("根据背景选择深浅")
                    .clicked()
                    {
                        style.color = None;
                    }
                    ui.add_space(1.);
                    let text = format!("#{:02X}{:02X}{:02X}", ink[0], ink[1], ink[2]);
                    ui.label(RichText::new(text).font(reg(12.)).color(c.muted));
                });
            });
            row(ui, "不透明度", |ui| {
                ui.spacing_mut().slider_width = (ui.available_width() - 66.).max(65.);
                ui.horizontal_centered(|ui| {
                    ui.add(Slider::new(&mut a.config.reading.opacity, 20..=100).suffix("%"));
                });
            });
            ui.add_space(6.);
            if let Some(line) = a.doc.lines.first() {
                let msg = if (line.fit.face.size - style.face.size).abs() > 0.1 {
                    Some(format!("选区内实际字号为 {} px", line.fit.face.size))
                } else if !line
                    .fit
                    .face
                    .family
                    .eq_ignore_ascii_case(&style.face.family)
                {
                    Some(format!(
                        "中文使用 {}",
                        raster::localized(&line.fit.face.family)
                    ))
                } else {
                    None
                };
                if let Some(msg) = msg {
                    ui.label(RichText::new(msg).font(reg(12.)).color(c.muted));
                }
            }
        });
    let changed = baseline != a.config.plain || opacity != a.config.reading.opacity;
    let dragging = ui.input(|i| i.pointer.primary_down());
    if changed && dragging {
        if baseline != a.config.plain {
            plain::reflow(&mut a.doc, &a.config.plain);
            a.index = 0;
        }
        a.change();
        ui.data_mut(|d| d.insert_temp(pending_id, true));
        ui.ctx().request_repaint();
    } else if !dragging && (changed || pending) {
        ui.data_mut(|d| d.remove::<bool>(pending_id));
        a.restyle_plain();
        ui.ctx().request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn controls(ctx: &Context, style: &mut Style, events: Vec<Event>) -> (Rect, Rect) {
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(302., 446.));
        let input = RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        };
        let mut bounds = (Rect::NOTHING, Rect::NOTHING);
        let _ = ctx.run(input, |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                ui.set_width(ui.available_width());
                let y = ui.next_widget_position().y;
                bounds.0 = rect(ui.next_widget_position().x, y, ui.available_width(), 36.);
                pick_family(ui, style);
                let start = ui.next_widget_position();
                bounds.1 = rect(start.x, start.y, ui.available_width(), 38.);
                value(ui, "字号", &mut style.face.size, 6.0..=120., 0.5, " px");
            });
        });
        bounds
    }

    fn click(ctx: &Context, style: &mut Style, pos: Pos2) {
        controls(ctx, style, vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            controls(
                ctx,
                style,
                vec![Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }],
            );
        }
        controls(ctx, style, vec![]);
    }

    #[test]
    fn numeric_typography_and_keyboard_font_choice_work_on_a_narrow_panel() {
        let ctx = Context::default();
        let _brand = super::super::setup(&ctx);
        let mut style = Style::default();
        let (field, size) = controls(&ctx, &mut style, vec![]);
        click(&ctx, &mut style, size.right_center() - vec2(17., 0.));
        assert_eq!(style.face.size, 16.5);
        click(&ctx, &mut style, field.center());
        controls(&ctx, &mut style, vec![Event::Text("Arial".into())]);
        controls(
            &ctx,
            &mut style,
            vec![Event::Key {
                key: Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
        );
        assert_eq!(style.face.family, "Arial");
        assert_eq!(style.face.size, 16.5);
    }

    #[test]
    fn reset_restores_typography_and_not_the_reading_position() {
        let mut app = Editor::construct(
            Context::default(),
            0,
            Some(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/reading/fixture.txt"),
            ),
            Settings {
                shortcuts: Default::default(),
                ..Default::default()
            },
        )
        .unwrap();
        app.wait_for_books_and_ocr();
        app.reader.seek(37);
        app.plain_active = true;
        app.config.plain.face.size = 26.;
        app.config.plain.color = Some([24, 54, 87]);
        app.config.reading.opacity = 45;
        app.doc = plain::document(RgbImage::new(425, 138), &app.config.plain);
        let ctx = app.ctx.clone();
        let r = Rect::from_min_size(pos2(10., 10.), vec2(305., 401.));
        let pos = pos2(r.right() - 58., r.top() + 27.);
        for pressed in [None, Some(true), Some(false), None] {
            let mut input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(330., 440.))),
                ..Default::default()
            };
            input.events.push(Event::PointerMoved(pos));
            if let Some(pressed) = pressed {
                input.events.push(Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                });
            }
            let _ = ctx.run(input, |ctx| {
                CentralPanel::default().show(ctx, |ui| show(&mut app, ui, r));
            });
        }
        assert_eq!(app.config.plain, Style::default());
        assert_eq!(app.config.reading.opacity, 100);
        assert_eq!(app.reader.offset, 37);
        assert_eq!(app.doc.lines[0].fit.face.size, 16.);
    }
}
