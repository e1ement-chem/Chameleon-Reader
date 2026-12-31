//! Virtualized, in-memory results shared by the desktop editor and mini reader.
use super::*;

pub(super) fn focus_query(field: &Response, query: &str) {
    field.request_focus();
    if let Some(mut state) = TextEdit::load_state(&field.ctx, field.id) {
        let selection = egui::text::CCursorRange::two(
            egui::text::CCursor::new(0),
            egui::text::CCursor::new(query.chars().count()),
        );
        state.cursor.set_char_range(Some(selection));
        state.store(&field.ctx, field.id);
    }
}

pub(super) fn input(ui: &mut Ui, area: Rect, query: &mut String, hint: &str) -> Response {
    aligned_input(ui, area, query, hint, Align::LEFT)
}
pub(super) fn aligned_input(
    ui: &mut Ui,
    area: Rect,
    query: &mut String,
    hint: &str,
    align: Align,
) -> Response {
    let id = ui.id().with(("query", hint));
    let active = ui.memory(|m| m.has_focus(id));
    ui.painter().rect(
        area,
        7,
        palette().paper,
        Stroke::new(
            1.,
            if active {
                palette().accent
            } else {
                palette().border
            },
        ),
        StrokeKind::Inside,
    );
    let p = pos2(area.left() + 15., area.center().y - 1.);
    ui.painter()
        .circle_stroke(p, 5., Stroke::new(1.5, palette().label));
    ui.painter().line_segment(
        [p + vec2(3.5, 3.5), p + vec2(7.5, 7.5)],
        Stroke::new(1.5, palette().label),
    );
    let field = rect(
        area.left() + 29.,
        area.top() + 1.,
        area.width() - 58.,
        area.height() - 2.,
    );
    let mut response = ui.put(
        field,
        TextEdit::singleline(query)
            .id(id)
            .frame(false)
            .text_color(palette().text)
            .vertical_align(Align::Center)
            .horizontal_align(align)
            .margin(Margin::symmetric(2, 0))
            .min_size(field.size())
            .font(reg(14.))
            .char_limit(512)
            .hint_text(RichText::new(hint).color(palette().muted).font(reg(13.))),
    );
    if !query.is_empty()
        && btn(
            ui,
            rect(area.right() - 29., area.center().y - 13., 26., 26.),
            ("clear", hint),
            "close",
            "",
            Kind::Flat,
        )
        .on_hover_text("清空")
        .clicked()
    {
        query.clear();
        response.mark_changed();
        response.request_focus();
    }
    response
}

fn snippet(body: &[char], offset: usize, len: usize, width: f32) -> egui::text::LayoutJob {
    let end = (offset + len).min(body.len());
    let lead = ((width * 0.25 / 14.) as usize).min(19);
    let start = offset.saturating_sub(lead);
    let right = (end + 64).min(body.len());
    let text = |range: std::ops::Range<usize>| {
        body[range]
            .iter()
            .map(|&c| if c.is_whitespace() { ' ' } else { c })
            .collect::<String>()
    };
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = width;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let plain = TextFormat::simple(reg(14.), palette().text);
    job.append(&text(start..offset), 0., plain.clone());
    job.append(
        &text(offset..end),
        0.,
        TextFormat {
            font_id: bold(14.),
            color: palette().emphasis,
            background: palette().tint,
            ..Default::default()
        },
    );
    job.append(&text(end..right), 0., plain);
    job
}

impl Editor {
    /// Returns a hit rank, not a byte or UTF-16 offset. The owner decides
    /// whether to go back to the editor or stay in the compact reader.
    pub(crate) fn match_panel(&mut self, ui: &mut Ui, area: Rect) -> Option<usize> {
        let mut panel = sub_ui(ui, area, "body-search");
        panel.spacing_mut().item_spacing.y = 4.;
        let top = rect(area.left(), area.top(), area.width(), 34.);
        let field = input(
            &mut panel,
            rect(top.left(), top.top(), top.width() - 132., 34.),
            &mut self.lookup.query,
            "搜索本书正文",
        );
        if std::mem::take(&mut self.lookup.focus) {
            focus_query(&field, &self.lookup.query)
        }
        let mut open = None;
        let shelf = self.dialog == Dialog::Library && self.view.pocket.is_none();
        let at = if shelf {
            self.shelf_position()
        } else {
            self.reader.offset
        };
        self.lookup.update(&self.reader.text, at);
        let empty = self.lookup.width() == 0;
        let busy = !empty && !self.lookup.complete();
        let count = self.lookup.len();
        if busy {
            panel.ctx().request_repaint()
        }
        let keyboard =
            field.has_focus() || field.lost_focus() || !panel.ctx().wants_keyboard_input();
        let prev = panel.input(|i| {
            i.key_pressed(Key::F3) && i.modifiers.shift || keyboard && i.key_pressed(Key::ArrowUp)
        });
        let next = panel.input(|i| {
            i.key_pressed(Key::F3) && !i.modifiers.shift
                || keyboard && i.key_pressed(Key::ArrowDown)
        });
        for (i, (forward, by_key)) in [(false, prev), (true, next)].into_iter().enumerate() {
            let r = rect(
                top.right() - 126. + 34. * i as f32,
                top.top() + 1.,
                32.,
                32.,
            );
            let icon = if forward { "next" } else { "prev" };
            if count > 0 {
                if btn(&mut panel, r, ("step", i), icon, "", Kind::Plain)
                    .on_hover_text(if forward {
                        "下一条   F3 / ↓"
                    } else {
                        "上一条   Shift+F3 / ↑"
                    })
                    .clicked()
                    || by_key
                {
                    self.lookup.step(forward);
                }
            } else {
                pict(&panel, r.center(), icon, palette().muted)
            }
        }
        let action = rect(top.right() - 56., top.top() + 1., 56., 32.);
        let command = if shelf { "预览" } else { "跳转" };
        if let Some(index) = self.lookup.selected {
            if btn(&mut panel, action, "to-result", "", command, Kind::Tint)
                .on_hover_text(if shelf {
                    "查看前后文    Enter 直接跳转"
                } else {
                    "跳转    Enter"
                })
                .clicked()
                || keyboard && crate::ui::confirmed_enter(&panel)
            {
                open = Some(index);
            }
        } else {
            panel.painter().rect_filled(action, 7, palette().base);
            label(
                &panel,
                action.center(),
                MID,
                command,
                reg(13.),
                palette().muted,
            )
        }
        let pos = self.lookup.selected.map_or(0, |i| i + 1);
        let info = if busy {
            format!(
                "已查 {}%　找到 {count} 处",
                self.lookup.progress(self.reader.text.len())
            )
        } else if empty {
            String::new()
        } else if pos == 0 {
            "未找到匹配内容".into()
        } else {
            format!("第 {pos} 条，共 {count} 条")
        };
        let bar = rect(area.left(), area.top() + 36., area.width(), 28.);
        clip_text(
            &panel,
            rect(bar.left() + 1., bar.top(), bar.width() - 114., bar.height()),
            &info,
            reg(12.5),
            palette().label,
        );
        // Huge hit lists exceed the precision of the floating-point scroll
        // offset. Bound each virtual scroll area without truncating matches.
        const GROUP: usize = 2048;
        let selected = self.lookup.selected.unwrap_or_default();
        let base = selected / GROUP * GROUP;
        if count > GROUP {
            for (k, (caption, to)) in [("上组", base.saturating_sub(GROUP)), ("下组", base + GROUP)]
                .into_iter()
                .enumerate()
            {
                let r = rect(bar.right() - 108. + k as f32 * 54., bar.top(), 52., 27.);
                if to != base && to < count {
                    if btn(&mut panel, r, ("group", k), "", caption, Kind::Flat).clicked() {
                        self.lookup.select(to);
                        panel.ctx().request_repaint()
                    }
                } else {
                    label(&panel, r.center(), MID, caption, reg(12.), palette().muted)
                }
            }
        } else {
            label(
                &panel,
                bar.right_center(),
                RIGHT,
                "英文忽略大小写",
                reg(12.),
                palette().muted,
            );
        }
        let list = rect(
            area.left(),
            bar.bottom() + 2.,
            area.width(),
            area.bottom() - bar.bottom() - 2.,
        );
        if count == 0 {
            let message = if empty {
                "输入人名、地名或一句话"
            } else if busy {
                "正在搜索正文…"
            } else {
                "试试更短的关键词"
            };
            label(
                &panel,
                list.center(),
                MID,
                message,
                reg(13.),
                palette().label,
            );
            return open;
        }
        let mut matches = sub_ui(&mut panel, list, "body-results");
        let row_height = 53.;
        let rows = (count - base).min(GROUP);
        let mut scroll = ScrollArea::vertical()
            .id_salt(("results", base))
            .auto_shrink([false, false])
            .max_height(list.height());
        if std::mem::take(&mut self.lookup.scroll) {
            scroll = scroll.vertical_scroll_offset(
                ((selected - base) as f32 * (row_height + matches.spacing().item_spacing.y)
                    - list.height() * 0.35)
                    .max(0.),
            );
        }
        scroll.show_rows(&mut matches, row_height, rows, |ui, range| {
            for local in range {
                let i = base + local;
                let Some(pos) = self.lookup.position(i) else {
                    continue;
                };
                let (r, hit) = ui.allocate_exact_size(
                    vec2(ui.available_width() - 7., row_height),
                    Sense::click(),
                );
                let selected = self.lookup.selected == Some(i);
                if selected || hit.hovered() {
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
                let chapter = self
                    .chapters
                    .partition_point(|(at, _)| *at <= pos)
                    .checked_sub(1)
                    .map_or("正文", |j| self.chapters[j].1.as_str());
                let title = rect(r.left() + 10., r.top() + 3., r.width() - 96., 21.);
                clip_text(
                    ui,
                    title,
                    chapter,
                    reg(12.),
                    if selected {
                        palette().emphasis
                    } else {
                        palette().label
                    },
                );
                label(
                    ui,
                    pos2(r.right() - 10., title.center().y),
                    RIGHT,
                    format!(
                        "{:.1}%",
                        100. * pos as f64 / self.reader.text.len().max(1) as f64
                    ),
                    reg(12.),
                    palette().label,
                );
                let job = snippet(&self.reader.text, pos, self.lookup.width(), r.width() - 20.);
                let galley = ui.fonts(|f| f.layout_job(job));
                ui.painter()
                    .with_clip_rect(r.intersect(ui.clip_rect()))
                    .galley(pos2(r.left() + 10., r.top() + 26.), galley, palette().text);
                if hit.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    open = Some(i)
                }
            }
        });
        open
    }
}
