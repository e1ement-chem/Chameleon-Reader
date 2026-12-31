//! Watch just the bound, visible crop. Detection runs outside the reader and
//! key threads; no screen image, history, title or window identifier is ever
//! persisted. A moved page starts bounded, same-host recovery.
use super::{Anchor, Rect, tracking};
use crate::desktop::privacy;
#[cfg(not(test))]
use crate::desktop::{Dib, Screen};
use image::RgbImage;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};
const WINDOW: Duration = Duration::from_millis(260);
const CHECK: Duration = Duration::from_millis(48);
const WHEEL_SETTLE: Duration = Duration::from_millis(64);
const WHEEL_LIMIT: Duration = Duration::from_millis(148);
const STALL: Duration = Duration::from_secs(2);
const MAX_PIXELS: i64 = 10_000_000;
const STATUS_OFF: u8 = 0;
const STATUS_OK: u8 = 1;
const STATUS_UNAVAILABLE: u8 = 2;
static STATUS: AtomicU8 = AtomicU8::new(STATUS_OFF);
pub(crate) fn unavailable() -> bool {
    STATUS.load(Ordering::Acquire) == STATUS_UNAVAILABLE
}
#[cfg(test)]
pub(crate) static PRIVATE: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy)]
struct Sample {
    x: i32,
    y: i32,
    original: [u8; 3],
    drawn: [u8; 3],
    clear: bool,
    edge: bool,
    tolerance: u8,
    tile: usize,
}
fn diff(a: [u8; 3], b: [u8; 3]) -> u8 {
    (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap_or(0)
}
struct Pattern {
    points: Vec<Sample>,
    clear_only: AtomicBool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    Stable,
    Row(i32, i32),
    Maybe,
    Moved,
    SelfImage,
    Covered,
    VerifyUncovered,
    Unknown,
}

impl Pattern {
    fn new(source: &RgbImage, drawn: &RgbImage, alpha: u8) -> Self {
        let (w, h) = source.dimensions();
        // A dense set of horizontal and vertical stroke edges plus paper.
        // Sampling offsets vary by row so a regular font cannot alias the grid.
        let step = ((f64::from(w) * f64::from(h) / 33000.).sqrt().ceil() as u32).max(1);
        let mut points = Vec::with_capacity(34000.min((w * h) as usize));
        for y in (0..h).step_by(step as usize) {
            let start = (y / step * 7 + y / step / 3) % step;
            for x in (start..w).step_by(step as usize) {
                let original = source[(x, y)].0;
                let rgb = drawn[(x, y)].0;
                let rendered = std::array::from_fn(|i| {
                    ((u32::from(rgb[i]) * u32::from(alpha)
                        + u32::from(original[i]) * u32::from(255 - alpha)
                        + 127)
                        / 255) as u8
                });
                let high = [
                    (x.saturating_sub(2), y),
                    ((x + 2).min(w - 1), y),
                    (x, (y + 2).min(h - 1)),
                ]
                .into_iter()
                .any(|p| diff(original, source[p].0) > 45);
                points.push(Sample {
                    x: x as i32,
                    y: y as i32,
                    original,
                    drawn: rendered,
                    clear: original == rgb,
                    edge: high,
                    tolerance: tracking::edge_tolerance(source, x, y).max(36),
                    tile: (x * 12 / w + (y * 8 / h) * 12) as usize,
                });
            }
        }
        Self {
            points,
            clear_only: AtomicBool::new(false),
        }
    }
    #[cfg(test)]
    fn assess(&self, clip: Rect, pixel: impl Fn(i32, i32) -> [u8; 3], showing: bool) -> Verdict {
        self.inspect(clip, pixel, showing, false, &[])
    }
    // Some compositors include the reading layer in BitBlt. In that case
    // use only uncovered pixels between glyphs to detect a possible scroll.
    // Full confirmation still runs on the host after hiding the layer.
    fn observe(
        &self,
        clip: Rect,
        pixel: impl Fn(i32, i32) -> [u8; 3],
        showing: bool,
        controls: &[Rect],
    ) -> Verdict {
        if !showing || !self.clear_only.load(Ordering::Relaxed) {
            let result = self.inspect(clip, &pixel, showing, false, controls);
            if result != Verdict::SelfImage {
                return result;
            }
            self.clear_only.store(true, Ordering::Relaxed);
        }
        self.inspect(clip, pixel, false, true, controls)
    }
    // A wheel message is an input hint, not proof of movement. A desktop
    // copy without CAPTUREBLT can expose the unmodified glyphs. A driver
    // which still supplies our own layer needs an additional check: blank
    // gaps between opaque glyphs could also describe an empty document.
    fn wheel_sample(
        &self,
        clip: Rect,
        pixel: impl Fn(i32, i32) -> [u8; 3],
        controls: &[Rect],
    ) -> Verdict {
        let full = self.inspect(clip, &pixel, true, false, controls);
        if full != Verdict::SelfImage {
            return full;
        }
        match self.inspect(clip, pixel, false, true, controls) {
            Verdict::Stable | Verdict::SelfImage => Verdict::VerifyUncovered,
            verdict => verdict,
        }
    }
    fn inspect(
        &self,
        clip: Rect,
        pixel: impl Fn(i32, i32) -> [u8; 3],
        showing: bool,
        gaps: bool,
        controls: &[Rect],
    ) -> Verdict {
        let mut tiles = [(0usize, 0usize); 96];
        let mut total = 0;
        let mut changes = 0;
        let mut displaced = 0;
        let mut lighter = 0;
        let mut darker = 0;
        let mut edges = 0;
        let mut shifted = 0;
        let mut check = 0;
        let mut own = 0;
        let mut min = i32::MAX;
        let mut max = i32::MIN;
        let (mut top, mut bottom) = (i32::MAX, i32::MIN);
        let mut black = 0;
        for p in &self.points {
            if gaps && !p.clear
                || !clip.contains(p.x, p.y)
                || controls.iter().any(|r| r.contains(p.x, p.y))
            {
                continue;
            }
            let v = pixel(p.x - clip.x, p.y - clip.y);
            let delta = diff(v, p.original);
            // Ignore a colour shift fully explained by fractional glyph
            // coverage, but classify actual changes using their whole shape.
            let changed = delta > 36;
            displaced += usize::from(delta > p.tolerance);
            total += 1;
            if v[0] < 3 && v[1] < 3 && v[2] < 3 {
                black += 1
            }
            let tile = &mut tiles[p.tile];
            tile.0 += 1;
            if changed {
                changes += 1;
                let brightness =
                    |c: [u8; 3]| i32::from(c[0]) + 2 * i32::from(c[1]) + i32::from(c[2]);
                let direction = brightness(v) - brightness(p.original);
                lighter += usize::from(direction > 64);
                darker += usize::from(direction < -64);
                min = min.min(p.x);
                max = max.max(p.x);
                top = top.min(p.y);
                bottom = bottom.max(p.y);
                tile.1 += 1;
            }
            if p.edge {
                edges += 1;
                shifted += usize::from(changed);
            }
            if showing && diff(p.original, p.drawn) > 62 {
                check += 1;
                own += usize::from(diff(v, p.drawn) < 14 && delta > 40);
            }
        }
        if total < 24 && controls.iter().any(|r| r.area() > 0) {
            return Verdict::Covered;
        }
        if gaps && total < 24 {
            return Verdict::SelfImage;
        }
        if total < 24 {
            return Verdict::Unknown;
        }
        if showing && check >= 10 && own * 10 >= check * 7 {
            return Verdict::SelfImage;
        }
        if showing && black * 1000 >= total * 999 && changes * 2 > total {
            return Verdict::Unknown;
        }
        if displaced < 8 || max - min <= 3 || bottom - top <= 2 {
            return Verdict::Stable;
        }
        // A menu opening inside a browser client can cover a compact
        // rectangle but affect very little of a wide document. Compare
        // the changed mass to its own extent as well as the whole crop.
        let width = i64::from(max - min + 1);
        let height = i64::from(bottom - top + 1);
        let density =
            changes as i64 * i64::from(clip.area()) * 100 / (width * height * total as i64).max(1);
        // A text caret, IME selection or editor active-line fill may
        // change one row while hundreds of other text edges stay put.
        // Reveal this strip; do not interrupt or cover the user's typing.
        if height <= 40
            && height * 2 < i64::from(clip.h)
            && width >= 5
            && (width >= 24 || height >= 9 && density < 72 && lighter.min(darker) * 8 >= changes)
            && (edges >= 64 && shifted * 2 < edges || gaps && total >= 256)
            && changes * 2 < total
            // A single moving numeral can occupy very little of a crop.
            // Only expose a row if there is another text band to keep.
            && self.points.iter().filter(|p| {
                p.edge && (p.y < top - 4 || p.y > bottom + 4)
                    && clip.contains(p.x,p.y)
                    && !controls.iter().any(|r|r.contains(p.x,p.y))
            }).nth(31).is_some()
        {
            return Verdict::Row(top, bottom + 1);
        }
        if width >= 48 && height >= 21 && changes >= 22 && density >= 42 {
            return Verdict::Moved;
        }
        if width < 25 && height < 25 {
            // A small hover icon typically paints a uniform square. Even a
            // one-pixel move of an isolated digit, in contrast, removes ink
            // along one edge and deposits it at the opposite edge.
            let balance = lighter.min(darker) * 6 >= changes;
            if density >= 84 && !balance {
                return Verdict::Stable;
            }
            if edges >= 10 && ((balance && shifted * 14 >= edges) || shifted * 3 >= edges) {
                return Verdict::Maybe;
            }
            if changes * 50 < total {
                return Verdict::Stable;
            }
        }
        let mut active = 0usize;
        let mut heavy = 0usize;
        let mut columns = 0u16;
        for (index, (n, k)) in tiles.into_iter().enumerate() {
            if k >= 3 && k * 100 >= n * 4 {
                active += 1;
                columns |= 1 << (index % 12);
                heavy += usize::from(k >= 9 && k * 100 >= n * 45);
            }
        }
        let spread = columns.count_ones() >= 2;
        if gaps && spread && changes >= 15 && active >= 3 {
            return Verdict::Maybe;
        }
        let significant = edges >= 24 && shifted * 100 >= edges * 32 || changes * 100 >= total * 20;
        if spread && significant {
            return Verdict::Moved;
        }
        if heavy >= 2 && width >= 48 && height >= 23 {
            return Verdict::Maybe;
        }
        if (spread || active >= 3)
            && (edges >= 12 && shifted * 100 >= edges * 10
                || changes * 100 >= total * 4
                || active >= 8)
        {
            return Verdict::Maybe;
        }
        Verdict::Stable
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Area {
    region: Rect,
    clip: Rect,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WheelHint {
    first: Instant,
    last: Instant,
}
impl WheelHint {
    fn due(self, now: Instant) -> bool {
        now.duration_since(self.last) >= WHEEL_SETTLE
            || now.duration_since(self.first) >= WHEEL_LIMIT
    }
}
struct Request {
    ticket: Arc<AtomicBool>,
    pattern: Arc<Pattern>,
    anchor: Anchor,
    original: Rect,
    area: Area,
    showing: bool,
    controls: [Rect; 2],
    wheel: Option<WheelHint>,
}
struct Reply {
    ticket: Arc<AtomicBool>,
    verdict: Verdict,
    showing: bool,
    controls: [Rect; 2],
    wheel: Option<WheelHint>,
}
struct Worker {
    requests: SyncSender<Request>,
    done: Receiver<Reply>,
}
impl Request {
    fn current(&self) -> bool {
        if !self.ticket.load(Ordering::Acquire) {
            return false;
        }
        #[cfg(test)]
        let front = !tracking::private::can_follow(self.anchor);
        #[cfg(not(test))]
        let front = true;
        #[cfg(not(test))]
        if !privacy::input_desktop() {
            return false;
        }
        self.anchor.point(self.original, front) == Some((self.area.region.x, self.area.region.y))
            && tracking::visible(Some(self.anchor), self.area.clip) == Some(self.area.clip)
    }
    fn observe(&self) -> Verdict {
        if !self.current() {
            return Verdict::Unknown;
        }
        let clip = self.area.clip;
        // The DIB is dropped here immediately after sparse measurement.
        #[cfg(not(test))]
        let image =
            Screen::new().and_then(|screen| Dib::capture(&screen, clip, self.wheel.is_none()));
        #[cfg(test)]
        let image = tracking::private::crop(self.anchor, clip);
        let Ok(pixels) = image else {
            return Verdict::Unknown;
        };
        if !self.current() {
            return Verdict::Unknown;
        }
        let local = clip.shifted(-self.area.region.x, -self.area.region.y);
        let sample = |x, y| {
            let value = pixels.pixels()[(y * clip.w + x) as usize];
            let [b, g, r, _] = value.to_le_bytes();
            [r, g, b]
        };
        if self.wheel.is_some() && self.showing {
            self.pattern.wheel_sample(local, sample, &self.controls)
        } else {
            self.pattern
                .observe(local, sample, self.showing, &self.controls)
        }
    }
}
impl Worker {
    fn start() -> Option<Self> {
        let (tx, rx) = mpsc::sync_channel::<Request>(1);
        let (reply, done) = mpsc::channel();
        thread::Builder::new()
            .name("chameleon-region".into())
            .spawn(move || {
                while let Ok(req) = rx.recv() {
                    let verdict = req.observe();
                    if reply
                        .send(Reply {
                            ticket: req.ticket,
                            verdict,
                            showing: req.showing,
                            controls: req.controls,
                            wheel: req.wheel,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self { requests: tx, done })
    }
}

#[derive(Default)]
pub(super) struct Watcher {
    pattern: Option<Arc<Pattern>>,
    area: Option<Area>,
    ticket: Option<Arc<AtomicBool>>,
    worker: Option<Worker>,
    next: Option<Instant>,
    valid: Option<Instant>,
    sampled_visible: bool,
    gap: Option<(i32, i32)>,
    suspect: bool,
    misses: u8,
    disabled: bool,
    pending: bool,
    since: Option<Instant>,
    moved_at: Option<Instant>,
    wheel: Option<WheelHint>,
}
#[derive(PartialEq, Eq, Debug)]
pub(super) enum Check {
    Allow,
    Wait,
    Changed,
}
impl Watcher {
    pub(super) fn frame(
        &mut self,
        enabled: bool,
        source: Option<&RgbImage>,
        drawn: &RgbImage,
        alpha: u8,
        protected: bool,
        guard: Option<&image::GrayImage>,
    ) {
        // A normal page flip may change every displayed glyph without
        // invalidating a recently verified background. Keep its lease.
        if !enabled {
            self.pause();
        } else if self.pending {
            // A capture can finish after UpdateLayeredWindow. Its transparent
            // pixels belonged to the old page and may now contain new ink.
            self.stop_sampling();
            self.suspect = false;
        }
        self.pattern = None;
        self.disabled = false;
        let Some(source) = source.filter(|src| enabled && src.dimensions() == drawn.dimensions())
        else {
            return;
        };
        if i64::from(source.width()) * i64::from(source.height()) > MAX_PIXELS {
            STATUS.store(STATUS_UNAVAILABLE, Ordering::Release);
            return;
        }
        let mut pattern = Pattern::new(source, drawn, alpha);
        *pattern.clear_only.get_mut() = !protected;
        if let Some(mask) = guard.filter(|g| g.dimensions() == source.dimensions()) {
            pattern.points.retain_mut(|sample| {
                // Match Dib::set_layer. KEEP holes belong to the application,
                // not to the scroll detector (e.g. an animated avatar).
                // An opaque stroke may have the same RGB as the original.
                match mask[(sample.x as u32, sample.y as u32)][0] {
                    0 => return false,
                    255 => sample.clear = false,
                    _ => {}
                }
                true
            });
        }
        self.pattern = Some(Arc::new(pattern));
    }
    pub(super) fn reverified(&mut self) {
        self.disabled = false;
    }
    pub(super) fn can_retry(&self) -> bool {
        self.pattern.is_some()
    }
    pub(super) fn gap(&self) -> Option<(i32, i32)> {
        self.gap
    }
    pub(super) fn pause(&mut self) {
        if let Some(t) = self.ticket.take() {
            t.store(false, Ordering::Release)
        }
        self.valid = None;
        self.area = None;
        self.next = None;
        self.pending = false;
        self.sampled_visible = false;
        self.gap = None;
        self.suspect = false;
        self.since = None;
        self.moved_at = None;
        self.wheel = None;
        self.misses = 0;
    }
    pub(super) fn stop_sampling(&mut self) {
        // A bounded manual search replaces any pending observation. If it
        // confirms exactly the same location, the existing visible surface
        // can stay up while the next background check runs.
        if let Some(previous) = &mut self.ticket {
            previous.store(false, Ordering::Release);
            *previous = Arc::new(AtomicBool::new(true));
        }
        self.pending = false;
        self.next = None;
    }
    pub(super) fn verified_visible(&self) -> bool {
        self.sampled_visible
            && !self.needs_wheel_hint()
            && !self.suspect
            && !self.disabled
            && self
                .valid
                .is_some_and(|t| t.elapsed() < Duration::from_millis(140))
    }
    pub(super) fn needs_wheel_hint(&self) -> bool {
        self.pattern
            .as_ref()
            .is_some_and(|pattern| pattern.clear_only.load(Ordering::Relaxed))
    }
    pub(super) fn host_wheel(&mut self) {
        if !self.needs_wheel_hint() {
            return;
        }
        let now = Instant::now();
        // In a crop without enough transparent samples a normal read
        // disables itself. Make the very next read a wheel check.
        let first = if self.disabled {
            now - WHEEL_LIMIT
        } else {
            now
        };
        self.disabled = false;
        self.wheel
            .get_or_insert(WheelHint { first, last: now })
            .last = now;
        if !self.pending {
            self.next = None;
        }
    }
    pub(super) fn verified(&self) -> bool {
        self.valid.is_some() && !self.suspect && !self.disabled
    }
    fn unavailable(&mut self) -> Check {
        // A desktop that never supported sampling can still use manual
        // reattachment. Losing a working feed during reading is different:
        // never reveal a stale page after its last known position expired.
        let verified = self.valid.is_some();
        self.pause();
        self.disabled = true;
        self.worker = None;
        STATUS.store(STATUS_UNAVAILABLE, Ordering::Release);
        if verified {
            Check::Changed
        } else {
            Check::Allow
        }
    }
    pub(super) fn check(
        &mut self,
        anchor: Option<Anchor>,
        original: Rect,
        region: Rect,
        clip: Rect,
        showing: bool,
        controls: [Rect; 2],
    ) -> Check {
        let (Some(anchor), Some(pattern)) = (anchor, self.pattern.as_ref().cloned()) else {
            return Check::Allow;
        };
        if self.disabled {
            return Check::Allow;
        }
        let area = Area { region, clip };
        let now = Instant::now();
        if self.area != Some(area) {
            // The compositor can lag one or more frames behind a window
            // drag. Keep only the already visible, same-size, same-client
            // translation. A resize, changed clip or focus loss never
            // inherits this grace interval.
            let moved = self.area.is_some_and(|a| {
                a.clip.shifted(-a.region.x, -a.region.y) == clip.shifted(-region.x, -region.y)
                    && showing
                    && self.valid.is_some()
                    && !self.suspect
                    && self.gap.is_none()
            });
            let keep = if moved { self.valid } else { None };
            self.pause();
            self.valid = keep;
            self.area = Some(area);
            self.ticket = Some(Arc::new(AtomicBool::new(true)));
            self.since = Some(now);
            if moved {
                self.moved_at = Some(now);
                self.next = Some(now + CHECK);
            }
        }
        let Some(ticket) = &self.ticket else {
            return Check::Wait;
        };
        let controls = controls.map(|r| {
            let part = r.intersect(clip);
            if part.area() > 0 {
                part.shifted(-region.x, -region.y)
            } else {
                Rect::default()
            }
        });
        if self.worker.is_none() {
            self.worker = Worker::start()
        }
        let Some(worker) = &self.worker else {
            return self.unavailable();
        };
        if self.pending
            && self
                .next
                .is_some_and(|due| now.saturating_duration_since(due) > STALL - CHECK)
        {
            return self.unavailable();
        }
        loop {
            let reply = match worker.done.try_recv() {
                Ok(r) => r,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return self.unavailable(),
            };
            if !Arc::ptr_eq(ticket, &reply.ticket) {
                continue;
            }
            self.pending = false;
            // A toolbar, tooltip or the reader itself may have appeared
            // between posting a sample and the actual GDI read. A result
            // from that surface cannot describe the current host pixels.
            if reply.showing != showing || reply.controls != controls {
                self.next = None;
                self.suspect = false;
                continue;
            }
            if reply.wheel.is_some() && matches!(reply.verdict, Verdict::Stable | Verdict::Row(..))
            {
                // A new event could have arrived while this read was in flight.
                if reply.wheel == self.wheel {
                    self.wheel = None;
                } else if let Some(latest) = self.wheel.as_mut() {
                    latest.first = latest.last;
                }
            }
            match reply.verdict {
                Verdict::Stable | Verdict::Row(..) => {
                    self.gap = match reply.verdict {
                        Verdict::Row(a, b) => Some((a, b)),
                        _ => None,
                    };
                    self.valid = Some(now);
                    self.moved_at = None;
                    self.sampled_visible |= reply.showing;
                    self.suspect = false;
                    self.misses = 0;
                    STATUS.store(STATUS_OK, Ordering::Release);
                }
                Verdict::Maybe | Verdict::Moved => {
                    // DWM can deliver a stale frame after an upload or a
                    // popup transition. Ask for one immediate confirmation.
                    if self.suspect {
                        return Check::Changed;
                    }
                    self.suspect = true;
                    self.next = None;
                }
                Verdict::SelfImage => {
                    self.disabled = true;
                    STATUS.store(STATUS_UNAVAILABLE, Ordering::Release);
                    return Check::Allow;
                }
                Verdict::Covered if showing && self.valid.is_some() && reply.wheel.is_none() => {
                    // A pinned tool strip can cover almost every sample in
                    // a tiny crop. It is our own surface, not a bad desktop
                    // DC. Keep normal checks running without a search loop.
                    self.moved_at = Some(now);
                    self.sampled_visible = false;
                    self.suspect = false;
                }
                Verdict::Covered | Verdict::VerifyUncovered => {
                    self.pause();
                    return Check::Wait;
                }
                Verdict::Unknown => {
                    // A temporary DWM or window-order miss is not evidence
                    // of a scroll. Retry the same crop, without searching
                    // the whole client. The normal lease still expires.
                    self.misses = self.misses.saturating_add(1);
                    if self.valid.is_none() && self.misses >= 3 {
                        return self.unavailable();
                    }
                }
            }
        }
        // If the first host sample saw motion, confirm using host pixels
        // again. Looking only at the reader's transparent gaps on the
        // second pass cannot distinguish a vanished line from blank paper.
        let wheel = self.wheel.filter(|h| self.suspect || h.due(now));
        if !self.pending && (wheel.is_some() || self.next.is_none_or(|t| now >= t)) {
            self.pending = worker
                .requests
                .try_send(Request {
                    ticket: ticket.clone(),
                    anchor,
                    original,
                    area,
                    pattern,
                    showing,
                    controls,
                    wheel,
                })
                .is_ok();
            if self.pending {
                self.next = Some(now + CHECK);
            }
        }
        if self
            .valid
            .max(self.moved_at)
            .is_some_and(|v| now.duration_since(v) < WINDOW)
        {
            Check::Allow
        } else if self
            .valid
            .max(self.since)
            .is_some_and(|t| now.duration_since(t) > STALL)
        {
            self.unavailable()
        } else {
            Check::Wait
        }
    }
}
impl Drop for Watcher {
    fn drop(&mut self) {
        self.pause();
    }
}

pub(super) fn available() -> bool {
    #[cfg(test)]
    {
        PRIVATE.load(Ordering::Acquire) && !privacy::input_desktop()
    }
    #[cfg(not(test))]
    {
        privacy::input_desktop()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    fn staged_watcher() -> (Watcher, Anchor, Receiver<Request>, mpsc::Sender<Reply>) {
        let region = Rect::new(160, 94, 626, 103);
        let a = Anchor {
            hwnd: 0,
            pid: 0,
            original: region,
            dpi: 96,
        };
        let (requests, rx) = mpsc::sync_channel(1);
        let (tx, done) = mpsc::channel();
        let image = RgbImage::from_pixel(626, 103, Rgb([255; 3]));
        let mut watcher = Watcher {
            pattern: None,
            worker: Some(Worker { requests, done }),
            area: Some(Area {
                region,
                clip: region,
            }),
            ticket: Some(Arc::new(AtomicBool::new(true))),
            valid: Some(Instant::now()),
            ..Default::default()
        };
        watcher.frame(true, Some(&image), &image, 255, false, None);
        (watcher, a, rx, tx)
    }

    fn answer(tx: &mpsc::Sender<Reply>, req: Request, verdict: Verdict) {
        tx.send(Reply {
            ticket: req.ticket,
            showing: req.showing,
            controls: req.controls,
            wheel: req.wheel,
            verdict,
        })
        .unwrap()
    }

    #[test]
    fn pending_samples_do_not_hide_a_new_page_or_a_tooltip() {
        let (mut watcher, a, rx, tx) = staged_watcher();
        let r = a.original;
        let tip = [Rect::new(166, 98, 146, 34), Rect::default()];
        let check = |w: &mut Watcher, show, controls| w.check(Some(a), r, r, r, show, controls);
        let white = RgbImage::from_pixel(626, 103, Rgb([255; 3]));
        let mut page = white.clone();
        let blank = [Rect::default(); 2];
        // A pending full-frame check was scheduled while the body was
        // hidden and has just captured our first, newly visible page.
        assert_eq!(check(&mut watcher, false, blank), Check::Allow);
        answer(&tx, rx.try_recv().unwrap(), Verdict::Moved);
        assert_eq!(check(&mut watcher, true, blank), Check::Allow);
        assert!(!watcher.suspect);
        for (i, controls) in [tip, blank, tip, blank].into_iter().enumerate() {
            // Tooltip enter/leave races, then a page flip whose pixels
            // were previously marked as transparent.
            answer(&tx, rx.try_recv().unwrap(), Verdict::Moved);
            assert_eq!(check(&mut watcher, true, controls), Check::Allow);
            assert!(!watcher.suspect);
            let pending = rx.try_recv().unwrap();
            for p in page.pixels_mut().skip(i * 8000).take(7000) {
                p.0 = [25; 3]
            }
            watcher.frame(true, Some(&white), &page, 255, false, None);
            assert!(!pending.ticket.load(Ordering::Acquire));
            answer(&tx, pending, Verdict::Moved);
            assert_eq!(check(&mut watcher, true, controls), Check::Allow);
            assert!(!watcher.suspect);
        }
        // One stale compositor image must not flash; two fresh, consistent
        // movement samples still stop the old page.
        answer(&tx, rx.try_recv().unwrap(), Verdict::Moved);
        assert_eq!(check(&mut watcher, true, blank), Check::Allow);
        answer(&tx, rx.try_recv().unwrap(), Verdict::Stable);
        assert_eq!(check(&mut watcher, true, blank), Check::Allow);
        watcher.next = None;
        assert_eq!(check(&mut watcher, true, blank), Check::Allow);
        answer(&tx, rx.try_recv().unwrap(), Verdict::Moved);
        assert_eq!(check(&mut watcher, true, blank), Check::Allow);
        answer(&tx, rx.try_recv().unwrap(), Verdict::Moved);
        assert_eq!(check(&mut watcher, true, blank), Check::Changed);
    }

    #[test]
    fn transient_compositor_misses_do_not_trigger_a_search_or_abandon_the_reader() {
        let (mut watcher, a, rx, tx) = staged_watcher();
        let r = a.original;
        for _ in 0..4 {
            watcher.next = None;
            assert_eq!(
                watcher.check(Some(a), r, r, r, true, Default::default()),
                Check::Allow
            );
            answer(&tx, rx.try_recv().unwrap(), Verdict::Unknown);
        }
        watcher.next = None;
        assert_eq!(
            watcher.check(Some(a), r, r, r, true, Default::default()),
            Check::Allow
        );
        answer(&tx, rx.try_recv().unwrap(), Verdict::Stable);
        assert_eq!(
            watcher.check(Some(a), r, r, r, true, Default::default()),
            Check::Allow
        );
        assert!(watcher.verified());
        watcher.pause();
        assert_eq!(
            watcher.check(Some(a), r, r, r, false, Default::default()),
            Check::Wait
        );
        answer(&tx, rx.try_recv().unwrap(), Verdict::Moved);
        assert_eq!(
            watcher.check(Some(a), r, r, r, false, Default::default()),
            Check::Wait
        );
        answer(&tx, rx.try_recv().unwrap(), Verdict::Stable);
        assert_eq!(
            watcher.check(Some(a), r, r, r, false, Default::default()),
            Check::Allow
        );
    }

    #[test]
    fn window_drag_preserves_a_verified_surface_and_requires_a_new_check_after_settle() {
        let (mut watcher, a, rx, tx) = staged_watcher();
        let origin = a.original;
        let old = Instant::now() - WINDOW * 3;
        watcher.valid = Some(old);
        for i in 1..32 {
            let r = origin.shifted(i * 3, i * 2);
            assert_eq!(
                watcher.check(Some(a), origin, r, r, true, Default::default()),
                Check::Allow
            );
            assert_eq!(watcher.valid, Some(old));
            assert!(rx.try_recv().is_err());
        }
        let last = watcher.area.unwrap().region;
        watcher.next = None;
        assert_eq!(
            watcher.check(Some(a), origin, last, last, true, Default::default()),
            Check::Allow
        );
        answer(&tx, rx.try_recv().unwrap(), Verdict::Stable);
        assert_eq!(
            watcher.check(Some(a), origin, last, last, true, Default::default()),
            Check::Allow
        );
        assert!(watcher.valid.unwrap() > old && watcher.moved_at.is_none());
        let resized = last.pad(-2, -2);
        assert_eq!(
            watcher.check(Some(a), origin, last, resized, true, Default::default()),
            Check::Wait
        );
        assert!(watcher.valid.is_none());
    }
    #[test]
    fn protected_cutouts_are_never_used_as_evidence_of_page_motion() {
        let original = image::load_from_memory(include_bytes!("../../../assets/example.png"))
            .unwrap()
            .into_rgb8();
        let bounds = Rect::image(&original);
        let mut watcher = Watcher::default();
        let icon = Rect::new(333, 38, 146, 84);
        let mut guard =
            image::GrayImage::from_pixel(original.width(), original.height(), image::Luma([128]));
        for (x, y, p) in guard.enumerate_pixels_mut() {
            if icon.contains(x as i32, y as i32) {
                p[0] = 0
            }
        }
        for protected in [true, false] {
            watcher.frame(
                true,
                Some(&original),
                &original,
                255,
                protected,
                Some(&guard),
            );
            let pattern = watcher.pattern.as_ref().unwrap();
            for showing in [false, true] {
                let sample = |dy: i32| {
                    pattern.observe(
                        bounds,
                        |x, y| {
                            if icon.contains(x, y) {
                                [210, 50, 0]
                            } else {
                                original[(x as u32, (y + dy) as u32 % original.height())].0
                            }
                        },
                        showing,
                        &[],
                    )
                };
                assert_eq!(sample(0), Verdict::Stable);
                assert!(matches!(sample(28), Verdict::Moved | Verdict::Maybe));
            }
        }
    }

    #[test]
    fn host_wheel_hints_are_coalesced_and_unchanged_pixels_never_hide() {
        let (mut watcher, a, rx, tx) = staged_watcher();
        let r = a.original;
        let check = |w: &mut Watcher, show| w.check(Some(a), r, r, r, show, Default::default());
        for _ in 0..8 {
            watcher.host_wheel();
        }
        let hint = watcher.wheel.as_mut().unwrap();
        assert!(!hint.due(Instant::now()));
        hint.first = Instant::now() - WHEEL_LIMIT;
        assert_eq!(check(&mut watcher, true), Check::Allow);
        let req = rx.try_recv().unwrap();
        assert!(req.wheel.is_some());
        answer(&tx, req, Verdict::Stable);
        assert_eq!(check(&mut watcher, true), Check::Allow);
        assert!(watcher.wheel.is_none() && watcher.valid.is_some());
        // A wheel that cannot establish visible glyph evidence rechecks
        // the original position without immediately relocating the page.
        watcher.host_wheel();
        watcher.wheel.as_mut().unwrap().last = Instant::now() - WHEEL_SETTLE;
        assert_eq!(check(&mut watcher, true), Check::Allow);
        answer(&tx, rx.try_recv().unwrap(), Verdict::VerifyUncovered);
        assert_eq!(check(&mut watcher, true), Check::Wait);
        assert_eq!(check(&mut watcher, false), Check::Wait);
        answer(&tx, rx.try_recv().unwrap(), Verdict::Stable);
        assert_eq!(check(&mut watcher, false), Check::Allow);
        // A real scroll to a blank sheet must not be cleared by a gap-only
        // sample of unrelated white paper during confirmation.
        watcher.host_wheel();
        watcher.wheel.as_mut().unwrap().last = Instant::now() - WHEEL_SETTLE;
        for _ in 0..2 {
            assert_eq!(check(&mut watcher, true), Check::Allow);
            let req = rx.try_recv().unwrap();
            assert!(req.wheel.is_some());
            answer(&tx, req, Verdict::Moved);
        }
        assert_eq!(check(&mut watcher, true), Check::Changed);
    }

    #[test]
    fn covered_tiny_crop_has_no_hide_loop_or_lost_scroll_detection() {
        let (mut watcher, a, rx, tx) = staged_watcher();
        let r = a.original;
        for _ in 0..6 {
            watcher.next = None;
            assert_eq!(
                watcher.check(Some(a), r, r, r, true, [r, Rect::default()]),
                Check::Allow
            );
            answer(&tx, rx.try_recv().unwrap(), Verdict::Covered);
        }
        assert!(!watcher.disabled);
        assert_eq!(
            watcher.check(Some(a), r, r, r, true, Default::default()),
            Check::Allow
        );
        answer(&tx, rx.try_recv().unwrap(), Verdict::Moved);
        assert_eq!(
            watcher.check(Some(a), r, r, r, true, Default::default()),
            Check::Allow
        );
        answer(&tx, rx.try_recv().unwrap(), Verdict::Moved);
        assert_eq!(
            watcher.check(Some(a), r, r, r, true, Default::default()),
            Check::Changed
        );
    }

    #[test]
    fn the_composited_reader_cannot_confirm_a_blank_page_after_wheel_input() {
        let original = image::load_from_memory(include_bytes!("../../../assets/example.png"))
            .unwrap()
            .into_rgb8();
        let bounds = Rect::image(&original);
        let drawn = RgbImage::from_fn(original.width(), original.height(), |x, y| {
            original[(x, (y + 9) % original.height())]
        });
        let pattern = Pattern::new(&original, &drawn, 255);
        let read =
            |img: &RgbImage| pattern.wheel_sample(bounds, |x, y| img[(x as u32, y as u32)].0, &[]);
        assert_eq!(read(&original), Verdict::Stable);
        assert_eq!(read(&drawn), Verdict::VerifyUncovered);
        let blank = RgbImage::from_pixel(original.width(), original.height(), Rgb([255; 3]));
        assert!(matches!(read(&blank), Verdict::Moved | Verdict::Maybe));
        assert_eq!(
            pattern.wheel_sample(bounds, |_, _| [230; 3], &[bounds]),
            Verdict::Covered
        );
    }
    #[test]
    fn stalled_and_disconnected_sampling_do_not_leave_an_invisible_input_surface() {
        let r = Rect::new(10, 10, 90, 60);
        // Supply only in-memory channels. The worker is deliberately never
        // run. No window, timer, hook or desktop read is needed by this test.
        let anchor = Anchor {
            hwnd: 0,
            pid: 0,
            original: r,
            dpi: 96,
        };
        for (verified, disconnected) in [(false, false), (true, false), (true, true), (false, true)]
        {
            let (requests, _held) = mpsc::sync_channel(1);
            let (send, done) = mpsc::channel::<Reply>();
            let start = Instant::now() - STALL - CHECK;
            let ticket = Arc::new(AtomicBool::new(true));
            let mut watcher = Watcher {
                pattern: Some(Arc::new(Pattern {
                    points: Vec::new(),
                    clear_only: AtomicBool::new(false),
                })),
                area: Some(Area { region: r, clip: r }),
                ticket: Some(ticket.clone()),
                worker: Some(Worker { requests, done }),
                pending: true,
                valid: verified.then_some(start),
                since: Some(start),
                next: Some(if disconnected {
                    Instant::now() + CHECK
                } else {
                    start + CHECK
                }),
                ..Default::default()
            };
            if disconnected {
                drop(send);
            }
            let check = watcher.check(Some(anchor), r, r, r, false, Default::default());
            assert_eq!(
                check,
                if verified {
                    Check::Changed
                } else {
                    Check::Allow
                }
            );
            assert!(!ticket.load(Ordering::Acquire));
            assert!(!watcher.verified_visible());
            assert!(watcher.disabled && !watcher.pending);
        }
    }

    #[test]
    fn a_short_selection_keeps_other_rows_visible_on_first_check() {
        let original = image::load_from_memory(include_bytes!("../../../assets/example.png"))
            .unwrap()
            .into_rgb8();
        let pattern = Pattern::new(&original, &original, 255);
        let shown = Rect::new(0, 0, 514, 120);
        let highlight = |x: i32, y: i32| {
            if (46..76).contains(&y) {
                [209, 220, 226]
            } else {
                original[(x as u32, y as u32)].0
            }
        };
        assert!(matches!(
            pattern.assess(shown, highlight, false),
            Verdict::Row(..)
        ));
        pattern.clear_only.store(true, Ordering::Relaxed);
        assert!(matches!(
            pattern.observe(shown, highlight, true, &[]),
            Verdict::Row(..)
        ));
    }

    #[test]
    fn an_inset_toolbar_is_not_page_motion_with_capture_exclusion_off() {
        let original = image::load_from_memory(include_bytes!("../../../assets/example.png"))
            .unwrap()
            .into_rgb8();
        let pattern = Pattern::new(&original, &original, 255);
        pattern.clear_only.store(true, Ordering::Relaxed);
        let bounds = Rect::image(&original);
        let controls = [Rect::new(40, 0, 408, 51), Rect::new(170, 51, 132, 26)];
        for scroll in [0, 13] {
            let observed = |x: i32, y: i32| {
                if controls.iter().any(|r| r.contains(x, y)) {
                    [20; 3]
                } else {
                    original[(x as u32, (y as u32 + scroll) % original.height())].0
                }
            };
            assert!(matches!(
                pattern.observe(bounds, observed, true, &[]),
                Verdict::Maybe | Verdict::Moved
            ));
            let verdict = pattern.observe(bounds, observed, true, &controls);
            if scroll == 0 {
                assert_eq!(verdict, Verdict::Stable)
            } else {
                assert!(matches!(verdict, Verdict::Maybe | Verdict::Moved))
            }
        }
    }
    #[test]
    fn an_included_overlay_can_still_detect_page_motion_between_glyphs() {
        let image = image::load_from_memory(include_bytes!("../../../assets/example.png"))
            .unwrap()
            .into_rgb8();
        let (w, h) = image.dimensions();
        let drawn = RgbImage::from_fn(w, h, |x, y| image[(x, (y + 9) % h)]);
        for protected in [true, false] {
            let mut pattern = Pattern::new(&image, &drawn, 255);
            *pattern.clear_only.get_mut() = !protected;
            let check = |delta| {
                pattern.observe(
                    Rect::image(&image),
                    |x, y| {
                        let pt = (x as u32, y as u32);
                        if drawn[pt] != image[pt] {
                            drawn[pt].0
                        } else {
                            image[(pt.0, (pt.1 + delta) % h)].0
                        }
                    },
                    true,
                    &[],
                )
            };
            assert_eq!(check(0u32), Verdict::Stable);
            for shift in [18, 42, 64] {
                assert!(matches!(check(shift), Verdict::Moved | Verdict::Maybe));
            }
        }
    }

    #[test]
    fn scroll_is_detected_but_caret_and_antialias_changes_are_not() {
        for bytes in [
            include_bytes!("../../../assets/example.png").as_slice(),
            include_bytes!("../../../tests/consistency/tight.png").as_slice(),
            include_bytes!("../../../tests/adaptive/night-100.png").as_slice(),
        ] {
            let source = image::load_from_memory(bytes).unwrap().into_rgb8();
            let (w, h) = source.dimensions();
            let plain = Rect::image(&source);
            let drawn = RgbImage::from_fn(w, h, |x, y| source[(x, (y + 9) % h)]);
            let pat = Pattern::new(&source, &drawn, 255);
            let check =
                |img: &RgbImage| pat.assess(plain, |x, y| img[(x as u32, y as u32)].0, true);
            assert_eq!(check(&source), Verdict::Stable);
            let blink = RgbImage::from_fn(w, h, |x, y| {
                if x == w / 3 && y < 50 {
                    Rgb([0; 3])
                } else {
                    Rgb(source[(x, y)].0.map(|v| v.saturating_add(3)))
                }
            });
            assert_eq!(check(&blink), Verdict::Stable);
            assert_eq!(check(&drawn), Verdict::SelfImage);
            for shift in [3, 14, 23, 41, 66] {
                let scroll = RgbImage::from_fn(w, h, |x, y| source[(x, (y + shift) % h)]);
                assert!(
                    matches!(check(&scroll), Verdict::Moved | Verdict::Maybe),
                    "shift {shift}"
                );
            }
            let clip = Rect::new(75, 5, w as i32 - 115, h as i32 - 15);
            assert_eq!(
                pat.assess(
                    clip,
                    |x, y| source[((x + clip.x) as u32, (y + clip.y) as u32)].0,
                    false
                ),
                Verdict::Stable
            );
        }
    }

    /// Synthetic changes on frozen local regression images. Every result
    /// must describe a decision, including a first-pass "verify again".
    #[test]
    #[ignore = "motion sweep on committed independent and tuning fixtures"]
    fn movement_sweep() {
        use serde_json::json;
        use std::path::Path;
        let mut cases = vec![];
        let mut moved = 0;
        let mut twice = 0;
        let mut misses = vec![];
        let mut false_positives = vec![];
        let mut quiet = 0;
        let mut missed_panels = vec![];
        let mut panels = 0;
        let extra = std::env::var_os("CHAMELEON_MOTION_EXTRA").is_some();
        let folders: &[&str] = if extra {
            &[
                "fonts",
                "paragraph-qa",
                "multiface",
                "inline-detail/extra",
                "spacing/holdout",
            ]
        } else {
            &[
                "consistency",
                "adaptive",
                "original-spacing",
                "fresh",
                "validation",
                "fonts/paragraph",
                "inline-detail",
                "novel-flow",
                "mixed",
            ]
        };
        for &folder in folders {
            let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests")
                .join(folder);
            let mut files: Vec<_> = std::fs::read_dir(dir)
                .unwrap()
                .flatten()
                .map(|f| f.path())
                .collect();
            files.sort_unstable();
            for f in files {
                let name = f.file_name().unwrap().to_string_lossy();
                if !name.ends_with(".png")
                    || name.contains("target")
                    || name.contains("_bg")
                    || folder == "validation" && !name.ends_with("_0.png")
                {
                    continue;
                }
                let id = format!("{folder}/{name}");
                let img = image::open(&f).unwrap().into_rgb8();
                let (width, height) = (img.width() as i32, img.height() as i32);
                let region = Rect::image(&img);
                let read = |x: i32, y: i32| {
                    img[(x.rem_euclid(width) as u32, y.rem_euclid(height) as u32)].0
                };
                // Use a synthetic changed layer independent of every shift.
                let overlay = RgbImage::from_fn(img.width(), img.height(), |x, y| {
                    Rgb(read(x as i32 + 13, y as i32 + 9))
                });
                let pat = Pattern::new(&img, &overlay, 255);
                let mut local = 0;
                for (dx, dy) in [
                    (0, 1),
                    (0, -1),
                    (0, 2),
                    (0, 3),
                    (0, -7),
                    (0, 14),
                    (0, 18),
                    (0, 22),
                    (0, -26),
                    (0, 27),
                    (0, 32),
                    (0, 40),
                    (0, 48),
                    (0, 73),
                    (0, -102),
                    (1, 0),
                    (-2, 0),
                    (6, 0),
                    (37, 0),
                    (2, 3),
                ] {
                    let verdict = pat.assess(region, |x, y| read(x + dx, y + dy), true);
                    match verdict {
                        Verdict::Maybe => {
                            twice += 1;
                            local += 1;
                        }
                        Verdict::Moved => {
                            moved += 1;
                            local += 1;
                        }
                        _ => misses.push(json!([id, dx, dy, format!("{verdict:?}")])),
                    }
                }
                for variant in 0..8 {
                    let verdict = pat.assess(
                        region,
                        |x, y| {
                            let p = read(x, y);
                            match variant {
                                0 => p,
                                1 => p.map(|v| v.saturating_add(5)),
                                2 => p.map(|v| v.saturating_sub(10)),
                                3 if y > height / 2
                                    && y < height / 2 + 31
                                    && (x - width / 3).abs() <= 1 =>
                                {
                                    [120; 3]
                                }
                                4 if y > height / 2 && y < height / 2 + 23 => {
                                    std::array::from_fn(|k| p[k].saturating_sub([16, 6, 1][k]))
                                }
                                5 if (x * 7 + y * 3) % 283 == 0 => [95, 109, 117],
                                6 if (x - width / 2).abs() < 9 && (y - height / 2).abs() < 9 => {
                                    [0, 100, 88]
                                }
                                7 if y == height / 2 => [155, 155, 155],
                                _ => p,
                            }
                        },
                        true,
                    );
                    if verdict == Verdict::Stable {
                        quiet += 1
                    } else {
                        false_positives.push(json!([id, variant, format!("{verdict:?}")]))
                    }
                }
                for side in [0, 1, 2] {
                    let x0 = (width - 155) * side / 2;
                    let y0 = height / 3;
                    let verdict = pat.assess(
                        region,
                        |x, y| {
                            if (x0..x0 + 155).contains(&x) && (y0..y0 + 68).contains(&y) {
                                [75, 86, 87]
                            } else {
                                read(x, y)
                            }
                        },
                        true,
                    );
                    if matches!(verdict, Verdict::Maybe | Verdict::Moved) {
                        panels += 1
                    } else {
                        missed_panels.push(json!([id, side]))
                    }
                }
                cases.push(json!({"name":id,"width":width,"height":height,"detected":local}));
            }
        }
        let report = json!({"version":env!("CARGO_PKG_VERSION"),"frames":cases.len(),"cases":cases,"first":moved,
            "second":twice,"misses":misses,"no_change":quiet,"false_alarms":false_positives,
            "panels":panels,"missed_panels":missed_panels,
            "scope":"Synthetic integer translations with wrap-around, static images, a narrow blinking caret, hover tint, sparse noise and opaque rectangles. Tests guard decisions, not physical capture."});
        println!(
            "frames={} motion={} verify={} missed={} noise={} false={} panels={} missed={}",
            cases.len(),
            moved,
            twice,
            misses.len(),
            quiet,
            false_positives.len(),
            panels,
            missed_panels.len()
        );
        if let Some(out) = std::env::var_os("CHAMELEON_MOTION_REPORT") {
            std::fs::write(out, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
        }
        assert!(cases.len() >= if extra { 50 } else { 55 });
        assert!(false_positives.is_empty());
        assert!(misses.is_empty(), "{misses:?}");
        assert!(missed_panels.is_empty(), "{missed_panels:?}");
    }
}
