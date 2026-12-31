//! Chameleon-source.zip / wave.js: two diagonal wipes over three keyframes.
//! Only the current small texture is on the GPU. No video or GIF decoder.
use super::*;
use std::sync::OnceLock;
const EDGE: usize = 224;
type Layers = [image::RgbImage; 3];
fn layers() -> &'static Layers {
    static DATA: OnceLock<Layers> = OnceLock::new();
    DATA.get_or_init(|| {
        [
            &include_bytes!("../assets/wave/start.png")[..],
            &include_bytes!("../assets/wave/green.png")[..],
            &include_bytes!("../assets/wave/end.png")[..],
        ]
        .map(|bytes| {
            image::load_from_memory(bytes)
                .expect("packaged book artwork")
                .to_rgb8()
        })
    })
}

fn phase(seconds: f64) -> u16 {
    let frame = (seconds.rem_euclid(4.8) * 30.).floor() as u16;
    match frame {
        0..=13 => 0,
        117.. => 117,
        _ => frame,
    }
}
fn picture(frame: u16) -> ColorImage {
    let p = f32::from(frame) / 144.;
    let (first, u) = if p < 0.44 {
        (0, (p - 0.09) / 0.35)
    } else {
        (1, (p - 0.44) / 0.37)
    };
    let a = &layers()[first];
    let b = &layers()[first + 1];
    let blend: [u32; EDGE * 2] = std::array::from_fn(|d| {
        let v = ((d as f32 / (2 * EDGE) as f32 + 2. * u.clamp(0., 1.) - 1.2) / 0.6).clamp(0., 1.);
        (v * v * (3. - 2. * v) * 256.).round() as u32
    });
    let mut out = ColorImage::new([EDGE, EDGE], Color32::TRANSPARENT);
    for (y, row) in out.pixels.chunks_exact_mut(EDGE).enumerate() {
        for (x, pixel) in row.iter_mut().enumerate() {
            let w = blend[x + y];
            let [r, g, b] = match w {
                0 => a[(x as u32, y as u32)].0,
                256 => b[(x as u32, y as u32)].0,
                _ => {
                    let from = a[(x as u32, y as u32)].0;
                    let to = b[(x as u32, y as u32)].0;
                    std::array::from_fn(|i| {
                        ((u32::from(from[i]) * (256 - w) + u32::from(to[i]) * w + 128) >> 8) as u8
                    })
                }
            };
            *pixel = Color32::from_rgb(r, g, b);
        }
    }
    out
}
pub(super) fn draw(ui: &Ui, r: Rect, seconds: f64) {
    if !ui.is_rect_visible(r) {
        return;
    }
    let id = Id::new("book-wave");
    let frame = phase(seconds);
    let old = ui.data(|d| d.get_temp::<(u16, TextureHandle)>(id));
    let tex = match old {
        Some((i, t)) if i == frame => t,
        prior => {
            let img = picture(frame);
            let texture = if let Some((_, mut t)) = prior {
                t.set(img, TextureOptions::LINEAR);
                t
            } else {
                ui.ctx()
                    .load_texture("book-wave", img, TextureOptions::LINEAR)
            };
            ui.data_mut(|d| d.insert_temp(id, (frame, texture.clone())));
            texture
        }
    };
    egui::Image::new((tex.id(), r.size()))
        .corner_radius((r.width() * 0.12).round() as u8)
        .paint_at(ui, r);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matches_source_wipe_endpoints_and_reuses_the_hold_frames() {
        assert_eq!(phase(4.8), 0);
        assert_eq!(phase(4.7), 117);
        for (t, key) in [(0., 0), (2.11, 1), (4.5, 2)] {
            let frame = picture(phase(t));
            assert!(
                frame
                    .pixels
                    .iter()
                    .zip(layers()[key].pixels())
                    .all(|(a, b)| a.to_array()[..3] == b.0)
            );
        }
    }
}
