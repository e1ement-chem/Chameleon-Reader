//! Cached DirectWrite and GDI rasterization in native Rust.
use crate::model::Face;
use image::RgbImage;
use std::{cell::RefCell, collections::HashMap, sync::Arc};

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Metric {
    advance: f32,
    present: i32,
}
#[path = "raster_native.rs"]
mod native;
mod variation;
pub(crate) use native::optical_range;
pub(crate) use native::supported_pages;
pub(crate) use native::{Catalog, catalog, outline_face, refresh_catalog, validate_font};
use native::{at_glyphs, at_shape_latin};
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
pub const DEFAULT_FONT: &str = "Microsoft YaHei";
pub fn has_strikes(face: &Face) -> bool {
    native::has_strikes(&wide(&face.family), face.weight)
}
pub(crate) fn gasp_flags(face: &Face) -> Option<u16> {
    native::gasp_flags(&wide(&face.family), face.weight, face.size.round() as u16)
}
/// A pair in an otherwise unshaped BMP punctuation run can still have
/// an explicit horizontal kerning value in the selected typeface.
pub(crate) fn pair_adjustment(face: &Face, a: char, b: char) -> Option<f64> {
    if face.gdi() || a.len_utf16() != 1 || b.len_utf16() != 1 {
        return None;
    }
    let family = wide(&face.family);
    let ids = native::nominal_ids(&family, face.weight, &[a, b])?;
    native::glyph_adjustments(&family, face.weight, face.size, &ids)?
        .first()
        .copied()
}

pub(crate) fn nominal_ids(family: &str, weight: i32, chars: &[char]) -> Option<Vec<u16>> {
    native::nominal_ids(&wide(family), weight, chars)
}
pub const MODES: &[(i32, &str)] = &[
    (112, "DW Natural 合成灰度"),
    (113, "DW Symmetric 合成灰度"),
    (145, "DW Symmetric 自由合成灰度"),
    (12, "DW Natural RGB"),
    (13, "DW Symmetric RGB"),
    (45, "DW Symmetric RGB 自由"),
    (44, "DW Natural RGB 自由"),
    (20, "GDI ClearType"),
    (21, "GDI 灰度"),
    (22, "GDI 点阵"),
    (23, "GDI 深色"),
    (1, "DW 单色"),
    (2, "DW Classic"),
    (3, "DW GDI Natural"),
    (4, "DW Natural"),
    (5, "DW Symmetric"),
    (10, "DW Classic RGB"),
    (11, "DW GDI Natural RGB"),
    (36, "DW Natural 自由"),
    (37, "DW Symmetric 自由"),
];

pub fn families() -> Arc<Vec<(String, String)>> {
    catalog().names.clone()
}
pub fn localized(name: &str) -> String {
    if let Some((base, size)) = crate::font_index::optical_selection(name) {
        return format!("{} · 光学字号 {size}", localized(base));
    }
    let title = families()
        .iter()
        .find(|(e, _)| e == name)
        .map_or_else(|| name.to_owned(), |(_, z)| z.clone());
    if title.contains("(本地)") && crate::font_index::is_bundled(name) {
        title.replace("(本地)", "(内置)")
    } else {
        title
    }
}
pub fn nearest(x: f64) -> i32 {
    (x + 0.5).floor() as i32
}
pub fn phase_at(x: f64, sp: bool) -> (i32, f64) {
    if !sp {
        return (nearest(x), 0.);
    }
    let q = nearest(8. * x);
    (q.div_euclid(8), q.rem_euclid(8) as f64 / 8.)
}
#[derive(Clone, Default, Debug)]
pub struct Glyph {
    pub mask: RgbImage,
    pub left: i32,
    pub top: i32,
    pub advance: f64,
    pub present: bool,
}
impl Glyph {
    pub fn w(&self) -> i32 {
        self.mask.width() as _
    }
    pub fn h(&self) -> i32 {
        self.mask.height() as _
    }
}

fn rasterize(f: &Face, chars: &[u32], phase: f64) -> Vec<Glyph> {
    rasterize_at_width(f, chars, phase, 1.)
}

fn rasterize_at_width(f: &Face, chars: &[u32], phase: f64, stretch: f32) -> Vec<Glyph> {
    if chars.is_empty() {
        return vec![];
    }
    if f.outlined() {
        let plain = Face::new(&f.family, f.size, 400, 13);
        let mut result = rasterize_at_width(&plain, chars, phase, stretch);
        if f.weight >= 600 {
            for (&code, g) in chars.iter().zip(result.iter_mut()) {
                if g.present
                    && g.w() > 0
                    && let Some(mut stroke) =
                        crate::outline::glyph_at_width(f, code, phase, stretch)
                {
                    stroke.advance = g.advance;
                    *g = stroke;
                }
            }
        }
        return result;
    }
    let s = f.size.ceil().clamp(1., 256.) as i32;
    let extent = s.max((s as f32 * stretch).ceil() as i32);
    let side = 2 * extent + 10;
    let pad = extent / 3 + 4;
    let baseline = s + pad;
    let size = (side * side * 3) as usize;
    if chars.len() * size > 16_777_216 || chars.len() > 1000 {
        return chars
            .chunks((16_777_216 / size).min(1000))
            .flat_map(|piece| rasterize_at_width(f, piece, phase, stretch))
            .collect();
    }
    let mut data = vec![0u8; size * chars.len()];
    let mut metrics = vec![Metric::default(); chars.len()];
    let family = wide(&f.family);
    // SAFETY: family is NUL-terminated; each character owns a side² RGB tile
    // and one metric. No pointer escapes the call.
    let n = unsafe {
        at_glyphs(
            family.as_ptr(),
            f.weight,
            f.size as _,
            f.mode % 100,
            phase as _,
            stretch,
            chars.as_ptr(),
            chars.len() as _,
            side,
            pad,
            baseline,
            data.as_mut_ptr(),
            metrics.as_mut_ptr(),
        )
    };
    if n < 0 {
        return vec![Glyph::default(); chars.len()];
    }
    // Some compositors convert the three LCD samples to one coverage
    // before applying gamma and layer opacity. DWrite's grayscale rasterizer
    // samples a different grid, so selecting the right backend matters here.
    if matches!(f.mode, 112 | 113 | 145) {
        for pixel in data.chunks_exact_mut(3) {
            let intensity = ((pixel[0] as u16 + pixel[1] as u16 + pixel[2] as u16) / 3) as u8;
            pixel.fill(intensity);
        }
    }
    data.chunks_exact(size)
        .zip(metrics)
        .map(|(buf, m)| {
            let mut l = side;
            let mut r = 0;
            let mut t = side;
            let mut b = 0;
            for (y, row) in buf.chunks_exact((side * 3) as usize).enumerate() {
                if let Some(first) = row.iter().position(|&v| v != 0) {
                    let last = row.iter().rposition(|&v| v != 0).unwrap();
                    t = t.min(y as i32);
                    b = y as i32 + 1;
                    l = l.min((first / 3) as i32);
                    r = r.max((last / 3) as i32 + 1);
                }
            }
            if r == 0 {
                l = 0;
                t = 0;
            }
            let mut pixels = Vec::with_capacity(((r - l) * (b - t) * 3) as usize);
            for y in t..b {
                pixels.extend_from_slice(
                    &buf[((y * side + l) * 3) as usize..((y * side + r) * 3) as usize],
                );
            }
            Glyph {
                mask: RgbImage::from_raw((r - l) as _, (b - t) as _, pixels).unwrap(),
                left: l - pad,
                top: t - baseline,
                advance: m.advance as f64,
                present: m.present != 0,
            }
        })
        .collect()
}

pub fn glyphs(face: &Face, chars: &[char], phase: f64) -> Vec<Glyph> {
    rasterize(
        face,
        &chars.iter().map(|&c| c as u32).collect::<Vec<_>>(),
        phase,
    )
}
#[derive(Hash, PartialEq, Eq)]
struct Key(String, u64, i32, i32, u32, u64, u64, u32);
// Retain one recent generation while filling the next. A small UI glyph
// and a large high-DPI glyph should not have the same eviction cost.
const BANK_BYTES: usize = 2 * 1024 * 1024;
#[derive(Default)]
struct GlyphCache {
    recent: HashMap<Key, Arc<Glyph>>,
    older: HashMap<Key, Arc<Glyph>>,
    bytes: usize,
}
impl GlyphCache {
    fn get(&self, key: &Key) -> Option<Arc<Glyph>> {
        self.recent
            .get(key)
            .or_else(|| self.older.get(key))
            .cloned()
    }
    fn add(&mut self, key: Key, glyph: Arc<Glyph>) {
        let size = glyph.mask.as_raw().capacity()
            + key.0.capacity()
            + size_of::<Glyph>()
            + size_of::<Key>()
            + 64;
        if size > 40_000 {
            return;
        }
        if self.bytes + size > BANK_BYTES {
            self.older = std::mem::take(&mut self.recent);
            self.bytes = 0;
        }
        self.recent.insert(key, glyph);
        self.bytes += size;
    }
}
thread_local! {static CACHE:RefCell<GlyphCache>=RefCell::new(GlyphCache::default());}
pub fn release_search_buffers() {
    release_worker_glyphs();
    native::release_search_faces();
    crate::font_index::release_idle_buffers();
}
pub fn release_worker_glyphs() {
    CACHE.with(|cell| *cell.borrow_mut() = GlyphCache::default());
}
#[test]
fn large_glyphs_rotate_out_of_both_banks() {
    let mut cache = GlyphCache::default();
    let key = |n| Key("Test".into(), 0, 400, 0, n, 0, 0, 0);
    for n in 0..210 {
        cache.add(
            key(n),
            Arc::new(Glyph {
                mask: RgbImage::new(100, 100),
                ..Default::default()
            }),
        );
    }
    assert!(cache.get(&key(0)).is_none());
    assert!(cache.get(&key(208)).is_some());
    assert!(cache.recent.len() + cache.older.len() <= 2 * BANK_BYTES / 30_000);
}
pub fn glyph(face: &Face, c: char, phase: f64) -> Arc<Glyph> {
    cached(face, c as u32, phase)
}
pub fn cached(f: &Face, code: u32, phase: f64) -> Arc<Glyph> {
    at_width(f, code, phase, 1.)
}
/// Horizontal layout has already advanced the pen by this factor.
/// Only transform the ink here, keeping the nominal advance in the cache.
pub(crate) fn at_width(f: &Face, code: u32, phase: f64, stretch: f32) -> Arc<Glyph> {
    let stretch = if stretch.is_finite() {
        stretch.clamp(0.25, 3.)
    } else {
        1.
    };
    CACHE.with(|cell| {
        let key = Key(
            f.family.clone(),
            f.size.to_bits(),
            f.weight,
            f.mode,
            code,
            phase.to_bits(),
            crate::font_index::generation(),
            stretch.to_bits(),
        );
        if let Some(hit) = cell.borrow().get(&key) {
            return hit;
        }
        let out = Arc::new(uncached(f, code, phase, stretch));
        cell.borrow_mut().add(key, out.clone());
        out
    })
}
/// Oversampled coverage is transient. Only cache its reduced glyph.
pub(crate) fn uncached(f: &Face, code: u32, phase: f64, stretch: f32) -> Glyph {
    // GDI cannot address process-private or variable faces. An explicit
    // family edit on an Office line should still display the chosen font.
    let local;
    let f = if f.gdi() && native::needs_directwrite(&f.family) {
        local = Face {
            mode: match f.mode {
                21 => 4,
                22 => 1,
                23 => 13,
                _ => 12,
            },
            ..f.clone()
        };
        &local
    } else {
        f
    };
    let mut out = rasterize_at_width(f, &[code], phase, stretch).remove(0);
    if !out.present && code <= 0x10ffff {
        let exact = crate::font_index::available_family(&f.family);
        let chosen = exact.or_else(|| crate::font_index::metric_alternative(&f.family));
        for family in chosen.as_deref().into_iter().chain([
            DEFAULT_FONT,
            "Noto Sans SC",
            "Noto Sans SC (本地)",
            "SimSun",
            "Noto Serif SC",
            "Noto Serif SC (内置)",
            "SimSun-ExtB",
            "Segoe UI Symbol",
            "Segoe UI Emoji",
        ]) {
            if family != f.family && families().iter().any(|(name, _)| name == family) {
                let mode = if f.gdi() && native::needs_directwrite(family) {
                    12
                } else {
                    f.mode
                };
                let g = rasterize_at_width(
                    &Face::new(family, f.size, f.weight, mode),
                    &[code],
                    phase,
                    stretch,
                )
                .remove(0);
                if g.present {
                    out = g;
                    break;
                }
            }
        }
        if !out.present {
            out = rasterize(
                &Face::new(DEFAULT_FONT, f.size, f.weight, 20),
                &[code],
                phase,
            )
            .remove(0)
        }
    }
    out
}
/// Native glyph ids and kerning-adjusted advances. Zero ids continue the previous cluster.
pub fn shape_word(f: &Face, chars: &[char]) -> Option<Vec<(u16, f64)>> {
    let n = chars.len();
    if f.gdi() || !(1..=4096).contains(&n) || !chars.iter().all(char::is_ascii) {
        return None;
    }
    let family = wide(&f.family);
    let word: Vec<u16> = chars.iter().map(|&c| c as u16).collect();
    let mut ids = vec![0u16; n];
    let mut widths = vec![0f32; n];
    // SAFETY: the UTF-16 run and both writable outputs have n elements.
    let count = unsafe {
        at_shape_latin(
            family.as_ptr(),
            f.weight,
            f.size as _,
            word.as_ptr(),
            n as _,
            ids.as_mut_ptr(),
            widths.as_mut_ptr(),
        )
    };
    (count > 0).then(|| {
        ids.into_iter()
            .zip(widths.into_iter().map(f64::from))
            .collect()
    })
}
pub(crate) fn operator_byte(c: u8) -> bool {
    b"!=<>~+-*/|&#^.:?%".contains(&c)
}

/// Adjacent ASCII operators may select contextual alternates in code fonts.
pub fn operator_pairs(chars: &[char]) -> bool {
    chars
        .windows(2)
        .any(|pair| pair.iter().all(|&c| c.is_ascii() && operator_byte(c as u8)))
}

pub fn ligatures(f: &Face, chars: &[char]) -> Vec<Option<u32>> {
    let mut clusters = vec![None; chars.len()];
    if f.gdi() {
        return clusters;
    }
    // Include ASCII context around an operator pair so the text analyser
    // can select the script and the OpenType contextual alternatives.
    let code = operator_pairs(chars);
    let in_run = |c: char| c.is_ascii_alphabetic() || code && c.is_ascii() && !c.is_ascii_control();
    let mut start = 0;
    while start < chars.len() {
        if !in_run(chars[start]) {
            start += 1;
            continue;
        }
        let mut j = start + 1;
        while j < chars.len() && in_run(chars[j]) {
            j += 1;
        }
        let n = j - start;
        if n > 1
            && let Some(ids) = shape_word(f, &chars[start..j])
        {
            // Contextual alternates (e.g. a shorter f next to another
            // ascender) can change the glyph without changing text length.
            let plain = native::nominal_ids(&wide(&f.family), f.weight, &chars[start..j]);
            for k in 0..n {
                if ids[k].0 == 0 {
                    clusters[start + k] = Some(0);
                } else if ids.get(k + 1).is_some_and(|g| g.0 == 0)
                    || plain.as_ref().is_some_and(|v| v[k] != ids[k].0)
                {
                    clusters[start + k] = Some(0x110000 + ids[k].0 as u32);
                }
            }
        }
        start = j;
    }
    clusters
}

/// Optional ink offsets in fixed-width Latin runs. These values move the
/// glyph within its cell without affecting the layout of subsequent cells.
pub fn mono_offsets(face: &Face, chars: &[char]) -> Option<Vec<f64>> {
    if !face.subpixel()
        || !(2..=4096).contains(&chars.len())
        || !chars.iter().all(char::is_ascii)
        || !crate::font_index::is_mono(&face.family)
    {
        return None;
    }
    let units = chars.iter().map(|&c| c as u16).collect::<Vec<_>>();
    let mut ids = vec![0; chars.len()];
    let mut widths = vec![0.; chars.len()];
    native::shape_latin(
        &wide(&face.family),
        face.weight,
        face.size as _,
        &units,
        &mut ids,
        &mut widths,
        true,
    )?
    .1
}

/// Match the browser's Latin ink positions, including legacy kerning. Apply
/// the pair correction at the next glyph's origin. Don't add it twice when
/// the shaper has already applied OpenType GPOS.
pub fn browser_advances(face: &Face, chars: &[char]) -> Option<Vec<f64>> {
    let seq = shape_word(face, chars)?;
    Some(kerned(face, chars, seq))
}

pub fn separate_advances(face: &Face, chars: &[char]) -> Option<Vec<f64>> {
    if face.gdi() || !(1..=4096).contains(&chars.len()) || !chars.iter().all(char::is_ascii) {
        return None;
    }
    let word: Vec<u16> = chars.iter().map(|&c| c as u16).collect();
    let mut ids = vec![0u16; chars.len()];
    let mut widths = vec![0f32; chars.len()];
    native::shape_latin(
        &wide(&face.family),
        face.weight,
        face.size as _,
        &word,
        &mut ids,
        &mut widths,
        false,
    )?;
    Some(kerned(
        face,
        chars,
        ids.into_iter()
            .zip(widths.into_iter().map(f64::from))
            .collect(),
    ))
}
fn kerned(face: &Face, chars: &[char], seq: Vec<(u16, f64)>) -> Vec<f64> {
    let mut widths: Vec<_> = seq.iter().map(|g| g.1).collect();
    if seq.iter().any(|&(id, _)| id == 0) {
        return widths;
    }
    // The browser accumulates fixed-cell advances in 16.16 coordinates.
    // Preserve that precision before snapping each absolute screen pen.
    if face.subpixel()
        && !widths.is_empty()
        && widths.iter().all(|&w| w == widths[0])
        && crate::font_index::is_mono(&face.family)
    {
        let step = (widths[0] * 65536.).trunc() / 65536.;
        widths.fill(step);
        return widths;
    }
    let ids: Vec<_> = seq.iter().map(|g| g.0).collect();
    if let Some(advances) = variation::advances(face, chars, &ids, &widths) {
        return advances;
    }
    if let Some(steps) =
        native::glyph_adjustments(&wide(&face.family), face.weight, face.size, &ids)
        && chars
            .iter()
            .zip(&widths)
            .all(|(&ch, &w)| (glyph(face, ch, 0.).advance - w).abs() < 0.001)
    {
        // A font with working OpenType positioning may leave every pair in
        // this line unchanged. Do not then apply an unrelated legacy kern
        // table. Check a common control pair through the same shaper.
        if let Some(control) = shape_word(face, &['A', 'V'])
            && (control[0].1 - glyph(face, 'A', 0.).advance).abs() > 0.001
        {
            return widths;
        }
        for (i, &k) in steps.iter().take(chars.len().saturating_sub(1)).enumerate() {
            widths[i] += k;
        }
    }
    widths
}
