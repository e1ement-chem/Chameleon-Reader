//! Only unmodified vertical wheel events on our input surface may be consumed.
use super::Rect;
use std::{
    cell::RefCell,
    ptr::null_mut,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{LPARAM, LRESULT, POINT, WPARAM},
    System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};
const APPLY: u32 = WM_APP + 481;
const QUIT: u32 = WM_APP + 482;
const LEASE: Duration = Duration::from_millis(180);
pub(in crate::desktop::reader_window) const SCROLL: u32 = WM_APP + 483;
pub(in crate::desktop::reader_window) const HOST_MOVED: u32 = WM_APP + 485;
static STATUS: AtomicU8 = AtomicU8::new(0);
pub(crate) fn unavailable() -> bool {
    STATUS.load(Ordering::Acquire) == 2
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Target {
    pub area: Rect,
    pub owner: isize,
    pub controls: Option<Rect>,
    pub input: isize,
    pub watch_host: bool,
    pub turn: bool,
}
impl Target {
    pub(super) fn accepts(&self, p: POINT, active: isize, hit: isize, modified: bool) -> bool {
        !modified
            && self.area.contains(p.x, p.y)
            && !self.controls.is_some_and(|r| r.contains(p.x, p.y))
            && active != 0
            && hit != 0
            && self.input == hit
            && (self.owner == 0 || self.owner == active)
    }
}
pub(in crate::desktop::reader_window) fn modified() -> bool {
    [
        VK_CONTROL,
        VK_SHIFT,
        VK_MENU,
        VK_LWIN,
        VK_RWIN,
        VK_LBUTTON,
        VK_RBUTTON,
        VK_MBUTTON,
        VK_XBUTTON1,
        VK_XBUTTON2,
    ]
    .into_iter()
    .any(|key| unsafe { GetAsyncKeyState(key as i32) < 0 })
}
#[derive(Clone, Copy)]
struct Lease {
    target: Target,
    issued: Instant,
    serial: isize,
}
#[derive(Default)]
struct Gate {
    lease: Mutex<Option<Lease>>,
    installed: AtomicBool,
}
struct Endpoint {
    gate: Arc<Gate>,
    sink: u32,
    #[cfg(test)]
    private_target: Option<isize>,
}
impl Endpoint {
    fn route(&self, code: i32, msg: usize, arg: isize) -> bool {
        if code != HC_ACTION as i32
            || !matches!(msg as u32, WM_MOUSEWHEEL | WM_MOUSEHWHEEL)
            || arg == 0
        {
            return false;
        }
        // Avoid waiting behind a paint or an application lock. A missed
        // lease must always leave the OS free to deliver the original event.
        let Some(lease) = self.gate.lease.try_lock().ok().and_then(|guard| *guard) else {
            return false;
        };
        if lease.issued.elapsed() > LEASE {
            return false;
        }
        // SAFETY: HC_ACTION supplies a valid MSLLHOOKSTRUCT
        // throughout this call. Only the point and vertical delta are used.
        let data = unsafe { &*(arg as *const MSLLHOOKSTRUCT) };
        let p = data.pt;
        let inside = lease.target.area.contains(p.x, p.y);
        if !inside && !lease.target.watch_host || data.mouseData >> 16 == 0 {
            return false;
        }
        let active = unsafe { GetForegroundWindow() };
        #[cfg(test)]
        let active = self
            .private_target
            .map_or(active, |h| h as windows_sys::Win32::Foundation::HWND);
        if active.is_null() || (lease.target.owner != 0 && active as isize != lease.target.owner) {
            return false;
        }
        if lease.target.owner == 0 && crate::desktop::pid(active) == std::process::id() {
            return false;
        }
        let hit = unsafe { GetAncestor(WindowFromPoint(p), GA_ROOT) };
        let input = !hit.is_null() && hit as isize == lease.target.input;
        if (!input && active != hit) || lease.target.controls.is_some_and(|r| r.contains(p.x, p.y))
        {
            return false;
        }
        let host = || {
            // Only a change hint; never forward pointers, button states or
            // wheel deltas for scrolling that belongs to the application.
            if lease.target.watch_host && lease.target.owner != 0 {
                unsafe {
                    PostThreadMessageW(self.sink, HOST_MOVED, 0, lease.serial);
                }
            }
            false
        };
        if !input || !inside || !lease.target.turn || msg == WM_MOUSEHWHEEL as usize {
            return host();
        }
        let modified = modified();
        #[cfg(test)]
        let modified = modified && self.private_target.is_none();
        if modified {
            // A zoom gesture breaks a partially accumulated page gesture.
            unsafe {
                PostThreadMessageW(self.sink, SCROLL, 8, lease.serial);
            }
            return host();
        }
        if !lease
            .target
            .accepts(p, active as isize, hit as isize, modified)
        {
            return false;
        }
        // Do not pass cursor coordinates on to the reader. Consume only
        // after its own queue has accepted the signed wheel delta.
        unsafe {
            PostThreadMessageW(
                self.sink,
                SCROLL,
                (data.mouseData & 0xffff0000) as usize,
                lease.serial,
            ) != 0
        }
    }
}

thread_local! {
    static HOOK:RefCell<Option<Endpoint>>=const{RefCell::new(None)};
}
unsafe extern "system" fn on_wheel(code: i32, msg: WPARAM, arg: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32
        && matches!(msg as u32, WM_MOUSEWHEEL | WM_MOUSEHWHEEL | WM_RBUTTONDOWN)
        && HOOK
            .try_with(|s| {
                s.try_borrow()
                    .is_ok_and(|r| r.as_ref().is_some_and(|h| h.route(code, msg, arg)))
            })
            .unwrap_or(false)
    {
        return 1;
    }
    unsafe { CallNextHookEx(null_mut(), code, msg, arg) }
}

struct Pump {
    gate: Arc<Gate>,
    id: u32,
    worker: Option<JoinHandle<()>>,
}
impl Pump {
    fn start(allow_private: bool) -> Option<Self> {
        let sink = unsafe { GetCurrentThreadId() };
        let gate = Arc::new(Gate::default());
        let shared = gate.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("chameleon-wheel".into())
            .spawn(move || {
                let mut msg = MSG::default();
                unsafe {
                    PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
                }
                if tx.send(unsafe { GetCurrentThreadId() }).is_err() {
                    return;
                }
                HOOK.with_borrow_mut(|h| {
                    *h = Some(Endpoint {
                        gate: shared.clone(),
                        sink,
                        #[cfg(test)]
                        private_target: None,
                    })
                });
                let mut hook: HHOOK = null_mut();
                while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
                    if msg.message == QUIT {
                        break;
                    }
                    if msg.message != APPLY {
                        continue;
                    }
                    let enabled = shared.lease.lock().is_ok_and(|entry| entry.is_some());
                    if !enabled && !hook.is_null() {
                        unsafe {
                            UnhookWindowsHookEx(hook);
                        }
                        hook = null_mut();
                        shared.installed.store(false, Ordering::Release);
                        STATUS.store(0, Ordering::Release);
                    } else if enabled && hook.is_null() {
                        // Private registration is restricted to the explicit
                        // test fixture on its noninteractive desktop.
                        let interactive = crate::desktop::privacy::input_desktop();
                        let allowed = if cfg!(test) {
                            allow_private && !interactive
                        } else {
                            interactive
                        };
                        if !allowed {
                            continue;
                        }
                        hook = unsafe {
                            SetWindowsHookExW(
                                WH_MOUSE_LL,
                                Some(on_wheel),
                                GetModuleHandleW(std::ptr::null()),
                                0,
                            )
                        };
                        shared.installed.store(!hook.is_null(), Ordering::Release);
                        STATUS.store(if hook.is_null() { 2 } else { 1 }, Ordering::Release);
                    }
                }
                if !hook.is_null() {
                    unsafe {
                        UnhookWindowsHookEx(hook);
                    }
                }
                shared.installed.store(false, Ordering::Release);
                if STATUS.load(Ordering::Acquire) == 1 {
                    STATUS.store(0, Ordering::Release)
                }
                HOOK.with_borrow_mut(|h| *h = None);
            })
            .ok()?;
        let id = rx.recv_timeout(Duration::from_secs(2)).ok()?;
        Some(Self {
            gate,
            id,
            worker: Some(worker),
        })
    }
    fn update(&self, lease: Option<Lease>, changed: bool) {
        if let Ok(mut gate) = self.gate.lease.lock() {
            *gate = lease
        }
        if changed {
            unsafe {
                PostThreadMessageW(self.id, APPLY, 0, 0);
            }
        }
    }
}
impl Drop for Pump {
    fn drop(&mut self) {
        self.update(None, false);
        unsafe {
            PostThreadMessageW(self.id, QUIT, 0, 0);
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[derive(Default)]
pub(in crate::desktop::reader_window) struct Wheel {
    pump: Option<Pump>,
    serial: isize,
    target: Option<Target>,
    failed: bool,
    pub(super) notches: super::Notches,
}
impl Wheel {
    pub(in crate::desktop::reader_window) fn configure(&mut self, reading: super::super::Reading) {
        self.notches.configure(reading);
        if !reading.wheel && !reading.watch_region {
            self.hide();
            self.pump = None;
            self.failed = false
        }
    }
    pub(in crate::desktop::reader_window) fn show(
        &mut self,
        area: Rect,
        owner: isize,
        controls: Option<Rect>,
        input: isize,
        watch_host: bool,
        turn: bool,
    ) {
        if self.failed {
            return;
        }
        if self.pump.is_none() {
            if cfg!(test) || !crate::desktop::privacy::input_desktop() {
                return;
            }
            self.pump = Pump::start(false);
            if self.pump.is_none() {
                self.failed = true;
                STATUS.store(2, Ordering::Release);
                return;
            }
        }
        let target = Target {
            area,
            owner,
            controls,
            input,
            watch_host,
            turn,
        };
        let changed = self.target != Some(target);
        if changed {
            self.notches.reset();
            self.target = Some(target);
            self.serial = self.serial.wrapping_add(1);
        }
        if let Some(p) = self.pump.as_ref() {
            p.update(
                Some(Lease {
                    target,
                    issued: Instant::now(),
                    serial: self.serial,
                }),
                changed,
            );
        }
    }
    pub(in crate::desktop::reader_window) fn hide(&mut self) {
        self.notches.reset();
        if self.target.take().is_none() {
            return;
        }
        self.serial = self.serial.wrapping_add(1);
        if let Some(p) = &self.pump {
            p.update(None, true);
        }
    }
    pub(in crate::desktop::reader_window) fn message(
        &mut self,
        wp: usize,
        serial: isize,
    ) -> Option<(super::Action, usize)> {
        if self.target.is_none() || self.serial != serial {
            return None;
        }
        self.native(wp)
    }
    pub(in crate::desktop::reader_window) fn native(
        &mut self,
        wp: usize,
    ) -> Option<(super::Action, usize)> {
        self.notches
            .add(wp)
            .map(|a| (a, self.notches.steps().min(24)))
    }
    pub(in crate::desktop::reader_window) fn reset(&mut self) {
        self.notches.reset();
    }
    pub(in crate::desktop::reader_window) fn watches(&self, serial: isize) -> bool {
        self.serial == serial && self.target.is_some_and(|t| t.watch_host)
    }
}

#[cfg(test)]
pub(super) fn private_pump_test(area: Rect) -> anyhow::Result<bool> {
    use anyhow::{Context, ensure};
    ensure!(!crate::desktop::privacy::input_desktop());
    let pump = Pump::start(true).context("private wheel pump")?;
    let target = Target {
        area,
        owner: 0,
        controls: None,
        input: 0,
        watch_host: false,
        turn: true,
    };
    pump.update(
        Some(Lease {
            target,
            issued: Instant::now(),
            serial: 42,
        }),
        true,
    );
    let end = Instant::now() + Duration::from_secs(3);
    while Instant::now() < end && !pump.gate.installed.load(Ordering::Acquire) {
        thread::sleep(Duration::from_millis(4))
    }
    let registered = pump.gate.installed.load(Ordering::Acquire);
    pump.update(None, true);
    let end = Instant::now() + Duration::from_secs(3);
    while Instant::now() < end && pump.gate.installed.load(Ordering::Acquire) {
        thread::sleep(Duration::from_millis(4))
    }
    ensure!(!pump.gate.installed.load(Ordering::Acquire));
    Ok(registered)
}
#[cfg(test)]
impl Wheel {
    pub(super) fn simulate(&mut self, area: Rect) -> isize {
        self.target = Some(Target {
            area,
            owner: 1,
            controls: None,
            input: 2,
            watch_host: false,
            turn: true,
        });
        self.serial = self.serial.wrapping_add(1);
        self.serial
    }
}

#[cfg(test)]
pub(super) fn private_callback(area: Rect, host: isize, input: isize) -> anyhow::Result<()> {
    use anyhow::ensure;
    ensure!(!crate::desktop::privacy::input_desktop());
    let (x, y) = area.center();
    let gate = Arc::<Gate>::default();
    let session = Endpoint {
        gate: gate.clone(),
        sink: unsafe { GetCurrentThreadId() },
        private_target: Some(host),
    };
    let mut sample = MSLLHOOKSTRUCT {
        pt: POINT { x, y },
        mouseData: (-120i16 as u16 as u32) << 16,
        ..Default::default()
    };
    let inject = |msg: u32, packet: &MSLLHOOKSTRUCT| {
        session.route(
            HC_ACTION as i32,
            msg as usize,
            std::ptr::from_ref(packet) as isize,
        )
    };
    let target = Target {
        area,
        owner: host,
        controls: None,
        input,
        watch_host: false,
        turn: true,
    };
    let send = |ago: Duration| {
        *gate.lease.lock().unwrap() = Some(Lease {
            target,
            issued: Instant::now() - ago,
            serial: 51,
        })
    };
    ensure!(!inject(WM_MOUSEWHEEL, &sample));
    send(Duration::ZERO);
    for msg in [
        WM_MOUSEMOVE,
        WM_LBUTTONDOWN,
        WM_LBUTTONUP,
        WM_RBUTTONDOWN,
        WM_RBUTTONUP,
        WM_MBUTTONDOWN,
        WM_MOUSEHWHEEL,
    ] {
        ensure!(!inject(msg, &sample))
    }
    let mut msg = MSG::default();
    ensure!(unsafe { PeekMessageW(&mut msg, null_mut(), SCROLL, SCROLL, PM_REMOVE) } == 0);
    let tap = MSLLHOOKSTRUCT {
        pt: sample.pt,
        ..Default::default()
    };
    ensure!(!inject(WM_RBUTTONDOWN, &tap));
    ensure!(!inject(WM_RBUTTONUP, &tap));
    ensure!(inject(WM_MOUSEWHEEL, &sample));
    ensure!(unsafe { PeekMessageW(&mut msg, null_mut(), SCROLL, SCROLL, PM_REMOVE) } != 0);
    ensure!(msg.wParam == sample.mouseData as usize && msg.lParam == 51);
    sample.pt.x = area.right();
    ensure!(!inject(WM_MOUSEWHEEL, &sample));
    ensure!(!inject(WM_RBUTTONDOWN, &sample));
    sample.pt.x = x;
    send(LEASE + Duration::from_millis(15));
    ensure!(!inject(WM_MOUSEWHEEL, &sample));
    ensure!(!inject(WM_RBUTTONDOWN, &sample));
    ensure!(unsafe { PeekMessageW(&mut msg, null_mut(), SCROLL, SCROLL, PM_REMOVE) } == 0);
    *gate.lease.lock().unwrap() = Some(Lease {
        target: Target {
            watch_host: true,
            turn: false,
            ..target
        },
        issued: Instant::now(),
        serial: 52,
    });
    for direction in [WM_MOUSEWHEEL, WM_MOUSEHWHEEL] {
        ensure!(!inject(direction, &sample));
        ensure!(
            unsafe { PeekMessageW(&mut msg, null_mut(), HOST_MOVED, HOST_MOVED, PM_REMOVE) } != 0
        );
        ensure!(msg.wParam == 0 && msg.lParam == 52);
        ensure!(unsafe { PeekMessageW(&mut msg, null_mut(), SCROLL, SCROLL, PM_REMOVE) } == 0);
    }
    Ok(())
}
