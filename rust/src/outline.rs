//! Browser-style synthetic bold for faces with no native heavy cut.
//!
//! Uses the signed SkiaSharp 4.159.0 C library only for vector paths and A8
//! scan conversion. Input consists of one font name, scalar and glyph size.
//! No WebView or browser process is involved. Native DLL origin and licenses
//! are recorded under runtime/. The LCD sampling geometry follows Skia's
//! 4x horizontal path rasterizer (src/core/SkScalerContext.cpp).
use crate::model::Face;
use crate::raster::Glyph;
use image::RgbImage;
use libloading::Library;
use std::{ffi::c_void, path::Path, sync::OnceLock};
mod sink;

type P = *mut c_void;
type Destroy = unsafe extern "C" fn(P);
struct Object(P, Destroy);
impl Object {
    fn wrap(ptr: P, drop: Destroy) -> Option<Self> {
        (!ptr.is_null()).then_some(Self(ptr, drop))
    }
}
impl Drop for Object {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { (self.1)(self.0) }
        }
    }
}
#[repr(C)]
struct Info {
    space: P,
    width: i32,
    height: i32,
    color: i32,
    alpha: i32,
}

macro_rules! api{
  ($($field:ident: ($($p:ty),*) -> $ret:ty),* $(,)?)=>{
    struct Api{$($field:unsafe extern "C" fn($($p),*)->$ret,)* _lib:Library}
    impl Api{
        fn new()->Option<Self>{
            let exe=std::env::current_exe().ok()?;
            let dir=exe.parent()?;
            let root=Path::new(env!("CARGO_MANIFEST_DIR"));
            let path=if dir.starts_with(root.join("target")){
                root.join("runtime/libSkiaSharp.dll")
            }else{dir.join("libSkiaSharp.dll")};
            // SAFETY: absolute package-local path. Symbols and types are
            // pinned to the packaged x64 C ABI. The module owns all symbols.
            unsafe{
                let lib=Library::new(path).ok()?;
                Some(Self{
                    $($field:*lib.get(concat!("sk_",stringify!($field),"\0").as_bytes()).ok()?,)*
                    _lib:lib
                })
            }
        }
    }
  };
}
api! {
 path_delete:(P)->(),
 pathbuilder_move_to:(P,f32,f32)->(),pathbuilder_line_to:(P,f32,f32)->(),
 pathbuilder_quad_to:(P,f32,f32,f32,f32)->(),
 pathbuilder_cubic_to:(P,f32,f32,f32,f32,f32,f32)->(),pathbuilder_close:(P)->(),
 path_transform:(P,*const f32)->(),
 pathbuilder_new:()->P,pathbuilder_detach_path:(P)->P,pathbuilder_delete:(P)->(),
 paint_new:()->P,paint_delete:(P)->(),paint_set_antialias:(P,bool)->(),
 paint_set_stroke_width:(P,f32)->(),paint_set_style:(P,i32)->(),
 paint_get_fill_path:(P,P,P,P,*const f32)->bool,
 surface_new_raster_direct:(*const Info,*mut u8,usize,P,P,P)->P,
 surface_get_canvas:(P)->P,surface_unref:(P)->(),
 canvas_scale:(P,f32,f32)->(),canvas_translate:(P,f32,f32)->(),
 canvas_draw_path:(P,P,P)->(),
}

struct Font {
    brush: Object,
    stroke: Object,
    native: windows::Win32::Graphics::DirectWrite::IDWriteFontFace,
    scale: f32,
    em: f32,
    grayscale: bool,
}
impl Font {
    fn new(api: &Api, f: &Face) -> Option<Self> {
        // SAFETY: every returned owned resource is checked before use. The
        // regular typeface is retained for the lifetime of its scaled font.
        unsafe {
            let brush = Object::wrap((api.paint_new)(), api.paint_delete)?;
            (api.paint_set_antialias)(brush.0, true);
            let stroke = Object::wrap((api.paint_new)(), api.paint_delete)?;
            (api.paint_set_style)(stroke.0, 2);
            // The browser computes stroke width in CSS pixels before device
            // scaling. Mode encodes the inferred nominal em in quarter pixels.
            let grayscale = (636..=744).contains(&f.mode);
            let css = (f.mode - if grayscale { 600 } else { 400 }) as f64 / 4.;
            let native = raster::outline_face(&f.family)?;
            let scale = f.size / css;
            let width = (f.size / scale) * (1. / 24. - (css - 9.) / 2592.);
            (api.paint_set_stroke_width)(stroke.0, width as f32);
            Some(Self {
                brush,
                stroke,
                native,
                scale: scale as f32,
                em: f.size as f32,
                grayscale,
            })
        }
    }
    fn mask(&self, api: &Api, code: u32, em: f64, phase: f64, stretch: f32) -> Option<Glyph> {
        if code > 0x10ffff || !(4.0..=240.).contains(&em) {
            return None;
        }
        let em = em.ceil() as i32;
        let extent = em.max((em as f32 * stretch).ceil() as i32);
        let pad = extent / 3 + 4;
        let baseline = pad + em;
        let side = extent * 2 + 10;
        let stride = side as usize * 4;
        let mut bitmap = vec![0u8; stride * side as usize];
        let null = std::ptr::null_mut();
        let info = Info {
            space: null,
            width: stride as i32,
            height: side,
            color: 1,
            alpha: 2,
        };
        let matrix = [1f32, 0., 0., 0., 1., 0., 0., 0., 1.];
        // SAFETY: the A8 surface borrows exactly stride*height initialized
        // bytes and cannot outlive bitmap. Canvas is a borrowed surface member.
        unsafe {
            let path = sink::path(
                api,
                &self.native,
                code,
                self.em,
                phase as f32 / stretch,
                self.scale,
            )?;
            let builder = Object::wrap((api.pathbuilder_new)(), api.pathbuilder_delete)?;
            if !(api.paint_get_fill_path)(self.stroke.0, path.0, builder.0, null, matrix.as_ptr()) {
                return None;
            }
            let filled = Object::wrap((api.pathbuilder_detach_path)(builder.0), api.path_delete)?;
            if self.scale != 1. || stretch != 1. {
                let scale = [self.scale * stretch, 0., 0., 0., self.scale, 0., 0., 0., 1.];
                (api.path_transform)(filled.0, scale.as_ptr());
            }
            let surface = Object::wrap(
                (api.surface_new_raster_direct)(
                    &info,
                    bitmap.as_mut_ptr(),
                    stride,
                    null,
                    null,
                    null,
                ),
                api.surface_unref,
            )?;
            let canvas = (api.surface_get_canvas)(surface.0);
            if canvas.is_null() {
                return None;
            }
            (api.canvas_scale)(canvas, 4., 1.);
            (api.canvas_translate)(canvas, pad as f32, baseline as f32);
            (api.canvas_draw_path)(canvas, filled.0, self.brush.0);
        }
        let (mut top, mut left, mut right, mut bottom) = (side, side, 0, 0);
        let mut image = RgbImage::new(side as _, side as _);
        for (y, row) in bitmap.chunks_exact(stride).enumerate() {
            for (i, taps) in row.windows(12).step_by(4).enumerate() {
                if taps.iter().all(|&a| a == 0) {
                    continue;
                }
                let x = i as i32 + 1;
                let sample = |reverse: bool| {
                    let mut sum = 0u32;
                    // Discrete Gaussian filter, 4 samples/pixel, center at 1/6.
                    for (k, c) in [3, 11, 28, 51, 64, 57, 36, 16, 5, 1].iter().enumerate() {
                        sum += *c * u32::from(taps[if reverse { 11 - k } else { k }])
                    }
                    (sum >> 8).min(255) as u8
                };
                let green = [0u32, 2, 8, 22, 43, 61]
                    .iter()
                    .enumerate()
                    .map(|(k, c)| *c * (u32::from(taps[k]) + u32::from(taps[11 - k])))
                    .sum::<u32>();
                let mut rgb = [sample(false), (green >> 8).min(255) as u8, sample(true)];
                // Transparent surfaces collapse the reconstructed three
                // samples before gamma adjustment and layer composition.
                if self.grayscale {
                    let coverage = (rgb.iter().copied().map(u16::from).sum::<u16>() / 3) as u8;
                    rgb.fill(coverage);
                }
                if rgb != [0; 3] {
                    image.put_pixel(x as _, y as _, image::Rgb(rgb));
                    left = left.min(x);
                    right = right.max(x + 1);
                    top = top.min(y as i32);
                    bottom = y as i32 + 1;
                }
            }
        }
        if right <= left {
            return None;
        }
        let mask = image::imageops::crop_imm(
            &image,
            left as _,
            top as _,
            (right - left) as _,
            (bottom - top) as _,
        )
        .to_image();
        Some(Glyph {
            mask,
            advance: 0.,
            left: left - pad,
            top: top - baseline,
            present: true,
        })
    }
}

fn api() -> Option<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(Api::new).as_ref()
}
#[cfg(test)]
pub fn glyph(f: &Face, code: u32, phase: f64) -> Option<Glyph> {
    glyph_at_width(f, code, phase, 1.)
}
pub(crate) fn glyph_at_width(f: &Face, code: u32, phase: f64, stretch: f32) -> Option<Glyph> {
    thread_local! {static CURRENT:std::cell::RefCell<Option<(Face,Font,u64)>>=const{std::cell::RefCell::new(None)};}
    let api = api()?;
    let generation = crate::font_index::generation();
    CURRENT.with(|font| {
        let mut entry = font.borrow_mut();
        if entry
            .as_ref()
            .is_none_or(|(face, _, version)| face != f || *version != generation)
        {
            *entry = Some((f.clone(), Font::new(api, f)?, generation))
        }
        entry.as_ref()?.1.mask(api, code, f.size, phase, stretch)
    })
}

use crate::{
    fitting::{Signal, han, wide},
    model::{Fit, Line},
    pixels::{learn_lut, paint, pixel_scores, row_overlaps},
    raster,
};
use image::Rgb;

// Estimate physical em from line width and outer bearings. Only consider a
// synthetic cut when the DirectWrite proof has a substantial shape error.
pub(crate) fn recover(line: &mut Line, src: &RgbImage, text: &[char]) {
    let incumbent = &line.fit;
    if incumbent.exact >= 0.965
        || incumbent.error < 3.5
        || text.len() < 2
        || text.len() > 100
        || !text.iter().all(|&ch| wide(ch))
        || line.ink.h < 7
        || line.ink.h > 90
        || api().is_none()
    {
        return;
    }
    let discount = if text.last().is_some_and(|c| "。？！、：；，".contains(*c)) {
        0.55
    } else {
        0.
    };
    let width = line.ink.w as f64 / (text.len() as f64 - discount);
    let nearest = width.round();
    if !(8.0..=88.).contains(&width) {
        return;
    }
    let mut names = vec![incumbent.face.family.as_str()];
    let catalog = raster::families();
    for (family, localized) in catalog.iter() {
        if (family != localized
            || matches!(
                family.as_str(),
                "MiSans" | "Microsoft JhengHei" | "Microsoft YaHei UI"
            ))
            && !names.contains(&family.as_str())
        {
            names.push(family);
        }
    }
    let area = line.ink.pad(5, 4);
    let mut reference = RgbImage::from_pixel(area.w as _, area.h as _, Rgb(line.bg));
    for (x, y, p) in line.erase.enumerate_pixels() {
        if p[0] != 0 {
            reference.put_pixel(
                x + 5,
                y + 4,
                *src.get_pixel(x + line.ink.x as u32, y + line.ink.y as u32),
            );
        }
    }
    let stroke_mode = if crate::inline::lcd_edges(&reference) {
        400
    } else {
        600
    };
    let intensity = |p: &Rgb<u8>| {
        (0..3)
            .map(|i| p[i].abs_diff(line.bg[i]) as f32)
            .sum::<f32>()
    };
    let signal = Signal::new(area.w as usize, reference.pixels().map(intensity).collect());
    let ids: Vec<_> = text
        .iter()
        .enumerate()
        .filter(|(_, ch)| han(**ch))
        .map(|(i, _)| i)
        .collect();
    if ids.len() < 2 {
        return;
    }
    let anchors = [ids[0], *ids.last().unwrap()];
    // Search by matching both ends. Test only the best candidates with the
    // more expensive full-line optimizations below.
    let mut bets = vec![];
    let mut sizes = vec![
        nearest,
        incumbent.face.size.round(),
        nearest - 1.,
        nearest + 1.,
    ];
    sizes.sort_by(f64::total_cmp);
    sizes.dedup();
    let locate = |i: usize, face: &Face, phase: f64| -> (f64, f64, i32) {
        let g = raster::glyph(face, text[i], phase);
        if !g.present || g.w() == 0 {
            return (0., 0., 0);
        }
        let tpl: Vec<_> = g
            .mask
            .pixels()
            .map(|p| p.0.iter().map(|&v| v as f32).sum())
            .collect();
        let left = 5. + (i as f64) * width + g.left as f64;
        let start = (left - width * 0.45).max(0.) as usize;
        let end = (left + width * 0.45 + g.w() as f64)
            .ceil()
            .min(area.w as f64) as usize;
        let (score, x, y) =
            signal.correlate(&tpl, g.w() as usize, (start, 0, end, area.h as usize));
        (
            score,
            (x - g.left + area.x) as f64 + phase,
            y - g.top + area.y,
        )
    };
    for family in names {
        for &size in &sizes {
            if (size - width).abs() > 1.7 {
                continue;
            }
            let face = Face::new(family, size, 700, 464);
            let mut found = [(0., 0., 0); 2];
            for (n, &i) in anchors.iter().enumerate() {
                for phase in [0., 0.5, 0.25, 0.75] {
                    let hit = locate(i, &face, phase);
                    if hit.0 > found[n].0 {
                        found[n] = hit
                    }
                }
                if found[n].0 < 0.91 {
                    break;
                }
            }
            let q = (found[0].0 + found[1].0) * 0.5;
            if q > 0.92 && found[0].2 == found[1].2 {
                let step = (found[1].1 - found[0].1) / (anchors[1] - anchors[0]) as f64;
                bets.push((q, face, found[0].1, found[0].2, step));
            }
        }
    }
    bets.sort_by(|a, b| b.0.total_cmp(&a.0));
    if incumbent.positions.len() == text.len() {
        let end = anchors[1];
        let pitch = (incumbent.positions[end] - incumbent.positions[anchors[0]])
            / (end - anchors[0]) as f64;
        if (pitch - width).abs() < 0.6 && (pitch - incumbent.face.size).abs() < 0.7 {
            let seed = Face::new(
                &incumbent.face.family,
                incumbent.face.size.round(),
                700,
                464,
            );
            if !bets.iter().take(3).any(|(_, f, x, y, s)| {
                *f == seed
                    && (*x - incumbent.positions[anchors[0]]).abs() < 0.01
                    && *y == incumbent.baseline
                    && (*s - pitch).abs() < 0.005
            }) {
                bets.insert(
                    0,
                    (
                        incumbent.quality,
                        seed,
                        incumbent.positions[anchors[0]],
                        incumbent.baseline,
                        pitch,
                    ),
                );
            }
        }
    }
    let mut best = None;
    let mut error = incumbent.error.min(12.);
    for (q, mut face, first, baseline, pitch) in bets.into_iter().take(3) {
        let mut scales = vec![
            pitch,
            face.size,
            (pitch * 16.).round() / 16.,
            (pitch * 10.).round() / 10.,
        ];
        scales.sort_by(f64::total_cmp);
        scales.dedup();
        for em in scales {
            if (em - pitch).abs() > 0.16 {
                continue;
            }
            let start = first - anchors[0] as f64 * em;
            let positions: Vec<_> = (0..text.len())
                .map(|i| ((start + em * i as f64) * 4.).round() / 4.)
                .collect();
            if (positions[anchors[1]] - first - (anchors[1] - anchors[0]) as f64 * pitch).abs()
                > 0.25
            {
                continue;
            }
            face.size = em;
            let mut css: Vec<i32> = (9..=36)
                .filter(|&pt| (pt as f64) <= em * 1.4 && (pt as f64) >= em * 0.35)
                .collect();
            css.sort_by_key(|pt| (em - *pt as f64).abs() as i32);
            for pt in css {
                face.mode = stroke_mode + pt * 4;
                let (raw, over) = row_overlaps(area, &face, text, &positions, baseline, true);
                let mut clean = raw.clone();
                for o in &over {
                    clean.as_mut()[o.channel_index()] = 0
                }
                let lut = learn_lut(&clean, &reference, line.bg, line.fg);
                let mut canvas = RgbImage::from_pixel(area.w as _, area.h as _, Rgb(line.bg));
                paint(&mut canvas, &raw, &lut, None, &over);
                let (exact, similarity, loss, _) = pixel_scores(&canvas, &reference, line.bg);
                if loss < error && exact > incumbent.exact && exact > 0.55 {
                    error = loss;
                    best = Some(Fit {
                        face: face.clone(),
                        positions: positions.clone(),
                        baseline,
                        x: positions[0],
                        advance: em * text.len() as f64,
                        tracking: 0.,
                        subpixel: true,
                        lut,
                        background: line.bg,
                        foreground: lut[255],
                        exact,
                        similarity,
                        error,
                        quality: q,
                        ..Default::default()
                    });
                }
                if error < 0.00001 {
                    break;
                }
            }
        }
    }
    if let Some(best) = best {
        line.fit = best
    }
}
