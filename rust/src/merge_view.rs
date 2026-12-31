//! Review partial downloads and compare a replacement chapter before applying it.
use super::*;

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) enum Action {
    #[default]
    None,
    Find(usize),
    Merge,
    Discard,
    Review,
    Results,
    Preview(usize),
    Fill,
}

const DISCARD: &str = "drop-incomplete-download";
const ROW: f32 = 40.;

pub(super) fn dismiss_confirm(ctx: &Context) -> bool {
    let Some(opener) = ctx.data_mut(|data| {
        let key = Id::new(DISCARD);
        let old = data.get_temp::<Id>(key);
        data.remove::<Id>(key);
        old
    }) else {
        return false;
    };
    ctx.memory_mut(|memory| memory.request_focus(opener));
    true
}

fn confirm_discard(ctx: &Context, title: &str, opening: bool) -> Action {
    let c = palette();
    let popup = Modal::new(Id::new("discard-merge-dialog"))
        .frame(
            Frame::new()
                .fill(c.paper)
                .inner_margin(21)
                .corner_radius(12),
        )
        .show(ctx, |ui| {
            ui.set_width(358.);
            ui.label(
                RichText::new("放弃这次下载？")
                    .font(bold(18.))
                    .color(c.text),
            );
            ui.add_space(8.);
            ui.add(Label::new(RichText::new(title).font(bold(14.)).color(c.text)).truncate());
            ui.label(
                RichText::new("已下载和补齐的章节将一起删除。")
                    .font(reg(14.))
                    .color(c.label),
            );
            ui.add_space(17.);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let discard = ui.add_sized(
                    [112., 36.],
                    Button::new(
                        RichText::new("放弃并删除")
                            .font(bold(13.))
                            .color(Color32::WHITE),
                    )
                    .fill(Color32::from_rgb(176, 45, 48))
                    .corner_radius(7),
                );
                let keep = ui.add_sized(
                    [104., 36.],
                    Button::new(RichText::new("继续核对").font(reg(13.))).corner_radius(7),
                );
                if opening {
                    keep.request_focus();
                }
                (discard.clicked(), keep.clicked())
            })
            .inner
        });
    if popup.inner.0 && !opening {
        ctx.data_mut(|d| d.remove::<Id>(Id::new(DISCARD)));
        return Action::Discard;
    }
    if popup.inner.1 || popup.should_close() {
        dismiss_confirm(ctx);
    }
    Action::None
}

pub(super) fn review(page: &mut Catalog, ui: &mut Ui, area: Rect) -> Action {
    let Some(book) = &page.pending else {
        return Action::Results;
    };
    let c = palette();
    let x = area.left();
    let y = area.top();
    let pending = book.missing.iter().filter(|m| !m.filled).count();
    let repaired = book.missing.len() - pending;
    let merging = page.merging();
    let mut action = Action::None;
    let mut body = sub_ui(ui, area, "merge-review");
    if merging || page.busy() {
        body.disable();
    }
    let discard = btn(
        &mut body,
        rect(area.right() - 100., y + 2., 100., 36.),
        "merge-discard",
        "",
        "放弃下载",
        Kind::Flat,
    );
    result_line(
        &mut body,
        rect(x, y, area.width() - 124., 33.),
        &book.title,
        bold(19.),
        c.text,
    );
    let by = if book.author.is_empty() {
        String::new()
    } else {
        format!("{}    ·    ", book.author)
    };
    let stats = format!("{by}共 {} 章", book.total);
    result_line(
        &mut body,
        rect(x, y + 34., area.width(), 26.),
        &stats,
        reg(13.5),
        c.muted,
    );
    let list = Rect::from_min_max(pos2(x, y + 89.), pos2(area.right(), area.bottom() - 61.));
    label(
        &body,
        pos2(x, y + 74.),
        LEFT,
        if pending == 0 {
            format!("已补齐全部 {repaired} 章")
        } else {
            format!(
                "下载失败 {} 章    ·    待补 {pending} 章    ·    已补 {repaired} 章",
                book.missing.len()
            )
        },
        bold(14.),
        if pending == 0 { c.accent } else { c.caution },
    );
    rule(&body, x, list.top(), area.width());
    let mut child = sub_ui(&mut body, list, "missing-list");
    child.spacing_mut().item_spacing.y = 0.;
    ScrollArea::vertical()
        .id_salt(("missing", &book.filename))
        .auto_shrink([false, false])
        .show_rows(&mut child, 60., book.missing.len(), |ui, range| {
            for i in range {
                let item = &book.missing[i];
                let (row, _) =
                    ui.allocate_exact_size(vec2(ui.available_width() - 8., 60.), Sense::hover());
                let end = row.right() - 4.;
                let mid = row.center().y;
                rule(ui, row.left(), row.bottom(), row.width());
                let target = row.with_max_x(end - 126.);
                let hit = ui
                    .interact(target, ui.id().with(("gap", item.index)), Sense::click())
                    .on_hover_cursor(CursorIcon::PointingHand);
                if hit.hovered() {
                    ui.painter().rect_filled(row.shrink(1.), 6, c.hover);
                }
                let (caption, kind) = if item.filled {
                    ("更换版本", Kind::Flat)
                } else {
                    ("查找其他版本", Kind::Tint)
                };
                let button = btn(
                    ui,
                    rect(end - 116., mid - 17., 116., 34.),
                    ("find", item.index),
                    "",
                    caption,
                    kind,
                );
                if hit.clicked() || button.clicked() {
                    action = Action::Find(item.index);
                }
                focus_ring(ui, &hit);
                label(
                    ui,
                    pos2(row.left() + 11., mid),
                    LEFT,
                    if item.filled { "已补" } else { "待补" },
                    reg(13.),
                    if item.filled { c.accent } else { c.caution },
                );
                let heading = rect(row.left() + 67., mid - 16., target.width() - 71., 32.);
                clip_text(ui, heading, &item.heading, reg(14.), c.text);
                hit.on_hover_text(&item.heading);
            }
        });
    let bottom = area.bottom() - 21.;
    let note = if pending == 0 {
        format!("将保存为 {}", book.filename)
    } else {
        format!("合并时保留剩余 {pending} 章的标题，正文留空。")
    };
    let message = page.error.as_deref().unwrap_or(&note);
    result_line(
        &mut body,
        rect(x, bottom - 17., area.width() - 177., 34.),
        message,
        reg(13.),
        if page.error.is_some() {
            c.caution
        } else {
            c.label
        },
    );
    let text = if merging {
        "正在合并…"
    } else if pending == 0 {
        "完成合并"
    } else {
        "缺章留空并合并"
    };
    if btn(
        &mut body,
        rect(area.right() - 154., bottom - 19., 154., 38.),
        "merge-book",
        "",
        text,
        Kind::Main,
    )
    .clicked()
    {
        action = Action::Merge;
    }
    if page.busy() || merging {
        return Action::None;
    }
    if discard.clicked() {
        ui.ctx()
            .data_mut(|d| d.insert_temp(Id::new(DISCARD), discard.id));
    }
    if ui
        .ctx()
        .data(|d| d.get_temp::<Id>(Id::new(DISCARD)).is_some())
    {
        return confirm_discard(ui.ctx(), &book.title, discard.clicked());
    }
    action
}

#[derive(Default, Clone)]
struct Directory {
    key: Option<Id>,
    query: String,
    filtered: Vec<usize>,
    requested: Option<usize>,
}

impl Directory {
    fn filter(&mut self, toc: &[String]) {
        let term = self.query.trim();
        self.filtered.clear();
        if term.is_empty() {
            return;
        }
        let number = term
            .parse::<usize>()
            .ok()
            .filter(|&n| n > 0 && n <= toc.len());
        if let Some(n) = number {
            self.filtered.push(n - 1);
        }
        let latin = term.bytes().any(|c| c.is_ascii_alphabetic());
        for (i, title) in toc.iter().enumerate() {
            if number == Some(i + 1) {
                continue;
            }
            if title.contains(term)
                || latin
                    && title
                        .as_bytes()
                        .windows(term.len())
                        .any(|s| s.eq_ignore_ascii_case(term.as_bytes()))
            {
                self.filtered.push(i);
            }
        }
    }
}

fn offset(index: usize, count: usize, height: f32) -> f32 {
    ((index as f32 + 0.5) * ROW - height * 0.5).clamp(0., (count as f32 * ROW - height).max(0.))
}

fn directory(page: &Catalog, ui: &mut Ui, area: Rect) -> Action {
    let c = palette();
    let x = area.left();
    let y = area.top();
    let w = area.width();
    let source = page.selected.and_then(|i| page.hits.get(i));
    let cache = ui.id().with("active-replacement-index");
    let key = Id::new((
        "merge-toc",
        source.map(|b| &b.url),
        page.repair_index,
        page.toc.len(),
        page.toc.first(),
        page.toc.last(),
    ));
    let mut index = ui
        .data_mut(|d| d.remove_temp::<Directory>(cache))
        .unwrap_or_default();
    let mut recenter = index.key != Some(key);
    if recenter {
        index = Directory {
            key: Some(key),
            ..Default::default()
        };
    }
    let focus = page
        .preview
        .as_ref()
        .map(|p| p.chapter)
        .or(index.requested)
        .or(page.recommended);
    let mut action = Action::None;
    label(
        ui,
        pos2(x, y + 17.),
        LEFT,
        format!("目录  {}", page.toc.len()),
        bold(14.),
        c.text,
    );
    if let Some(i) = page.recommended.filter(|&i| i < page.toc.len())
        && btn(
            ui,
            rect(area.right() - 90., y, 90., 34.),
            "show-match",
            "",
            "定位推荐",
            Kind::Flat,
        )
        .clicked()
    {
        index.query.clear();
        index.filtered.clear();
        recenter = true;
        if !page.busy() && page.preview.as_ref().is_none_or(|p| p.chapter != i) {
            action = Action::Preview(i);
        }
    }
    let field = lookup_view::input(
        ui,
        rect(x, y + 40., w, 36.),
        &mut index.query,
        "查找章名或序号",
    );
    let changed = field.changed();
    if changed {
        index.filter(&page.toc);
    }
    let filtering = !index.query.trim().is_empty();
    let count = if filtering {
        index.filtered.len()
    } else {
        page.toc.len()
    };
    let list = area.with_min_y(y + 86.);
    let mut child = sub_ui(ui, list, "replacement-toc");
    child.spacing_mut().item_spacing.y = 0.;
    let mut scroll = ScrollArea::vertical()
        .id_salt(key)
        .auto_shrink([false, false]);
    if changed {
        scroll = scroll.vertical_scroll_offset(0.);
    } else if recenter && let Some(i) = page.recommended.or(focus) {
        scroll = scroll.vertical_scroll_offset(offset(i, count, list.height()));
    }
    if count == 0 {
        label(
            &child,
            list.center(),
            MID,
            "没有匹配的章节",
            reg(13.),
            c.muted,
        );
    } else {
        if filtering && field.lost_focus() && confirmed_enter(ui) && !page.busy() {
            action = Action::Preview(index.filtered[0]);
        }
        scroll.show_rows(&mut child, ROW, count, |ui, range| {
            for n in range {
                let i = if filtering { index.filtered[n] } else { n };
                let (row, _) =
                    ui.allocate_exact_size(vec2(ui.available_width() - 7., ROW), Sense::hover());
                let response = ui.interact(
                    row,
                    ui.id().with(("repair-chapter", i)),
                    if page.busy() {
                        Sense::hover()
                    } else {
                        Sense::click()
                    },
                );
                let selected = focus == Some(i);
                let suggested = page.recommended == Some(i);
                if selected || response.hovered() {
                    ui.painter().rect_filled(
                        row.shrink(1.),
                        6,
                        if selected { c.tint } else { c.hover },
                    );
                }
                let title = &page.toc[i];
                let end = if suggested {
                    row.right() - 45.
                } else {
                    row.right() - 9.
                };
                clip_text(
                    ui,
                    rect(row.left() + 9., row.top(), end - row.left() - 9., ROW),
                    title,
                    reg(13.5),
                    if selected { c.accent } else { c.text },
                );
                if suggested {
                    label(
                        ui,
                        pos2(row.right() - 9., row.center().y),
                        RIGHT,
                        "推荐",
                        reg(12.),
                        c.accent,
                    );
                }
                if !page.busy() {
                    if response.hovered() {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    }
                    if response.clicked() {
                        action = Action::Preview(i);
                    }
                    focus_ring(ui, &response);
                }
                response.on_hover_text(title);
            }
        });
    }
    if let Action::Preview(i) = &action {
        index.requested = Some(*i);
    }
    ui.data_mut(|d| d.insert_temp(cache, index));
    action
}

pub(super) fn chapters(page: &mut Catalog, ui: &mut Ui, area: Rect) -> Action {
    let Some(book) = &page.pending else {
        return Action::Results;
    };
    let Some(target) = book
        .missing
        .iter()
        .find(|m| Some(m.index) == page.repair_index)
    else {
        return Action::Review;
    };
    let Some(hit) = page.selected.and_then(|i| page.hits.get(i)) else {
        return Action::Results;
    };
    let c = palette();
    let x = area.left();
    let y = area.top();
    let mut panel = sub_ui(ui, area, "replacement");
    if page.merging() {
        panel.disable();
    }
    let back = rect(x, y, 108., 36.);
    let review = rect(area.right() - 120., y, 120., 36.);
    if btn(
        &mut panel,
        back,
        "to-results",
        "prev",
        "返回结果",
        Kind::Flat,
    )
    .clicked()
    {
        return Action::Results;
    }
    if btn(
        &mut panel,
        review,
        "to-review",
        "",
        "待合并清单",
        Kind::Plain,
    )
    .clicked()
    {
        return Action::Review;
    }
    let source = format!("{}    {}    ·    {}", hit.title, hit.author, hit.source);
    result_line(
        &mut panel,
        rect(
            back.right() + 12.,
            y,
            review.left() - back.right() - 26.,
            36.,
        ),
        &source,
        bold(15.),
        c.text,
    );
    rule(&panel, x, y + 44., area.width());
    let split = x + (area.width() * 0.34).clamp(238., 337.);
    let columns = area.with_min_y(y + 52.).with_max_y(area.bottom() - 60.);
    let mut action = if page.toc.is_empty() {
        let msg = if page.busy() {
            "正在加载目录…"
        } else {
            "该版本没有可用目录"
        };
        label(&panel, columns.center(), MID, msg, reg(14.), c.muted);
        Action::None
    } else {
        let mut left = sub_ui(&mut panel, columns.with_max_x(split - 13.), "repair-left");
        let chosen = directory(page, &mut left, columns.with_max_x(split - 13.));
        panel
            .painter()
            .vline(split, columns.y_range(), Stroke::new(1., c.border));
        let right = columns.with_min_x(split + 21.);
        let mut text = sub_ui(&mut panel, right, "replacement-body");
        if let Some(p) = &page.preview {
            let mut scroll = ScrollArea::vertical()
                .id_salt(("replacement", page.repair_index, &hit.url, p.chapter))
                .auto_shrink([false, false]);
            if std::mem::take(&mut page.reset_scroll) {
                scroll = scroll.vertical_scroll_offset(0.);
            }
            scroll.show(&mut text, |ui| {
                ui.set_max_width((right.width() - 18.).min(730.));
                ui.add_space(5.);
                ui.label(RichText::new(&p.heading).font(bold(18.)).color(c.text));
                ui.add_space(10.);
                ui.spacing_mut().item_spacing.y = 8.;
                for paragraph in p.text.lines().filter(|v| !v.trim().is_empty()) {
                    ui.label(
                        RichText::new(paragraph)
                            .font(reg(15.))
                            .line_height(Some(24.))
                            .color(c.text),
                    );
                }
            });
        } else {
            let msg = if page.busy() {
                "正在试读…"
            } else {
                "在左侧选择要补入的章节"
            };
            label(&text, right.center(), MID, msg, reg(14.), c.muted);
        }
        chosen
    };
    let bottom = area.bottom() - 21.;
    rule(&panel, x, bottom - 30., area.width());
    let note = page.error.clone().unwrap_or_else(|| {
        format!(
            "{}    {}",
            if target.filled {
                "更换章节"
            } else {
                "待补章节"
            },
            target.heading
        )
    });
    result_line(
        &mut panel,
        rect(x, bottom - 18., area.width() - 178., 36.),
        &note,
        reg(14.),
        if page.error.is_some() {
            c.caution
        } else {
            c.label
        },
    );
    let fill = rect(area.right() - 154., bottom - 19., 154., 38.);
    let mut tools = sub_ui(&mut panel, fill, "fill-chapter");
    if page.busy()
        || !matches!(&page.preview,Some(p) if p.chapter<page.toc.len()&&!p.text.trim().is_empty())
    {
        tools.disable();
    }
    if btn(
        &mut tools,
        fill,
        "fill",
        "",
        if target.filled {
            "替换已补章节"
        } else {
            "补入缺章"
        },
        Kind::Main,
    )
    .clicked()
    {
        action = Action::Fill;
    }
    if page.merging() { Action::None } else { action }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Non-consecutive gaps ensure commands address the original book's index.
    fn sample() -> Catalog {
        let mut page = Catalog::default();
        page.pending = Some(
            serde_json::from_value(serde_json::json!({
                "filename":"短篇.txt","title":"短篇","author":"示例","total":90,
                "id":"fixture","length":256,"missing":[
                    {"index":4,"heading":"第五章 小路","offset":5},
                    {"index":82,"heading":"第八十三章 码头","offset":182}
                ]
            }))
            .unwrap(),
        );
        page.pending.as_mut().unwrap().missing[1].filled = true;
        page
    }

    fn draw(ctx: &Context, page: &mut Catalog, events: Vec<Event>) -> Action {
        let area = rect(0., 0., 760., 450.);
        let input = RawInput {
            screen_rect: Some(area),
            events,
            focused: true,
            ..Default::default()
        };
        let mut result = Action::None;
        let _ = ctx.run(input, |ctx| {
            CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                result = if page.selected.is_some() {
                    chapters(page, ui, area)
                } else {
                    review(page, ui, area)
                };
            });
        });
        result
    }

    fn click(ctx: &Context, page: &mut Catalog, x: f32, y: f32) -> Action {
        let pos = pos2(x, y);
        let _ = draw(ctx, page, vec![Event::PointerMoved(pos)]);
        let down = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        assert_eq!(draw(ctx, page, vec![down(true)]), Action::None);
        draw(ctx, page, vec![down(false)])
    }

    #[test]
    fn review_row_actions_keep_original_indices_and_discard_is_not_immediate() {
        let ctx = Context::default();
        let _brand = crate::ui::setup(&ctx);
        let mut page = sample();
        draw(&ctx, &mut page, vec![]);
        assert_eq!(click(&ctx, &mut page, 270., 119.), Action::Find(4));
        assert_eq!(click(&ctx, &mut page, 682., 179.), Action::Find(82));
        assert_eq!(click(&ctx, &mut page, 683., 429.), Action::Merge);
        assert_eq!(click(&ctx, &mut page, 710., 20.), Action::None);
        assert!(dismiss_confirm(&ctx));
    }

    fn alternate() -> Catalog {
        let mut page = sample();
        page.repair_index = Some(4);
        page.hits.push(serde_json::from_value(serde_json::json!({
            "title":"短篇","author":"示例","source":"第二版","url":"https://example.invalid/0","sourceId":1
        })).unwrap());
        page.selected = Some(0);
        page
    }

    #[test]
    fn last_suggestion_and_a_filtered_chapter_remain_clickable() {
        let ctx = Context::default();
        let _brand = crate::ui::setup(&ctx);
        let mut page = alternate();
        page.toc = (1..=1500).map(|i| format!("第{i}章")).collect();
        page.toc[944].push_str(" 小路");
        page.recommended = Some(1499);
        draw(&ctx, &mut page, vec![]);
        assert_eq!(click(&ctx, &mut page, 80., 371.), Action::Preview(1499));
        assert_eq!(click(&ctx, &mut page, 110., 110.), Action::None);
        draw(&ctx, &mut page, vec![Event::Text("小路".into())]);
        assert_eq!(click(&ctx, &mut page, 80., 158.), Action::Preview(944));
        assert_eq!(click(&ctx, &mut page, 202., 69.), Action::Preview(1499));
        assert_eq!(click(&ctx, &mut page, 80., 371.), Action::Preview(1499));
    }

    #[test]
    fn chapter_must_be_previewed_before_applying() {
        let ctx = Context::default();
        let _brand = crate::ui::setup(&ctx);
        let mut page = alternate();
        page.toc = vec!["序".into(), "小路".into(), "归来".into()];
        draw(&ctx, &mut page, vec![]);
        assert_eq!(click(&ctx, &mut page, 683., 429.), Action::None);
        assert_eq!(click(&ctx, &mut page, 100., 198.), Action::Preview(1));
        page.preview = Some(
            serde_json::from_value(serde_json::json!({
                "title":"短篇","total":3,"chapter":1,"heading":"小路","text":"小路边开满鲜花。"
            }))
            .unwrap(),
        );
        assert_eq!(click(&ctx, &mut page, 683., 429.), Action::Fill);
        assert_eq!(click(&ctx, &mut page, 47., 19.), Action::Results);
        assert_eq!(click(&ctx, &mut page, 708., 19.), Action::Review);
    }

    #[test]
    fn directory_search_preserves_unfiltered_indices() {
        let toc = vec![
            "序章".to_owned(),
            "第二章 归来".to_owned(),
            "Part A".to_owned(),
            "尾声".to_owned(),
        ];
        let mut dir = Directory::default();
        for (keyword, expected) in [
            (" 归来 ", vec![1]),
            ("part a", vec![2]),
            ("4", vec![3]),
            ("章", vec![0, 1]),
            ("无此章节", vec![]),
            ("", vec![]),
        ] {
            dir.query = keyword.to_owned();
            dir.filter(&toc);
            assert_eq!(dir.filtered, expected);
        }
    }

    #[test]
    fn scroll_offsets_reach_both_ends_of_long_directories() {
        assert_eq!(offset(0, 1500, 321.), 0.);
        assert_eq!(offset(1499, 1500, 321.), 1500. * ROW - 321.);
        assert_eq!(offset(777, 1500, 320.), 777.5 * ROW - 160.);
        assert_eq!(offset(1, 2, 422.), 0.);
    }

    #[test]
    fn dismissing_discard_does_not_consume_a_second_escape() {
        let ctx = Context::default();
        let opener = Id::new("discard-button");
        ctx.data_mut(|d| d.insert_temp(Id::new(DISCARD), opener));
        assert!(dismiss_confirm(&ctx));
        assert_eq!(ctx.memory(|m| m.focused()), Some(opener));
        assert!(!dismiss_confirm(&ctx));
    }
}
