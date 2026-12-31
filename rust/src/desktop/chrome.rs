//! One resolved application theme for the selector, reader and editor.
#[cfg(not(test))]
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Scheme {
    pub paper: u32,
    pub edge: u32,
    pub text: u32,
    pub subtle: u32,
    pub faint: u32,
    pub rest: u32,
    pub hover: u32,
    pub pressed: u32,
    pub accent: u32,
    pub strong: u32,
    pub on_accent: u32,
    pub yellow: u32,
    pub marker: u32,
    pub frame: u32,
    pub tip: u32,
}

pub(super) const LIGHT: Scheme = Scheme {
    paper: 0xffffff,
    edge: 0xc6cbd4,
    text: 0x1a202b,
    subtle: 0x505866,
    faint: 0x919ba9,
    rest: 0xf4f6fa,
    hover: 0xeaf1ff,
    pressed: 0xd5e3ff,
    accent: 0x245ddc,
    strong: 0x1848b5,
    on_accent: 0xffffff,
    yellow: 0xffe08a,
    marker: 0x9f630d,
    frame: 0x2563eb,
    tip: 0x1c2639,
};
pub(super) const DARK: Scheme = Scheme {
    paper: 0x20252d,
    edge: 0x454d5b,
    text: 0xf4f9fc,
    subtle: 0xb9c3d1,
    faint: 0x7b8698,
    rest: 0x2c323d,
    hover: 0x202e49,
    pressed: 0x314a73,
    accent: 0x96baff,
    strong: 0xb1ccff,
    on_accent: 0x132139,
    yellow: 0xffe08a,
    marker: 0xffe08a,
    frame: 0x96baff,
    tip: 0x10141a,
};

pub(super) const SHADOW: u32 = 0x050a17;
pub(super) const TIP_TEXT: u32 = 0xf4f9fc;
#[cfg(not(test))]
static DARK_MODE: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
thread_local! {static DARK_MODE:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};}

pub(super) fn set_dark(dark: bool) {
    #[cfg(not(test))]
    DARK_MODE.store(dark, Ordering::Relaxed);
    #[cfg(test)]
    DARK_MODE.set(dark);
}

pub(super) fn current() -> Scheme {
    #[cfg(not(test))]
    let dark = DARK_MODE.load(Ordering::Relaxed);
    #[cfg(test)]
    let dark = DARK_MODE.get();
    if dark { DARK } else { LIGHT }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(c: u32) -> f64 {
        let [_, r, g, b] = c.to_be_bytes();
        let linear = |n: u8| {
            let n = f64::from(n) / 255.;
            if n <= 0.04045 {
                n / 12.92
            } else {
                ((n + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
    }

    #[test]
    fn configured_controls_keep_text_contrast() {
        for p in [DARK, LIGHT] {
            set_dark(p == DARK);
            assert_eq!(current(), p);
            for (surface, ink) in [
                (p.paper, p.text),
                (p.paper, p.subtle),
                (p.paper, p.accent),
                (p.hover, p.accent),
                (p.pressed, p.strong),
                (p.rest, p.text),
                (p.accent, p.on_accent),
                (p.strong, p.on_accent),
                (p.tip, TIP_TEXT),
                (p.yellow, LIGHT.strong),
            ] {
                let (a, b) = (luminance(surface), luminance(ink));
                assert!(
                    (a.max(b) + 0.05) / (a.min(b) + 0.05) >= 4.5,
                    "{surface:x} {ink:x}"
                );
            }
        }
    }
}
