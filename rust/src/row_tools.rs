//! Selection, editable spans and format transfer in the workbench.
//! Row identities are always document indices. Only Shift uses display order.
use super::*;
use chameleon::reader;
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct State {
    expanded: BTreeSet<usize>,
    selected: BTreeSet<usize>,
    anchor: Option<usize>,
    brush: Brush,
}

#[derive(Default)]
enum Brush {
    #[default]
    Inactive,
    Pick,
    Paint(Format),
}

#[derive(Clone)]
struct Format {
    source: usize,
    face: model::Face,
    latin: Option<model::Face>,
    latin_only: bool,
    color: model::Color,
    spacing: f64,
    align: model::Align,
    coherent: bool,
}

impl Format {
    fn read(l: &model::Line, i: usize) -> Self {
        let (face, latin, color) = reader::line_faces(l);
        Self {
            source: i,
            face,
            latin,
            latin_only: !l.text().chars().any(chameleon::fitting::han)
                && l.text().chars().any(|ch| ch.is_ascii_alphabetic()),
            color,
            spacing: l.fit.tracking + l.tune.tracking,
            align: l.tune.align.clone(),
            coherent: l.tune.coherent,
        }
    }

    fn apply(&self, line: &mut model::Line) {
        // Preserve each target's geometry, source alignment to the screenshot,
        // paragraph content, reading length, manual cuts, protection and emphasis.
        // A Chinese-only source cannot specify the Latin font of a bilingual
        // target. Conversely, a Latin-only source provides no Han family.
        let (family, latin) = if self.latin_only && line.text().chars().any(chameleon::fitting::han)
        {
            (reader::line_faces(line).0.family, Some(self.face.clone()))
        } else {
            (
                self.face.family.clone(),
                self.latin.clone().or_else(|| reader::line_faces(line).1),
            )
        };
        let t = &mut line.tune;
        t.family = family;
        t.size = self.face.size;
        t.weight = self.face.weight;
        t.mode = self.face.mode;
        t.latin = latin;
        t.color = Some(self.color);
        t.tracking = self.spacing - line.fit.tracking;
        t.align.clone_from(&self.align);
        t.coherent = self.coherent;
    }
}

impl State {
    pub(super) fn clear_tools(&mut self) {
        self.brush = Brush::Inactive;
        self.selected.clear();
        self.anchor = None;
    }
    pub(super) fn brushing(&self) -> bool {
        !matches!(self.brush, Brush::Inactive)
    }
    pub(super) fn grouped(&self) -> bool {
        self.selected.len() > 1
    }
    pub(super) fn marked(&self, i: usize) -> bool {
        self.selected.contains(&i)
    }

    fn targets(&self, i: usize) -> Vec<usize> {
        if self.marked(i) {
            self.selected.iter().copied().collect()
        } else {
            vec![i]
        }
    }
    fn extend(&mut self, current: Option<usize>, i: usize, m: Modifiers, order: &[usize]) {
        let ctrl = m.command || m.ctrl;
        if self.selected.is_empty()
            && let Some(row) = current
        {
            self.selected.insert(row);
        }
        let anchor = self.anchor.or(current).unwrap_or(i);
        let at = |j| order.iter().position(|&idx| idx == j);
        if m.shift
            && let Some((from, to)) = at(anchor).zip(at(i))
        {
            if !ctrl {
                self.selected.clear()
            }
            self.selected.extend(&order[from.min(to)..=from.max(to)]);
            self.anchor = Some(anchor);
        } else {
            if ctrl && self.selected.contains(&i) {
                self.selected.remove(&i);
            } else {
                if !ctrl {
                    self.selected.clear()
                }
                self.selected.insert(i);
            }
            self.anchor = Some(i);
        }
    }
}

pub(super) fn cancel(a: &mut Editor) -> bool {
    if !a.view.rows.brushing() && !a.view.rows.grouped() {
        return false;
    }
    a.view.rows.clear_tools();
    true
}

fn apply(a: &mut Editor, brush: &Format, targets: &[usize]) {
    stage::checkpoint(a);
    let mut changed = 0;
    for &i in targets {
        if i != brush.source
            && let Some(l) = a.doc.lines.get_mut(i)
        {
            brush.apply(l);
            changed += 1;
        }
    }
    if changed != 0 {
        a.change();
    }
}

fn take_format(a: &mut Editor, source: usize) {
    let style = Format::read(&a.doc.lines[source], source);
    if a.view.rows.grouped() {
        let targets: Vec<_> = a.view.rows.selected.iter().copied().collect();
        apply(a, &style, &targets);
        a.view.rows.brush = Brush::Inactive;
        return;
    }
    jump(a, source);
    a.view.drawer = false;
    a.view.rows.brush = Brush::Paint(style);
}

pub(super) fn select(a: &mut Editor, i: usize, m: Modifiers) {
    match &a.view.rows.brush {
        Brush::Pick => take_format(a, i),
        Brush::Paint(brush) => {
            let brush = brush.clone();
            if i != brush.source {
                apply(a, &brush, &[i]);
                jump(a, i);
                a.view.rows.brush = Brush::Paint(brush);
            }
        }
        Brush::Inactive => {
            let mut state = std::mem::take(&mut a.view.rows);
            let prior = a.view.selected.then_some(a.index);
            state.extend(prior, i, m, &ordered_rows(a));
            if let Some(focus) = state
                .selected
                .get(&i)
                .or_else(|| state.selected.last())
                .copied()
            {
                jump(a, focus);
            } else {
                a.view.end_selection()
            }
            a.view.rows = state;
            a.view.drawer = false;
        }
    }
}

pub(super) fn select_all(a: &mut Editor) {
    if a.doc.lines.is_empty() {
        return;
    }
    let i = a.index.min(a.doc.lines.len() - 1);
    jump(a, i);
    a.view.rows.selected.extend(0..a.doc.lines.len());
    a.view.rows.anchor = Some(i);
}

fn check_all(a: &mut Editor) {
    let on = a.doc.lines.iter().any(|l| !l.tune.enabled);
    stage::checkpoint(a);
    for l in &mut a.doc.lines {
        l.tune.enabled = on
    }
    a.view.range = None;
    a.change();
}

fn toggle_coherence(a: &mut Editor, i: usize) {
    let targets = a.view.rows.targets(i);
    let on = targets.iter().any(|&j| !a.doc.lines[j].tune.coherent);
    stage::checkpoint(a);
    for j in targets {
        a.doc.lines[j].tune.coherent = on
    }
    if !a.view.rows.grouped() || !a.view.rows.marked(i) {
        jump(a, i)
    }
    a.change();
}

fn toggle_row(a: &mut Editor, i: usize) {
    let on = !a.doc.lines[i].tune.enabled;
    stage::checkpoint(a);
    for j in a.view.rows.targets(i) {
        a.doc.lines[j].tune.enabled = on
    }
    if !a.view.rows.grouped() || !a.view.rows.marked(i) {
        jump(a, i)
    }
    a.change();
}

pub(super) fn rail(a: &mut Editor, ui: &mut Ui, r: Rect) {
    if a.view.drawer {
        screens::drawer(a, ui, r.shrink2(vec2(12., 10.)));
        return;
    }
    draw_header(a, ui, r);
    let mut top = r.top() + 81.;
    if a.view.range.is_some() && a.view.selected {
        top += fragment_controls(a, ui, rect(r.left() + 9., top, r.width() - 18., 117.));
    } else if a.view.block.is_some() {
        top += block_controls(a, ui, rect(r.left() + 9., top, r.width() - 18., 74.));
    }
    a.view.row_boxes.clear();
    if a.doc.lines.is_empty() {
        let p = pos2(r.center().x, top + 29.);
        label(ui, p, MID, "没有检测到文字", reg(13.5), palette().label);
        if btn(
            ui,
            Rect::from_center_size(p + vec2(0., 36.), vec2(160., 32.)),
            "empty-row",
            "",
            "手动分区（更准确）",
            Kind::Plain,
        )
        .clicked()
        {
            stage::begin_regions(a)
        }
        return;
    }
    let area = rect(
        r.left() + 6.,
        top,
        r.width() - 12.,
        (r.bottom() - top - 6.).max(0.),
    );
    if area.height() < 1. {
        return;
    }
    let mut list = sub_ui(ui, area, "line-list");
    list.spacing_mut().item_spacing = vec2(0., 0.);
    let order = ordered_rows(a);
    let follow = std::mem::take(&mut a.view.scroll_row);
    ScrollArea::vertical()
        .id_salt(("dock", a.view.score_order))
        .auto_shrink([false, false])
        .show(&mut list, |ui| {
            for i in order {
                let width = ui.available_width() - 6.;
                let (b, _) = ui.allocate_exact_size(vec2(width, 64.), Sense::hover());
                if follow && i == a.index {
                    ui.scroll_to_rect(b, None)
                }
                let shown = ui.is_rect_visible(b);
                if !shown && !a.view.rows.expanded.contains(&i) {
                    ui.add_space(2.);
                    continue;
                }
                let parts = reader::display_spans(&a.doc.lines[i], stage::row_for(a, i));
                if shown {
                    a.view.row_boxes.push((i, b));
                    draw_row(a, ui, b, i, parts.len() + a.doc.lines[i].icons.len())
                }
                if a.view.rows.expanded.contains(&i) {
                    draw_pieces(a, ui, width, i, parts);
                }
                ui.add_space(2.);
            }
        });
}

fn check(ui: &mut Ui, r: Rect, id: impl std::hash::Hash, on: bool, mixed: bool) -> Response {
    let res = ui
        .interact(r, ui.id().with(id), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    let c = palette();
    let mark = Rect::from_center_size(pos2(r.left() + 16., r.center().y), vec2(15., 15.));
    ui.painter().rect(
        mark,
        4,
        if on || mixed { c.solid } else { c.paper },
        Stroke::new(
            1.2,
            if on || mixed || res.hovered() {
                c.solid
            } else {
                c.muted
            },
        ),
        StrokeKind::Inside,
    );
    if on || mixed {
        pict(
            ui,
            mark.center(),
            if mixed { "minus" } else { "check" },
            c.on_solid,
        );
    }
    focus_ring(ui, &res);
    res
}

fn draw_header(a: &mut Editor, ui: &mut Ui, area: Rect) {
    let n = a.doc.lines.len();
    let c = palette();
    let enabled = a.doc.lines.iter().filter(|l| l.tune.enabled).count();
    let x = area.left() + 6.;
    let y = area.top() + 5.;
    let end = area.right() - 10.;
    let title = if a.view.rows.grouped() {
        format!("已选 {} 行", a.view.rows.selected.len())
    } else {
        "逐行管理".to_owned()
    };
    label(ui, pos2(x + 8., y + 16.), LEFT, title, bold(14.5), c.text);
    let sort = rect(end - 87., y, 87., 32.);
    a.view.score_sort_button = Some(sort);
    let caption = match a.view.score_order {
        1 => "匹配度 ↑",
        2 => "匹配度 ↓",
        _ => "匹配度 ↕",
    };
    if btn(
        ui,
        sort,
        "sort-score",
        "",
        caption,
        if a.view.score_order == 0 {
            Kind::Flat
        } else {
            Kind::Tint
        },
    )
    .on_hover_text("按匹配度排序，再点恢复原顺序")
    .clicked()
    {
        a.view.score_order = (a.view.score_order + 1) % 3;
        a.view.scroll_row = false;
    }
    if a.view.rows.grouped() {
        if btn(
            ui,
            rect(sort.left() - 76., y, 74., 32.),
            "clear-rows",
            "",
            "取消多选",
            Kind::Flat,
        )
        .clicked()
        {
            a.view.rows.clear_tools();
        }
    } else if !a.view.rows.expanded.is_empty()
        && btn(
            ui,
            rect(sort.left() - 76., y, 74., 32.),
            "fold-rows",
            "",
            "全部收起",
            Kind::Flat,
        )
        .clicked()
    {
        a.view.rows.expanded.clear();
    }

    let bar = y + 35.;
    if a.view.rows.brushing() {
        let text = match &a.view.rows.brush {
            Brush::Pick if a.view.rows.grouped() => "选择要复制格式的行".into(),
            Brush::Pick => "点一行取格式".into(),
            Brush::Paint(style) => format!("第 {} 行 → 点击目标行", style.source + 1),
            _ => unreachable!(),
        };
        let b = rect(x + 2., bar, end - x - 2., 32.);
        ui.painter().rect_filled(b, 7, c.tint);
        pict(ui, pos2(x + 18., bar + 16.), "paint-format", c.accent);
        clip_text(
            ui,
            rect(x + 35., bar, end - x - 107., 32.),
            &text,
            reg(13.),
            c.emphasis,
        );
        if btn(
            ui,
            rect(end - 66., bar, 66., 32.),
            "brush-end",
            "",
            if matches!(a.view.rows.brush, Brush::Paint(_)) {
                "完成"
            } else {
                "取消"
            },
            Kind::Flat,
        )
        .on_hover_text("退出格式刷   Esc")
        .clicked()
        {
            a.view.rows.brush = Brush::Inactive;
        }
    } else if n != 0 {
        let all = rect(x, bar, 64., 32.);
        if check(
            ui,
            all,
            "row-check-all",
            n == enabled,
            enabled != 0 && enabled < n,
        )
        .on_hover_text(if enabled == n {
            "全部显示原文"
        } else {
            "全部覆盖"
        })
        .clicked()
        {
            check_all(a);
        }
        label(ui, pos2(x + 32., bar + 16.), LEFT, "全选", reg(13.), c.text);
        clip_text(
            ui,
            rect(x + 66., bar, (end - x - 222.).max(0.), 32.),
            &format!("{enabled}/{n}"),
            reg(12.),
            c.muted,
        );
        if a.view.rows.grouped() {
            let uniform = a
                .view
                .rows
                .selected
                .iter()
                .all(|&i| a.doc.lines[i].tune.coherent);
            if btn(
                ui,
                rect(end - 155., bar, 61., 32.),
                "unify-selected",
                "",
                "一致性",
                if uniform { Kind::Tint } else { Kind::Flat },
            )
            .on_hover_text("一起切换所选行的一致性")
            .clicked()
            {
                toggle_coherence(a, a.index);
            }
        } else if a.view.selected
            && a.index < n
            && btn(
                ui,
                rect(end - 155., bar, 61., 32.),
                "row-edit",
                "",
                "编辑行",
                Kind::Flat,
            )
            .on_hover_text("编辑所选行   双击行文字")
            .clicked()
        {
            a.view.drawer = true;
        }
        if btn(
            ui,
            rect(end - 90., bar, 90., 32.),
            "format-brush",
            "paint-format",
            "格式刷",
            Kind::Plain,
        )
        .on_hover_text(if a.view.rows.grouped() {
            "再点来源行，套用到所选行"
        } else {
            "复制行格式，点击目标行套用。按 Esc 完成"
        })
        .clicked()
        {
            if a.view.selected && !a.view.rows.grouped() && a.index < n {
                take_format(a, a.index);
            } else {
                a.view.rows.brush = Brush::Pick;
            }
        }
    }
    rule(ui, x + 6., bar + 37., end - x - 7.);
}

fn draw_row(a: &mut Editor, ui: &mut Ui, b: Rect, i: usize, pieces: usize) {
    let l = &a.doc.lines[i];
    let state = &a.view.rows;
    let selected = state.marked(i) || a.view.selected && i == a.index;
    let hovered = ui.rect_contains_pointer(b);
    let c = palette();
    let source = matches!(&state.brush,Brush::Paint(format) if format.source==i);
    if selected || hovered || source {
        ui.painter()
            .rect_filled(b, 7, if selected || source { c.tint } else { c.base });
    }
    let top = b.top();
    let bottom = top + 32.;
    let x = b.left();
    let end = b.right();
    let on = l.tune.enabled;
    let checked = check(ui, rect(x, top, 32., 32.), ("row-check", i), on, false)
        .on_hover_text(if state.grouped() && state.marked(i) {
            if on {
                "保留所选行的原文"
            } else {
                "覆盖所选行"
            }
        } else if on {
            "显示原文，不占用进度"
        } else {
            "覆盖本行"
        })
        .clicked();
    let tools = rect(end - 32., top, 32., 32.);
    let copy = btn(
        ui,
        tools,
        ("copy-format", i),
        "paint-format",
        "",
        if source { Kind::Active } else { Kind::Flat },
    )
    .on_hover_text(if source {
        "结束格式刷"
    } else if state.grouped() {
        "以本行为来源，应用到所选行"
    } else {
        "取本行的格式，点其他行套用"
    })
    .clicked();
    let metric = rect(tools.left() - 63., top, 63., 32.);
    let score = display_score(l);
    let inspect = ui
        .interact(metric, ui.id().with(("inspect", i)), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(format!("原文重绘 {:.3}%  ·  查看差异", l.fit.exact * 100.));
    label(
        ui,
        metric.center(),
        MID,
        score_label(score),
        reg(12.),
        score_color(score),
    );
    focus_ring(ui, &inspect);
    let text = rect(x + 32., top, metric.left() - x - 34., 32.);
    let idx_width = if i < 99 { 23. } else { 31. };
    label(
        ui,
        text.left_center(),
        LEFT,
        format!("{:02}", i + 1),
        reg(11.),
        c.muted,
    );
    let content = rect(text.left() + idx_width, top, text.width() - idx_width, 32.);
    let original = if l.text().is_empty() {
        "空白行"
    } else {
        l.text()
    };
    clip_text(
        ui,
        content,
        original,
        if selected { bold(13.) } else { reg(13.) },
        if on { c.text } else { c.muted },
    );
    let title = ui
        .interact(text, ui.id().with(("row-select", i)), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(original);
    focus_ring(ui, &title);
    let open = state.expanded.contains(&i);
    let more = btn(
        ui,
        rect(x + 1., bottom, 63., 32.),
        ("expand", i),
        if open { "row-down" } else { "next" },
        &format!("{pieces}段"),
        if open { Kind::Tint } else { Kind::Flat },
    )
    .on_hover_text(if open {
        "收起字体段"
    } else {
        "展开字体段和图标"
    })
    .clicked();
    let row = a.page.visible_field(i);
    let count = row
        .filter(|r| !r.keep)
        .map_or(l.fit.positions.len(), |r| r.positions.len());
    let clipped = row.is_some_and(|r| r.clipped);
    let step = rect(end - 99., bottom, 99., 32.);
    let unify = rect(if on { step.left() } else { end } - 59., bottom, 55., 32.);
    let coherent = btn(
        ui,
        unify,
        ("coherent", i),
        "",
        "一致性",
        if l.tune.coherent {
            if selected { Kind::Active } else { Kind::Tint }
        } else {
            Kind::Flat
        },
    )
    .on_hover_text(if l.tune.coherent {
        "关闭行内统一，按原样式排版"
    } else {
        "统一字号、字重和间距，中英文分别用字"
    })
    .clicked();
    let sub = rect(x + 67., bottom, (unify.left() - x - 70.).max(0.), 32.);
    let hint = if !on {
        l.review.reason.map_or("显示原文", |r| r.title())
    } else if row.is_some_and(|r| r.keep) && a.config.reading.step == Step::Single {
        "单行模式"
    } else if let Some(row) = row.filter(|r| !r.keep) {
        row.text.as_str()
    } else {
        "未排入文字"
    };
    clip_text(
        ui,
        sub,
        hint,
        reg(11.8),
        if clipped || !on {
            c.caution
        } else if selected {
            c.emphasis
        } else {
            c.muted
        },
    );
    let subtitle = ui
        .interact(sub, ui.id().with(("row-sub", i)), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(hint);
    focus_ring(ui, &subtitle);
    let mut limit = None;
    if on {
        if clipped || hovered && !selected {
            ui.painter()
                .rect_filled(step.shrink2(vec2(2., 3.)), 6, c.workspace);
        }
        let value = if l.tune.limit == 0 {
            count
        } else {
            l.tune.limit
        };
        if btn(
            ui,
            rect(step.left(), bottom, 32., 32.),
            ("less", i),
            "minus",
            "",
            Kind::Flat,
        )
        .on_hover_text("减少字数")
        .clicked()
        {
            limit = Some(value.saturating_sub(1).max(1));
        }
        if btn(
            ui,
            rect(step.right() - 32., bottom, 32., 32.),
            ("more", i),
            "plus",
            "",
            Kind::Flat,
        )
        .on_hover_text("增加字数")
        .clicked()
        {
            limit = Some((value + 1).min(10000));
        }
        if btn(
            ui,
            rect(step.left() + 32., bottom, 35., 32.),
            ("count", i),
            "",
            &value.to_string(),
            Kind::Flat,
        )
        .on_hover_text(if clipped {
            format!("实际放入 {count} 字，点击恢复自动")
        } else {
            "恢复自动字数".to_string()
        })
        .clicked()
        {
            limit = Some(0);
        }
    }
    if checked {
        toggle_row(a, i)
    } else if copy {
        if source {
            a.view.rows.brush = Brush::Inactive
        } else if matches!(a.view.rows.brush, Brush::Paint(_)) {
            select(a, i, Modifiers::NONE)
        } else {
            take_format(a, i)
        }
    } else if inspect.clicked() {
        cancel(a);
        a.view.trace_line = Some(i);
        a.dialog = Dialog::Diagnostics;
    } else if more {
        if open {
            a.view.rows.expanded.remove(&i);
        } else {
            a.view.rows.expanded.insert(i);
        }
    } else if coherent {
        toggle_coherence(a, i)
    } else if let Some(value) = limit {
        stage::checkpoint(a);
        a.doc.lines[i].tune.limit = value;
        jump(a, i);
        a.change();
    } else if title.clicked() || subtitle.clicked() {
        let m = ui.input(|i| i.modifiers);
        if !a.view.rows.brushing()
            && (title.double_clicked() || subtitle.double_clicked())
            && !(m.ctrl || m.command || m.shift)
        {
            jump(a, i);
            a.view.drawer = true;
        } else {
            select(a, i, m);
        }
    }
}

fn draw_pieces(
    a: &mut Editor,
    ui: &mut Ui,
    width: f32,
    i: usize,
    parts: Vec<reader::DetectedSpan>,
) {
    let line = &a.doc.lines[i];
    let row = stage::row_for(a, i);
    let mut pieces: Vec<_> = parts
        .into_iter()
        .map(|s| {
            let r = s.rect;
            (r.x, Some(s), r)
        })
        .collect();
    pieces.extend(line.icons.iter().map(|icon| (icon.rect.x, None, icon.rect)));
    pieces.sort_by_key(|p| p.0);
    let text = row.map_or_else(|| line.text(), |r| r.text.as_str());
    let chars = text.chars().collect::<Vec<_>>();
    let c = palette();
    let mut requested = None;
    for (j, (_, piece, ink)) in pieces.into_iter().enumerate() {
        let (slot, _) = ui.allocate_exact_size(vec2(width, 34.), Sense::hover());
        if !ui.is_rect_visible(slot) {
            continue;
        }
        let hit_rect = rect(slot.left() + 19., slot.top() + 1., slot.width() - 22., 32.);
        let mut hit = ui
            .interact(hit_rect, ui.id().with(("piece", i, j)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let active = piece.as_ref().map_or_else(
            || a.view.block == Some(a.doc.icon_bounds(ink)),
            |part| a.view.selected && a.index == i && a.view.range == Some((part.start, part.end)),
        );
        if active || hit.hovered() {
            ui.painter()
                .rect_filled(hit_rect, 6, if active { c.tint } else { c.base });
        }
        let center = hit_rect.center().y;
        if let Some(part) = &piece {
            let sample = chars
                .get(part.start..part.end)
                .unwrap_or_default()
                .iter()
                .collect::<String>();
            let name = if sample.trim().is_empty() {
                "空白"
            } else {
                &sample
            };
            let swatch =
                Rect::from_center_size(hit_rect.left_center() + vec2(13., 0.), vec2(10., 10.));
            ui.painter().rect(
                swatch,
                3,
                Color32::from_rgb(part.color[0], part.color[1], part.color[2]),
                Stroke::new(1., c.off),
                StrokeKind::Outside,
            );
            let label_width = hit_rect.width() * 0.45;
            clip_text(
                ui,
                rect(hit_rect.left() + 27., center - 16., label_width - 30., 32.),
                name,
                reg(12.5),
                c.text,
            );
            let size = if part.face.size.fract().abs() < 0.05 {
                format!("{:.0}", part.face.size)
            } else {
                format!("{:.1}", part.face.size)
            };
            let side = hit_rect.left() + label_width;
            clip_text(
                ui,
                rect(side + 3., center - 16., hit_rect.right() - side - 44., 32.),
                &part.face.family,
                reg(11.8),
                c.muted,
            );
            label(
                ui,
                hit_rect.right_center() - vec2(6., 0.),
                Align2::RIGHT_CENTER,
                &size,
                reg(12.),
                c.muted,
            );
            hit = hit.on_hover_ui(|ui| {
                ui.label(name);
                let mixed = sample.chars().any(|c| c.is_ascii_alphabetic())
                    && sample.chars().any(chameleon::fitting::han);
                if mixed && let (main, Some(latin), _) = reader::line_faces(line) {
                    ui.label(format!("中文   {}   {} px", main.family, main.size));
                    ui.label(format!("英文   {}   {} px", latin.family, latin.size));
                } else {
                    ui.label(format!("{}   {} px", part.face.family, size));
                }
            });
        } else {
            pict(
                ui,
                hit_rect.left_center() + vec2(13., 0.),
                "lock",
                c.caution,
            );
            label(
                ui,
                hit_rect.left_center() + vec2(27., 0.),
                LEFT,
                "图标",
                reg(12.5),
                c.label,
            );
            label(
                ui,
                hit_rect.right_center() - vec2(6., 0.),
                Align2::RIGHT_CENTER,
                "保留",
                reg(11.5),
                c.muted,
            );
            hit = hit.on_hover_text("选择这个图标");
        }
        focus_ring(ui, &hit);
        if hit.clicked() {
            requested = Some((piece, ink))
        }
    }
    if let Some((piece, ink)) = requested {
        if a.view.rows.brushing() && piece.is_some() {
            select(a, i, Modifiers::default());
        } else if let Some(part) = piece {
            jump(a, i);
            a.view.range = Some((part.start, part.end));
            a.view.focus_line = true;
            a.view.scroll_row = true;
        } else {
            a.view.end_selection();
            a.view.block = Some(a.doc.icon_bounds(ink));
            a.view.scroll_row = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn line(text: &str, font: &str) -> model::Line {
        let mut l = model::Line::default();
        l.reading.text = text.into();
        l.fit.face = model::Face::new(font, 16., 400, 12);
        l
    }
    #[test]
    fn single_script_brush_keeps_the_other_script_available() {
        let mut bilingual = line("总计 USD 10", "Microsoft YaHei");
        bilingual.tune.latin = Some(model::Face::new("Calibri", 14., 600, 12));
        let chinese = line("示例正文", "SimSun");
        Format::read(&chinese, 0).apply(&mut bilingual);
        assert_eq!(bilingual.tune.family, "SimSun");
        assert_eq!(bilingual.tune.latin.as_ref().unwrap().family, "Calibri");
        let english = line("Project updates", "Arial");
        Format::read(&english, 1).apply(&mut bilingual);
        assert_eq!(bilingual.tune.family, "SimSun");
        assert_eq!(bilingual.tune.latin.as_ref().unwrap().family, "Arial");
        assert_eq!(bilingual.text(), "总计 USD 10");
    }
    #[test]
    fn shift_uses_the_sorted_list_and_control_keeps_nonadjacent_rows() {
        let mut rows = State::default();
        let display = [3, 0, 5, 2, 1, 4];
        rows.extend(None, 0, Modifiers::NONE, &display);
        rows.extend(Some(0), 1, Modifiers::SHIFT, &display);
        assert_eq!(rows.selected, BTreeSet::from([0, 1, 2, 5]));
        rows.extend(Some(1), 2, Modifiers::COMMAND, &display);
        assert_eq!(rows.selected, BTreeSet::from([0, 1, 5]));
        rows.extend(Some(1), 4, Modifiers::COMMAND, &display);
        assert_eq!(rows.selected, BTreeSet::from([0, 1, 4, 5]));
    }
}
