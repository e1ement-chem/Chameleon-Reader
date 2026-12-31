//! A single missing font can make the best local shape change at each
//! character. Retain the measured proof. Only use one replacement style
//! when the palette and the spacing support it independently.
use super::*;
use crate::fitting::han;
#[path = "coverage.rs"]
mod coverage;

/// A uniformly coloured line goes through the ordinary one-face fitter.
/// Complete absent coverage levels using the same physical model as inline
/// labels. Keep a change only if it also reproduces the measured proof.
fn complete_single(line: &mut Line, area: Rect, reference: &RgbImage, background: &RgbImage) {
    let chars: Vec<_> = line.text().chars().collect();
    let f = &mut line.fit;
    let (mask, overs) = row_overlaps(area, &f.face, &chars, &f.positions, f.baseline, f.subpixel);
    let mut calibrated = f.lut;
    super::composite::complete(&mask, reference, &mut calibrated);
    if calibrated == f.lut {
        return;
    }
    let mut after = background.clone();
    paint(&mut after, &mask, &calibrated, None, &overs);
    let (exact, similarity, error, _) = pixel_scores_image(&after, reference, background);
    if exact >= f.exact && error <= f.error {
        f.lut = calibrated;
        f.foreground = f.lut[255];
        f.exact = exact;
        f.similarity = similarity;
        f.error = error;
    }
}

pub(in crate::inline) fn refine(
    line: &mut Line,
    area: Rect,
    reference: &RgbImage,
    background: &RgbImage,
) {
    let f = &line.fit;
    if f.blend.is_some()
        || f.shaped
        || !matches!(f.face.mode, 112 | 113 | 145 | 636..=744)
        || background.pixels().any(|p| p.0 != line.bg)
    {
        return;
    }
    if f.exact >= 0.985 && f.runs.is_empty() && !f.positions.is_empty() {
        complete_single(line, area, reference, background);
        return;
    }
    if f.face.outlined()
        || f.exact >= 0.80
        || f.similarity < 0.82
        || f.positions.len() < 8
        || !f.runs.is_empty() && f.runs.len() * 3 < f.positions.len()
    {
        return;
    }
    let chars: Vec<_> = line.text().chars().collect();
    if chars.len() != f.positions.len()
        || chars.iter().filter(|&&c| han(c)).count() * 4 < chars.len() * 3
    {
        return;
    }
    let steps: Vec<_> = (1..chars.len())
        .filter(|&i| han(chars[i]) && han(chars[i - 1]))
        .map(|i| f.positions[i] - f.positions[i - 1])
        .collect();
    let pitch = median(steps.clone());
    if (pitch - f.face.size).abs() > f.face.size * 0.12
        || steps.iter().filter(|&&dx| (dx - pitch).abs() <= 1.).count() * 5 < 4 * steps.len()
    {
        return;
    }
    let Some(lut) = super::composite::opaque(reference, line.bg) else {
        return;
    };
    let mut anchors = Vec::new();
    let mut start = 0;
    while start < chars.len() {
        if !wide(chars[start]) {
            start += 1;
            continue;
        }
        let end = (start + 1..chars.len())
            .find(|&i| !wide(chars[i]))
            .unwrap_or(chars.len());
        let origin = median(
            (start..end)
                .map(|i| f.positions[i] - pitch * (i - start) as f64)
                .collect(),
        );
        anchors.push((start, end, origin));
        start = end;
    }
    let mut best = None;
    let mut loss = f64::INFINITY;
    let sizes = [f.face.size, pitch, pitch.round()];
    for (j, &size) in sizes.iter().enumerate() {
        if sizes[..j].contains(&size) || (size - f.face.size).abs() > 0.6 {
            continue;
        }
        for mode in [113, 112, 145] {
            let face = Face {
                mode,
                size,
                ..f.face.clone()
            };
            for delta in [0., -0.25, 0.25] {
                let mut positions = f.positions.clone();
                for &(a, b, x) in &anchors {
                    for (i, p) in positions[a..b].iter_mut().enumerate() {
                        *p = ((x + delta + i as f64 * pitch) * 4.).round() / 4.;
                    }
                }
                let (raw, overs) = row_overlaps(area, &face, &chars, &positions, f.baseline, true);
                let mut image = background.clone();
                paint(&mut image, &raw, &lut, None, &overs);
                let (exact, similarity, error, _) =
                    pixel_scores_image(&image, reference, background);
                let cost = error + 3.0 * (size - pitch).abs();
                if cost < loss {
                    loss = cost;
                    best = Some((face.clone(), positions, exact, similarity, error))
                }
            }
        }
    }
    let Some((face, positions, mut exact, mut similarity, mut error)) = best else {
        return;
    };
    let mut lut = lut;
    if exact < 0.99 {
        let (raw, overs) = row_overlaps(area, &face, &chars, &positions, f.baseline, true);
        let adjusted = coverage::adapt(&raw, reference, &lut);
        let mut image = background.clone();
        paint(&mut image, &raw, &adjusted, None, &overs);
        let score = pixel_scores_image(&image, reference, background);
        if score.2 < error {
            lut = adjusted;
            (exact, similarity, error, _) = score;
        }
    }
    if similarity < 0.86 || error > f.error * 1.55 + 0.5 {
        return;
    }
    let f = &mut line.fit;
    // The original proof still uses the measured runs and pen positions.
    // A replacement has no reason to inherit spurious weight or colour
    // changes from a font that never matched the source in the first place.
    if f.runs.is_empty() {
        f.runs.push(StyleRun {
            start: 0,
            end: chars.len(),
            face: f.face.clone(),
            dy: 0,
            lut: f.lut,
            subpixel: f.subpixel,
        });
    }
    f.tracking = pitch - face.size;
    f.x = positions[0];
    let run = StyleRun {
        start: 0,
        end: chars.len(),
        face: face.clone(),
        dy: 0,
        lut,
        subpixel: true,
    };
    if exact > f.exact && error < f.error {
        f.runs = vec![run.clone()];
        f.positions = positions;
        f.face = face;
        f.foreground = lut[255];
        f.lut = lut;
        f.exact = exact;
        f.error = error;
        f.similarity = similarity;
        f.advance =
            f.positions[chars.len() - 1] + glyph(&f.face, chars[chars.len() - 1], 0.).advance - f.x;
    }
    if f.exact < 0.80 {
        f.uniform_replacement = Some(run)
    }
}
