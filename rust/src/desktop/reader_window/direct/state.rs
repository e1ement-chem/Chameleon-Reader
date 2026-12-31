//! Input state machine shared by the actual Win32 overlay and isolated tests.
//! Draft positions are always derived from the mouse-down snapshot. A delayed
//! repaint therefore cannot advance an already-applied delta a second time.
use super::geometry::{Button, Hit, Layout, Point, cell_at};
use super::{DirectAction as Action, DirectFrame, Rect, Segment};
use std::time::{Duration, Instant};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Selection {
    pub line: usize,
    pub start: usize,
    pub end: usize,
}
impl Selection {
    pub fn area(self, frame: &DirectFrame) -> Option<Rect> {
        let cells = &frame.lines.get(self.line)?.cells;
        cells
            .get(self.start..self.end.min(cells.len()))?
            .iter()
            .filter(|r| r.area() > 0)
            .copied()
            .reduce(Rect::union)
    }
    /// Preserve independent scales across the selected interval, including
    /// unformatted gaps. Segments supplied by set_segment are disjoint and
    /// sorted. Clipping them here keeps the operation local to the drag.
    fn pieces(self, frame: &DirectFrame) -> Vec<Segment> {
        let segments = frame
            .lines
            .get(self.line)
            .map_or(&[][..], |line| line.segments.as_slice());
        crate::reader::segment_pieces(segments, self.start, self.end)
    }
    pub fn mixed(self, frame: &DirectFrame) -> bool {
        self.pieces(frame)
            .windows(2)
            .any(|w| w[0].percent != w[1].percent)
    }
    fn resize(self, frame: &DirectFrame, segment: Segment) -> Action {
        if self
            .pieces(frame)
            .windows(2)
            .any(|p| p[0].transparent != p[1].transparent)
        {
            Action::Resize {
                line: self.line,
                segment,
            }
        } else {
            Action::Span {
                line: self.line,
                segment,
            }
        }
    }
    pub fn style(self, frame: &DirectFrame) -> Segment {
        let parts = self.pieces(frame);
        let uniform = parts.windows(2).all(|w| w[0].percent == w[1].percent);
        let percent = parts.first().filter(|_| uniform).map_or(100, |p| p.percent);
        Segment {
            start: self.start,
            end: self.end,
            percent,
            transparent: !parts.is_empty() && parts.iter().all(|s| s.transparent),
        }
    }
    fn toggle(self, frame: &DirectFrame) -> Vec<Segment> {
        let mut parts = self.pieces(frame);
        let enabled = !parts.iter().all(|s| s.transparent);
        for s in &mut parts {
            s.transparent = enabled;
        }
        parts
    }
}

#[derive(Debug)]
struct Press {
    hit: Hit,
    origin: Point,
    line: usize,
    area: Rect,
    zone: Rect,
    dx: i32,
    dy: i32,
    min_width: i32,
    first: Option<usize>,
    segment: Option<(Segment, i32)>,
    last: Option<Action>,
}

#[derive(Debug)]
pub(super) struct State {
    pub frame: DirectFrame,
    pub selection: Option<Selection>,
    pub hover: Hit,
    pub icon_selection: Option<Rect>,
    icon_start: Option<Rect>,
    press: Option<Press>,
    entered: Instant,
    pulse: Option<(Instant, String)>,
}

impl State {
    pub fn new(frame: DirectFrame) -> Self {
        Self {
            frame,
            selection: None,
            hover: Hit::None,
            icon_selection: None,
            icon_start: None,
            press: None,
            entered: Instant::now(),
            pulse: None,
        }
    }
    pub fn update(&mut self, mut frame: DirectFrame) {
        if let Some(g) = &self.press
            && g.line < frame.lines.len()
        {
            frame.selected = g.line;
        }
        let i = frame.selected;
        if self.selection.is_some_and(|s| {
            s.line != i
                || frame
                    .lines
                    .get(s.line)
                    .is_none_or(|l| !l.enabled || l.cells.len() <= s.start)
        }) && self.press.is_none()
        {
            self.selection = None;
        }
        self.frame = frame;
    }
    pub fn hot(&mut self, hover: Hit) {
        if self.hover != hover {
            self.hover = hover;
            self.entered = Instant::now();
        }
    }
    pub fn held(&self) -> Option<Hit> {
        self.press.as_ref().map(|p| p.hit)
    }
    pub fn selected(&self) -> usize {
        self.frame.selected
    }

    pub fn active(&self, b: Button) -> bool {
        let i = self.selected();
        let line = self.frame.lines.get(i);
        match b {
            Button::Previous => i > 0,
            Button::Next => i + 1 < self.frame.lines.len(),
            Button::Cancel | Button::Done => true,
            Button::Row => self.selection.is_some() || self.icon_selection.is_some(),
            Button::Minus | Button::Plus | Button::Value | Button::Reset
                if self.icon_selection.is_some() =>
            {
                false
            }
            Button::Undo => self.frame.can_undo,
            Button::Minus | Button::Plus | Button::Value => line.is_some_and(|l| l.enabled),
            _ => line.is_some(),
        }
    }
    pub fn reading(&self) -> bool {
        self.frame
            .lines
            .get(self.selected())
            .is_some_and(|l| l.enabled)
    }
    pub fn all(&self) -> bool {
        !self.frame.lines.is_empty() && self.frame.lines.iter().all(|l| l.enabled)
    }
    pub fn segment(&self) -> Option<Segment> {
        self.selection.map(|s| s.style(&self.frame))
    }

    /// Keep repeated quick presses cumulative while the reader thread is
    /// waiting for a freshly shaped page. The document remains on the app
    /// thread and the next delivered frame is always authoritative.
    fn predict(&mut self, a: &Action) {
        let (i, parts) = match a {
            Action::Span { line, segment } | Action::Resize { line, segment } => {
                (*line, std::slice::from_ref(segment))
            }
            Action::Spans { line, segments } => (*line, segments.as_slice()),
            _ => return,
        };
        if let Some(line) = self.frame.lines.get_mut(i) {
            let mut temp = crate::model::Tuning {
                segments: std::mem::take(&mut line.segments),
                ..Default::default()
            };
            for s in parts {
                if matches!(a, Action::Resize { .. }) {
                    crate::reader::resize_segment(&mut temp, s)
                } else {
                    crate::reader::set_segment(&mut temp, s.clone());
                }
            }
            line.segments = temp.segments;
        }
    }

    pub(super) fn select(&mut self, index: usize) -> Action {
        self.frame.selected = index;
        self.selection = None;
        self.icon_selection = None;
        self.icon_start = None;
        self.pulse = None;
        Action::Select(index)
    }

    pub fn press(&mut self, layout: &Layout, point: Point) -> Option<Action> {
        let hit = layout.hit(point, &self.frame);
        self.hot(hit);
        self.pulse = None;
        let mut action = None;
        let x = point.0 - layout.source.x;
        match hit {
            Hit::Label(index) => {
                if index != self.selected() {
                    action = Some(self.select(index))
                } else {
                    self.selection = None
                }
            }
            Hit::Control(b) if !self.active(b) => return None,
            Hit::Panel | Hit::None => {
                self.selection = None;
                self.icon_selection = None;
                return None;
            }
            _ => {}
        }
        let i = self.selected();
        let l = self.frame.lines.get(i);
        let v = point.1 - layout.source.y;
        self.icon_start = l
            .filter(|_| matches!(hit, Hit::Label(_)))
            .and_then(|l| l.icons.iter().find(|r| r.contains(x, v)))
            .copied();
        if !matches!(hit, Hit::Control(_)) {
            self.icon_selection = self.icon_start;
        }
        let first = l
            .filter(|l| l.enabled && matches!(hit, Hit::Label(_)))
            .and_then(|l| cell_at(l, x));
        let segment = self.segment().zip(layout.span.map(|r| r.w.max(1)));
        let area = l.map_or(Rect::default(), |l| l.area);
        self.press = Some(Press {
            hit,
            origin: point,
            line: i,
            area,
            zone: l.map_or(Rect::default(), |l| l.zone),
            dx: l.map_or(0, |l| l.dx),
            dy: l.map_or(0, |l| l.dy),
            min_width: l
                .and_then(|l| l.cells.first())
                .map_or(4, |r| r.w.max(4))
                .min(area.w),
            first,
            segment,
            last: None,
        });
        action
    }

    pub fn motion(&mut self, layout: &Layout, point: Point) -> Option<Action> {
        let g = self.press.as_mut()?;
        let (x, y) = (point.0 - g.origin.0, point.1 - g.origin.1);
        let line = g.line;
        let control = self.frame.lines.get(line)?;
        let a = g.area;
        let z = g.zone;
        if let Hit::Label(_) = g.hit {
            if let Some(first) = self.icon_start {
                if x.abs() < layout.display.px(3) && y.abs() < layout.display.px(3) {
                    self.icon_selection = self
                        .frame
                        .icon_groups
                        .iter()
                        .find(|g| g.contains(&first))
                        .and_then(|g| g.iter().copied().reduce(Rect::union))
                        .or(Some(first));
                    return None;
                }
                let bounds = Rect::new(
                    g.origin.0.min(point.0) - layout.source.x,
                    g.origin.1.min(point.1) - layout.source.y,
                    x.abs() + 1,
                    y.abs() + 1,
                );
                self.icon_selection = Some(
                    self.frame
                        .lines
                        .iter()
                        .flat_map(|l| l.icons.iter())
                        .copied()
                        .filter(|b| b.intersect(bounds).area() > 0)
                        .fold(first, Rect::union),
                );
                return None;
            }
            let first = g.first?;
            if x.abs() >= layout.display.px(3) || self.selection.is_some() {
                let end = cell_at(control, point.0 - layout.source.x)?;
                self.selection = Some(Selection {
                    line,
                    start: first.min(end),
                    end: 1 + first.max(end),
                });
            }
            return None;
        }
        if x == 0 && y == 0 && g.last.is_none() {
            return None;
        }
        let action = match g.hit {
            Hit::Move => {
                let x = x.clamp((z.x - a.x).min(0), (z.right() - a.right()).max(0));
                let y = y.clamp((z.y - a.y).min(0), (z.bottom() - a.bottom()).max(0));
                Action::Move {
                    line,
                    dx: g.dx + x,
                    dy: g.dy + y,
                }
            }
            Hit::Left => {
                let left = (a.x + x).clamp(z.x.min(a.x), a.right() - g.min_width);
                Action::Width {
                    line,
                    left,
                    width: a.right() - left,
                }
            }
            Hit::Right => {
                let end = (a.right() + x).clamp(a.x + g.min_width, z.right().max(a.right()));
                Action::Width {
                    line,
                    left: a.x,
                    width: end - a.x,
                }
            }
            Hit::Stretch => {
                let (base, width) = g.segment.as_ref()?;
                let percent = (f64::from(base.percent) * f64::from(width + x) / f64::from(*width))
                    .round()
                    .clamp(25., 300.) as u16;
                self.selection?.resize(
                    &self.frame,
                    Segment {
                        percent,
                        ..base.clone()
                    },
                )
            }
            _ => return None,
        };
        if g.last.as_ref() == Some(&action) {
            return None;
        }
        if g.last.is_none()
            && match &action {
                Action::Move { dx, dy, .. } => *dx == g.dx && *dy == g.dy,
                Action::Width { left, width, .. } => *left == a.x && *width == a.w,
                Action::Span { segment, .. } | Action::Resize { segment, .. } => {
                    g.segment.as_ref().is_some_and(|(s, _)| s == segment)
                }
                _ => false,
            }
        {
            return None;
        }
        g.last = Some(action.clone());
        Some(action)
    }

    pub fn interrupt(&mut self) -> bool {
        self.icon_start = None;
        self.icon_selection = None;
        self.press.take().is_some_and(|g| g.last.is_some())
    }

    pub fn release(&mut self, layout: &Layout, point: Point) -> Vec<Action> {
        let mut result: Vec<_> = self.motion(layout, point).into_iter().collect();
        let Some(g) = self.press.take() else {
            return result;
        };
        if self.icon_start.take().is_some()
            && let Some(group) = self.icon_selection
        {
            result.push(Action::Protect(group));
            self.pulse = Some((Instant::now(), "已单独分段 · 显示原文".to_string()));
        } else if let Some(a) = &g.last {
            self.predict(a);
            result.push(Action::Commit);
        } else if let Hit::Control(button) = g.hit {
            if layout.hit(point, &self.frame) == g.hit {
                return self.button(button);
            }
        } else if let Some(i) = g.first
            && self.selection.is_none()
            && let Some(l) = self.frame.lines.get(g.line)
            && let Some((start, end)) = l
                .ranges
                .iter()
                .copied()
                .find(|&(a, b)| a <= i && i < b)
                .or_else(|| {
                    l.segments
                        .iter()
                        .find(|s| s.start <= i && i < s.end)
                        .map(|s| (s.start, s.end))
                })
        {
            // A previous transparent or resized span can be edited again by
            // clicking any one of its visible cells.
            self.selection = Some(Selection {
                line: g.line,
                start,
                end,
            });
        }
        result
    }

    pub fn right(&mut self, layout: &Layout, point: Point) -> Vec<Action> {
        if self.press.is_some() {
            return vec![];
        }
        if let Hit::Label(i) = layout.hit(point, &self.frame) {
            let mut actions = vec![];
            if self.selected() != i {
                actions.push(self.select(i))
            }
            self.selection = None;
            self.icon_selection = self.frame.lines[i]
                .icons
                .iter()
                .find(|r| r.contains(point.0 - layout.source.x, point.1 - layout.source.y))
                .copied()
                .and_then(|r| {
                    self.frame
                        .icon_groups
                        .iter()
                        .find(|g| g.contains(&r))
                        .map(|g| g.iter().copied().fold(r, Rect::union))
                        .or(Some(r))
                });
            if self.icon_selection.is_some() {
                return actions;
            }
            actions.extend(self.button(Button::Visibility));
            actions
        } else {
            vec![]
        }
    }

    pub fn key(&mut self, vk: u16, ctrl: bool) -> Vec<Action> {
        if self.press.is_some() {
            return vec![];
        }
        if vk == VK_TAB
            && let Some(line) = self
                .frame
                .lines
                .get(self.selected())
                .filter(|l| l.enabled && !l.ranges.is_empty())
        {
            self.icon_selection = None;
            let next = self
                .selection
                .and_then(|s| line.ranges.iter().position(|v| v.0 == s.start))
                .map_or(0, |j| (j + 1) % line.ranges.len());
            let (start, end) = line.ranges[next];
            self.selection = Some(Selection {
                line: self.selected(),
                start,
                end,
            });
            return vec![];
        }
        if ctrl && let Some(Selection { line, start, end }) = self.selection {
            let command = match vk {
                VK_B => Some((Action::Bold { line, start, end }, "切换粗体")),
                VK_U => Some((Action::Underline { line, start, end }, "切换下划线")),
                VK_J => Some((Action::Split { line, start, end }, "已独立分段")),
                _ => None,
            };
            if let Some((action, tip)) = command {
                self.pulse = Some((Instant::now(), tip.into()));
                return vec![action];
            }
        }
        let b = match vk {
            VK_ESCAPE => Button::Cancel,
            VK_RETURN => Button::Done,
            VK_Z if ctrl => Button::Undo,
            VK_A if ctrl => Button::All,
            VK_SPACE => Button::Visibility,
            VK_UP => Button::Previous,
            VK_DOWN => Button::Next,
            VK_OEM_MINUS | VK_SUBTRACT | VK_LEFT => Button::Minus,
            VK_OEM_PLUS | VK_ADD | VK_RIGHT => Button::Plus,
            VK_R => Button::Reset,
            _ => return vec![],
        };
        self.button(b)
    }

    pub fn button(&mut self, b: Button) -> Vec<Action> {
        if !self.active(b) || self.press.is_some() {
            return vec![];
        }
        let i = self.selected();
        if let Some(group) = self.icon_selection
            && b == Button::Visibility
        {
            self.icon_selection = None;
            self.pulse = Some((Instant::now(), "已解除分组".into()));
            return vec![Action::Ungroup(group)];
        }
        let mut feedback = None;
        let mut edited = false;
        let action = match b {
            Button::Done => Action::Done,
            Button::Cancel => Action::Cancel,
            Button::Undo => {
                self.selection = None;
                self.icon_selection = None;
                Action::Undo
            }
            Button::Previous => self.select(i - 1),
            Button::Next => self.select(i + 1),
            Button::Row => self.select(i),
            Button::All => {
                self.selection = None;
                self.icon_selection = None;
                let enabled = !self.all();
                feedback = Some(
                    if enabled {
                        "全部覆盖"
                    } else {
                        "全部保留"
                    }
                    .to_owned(),
                );
                Action::SelectAll(enabled)
            }
            _ if self.selection.is_some() => {
                if b == Button::Visibility
                    && let Some(sel) = self.selection
                    && sel.mixed(&self.frame)
                {
                    let parts = sel.toggle(&self.frame);
                    let title = if parts[0].transparent {
                        "已显示原文"
                    } else {
                        "已恢复覆盖"
                    };
                    self.pulse = Some((Instant::now(), title.to_owned()));
                    let action = Action::Spans {
                        line: i,
                        segments: parts,
                    };
                    self.predict(&action);
                    return vec![action];
                }
                let mut s = self.segment().unwrap();
                match b {
                    Button::Visibility => s.transparent = !s.transparent,
                    Button::Reset => {
                        self.selection = None;
                        self.pulse = Some((Instant::now(), "已还原片段".into()));
                        return vec![Action::Restore {
                            line: i,
                            start: s.start,
                            end: s.end,
                        }];
                    }
                    Button::Minus => s.percent = s.percent.saturating_sub(5).max(25),
                    Button::Plus => s.percent = (s.percent + 5).min(300),
                    Button::Value => s.percent = 100,
                    _ => return vec![],
                }
                feedback = Some(if b == Button::Visibility {
                    if s.transparent {
                        "已显示原文".to_owned()
                    } else {
                        "已恢复覆盖".to_owned()
                    }
                } else {
                    format!("片段宽度  {}%", s.percent)
                });
                edited = true;
                if matches!(b, Button::Minus | Button::Plus | Button::Value)
                    && let Some(sel) = self.selection
                {
                    sel.resize(&self.frame, s)
                } else {
                    Action::Span {
                        line: i,
                        segment: s,
                    }
                }
            }
            Button::Visibility => {
                feedback = Some(format!(
                    "第 {} 行已{}",
                    i + 1,
                    if self.reading() { "保留" } else { "启用" }
                ));
                Action::Toggle(i)
            }
            Button::Reset => Action::Reset(i),
            Button::Minus | Button::Plus | Button::Value => {
                let delta = match b {
                    Button::Minus => -1,
                    Button::Plus => 1,
                    _ => 0,
                };
                let l = &self.frame.lines[i];
                let count = if l.limit == 0 { l.count } else { l.limit };
                feedback = Some(if delta == 0 {
                    "已恢复自动字数".to_owned()
                } else {
                    format!("本行上限  {} 字", (count as i32 + delta).clamp(1, 10000))
                });
                Action::Count { line: i, delta }
            }
        };
        self.pulse = feedback.map(|title| (Instant::now(), title));
        self.predict(&action);
        if edited {
            vec![action, Action::Commit]
        } else {
            vec![action]
        }
    }

    pub fn flashing(&self) -> bool {
        self.pulse
            .as_ref()
            .is_some_and(|(at, _)| at.elapsed() < Duration::from_millis(550))
    }

    pub fn hint(&self) -> Option<String> {
        if let Some((_, label)) = self.pulse.as_ref().filter(|_| self.flashing()) {
            return Some(label.clone());
        }
        if let Some(drag) = self.press.as_ref() {
            return match drag.last.as_ref()? {
                Action::Move { dx, dy, .. } => Some(format!("偏移  {dx:+}  {dy:+} px")),
                Action::Width { width, .. } => Some(format!("行宽  {width} px")),
                Action::Span { segment, .. } | Action::Resize { segment, .. } => {
                    Some(format!("片段宽度  {}%", segment.percent))
                }
                _ => None,
            };
        }
        if self.entered.elapsed() < Duration::from_millis(420) {
            return None;
        }
        let span = self.selection.is_some();
        if let Hit::Label(i) = self.hover
            && let Some(l) = self.frame.lines.get(i)
        {
            if self.icon_selection.is_some() {
                return Some("拖过图标即可分组，中间的字仍可编辑".into());
            }
            if span {
                return Some("滚轮调宽  Ctrl+B 加粗  Ctrl+U 下划线".into());
            }
            if let Some(score) = l.match_percent {
                return Some(format!(
                    "匹配度 {:.1}%  ·  滚轮调字数，拖选改样式",
                    score as f32 / 10.
                ));
            }
        }
        let title = match self.hover {
            Hit::Label(i) if i == self.selected() && self.reading() => {
                "拖选文字调整片段，右键保留整行"
            }
            Hit::Label(_) => "单击选行，右键切换覆盖",
            Hit::Left | Hit::Right => "水平拖动调整行宽",
            Hit::Move => "拖动圆点移动本行",
            Hit::Stretch => "拖动调整片段宽度",
            Hit::Control(Button::Previous) => "上一行",
            Hit::Control(Button::Next) => "下一行",
            Hit::Control(Button::Visibility) if self.icon_selection.is_some() => {
                "只解除图标分组，不改变这一行文字"
            }
            Hit::Control(Button::Row) if span || self.icon_selection.is_some() => "返回整行编辑",
            Hit::Control(Button::Row) => "拖选行内几个字可调整片段",
            Hit::Control(Button::Minus | Button::Plus | Button::Value) if !self.reading() => {
                "请先启用本行覆盖"
            }
            Hit::Control(Button::Minus) if span => "压窄 5%",
            Hit::Control(Button::Plus) if span => "拉宽 5%",
            Hit::Control(Button::Value) if span => "恢复片段原宽",
            Hit::Control(Button::Minus) => "上限减少一字",
            Hit::Control(Button::Plus) => "上限增加一字",
            Hit::Control(Button::Value) => "点击恢复自动字数",
            Hit::Control(Button::Visibility) if span => "切换显示原文，保留后续位置",
            Hit::Control(Button::Visibility) => "单独切换本行覆盖",
            Hit::Control(Button::Reset) if span => "还原所选片段的样式、显示和宽度",
            Hit::Control(Button::Reset) => "重置本行调整",
            Hit::Control(Button::All) if self.all() => "全部保留原文",
            Hit::Control(Button::All) => "全部启用覆盖，包括已保留的行",
            Hit::Control(Button::Undo) => "撤销上一步",
            Hit::Control(Button::Done) => "保留修改，返回阅读",
            Hit::Control(Button::Cancel) => "放弃本次编辑，返回阅读",
            _ => return None,
        };
        Some(title.to_owned())
    }
}
