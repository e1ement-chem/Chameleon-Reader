//! Shared colour tokens for application chrome. User images, text proofs
//! and the glyph atlas are always passed through without colour correction.
use eframe::egui::{self, Color32, Context, Stroke, Visuals};
use std::cell::Cell;
#[derive(Clone, Copy)]
pub(super) struct Palette {
    pub dark: bool,
    pub text: Color32,
    pub label: Color32,
    pub muted: Color32,
    pub base: Color32,
    pub paper: Color32,
    pub sidebar: Color32,
    pub border: Color32,
    pub accent: Color32,
    pub solid: Color32,
    pub on_solid: Color32,
    pub active: Color32,
    pub tint: Color32,
    pub hover: Color32,
    pub caution: Color32,
    pub emphasis: Color32,
    pub workspace: Color32,
    pub off: Color32,
    pub code: Color32,
}
const fn hex(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}
const LIGHT: Palette = Palette {
    dark: false,
    text: hex(0x17181b),
    label: hex(0x464951),
    muted: hex(0x626670),
    base: hex(0xf7f8fa),
    paper: hex(0xffffff),
    sidebar: hex(0xfafafa),
    border: hex(0xe2e4e8),
    accent: hex(0x1d50c1),
    solid: hex(0x2563eb),
    on_solid: hex(0xffffff),
    active: hex(0x1d4ed8),
    tint: hex(0xeaf1ff),
    hover: hex(0xf1f3f6),
    caution: hex(0x99500b),
    emphasis: hex(0x1642a2),
    workspace: hex(0xf4f6fa),
    off: hex(0xaeb5bf),
    code: hex(0xf2f4f8),
};
const NIGHT: Palette = Palette {
    dark: true,
    text: hex(0xf2f5fa),
    label: hex(0xc4cad7),
    muted: hex(0x9fa9b9),
    base: hex(0x1c1f26),
    paper: hex(0x181b21),
    sidebar: hex(0x121418),
    border: hex(0x333744),
    accent: hex(0x96baff),
    solid: hex(0x3265d6),
    on_solid: hex(0xffffff),
    active: hex(0x2456c2),
    tint: hex(0x202e49),
    hover: hex(0x242933),
    caution: hex(0xefbc75),
    emphasis: hex(0xb3caff),
    workspace: hex(0x12151b),
    off: hex(0x545c70),
    code: hex(0x282e38),
};
thread_local! {static DARK:Cell<bool>=const{Cell::new(false)};}
pub(super) fn palette() -> &'static Palette {
    if DARK.get() { &NIGHT } else { &LIGHT }
}

pub fn install(ctx: &Context, dark: bool) {
    DARK.set(dark);
    let key = egui::Id::new("app-colour-mode");
    if ctx.data(|d| d.get_temp::<bool>(key)) == Some(dark) {
        return;
    }
    ctx.data_mut(|d| d.insert_temp(key, dark));
    ctx.set_theme(if dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    });
    let c = palette();
    let mut v = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    v.panel_fill = c.base;
    v.window_fill = c.paper;
    v.extreme_bg_color = c.paper;
    v.faint_bg_color = c.base;
    v.code_bg_color = c.code;
    v.override_text_color = Some(c.text);
    v.hyperlink_color = c.accent;
    v.selection = egui::style::Selection {
        bg_fill: if dark { hex(0x295b4f) } else { hex(0xbde6d9) },
        stroke: Stroke::new(1.5, c.accent),
    };
    v.widgets.noninteractive.bg_stroke = Stroke::new(1., c.border);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1., c.label);
    v.widgets.inactive.bg_stroke = Stroke::new(1., c.border);
    v.widgets.inactive.weak_bg_fill = c.base;
    v.widgets.inactive.bg_fill = c.off;
    v.widgets.inactive.fg_stroke = Stroke::new(1., c.label);
    v.widgets.hovered.weak_bg_fill = c.hover;
    v.widgets.hovered.bg_fill = c.tint;
    v.widgets.hovered.bg_stroke = Stroke::new(1., c.accent);
    v.widgets.hovered.fg_stroke = Stroke::new(1.3, c.accent);
    v.widgets.active.bg_stroke = Stroke::new(1., c.accent);
    v.widgets.active.weak_bg_fill = c.tint;
    v.widgets.active.bg_fill = c.solid;
    v.widgets.active.fg_stroke = Stroke::new(1.5, c.emphasis);
    v.widgets.open.weak_bg_fill = c.tint;
    v.widgets.open.bg_fill = c.paper;
    v.widgets.open.bg_stroke = Stroke::new(1., c.border);
    v.widgets.inactive.corner_radius = 6.into();
    v.widgets.hovered.corner_radius = 6.into();
    v.window_corner_radius = 12.into();
    v.menu_corner_radius = 9.into();
    v.window_stroke = Stroke::new(1., c.border);
    ctx.all_styles_mut(|s| {
        s.visuals = v.clone();
        s.spacing.interact_size = egui::vec2(34., 32.);
        s.spacing.button_padding = egui::vec2(9., 5.);
        s.spacing.item_spacing = egui::vec2(8., 6.);
        for t in [
            egui::TextStyle::Body,
            egui::TextStyle::Button,
            egui::TextStyle::Monospace,
        ] {
            s.text_styles.insert(t, super::reg(13.5));
        }
        s.text_styles
            .insert(egui::TextStyle::Heading, super::bold(17.));
        s.text_styles
            .insert(egui::TextStyle::Small, super::reg(12.));
        s.animation_time = 0.14;
    });
    ctx.request_repaint();
}

#[cfg(test)]
mod tests {
    use super::*;
    fn contrast(a: Color32, b: Color32) -> f64 {
        let luminance = |p: Color32| {
            let linear = |n: u8| {
                let c = f64::from(n) / 255.;
                if c <= 0.04045 {
                    c / 12.92
                } else {
                    ((c + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(p.r()) + 0.7152 * linear(p.g()) + 0.0722 * linear(p.b())
        };
        let a = luminance(a);
        let b = luminance(b);
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }
    #[test]
    fn text_and_action_contrast() {
        for c in [LIGHT, NIGHT] {
            for (fg, bg) in [
                (c.text, c.paper),
                (c.label, c.paper),
                (c.label, c.sidebar),
                (c.accent, c.tint),
                (c.muted, c.paper),
                (c.on_solid, c.solid),
            ] {
                assert!(
                    contrast(fg, bg) >= 4.5,
                    "{fg:?} on {bg:?} gives {}",
                    contrast(fg, bg)
                )
            }
        }
    }
}
