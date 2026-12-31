//! State machine for the desktop reading session. Native windows post commands
//! to the controller. Only the controller owns mutations to the book and layout.
use super::*;
use chameleon::desktop::{DirectAction as Edit, DirectFrame, Presentation};
use std::collections::VecDeque;

#[derive(Default, Clone)]
pub(super) struct Mailbox(Arc<Mutex<VecDeque<Edit>>>);
impl Mailbox {
    /// Coalesce mouse motion without letting a later gesture jump over a
    /// release, an undo, or the final commit. The controller has one wakeup
    /// per non-empty batch and never runs on the native input thread.
    pub(super) fn post(&self, action: Edit) -> bool {
        let mut queue = self.0.lock().unwrap();
        let replacing = match (queue.back(), &action) {
            (Some(Edit::Width { line: i, .. }), Edit::Width { line: j, .. })
            | (Some(Edit::Move { line: i, .. }), Edit::Move { line: j, .. })
            | (Some(Edit::Resize { line: i, .. }), Edit::Resize { line: j, .. })
            | (Some(Edit::Span { line: i, .. }), Edit::Span { line: j, .. }) => i == j,
            _ => false,
        };
        if replacing {
            *queue.back_mut().unwrap() = action;
            return false;
        }
        let wake = queue.is_empty();
        queue.push_back(action);
        wake
    }
    fn drain(&self) -> VecDeque<Edit> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

#[derive(Clone, PartialEq)]
struct Revision {
    rows: Vec<Tuning>,
    holes: Vec<Rect>,
    icon_groups: Vec<Vec<Rect>>,
    index: usize,
}
impl Revision {
    fn read(doc: &Document, index: usize) -> Self {
        Self {
            rows: doc.lines.iter().map(|l| l.tune.clone()).collect(),
            holes: doc.holes.clone(),
            icon_groups: doc.icon_groups.clone(),
            index,
        }
    }
    fn restore(self, doc: &mut Document) -> usize {
        for (l, tune) in doc.lines.iter_mut().zip(self.rows) {
            l.tune = tune;
        }
        doc.holes = self.holes;
        doc.icon_groups = self.icon_groups;
        self.index
    }
}
pub(super) struct Editing {
    original: Revision,
    prior_mode: Mode,
    prior_paused: bool,
    prior_history: Vec<usize>,
    prior_turn: usize,
    prior_anchor: usize,
    undo: VecDeque<Revision>,
    drag: bool,
}
impl Editing {
    fn remember(&mut self, doc: &Document, index: usize, drag: bool) {
        if !self.drag || !drag {
            if self.undo.len() >= 50 {
                self.undo.pop_front();
            }
            self.undo.push_back(Revision::read(doc, index));
        }
        self.drag = drag;
    }
}
pub(super) struct Live {
    pub(super) hotkey_labels: Option<Arc<[String; chameleon::desktop::KEY_COUNT]>>,
    pub(super) plain_active: bool,
    pub(super) type_controls: Option<chameleon::plain::Controls>,
    pub(super) regions: Vec<Rect>,
    pub(super) tray: chameleon::desktop::Tray,
    pub(super) hold_reason: Option<String>,
    pub(super) doc: Document,
    pub(super) reader: Reader,
    pub(super) page: Page,
    pub(super) mode: Mode,
    pub(super) view: ReaderWindow,
    pub(super) region: Rect,
    pub(super) anchor: Option<Anchor>,
    pub(super) mask: Option<Arc<RgbImage>>,
    pub(super) paused: bool,
    pub(super) boss: bool,
    pub(super) hover_only: bool,
    pub(super) waiting_for_place: bool,
    pub(super) reattach_started: Option<std::time::Instant>,
    pub(super) pending_rebuild: Option<Arc<std::sync::atomic::AtomicBool>>,
    // Last successful changed-background match. Its workbench diagnostics
    // and undo journal must refer to the new pixels, never the old capture.
    pub(super) remeasured: Option<(u64, usize)>,
    pub(super) deep: bool,
    pub(super) chapter_starts: Vec<usize>,
    pub(super) progress_key: Option<String>,
    pub(super) options: Reading,
    pub(super) inbox: Mailbox,
    pub(super) index: usize,
    pub(super) editing: Option<Editing>,
}
impl Live {
    pub(super) fn located_target(&self) -> (Rect, Option<Anchor>) {
        self.view
            .attachment()
            .map_or((self.region, self.anchor), |(rect, anchor)| {
                (rect, Some(anchor))
            })
    }
    pub(super) fn state(&self) -> Presentation {
        let direct = self.editing.as_ref().map(|edit| {
            DirectFrame::build(&self.doc, &self.page, self.index, !edit.undo.is_empty())
        });
        let (guard, excluded) = Presentation::replacement_layer(
            &self.doc,
            &self.page,
            if self.plain_active {
                Mode::Source
            } else {
                self.mode
            },
        );
        let mut reading = self.options;
        reading.watch_region &= !self.plain_active;
        if !self.plain_active {
            reading.opacity = 100;
        }
        Presentation {
            hotkey_labels: self.hotkey_labels.clone(),
            type_controls: self.type_controls.clone().map(Box::new),
            previous_clip: None,
            overlay_ink: if self.plain_active && self.mode == Mode::Replace {
                chameleon::plain::overlay_ink(&self.doc, &self.page)
            } else {
                None
            },
            guard,
            regions: if self.plain_active {
                Vec::new()
            } else {
                self.regions.clone()
            },
            boss: self.boss,
            hover_only: Some(self.hover_only),
            chapter_info: Some((
                self.chapter_starts
                    .partition_point(|&x| x <= self.reader.offset),
                self.chapter_starts.len(),
            )),
            reading,
            progress_per_mille: (1000 * self.reader.offset / self.reader.text.len().max(1))
                .min(1000) as u16,
            direct,
            excluded,
            paused: self.paused,
            compare: self.mode == Mode::Source,
            at_end: !self
                .options
                .can_advance(&self.reader, &self.doc, self.index, &self.page),
        }
    }
    pub(super) fn show(&self) -> Result<()> {
        self.show_with_clip(None)
    }
    pub(super) fn show_with_clip(&self, previous_clip: Option<Rect>) -> Result<()> {
        // The free-placement layer carries its single-channel page in
        // Presentation. Keep only an unrendered backing bitmap for sizing.
        let bitmap = if self.plain_active && self.mode == Mode::Replace {
            self.doc.source.clone()
        } else {
            reader::render_with_quality(&self.doc, &self.page, self.mode, self.options.quality)
        };
        self.view.present(
            bitmap,
            self.region,
            self.anchor,
            self.mask.clone(),
            Some(Presentation {
                previous_clip,
                ..self.state()
            }),
        )
    }
    fn reflow(&mut self) {
        self.page = self.options.page(&self.reader, &self.doc, self.index);
    }
    pub(super) fn begin_edit(&mut self) {
        self.editing = Some(Editing {
            original: Revision::read(&self.doc, self.index),
            prior_mode: self.mode,
            prior_paused: self.paused,
            prior_history: self.reader.history.clone(),
            prior_turn: self.reader.row_turn,
            prior_anchor: self.reader.row_anchor,
            undo: VecDeque::new(),
            drag: false,
        });
        self.mode = Mode::Replace;
        self.paused = false;
    }
    pub(super) fn amend(&mut self, event: Edit) -> bool {
        let Some(edit) = &mut self.editing else {
            return false;
        };
        let i = match event {
            Edit::Done => {
                self.editing = None;
                return true;
            }
            Edit::Cancel => {
                let prior = self.editing.take().unwrap();
                self.index = prior.original.restore(&mut self.doc);
                self.mode = prior.prior_mode;
                self.paused = prior.prior_paused;
                self.reader.history = prior.prior_history;
                self.reader.row_turn = prior.prior_turn;
                self.reader.row_anchor = prior.prior_anchor;
                self.reflow();
                return true;
            }
            Edit::Select(i) => {
                if i >= self.doc.lines.len() || self.index == i {
                    return false;
                }
                self.index = i;
                edit.drag = false;
                if self.options.step == Step::Single {
                    self.reflow();
                }
                return true;
            }
            Edit::SelectAll(yes) => {
                edit.remember(&self.doc, self.index, false);
                for line in &mut self.doc.lines {
                    line.tune.enabled = yes
                }
                self.reflow();
                return true;
            }
            Edit::Undo => {
                if let Some(previous) = edit.undo.pop_back() {
                    self.index = previous.restore(&mut self.doc);
                    edit.drag = false;
                    self.reflow();
                    return true;
                }
                return false;
            }
            Edit::Commit => {
                edit.drag = false;
                return false;
            }
            Edit::Ungroup(area) => {
                let Some(index) = self.doc.icon_group(area) else {
                    return false;
                };
                edit.remember(&self.doc, self.index, false);
                self.doc.icon_groups.remove(index);
                return true;
            }
            Edit::Protect(area) => {
                let area = area.intersect(Rect::image(&self.doc.source));
                if area.area() == 0 || self.doc.icon_group(area).is_some() {
                    return false;
                }
                edit.remember(&self.doc, self.index, false);
                self.doc.protect_group(area);
                return true;
            }
            Edit::Restore { line: i, .. }
            | Edit::Split { line: i, .. }
            | Edit::Bold { line: i, .. }
            | Edit::Underline { line: i, .. }
            | Edit::Spans { line: i, .. }
            | Edit::Reset(i)
            | Edit::Toggle(i)
            | Edit::Count { line: i, .. }
            | Edit::Move { line: i, .. }
            | Edit::Resize { line: i, .. }
            | Edit::Span { line: i, .. }
            | Edit::Width { line: i, .. } => i,
        };
        if i >= self.doc.lines.len() {
            return false;
        }
        let draggable = matches!(
            event,
            Edit::Width { .. } | Edit::Move { .. } | Edit::Span { .. } | Edit::Resize { .. }
        );
        if !self.doc.lines[i].tune.enabled && !matches!(event, Edit::Reset(_) | Edit::Toggle(_)) {
            return false;
        }
        edit.remember(&self.doc, self.index, draggable);
        self.index = i;
        let l = &mut self.doc.lines[i];
        let count = self
            .page
            .visible_field(i)
            .filter(|r| !r.keep)
            .map_or(l.fit.positions.len(), |row| row.positions.len());
        let first = match event {
            Edit::Bold { start, .. } | Edit::Underline { start, .. } => {
                reader::display_spans(l, self.page.visible_field(i))
                    .into_iter()
                    .find(|s| s.start <= start && s.end > start)
            }
            _ => None,
        };
        let t = &mut l.tune;
        match event {
            Edit::Restore { start, end, .. } => t.restore_range(start, end),
            Edit::Split { start, end, .. } => t.separate(start, end),
            Edit::Bold { start, end, .. } => {
                let weight = if first.as_ref().is_some_and(|s| s.face.weight >= 600) {
                    400
                } else {
                    700
                };
                t.style_range(start, end, |s| s.weight = Some(weight));
            }
            Edit::Underline { start, end, .. } => {
                let underline = !first.as_ref().is_some_and(|s| s.underline);
                t.style_range(start, end, |s| s.underline = Some(underline));
            }
            Edit::Toggle(_) => t.enabled = !t.enabled,
            Edit::Reset(_) => {
                *t = Tuning {
                    enabled: l.review.reason.is_none(),
                    ..Default::default()
                }
            }
            Edit::Count { delta, .. } => {
                let n = if t.limit == 0 { count } else { t.limit };
                t.limit = if delta == 0 {
                    0
                } else {
                    (n as i32 + delta).clamp(1, 10_000) as usize
                };
            }
            Edit::Move { dx, dy, .. } => {
                let origin = l.fit.x.round() as i32;
                let min = l.zone.x - origin;
                let right = l.zone.right() - origin;
                t.dx = dx.clamp(min, (right - 3).max(min));
                t.dy = dy.clamp(
                    l.zone.y - l.ink.y,
                    (l.zone.bottom() - l.ink.bottom()).max(l.zone.y - l.ink.y),
                );
            }
            Edit::Width { left, width, .. } => {
                let pos = left.clamp(l.zone.x, (l.zone.right() - 3).max(l.zone.x));
                t.dx = pos - l.fit.x.round() as i32;
                t.width = width.clamp(3, (l.zone.right() - pos).max(3));
            }
            Edit::Spans { segments, .. } => {
                if let (Some(a), Some(b)) = (segments.first(), segments.last()) {
                    t.separate(a.start, b.end)
                }
                for mut segment in segments {
                    segment.percent = segment.percent.clamp(25, 300);
                    reader::set_segment(t, segment);
                }
            }
            Edit::Resize { segment, .. } => {
                t.separate(segment.start, segment.end);
                reader::resize_segment(t, &segment)
            }
            Edit::Span { mut segment, .. } => {
                t.separate(segment.start, segment.end);
                segment.percent = segment.percent.clamp(25, 300);
                reader::set_segment(t, segment);
            }
            _ => unreachable!(),
        }
        if self.options.step == Step::Row {
            self.reader.reflow_here()
        } else {
            self.reader.reset_history()
        }
        self.reflow();
        true
    }
    pub(super) fn sync_status(&self) {
        use chameleon::desktop::Status;
        let ready = self.editing.is_none()
            && self.reattach_started.is_none()
            && !self.waiting_for_place
            && !self.view.partially_visible()
            && !self.boss;
        self.tray.set_plain(self.plain_active);
        self.tray
            .show_actions(self.hover_only, self.options.wheel, ready);
        if self.editing.is_some() || self.reattach_started.is_some() {
            self.tray.pin_result(None);
        }
        self.tray.set(if self.boss {
            Status::Hidden
        } else if self.reattach_started.is_some() || self.pending_rebuild.is_some() {
            Status::Measuring
        } else if self.waiting_for_place {
            Status::Waiting
        } else if self.editing.is_some() {
            Status::Editing
        } else {
            Status::Reading
        });
    }

    // Retain the session, book cursor, and last accepted capture. A failed
    // relocation never asks the main window to appear.
    pub(super) fn suspend(&mut self, why: &str) {
        self.cancel_rebuild();
        self.reattach_started = None;
        self.waiting_for_place = true;
        self.hold_reason = Some(why.to_owned());
        self.inbox.drain();
        let _ = self.view.suspend();
        self.sync_status();
    }
    pub(super) fn resume_previous_or_suspend(&mut self, why: &str) {
        self.cancel_rebuild();
        self.reattach_started = None;
        if !self.waiting_for_place
            && !self.paused
            && !self.boss
            && self.options.watch_region
            && self.view.recover_previous()
        {
            self.inbox.drain();
            self.hold_reason = None;
            self.sync_status();
        } else {
            self.suspend(why);
        }
    }
    pub(super) fn report_search(&self, status: &'static str, reused: usize) {
        if !cfg!(test)
            && let Some(t) = self.reattach_started
        {
            let _ = chameleon::diagnostics::log_relocation(
                status,
                t.elapsed().as_millis() as u64,
                (self.region.w, self.region.h),
                self.doc.lines.len(),
                self.hover_only,
                reused,
            );
        }
    }
    pub(super) fn begin_search(&mut self) -> Result<()> {
        if self.reattach_started.is_some() {
            return Ok(());
        }
        self.reattach_started = Some(std::time::Instant::now());
        self.report_search("started", 0);
        self.sync_status();
        if let Err(e) = self.view.reattach() {
            self.report_search("unavailable", 0);
            self.reattach_started = None;
            return Err(e);
        }
        Ok(())
    }
    pub(super) fn cancel_rebuild(&mut self) {
        if let Some(flag) = self.pending_rebuild.take() {
            flag.store(true, std::sync::atomic::Ordering::Release);
        }
    }
    pub(super) fn action(&mut self, action: Action) -> Result<bool> {
        // Closing belongs to the editor even while a relocation is pending.
        if action == Action::CloseReader {
            return Ok(false);
        }
        let action = match action {
            Action::Scene => Action::Reattach,
            other => other,
        };
        if action == Action::Detached {
            if !self.boss {
                let issue = self.view.error();
                self.suspend(issue.as_deref().unwrap_or(
                    if chameleon::desktop::motion_unavailable() {
                        "底图暂时不可用，请重吸附或重新框选"
                    } else {
                        "页面位置已变化，可重吸附或重新框选"
                    },
                ));
            }
            return Ok(true);
        }
        if self.reattach_started.is_some() || self.pending_rebuild.is_some() {
            match action {
                // A timeout is delivered through the same completion as a
                // search result. Dropping it used to strand a hidden reader.
                Action::ReattachDone => {}
                Action::Boss | Action::Edit | Action::Exit | Action::Select => {
                    self.report_search("cancelled", 0);
                    self.reattach_started = None;
                    if action == Action::Boss {
                        self.waiting_for_place = true;
                    }
                    self.cancel_rebuild();
                }
                _ => return Ok(true),
            }
        }
        if action == Action::Boss {
            let next = !self.boss;
            if !next && self.waiting_for_place {
                let _ = self.view.suspend();
            }
            self.view.set_boss(next)?;
            self.boss = next;
            self.sync_status();
            if next {
                self.inbox.drain();
            }
            return Ok(true);
        }
        if action == Action::ReattachDone {
            if self.boss {
                let _ = self.view.take_reattach();
                return Ok(true);
            }
            if let Some(result) = self.view.take_reattach() {
                match result {
                    Ok((region, owner)) => {
                        self.report_search("located", self.doc.lines.len());
                        self.reattach_started = None;
                        self.region = region;
                        self.anchor = Some(owner);
                        self.hold_reason = None;
                        if std::mem::take(&mut self.waiting_for_place) {
                            self.paused = false;
                            self.show()?
                        }
                    }
                    Err(message) => {
                        let status = if message.contains("超时") {
                            "timeout"
                        } else if message.contains("遮挡") {
                            "occluded"
                        } else if message.contains("相同") || message.contains("相似") {
                            "ambiguous"
                        } else if message.contains("取消") {
                            "cancelled"
                        } else if message.contains("变化") {
                            "changed_again"
                        } else if message.contains("目标窗口") {
                            "focus_lost"
                        } else {
                            "not_located"
                        };
                        self.report_search(status, 0);
                        self.reattach_started = None;
                        self.resume_previous_or_suspend(&message);
                    }
                }
            }
            return Ok(true);
        }
        if self.waiting_for_place
            && !self.boss
            && matches!(
                action,
                Action::Edit | Action::Select | Action::Settings | Action::Library | Action::Exit
            )
        {
            return Ok(false);
        }
        if (self.boss || self.waiting_for_place && action != Action::Reattach)
            && !matches!(action, Action::Edit | Action::Exit)
        {
            self.inbox.drain();
            return Ok(true);
        }
        match action {
            Action::Reattach => {
                if self.waiting_for_place {
                    // A native failure may have destroyed all presentation
                    // surfaces. Recreate only a paused template for retry.
                    self.paused = true;
                    self.show()?;
                    self.view.suspend()?;
                }
                if self.editing.is_some() {
                    self.amend(Edit::Done);
                    self.show()?;
                }
                self.begin_search()?;
                return Ok(true);
            }
            Action::PinToolbar => {
                self.options.toolbar_pinned = !self.options.toolbar_pinned;
            }
            Action::CycleStep => {
                if self.editing.is_some() {
                    return Ok(true);
                }
                self.options.step = match self.options.step {
                    Step::Page => Step::Row,
                    Step::Row => Step::Single,
                    Step::Single => Step::Page,
                };
                self.reader.reset_history();
                self.reflow();
            }
            Action::Adjust(field, up) => {
                let Some(controls) = self.type_controls.as_mut() else {
                    return Ok(true);
                };
                let prior = controls.style.clone();
                if !controls.adjust(field, up) {
                    return Ok(true);
                }
                chameleon::plain::reflow(&mut self.doc, &controls.style);
                let next = self.options.page(&self.reader, &self.doc, 0);
                if self.doc.lines.is_empty() || next.rows.iter().all(|r| r.keep) {
                    controls.style = prior;
                    chameleon::plain::reflow(&mut self.doc, &controls.style);
                    return Ok(true);
                }
                self.index = 0;
                self.reader.reset_history();
                self.page = next;
            }
            Action::OpacityDown | Action::OpacityUp | Action::OpacityReset => {
                if !self.plain_active {
                    return Ok(true);
                }

                let value = self.options.opacity;
                self.options.opacity = match action {
                    Action::OpacityDown => value.saturating_sub(5).clamp(20, 100),
                    Action::OpacityUp => value.saturating_add(5).clamp(20, 100),
                    _ => 100,
                };
                if self.options.opacity == value {
                    return Ok(true);
                }
            }
            Action::Hover => {
                self.hover_only = !self.hover_only;
            }
            Action::PrevChapter | Action::NextChapter => {
                if self.editing.is_some() {
                    return Ok(true);
                }
                let i = self
                    .chapter_starts
                    .partition_point(|&n| n <= self.reader.offset);
                let pick = if action == Action::NextChapter {
                    Some(i)
                } else {
                    i.checked_sub(2)
                };
                let Some(&pos) = pick.and_then(|idx| self.chapter_starts.get(idx)) else {
                    return Ok(true);
                };
                let old = self.reader.offset;
                let prior_turn = self.reader.row_turn;
                let prior_anchor = self.reader.row_anchor;
                let history = std::mem::take(&mut self.reader.history);
                self.reader.seek(pos);
                self.reader.history.push(old);
                let prev_mode = std::mem::replace(&mut self.mode, Mode::Replace);
                self.reflow();
                if let Err(e) = self.show() {
                    self.reader.offset = old;
                    self.reader.history = history;
                    self.reader.row_turn = prior_turn;
                    self.reader.row_anchor = prior_anchor;
                    self.mode = prev_mode;
                    self.reflow();
                    return Err(e);
                }
                if let Some(k) = &self.progress_key {
                    workspace::write_progress(k, self.reader.offset)
                }
                return Ok(true);
            }
            Action::DirectInput => {
                let mut changed = false;
                for msg in self.inbox.drain() {
                    changed |= self.amend(msg);
                }
                if !changed {
                    return Ok(true);
                }
            }
            Action::Direct => {
                if self.editing.is_some() {
                    self.amend(Edit::Done);
                } else {
                    // A cropped target cannot host the edit grips. Keep the
                    // normal wheel surface until the whole area returns.
                    if self.view.refresh_blocked() {
                        return Ok(true);
                    }
                    if let Some(owner) = self.located_target().1 {
                        owner.activate();
                    }
                    self.begin_edit();
                }
            }
            Action::Toggle => {
                if self.editing.is_some() {
                    self.amend(Edit::Done);
                }
                self.paused = !self.paused;
                if !self.paused
                    && let Some(owner) = self.anchor
                {
                    owner.activate()
                }
            }
            Action::Wheel => {
                if self.editing.is_some() {
                    return Ok(true);
                }
                self.options.wheel = !self.options.wheel;
            }
            Action::ResumeText => {
                if self.mode != Mode::Source || self.editing.is_some() {
                    return Ok(true);
                }
                self.mode = Mode::Replace;
            }
            Action::Compare => {
                if self.editing.is_some() {
                    return Ok(true);
                }
                self.mode = if self.mode == Mode::Source {
                    Mode::Replace
                } else {
                    Mode::Source
                };
            }
            Action::Next | Action::Previous | Action::WheelDown | Action::WheelUp => {
                if self.editing.is_some()
                    || (!self.options.wheel
                        && matches!(action, Action::WheelDown | Action::WheelUp))
                    || self.paused
                    || self.view.position_lost()
                    || {
                        let (region, owner) = self.located_target();
                        owner.is_some_and(|a| a.point(region, true).is_none())
                    }
                {
                    return Ok(true);
                }
                let forward = matches!(action, Action::Next | Action::WheelDown);
                // Keep the previous cursor and bounded navigation history
                // until the native surface has acknowledged the new frame.
                let offset = self.reader.offset;
                let prior_turn = self.reader.row_turn;
                let history = self.reader.history.clone();
                let moved =
                    self.options
                        .turn(forward, &mut self.reader, &self.doc, self.index, &self.page);
                if moved {
                    let prior_mode = std::mem::replace(&mut self.mode, Mode::Replace);
                    let prior_page = std::mem::take(&mut self.page);
                    self.page =
                        self.options
                            .after_turn(&self.reader, &self.doc, self.index, &prior_page);
                    if let Err(error) = self.show() {
                        self.reader.offset = offset;
                        self.reader.history = history;
                        self.reader.row_turn = prior_turn;
                        self.mode = prior_mode;
                        self.page = prior_page;
                        return Err(error);
                    }
                    if let Some(k) = &self.progress_key {
                        workspace::write_progress(k, self.reader.offset)
                    }
                    return Ok(true);
                }
                return Ok(true);
            }
            Action::Start => return Ok(true),
            _ => return Ok(false),
        }
        self.show()?;
        Ok(true)
    }
}
