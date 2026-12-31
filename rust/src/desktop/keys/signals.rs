//! A non-activating tray indicator doubles as the recovery entry. No balloon
//! or application window is raised on an unsuccessful background operation.
use super::*;
use std::sync::atomic::{AtomicIsize, AtomicU8};
use std::time::Instant;
use windows_sys::Win32::UI::Shell::{NIF_SHOWTIP, NIM_MODIFY};
pub(super) const CHANGED: u32 = WM_APP + 310;
pub(super) const TICK: usize = 0x2a92;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Status {
    #[default]
    Ready,
    Selecting,
    Measuring,
    Reading,
    Editing,
    Waiting,
    Hidden,
}
impl Status {
    fn from(id: u8) -> Self {
        match id {
            1 => Self::Selecting,
            2 => Self::Measuring,
            3 => Self::Reading,
            4 => Self::Editing,
            5 => Self::Waiting,
            6 => Self::Hidden,
            _ => Self::Ready,
        }
    }
    fn tip(self) -> &'static str {
        match self {
            Self::Ready => "变色龙",
            Self::Selecting => "变色龙 · 正在框选",
            Self::Measuring => "变色龙 · 正在识别",
            Self::Reading => "变色龙 · 已就绪",
            Self::Editing => "变色龙 · 调整中",
            Self::Waiting => "变色龙 · 等待定位，右键重试或框选",
            Self::Hidden => "变色龙 · 已隐藏",
        }
    }
}

#[derive(Default)]
struct Settings {
    hwnd: AtomicIsize,
    phase: AtomicU8,
    ctrl: AtomicBool,
    attach: AtomicBool,
    icon_hidden: AtomicBool,
    commands: AtomicU8,
    plain: AtomicBool,
    resumable: AtomicBool,
    pinned: AtomicU8,
}
#[derive(Clone, Default)]
pub struct Tray(Arc<Settings>);
impl Tray {
    fn refresh(&self) {
        let h = self.0.hwnd.load(Ordering::Acquire);
        if h != 0 {
            unsafe {
                PostMessageW(h as HWND, CHANGED, 0, 0);
            }
        }
    }
    pub fn set(&self, status: Status) {
        if self.0.phase.swap(status as u8, Ordering::AcqRel) != status as u8 {
            self.refresh()
        }
    }
    pub fn status(&self) -> Status {
        Status::from(self.0.phase.load(Ordering::Acquire))
    }
    pub fn options(&self, double_ctrl: bool, auto_scene: bool, show_icon: bool) {
        let changed = self.0.ctrl.swap(double_ctrl, Ordering::AcqRel) != double_ctrl;
        let scenes = self.0.attach.swap(auto_scene, Ordering::AcqRel) != auto_scene;
        let icon = self.0.icon_hidden.swap(!show_icon, Ordering::AcqRel) == show_icon;
        if changed || scenes || icon {
            self.refresh()
        }
    }
    pub fn set_resumable(&self, can_resume: bool) {
        self.0.resumable.store(can_resume, Ordering::Release);
    }
    pub fn set_plain(&self, plain: bool) {
        self.0.plain.store(plain, Ordering::Release);
    }
    pub fn show_actions(&self, hover: bool, wheel: bool, ready: bool) {
        let flags = hover as u8 | ((wheel as u8) << 2) | ((ready as u8) << 3);
        self.0.commands.store(flags, Ordering::Release);
    }
    pub fn pin_result(&self, result: Option<bool>) {
        let marker = match result {
            None => 0,
            Some(true) => 1,
            Some(false) => 2,
        };
        if self.0.pinned.swap(marker, Ordering::AcqRel) != marker {
            self.refresh()
        }
    }
    pub(super) fn personalize(&self, items: &mut Vec<(Action, &'static str)>) {
        let flags = self.0.commands.load(Ordering::Acquire);
        items.retain(|(a, _)| match a {
            Action::Remember => flags & 8 != 0,
            Action::Previous | Action::Next => flags & 4 == 0,
            Action::Start => self.0.resumable.load(Ordering::Acquire),
            _ => true,
        });
        for (cmd, title) in items {
            *title = match cmd {
                Action::Direct if self.0.plain.load(Ordering::Acquire) => "文字样式",
                Action::Reattach | Action::Scene if self.0.plain.load(Ordering::Acquire) => {
                    "重采样"
                }
                Action::Direct if self.status() == Status::Editing => "完成微调",
                Action::Hover if flags & 1 != 0 => "关闭移开隐藏",
                Action::Hover => "开启移开隐藏",
                Action::Wheel if flags & 4 != 0 => "停用滚轮翻页",
                Action::Wheel => "启用滚轮翻页",
                Action::Remember if self.0.pinned.load(Ordering::Acquire) == 1 => "已保存此位置",
                _ => *title,
            }
        }
    }
    pub(super) fn show_icon(&self) -> bool {
        !self.0.icon_hidden.load(Ordering::Acquire)
    }
    pub(super) fn bind(&self, h: HWND) {
        self.0.hwnd.store(h as isize, Ordering::Release);
    }
    pub(super) fn changed(&self, host: &Host) {
        let h = host.0;
        let ctrl = self.0.ctrl.load(Ordering::Acquire);
        let scenes = self.0.attach.load(Ordering::Acquire);
        unsafe {
            if ctrl || scenes {
                SetTimer(h, TICK, if ctrl { 20 } else { 240 }, None);
            } else {
                KillTimer(h, TICK);
            }
        }
        if self.show_icon() && !cfg!(test) {
            let mut info = host.icon_info();
            info.uFlags = NIF_TIP | NIF_SHOWTIP;
            let status = self.status();
            let tip = match (status, self.0.pinned.load(Ordering::Acquire)) {
                (Status::Reading, 1) => "变色龙 · 已保存场景",
                (Status::Reading, 2) => "变色龙 · 未能保存，请重新框选",
                _ => status.tip(),
            };
            for (slot, c) in info.szTip.iter_mut().zip(tip.encode_utf16()) {
                *slot = c;
            }
            let glyph = status_icon(status);
            if !glyph.is_null() {
                info.uFlags |= NIF_ICON;
                info.hIcon = glyph;
            }
            unsafe {
                Shell_NotifyIconW(NIM_MODIFY, &info);
                if !glyph.is_null() {
                    DestroyIcon(glyph);
                }
            }
        }
    }
}

// Draw the same mark in a muted colour when waiting. No shell notification
// is needed. The icon handle is private and released after Shell_NotifyIconW.
fn status_icon(status: Status) -> HICON {
    use image::{
        RgbaImage,
        imageops::{self, FilterType},
    };
    use std::sync::OnceLock;
    static ICON: OnceLock<Option<RgbaImage>> = OnceLock::new();
    let Some(src) = ICON.get_or_init(|| {
        image::load_from_memory(include_bytes!("../../../chameleon.png"))
            .ok()
            .map(|i| i.into_rgba8())
    }) else {
        return null_mut();
    };
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 64) as u32;
    let img = imageops::resize(src, size, size, FilterType::Lanczos3);
    let mut pixels = Vec::with_capacity((size * size) as usize * 4);
    for pixel in img.pixels() {
        let [r, g, b, a] = pixel.0;
        let muted = (u16::from(r) + 2 * u16::from(g) + u16::from(b)) / 4;
        let fade = matches!(status, Status::Waiting | Status::Hidden);
        let opacity = if fade {
            u16::from(a) * 3 / 4
        } else {
            u16::from(a)
        };
        for c in [b, g, r] {
            let ch = if fade { muted } else { u16::from(c) };
            pixels.push(((ch * opacity + 127) / 255) as u8);
        }
        pixels.push(opacity as u8);
    }
    let mask = vec![0u8; (size.div_ceil(16) * 2 * size) as usize];
    // SAFETY: one monochrome, word-aligned mask and a 32-bit BGRA colour
    // plane. Windows copies the data into the returned non-shared HICON.
    unsafe {
        CreateIcon(
            null_mut(),
            size as i32,
            size as i32,
            1,
            32,
            mask.as_ptr(),
            pixels.as_ptr(),
        )
    }
}

#[derive(Default)]
pub(super) struct Pulse {
    ctrl: CtrlTap,
    foreground: isize,
    changed: Option<Instant>,
}
impl Pulse {
    pub fn tick(&mut self, tray: &Tray) -> Option<Action> {
        if !super::super::privacy::input_desktop() {
            *self = Self::default();
            return None;
        }
        let now = Instant::now();
        if tray.0.ctrl.load(Ordering::Acquire) {
            // Only the modifier state and last input timestamp are queried.
            // No keyboard hook, keystroke stream or clipboard is involved.
            let down = |v: u16| unsafe { GetAsyncKeyState(v as i32) < 0 };
            let mut input = LASTINPUTINFO {
                cbSize: size_of::<LASTINPUTINFO>() as u32,
                dwTime: 0,
            };
            let valid = unsafe { GetLastInputInfo(&mut input) } != 0;
            let chord = !valid || [VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN].into_iter().any(down);
            if self.ctrl.update(now, down(VK_CONTROL), chord, input.dwTime) {
                return Some(Action::Boss);
            }
        } else {
            self.ctrl = CtrlTap::default();
        }
        if !tray.0.attach.load(Ordering::Acquire)
            || !matches!(tray.status(), Status::Ready | Status::Waiting)
        {
            self.changed = None;
            return None;
        }
        let fg = unsafe { GetForegroundWindow() };
        if fg as isize != self.foreground {
            self.foreground = fg as isize;
            self.changed =
                (!fg.is_null() && super::super::pid(fg) != std::process::id()).then_some(now);
        }
        if self
            .changed
            .is_some_and(|at| now.duration_since(at) >= Duration::from_millis(400))
        {
            self.changed = None;
            return Some(Action::AutoScene);
        }
        None
    }
}
#[derive(Default)]
struct CtrlTap {
    down: Option<(Instant, u32)>,
    last: Option<(Instant, u32)>,
    pressed: bool,
}
impl CtrlTap {
    fn update(&mut self, now: Instant, pressed: bool, modified: bool, stamp: u32) -> bool {
        let transitioned = pressed != self.pressed;
        self.pressed = pressed;
        if modified || (!transitioned && self.down.or(self.last).is_some_and(|(_, s)| s != stamp)) {
            self.down = None;
            self.last = None;
            return false;
        }
        if !transitioned {
            return false;
        }
        if pressed {
            self.down = Some((now, stamp));
            return false;
        }
        let Some((begin, _)) = self.down.take() else {
            return false;
        };
        if now.duration_since(begin) > Duration::from_millis(250) {
            self.last = None;
            return false;
        }
        if self
            .last
            .take()
            .is_some_and(|(at, _)| begin.duration_since(at) <= Duration::from_millis(350))
        {
            return true;
        }
        self.last = Some((now, stamp));
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ctrl_twice_is_distinct_from_ctrl_shortcuts() {
        let mut taps = CtrlTap::default();
        let t = Instant::now();
        let mut key = |ms, p, m, s| taps.update(t + Duration::from_millis(ms), p, m, s);
        assert!(!key(1, true, false, 1));
        assert!(!key(50, false, false, 2));
        assert!(!key(115, true, false, 3));
        assert!(key(164, false, false, 4));
        assert!(!key(220, true, false, 5));
        assert!(!key(260, true, false, 6));
        assert!(!key(280, false, false, 7));
        assert!(!key(340, true, false, 8));
        assert!(!key(380, false, false, 9));
        assert!(!key(445, true, true, 10));
        assert!(!key(490, false, false, 11));
        assert!(!key(500, true, false, 12));
        assert!(!key(520, false, false, 13));
        assert!(!key(980, true, false, 14));
        assert!(!key(1040, false, false, 15));
    }
    #[test]
    fn tray_signal_has_no_persistent_handle() {
        for status in [Status::Waiting, Status::Ready, Status::Hidden] {
            let h = status_icon(status);
            assert!(!h.is_null());
            assert_ne!(unsafe { DestroyIcon(h) }, 0);
        }
    }
}
