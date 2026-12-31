//! Share evidence between rows without assuming all list entries have one style.
//! A neighboring font can be borrowed only after re-rendering the target ink.
use crate::{
    fitting::{han, median, wide},
    model::*,
    pixels::*,
    raster::glyph,
};
use image::RgbImage;

fn compatible(a: &Line, b: &Line) -> bool {
    a.bg == b.bg
        && a.fit.foreground == b.fit.foreground
        && b.fit.exact >= 0.99
        && b.fit.blend.is_none()
        && !b.fit.positions.is_empty()
}
fn overlay_area(l: &Line, src: &RgbImage) -> (Rect, RgbImage, RgbImage) {
    let area = l
        .ink
        .pad(4, 4)
        .intersect(l.zone)
        .intersect(Rect::image(src));
    let mut full = crop(src, area);
    let ink = l.ink.shifted(-area.x, -area.y);
    for (x, y, m) in l.erase.enumerate_pixels() {
        if m[0] != 0 {
            full.put_pixel(x + ink.x as u32, y + ink.y as u32, *l.fill.get_pixel(x, y))
        }
    }
    (area, crop(src, area), full)
}
fn render_fit(
    area: Rect,
    text: &[char],
    f: &Fit,
    reference: &RgbImage,
    bg: &RgbImage,
) -> (f64, f64, f64, usize) {
    let (raw, overlap) = draw_mask(
        area,
        &f.face,
        text,
        &f.positions,
        f.baseline,
        f.subpixel,
        f.face.subpixel(),
        f.shaped,
    );
    let mut im = bg.clone();
    paint(&mut im, &raw, &f.lut, None, &overlap);
    pixel_scores_image(&im, reference, bg)
}

fn rescue_small(src: &RgbImage, line: &mut Line, neighbor: &Line, choices: &[char]) {
    if line.fit.exact >= 1.
        || line.fit.blend.is_some()
        || !line.fit.runs.is_empty()
        || !neighbor.fit.runs.is_empty()
    {
        return;
    }
    let (area, reference, bg) = overlay_area(line, src);
    let f = &neighbor.fit;
    let chars: Vec<_> = line.text().chars().collect();
    if chars.len() != 1
        || line.ink.w as f64 > 1.7 * f.face.size
        || line.ink.h as f64 > f.face.size * 1.35
    {
        return;
    }
    let mut winner = None;
    let mut budget = line.fit.error;
    for ch in std::iter::once(chars[0]).chain(
        choices
            .iter()
            .copied()
            .filter(|&c| c != chars[0] && (han(c) || c.is_ascii_alphanumeric())),
    ) {
        let mut cand = f.clone();
        cand.positions.truncate(1);
        for phase in [0., 0.25, 0.5, 0.75, 0.125, 0.375, 0.625, 0.875] {
            if phase != 0. && !cand.face.subpixel() {
                continue;
            }
            let g = glyph(&f.face, ch, phase);
            if !g.present
                || g.w() == 0
                || (g.w() - line.ink.w).abs() > 2
                || (g.h() - line.ink.h).abs() > 1
            {
                continue;
            }
            cand.baseline = line.ink.y - g.top;
            cand.subpixel = f.subpixel || phase != 0.;
            cand.advance = g.advance;
            for shift in [0, -1, 1] {
                let x = (line.ink.x - g.left + shift) as f64 + phase;
                cand.x = x;
                cand.positions[0] = x;
                let (exact, sim, mae, _) = render_fit(area, &[ch], &cand, &reference, &bg);
                if exact > line.fit.exact
                    && exact >= 0.99
                    && mae < budget
                    && (ch == chars[0] || exact == 1.)
                {
                    cand.exact = exact;
                    cand.error = mae;
                    cand.similarity = sim;
                    winner = Some((ch, cand.clone()));
                    budget = mae;
                }
                if budget == 0. {
                    break;
                }
            }
            if budget == 0. {
                break;
            }
        }
        if budget == 0. {
            break;
        }
    }
    if let Some((ch, fit)) = winner {
        line.fit = fit;
        line.reading.text = ch.to_string();
        line.tune.enabled = true;
    }
}

/// Infer the full-width stride separately from narrow digits and punctuation.
/// A single mixed-script least-squares slope is biased by a short prefix.
fn full_stride(line: &Line, peers: &[&Line]) -> Option<f64> {
    if line.fit.exact < 0.985 || !line.text().chars().any(han) || line.text().chars().all(wide) {
        return None;
    }
    let mut steps = Vec::new();
    let mut observed = Vec::new();
    for candidate in std::iter::once(line).chain(peers.iter().copied()) {
        let (a, b) = (&line.fit.face, &candidate.fit.face);
        if a.family.trim_end_matches(" UI") != b.family.trim_end_matches(" UI")
            || a.size.round() != b.size.round()
            || a.weight != b.weight
            || candidate.fit.positions.len() < 2
        {
            continue;
        }
        let chars: Vec<_> = candidate.text().chars().collect();
        if chars.len() != candidate.fit.positions.len() {
            continue;
        }
        let mut start = 0;
        while start < chars.len() {
            if !han(chars[start]) {
                start += 1;
                continue;
            }
            let mut end = start + 1;
            while end < chars.len() && han(chars[end]) {
                end += 1
            }
            if end > start + 1 {
                let pens = &candidate.fit.positions[start..end];
                let stride = (pens[pens.len() - 1] - pens[0]) / (pens.len() - 1) as f64;
                if steps.is_empty() && std::ptr::eq(line, candidate) {
                    observed.push(stride);
                }
                if (stride - candidate.fit.face.size).abs() < 3. {
                    // Longer contiguous text is less sensitive to pen rounding.
                    steps.extend(std::iter::repeat_n(stride, (end - start - 1).min(8)));
                }
            }
            start = end;
        }
    }
    if steps.len() < 3 || observed.is_empty() {
        return None;
    }
    let consensus = median(steps.clone());
    let pitch = (consensus * 16.).round_ties_even() / 16.;
    if (observed[0] - pitch).abs() > 0.28
        || steps.iter().filter(|v| (*v - pitch).abs() <= 0.13).count() < 3
    {
        return None;
    }
    Some(pitch - glyph(&line.fit.face, line.text().chars().find(|c| han(*c))?, 0.).advance)
}

fn extend_palette(src: &RgbImage, line: &mut Line, peers: &[&Line]) {
    // A single glyph, especially a horizontal stroke, exposes very few
    // antialiasing levels. Fill only levels not measured on this line with
    // samples from verified rows of the same face, ink and background.
    if line.fit.exact < 0.98
        || line.fit.blend.is_some()
        || !line.fit.runs.is_empty()
        || (line.fit.positions.len() > 6
            && !matches!(line.fit.face.mode, 20 | 23 | 112 | 113 | 145))
    {
        return;
    }
    let mut observed = [[false; 256]; 3];
    let mut samples: Vec<Vec<u8>> = (0..3 * 256).map(|_| vec![]).collect();
    for (index, peer) in std::iter::once(&*line)
        .chain(peers.iter().copied())
        .enumerate()
    {
        let f = &peer.fit;
        if f.face != line.fit.face
            || !f.runs.is_empty()
            || f.positions.len() != peer.text().chars().count()
        {
            continue;
        }
        let (raw, over) = row_overlaps(
            peer.ink,
            &f.face,
            &peer.text().chars().collect::<Vec<_>>(),
            &f.positions,
            f.baseline,
            f.subpixel,
        );
        let mut overlaps = vec![false; raw.as_raw().len()];
        if f.face.subpixel() {
            for o in over {
                overlaps[o.channel_index()] = true
            }
        }
        for (x, y, p) in raw.enumerate_pixels() {
            if peer.erase.get_pixel(x, y)[0] == 0 {
                continue;
            }
            let color = src.get_pixel(x + peer.ink.x as u32, y + peer.ink.y as u32);
            for c in 0..3 {
                let u = p[c] as usize;
                if u == 0 || overlaps[(x + y * raw.width()) as usize * 3 + c] {
                    continue;
                }
                if index == 0 {
                    observed[c][u] = true
                } else if !observed[c][u] {
                    samples[c * 256 + u].push(color[c])
                }
            }
        }
    }
    let mut trial = line.fit.clone();
    for (i, v) in samples.iter_mut().enumerate() {
        if v.is_empty() {
            continue;
        }
        v.sort_unstable();
        trial.lut[i % 256][i / 256] = v[v.len() / 2];
    }
    let (area, old, bg) = overlay_area(line, src);
    let (q, s, e, _) = render_fit(
        area,
        &line.text().chars().collect::<Vec<_>>(),
        &trial,
        &old,
        &bg,
    );
    if q >= line.fit.exact && e <= line.fit.error + 0.0001 {
        trial.exact = q;
        trial.similarity = s;
        trial.error = e;
        line.fit = trial
    }
}
pub fn refine(src: &RgbImage, lines: &mut [Line], choices: &[Vec<char>]) {
    for (i, alternates) in choices.iter().enumerate().take(lines.len()) {
        let (before, remaining) = lines.split_at_mut(i);
        let (line, after) = remaining.split_first_mut().unwrap();
        if line.fit.blend.is_some() || line.manual {
            continue;
        }
        let mut peers: Vec<&Line> = before
            .iter()
            .rev()
            .chain(after.iter())
            .filter(|other| compatible(line, other))
            .collect();
        peers.sort_by_key(|other| {
            let hue = (other.ink.x - line.ink.x).abs().min(100);
            (other.ink.y - line.ink.y).abs() + hue * 4
        });
        peers.truncate(18);
        if peers.is_empty() {
            continue;
        }
        if line.fit.exact < 1. && line.text().chars().count() == 1 {
            let mut tested = vec![];
            // A nearby single stroke may have an equally sparse transfer
            // function. Prefer fully observed, longer reference rows.
            let mut candidates = peers.clone();
            candidates.sort_by_key(|p| std::cmp::Reverse(p.fit.positions.len().min(8)));
            for p in candidates {
                if tested.contains(&p.fit.face) {
                    continue;
                }
                tested.push(p.fit.face.clone());
                rescue_small(src, line, p, alternates);
                if line.fit.exact == 1. || tested.len() >= 4 {
                    break;
                }
            }
        }
        if let Some(track) = full_stride(line, &peers) {
            line.fit.tracking = track
        }
        extend_palette(src, line, &peers);
    }
}
