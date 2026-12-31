//! A row of tabular digits can fit more than one combination of hinted
//! advance and letter spacing. Recover plausible shared screen scales from
//! all the observed pen origins before reflowing arbitrary new letters.
pub(crate) mod cjk;
mod original;
use crate::{
    fitting::median,
    model::Fit,
    raster::{self, glyph},
};
pub use original::{SpacingEstimate, estimate, estimate_latin};

const ZOOMS: &[f64] = &[
    1., 1.25, 1.5, 1.75, 2., 1.0625, 1.125, 1.375, 1.1875, 1.625, 1.875, 1.1, 1.2, 0.9, 0.8,
];

pub(crate) fn refine(f: &mut Fit, text: &[char]) {
    if text.len() < 5
        || text.len() > 160
        || !text.iter().all(char::is_ascii)
        || !f.face.subpixel()
        || !f.subpixel
        || f.positions.len() != text.len()
        || f.exact < 0.99
        || f.shaped
        || !f.runs.is_empty()
    {
        return;
    }
    // Exact integer placements without tracking have no missing parameter.
    if f.tracking.abs() < 1e-6
        && f.x.fract() == 0.
        && f.face.size.fract() == 0.
        && f.latin_ppem == 0
    {
        return;
    }
    let Some(widths) = raster::separate_advances(&f.face, text) else {
        return;
    };
    if widths.contains(&0.) {
        return;
    }
    let mut advance = 0.;
    let mut data = Vec::new();
    for (i, (&ch, w)) in text.iter().zip(widths).enumerate() {
        if !ch.is_whitespace() {
            data.push((i as f64, advance / f.face.size, f.positions[i]))
        }
        advance += w;
    }
    if data.len() < 5 {
        return;
    }
    let mut ranked = vec![];
    // Use the OS scale strictly to break ties between optically equivalent
    // placements. The window or the browser may have a different zoom.
    let display = unsafe { windows_sys::Win32::UI::HiDpi::GetDpiForSystem() } as f64 / 96.;
    for (j, &scale) in ZOOMS.iter().enumerate() {
        let em = (f.face.size / scale).round() * scale;
        let x = (f.positions[0] / scale).round() * scale;
        if (em - f.face.size).abs() > 0.75 || (x - f.positions[0]).abs() > 0.127 {
            continue;
        }
        let samples = data
            .iter()
            .filter(|(i, _, _)| *i > 0.)
            .map(|&(i, v, obs)| (obs - x - v * em) / i / scale)
            .collect();
        let est = (median(samples) * 20.).round() as i32;
        for step in (est - 2)..=(est + 2) {
            // Resolve the CSS distance on a 16.16 logical pixel grid first.
            // On long lines even its last fraction affects quarter-pixel ties.
            let tracking = (step as f64 * 65536. / 20.).round_ties_even() * scale / 65536.;
            if tracking.abs() > 2. {
                continue;
            }
            let mut error = 0.;
            let mut large = 0;
            for &(i, adv, y) in &data {
                let predicted = ((x + adv * em + i * tracking) * 4.).round() / 4.;
                let d = (predicted - y).abs();
                error += d.min(0.75);
                if d > 0.26 {
                    large += 1;
                }
            }
            let loss = error / data.len() as f64;
            if large > 0 || loss > 0.038 {
                continue;
            }
            // Prefer a simple scale and decimal tracking when raster evidence ties.
            let penalty = if (scale - display).abs() < 1e-5 {
                -0.002
            } else if j == 0 {
                0.
            } else if j < 5 {
                0.001
            } else {
                0.002
            };
            let cost = loss
                + penalty
                + if tracking == 0. {
                    0.
                } else if step % 2 == 0 {
                    0.001
                } else {
                    0.002
                };
            ranked.push((cost, em, x, tracking))
        }
    }
    ranked.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (_, em, x, tracking) in ranked {
        let mut face = f.face.clone();
        face.size = em;
        let same = text.iter().zip(&f.positions).all(|(&ch, &pos)| {
            if ch.is_whitespace() || em == f.face.size {
                return true;
            }
            let phase = raster::phase_at(pos, true).1;
            let new = glyph(&face, ch, phase);
            let old = glyph(&f.face, ch, phase);
            new.mask == old.mask && new.left == old.left && new.top == old.top
        });
        if !same {
            continue;
        }
        // Measured original glyph positions stay untouched, preserving exact
        // kerning. Only adjust scale, origin and pitch used for unseen letters.
        f.face = face;
        f.tracking = tracking;
        f.x = x;
        f.latin_ppem = 0;
        f.advance =
            f.positions.last().unwrap() + glyph(&f.face, *text.last().unwrap(), 0.).advance - x;
        return;
    }
    // Certain faces use integer design-pixel strikes before display scaling,
    // even when the visible glyphs themselves have antialiased edges.
    if !raster::has_strikes(&f.face) || f.latin_ppem != 0 {
        return;
    }
    for ppem in 7..=48u16 {
        let scale = f.face.size / ppem as f64;
        if !(0.75..=2.5).contains(&scale) {
            continue;
        }
        let Some(ws) = crate::fitting::hinted_separate(&f.face, text, ppem) else {
            continue;
        };
        let x = (f.x / scale).round() * scale;
        if (x - f.positions[0]).abs() > 0.126 {
            continue;
        }
        let mut pos = x;
        let mut residuals = Vec::new();
        for (i, (&ch, w)) in text.iter().zip(ws).enumerate() {
            if !ch.is_whitespace() && i > 0 {
                residuals.push((i as f64, pos, f.positions[i]));
            }
            pos += w;
        }
        let est = (median(
            residuals
                .iter()
                .map(|&(i, p, obs)| (obs - p) / i / scale)
                .collect(),
        ) * 20.)
            .round();
        let tracking = (est * 65536. / 20.).round_ties_even() * scale / 65536.;
        if tracking.abs() > 1.5 {
            continue;
        }
        // The local fitter may put the cursor between grid points even
        // when the resulting bitmap is identical. Require the same actual
        // pixel origin AND the same cached glyph phase for every glyph.
        if residuals.iter().all(|&(i, p, obs)| {
            raster::phase_at((4. * (p + tracking * i)).round() / 4., true)
                == raster::phase_at(obs, true)
        }) {
            f.latin_ppem = ppem;
            f.tracking = tracking;
            f.x = x;
            f.advance = pos - x + tracking * (text.len() - 1) as f64;
            break;
        }
    }
}
