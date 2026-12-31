//! The shelf and the location picker have independent scroll positions.
use super::*;
use crate::app::workspace;
#[path = "books/lookup_view.rs"]
mod lookup_view;
#[path = "novel_search.rs"]
mod novel_search;
#[path = "books/shelf_text.rs"]
mod shelf_text;
pub(in crate::ui) use novel_search::{dismiss_source_search, sources};

pub(crate) fn cover_id(key: Option<&str>) -> usize {
    match key {
        Some("builtin-journey") => 7,
        Some(k) => {
            k.bytes()
                .fold(0usize, |v, c| v.wrapping_mul(31) + c as usize)
                % 6
        }
        None => 2,
    }
}
pub(crate) fn library(a: &mut Editor, ui: &mut Ui) {
    if ui.input(|i| i.modifiers.command && !i.modifiers.alt && i.key_pressed(Key::T)) {
        a.show_toc();
    }
    // A clicked chapter is immediately replaced by the preview. A double
    // click must still accept that chapter, not the new control under it.
    let click = ui.input(|i| {
        i.pointer
            .button_clicked(PointerButton::Primary)
            .then(|| i.pointer.interact_pos())
            .flatten()
    });
    if let Some(point) = click
        && let Some(last) = a.lookup.preview.picked.take()
        && point.distance(Pos2::from(last)) <= 5.
        && ui.input(|i| i.pointer.button_double_clicked(PointerButton::Primary))
        && !a.book_loading
    {
        a.start_at_preview();
        return;
    }
    let full = ui.max_rect();
    let split = (full.width() * 0.355)
        .round()
        .clamp(204., 346.)
        .min(full.width() * 0.43);
    let left = rect(full.left(), full.top(), split - 22., full.height());
    let right = rect(
        full.left() + split + 23.,
        full.top(),
        full.width() - split - 23.,
        full.height(),
    );
    let x = full.left() + split;
    ui.painter().vline(
        x,
        full.top()..=full.bottom(),
        Stroke::new(1., palette().border),
    );
    let mut list = sub_ui(ui, left, "shelf-list");
    let mut toc = sub_ui(ui, right, "shelf-content");
    let total = workspace::CLASSICS.len() + a.config.shelf.len();
    let (heading, _) = list.allocate_exact_size(vec2(left.width(), 38.), Sense::hover());
    let import = rect(heading.right() - 90., heading.top(), 90., 34.);
    clip_text(
        &list,
        heading.with_max_x(import.left() - 6.),
        &format!("书架   {total}"),
        bold(16.),
        palette().text,
    );
    if btn(&mut list, import, "book-import", "plus", "导入", Kind::Tint)
        .on_hover_text("导入书籍")
        .clicked()
    {
        a.import();
        return;
    }
    let mut choose = None;
    let mut remove = None;
    list.spacing_mut().item_spacing.y = 6.;
    let (search, _) = list.allocate_exact_size(vec2(left.width(), 34.), Sense::hover());
    let filter = lookup_view::input(&mut list, search, &mut a.lookup.shelf, "书名 / 作者 / 格式");
    if list.input(|i| i.modifiers.command && !i.modifiers.alt && i.key_pressed(Key::K)) {
        lookup_view::focus_query(&filter, &a.lookup.shelf)
    }
    let open_first = filter.lost_focus() && confirmed_enter(&list);
    let book_height = (list.available_height() / 6. - 6.).clamp(68., 80.);
    let mut shelf = ScrollArea::vertical()
        .id_salt("shelf")
        .max_height(list.available_height().max(32.))
        .auto_shrink([false, false]);
    if filter.changed() {
        a.view.forget_book = None;
        shelf = shelf.vertical_scroll_offset(0.);
    }
    let needle = a.lookup.shelf.trim().to_lowercase();
    shelf.show(&mut list, |ui| {
        let entries = a
            .config
            .shelf
            .iter()
            .map(|b| (b.key.as_str(), b.title.as_str(), b.len, Some(&b.path)))
            .chain(
                workspace::CLASSICS
                    .iter()
                    .map(|b| (b.key.as_str(), b.name.as_str(), b.chars, None)),
            );
        let mut empty = true;
        for (key, name, len, path) in entries {
            if !(needle.is_empty()
                || name.to_lowercase().contains(&needle)
                || workspace::classic(key).is_some_and(|b| b.author.contains(&needle))
                || path.is_none() && "内置".contains(&needle))
            {
                continue;
            }
            if empty && open_first && !needle.is_empty() {
                choose = Some((key.to_owned(), path.cloned()))
            }
            empty = false;
            let (r, _) = ui
                .allocate_exact_size(vec2(ui.available_width() - 4., book_height), Sense::hover());
            if !ui.is_rect_visible(r) {
                continue;
            }
            let current = a.book_key.as_deref() == Some(key);
            let confirm = a.view.forget_book.as_deref() == Some(key);
            let reserve = if path.is_some() { 36. } else { 0. };
            let hit = rect(
                r.left(),
                r.top(),
                r.width() - reserve,
                if confirm { 33. } else { r.height() },
            );
            let click = ui
                .interact(hit, ui.id().with(("read", key)), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand);
            ui.painter().rect_filled(
                r,
                9,
                if current {
                    palette().tint
                } else if click.hovered() || confirm {
                    palette().base
                } else {
                    palette().paper
                },
            );
            if click.has_focus() && !click.hovered() {
                ui.painter().rect_stroke(
                    r.shrink(1.),
                    8,
                    Stroke::new(1., palette().accent),
                    StrokeKind::Inside,
                );
            }
            let slim = r.width() < 232.;
            let cover_height = if slim { 44. } else { 56. };
            cover(
                ui,
                rect(
                    r.left() + 10.,
                    r.center().y - cover_height / 2.,
                    cover_height * 0.75,
                    cover_height,
                ),
                cover_id(Some(key)),
            );
            let start = r.left() + if slim { 52. } else { 66. };
            let remaining = (r.right() - start - 12. - reserve).max(18.);
            let len = if current { a.reader.text.len() } else { len };
            let offset = if current {
                a.reader.offset
            } else {
                *a.config.bookmarks.get(key).unwrap_or(&0)
            };
            let ratio = (offset as f32 / len.max(1) as f32).clamp(0., 1.);
            let title = path
                .and_then(|p| p.file_stem())
                .and_then(|s| s.to_str())
                .unwrap_or(name);
            clip_text(
                ui,
                rect(start, r.top() + 10., remaining, 23.),
                title,
                bold(14.),
                if current {
                    palette().emphasis
                } else {
                    palette().text
                },
            );
            if confirm {
                if r.width() >= 256. {
                    clip_text(
                        ui,
                        rect(start, r.top() + 37., r.width() - 192., 26.),
                        "清空进度？",
                        reg(12.),
                        palette().caution,
                    );
                }
                if btn(
                    ui,
                    rect(r.right() - 125., r.top() + 38., 54., 26.),
                    ("keep", key),
                    "",
                    "取消",
                    Kind::Plain,
                )
                .clicked()
                {
                    a.view.forget_book = None
                }
                if btn(
                    ui,
                    rect(r.right() - 64., r.top() + 38., 54., 26.),
                    ("forget", key),
                    "",
                    "移除",
                    Kind::Flat,
                )
                .on_hover_text("清除阅读进度和书签，保留本地文件")
                .clicked()
                {
                    remove = Some(key.to_owned());
                    a.view.forget_book = None
                }
                continue;
            }
            let kind = path
                .map(|p| {
                    p.extension()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_ascii_uppercase()
                })
                .unwrap_or_else(|| {
                    workspace::classic(key)
                        .map(|b| format!("{}  ·  {} 回", b.author, b.chapters))
                        .unwrap_or_else(|| "内置".into())
                });
            let amount = if len > 10000 {
                format!("{:.1} 万字", len as f32 / 10000.)
            } else {
                format!("{len} 字")
            };
            let detail = format!("{kind}  ·  {amount}");
            let pct = format!("{:.1}%", ratio * 100.);
            let text_width = |s: &str| {
                ui.painter()
                    .layout_no_wrap(s.to_string(), reg(12.), palette().label)
                    .size()
                    .x
            };
            let room = remaining - text_width(&pct) - 10.;
            let short = kind.split_whitespace().next().unwrap_or("");
            if let Some(caption) = [detail.as_str(), kind.as_str(), short]
                .into_iter()
                .find(|v| text_width(v) <= room)
            {
                clip_text(
                    ui,
                    rect(start, r.top() + 34., room, 19.),
                    caption,
                    reg(12.),
                    palette().label,
                );
            }
            label(
                ui,
                pos2(start + remaining, r.top() + 43.5),
                RIGHT,
                &pct,
                reg(12.),
                if current {
                    palette().emphasis
                } else {
                    palette().label
                },
            );
            let rail = rect(
                start,
                r.bottom() - (book_height * 0.17).min(book_height - 58.),
                remaining,
                3.,
            );
            ui.painter().rect_filled(rail, 2, palette().border);
            ui.painter().rect_filled(
                rect(start, rail.top(), remaining * ratio, 3.),
                2,
                palette().accent,
            );
            if click.on_hover_text(format!("{name}\n{detail}")).clicked() {
                choose = Some((key.to_string(), path.cloned()))
            }
            if path.is_some()
                && btn(
                    ui,
                    rect(r.right() - 36., r.center().y - 14., 28., 28.),
                    ("unlist", key),
                    "close",
                    "",
                    Kind::Flat,
                )
                .on_hover_text("移出书架")
                .clicked()
            {
                a.view.forget_book = Some(key.to_owned())
            }
        }
        if empty {
            ui.add_space(16.);
            field(ui, "没有匹配的书籍");
        }
    });
    let mut jump = None;
    let mut mark = None;
    let len = a.reader.text.len().max(1);
    let progress = |x: usize| 100. * x as f64 / len as f64;
    let at = a.shelf_position();
    let marked = a.marks().binary_search(&at).is_ok();
    let head = rect(right.left(), right.top(), right.width(), 34.);
    let mini = !a.return_to_reading;
    if mini
        && btn(
            &mut toc,
            rect(head.right() - 153., head.top(), 36., 32.),
            "open-mini",
            "panel",
            "",
            Kind::Flat,
        )
        .on_hover_text("自由模仿模式")
        .clicked()
    {
        pocket::enter(a);
        return;
    }
    clip_text(
        &toc,
        rect(
            head.left(),
            head.top(),
            head.width() - if mini { 160. } else { 116. },
            34.,
        ),
        &a.title,
        bold(16.),
        palette().text,
    );
    if a.config.remember
        && a.book_key.is_some()
        && btn(
            &mut toc,
            rect(head.right() - 108., head.top(), 108., 32.),
            "newmark",
            "bookmark",
            if marked {
                "移除书签"
            } else {
                "添加书签"
            },
            if marked { Kind::Tint } else { Kind::Flat },
        )
        .on_hover_text("标记选中的字")
        .clicked()
    {
        mark = Some(at)
    }
    let top = head.bottom() + 6.;
    let tab = if a.lookup.active {
        3
    } else if a.view.show_marks {
        2
    } else if a.lookup.preview.contents {
        1
    } else {
        0
    };
    let tabs = rect(right.left(), top, right.width(), 38.);
    let selected = sections(&mut toc, tabs, tab);
    if let Some(j) = selected {
        a.lookup.active = j == 3;
        a.lookup.focus = j == 3;
        if j == 3 {
            a.lookup.recenter()
        }
        a.view.show_marks = j == 2;
        a.lookup.preview.contents = j == 1;
        a.view.jump_toc = true;
    }
    let tab = selected.unwrap_or(tab);
    let bottom = right.bottom() - 38.;
    let slot = rect(
        right.left(),
        tabs.bottom() + 10.,
        right.width(),
        bottom - tabs.bottom() - 20.,
    );
    let mut accept = false;
    match tab {
        0 => {
            let area = rect(
                slot.left(),
                slot.top() + 32.,
                slot.width(),
                slot.height() - 32.,
            );
            let progress_row = rect(slot.left(), slot.top(), slot.width(), 24.);
            if let Some(pos) = seek_bar(a, &mut toc, progress_row, at) {
                a.preview_book_at(pos, 0);
            }
            accept = shelf_text::body(a, &mut toc, area);
        }
        3 => {
            if let Some(rank) = a.match_panel(&mut toc, slot)
                && !open_first
            {
                if confirmed_enter(&toc) {
                    a.open_match(rank);
                    return;
                }
                if let Some(pos) = a.lookup.position(rank) {
                    a.lookup.select(rank);
                    a.preview_book_at(pos, a.lookup.width());
                    a.lookup.preview.picked = click.map(|p| [p.x, p.y]);
                }
            }
        }
        _ => {
            let mut toc = sub_ui(&mut toc, slot, "shelf-locations");
            if !a.view.show_marks && a.chapters.len() > 5 {
                let (search, _) = toc.allocate_exact_size(vec2(right.width(), 34.), Sense::hover());
                if toc
                    .put(
                        search,
                        TextEdit::singleline(&mut a.view.toc_query)
                            .margin(Margin::symmetric(10, 6))
                            .hint_text("搜索章节"),
                    )
                    .changed()
                {
                    a.view.jump_toc = true
                }
            }
            let current = a.chapters.partition_point(|(off, _)| *off <= at);
            let query = a.view.toc_query.trim().to_lowercase();
            let matches = (!a.view.show_marks && !query.is_empty()).then(|| {
                a.chapters
                    .iter()
                    .enumerate()
                    .filter(|(_, (_, name))| name.to_lowercase().contains(&query))
                    .map(|(i, _)| i)
                    .collect::<Vec<_>>()
            });
            let rows = if a.view.show_marks {
                a.marks().len()
            } else {
                matches.as_ref().map_or(a.chapters.len(), Vec::len)
            };
            let height = toc.available_height().max(20.);
            let mut scroller = ScrollArea::vertical()
                .id_salt(("toc", &a.book_key, a.view.show_marks))
                .auto_shrink([false, false])
                .max_height(height);
            let row_h = 38.;
            if std::mem::take(&mut a.view.jump_toc) {
                let index = if a.view.show_marks {
                    a.marks().partition_point(|&v| v < at)
                } else {
                    let current = current.saturating_sub(1);
                    matches.as_ref().map_or(current, |filtered| {
                        filtered.partition_point(|&i| i < current)
                    })
                };
                scroller = scroller.vertical_scroll_offset(
                    ((row_h + toc.spacing().item_spacing.y) * index as f32 - height * 0.28).max(0.),
                )
            }
            if rows == 0 {
                let (b, _) = toc.allocate_exact_size(vec2(right.width(), height), Sense::hover());
                let info = match (a.view.show_marks, query.is_empty()) {
                    (true, _) => "还没有书签",
                    (false, true) => "本书没有目录",
                    _ => "没有匹配的章节",
                };
                clip_text(
                    &toc,
                    rect(b.left() + 4., b.top() + 12., b.width() - 8., 28.),
                    info,
                    reg(13.),
                    palette().label,
                )
            } else {
                scroller.show_rows(&mut toc, row_h, rows, |ui, range| {
                    for i in range {
                        let (off, title, active) = if a.view.show_marks {
                            let x = a.marks()[i];
                            let name = a
                                .reader
                                .text
                                .iter()
                                .skip(x)
                                .filter(|c| !c.is_whitespace())
                                .take(32)
                                .collect();
                            (x, name, x == at)
                        } else {
                            let j = matches.as_ref().map_or(i, |filtered| filtered[i]);
                            let (x, title) = &a.chapters[j];
                            (*x, title.clone(), current == j + 1)
                        };
                        let (b, _) = ui.allocate_exact_size(
                            vec2(ui.available_width() - 6., row_h),
                            Sense::hover(),
                        );
                        let hit = if a.view.show_marks {
                            rect(b.left(), b.top(), b.width() - 36., b.height())
                        } else {
                            b
                        };
                        let response = ui
                            .interact(hit, ui.id().with(("loc", off)), Sense::click())
                            .on_hover_cursor(CursorIcon::PointingHand);
                        ui.painter().rect_filled(
                            b,
                            6,
                            if active {
                                palette().tint
                            } else if response.hovered() {
                                palette().base
                            } else {
                                palette().paper
                            },
                        );
                        let fg = if active {
                            palette().accent
                        } else {
                            palette().text
                        };
                        clip_text(
                            ui,
                            rect(hit.left() + 12., b.top(), hit.width() - 92., b.height()),
                            &title,
                            if active { bold(13.5) } else { reg(13.5) },
                            fg,
                        );
                        label(
                            ui,
                            hit.right_center() - vec2(12., 0.),
                            RIGHT,
                            format!("{:.1}%", progress(off)),
                            reg(12.),
                            palette().label,
                        );
                        if response.on_hover_text(title).clicked() {
                            jump = Some(off)
                        }
                        if a.view.show_marks
                            && btn(
                                ui,
                                rect(b.right() - 34., b.top() + 3., 30., 30.),
                                ("remove-mark", off),
                                "close",
                                "",
                                Kind::Flat,
                            )
                            .on_hover_text("移除书签")
                            .clicked()
                        {
                            mark = Some(off)
                        }
                    }
                });
            }
        }
    }
    let at = a.shelf_position();
    let dirty = at != a.reader.offset;
    let mut x = right.left();
    let end = right.right();
    let compact = right.width() < 416.;
    if tab == 0 {
        for forward in [false, true] {
            let caption = if forward { "下一章" } else { "上一章" };
            let icon = if forward { "next" } else { "prev" };
            let w = if compact { 34. } else { 65. };
            let area = rect(x, bottom + 1., w, 36.);
            if let Some(pos) = a.preview_chapter(forward) {
                let shortcut = toc.input(|i| {
                    i.modifiers.command
                        && i.key_pressed(if forward { Key::PageDown } else { Key::PageUp })
                });
                if btn(
                    &mut toc,
                    area,
                    ("preview-chapter", forward),
                    if compact { icon } else { "" },
                    if compact { "" } else { caption },
                    Kind::Flat,
                )
                .on_hover_text(caption)
                .clicked()
                    || shortcut
                {
                    jump = Some(pos);
                }
            } else if compact {
                pict(&toc, area.center(), icon, palette().off)
            } else {
                label(&toc, area.center(), MID, caption, reg(13.), palette().muted)
            }
            x += w + 2.;
        }
        if dirty || a.return_position.is_some() {
            let (caption, pos) = if dirty {
                ("回到进度", a.reader.offset)
            } else {
                ("跳转前", a.return_position.unwrap())
            };
            if end - x >= 192.
                && btn(
                    &mut toc,
                    rect(x, bottom + 1., 76., 36.),
                    "return-saved",
                    "",
                    caption,
                    Kind::Flat,
                )
                .on_hover_text("预览原来的阅读位置")
                .clicked()
            {
                jump = Some(pos);
            }
        } else if end - x >= 265. {
            label(
                &toc,
                pos2(x + 13., bottom + 19.),
                LEFT,
                "点字选起点",
                reg(12.5),
                palette().muted,
            );
        }
        if !a.book_loading && !a.reader.text.is_empty() {
            accept |= btn(
                &mut toc,
                rect(end - 108., bottom, 108., 38.),
                "continue",
                "play",
                if a.return_to_reading && !dirty {
                    "继续阅读"
                } else {
                    "从这里读"
                },
                Kind::Main,
            )
            .on_hover_text(format!("从第 {} 个字开始", at + 1))
            .clicked();
        }
    } else {
        let location = a.chapters.partition_point(|(p, _)| *p <= at);
        let name = location
            .checked_sub(1)
            .map_or(a.title.as_str(), |i| a.chapters[i].1.as_str());
        clip_text(
            &toc,
            rect(x, bottom, end - x - 123., 37.),
            name,
            reg(13.),
            palette().label,
        );
        if btn(
            &mut toc,
            rect(end - 107., bottom, 107., 37.),
            "view-body",
            "book",
            "查看正文",
            Kind::Tint,
        )
        .clicked()
        {
            jump = Some(at);
        }
    }
    if let Some(off) = mark {
        a.toggle_mark(off)
    }
    if let Some(k) = remove {
        a.forget(&k)
    }
    if let Some((k, path)) = choose {
        if a.book_key.as_deref() == Some(&k) {
            a.show_shelf_body();
        } else if let Some(p) = path {
            a.open_path(p)
        } else {
            a.open_builtin(&k)
        }
        return;
    }
    if let Some(pos) = jump {
        a.preview_book_at(pos, 0);
        if matches!(tab, 1 | 2) {
            a.lookup.preview.picked = click.map(|p| [p.x, p.y]);
        }
        a.ctx.request_repaint();
    }
    if accept && !a.book_loading {
        a.start_at_preview();
    }
}

fn sections(ui: &mut Ui, b: Rect, active: usize) -> Option<usize> {
    let mut select = None;
    let width = (b.width() / 4.).min(78.);
    let c = palette();
    for (j, name) in ["正文", "目录", "书签", "搜索"].iter().enumerate() {
        let bounds = rect(b.left() + j as f32 * width, b.top(), width, b.height());
        let id = ui.id().with(("shelf-tab", j));
        let response = ui
            .interact(bounds, id, Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, j == active, *name)
        });
        if response.clicked() {
            select = Some(j)
        }
        if response.has_focus() && select.is_none() {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    id,
                    egui::EventFilter {
                        horizontal_arrows: true,
                        ..Default::default()
                    },
                )
            });
            let to = ui.input(|i| {
                if i.key_pressed(Key::ArrowLeft) {
                    Some((j + 3) % 4)
                } else if i.key_pressed(Key::ArrowRight) {
                    Some((j + 1) % 4)
                } else if i.key_pressed(Key::Home) {
                    Some(0)
                } else if i.key_pressed(Key::End) {
                    Some(3)
                } else {
                    None
                }
            });
            if let Some(next) = to {
                select = Some(next);
                let next_id = ui.id().with(("shelf-tab", next));
                ui.memory_mut(|m| m.request_focus(next_id));
            }
        }
        if response.hovered() {
            ui.painter().rect_filled(bounds.shrink(2.), 6, c.base);
        } else if response.has_focus() {
            ui.painter().rect_stroke(
                bounds.shrink(2.),
                6,
                Stroke::new(1., c.accent),
                StrokeKind::Inside,
            );
        }
        let on = j == active;
        label(
            ui,
            bounds.center(),
            MID,
            name,
            if on { bold(14.) } else { reg(14.) },
            if on { c.accent } else { c.label },
        );
        if on {
            ui.painter().rect_filled(
                rect(bounds.center().x - 14., bounds.bottom() - 2., 28., 2.),
                1,
                c.accent,
            );
        }
    }
    select
}

fn seek_bar(a: &Editor, ui: &mut Ui, r: Rect, at: usize) -> Option<usize> {
    let total = a.reader.text.len().saturating_sub(1).max(1);
    let c = palette();
    let compact = r.width() < 374.;
    let label_w = if compact {
        (r.width() * 0.44).min(142.)
    } else {
        (r.width() * 0.45).min(254.)
    };
    let chapter = a.chapters.partition_point(|(p, _)| *p <= at);
    let current = chapter
        .checked_sub(1)
        .map_or("正文", |j| a.chapters[j].1.as_str());
    clip_text(
        ui,
        rect(r.left(), r.top(), label_w - 8., r.height()),
        current,
        reg(12.5),
        c.label,
    );
    ui.interact(
        rect(r.left(), r.top(), label_w - 8., r.height()),
        ui.id().with("chapter-title"),
        Sense::hover(),
    )
    .on_hover_text(current);
    let start = r.left() + label_w + 6.;
    let end = r.right() - 79.;
    let bar = rect(start, r.center().y - 1.5, end - start, 3.);
    let mut result = None;
    let mut ratio = (at as f64 / total as f64).min(1.);
    if bar.width() > 15. {
        let drag = ui
            .interact(
                bar.expand2(vec2(5., 13.)),
                ui.id().with("seek"),
                Sense::click_and_drag(),
            )
            .on_hover_cursor(CursorIcon::PointingHand);
        if (drag.clicked() || drag.dragged())
            && let Some(pt) = drag.interact_pointer_pos()
        {
            ratio = ((pt.x - start) / bar.width()).clamp(0., 1.) as f64;
            result = Some((ratio * total as f64).round() as usize);
        }
        ui.painter().rect_filled(bar, 2, c.border);
        let fill = bar.width() * ratio as f32;
        ui.painter()
            .rect_filled(rect(start, bar.top(), fill, 3.), 2, c.accent);
        ui.painter().circle_filled(
            pos2(start + fill, r.center().y),
            if drag.hovered() || drag.dragged() {
                5.
            } else {
                4.
            },
            c.solid,
        );
    }
    let mut pct = ratio * 100.;
    let input = ui.put(
        rect(r.right() - 63., r.top() - 2., 63., 28.),
        DragValue::new(&mut pct)
            .range(0.0..=100.)
            .speed(0.1)
            .fixed_decimals(1)
            .suffix("%"),
    );
    if input.on_hover_text("拖动或输入百分比预览").changed() {
        result = Some((pct * total as f64 / 100.).round() as usize);
    }
    result
}
