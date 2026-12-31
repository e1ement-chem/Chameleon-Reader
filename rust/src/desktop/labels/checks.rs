//! No HWNDs, input, screen readback or system font installation.
use super::*;
use image::{Rgb, RgbImage};
use std::collections::BTreeSet;

pub(in crate::desktop) const DPIS: [i32; 7] = [96, 102, 120, 144, 192, 240, 288];

/// Optional offscreen previews. Only the explicitly requested temporary
/// directory receives files, all composed over a solid synthetic colour.
pub(in crate::desktop) fn save(dib: &Dib, area: Rect, name: &str, dpi: i32, layered: bool) {
    let Some(folder) = std::env::var_os("CHAMELEON_NATIVE_UI") else {
        return;
    };
    let folder = std::path::PathBuf::from(folder);
    std::fs::create_dir_all(&folder).unwrap();
    let mut img = RgbImage::from_pixel(area.w as u32, area.h as u32, Rgb([234, 240, 242]));
    for (x, y, p) in img.enumerate_pixels_mut() {
        let i = ((area.y + y as i32) * dib.w + area.x + x as i32) as usize;
        let [b, g, r, a] = dib.pixels()[i].to_le_bytes();
        let a = if layered { a } else { 255 };
        assert!(r <= a && g <= a && b <= a);
        for (channel, colour) in p.0.iter_mut().zip([r, g, b]) {
            *channel = colour + ((u16::from(*channel) * u16::from(255 - a)) / 255) as u8;
        }
    }
    img.save(folder.join(format!("{name}-{dpi}.png"))).unwrap();
}

#[test]
fn neutral_fractional_coverage_and_clip() {
    for dpi in DPIS {
        let size = (dpi * 14 + 48) / 96;
        for bold in [false, true] {
            let rect = Rect::new(10, 4, size * 10, size * 2);
            let stride = rect.right() + 10;
            let mut pixels = vec![0u32; (stride * (rect.bottom() + 6)) as usize];
            let caption = Caption {
                text: "确认 1200 字/分",
                size,
                bold,
                ink: 0xffffff,
                align: DT_CENTER,
            };
            caption.draw(&mut pixels, stride, rect);
            let mut levels = BTreeSet::new();
            for (i, &p) in pixels.iter().enumerate() {
                let [b, g, r, a] = p.to_le_bytes();
                assert_eq!([r, g, b], [a; 3]);
                if a > 0 {
                    assert!(rect.contains(i as i32 % stride, i as i32 / stride));
                    levels.insert(a);
                }
            }
            assert!(levels.len() > 16, "dpi {dpi}, bold {bold}");
            let mut clipped = vec![0x55112233; 240];
            caption.draw(&mut clipped, 20, Rect::new(-9, -3, 28, 17));
            for row in clipped.chunks_exact(20) {
                assert_eq!(row[19], 0x55112233);
            }
        }
    }
}

#[test]
fn bounded_cache_and_memory_dc_fallback() {
    let fallback = fallback("Clear 123", 16, false).unwrap().trim().unwrap();
    assert!(fallback.alpha.iter().any(|&a| a > 0 && a < 255));
    for n in 0..90 {
        let text = format!("第 {n} 行");
        let first = mask(&text, 35, false).unwrap();
        assert!(Rc::ptr_eq(&first, &mask(&text, 35, false).unwrap()));
    }
    CACHE.with_borrow(|items| {
        assert!(items.len() <= 64);
        assert!(items.iter().map(|e| e.mask.alpha.capacity()).sum::<usize>() <= 512 * 1024);
    });
}
