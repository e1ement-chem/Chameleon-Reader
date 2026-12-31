//! Only scroll gestures use the low-level wheel route. Button handling is
//! local to the visible reading window and its controls.
mod route;
use super::{Action, Rect};
pub(crate) use route::unavailable;
pub(super) use route::{HOST_MOVED, SCROLL, Wheel, modified};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, POINT, WPARAM},
    UI::{
        Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL},
        WindowsAndMessaging::*,
    },
};

pub(super) fn point(lp: LPARAM) -> (i32, i32) {
    (lp as i16 as i32, (lp >> 16) as i16 as i32)
}

pub(super) fn hit_at(lp: LPARAM) -> HWND {
    let (x, y) = point(lp);
    unsafe { WindowFromPoint(POINT { x, y }) }
}

pub(super) fn wheel_param(msg: u32, wp: WPARAM) -> WPARAM {
    if msg == WM_POINTERWHEEL {
        // The low word is a pointer ID, not MK_* bits. Preserve the Ctrl
        // exclusion without accidentally treating pointer #8 as zoom.
        let ctrl = unsafe { GetKeyState(VK_CONTROL as i32) } < 0;
        (wp & 0xffff_0000) | if ctrl { 8 } else { 0 }
    } else {
        wp
    }
}

pub struct Notches {
    accumulated: i32,
    threshold: i32,
    reverse: bool,
    steps: usize,
    last: Option<std::time::Instant>,
}
impl Default for Notches {
    fn default() -> Self {
        Self {
            accumulated: 0,
            threshold: 120,
            reverse: false,
            steps: 1,
            last: None,
        }
    }
}
impl Notches {
    pub fn configure(&mut self, options: super::Reading) {
        let threshold = i32::from(options.wheel_threshold).clamp(40, 480);
        if self.threshold != threshold || self.reverse != options.reverse_wheel {
            self.reset();
            self.threshold = threshold;
            self.reverse = options.reverse_wheel;
        }
    }
    pub fn reset(&mut self) {
        self.last = None;
        self.accumulated = 0;
        self.steps = 1;
    }
    pub fn steps(&self) -> usize {
        self.steps
    }
    pub fn add(&mut self, wp: usize) -> Option<Action> {
        self.steps = 1;
        // CTRL + wheel belongs to zoom. Don't consume stale fractions after
        // changing windows, direction or pausing trackpad movement.
        if wp & 8 != 0 {
            self.reset();
            return None;
        }
        let mut delta = (wp >> 16) as i16 as i32;
        if self.reverse {
            delta = -delta
        }
        if delta == 0 {
            return None;
        }
        let now = std::time::Instant::now();
        if self
            .last
            .is_none_or(|last| now.duration_since(last).as_millis() > 650)
            || self.accumulated.signum() != delta.signum()
        {
            self.accumulated = 0
        }
        self.last = Some(now);
        self.accumulated += delta;
        if self.accumulated.abs() < self.threshold {
            return None;
        }
        self.steps = (self.accumulated.abs() / self.threshold) as usize;
        self.accumulated %= self.threshold;
        Some(if delta > 0 {
            Action::WheelUp
        } else {
            Action::WheelDown
        })
    }
}

#[cfg(test)]
mod checks;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn precise_trackpad_and_reversal() {
        let wp = |n: i16| (n as u16 as usize) << 16;
        let mut wheel = Notches::default();
        for _ in 0..3 {
            assert_eq!(wheel.add(wp(30)), None);
        }
        assert_eq!(wheel.add(wp(30)), Some(Action::WheelUp));
        assert!(wheel.add(wp(80)).is_none());
        assert!(wheel.add(wp(-80)).is_none());
        assert_eq!(wheel.add(wp(-40)), Some(Action::WheelDown));
    }
    #[test]
    fn preserves_multiple_steps_and_fractions() {
        let wp = |n: i16| (n as u16 as usize) << 16;
        let mut wheel = Notches::default();
        assert_eq!(wheel.add(wp(-315)), Some(Action::WheelDown));
        assert_eq!(wheel.steps(), 2);
        assert!(wheel.add(wp(-30)).is_none());
        assert_eq!(wheel.add(wp(-15)), Some(Action::WheelDown));
        wheel.configure(super::super::Reading {
            reverse_wheel: true,
            wheel_threshold: 240,
            ..Default::default()
        });
        assert!(wheel.add(wp(120)).is_none());
        assert_eq!(wheel.add(wp(120)), Some(Action::WheelDown));
        assert_eq!(wheel.add(wp(120) | 8), None);
        assert_eq!(wheel.add(wp(120)), None);
    }
    #[test]
    fn discard_the_last_gesture_after_pause() {
        let mut wheel = Notches::default();
        assert!(wheel.add(80 << 16).is_none());
        wheel.last = Some(std::time::Instant::now() - std::time::Duration::from_secs(1));
        assert!(wheel.add(80 << 16).is_none())
    }

    #[test]
    fn larger_coalesced_messages_and_signed_origin() {
        let mut wheel = Notches::default();
        let wp = |n: i16| (n as u16 as usize) << 16;
        assert_eq!(wheel.add(wp(-1335)), Some(Action::WheelDown));
        assert_eq!(wheel.steps(), 11);
        assert_eq!(wheel.add(wp(-105)), Some(Action::WheelDown));
        assert_eq!(wheel.steps(), 1);
        assert_eq!(wheel.add(wp(75)), None);
        assert_eq!(wheel.add(wp(-60)), None);
        assert_eq!(wheel.add(wp(-60)), Some(Action::WheelDown));
        for (x, y) in [
            (-32511, -2400),
            (-1, 1079),
            (0, -1),
            (1920, -1080),
            (17260, 32510),
        ] {
            let lp = (x as i16 as u16 as isize) | ((y as i16 as u16 as isize) << 16);
            assert_eq!(point(lp), (x, y));
        }
    }
}
