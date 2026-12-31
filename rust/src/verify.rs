//! Verify ambiguous full-width OCR glyphs against independent native renders.
//! The bitmap supplies an error signal; no screenshot pixels are used as glyphs.
use crate::{
    fitting::{han, median, wide},
    model::*,
    ocr::Lattice,
    pixels::*,
    raster::{glyph, nearest, phase_at},
};
use image::{Rgb, RgbImage};

fn residual_pen(
    area: Rect,
    text: &[char],
    f: &Fit,
    ref_img: &RgbImage,
    nominal: f64,
    i: usize,
    probes: &[char],
) -> Option<(char, f64)> {
    let pos = f.positions[i];
    let cell_width = glyph(&f.face, text[i], 0.).advance.round() as i32;
    let left = nearest(nominal);
    let cell = Rect::new(left + 1, area.y, cell_width - 2, area.h).intersect(area);
    if cell.w < 6 || cell.h < 4 {
        return None;
    }
    let reference = crop(ref_img, cell.shifted(-area.x, -area.y));
    let counts = reference.pixels().filter(|p| p.0 != f.background).count();
    if counts < 4 {
        return None;
    }
    let mut best = (text[i], pos);
    let mut err = u64::MAX;
    let mut initial = u64::MAX;
    let mut mask = RgbImage::new(cell.w as _, cell.h as _);
    for ch in
        std::iter::once(text[i]).chain(probes.iter().copied().filter(|&c| c != text[i] && han(c)))
    {
        let mut seen = Vec::new();
        for offset in [
            pos,
            nominal,
            nominal - 0.25,
            nominal + 0.25,
            nominal - 0.5,
            nominal + 0.5,
        ] {
            let (x, phase) = phase_at(offset, f.face.subpixel());
            if seen.contains(&(x, phase)) {
                continue;
            }
            seen.push((x, phase));
            let g = glyph(&f.face, ch, phase);
            if !g.present || g.w() == 0 || g.h() == 0 || (g.advance - cell_width as f64).abs() > 1.
            {
                continue;
            }
            mask.as_mut().fill(0);
            place(&mut mask, &g, x - cell.x, f.baseline - cell.y);
            let mut score = 0u64;
            for (u, v) in mask.pixels().zip(reference.pixels()) {
                for c in 0..3 {
                    score += u64::from(f.lut[u[c] as usize][c].abs_diff(v[c]))
                }
                if score > err {
                    break;
                }
            }
            if ch == text[i] {
                initial = initial.min(score)
            }
            if score < err {
                err = score;
                best = (ch, x as f64 + phase)
            }
            if err == 0 {
                break;
            }
        }
        if err == 0 {
            break;
        }
    }
    // Demand an unambiguous ink improvement. In particular do not reinterpret
    // a marker, a change of typeface, or arbitrary background as a new letter.
    (best.0 != text[i] && err <= counts as u64 * 5 && err + 60 < initial && err * 6 < initial)
        .then_some(best)
}

pub(crate) fn correct(
    line: &mut Line,
    ocr: &Lattice,
    area: Rect,
    old: &RgbImage,
    base: &RgbImage,
    proof: &mut RgbImage,
) {
    let f = &line.fit;
    if f.exact >= 0.99999 || f.error < 0.18 || !f.runs.is_empty() || f.blend.is_some() || f.shaped {
        return;
    }
    let mut chars: Vec<_> = line.text().chars().collect();
    let n = chars.len();
    if n < 2 || n != f.positions.len() || !chars.iter().copied().all(wide) {
        return;
    }
    let step = glyph(&f.face, chars[0], 0.).advance + f.tracking;
    if !(7.0..=128.).contains(&step) {
        return;
    }
    let x0 = median(
        f.positions
            .iter()
            .enumerate()
            .map(|(i, x)| x - step * i as f64)
            .collect(),
    );
    let mut pens = f.positions.clone();
    let mut changed = false;
    for i in 0..n {
        if !han(chars[i]) {
            continue;
        }
        let probes = crate::ocr::choices(ocr, i, n);
        if let Some((ch, x)) = residual_pen(area, &chars, f, old, x0 + i as f64 * step, i, &probes)
        {
            changed = true;
            chars[i] = ch;
            pens[i] = x;
        }
    }
    if !changed {
        return;
    }
    let sp = f.subpixel || pens.iter().any(|x| x.fract() != 0.);
    let (raw, overs) = draw_mask(
        area,
        &f.face,
        &chars,
        &pens,
        f.baseline,
        sp,
        f.face.subpixel(),
        false,
    );
    let mut clean = RgbImage::from_pixel(area.w as _, area.h as _, Rgb(line.bg));
    for ((a, b), out) in old.pixels().zip(base.pixels()).zip(clean.pixels_mut()) {
        if a != b {
            *out = *a;
        }
    }
    let lut = learn_lut(&raw, &clean, line.bg, line.fg);
    let mut drawn = base.clone();
    paint(&mut drawn, &raw, &lut, None, &overs);
    let (exact, sim, mae, _) = pixel_scores_image(&drawn, old, base);
    if exact > f.exact && mae < f.error {
        *proof = drawn;
        let f = &mut line.fit;
        f.positions = pens;
        f.x = f.positions[0];
        f.advance = f.positions[n - 1] + glyph(&f.face, chars[n - 1], 0.).advance - f.x;
        f.lut = lut;
        f.foreground = lut[255];
        f.subpixel = sp;
        f.exact = exact;
        f.similarity = sim;
        f.error = mae;
        line.reading.text = chars.iter().collect();
    }
}
