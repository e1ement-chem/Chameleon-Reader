//! Overlay ownership lives on its own Win32 message thread. Position tracking
//! continues even when the editor's rendering loop has stopped drawing frames.
mod direct;
mod motion;
mod paint;
mod pointer;
pub fn motion_unavailable() -> bool {
    motion::unavailable()
}
pub use direct::{DirectAction, DirectFrame, DirectLine};
#[cfg(test)]
#[path = "tracking/edge.rs"]
mod edge_follow;
mod toolbar;
#[cfg(test)]
#[path = "tracking/native.rs"]
mod tracking_native;
mod wheel;
pub use wheel::Notches as WheelAccumulator;
pub fn wheel_unavailable() -> bool {
    wheel::unavailable()
}
use crate::reading::Reading;
use std::time::{Duration, Instant};

use super::tracking::{self, Search, WindowClip};
use super::{Action, Anchor, Overlay, checked};
use crate::model::Rect;
use anyhow::{Context, Result, ensure};
use image::RgbImage;
use std::ptr::null_mut;
use std::sync::{
    Arc, Mutex,
    mpsc::{self, Receiver, Sender},
};
use std::thread::{self, JoinHandle};
use windows_sys::Win32::{
    Graphics::Dwm::DwmFlush, System::Threading::GetCurrentThreadId, UI::WindowsAndMessaging::*,
};

const COMMAND: u32 = WM_APP + 441;

#[derive(Clone, Copy, Default)]
struct FollowState {
    target: Option<Rect>,
    blocked: bool,
    lost: bool,
}
impl FollowState {
    fn resolved(
        original: Rect,
        region: Rect,
        visible: Rect,
        attached: bool,
        occupied: bool,
    ) -> Self {
        // The editor applies Anchor::point itself. Preserve the coordinates
        // established by the last successful explicit reattachment.
        let blocked = region != visible || occupied;
        Self {
            target: (attached && !blocked).then_some(original),
            blocked,
            lost: false,
        }
    }
    fn hidden() -> Self {
        Self {
            blocked: true,
            lost: true,
            ..Default::default()
        }
    }
}
#[derive(Clone, Debug, Default)]
pub struct Presentation {
    pub type_controls: Option<Box<crate::plain::Controls>>,
    pub hotkey_labels: Option<Arc<[String; super::KEY_COUNT]>>,
    /// Last verified part of the same document, in selection coordinates.
    /// Only a search hint. Never grant visibility based on the old clip.
    pub previous_clip: Option<Rect>,
    /// Extra coverage at the measured source ink, with explicit cutouts.
    /// Produced by replacement_guard for this page only.
    pub guard: Option<Arc<image::GrayImage>>,
    /// Standalone text coverage. No host pixels are uploaded to this layer.
    pub overlay_ink: Option<(Arc<image::GrayImage>, [u8; 3])>,
    pub boss: bool,
    pub hover_only: Option<bool>,
    pub chapter_info: Option<(usize, usize)>,
    pub direct: Option<DirectFrame>,
    pub reading: Reading,
    pub progress_per_mille: u16,
    pub paused: bool,
    pub compare: bool,
    pub at_end: bool,
    /// Manual reading zones, local to the selection. Empty means all.
    pub regions: Vec<Rect>,
    pub excluded: Vec<Rect>,
}

#[cfg(test)]
static WHEEL_CROP: Mutex<Option<Rect>> = Mutex::new(None);

enum Request {
    Frame {
        rgb: RgbImage,
        region: Rect,
        anchor: Option<Anchor>,
        mask: Option<Arc<RgbImage>>,
        reply: Sender<Result<()>>,
        presentation: Option<Box<Presentation>>,
    },
    Toggle,
    SampleNotice(String),
    Reattach,
    CancelReattach,
    Suspend,
    Recover(Sender<bool>),
    Boss(bool, Sender<()>),
    Hide(Sender<()>),
    Exit,
}

const LAYOUT_WAIT: Duration = Duration::from_secs(65);
struct PendingLayout {
    location: tracking::Located,
    started: Instant,
}

struct Session {
    view: Overlay,
    input: pointer::Surface,
    watcher: motion::Watcher,
    recovery: Option<tracking::Recovery>,
    scroll_clip: Option<Rect>,
    resume_clip: Option<Rect>,
    keep_until: Option<Instant>,
    search: Option<Search>,
    request_foreground: isize,
    activating: Option<(tracking::Located, Instant)>,
    pending: Option<PendingLayout>,
    hold: bool,
    following: Arc<Mutex<FollowState>>,
    attachment: Arc<Mutex<AttachmentState>>,
    mask: Option<Arc<RgbImage>>,
    guard: Option<Arc<image::GrayImage>>,
    overlay_ink: Option<(Arc<image::GrayImage>, [u8; 3])>,
    view_clip: WindowClip,
    region: Rect,
    anchor: Option<Anchor>,
    paused: bool,
    boss: bool,
    hover_only: bool,
    hovering_since: Option<Instant>,
    outside: Option<Instant>,
    toolbar: Option<toolbar::Toolbar>,
    poll_at: Instant,
    render_failures: u8,
    direct: Option<direct::Direct>,
    wheel: wheel::Wheel,
    compare: bool,
    restore_text: Option<Instant>,
    at_end: bool,
    options: Reading,
    anchored_once: bool,
    sample_tip: Option<toolbar::SampleTip>,
}
impl Session {
    fn accepts_update(
        &self,
        region: Rect,
        owner: Option<Anchor>,
        mask: Option<&Arc<RgbImage>>,
    ) -> bool {
        if !self.hold && self.pending.is_none() {
            return true;
        }
        if self
            .mask
            .as_ref()
            .zip(mask)
            .is_some_and(|(a, b)| Arc::ptr_eq(a, b))
        {
            return true;
        }
        let Some(wait) = &self.pending else {
            return false;
        };
        let expected = &wait.location;
        !self.boss
            && wait.started.elapsed() < LAYOUT_WAIT
            && region == expected.area
            && owner.is_some_and(|a| {
                a.same_owner(&expected.owner)
                    && a.original == expected.owner.original
                    && a.dpi == expected.owner.dpi
            })
            && mask
                .zip(expected.changed.as_ref())
                .is_some_and(|(new, old)| **new == **old)
            && Self::owner_position(expected.owner, region, false) == Some((region.x, region.y))
            && tracking::still_visible(region, expected.owner)
    }
    fn owner_position(owner: Anchor, r: Rect, editing: bool) -> Option<(i32, i32)> {
        let require_front = !editing;
        #[cfg(test)]
        let require_front = require_front && !tracking::private::can_follow(owner);
        owner.point(r, require_front)
    }
    fn begin_reattach(&mut self) -> Result<(), String> {
        if self.boss || self.direct.is_some() {
            return Err("请先恢复阅读，再重吸附".to_owned());
        }
        if self.search.is_some() || self.activating.is_some() || self.pending.is_some() {
            return Ok(());
        }
        let mask = self.mask.clone().ok_or("缺少原始图像，请重新框选")?;
        self.recovery = None;
        self.request_foreground = unsafe { GetForegroundWindow() } as isize;
        // Keep a previously verified, capture-excluded overlay visible
        // while searching. Never keep it over an unverified host.
        let previous = self.anchor.and_then(|a| {
            Self::owner_position(a, self.region, false)
                .map(|(x, y)| (Rect::new(x, y, self.region.w, self.region.h), a))
        });
        if self.view.visible
            && self.view.protected
            && self.scroll_clip.is_none()
            && self.watcher.verified_visible()
            && previous.is_some()
        {
            self.keep_until = Some(Instant::now() + Duration::from_millis(190));
            self.watcher.stop_sampling();
            self.hide_input();
            if let Some(bar) = &mut self.toolbar {
                bar.hide()
            }
        } else {
            self.keep_until = None;
            self.hide_layers();
        }
        self.search = Some(Search::begin(mask)?);
        Ok(())
    }
    fn located(&mut self) {
        self.keep_until = None;
        self.recovery = None;
        self.scroll_clip = None;
        self.hold = false;
    }

    // If a new match failed, never display its bitmap. Start a bounded
    // same-window search using only the previous verified binding. All
    // foreground, clipping and uniqueness tests run again before painting.
    fn recover_previous(&mut self) -> bool {
        let Some(owner) = self.anchor.filter(Anchor::alive) else {
            return false;
        };
        if self.boss
            || self.paused
            || self.compare
            || self.direct.is_some()
            || self.mask.is_none()
            || !self.watcher.can_retry()
        {
            return false;
        }
        self.cancel_pending();
        self.hide_layers();
        self.hold = false;
        self.recovery = Some(tracking::Recovery::new(self.region, owner));
        true
    }

    fn finish_reattach(&mut self, result: AttachmentResult) {
        self.search = None;
        self.activating = None;
        self.keep_until = None;
        let mut slot = self.attachment.lock().unwrap();
        slot.image = None;
        let matched = result.is_ok();
        if let Ok((area, owner)) = &result {
            self.region = *area;
            self.anchor = Some(*owner);
            slot.current = Some((*area, *owner));
        }
        slot.result = Some(result);
        drop(slot);
        if matched {
            self.located();
        } else {
            self.hold = true;
            self.hide_layers();
        }
    }
    fn cancel_pending(&mut self) {
        if self.pending.take().is_some() {
            // The previous binding still exists, but its coordinates may
            // now overlap changed text. Do not paint an obsolete frame.
            self.hold = true;
            let mut slot = self.attachment.lock().unwrap();
            slot.image = None;
            slot.result = None;
        }
    }
    fn poll_reattach(&mut self) -> bool {
        if self
            .pending
            .as_ref()
            .is_some_and(|wait| wait.started.elapsed() >= LAYOUT_WAIT)
        {
            self.cancel_pending();
            self.finish_reattach(Err("更新排版超时，请重吸附或重新框选".into()));
            return true;
        }
        if let Some(search) = self.search.as_ref() {
            let Some(outcome) = search.poll() else {
                return false;
            };
            self.search = None;
            match outcome {
                Ok(location)
                    if !self.boss && tracking::still_visible(location.area, location.owner) =>
                {
                    let (r, owner) = (location.area, location.owner);
                    let current = unsafe { GetForegroundWindow() };
                    // Only honour the original explicit request. If focus
                    // moved to a different app during the search, wait for
                    // the target or report the loss, don't take focus back.
                    if Self::owner_position(owner, r, false).is_none()
                        && (current.is_null()
                            || current as isize == self.request_foreground
                            || super::pid(current) == std::process::id())
                    {
                        owner.activate();
                    }
                    self.activating = Some((location, Instant::now()));
                }
                Ok(_) => {
                    self.hold = true;
                    self.finish_reattach(Err("目标已移动或被遮挡，请重试".into()));
                    return true;
                }
                Err(e) => {
                    self.finish_reattach(Err(e.message));
                    return true;
                }
            }
        }
        let Some((location, requested)) = self.activating.as_ref() else {
            return false;
        };
        let (r, owner) = (location.area, location.owner);
        if self.boss || !tracking::still_visible(r, owner) {
            self.hold = true;
            self.finish_reattach(Err("目标已移动或被遮挡，请重试".into()));
        } else if Self::owner_position(owner, r, false) == Some((r.x, r.y)) {
            if let Some(image) = location.changed.clone() {
                self.hide_view();
                self.keep_until = None;
                self.watcher.pause();
                let mut slot = self.attachment.lock().unwrap();
                slot.image = Some(image);
                slot.result = Some(Ok((r, owner)));
                self.pending = self.activating.take().map(|(location, _)| PendingLayout {
                    location,
                    started: Instant::now(),
                });
            } else {
                self.finish_reattach(Ok((r, owner)));
            }
        } else if requested.elapsed() >= Duration::from_millis(350) {
            self.hold = true;
            self.finish_reattach(Err("请先切到目标窗口后重试".into()));
        } else {
            return false;
        }
        true
    }
    fn new(region: Rect, anchor: Option<Anchor>, hover_only: bool, toolbar: bool) -> Result<Self> {
        let view = Overlay::new()?;
        let input = pointer::Surface::new()?;
        let toolbar = toolbar.then(toolbar::Toolbar::new).transpose()?;
        Ok(Self {
            view,
            input,
            watcher: Default::default(),
            recovery: None,
            scroll_clip: None,
            resume_clip: None,
            keep_until: None,
            search: None,
            request_foreground: 0,
            activating: None,
            pending: None,
            hold: false,
            following: Arc::default(),
            attachment: Arc::default(),
            mask: None,
            guard: None,
            overlay_ink: None,
            view_clip: WindowClip::default(),
            region,
            anchor,
            paused: false,
            boss: false,
            hover_only,
            hovering_since: None,
            outside: None,
            toolbar,
            poll_at: Instant::now(),
            render_failures: 0,
            direct: None,
            wheel: Default::default(),
            compare: false,
            restore_text: None,
            at_end: false,
            options: Reading::default(),
            anchored_once: false,
            sample_tip: None,
        })
    }

    fn position(&self) -> Result<Option<(i32, i32)>> {
        let editing = self.direct.as_ref().is_some_and(|d| d.owns_foreground());
        if let Some(anchor) = self.anchor {
            ensure!(
                anchor.alive(),
                "原窗口已关闭，请打开原页面后重吸附或重新框选"
            );
            return Ok(Self::owner_position(anchor, self.region, editing));
        }
        let active = unsafe { GetForegroundWindow() };
        if !editing && !active.is_null() && super::pid(active) == std::process::id() {
            return Ok(None);
        }
        Ok(Some((self.region.x, self.region.y)))
    }

    fn configure(&mut self, state: &mut Presentation) -> Result<()> {
        self.guard = state.guard.take();
        self.overlay_ink = state.overlay_ink.take();
        self.hover_only = state.hover_only.unwrap_or(self.hover_only);
        self.boss = state.boss;
        self.paused = state.paused;
        self.at_end = state.at_end;
        if state.compare != self.compare {
            self.restore_text = state
                .compare
                .then(|| Instant::now() + Duration::from_millis(1600));
        }
        self.compare = state.compare;
        self.options = state.reading;
        if let Some(frame) = state.direct.take() {
            if let Some(d) = self.direct.as_mut() {
                d.set(frame)
            } else {
                self.direct = Some(direct::Direct::new(frame)?);
            }
        } else if let Some(mut d) = self.direct.take() {
            d.hide();
        }
        self.wheel.configure(self.options);
        self.input.regions(std::mem::take(&mut state.regions));
        if self.direct.is_some() || self.boss || self.paused || self.compare {
            self.hide_input();
        } else if !self.options.wheel {
            self.wheel.hide();
        }
        if let Some(editor) = self.direct.as_mut() {
            editor.configure_wheel(self.options);
        }
        if let Some(toolbar) = &mut self.toolbar {
            toolbar.notches.configure(self.options)
        }
        if let Some(t) = self.toolbar.as_mut() {
            t.hotkey_labels = state.hotkey_labels.take();
            t.plain = self.overlay_ink.is_some() || state.type_controls.is_some();
            t.set_controls(state.type_controls.as_deref());
            t.set_options(self.options.wheel, self.compare);
            t.set_progress(self.options, state.progress_per_mille, self.at_end);
            t.set_chapters(state.chapter_info);
        }
        Ok(())
    }
    fn frame(
        &mut self,
        rgb: &RgbImage,
        region: Rect,
        anchor: Option<Anchor>,
        mask: Option<&RgbImage>,
        excluded: &[Rect],
    ) -> Result<()> {
        ensure!(
            region.w > 0 && region.h > 0 && rgb.dimensions() == (region.w as u32, region.h as u32),
            "换文图像尺寸与屏幕选区不一致"
        );
        self.region = region;
        self.anchor = anchor;
        let pos = if self.paused { None } else { self.position()? };
        if pos.is_none() || self.boss || self.paused {
            self.hide_view();
        }
        let (x, y) = pos.unwrap_or((region.x, region.y));
        let alpha = ((u16::from(self.options.opacity.clamp(20, 100)) * 255 + 50) / 100) as u8;
        let guard = self.guard.as_ref();
        self.input.exclude(excluded);
        let watch = self.options.watch_region
            && self.anchor.is_some()
            && !self.paused
            && !self.compare
            && self.direct.is_none()
            && motion::available();
        self.watcher.frame(
            watch,
            mask,
            rgb,
            alpha,
            self.view.protected,
            guard.map(Arc::as_ref),
        );
        let ink = self.overlay_ink.take();
        let surface = match &ink {
            Some((coverage, color)) => super::Surface::Ink(coverage, *color),
            None => super::Surface::Replacement {
                base: mask,
                guard: guard.map(Arc::as_ref),
            },
        };
        self.view
            .update_with_alpha(rgb, (x, y), surface, excluded, alpha)?;
        self.tick()
    }

    fn tick(&mut self) -> Result<()> {
        #[cfg(test)]
        let pointer = tracking::private::pointer();
        #[cfg(not(test))]
        let pointer = None;
        let pointer = pointer.or_else(|| {
            (self.hover_only
                || self.toolbar.is_some()
                || self.direct.is_some()
                || self.options.wheel
                || self.watcher.needs_wheel_hint())
            .then(toolbar::cursor)
            .flatten()
        });
        let result = self.tick_at(pointer);
        if result.is_err()
            && self.render_failures < 3
            && self.anchor.is_some_and(|owner| owner.alive())
            && unsafe { IsWindow(self.view.hwnd) != 0 }
        {
            // A transient SetWindowRgn / SetWindowPos failure must not dispose
            // of the long-lived session. Retry only after hiding its input.
            self.render_failures += 1;
            self.hide_layers();
            return Ok(());
        }
        self.render_failures = 0;
        result
    }

    fn tick_at(&mut self, pointer: Option<(i32, i32)>) -> Result<()> {
        if self.boss || self.search.is_some() || self.activating.is_some() {
            if self.boss
                && let Some(bar) = self.toolbar.as_mut()
            {
                bar.leave(pointer);
            }
            if let Some(recovery) = &mut self.recovery {
                recovery.pause();
            }
            if !self.boss
                && self.keep_until.is_some_and(|until| until > Instant::now())
                && let Some(anchor) = self.anchor
                && let Some((x, y)) = Self::owner_position(anchor, self.region, false)
                && Some((x, y)) == self.view.position
                && tracking::visible(Some(anchor), Rect::new(x, y, self.region.w, self.region.h))
                    == Some(Rect::new(x, y, self.region.w, self.region.h))
            {
                return Ok(());
            }
            self.keep_until = None;
            self.hide_layers();
            return Ok(());
        }
        if self.pending.is_some() {
            // The tray reports progress. Keep this region entirely clear
            // for the final check, including its top-left corner.
            return Ok(());
        }
        if self.hold || self.paused && self.anchor.is_some_and(|a| !a.alive()) {
            // A paused retry after closing the original window needs its
            // in-memory template, not a live position on the old HWND.
            self.hide_layers();
            return Ok(());
        }
        // Losing focus, an IME popup and a resize are reversible. Keep
        // the native session and the book state, including before the
        // first foreground frame. Only destroying the owner is terminal.
        let mut pos = self.position()?;
        if pos.is_none()
            && self.anchored_once
            && let Some(bar) = self.toolbar.as_mut()
        {
            let fg = unsafe { GetForegroundWindow() };
            if let Some(owner) = self.anchor
                && !fg.is_null()
                && fg as isize != owner.hwnd
                && super::pid(fg) == owner.pid
                && unsafe { GetAncestor(fg, GA_ROOTOWNER) } as isize == owner.hwnd
            {
                bar.obscured();
            } else {
                bar.leave(pointer);
            }
        }
        if let Some(anchor) = self.anchor
            && (self.recovery.is_some() || pos.is_none())
        {
            let Some(owner) = anchor
                .resized()
                .filter(|a| Self::owner_position(*a, self.region, false).is_some())
            else {
                if let Some(retry) = &mut self.recovery {
                    retry.pause()
                }
                self.hide_layers();
                return Ok(());
            };
            let projected = tracking::projections(self.region, anchor.original, owner.original);
            self.hide_layers();
            if !self.watcher.can_retry()
                || self.paused
                || self.compare
                || self.direct.is_some()
                || (self.hover_only
                    && !pointer.is_some_and(|(x, y)| {
                        projected.iter().any(|r| r.contains(x, y))
                            || self.recovery.is_some()
                                && tracking::cursor_over_client(owner, (x, y))
                    }))
            {
                if let Some(retry) = &mut self.recovery {
                    retry.pause()
                }
                return Ok(());
            }
            let retry = self
                .recovery
                .get_or_insert_with(|| tracking::Recovery::new(projected[0], owner));
            let Some((area, visible)) = self.mask.as_ref().and_then(|src| {
                retry.poll(
                    src,
                    self.guard.as_ref(),
                    projected,
                    owner,
                    self.scroll_clip.or(self.resume_clip),
                )
            }) else {
                return Ok(());
            };
            self.region = area;
            self.resume_clip = None;
            self.scroll_clip = (area != visible).then(|| visible.shifted(-area.x, -area.y));
            self.anchor = Some(owner);
            self.attachment.lock().unwrap().current = Some((area, owner));
            self.recovery = None;
            self.watcher.reverified();
            pos = self.position()?;
        }
        // A Win32 move can land between projecting the origin and checking
        // the Z-order. Retry the complete check at the new origin in this
        // same tick. Never commit a crop for a different or covered owner.
        for _ in 0..3 {
            let Some((x, y)) = pos else { break };
            let region = Rect::new(x, y, self.region.w, self.region.h);
            let approved = self.scroll_clip.map_or(region, |r| r.shifted(x, y));
            let visible = tracking::visible(self.anchor, approved);
            if self.anchor.is_some() {
                let latest = self.position()?;
                if latest != pos {
                    pos = latest;
                    continue;
                }
            }
            if let Some(visible) = visible {
                let first = !self.anchored_once;
                self.anchored_once = true;
                return self.paint_region(region, visible, pointer, first);
            }
            if let Some(bar) = self.toolbar.as_mut() {
                bar.obscured();
            }
            break;
        }
        self.hide_layers();
        Ok(())
    }

    fn set_region(&mut self, region: Rect, visible: Rect, gap: Option<Rect>) -> Result<()> {
        self.view_clip
            .update(self.view.hwnd, region, visible, gap)?;
        let editing = self.direct.as_ref().is_some_and(|d| d.owns_foreground());
        let attached = {
            let mut slot = self.attachment.lock().unwrap();
            slot.partial = (region != visible).then(|| visible.shifted(-region.x, -region.y));
            if self.watcher.verified() {
                self.resume_clip = None;
            }
            slot.current.is_some()
        };
        *self.following.lock().unwrap() = FollowState::resolved(
            self.region,
            region,
            visible,
            attached,
            editing || gap.is_some(),
        );
        Ok(())
    }

    fn hide_input(&mut self) {
        self.input.hide();
        self.wheel.hide();
    }
    fn accepting_input(&self) -> bool {
        self.view.visible
            && !self.boss
            && !self.hold
            && !self.paused
            && !self.compare
            && self.direct.is_none()
            && self.pending.is_none()
            && self.search.is_none()
            && self.activating.is_none()
            && self
                .position()
                .ok()
                .flatten()
                .is_some_and(|p| Some(p) == self.view.position)
    }
    fn local_input(&mut self, msg: &MSG) -> Option<(Action, usize)> {
        if !self.input.accepts(msg) || !self.accepting_input() {
            return None;
        }
        if msg.message == pointer::REVEAL {
            if self.options.toolbar_on_hover
                && let Some(bar) = self.toolbar.as_mut()
            {
                bar.secondary_press();
            }
            return None;
        }
        // The wheel hook consumes a successful turn before delivery. This
        // path covers the first tick after entry and a disabled/unavailable hook.
        if wheel::hit_at(msg.lParam) != self.input.hwnd {
            return None;
        }
        if self.options.wheel
            && msg.message == WM_MOUSEWHEEL
            && msg.wParam & 0xffff == 0
            && !wheel::modified()
        {
            return self.wheel.native(msg.wParam);
        }
        self.wheel.reset();
        if let Some(owner) = self.anchor {
            pointer::host_wheel(owner, msg);
        }
        None
    }
    fn hide_view(&mut self) {
        self.hide_input();
        if let Some(t) = &mut self.sample_tip {
            t.hide();
        }
        self.view.hide();
    }
    #[cfg_attr(test, track_caller)]
    fn hide_layers(&mut self) {
        #[cfg(test)]
        if self.view.visible
            && !self.hover_only
            && self.anchor.is_some_and(tracking::private::is_fixture)
        {
            eprintln!(
                "fixture layer hidden at {}: position {:?}, owner {:?}",
                std::panic::Location::caller(),
                self.view.position,
                self.position().ok().flatten()
            );
        }
        self.watcher.pause();
        *self.following.lock().unwrap() = FollowState::hidden();
        self.hovering_since = None;
        self.outside = None;
        self.hide_view();
        if let Some(editor) = self.direct.as_mut() {
            editor.hide()
        }
        if let Some(bar) = self.toolbar.as_mut() {
            bar.hide()
        }
    }

    fn paint_region(
        &mut self,
        region: Rect,
        visible_region: Rect,
        pointer: Option<(i32, i32)>,
        first: bool,
    ) -> Result<()> {
        let (x, y) = (region.x, region.y);
        if self.direct.is_some() {
            self.hide_input();
            if let Some(bar) = self.toolbar.as_mut() {
                bar.hide()
            }
            self.set_region(region, visible_region, None)?;
            self.view.show(x, y)?;
            if let Some(editor) = self.direct.as_mut() {
                if visible_region == region {
                    editor.tick(region, pointer)?;
                } else {
                    editor.hide();
                }
            }
            return Ok(());
        }
        // The text and the toolbar are one hover target. Keep the page
        // visible while adjusting a setting, but route wheel turns through
        // the actual body only.
        let inside = pointer.is_some_and(|(px, py)| visible_region.contains(px, py));
        let engaged = inside
            || self
                .toolbar
                .as_ref()
                .is_some_and(|bar| bar.contains_pointer(visible_region, pointer));
        let ready = if self.hover_only && engaged {
            self.hovering_since
                .get_or_insert_with(Instant::now)
                .elapsed()
                >= Duration::from_millis(self.options.hover_delay_ms.min(1500) as u64)
        } else {
            self.hovering_since = None;
            !self.hover_only
        };
        // A scroll can move every selected pixel away from the old
        // pointer target. On a deliberate hover elsewhere in the same
        // client, verify the old crop periodically. A wheel can continue to
        // move the page with the pointer perfectly still. Never capture while the pointer
        // is outside that window or the user has suspended the reader.
        let probe = if self.hover_only
            && !engaged
            && !self.paused
            && !self.compare
            && self.watcher.can_retry()
            && let Some((x, y)) = pointer
            && !self
                .toolbar
                .as_ref()
                .and_then(|bar| bar.hit_rect())
                .is_some_and(|r| r.pad(12, 12).contains(x, y))
            && self
                .anchor
                .is_some_and(|owner| tracking::cursor_over_client(owner, (x, y)))
        {
            self.outside.get_or_insert_with(Instant::now).elapsed() >= Duration::from_millis(160)
        } else {
            self.outside = None;
            false
        };
        if probe || visible(self.paused, self.hover_only, ready) && !self.compare {
            match self.watcher.check(
                self.anchor,
                self.region,
                region,
                visible_region,
                self.view.visible,
                self.toolbar
                    .as_ref()
                    .map_or_else(Default::default, toolbar::Toolbar::sampling_exclusions),
            ) {
                motion::Check::Allow => {
                    if probe {
                        self.outside = Some(Instant::now());
                        self.watcher.pause();
                    }
                }
                motion::Check::Wait if probe => {}
                motion::Check::Wait => {
                    #[cfg(test)]
                    if self.view.visible
                        && !self.hover_only
                        && self.anchor.is_some_and(tracking::private::is_fixture)
                    {
                        eprintln!("fixture awaiting background @ {region:?}");
                    }
                    *self.following.lock().unwrap() = FollowState::hidden();
                    if let Some(bar) = self.toolbar.as_mut() {
                        // Returning to the text from its controls in
                        // hover-only mode must not drop the strip for one
                        // frame while the new crop is being verified.
                        if self.view.position == Some((x, y))
                            && bar.hit_rect().is_some()
                            && (self.hover_only || self.watcher.needs_wheel_hint())
                            && bar
                                .sampling_exclusions()
                                .iter()
                                .all(|r| r.intersect(visible_region).area() == 0)
                        {
                            bar.reading_tick(
                                visible_region,
                                pointer,
                                self.paused,
                                self.hover_only,
                                self.options.toolbar_on_hover,
                            )?;
                        } else {
                            bar.hide()
                        }
                    }
                    self.hide_view();
                    return Ok(());
                }
                motion::Check::Changed => {
                    if let Some(owner) = self.anchor {
                        self.recovery = Some(tracking::Recovery::new(region, owner));
                    }
                    self.hide_layers();
                    return Ok(());
                }
            }
        } else {
            self.watcher.pause();
        }
        let gap = self
            .watcher
            .gap()
            .zip(self.mask.as_deref())
            .map(|(row, source)| tracking::input_strip(source, row));
        if gap.is_some_and(|line| {
            let strip = line.shifted(x, y);
            strip.intersect(visible_region) == visible_region
        }) {
            // A highlight can cover all of the last visible line. Do not
            // create a zero-area HRGN and turn it into a permanent detach.
            *self.following.lock().unwrap() = FollowState::hidden();
            self.hide_view();
            if let Some(bar) = &mut self.toolbar {
                bar.hide();
            }
            return Ok(());
        }
        self.set_region(region, visible_region, gap)?;
        let typing =
            gap.is_some_and(|g| pointer.is_some_and(|(px, py)| g.contains(px - x, py - y)));
        if let Some(bar) = self.toolbar.as_mut() {
            bar.reading_tick(
                visible_region,
                pointer,
                self.paused,
                self.hover_only,
                self.options.toolbar_on_hover,
            )?;
        }
        // Pausing takes priority over pointer entry. Keep the controls
        // accessible while paused, so a mouse-only user can also resume.
        if visible(self.paused, self.hover_only, ready) {
            let raising = !self.view.visible || self.view.position != Some((x, y));
            self.view.show(x, y)?;
            if self.compare {
                self.hide_input();
            } else {
                self.input
                    .show(self.view.hwnd, region, visible_region, gap)?;
            }
            // When the capture includes our own ink, scrolling to blank
            // paper can leave every transparent pixel unchanged. Listen for
            // a pass-through scroll over this host to trigger a full check.
            if let Some(t) = &mut self.sample_tip
                && !t.tick(
                    visible_region,
                    self.options.opacity,
                    self.toolbar.as_ref().and_then(|t| t.hit_rect()),
                )
            {
                self.sample_tip = None;
            }
            let turn = self.options.wheel && inside && !self.compare && !typing;
            let watch_host = self.watcher.needs_wheel_hint()
                && !self.compare
                && self
                    .anchor
                    .zip(pointer)
                    .is_some_and(|(a, p)| tracking::cursor_over_client(a, p));
            if turn || watch_host {
                #[cfg(test)]
                {
                    *WHEEL_CROP.lock().unwrap() = turn.then_some(visible_region);
                }
                self.wheel.show(
                    visible_region,
                    self.anchor.map_or(0, |a| a.hwnd),
                    self.toolbar.as_ref().and_then(|bar| bar.hit_rect()),
                    self.input.hwnd as isize,
                    watch_host,
                    turn,
                );
            } else {
                self.wheel.hide();
                #[cfg(test)]
                {
                    *WHEEL_CROP.lock().unwrap() = None;
                }
            }
            if first {
                unsafe {
                    DwmFlush();
                }
            }
            if raising && let Some(bar) = self.toolbar.as_ref() {
                bar.raise_if_inset()?;
            }
        } else {
            self.hide_view();
            #[cfg(test)]
            {
                *WHEEL_CROP.lock().unwrap() = None;
            }
        }
        Ok(())
    }
}

fn visible(paused: bool, hover_only: bool, inside: bool) -> bool {
    !paused && (!hover_only || inside)
}

impl Drop for Session {
    fn drop(&mut self) {
        *self.following.lock().unwrap() = FollowState::hidden();
        self.hide_view();
    }
}

type AttachmentResult = Result<(Rect, Anchor), String>;

#[derive(Default)]
struct AttachmentState {
    partial: Option<Rect>,
    current: Option<(Rect, Anchor)>,
    result: Option<AttachmentResult>,
    image: Option<Arc<RgbImage>>,
}

pub struct ReaderWindow {
    thread_id: u32,
    following: Arc<Mutex<FollowState>>,
    attachment: Arc<Mutex<AttachmentState>>,
    requests: Sender<Request>,
    failures: Receiver<String>,
    thread: Option<JoinHandle<()>>,
}

// WM_TIMER is delivered only when the input queue is empty. Keep a real
// deadline on the same queue so a busy application cannot starve host
// visibility changes. With no reader installed, wait indefinitely.
enum Wake {
    Message,
    Deadline,
    Exit,
}
fn next_wake(msg: &mut MSG, deadline: Option<Instant>) -> Wake {
    let Some(deadline) = deadline else {
        return if unsafe { GetMessageW(msg, null_mut(), 0, 0) } > 0 {
            Wake::Message
        } else {
            Wake::Exit
        };
    };
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Wake::Deadline;
        }
        if unsafe { PeekMessageW(msg, null_mut(), 0, 0, PM_REMOVE) } != 0 {
            return if msg.message == WM_QUIT {
                Wake::Exit
            } else {
                Wake::Message
            };
        }
        // Sent messages may be serviced inside PeekMessage. Recompute the
        // budget afterwards and round up to avoid a sub-ms busy loop.
        let delay = deadline.saturating_duration_since(Instant::now());
        let ms = delay.as_micros().div_ceil(1000) as u32;
        let status = unsafe {
            MsgWaitForMultipleObjectsEx(0, std::ptr::null(), ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
        };
        if status == windows_sys::Win32::Foundation::WAIT_FAILED {
            return Wake::Exit;
        }
    }
}

impl ReaderWindow {
    pub fn new(wake: impl Fn() + Send + 'static) -> Result<Self> {
        Self::with_exclusions(Vec::new(), wake)
    }

    pub fn with_exclusions(excluded: Vec<Rect>, wake: impl Fn() + Send + 'static) -> Result<Self> {
        Self::interactive(excluded, false, false, wake, |_| {})
    }

    /// The command callback must only enqueue the action. Rendering or
    /// joining the reader synchronously from its own thread would deadlock.
    pub fn interactive(
        excluded: Vec<Rect>,
        hover_only: bool,
        toolbar: bool,
        wake: impl Fn() + Send + 'static,
        command: impl Fn(Action) + Send + 'static,
    ) -> Result<Self> {
        Self::with_tools(excluded, hover_only, toolbar, wake, command, |_| {})
    }
    pub fn with_tools(
        excluded: Vec<Rect>,
        hover_only: bool,
        toolbar: bool,
        wake: impl Fn() + Send + 'static,
        command: impl Fn(Action) + Send + 'static,
        direct_command: impl Fn(DirectAction) + Send + 'static,
    ) -> Result<Self> {
        let (ready, started) = mpsc::channel();
        let (requests, work) = mpsc::channel::<Request>();
        let (errors, failures) = mpsc::channel::<String>();
        let following = Arc::new(Mutex::new(FollowState::default()));
        let status = following.clone();
        let attachment = Arc::new(Mutex::new(AttachmentState::default()));
        let outcome_slot = attachment.clone();
        let thread = thread::Builder::new()
            .name("chameleon-overlay".into())
            .spawn(move || {
                let mut msg = MSG::default();
                // PostThreadMessageW requires that the recipient already has a queue.
                unsafe {
                    PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
                }
                if ready.send(unsafe { GetCurrentThreadId() }).is_err() {
                    return;
                }
                let mut active = None::<Session>;
                loop {
                    let event = next_wake(&mut msg, active.as_ref().map(|s| s.poll_at));
                    let outcome = if matches!(event, Wake::Exit) {
                        break;
                    } else if matches!(event, Wake::Deadline) {
                        let s = active.as_mut().expect("deadline requires an active reader");
                        let completed = s.poll_reattach();
                        let result = s.tick();
                        if completed {
                            command(Action::ReattachDone);
                        }
                        if !s.boss
                            && !s.hold
                            && s.search.is_none()
                            && s.pending.is_none()
                            && s.activating.is_none()
                            && s.restore_text.is_some_and(|t| t <= Instant::now())
                        {
                            s.restore_text = None;
                            command(Action::ResumeText);
                        }
                        s.poll_at = Instant::now() + Duration::from_millis(16);
                        result
                    } else if msg.hwnd.is_null() && msg.message == COMMAND {
                        match work.try_recv() {
                            Ok(Request::Frame {
                                rgb,
                                region,
                                anchor,
                                mask,
                                reply,
                                mut presentation,
                            }) => {
                                if active.as_ref().is_some_and(|s| {
                                    !s.accepts_update(region, anchor, mask.as_ref())
                                }) {
                                    let _ = reply
                                        .send(Err(anyhow::anyhow!("目标已变化，未应用过期的排版")));
                                    continue;
                                }
                                // A failed layout upload must not commit the new
                                // owner or discard the previous search template.
                                let rollback =
                                    active.as_ref().filter(|s| s.pending.is_some()).map(|s| {
                                        (
                                            s.region,
                                            s.anchor,
                                            s.mask.clone(),
                                            s.attachment.lock().unwrap().current,
                                        )
                                    });
                                let result = (|| {
                                    if active.is_none() {
                                        let mut session =
                                            Session::new(region, anchor, hover_only, toolbar)?;
                                        session.following = status.clone();
                                        session.attachment = outcome_slot.clone();
                                        active = Some(session);
                                    }
                                    let active = active.as_mut().unwrap();
                                    let same_source = active
                                        .mask
                                        .as_ref()
                                        .zip(mask.as_ref())
                                        .is_some_and(|(a, b)| Arc::ptr_eq(a, b));
                                    if active.pending.is_some() && same_source {
                                        return Ok(());
                                    }
                                    if !same_source {
                                        active.recovery = None;
                                        active.scroll_clip = None;
                                        active.resume_clip = presentation
                                            .as_ref()
                                            .and_then(|state| state.previous_clip);
                                        active.watcher.pause();
                                    }
                                    if let Some(state) = presentation.as_mut() {
                                        active.configure(state)?;
                                    } else {
                                        // A raw frame doesn't inherit the previous
                                        // document's transparent cutouts.
                                        active.guard = None;
                                    }
                                    let holes = presentation
                                        .as_ref()
                                        .map_or(excluded.as_slice(), |s| s.excluded.as_slice());
                                    if let Some(expected) = active.pending.as_ref() {
                                        let target =
                                            (expected.location.area, expected.location.owner);
                                        // Upload while hidden. Only after a successful upload
                                        // can the new owner and bitmap become a visible pair.
                                        active.frame(
                                            &rgb,
                                            region,
                                            anchor,
                                            mask.as_deref(),
                                            holes,
                                        )?;
                                        active.mask = mask;
                                        active.pending = None;
                                        *active.attachment.lock().unwrap() = AttachmentState {
                                            current: Some(target),
                                            ..Default::default()
                                        };
                                        active.located();
                                        return active.tick();
                                    }
                                    if !same_source {
                                        active.mask = mask.clone();
                                        *active.attachment.lock().unwrap() =
                                            AttachmentState::default();
                                        active.search = None;
                                        active.activating = None;
                                    }
                                    let (region, anchor) = active
                                        .attachment
                                        .lock()
                                        .unwrap()
                                        .current
                                        .map_or((region, anchor), |(r, a)| (r, Some(a)));
                                    active.frame(&rgb, region, anchor, mask.as_deref(), holes)
                                })();
                                if result.is_err() {
                                    if let (Some((r, a, mask, current)), Some(s)) =
                                        (rollback, active.as_mut())
                                    {
                                        s.hide_layers();
                                        s.pending = None;
                                        s.hold = true;
                                        s.region = r;
                                        s.anchor = a;
                                        s.mask = mask;
                                        *s.attachment.lock().unwrap() = AttachmentState {
                                            current,
                                            ..Default::default()
                                        };
                                    } else {
                                        active = None;
                                    }
                                }
                                let _ = reply.send(result);
                                continue;
                            }
                            Ok(Request::Reattach) => {
                                if let Some(s) = active.as_mut() {
                                    if let Err(message) = s.begin_reattach() {
                                        s.finish_reattach(Err(message));
                                        command(Action::ReattachDone);
                                    }
                                } else {
                                    let mut slot = outcome_slot.lock().unwrap();
                                    slot.result = Some(Err("覆盖窗口已关闭，请重新框选".into()));
                                    slot.image = None;
                                    drop(slot);
                                    command(Action::ReattachDone);
                                }
                                continue;
                            }
                            Ok(Request::Recover(ack)) => {
                                let _ = ack
                                    .send(active.as_mut().is_some_and(Session::recover_previous));
                                continue;
                            }
                            Ok(Request::Suspend) => {
                                if let Some(s) = active.as_mut() {
                                    s.search = None;
                                    s.activating = None;
                                    s.cancel_pending();
                                    s.recovery = None;
                                    s.hold = true;
                                    s.hide_layers();
                                }
                                continue;
                            }
                            Ok(Request::CancelReattach) => {
                                if let Some(s) = active.as_mut() {
                                    s.cancel_pending();
                                    if s.search.is_some() || s.activating.is_some() {
                                        s.finish_reattach(Err("重吸附已取消".to_owned()));
                                        command(Action::ReattachDone);
                                    }
                                }
                                continue;
                            }
                            Ok(Request::Boss(hidden, ack)) => {
                                let result = if let Some(s) = active.as_mut() {
                                    s.boss = hidden;
                                    if hidden {
                                        s.cancel_pending();
                                    }
                                    if hidden && (s.search.is_some() || s.activating.is_some()) {
                                        s.finish_reattach(Err("重吸附已取消".to_owned()));
                                        command(Action::ReattachDone);
                                    }
                                    s.tick()
                                } else {
                                    Ok(())
                                };
                                let _ = ack.send(());
                                result
                            }
                            Ok(Request::SampleNotice(text)) => {
                                if let Some(s) = active.as_mut()
                                    && !s.boss
                                {
                                    s.sample_tip = Some(toolbar::SampleTip::new(text));
                                    s.tick()
                                } else {
                                    Ok(())
                                }
                            }
                            Ok(Request::Toggle) => {
                                if let Some(s) = active.as_mut() {
                                    s.paused = !s.paused;
                                    s.tick()
                                } else {
                                    Ok(())
                                }
                            }
                            Ok(Request::Hide(reply)) => {
                                active = None;
                                unsafe {
                                    DwmFlush();
                                }
                                let _ = reply.send(());
                                continue;
                            }
                            Ok(Request::Exit) | Err(mpsc::TryRecvError::Disconnected) => break,
                            Err(mpsc::TryRecvError::Empty) => continue,
                        }
                    } else if direct::is_event(msg.message) {
                        if let Some(s) = active.as_mut()
                            && !s.boss
                            && s.position().is_ok_and(|x| x.is_some())
                            && let Some(d) = s.direct.as_mut()
                            && let Some(a) = d.message(&msg)
                        {
                            direct_command(a)
                        }
                        continue;
                    } else if msg.hwnd.is_null() && msg.message == wheel::HOST_MOVED {
                        if let Some(s) = active.as_mut()
                            && s.wheel.watches(msg.lParam)
                            && s.view.visible
                            && !s.boss
                            && !s.paused
                            && !s.hold
                            && s.direct.is_none()
                            && s.search.is_none()
                            && s.anchor.is_some()
                            && s.position().ok().flatten().is_some()
                        {
                            s.watcher.host_wheel();
                        }
                        continue;
                    } else if matches!(
                        msg.message,
                        pointer::REVEAL | WM_MOUSEWHEEL | WM_MOUSEHWHEEL
                    ) && active.as_ref().is_some_and(|s| s.input.hwnd == msg.hwnd)
                    {
                        if let Some(s) = active.as_mut()
                            && let Some((action, count)) = s.local_input(&msg)
                        {
                            for _ in 0..count {
                                command(action)
                            }
                        }
                        continue;
                    } else if msg.hwnd.is_null() && msg.message == wheel::SCROLL {
                        if let Some(s) = active.as_mut()
                            && s.accepting_input()
                            && s.options.wheel
                            && let Some((action, count)) = s.wheel.message(msg.wParam, msg.lParam)
                        {
                            for _ in 0..count {
                                command(action)
                            }
                        }
                        continue;
                    } else if toolbar::is_pointer_event(msg.message) {
                        if let Some(s) = active.as_mut()
                            && let Some(bar) = s.toolbar.as_mut()
                            && !s.boss
                            && let Some(action) = bar.message(&msg)
                        {
                            let steps = if toolbar::is_wheel_event(msg.message) {
                                bar.notches.steps()
                            } else {
                                1
                            };
                            // A deliberate close must still work across a focus change.
                            if action == Action::CloseReader
                                || s.position().is_ok_and(|p| p.is_some())
                            {
                                for _ in 0..steps {
                                    command(action)
                                }
                            }
                        }
                        continue;
                    } else {
                        unsafe {
                            TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                        continue;
                    };
                    if let Err(err) = outcome {
                        active = None;
                        if errors.send(format!("{err:#}")).is_err() {
                            break;
                        }
                        wake();
                    }
                }
            })?;
        let thread_id = started.recv().context("无法创建覆盖线程")?;
        Ok(Self {
            thread_id,
            attachment,
            requests,
            failures,
            thread: Some(thread),
            following,
        })
    }

    fn send(&self, request: Request) -> Result<()> {
        self.requests
            .send(request)
            .map_err(|_| anyhow::anyhow!("覆盖线程已退出"))?;
        checked(
            unsafe { PostThreadMessageW(self.thread_id, COMMAND, 0, 0) },
            "无法发送绘制指令",
        )
    }

    pub fn update(
        &self,
        rgb: RgbImage,
        region: Rect,
        anchor: Option<Anchor>,
        mask_from: Option<Arc<RgbImage>>,
    ) -> Result<()> {
        self.present(rgb, region, anchor, mask_from, None)
    }
    pub fn present(
        &self,
        rgb: RgbImage,
        region: Rect,
        anchor: Option<Anchor>,
        mask_from: Option<Arc<RgbImage>>,
        presentation: Option<Presentation>,
    ) -> Result<()> {
        let (reply, rx) = mpsc::channel();
        self.send(Request::Frame {
            rgb,
            region,
            anchor,
            mask: mask_from,
            presentation: presentation.map(Box::new),
            reply,
        })?;
        rx.recv().context("覆盖线程没有返回绘制结果")?
    }

    pub fn sample_notice(&self, text: String) {
        let _ = self.send(Request::SampleNotice(text));
    }
    pub fn set_boss(&self, hidden: bool) -> Result<()> {
        let (tx, rx) = mpsc::channel();
        self.send(Request::Boss(hidden, tx))?;
        rx.recv_timeout(Duration::from_secs(2))
            .context("阅读窗口未响应老板键")?;
        Ok(())
    }
    /// Queue one explicit visible-desktop search. Completion is announced
    /// by ReattachDone on the existing application command dispatcher.
    pub fn reattach(&self) -> Result<()> {
        self.send(Request::Reattach)
    }
    pub fn take_reattach(&self) -> Option<Result<(Rect, Anchor), String>> {
        self.attachment.lock().unwrap().result.take()
    }
    /// A changed match is only a proposal. Read it once on ReattachDone,
    /// verify with desktop::confirm_reattach after layout, then present the
    /// identical RGB as mask_from at the proposed owner and position.
    pub fn take_reattach_image(&self) -> Option<RgbImage> {
        let image = self.attachment.lock().unwrap().image.take()?;
        Some((*image).clone())
    }
    pub fn recover_previous(&self) -> bool {
        let (ack, rx) = mpsc::channel();
        self.send(Request::Recover(ack)).is_ok()
            && rx.recv_timeout(Duration::from_secs(2)).unwrap_or(false)
    }

    /// Abandon a pending search or layout without painting an outdated
    /// replacement. A new manual search still uses the previous template.
    pub fn suspend(&self) -> Result<()> {
        self.send(Request::Suspend)
    }
    pub fn cancel_reattach(&self) -> Result<()> {
        self.send(Request::CancelReattach)
    }
    /// Most recent visible viewport, independent of transient focus loss.
    /// Opening the tray alone does not invalidate an intact scene.
    pub fn partially_visible(&self) -> bool {
        self.viewport_clip().is_some()
    }
    pub fn viewport_clip(&self) -> Option<Rect> {
        self.attachment.lock().unwrap().partial
    }
    pub fn attachment(&self) -> Option<(Rect, Anchor)> {
        self.attachment.lock().unwrap().current
    }
    /// Full matched region in coordinates of the original capture. Safe to
    /// pass through Anchor::point() when refreshing a scrolling application.
    pub fn tracked_region(&self) -> Option<Rect> {
        self.following.lock().unwrap().target
    }

    /// A partial or unverified selection must never become a new template.
    /// An application with no usable capture DC can still refresh manually
    /// at the unshifted, wholly visible window-relative location.
    pub fn refresh_blocked(&self) -> bool {
        self.following.lock().unwrap().blocked
    }

    /// A clipped but verified row can still be paged. A lost target, an
    /// obscuring window or a completely off-screen rectangle cannot.
    pub fn position_lost(&self) -> bool {
        self.following.lock().unwrap().lost
    }

    pub fn toggle(&self) {
        let _ = self.send(Request::Toggle);
    }

    /// Wait until the native window is destroyed and DWM has presented the
    /// uncovered desktop. Recapture cannot accidentally read our own text.
    pub fn hide(&self) {
        let (reply, rx) = mpsc::channel();
        if self.send(Request::Hide(reply)).is_ok() {
            let _ = rx.recv();
        }
    }

    pub fn error(&self) -> Option<String> {
        self.failures.try_recv().ok()
    }
}

impl Drop for ReaderWindow {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            let _ = self.send(Request::Exit);
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
#[test]
fn foreground_poll_is_due_even_with_queued_messages() {
    thread::spawn(|| {
        let mut msg = MSG::default();
        unsafe {
            PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
            assert_ne!(PostThreadMessageW(GetCurrentThreadId(), COMMAND, 0, 0), 0);
        }
        assert!(matches!(
            next_wake(&mut msg, Some(Instant::now())),
            Wake::Deadline
        ));
        assert!(matches!(next_wake(&mut msg, None), Wake::Message));
        assert_eq!(msg.message, COMMAND);
        assert!(matches!(
            next_wake(&mut msg, Some(Instant::now() + Duration::from_millis(15))),
            Wake::Deadline
        ));
    })
    .join()
    .unwrap();
}
