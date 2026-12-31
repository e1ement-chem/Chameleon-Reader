//! A single So Novel catalogue. Search and reading positions are independent.
use super::*;
use crate::app::sonovel::{Catalog, Op};

#[path = "merge_view.rs"]
mod merge_view;
use merge_view::Action as ReviewAction;

pub(in crate::ui) fn dismiss_source_search(a: &mut Editor) -> bool {
    if merge_view::dismiss_confirm(&a.ctx) {
        return true;
    }
    if a.catalog.merging() {
        return true;
    }
    if a.catalog.pending.is_some() && a.catalog.repair_index.is_some() {
        if a.catalog.selected.is_some() {
            a.catalog.back();
        } else {
            a.catalog.reset_repair();
        }
        return true;
    }
    let page = &mut a.catalog;
    // Leaving the tab doesn't cancel a download the user deliberately started.
    if page.op() == Some(Op::Download) {
        return false;
    }
    if page.selected.is_some() {
        page.back();
        return true;
    }
    if page.busy() {
        page.stop();
        return true;
    }
    false
}

pub(in crate::ui) fn sources(a: &mut Editor, ui: &mut Ui, area: Rect) {
    let w = area.width().min(1110.);
    let frame = Rect::from_center_size(area.center(), vec2(w, area.height()));
    a.catalog.restore_once();
    let body = frame.with_max_y(frame.bottom() - 46.);
    let page = &mut a.catalog;
    page.pending_unseen = false;
    let mut path = None;
    if page.pending.is_some() {
        let action = if page.repair_index.is_none() {
            merge_view::review(page, ui, body)
        } else if page.selected.is_none() {
            search(page, ui, body);
            ReviewAction::None
        } else {
            merge_view::chapters(page, ui, body)
        };
        if !page.merging() {
            match action {
                ReviewAction::None => {}
                ReviewAction::Find(i) => page.find_replacement(i),
                ReviewAction::Review => page.reset_repair(),
                ReviewAction::Results => page.back(),
                ReviewAction::Preview(i) => page.lookup_chapter(i, ui.ctx()),
                ReviewAction::Fill => page.fill(ui.ctx()),
                ReviewAction::Merge => page.merge(ui.ctx()),
                ReviewAction::Discard => page.discard(ui.ctx()),
            }
        }
    } else if page.selected.is_none() {
        path = search(page, ui, body);
    } else if preview(page, ui, body) {
        path = page.saved.as_ref().map(|b| b.path.clone());
    }
    download_location(a, ui, frame.with_min_y(body.bottom() + 6.));
    if let Some(path) = path {
        a.reclaim_reader();
        a.dialog = Dialog::Library;
        a.lookup.shelf.clear();
        a.open_path(path);
    }
}

fn download_location(a: &mut Editor, ui: &mut Ui, r: Rect) {
    let c = palette();
    let current = a.catalog.destination();
    let locked = a.catalog.merging() || a.catalog.op() == Some(Op::Download);
    rule(ui, r.left(), r.top(), r.width());
    let mid = r.center().y + 2.;
    label(ui, pos2(r.left(), mid), LEFT, "保存至", reg(13.), c.muted);
    let mut end = r.right();
    if !locked {
        end -= 76.;
        if btn(
            ui,
            rect(end, mid - 16., 76., 32.),
            "download-folder",
            "",
            "更改目录",
            Kind::Flat,
        )
        .clicked()
        {
            let dir = a.file_picker(|picker| {
                let p = if current.is_dir() {
                    picker.set_directory(&current)
                } else {
                    picker
                };
                p.set_title("选择下载目录").pick_folder()
            });
            if let Some(path) = dir
                && let Err(e) = a.set_download_folder(Some(path))
            {
                a.notify(format!("目录未保存 · {e}"), true);
            }
        }
        if a.catalog.folder.is_some() {
            end -= 84.;
            if btn(
                ui,
                rect(end, mid - 16., 84., 32.),
                "default-folder",
                "",
                "恢复默认",
                Kind::Flat,
            )
            .clicked()
                && let Err(e) = a.set_download_folder(None)
            {
                a.notify(e.to_string(), true);
            }
        }
    }
    let area = rect(r.left() + 50., mid - 17., end - r.left() - 62., 34.);
    let path = current.to_string_lossy();
    let hit = ui
        .interact(area, ui.id().with("open-downloads"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(format!("打开目录\n{path}"));
    clip_text(
        ui,
        area,
        &path,
        reg(13.),
        if hit.hovered() { c.accent } else { c.label },
    );
    if hit.clicked() {
        let open = || -> std::io::Result<()> {
            if !current.is_absolute() {
                return Err(std::io::Error::other("下载目录不可用"));
            }
            std::fs::create_dir_all(&current)?;
            let root = std::env::var_os("WINDIR")
                .ok_or_else(|| std::io::Error::other("找不到资源管理器"))?;
            std::process::Command::new(std::path::PathBuf::from(root).join("explorer.exe"))
                .arg(&current)
                .spawn()?;
            Ok(())
        };
        if let Err(e) = open() {
            a.notify(format!("打开目录失败 · {e}"), true);
        }
    }
}
fn result_line(ui: &mut Ui, bounds: Rect, text: &str, font: FontId, color: Color32) {
    // Truncated labels provide the full value on hover without taking row clicks.
    let mut line = ui.new_child(
        UiBuilder::new()
            .max_rect(bounds)
            .layout(Layout::left_to_right(Align::Center)),
    );
    line.set_clip_rect(ui.clip_rect().intersect(bounds));
    line.add(
        Label::new(RichText::new(text).font(font).color(color))
            .selectable(false)
            .truncate(),
    );
}

fn search(page: &mut Catalog, ui: &mut Ui, r: Rect) -> Option<std::path::PathBuf> {
    let c = palette();
    let repair = page.repair_index.is_some();
    let initial = !page.submitted && !repair;
    let w = if initial {
        r.width().min(660.)
    } else {
        r.width()
    };
    let x = r.center().x - w * 0.5;
    let y = if initial {
        r.center().y - 74.
    } else {
        r.top() + 3.
    };
    label(
        ui,
        pos2(x, y + 14.),
        LEFT,
        if repair {
            "查找其他版本"
        } else {
            "书源搜索"
        },
        bold(if initial { 23. } else { 20. }),
        c.text,
    );
    if repair {
        if btn(
            ui,
            rect(x + w - 124., y, 124., 34.),
            "go-review",
            "prev",
            "待合并清单",
            Kind::Plain,
        )
        .clicked()
        {
            page.reset_repair();
            return None;
        }
    } else {
        label(
            ui,
            pos2(x + w, y + 15.),
            RIGHT,
            "So Novel",
            reg(14.),
            c.muted,
        );
    }
    let submit = ui.input(|i| {
        i.key_pressed(Key::Enter)
            && !i
                .raw
                .events
                .iter()
                .any(|event| matches!(event, Event::Ime(_)))
    });
    let input = lookup_view::aligned_input(
        ui,
        rect(x, y + 48., w - 105., 40.),
        &mut page.input,
        "输入书名或作者",
        Align::Center,
    );
    if std::mem::take(&mut page.focus_query) {
        lookup_view::focus_query(&input, &page.input);
    }
    let field = ui.id().with("source-first-focus");
    if initial
        && !ui
            .ctx()
            .data(|d| d.get_temp::<bool>(field).unwrap_or(false))
    {
        input.request_focus();
        ui.ctx().data_mut(|d| d.insert_temp(field, true));
    }
    let long = page.input.trim().chars().count() > 120;
    let button = rect(x + w - 94., y + 48., 94., 40.);
    let downloading = page.op() == Some(Op::Download);
    if page.busy() {
        if btn(
            ui,
            button,
            "cancel-search",
            "",
            if downloading {
                "取消下载"
            } else {
                "停止"
            },
            Kind::Plain,
        )
        .clicked()
        {
            page.stop();
            if page.hits.is_empty() {
                page.error = Some("已停止搜索".into());
            }
        }
    } else {
        let mut tools = sub_ui(ui, button, "search-action");
        let ready = !long && !page.input.trim().is_empty();
        if !ready {
            tools.disable();
        }
        let go = btn(&mut tools, button, "submit", "", "搜索", Kind::Main);
        if ready && (go.clicked() || submit && input.lost_focus()) {
            page.submit(Op::Search, 0, ui.ctx());
            return None;
        }
    }
    let (message, tone) = if downloading {
        let msg = page.progress_text();
        (msg, c.accent)
    } else if long {
        ("关键词最多 120 个字符".into(), c.caution)
    } else if let Some(msg) = &page.error {
        (msg.clone(), c.caution)
    } else if page.busy() {
        (
            if page.hits.is_empty() {
                "正在搜索…".to_owned()
            } else {
                format!("已找到 {} 条，继续搜索中…", page.hits.len())
            },
            c.accent,
        )
    } else if let Some(path) = page.merged_path.as_ref() {
        if btn(
            ui,
            rect(x + w - 106., y + 99., 106., 33.),
            "open-merged",
            "book",
            "打开阅读",
            Kind::Tint,
        )
        .clicked()
        {
            return Some(path.clone());
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        (format!("已合并，已加入书架    {name}"), c.accent)
    } else if repair && !page.submitted {
        let title = page
            .pending
            .as_ref()
            .and_then(|p| {
                p.missing
                    .iter()
                    .find(|m| Some(m.index) == page.repair_index)
            })
            .map_or("", |m| m.heading.as_str());
        (format!("待补    {title}"), c.muted)
    } else if initial {
        (String::new(), c.muted)
    } else if page.hits.is_empty() {
        ("没有匹配的书目，试试书名中的几个字。".into(), c.label)
    } else {
        (format!("{} 条结果", page.hits.len()), c.label)
    };
    let status = rect(
        x,
        y + 102.,
        if page.merged_path.is_some() {
            w - 117.
        } else {
            w
        },
        26.,
    );
    clip_text(ui, status, &message, reg(13.5), tone);
    if downloading {
        ui.interact(status, ui.id().with("progress-stats"), Sense::hover())
            .on_hover_text(page.progress_tip());
    }
    if page.hits.is_empty() {
        return None;
    }
    let list = r.with_min_y(y + 139.);
    let mut child = sub_ui(ui, list, "catalogue-list");
    let mut scroll = ScrollArea::vertical()
        .id_salt("source-results")
        .auto_shrink([false, false]);
    if std::mem::take(&mut page.reset_list) {
        scroll = scroll.vertical_scroll_offset(0.);
    }
    let mut choice = None;
    child.spacing_mut().item_spacing.y = 0.;
    scroll.show_rows(&mut child, 76., page.hits.len(), |ui, range| {
        page.details(range.clone(), ui.ctx());
        for i in range {
            let item = &page.hits[i];
            let (row, _) =
                ui.allocate_exact_size(vec2(ui.available_width() - 8., 76.), Sense::hover());
            let x = row.left() + 10.;
            let end = row.right() - 6.;
            let center = row.center().y;
            let down = rect(end - 88., center - 17., 88., 34.);
            let read = rect(down.left() - 80., center - 17., 72., 34.);
            let details = rect(
                row.left(),
                row.top(),
                read.left() - row.left() - 6.,
                row.height(),
            );
            let hit = ui.interact(
                details,
                ui.id().with(("source-row", i)),
                if downloading {
                    Sense::hover()
                } else {
                    Sense::click()
                },
            );
            rule(ui, row.left(), row.top(), row.width());
            if hit.hovered() && !downloading {
                ui.painter().rect_filled(row.shrink(1.), 7, c.hover);
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            let measuring = item.checked && page.metadata_pending();
            let placeholder = if measuring { "…" } else { "未提供" };
            let total = if item.total == 0 {
                format!("章节 {placeholder}")
            } else {
                format!("共 {} 章", item.total)
            };
            let size = if item.size.is_empty() {
                format!("大小 {placeholder}")
            } else {
                item.size.clone()
            };
            let meta = read.left() - 143.;
            let content_width = (meta - x - 14.).max(0.);
            let stacked = content_width < 470.;
            let title_width = if stacked {
                content_width
            } else {
                (content_width * 0.43).round()
            };
            let author = if item.author.trim().is_empty() {
                item.source.clone()
            } else {
                format!("{}    ·    {}", item.author, item.source)
            };
            let author = if item.capacity > 0 {
                format!("{author}   ·   {} 路上限", item.capacity)
            } else {
                author
            };
            result_line(
                ui,
                rect(
                    x,
                    center - if stacked { 32. } else { 26. },
                    title_width,
                    22.,
                ),
                &item.title,
                bold(15.),
                c.text,
            );
            result_line(
                ui,
                rect(
                    x,
                    center + if stacked { -10. } else { 1. },
                    title_width,
                    20.,
                ),
                &author,
                reg(13.),
                c.muted,
            );
            let latest = if item.latest.trim().is_empty() {
                placeholder
            } else {
                item.latest.trim()
            };
            if stacked {
                result_line(
                    ui,
                    rect(x, center + 11., content_width, 20.),
                    &format!("最新章节  {latest}"),
                    reg(13.),
                    c.label,
                );
            } else {
                let left = x + title_width + 18.;
                let width = content_width - title_width - 18.;
                clip_text(
                    ui,
                    rect(left, center - 24., width, 22.),
                    "最新章节",
                    reg(13.),
                    c.muted,
                );
                result_line(
                    ui,
                    rect(left, center + 1., width, 22.),
                    latest,
                    reg(13.5),
                    c.label,
                );
            }
            clip_text(
                ui,
                rect(meta, center - 24., 134., 22.),
                &total,
                reg(13.5),
                c.label,
            );
            clip_text(
                ui,
                rect(meta, center + 1., 134., 22.),
                &size,
                reg(13.),
                c.muted,
            );
            focus_ring(ui, &hit);
            let mut actions = sub_ui(ui, read.union(down), &format!("search-buttons-{i}"));
            if downloading {
                actions.disable();
            }
            if repair {
                if btn(&mut actions, down, ("pick", i), "", "选章节", Kind::Tint).clicked()
                    || hit.clicked()
                {
                    choice = Some((i, Op::Toc));
                }
                continue;
            }
            if btn(&mut actions, read, ("read", i), "", "试读", Kind::Plain).clicked()
                || hit.clicked()
            {
                choice = Some((i, Op::Preview));
            }
            let caption = if page.downloading == Some(i) {
                "下载中"
            } else if item.local.is_some() {
                "打开"
            } else {
                "下载"
            };
            if btn(&mut actions, down, ("download", i), "", caption, Kind::Tint).clicked() {
                choice = Some((i, Op::Download));
            }
            if page.downloading == Some(i)
                && let Some((done, total)) = page.progress
            {
                ui.painter().rect_filled(
                    rect(
                        x,
                        row.bottom() - 3.,
                        (end - x) * done as f32 / total as f32,
                        3.,
                    ),
                    2,
                    c.solid,
                );
            }
        }
    });
    if let Some((i, op)) = choice {
        if op == Op::Download {
            if let Some(path) = page.hits[i].local.clone().filter(|f| f.is_file()) {
                return Some(path);
            }
            page.hits[i].local = None;
            page.downloading = Some(i);
        } else {
            page.selected = Some(i);
            page.preview = None;
            page.saved = None;
        }
        page.submit(op, 0, ui.ctx());
    }
    None
}

fn preview(page: &mut Catalog, ui: &mut Ui, r: Rect) -> bool {
    let c = palette();
    let top = r.top() + 1.;
    let back = rect(r.left(), top, 88., 36.);
    let downloading = page.op() == Some(Op::Download);
    if !downloading && btn(ui, back, "back", "prev", "返回", Kind::Flat).clicked() {
        page.back();
        return false;
    }
    let Some(hit) = page.selected.and_then(|i| page.hits.get(i)) else {
        return false;
    };
    let Some(chapter) = page.preview.as_ref() else {
        label(
            ui,
            pos2(r.center().x, r.center().y - 48.),
            MID,
            if page.error.is_some() {
                "暂时无法试读"
            } else {
                "正在读取章节…"
            },
            bold(18.),
            c.text,
        );
        if let Some(msg) = &page.error {
            clip_text(
                ui,
                rect(r.left() + 16., r.center().y - 17., r.width() - 32., 32.),
                msg,
                reg(14.),
                c.label,
            );
            if btn(
                ui,
                Rect::from_center_size(r.center() + vec2(0., 56.), vec2(110., 38.)),
                "retry",
                "",
                "重新加载",
                Kind::Tint,
            )
            .clicked()
            {
                page.submit(Op::Preview, 0, ui.ctx());
            }
        }
        return false;
    };
    let title = if chapter.title.is_empty() {
        &hit.title
    } else {
        &chapter.title
    };
    let author = if chapter.author.is_empty() {
        &hit.author
    } else {
        &chapter.author
    };
    let start = if downloading {
        r.left()
    } else {
        back.right() + 10.
    };
    let end = r.right() - 180.;
    clip_text(
        ui,
        rect(start, top, end - start, 33.),
        title,
        bold(18.),
        c.text,
    );
    let by = if author.is_empty() {
        hit.source.clone()
    } else {
        format!("{}    ·    {}", author, hit.source)
    };
    clip_text(
        ui,
        rect(start, top + 32., end - start, 22.),
        &by,
        reg(13.),
        c.muted,
    );
    let action = rect(r.right() - 148., top + 5., 148., 38.);
    let mut command = None;
    let mut stop = false;
    let loading = page.op() == Some(Op::Preview);
    if downloading {
        stop = btn(ui, action, "stop-download", "", "取消下载", Kind::Plain).clicked();
    } else if page.saved.is_some() {
        if btn(ui, action, "read-saved", "book", "打开书架阅读", Kind::Main).clicked() {
            return true;
        }
    } else if !loading && btn(ui, action, "download", "", "下载并加入书架", Kind::Main).clicked()
    {
        command = Some((Op::Download, 0));
    }
    let y = top + 66.;
    let width = (r.width() - 48.).min(720.);
    let left = r.center().x - width * 0.5;
    rule(ui, r.left(), y, r.width());
    let text_area = rect(left, y + 14., width, r.bottom() - y - 81.);
    let mut body = sub_ui(ui, text_area, "catalogue-text");
    let mut scroll = ScrollArea::vertical()
        .id_salt("chapter-preview")
        .auto_shrink([false, false]);
    if std::mem::take(&mut page.reset_scroll) {
        scroll = scroll.vertical_scroll_offset(0.);
    }
    scroll.show(&mut body, |ui| {
        ui.set_max_width(width - 22.);
        if chapter.chapter == 0 && !chapter.intro.trim().is_empty() {
            ui.label(
                RichText::new(chapter.intro.chars().take(480).collect::<String>())
                    .font(reg(13.5))
                    .color(c.muted),
            );
            ui.add_space(14.);
        }
        ui.label(
            RichText::new(&chapter.heading)
                .font(bold(20.))
                .color(c.text),
        );
        ui.add_space(10.);
        ui.spacing_mut().item_spacing.y = 9.;
        for paragraph in chapter.text.lines().filter(|s| !s.trim().is_empty()) {
            ui.label(
                RichText::new(paragraph)
                    .font(reg(16.))
                    .line_height(Some(26.))
                    .color(c.text),
            );
        }
        ui.add_space(16.);
    });
    let bottom = r.bottom() - 41.;
    rule(ui, r.left(), bottom - 12., r.width());
    if downloading {
        let (n, total) = page.progress.unwrap_or((0, 0));
        let status = page.progress_text();
        let caption = rect(r.left(), bottom, r.width() - 10., 32.);
        clip_text(ui, caption, &status, reg(14.), c.accent);
        ui.interact(caption, ui.id().with("preview-stats"), Sense::hover())
            .on_hover_text(page.progress_tip());
        if total > 0 {
            let bar = rect(r.left(), bottom - 12., r.width(), 4.);
            ui.painter().rect_filled(bar, 2, c.border);
            ui.painter().rect_filled(
                rect(
                    bar.left(),
                    bar.top(),
                    bar.width() * n as f32 / total as f32,
                    4.,
                ),
                2,
                c.solid,
            );
        }
    } else if loading {
        label(
            ui,
            r.left_bottom() - vec2(0., 23.),
            LEFT,
            "正在翻章…",
            reg(14.),
            c.muted,
        );
    } else {
        let prev = rect(r.right() - 196., bottom, 94., 35.);
        let next = rect(r.right() - 94., bottom, 94., 35.);
        let summary = if let Some(msg) = &page.error {
            msg.clone()
        } else {
            let status = if page.saved.is_some() {
                "已加入书架    ·    "
            } else {
                ""
            };
            format!("{status}第 {} / {} 章", chapter.chapter + 1, chapter.total)
        };
        let info = rect(r.left(), bottom, prev.left() - r.left() - 12., 35.);
        clip_text(
            ui,
            info,
            &summary,
            reg(13.5),
            if page.error.is_some() {
                c.caution
            } else {
                c.muted
            },
        );
        if page.error.is_some() {
            ui.interact(info, ui.id().with("detail"), Sense::hover())
                .on_hover_text(&summary);
        }
        if chapter.chapter > 0 && btn(ui, prev, "previous", "", "上一章", Kind::Plain).clicked()
        {
            command = Some((Op::Preview, chapter.chapter - 1));
        }
        if chapter.chapter + 1 < chapter.total
            && btn(ui, next, "next", "", "下一章", Kind::Plain).clicked()
        {
            command = Some((Op::Preview, chapter.chapter + 1));
        }
    }
    if stop {
        page.stop();
        page.error = Some("已取消，未加入书架".into());
    }
    if let Some((op, n)) = command {
        page.submit(op, n, ui.ctx());
    }
    false
}
