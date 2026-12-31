//! Actions for the independent toolbar. Mouse entry is measured on the reading HWND.
use super::*;
use surface::{auto_ink, blend};

#[derive(Clone, Copy, PartialEq)]
enum Control {
    Opacity,
    Progress,
}

#[derive(Default)]
pub(super) struct Tools {
    last: Option<Pos2>,
    visible_until: Option<Instant>,
    control: Option<Control>,
    preview: Option<usize>,
    remainder: f32,
    pub(super) chapter: Option<Rect>,
    collapsed: bool,
    pub(super) moved: bool,
}

pub(super) enum Command {
    Search,
    Contents,
    Style,
    Sample,
    Close,
    Collapse,
    Save,
    Seek(usize),
}

impl Tools {
    pub(super) fn hide(&mut self) {
        self.visible_until = None;
        self.chapter = None;
        self.control = None;
        self.remainder = 0.;
        self.preview = None;
    }

    const IDLE: Duration = Duration::from_secs(2);
    pub(super) fn wake(&mut self, now: Instant) {
        self.collapsed = false;
        self.visible_until = Some(now + Self::IDLE);
    }
    pub(super) fn leave_area(&mut self) {
        self.hide();
        self.last = None;
    }
    pub(super) fn collapse(&mut self) {
        self.collapsed = true;
        self.hide();
    }
    pub(super) fn opening() -> Self {
        let mut toolbar = Self::default();
        toolbar.wake(Instant::now());
        toolbar
    }

    fn awake(
        &mut self,
        now: Instant,
        area: Rect,
        hover: Option<Pos2>,
        held: bool,
        request: bool,
        pinned: bool,
    ) -> bool {
        let previous = std::mem::replace(&mut self.last, hover);
        let top = |p: Pos2| area.contains(p) && (p.y - area.top()) * 10. < area.height();
        let entered = hover.is_some_and(top) && !previous.is_some_and(top);
        // Resting on a button must not renew the deadline. A collapsed strip
        // stays shut until the pointer crosses into the top band again.
        let active =
            pinned && !self.collapsed || self.visible_until.is_some_and(|t| held || now < t);
        if request || entered && !held || active && (held || hover.is_some() && hover != previous) {
            self.wake(now);
        } else if !active {
            self.hide();
            return false;
        }
        true
    }

    pub(super) fn reveal(
        &mut self,
        ui: &Ui,
        hover: Option<Pos2>,
        area: Rect,
        pinned: bool,
    ) -> bool {
        self.chapter = None;
        let now = Instant::now();
        let shown = ui.input(|i| {
            let held = i.pointer.primary_down();
            let mut request = i.key_pressed(Key::Tab);
            // Windows can deliver an entry, movement to the row and leave
            // together. Preserve the crossing even if the last hover is gone.
            for event in &i.events {
                match event {
                    Event::PointerMoved(p) => {
                        self.awake(now, area, Some(*p), held, false, pinned);
                    }
                    Event::PointerGone => self.last = None,
                    Event::PointerButton {
                        button: PointerButton::Secondary,
                        pressed: true,
                        pos,
                        ..
                    } if area.contains(*pos) => {
                        self.escape();
                        request = true;
                    }
                    _ => {}
                }
            }
            self.awake(now, area, hover, held, request, pinned)
        });
        if shown
            && !pinned
            && let Some(until) = self.visible_until
        {
            ui.ctx()
                .request_repaint_after(until.saturating_duration_since(now));
        }
        shown
    }
    pub(super) fn escape(&mut self) -> bool {
        if self.control.is_none() {
            return false;
        }
        self.control = None;
        self.preview = None;
        true
    }
}

fn chapter(a: &Editor) -> &str {
    a.chapters
        .partition_point(|(pos, _)| *pos <= a.reader.offset)
        .checked_sub(1)
        .map_or("正文", |idx| a.chapters[idx].1.as_str())
}

fn half_circle(ui: &Ui, center: Pos2, ink: Color32) {
    let p = ui.painter();
    p.circle_stroke(center, 7., Stroke::new(1.4, ink));
    let arc = (0..=16)
        .map(|i| {
            let angle = std::f32::consts::PI * (i as f32 / 16. + 0.5);
            center + vec2(angle.cos(), angle.sin()) * 6.6
        })
        .collect();
    p.add(Shape::convex_polygon(arc, ink, Stroke::NONE));
}

fn tool(ui: &Ui, b: Rect, index: usize, key: &str, hint: &str, on: bool, ink: Color32) -> Response {
    let res = ui
        .interact(b, ui.id().with(("free-tool", index)), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    res.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, hint));
    let bg = if res.is_pointer_button_down_on() {
        0.24
    } else if res.hovered() {
        0.14
    } else if on {
        0.10
    } else {
        0.
    };
    if bg > 0. {
        ui.painter()
            .rect_filled(b.shrink(1.), 6, ink.gamma_multiply(bg));
    }
    match key {
        "pin" => pin_icon(ui, b, ink),
        "alpha" => half_circle(ui, b.center(), ink),
        _ => pict(ui, b.center(), key, ink),
    }
    focus_ring(ui, &res);
    res
}

impl Tools {
    pub(super) fn draw(
        &mut self,
        ui: &mut Ui,
        a: &mut Editor,
        bar: Rect,
        paper: Color32,
        delta: &mut f32,
    ) -> Option<Command> {
        let ink = auto_ink(paper, a.config.free.opacity, 50);
        let bg = blend(paper, ink, 0.04);
        let painter = ui.painter().clone();
        painter.rect_filled(bar, 0, bg);
        painter.hline(
            bar.x_range(),
            bar.bottom() - 0.5,
            Stroke::new(1., blend(bg, ink, 0.16)),
        );
        let pitch = if bar.width() >= 415. { 34. } else { 32. };
        // In the narrowest layout the directory already exposes Search.
        let compact_search = bar.width() < 356.;
        let y = bar.center().y - 16.;
        let left = bar.left() + 10.;
        let right = bar.right() - 10.;
        let icons = right - pitch * if compact_search { 6. } else { 7. };
        let row = |x, w| rect(x, y, w, 32.);
        let end = a.reader.text.len().saturating_sub(1).max(1);
        let progress = (a.reader.offset as f32 / end as f32).clamp(0., 1.);
        if let Some(mode) = self.control {
            let alpha = mode == Control::Opacity;
            let readout = row(left, 56.);
            let slot = row(right - 32., 32.);
            if tool(ui, slot, 7, "check", "完成", false, ink).clicked() {
                self.escape();
            }
            let rail = row(left + 66., slot.left() - left - 76.);
            let slider = ui
                .interact(rail, ui.id().with("free-adjust"), Sense::click_and_drag())
                .on_hover_cursor(CursorIcon::ResizeHorizontal);
            let thumb = rail.shrink2(vec2(8., 0.));
            let mut action = None;
            if alpha
                && ui.rect_contains_pointer(bar)
                && delta.abs() > 0.001
                && self.adjust_wheel(&mut a.config.free.opacity, std::mem::take(delta))
            {
                action = Some(Command::Save);
            }
            if let Some(pos) = slider.interact_pointer_pos()
                && (slider.clicked() || slider.dragged() || slider.drag_stopped())
            {
                let ratio = ((pos.x - thumb.left()) / thumb.width()).clamp(0., 1.);
                if alpha {
                    a.config.free.opacity = 20 + (ratio * 80.).round() as u8;
                    if slider.clicked() || slider.drag_stopped() {
                        action = Some(Command::Save);
                    }
                } else {
                    self.preview = Some((ratio * end as f32).round() as usize);
                    if slider.clicked() || slider.drag_stopped() {
                        action = self.preview.take().map(Command::Seek);
                    }
                }
            }
            let (value, caption) = if alpha {
                let amount = a.config.free.opacity.clamp(20, 100);
                ((amount - 20) as f32 / 80., format!("{amount}%"))
            } else {
                let pos = self.preview.map_or(progress, |idx| idx as f32 / end as f32);
                (pos, format!("{:.1}%", 100. * pos))
            };
            label(ui, readout.center(), MID, caption, reg(13.), ink);
            painter.line_segment(
                [thumb.left_center(), thumb.right_center()],
                Stroke::new(3., blend(bg, ink, 0.23)),
            );
            let at = thumb.left_center() + vec2(value * thumb.width(), 0.);
            painter.line_segment([thumb.left_center(), at], Stroke::new(3., ink));
            painter.circle_filled(at, 6., ink);
            focus_ring(ui, &slider);
            return action;
        }
        let fold = row(left, 32.);
        let collapse = tool(ui, fold, 8, "row-down", "收起工具栏", false, ink);
        if collapse.clicked() {
            return Some(Command::Collapse);
        }
        let left = fold.right() + 2.;
        let compact = icons - left < 140.;
        let chapter = row(left, (icons - left - 55.).max(32.));
        self.chapter = Some(chapter);
        let current_chapter = self::chapter(a);
        let contents = ui
            .interact(
                chapter,
                ui.id().with("free-chapter"),
                Sense::click_and_drag(),
            )
            .on_hover_cursor(CursorIcon::PointingHand);
        contents.widget_info(|| {
            WidgetInfo::labeled(
                WidgetType::Button,
                true,
                format!("{current_chapter} 目录与书签"),
            )
        });
        if !compact {
            pict(ui, chapter.left_center() + vec2(12., 0.), "list", ink);
        }
        if chapter.width() >= 48. {
            clip_text(
                ui,
                chapter.with_min_x(left + if compact { 2. } else { 26. }),
                current_chapter,
                reg(12.5),
                ink,
            );
        } else {
            let index = a
                .chapters
                .partition_point(|(pos, _)| *pos <= a.reader.offset);
            let section = current_chapter
                .split_inclusive('章')
                .next()
                .filter(|s| s.ends_with('章') && s.chars().count() <= 3);
            let short = match (section, index) {
                (Some(title), _) => title.to_owned(),
                (_, 0) => "正文".into(),
                (_, 1..=99) => format!("{index}章"),
                _ => index.to_string(),
            };
            label(ui, chapter.center(), MID, short, reg(11.), ink);
        }
        focus_ring(ui, &contents);
        if contents.clicked() && !self.moved {
            return Some(Command::Contents);
        }
        let percentage = row(chapter.right(), icons - chapter.right());
        let scrub = ui
            .interact(percentage, ui.id().with("free-percent"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        scrub.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, "跳转进度"));
        label(
            ui,
            percentage.center(),
            MID,
            format!("{:.1}%", progress * 100.),
            reg(if compact { 11. } else { 12.5 }),
            ink,
        );
        focus_ring(ui, &scrub);
        if scrub.clicked() {
            self.control = Some(Control::Progress);
        }
        let mut description = (collapse.hovered() || collapse.has_focus()).then_some("收起工具栏");
        for (idx, (key, hint, on)) in [
            ("diag", "搜索正文", false),
            ("fonts", "阅读样式", false),
            ("scan", "框选采样", false),
            ("alpha", "不透明度 · 滚轮调整", false),
            (
                "hide",
                if a.config.hover_only {
                    "关闭移出隐藏"
                } else {
                    "移出隐藏"
                },
                a.config.hover_only,
            ),
            (
                "pin",
                if a.config.free.toolbar_pinned {
                    "取消固定工具栏"
                } else {
                    "固定工具栏"
                },
                a.config.free.toolbar_pinned,
            ),
            ("close", "关闭自由窗", false),
        ]
        .into_iter()
        .enumerate()
        {
            if compact_search && idx == 0 {
                continue;
            }
            let b = row(right - (7 - idx) as f32 * pitch, pitch);
            let res = tool(ui, b, idx, key, hint, on, ink);
            if res.hovered() || res.has_focus() {
                let text = if compact {
                    [
                        "搜索正文",
                        "阅读样式",
                        "框选采样",
                        "不透明度",
                        "移出隐藏",
                        if a.config.free.toolbar_pinned {
                            "取消固定"
                        } else {
                            "固定工具栏"
                        },
                        "关闭自由窗",
                    ][idx]
                } else {
                    hint
                };
                description = Some(text);
            }
            if idx == 3 && res.hovered() && delta.abs() > 0.001 {
                let changed = self.adjust_wheel(&mut a.config.free.opacity, std::mem::take(delta));
                self.control = Some(Control::Opacity);
                return changed.then_some(Command::Save);
            }
            if res.clicked() {
                return match idx {
                    0 => Some(Command::Search),
                    1 => Some(Command::Style),
                    2 => Some(Command::Sample),
                    3 => {
                        self.control = Some(Control::Opacity);
                        None
                    }
                    4 => {
                        a.config.hover_only = !a.config.hover_only;
                        Some(Command::Save)
                    }
                    5 => {
                        a.config.free.toolbar_pinned = !a.config.free.toolbar_pinned;
                        self.wake(Instant::now());
                        ui.ctx().request_repaint();
                        Some(Command::Save)
                    }
                    _ => Some(Command::Close),
                };
            }
        }
        if let Some(hint) = description {
            let space = if compact {
                chapter.union(percentage)
            } else {
                chapter
            };
            painter.rect_filled(space, 0, bg);
            clip_text(ui, space.shrink2(vec2(3., 0.)), hint, reg(12.), ink);
        }
        None
    }
    fn adjust_wheel(&mut self, value: &mut u8, delta: f32) -> bool {
        if self.remainder.signum() != delta.signum() {
            self.remainder = 0.;
        }
        self.remainder += delta;
        let notch = (self.remainder / 120.).trunc().clamp(-20., 20.) as i32;
        self.remainder %= 120.;
        let old = *value;
        *value = (i32::from(old) + 5 * notch).clamp(20, 100) as u8;
        self.wake(Instant::now());
        *value != old
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_fresh_entry_and_secondary_click_reopen_the_strip() {
        let mut tools = Tools::default();
        let t = Instant::now();
        let r = rect(0., 0., 500., 200.);
        let top = Some(pos2(60., 19.));
        let below = Some(pos2(60., 20.));
        let body = Some(pos2(60., 90.));
        let at = |ms| t + Duration::from_millis(ms);
        assert!(!tools.awake(t, r, body, false, false, false));
        assert!(!tools.awake(t, r, below, false, false, false));
        assert!(tools.awake(t, r, top, false, false, false));
        assert!(tools.awake(at(1999), r, top, false, false, false));
        assert!(!tools.awake(at(2000), r, top, false, false, false));
        assert!(!tools.awake(at(2050), r, Some(pos2(73., 18.)), false, false, false));
        assert!(!tools.awake(at(2100), r, None, false, false, false));
        assert!(tools.awake(at(2200), r, top, false, false, false));
        tools.collapse();
        assert!(!tools.awake(at(2250), r, top, false, false, false));
        assert!(!tools.awake(at(2300), r, body, false, false, false));
        assert!(tools.awake(at(2350), r, body, false, true, false));
        assert!(!tools.awake(at(4350), r, body, false, false, false));
        assert!(!tools.awake(at(4500), r, top, true, false, false));
        tools.leave_area();
        assert!(tools.awake(at(4600), r, top, false, false, false));
    }

    #[test]
    fn slides_stay_active_and_pinning_does_not_block_manual_collapse() {
        let mut tools = Tools::default();
        let r = rect(-10., 12., 500., 500.);
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        let top = Some(pos2(20., 21.));
        let below = Some(pos2(20., 66.));
        assert!(tools.awake(t, r, top, false, false, false));
        assert!(tools.awake(at(1900), r, top, true, false, false));
        assert!(tools.awake(at(3900), r, top, true, false, false));
        assert!(tools.awake(at(4000), r, top, false, false, false));
        assert!(tools.awake(at(8000), r, top, false, false, true));
        tools.collapse();
        assert!(!tools.awake(at(8200), r, top, false, false, true));
        assert!(!tools.awake(at(8250), r, below, false, false, true));
        assert!(tools.awake(at(8350), r, top, false, false, true));
        assert!(tools.awake(at(16000), r, None, false, false, true));
    }
    #[test]
    fn opacity_wheel_is_independent_from_paging() {
        let mut tools = Tools::default();
        let mut value = 90;
        assert!(!tools.adjust_wheel(&mut value, -60.));
        assert!(tools.adjust_wheel(&mut value, -60.));
        assert_eq!(value, 85);
        assert!(tools.adjust_wheel(&mut value, 240.));
        assert_eq!(value, 95);
        assert!(tools.adjust_wheel(&mut value, 240.));
        assert_eq!(value, 100);
        assert!(tools.adjust_wheel(&mut value, -4800.));
        assert_eq!(value, 20);
    }
}
