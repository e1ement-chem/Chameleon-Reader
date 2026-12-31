//! Full-desktop relocation only runs on explicit request. The independent
//! change guard observes the active selection. Scrolling recovery is
//! restricted to the same visible foreground client.
//! Search the visible image independently of the old host, then recheck the
//! winning client and pixels immediately before publishing a new binding.
#[cfg(test)]
mod checks;
mod matcher;
#[cfg(test)]
pub(crate) mod private;
mod screen;
mod scroll;
pub(super) use scroll::edge_tolerance;
mod window;

use super::Anchor;
use crate::model::Rect;
use anyhow::{Context, Result, ensure};
use image::RgbImage;
use matcher::Template;
pub(super) use screen::still_visible;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
    thread,
    time::{Duration, Instant},
};
pub(super) use window::{WindowClip, input_strip, visible};

pub(super) struct Located {
    pub area: Rect,
    pub visible: Rect,
    pub owner: Anchor,
    pub changed: Option<Arc<RgbImage>>,
}
pub(super) struct SearchFailure {
    pub message: String,
}
impl SearchFailure {
    pub(super) fn new(message: &str) -> Self {
        Self {
            message: message.to_owned(),
        }
    }
}
pub(super) type Outcome = Result<Located, SearchFailure>;
pub(super) struct Search {
    done: Receiver<Outcome>,
    cancel: Arc<AtomicBool>,
    start: Instant,
}
impl Search {
    pub fn begin(source: Arc<RgbImage>) -> Result<Self, String> {
        #[cfg(not(test))]
        if !super::privacy::input_desktop() {
            return Err("桌面未激活，请切回目标窗口".to_owned());
        }
        Self::run(move |stop| locate(source, stop).map_err(|e| SearchFailure::new(&e.to_string())))
    }
    fn run(job: impl FnOnce(&AtomicBool) -> Outcome + Send + 'static) -> Result<Self, String> {
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name("chameleon-reattach".into())
            .spawn(move || {
                let found = job(&flag);
                if !flag.load(Ordering::Acquire) {
                    let _ = tx.send(found);
                }
            })
            .map_err(|_| "暂时无法启动重吸附".to_owned())?;
        Ok(Self {
            done: rx,
            cancel,
            start: Instant::now(),
        })
    }
    pub fn poll(&self) -> Option<Outcome> {
        if self.start.elapsed() > Duration::from_secs(4) {
            self.cancel.store(true, Ordering::Release);
            return Some(Err(SearchFailure::new("查找超时，请稍后重试")));
        }
        match self.done.try_recv() {
            Ok(r) => Some(r),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(SearchFailure::new("重吸附已取消"))),
        }
    }
}
impl Drop for Search {
    fn drop(&mut self) {
        // A boss-key request, new document or exit must never wait on GDI
        // or an image search, nor let an old result move a later overlay.
        self.cancel.store(true, Ordering::Release);
    }
}

/// Preserve a session across a transient mismatch. Only sample after
/// geometry has settled. Retries back off while the page stays away.
pub(super) struct Recovery {
    expected: Rect,
    owner: Anchor,
    next: Instant,
    attempts: u8,
    work: Option<Search>,
}

impl Recovery {
    pub(super) fn new(expected: Rect, owner: Anchor) -> Self {
        Self {
            expected,
            owner,
            next: Instant::now() + Duration::from_millis(45),
            attempts: 0,
            work: None,
        }
    }
    pub(super) fn pause(&mut self) {
        self.work = None;
        self.next = Instant::now();
        self.attempts = 0;
    }
    pub(super) fn poll(
        &mut self,
        source: &Arc<RgbImage>,
        guard: Option<&Arc<image::GrayImage>>,
        projected: [Rect; 3],
        owner: Anchor,
        previous: Option<Rect>,
    ) -> Option<(Rect, Rect)> {
        let expected = projected[0];
        if self.owner.original != owner.original
            || self.expected != expected
            || !self.owner.same_owner(&owner)
        {
            *self = Self::new(expected, owner);
            return None;
        }
        if let Some(work) = &self.work {
            let result = work.poll()?;
            self.work = None;
            if let Ok(located) = result
                && eligible(owner)
                && screen::still_visible(located.visible, owner)
            {
                return Some((located.area, located.visible));
            }
            self.attempts = self.attempts.saturating_add(1);
            self.next = Instant::now()
                + Duration::from_millis(match self.attempts {
                    1 => 65,
                    2 => 125,
                    3 => 240,
                    4 => 480,
                    _ => 850,
                });
            return None;
        }
        if Instant::now() >= self.next {
            let mask = source.clone();
            let guard = guard.cloned();
            self.work = Search::run(move |cancel| {
                scroll::locate(mask, guard, expected, previous, owner, cancel)
                    .map_err(|e| SearchFailure::new(&e.to_string()))
            })
            .ok();
            self.next = Instant::now() + Duration::from_millis(1800);
        }
        None
    }
}

fn eligible(owner: Anchor) -> bool {
    #[cfg(test)]
    let active = private::can_follow(owner);
    #[cfg(not(test))]
    let active = super::privacy::input_desktop()
        && unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() } as isize
            == owner.hwnd;
    active && owner.alive() && super::window_rect(owner.hwnd as _) == Some(owner.original)
}

/// Common Windows layouts align text to the left, to the centered
/// sheet, or to the trailing tool pane. These positions propose crops;
/// the pixels decide whether any of them may be used.
pub(super) fn projections(region: Rect, before: Rect, after: Rect) -> [Rect; 3] {
    let origin = region.shifted(after.x - before.x, after.y - before.y);
    let dw = after.w - before.w;
    [origin, origin.shifted(dw / 2, 0), origin.shifted(dw, 0)]
}

pub(super) fn cursor_over_client(owner: Anchor, p: (i32, i32)) -> bool {
    window::client(owner.hwnd as _).is_some_and(|r| r.contains(p.0, p.1))
}

fn locate(source: Arc<RgbImage>, cancel: &AtomicBool) -> Result<Located> {
    #[cfg(test)]
    while private::HOLD.load(Ordering::Acquire) && !cancel.load(Ordering::Acquire) {
        thread::sleep(Duration::from_millis(2));
    }
    let reference = Template::new(source.clone()).context("选区特征不足，请重新框选")?;
    // A workbench minimize animation can still occupy the first DWM
    // frame. Retry a missing candidate just once. Never retry ambiguity,
    // protection errors or a failed second check of a matched window.
    let start = Instant::now();
    let first = attempt(&source, &reference, cancel);
    if !first.as_ref().is_err_and(|e| e.is::<matcher::NoMatch>())
        || start.elapsed() > Duration::from_millis(1300)
    {
        return first;
    }
    for _ in 0..9 {
        ensure!(!cancel.load(Ordering::Acquire), "重吸附已取消");
        thread::sleep(Duration::from_millis(20));
    }
    attempt(&source, &reference, cancel)
}

fn attempt(source: &RgbImage, reference: &Template, cancel: &AtomicBool) -> Result<Located> {
    ensure!(!cancel.load(Ordering::Acquire), "重吸附已取消");
    let snapshot = screen::Snapshot::capture(reference.size(), cancel)?;
    let rect = reference.locate(snapshot.view(), cancel, |r| snapshot.allows(r))?;
    let located = snapshot.crop(rect)?;
    drop(snapshot);
    ensure!(!cancel.load(Ordering::Acquire), "重吸附已取消");
    let owner = screen::owner_at(rect).context("原区域被遮挡，请移开上层窗口")?;
    let verified = screen::read_visible(rect, owner)?;
    ensure!(
        screen::stable(&located, &verified),
        "页面已变化，请稍后重试"
    );
    Ok(Located {
        area: rect,
        visible: rect,
        owner,
        changed: (!screen::same_ink(source, &verified)).then(|| Arc::new(verified)),
    })
}

/// One bounded recheck after an explicitly requested reattachment. Invoke
/// on the layout worker before applying its newly analysed document.
pub fn confirm_reattach(region: Rect, anchor: Anchor, verified: &RgbImage) -> bool {
    #[cfg(not(test))]
    let require_front = true;
    #[cfg(test)]
    let require_front = !private::is_fixture(anchor);
    let active = || anchor.point(region, require_front) == Some((region.x, region.y));
    active()
        && screen::read_visible(region, anchor).is_ok_and(|image| {
            screen::stable(verified, &image) || scroll::same_strokes(verified, &image)
        })
        && active()
}
