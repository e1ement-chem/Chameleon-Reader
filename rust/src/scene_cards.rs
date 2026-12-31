use super::*;
use crate::app::workspace::{Preview, Scene, app_label};
use std::collections::HashMap;

#[derive(Clone)]
struct Pair {
    title: String,
    texture: TextureHandle,
}

#[derive(Clone, Default)]
pub(super) struct Cache {
    // Only rows intersecting the viewport hold an uploaded image. Remember a
    // failed lookup as well, so a stale ID does not cause I/O every frame.
    images: HashMap<u64, Option<Pair>>,
    expanded: Option<u64>,
}

impl Cache {
    pub(super) fn take(ui: &Ui) -> Self {
        ui.data_mut(|d| d.remove_temp(ui.id().with("scene-images")))
            .unwrap_or_default()
    }
    pub(super) fn next_frame(&self) -> Self {
        Self {
            images: HashMap::new(),
            expanded: self.expanded,
        }
    }
    pub(super) fn keep(self, ui: &Ui) {
        ui.data_mut(|d| d.insert_temp(ui.id().with("scene-images"), self));
    }
}

pub(super) struct Card {
    pub r: Rect,
    pub title: Rect,
    pub actions_y: f32,
}

fn image_pair(ui: &Ui, area: Rect, pair: &Pair) {
    let size = pair.texture.size_vec2() * vec2(1., 0.5);
    let w = (area.width() - 10.) * 0.5;
    for (i, caption) in ["原图", "修改后"].iter().enumerate() {
        let slot = rect(
            area.left() + i as f32 * (w + 10.),
            area.top(),
            w,
            area.height() - 24.,
        );
        ui.painter().rect_filled(slot, 6, palette().paper);
        let fit = (slot.width() / size.x).min(slot.height() / size.y);
        let picture = Rect::from_center_size(slot.center(), size * fit);
        let uv = rect(0., i as f32 * 0.5, 1., 0.5);
        egui::Image::new(&pair.texture)
            .uv(uv)
            .corner_radius(5)
            .paint_at(ui, picture);
        label(
            ui,
            slot.center_bottom() + vec2(0., 13.),
            MID,
            caption,
            reg(12.),
            palette().label,
        );
    }
}

fn source_label(scene: &Scene) -> String {
    if !scene.place.window_bound() {
        return format!(
            "固定位置   ·   {} × {}",
            scene.place.area.w, scene.place.area.h
        );
    }
    let exe = &scene.place.app;
    let app = app_label(exe);
    format!("{app}   ·   {exe}")
}

fn measure(width: f32, expanded: bool) -> (f32, f32, f32) {
    let narrow = width < 812.;
    let base = if narrow { 158. } else { 122. };
    let images = if expanded {
        (width * 0.208 + 24.).min(274.)
    } else {
        0.
    };
    let compact = if narrow {
        (width * 0.43).min(290.)
    } else {
        (width * 0.345).min(380.)
    };
    (base, images, compact)
}

impl Card {
    pub(super) fn show(
        ui: &mut Ui,
        scene: &Scene,
        index: usize,
        old: &mut Cache,
        next: &mut Cache,
        editing: bool,
    ) -> Option<Self> {
        let width = ui.available_width();
        let expanded = scene.preview_id.is_some() && scene.preview_id == old.expanded;
        let (base, extra, thumbs) = measure(width, expanded);
        let (r, _) = ui.allocate_exact_size(vec2(width, base + extra), Sense::hover());
        if !ui.is_rect_visible(r) && !editing {
            return None;
        }
        let pair = scene.preview_id.and_then(|id| {
            let image = old.images.remove(&id).unwrap_or_else(|| {
                let pixels = Preview::load(id)?;
                Some(Pair {
                    title: pixels.title,
                    texture: ui.ctx().load_texture(
                        "scene-pair",
                        im(&pixels.pair),
                        TextureOptions::LINEAR.with_mipmap_mode(Some(TextureFilter::Linear)),
                    ),
                })
            });
            next.images.entry(id).or_insert(image).as_ref()
        });
        let narrow = width < 812.;
        let x = if expanded {
            r.left() + 16.
        } else {
            r.left() + thumbs + 29.
        };
        let right = r.right()
            - if narrow {
                16.
            } else if editing {
                168.
            } else {
                294.
            };
        let title = rect(x, r.top() + 12., right - x, 34.);
        let actions_y = if narrow {
            r.top() + base - 24.
        } else {
            r.top() + base * 0.5
        };
        let area = if expanded {
            rect(r.left() + 16., r.top() + base - 2., width - 32., extra - 8.)
        } else {
            rect(r.left() + 14., r.top() + 14., thumbs, 94.)
        };
        surface(ui, r, palette().base);
        if let Some(pair) = pair {
            image_pair(ui, area, pair);
            let response = ui
                .interact(area, Id::new(("scene-preview", index)), Sense::click())
                .on_hover_cursor(if expanded {
                    CursorIcon::ZoomOut
                } else {
                    CursorIcon::ZoomIn
                })
                .on_hover_text(if expanded {
                    "收起预览"
                } else {
                    "放大预览"
                });
            focus_ring(ui, &response);
            if response.clicked() {
                next.expanded = if expanded { None } else { scene.preview_id };
                ui.ctx().request_repaint();
            }
        } else {
            ui.painter().rect_filled(area, 6, palette().paper);
            label(
                ui,
                area.center(),
                MID,
                "暂无预览",
                reg(13.),
                palette().muted,
            );
            ui.interact(area, ui.id().with(("preview", index)), Sense::hover())
                .on_hover_text("重新定位或用当前选区更新后生成预览");
        }
        if !editing {
            let source = source_label(scene);
            let window = pair.map(|p| p.title.as_str()).unwrap_or_default();
            let mode = scene
                .step
                .map(|s| format!("   ·   {}", s.label()))
                .unwrap_or_default();
            let fallback = format!("{} 行{mode}", scene.rows.len());
            let detail = if window.is_empty() {
                fallback.as_str()
            } else {
                window
            };
            let info = rect(x, r.top() + 47., title.width(), 24.);
            clip_text(ui, info, &source, reg(13.), palette().label);
            clip_text(
                ui,
                info.translate(vec2(0., 25.)),
                detail,
                reg(12.5),
                palette().muted,
            );
            let tooltip = if window.is_empty() {
                format!("{source}\n{fallback}")
            } else {
                format!("{source}\n{window}\n{fallback}")
            };
            ui.interact(
                info.expand2(vec2(0., 12.5)).translate(vec2(0., 12.5)),
                ui.id().with(("window", index)),
                Sense::hover(),
            )
            .on_hover_text(tooltip);
        }
        Some(Self {
            r,
            title,
            actions_y,
        })
    }

    pub(super) fn rename(&self, ui: &Ui, name: &str, i: usize) -> bool {
        let response = ui
            .interact(self.title, Id::new(("scene-name", i)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(format!("重命名「{name}」"));
        let color = if response.hovered() {
            palette().accent
        } else {
            palette().text
        };
        let mut text = self.title;
        text.max.x -= 30.;
        clip_text(ui, text, name, bold(15.), color);
        let w = ui
            .painter()
            .layout_no_wrap(name.to_string(), bold(15.), color)
            .size()
            .x;
        pict(
            ui,
            self.title.left_center() + vec2(w.min(text.width()) + 17., 0.),
            "pen",
            if response.hovered() {
                palette().accent
            } else {
                palette().muted
            },
        );
        focus_ring(ui, &response);
        response.clicked()
    }
}
