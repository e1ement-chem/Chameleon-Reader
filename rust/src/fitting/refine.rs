//! Re-evaluate difficult horizontal runs on the screen's subpixel grid.
use super::*;
use crate::pixels::{draw_mask, paint};
use crate::raster::{browser_advances, shape_word};

// Common display and browser zoom ratios. These are proposals only; unknown
// scales are still covered by the unconstrained regression on measured ink.
const ZOOM: &[f64] = &[
    1., 1.25, 1.5, 1.75, 2., 1.125, 1.375, 1.625, 1.875, 1.0625, 1.1875, 1.1, 1.2, 0.9, 0.8,
];

fn distinct(values: impl IntoIterator<Item = f64>) -> Vec<f64> {
    let mut result = Vec::<f64>::new();
    for v in values {
        if v.is_finite() && !result.iter().any(|&old| (old - v).abs() < 0.0001) {
            result.push(v);
        }
    }
    result
}
fn round_to(v: f64, unit: f64) -> f64 {
    (v / unit).round_ties_even() * unit
}

/// Recover stride without depending on the side bearings of either end. Using
/// observations far apart makes this robust to an individual OCR error.
fn stride(xs: &[f64]) -> Option<f64> {
    let n = xs.len();
    if n < 2 {
        return None;
    }
    let mut steps = Vec::new();
    for j in 0..(n / 2).max(1) {
        let k = n - 1 - j;
        let d = k - j;
        if d * 3 < n && !steps.is_empty() {
            break;
        }
        steps.push((xs[k] - xs[j]) / d as f64);
    }
    Some(median(steps))
}

impl Samples<'_> {
    /// A previous row proposes only the face. Measure this row's text,
    /// origin, baseline, spacing and colour from scratch. Never accept a
    /// fallback glyph or a set of separately nudged pens as a uniform run.
    pub(super) fn exact_prior(&self, face: &Face) -> Option<Fit> {
        if !self.cjk
            || self.ids.len() < 3
            || self.chars.len() < 6
            || !self.chars.iter().copied().all(wide)
            || (self.step - face.size).abs() > (face.size * 0.12).max(1.)
            || self.rank(face, 0.) < 0.85 && (!face.subpixel() || self.rank(face, 0.5) < 0.85)
            || crate::raster::nominal_ids(&face.family, face.weight, &self.chars)?.contains(&0)
        {
            return None;
        }
        let mut fit = self.resolve(face, true)?;
        if fit.error > 0. && fit.error <= 2. && face.subpixel() {
            fit = self.polish(fit);
        }
        if fit.exact != 1. || fit.error != 0. || fit.positions.len() != self.chars.len() {
            return None;
        }
        let mut pen = fit.x;
        for (&ch, &x) in self.chars.iter().zip(&fit.positions) {
            let advance = glyph(face, ch, 0.).advance;
            // One native phase accounts for fractional advance rounding.
            if (x - pen).abs() > 0.125 + 1e-6 || (advance - face.size).abs() > 0.01 {
                return None;
            }
            pen += advance + fit.tracking;
        }
        self.verify_gdi(&mut fit);
        (self.composited(&fit) == self.reference).then_some(fit)
    }

    /// Latin words can be kerned, hinted or shaped. Resolve those choices
    /// from the new glyphs, never from the previous line's positions.
    pub(super) fn exact_latin(&self, face: &Face) -> Option<Fit> {
        if crate::raster::nominal_ids(&face.family, face.weight, &self.chars)?.contains(&0) {
            return None;
        }
        let mut fit = self.resolve(face, true)?;
        if fit.quality < 0.89 || fit.error > 24. {
            return None;
        }
        if face.subpixel() && !self.rebuild_advances(&fit.clone(), &mut fit) {
            return None;
        }
        self.verify_gdi(&mut fit);
        (&fit.face == face && self.full_match(&fit)).then_some(fit)
    }

    /// Match the final proof compositor, including overlapping LCD samples.
    fn composited(&self, fit: &Fit) -> RgbImage {
        let face = &fit.face;
        let mut proof = RgbImage::from_pixel(
            self.reference.width(),
            self.reference.height(),
            Rgb(self.line.bg),
        );
        let (raw, overs) = draw_mask(
            self.area,
            face,
            &self.chars,
            &fit.positions,
            fit.baseline,
            fit.subpixel,
            face.subpixel() || fit.latin_ppem != 0,
            fit.shaped,
        );
        let mut calibrated = fit.lut;
        if matches!(face.mode, 10..=13 | 44 | 45) || face.outlined() {
            crate::pixels::infer_ink(&raw, &self.reference, &overs, &mut calibrated);
        }
        paint(&mut proof, &raw, &calibrated, None, &overs);
        proof
    }

    pub(super) fn full_match(&self, fit: &Fit) -> bool {
        fit.exact == 1.
            && fit.error == 0.
            && fit.positions.len() == self.chars.len()
            && crate::raster::nominal_ids(&fit.face.family, fit.face.weight, &self.chars)
                .is_some_and(|ids| !ids.contains(&0))
            && self.composited(fit) == self.reference
    }

    /// On untracked CJK runs the mean advance remains informative even if
    /// the font leaves unusually large side bearings. For short Latin labels
    /// derive a size from each family's own shaped width. This is a bounded
    /// retry before the ordinary full sweep, never a substitute for it.
    pub(super) fn narrow_retry(&self) -> Vec<Face> {
        if !self.rgb || self.ids.len() < 3 {
            return Vec::new();
        }
        let mut cache = Ranking::new(self);
        if self.cjk {
            if !self.chars.iter().copied().all(wide)
                || self.chars.len() < 4
                || !(5.0..=180.).contains(&self.step)
            {
                return Vec::new();
            }
            let mut sizes = vec![self.step.round()];
            if (self.step - self.step.round()).abs() > 0.08 {
                let mut near = distinct(
                    ZOOM.iter()
                        .map(|&scale| (self.step / scale).round() * scale)
                        .filter(|&size| {
                            (5.0..=180.).contains(&size)
                                && (size - self.step).abs() < 0.40
                                && size.fract() != 0.
                        }),
                );
                near.sort_by(|a, b| (a - self.step).abs().total_cmp(&(b - self.step).abs()));
                sizes.extend(near.into_iter().take(4));
            }
            for name in usable_families(true, &self.probes) {
                for &size in &sizes {
                    for mode in [12, 13] {
                        cache.test(Face::new(&name, size, 400, mode));
                    }
                }
            }
        } else if self.chars.len() <= 24 && self.chars.iter().all(char::is_ascii) {
            for name in usable_families(false, &self.probes) {
                let base = Face::new(&name, 32., 400, 12);
                let Some(run) = shape_word(&base, &self.chars) else {
                    continue;
                };
                let step = run.iter().map(|v| v.1).sum::<f64>();
                let size = (32. * self.line.ink.w as f64 / step).round();
                if !(5.0..=180.).contains(&size)
                    || (size - self.estimate).abs() > self.estimate * 0.4
                {
                    continue;
                }
                for mode in [12, 13] {
                    cache.test(Face::new(&name, size, 400, mode));
                }
            }
        }
        for f in cache.leaders(8) {
            for mode in [12, 13, 45, 10, 11, 20, 23] {
                let face = Face { mode, ..f.clone() };
                let idx = cache.test(face.clone());
                if face.subpixel() && cache.scores[idx].1 < 0.993 {
                    cache.scores[idx].1 = cache.scores[idx].1.max(self.rank(&face, 0.5));
                }
            }
        }
        cache.leaders(8)
    }

    /// Small RGB glyphs can use the same seven levels in GDI and DirectWrite.
    /// A fitted colour table can then hide the difference on the source, but
    /// predict the wrong colour for a new overlap. Prefer native GDI when it
    /// directly explains the colour levels. Otherwise check a natural
    /// DirectWrite face and change only on an equally exact full-line fit.
    pub(super) fn verify_gdi(&self, best: &mut Fit) {
        if !matches!(best.face.mode, 20 | 23) || best.error >= 0.001 {
            return;
        }
        let expected = linear_lut(best.background, best.foreground);
        if best
            .lut
            .iter()
            .flatten()
            .zip(expected.iter().flatten())
            .all(|(a, b)| a.abs_diff(*b) <= 1)
        {
            return;
        }
        for mode in [12, 13] {
            let face = Face {
                mode,
                ..best.face.clone()
            };
            if let Some(trial) = self.resolve(&face, true)
                && trial.error <= best.error
                && trial.exact >= best.exact
            {
                let painted = self.composited(&trial);
                if pixel_scores(&painted, &self.reference, self.line.bg).2 > best.error {
                    continue;
                }
                *best = trial;
                return;
            }
        }
    }
    /// For one narrow digit the strongest local correlation often comes from
    /// an unrelated glyph. Validate full RGB fits directly before pruning.
    pub(super) fn short_label(&self, prior: &[Face]) -> Option<Fit> {
        if self.chars.len() > 4
            || self.chars.is_empty()
            || self.cjk
            || !self.chars.iter().any(char::is_ascii_digit)
        {
            return None;
        }
        let h = self.line.ink.h as f64;
        let mut sizes: Vec<_> =
            ((h * 0.95).floor().max(5.) as i32..=(h * 1.65 + 1.).ceil().min(180.) as i32).collect();
        sizes.sort_by_key(|size| ((f64::from(*size) - h * 1.33).abs() * 100.).round() as i32);
        let mut seed = vec![];
        for face in prior.iter().take(6) {
            if (face.size - h * 1.25).abs() < h * 0.55 {
                seed.push(face.clone());
            }
        }
        let modes = if self.rgb { [12, 13, 45] } else { [4, 5, 37] };
        for name in [
            DEFAULT_FONT,
            "Segoe UI",
            "Arial",
            "Calibri",
            "DengXian",
            "Tahoma",
            "SimSun",
        ] {
            for &size in &sizes {
                for weight in [400, 700] {
                    for mode in modes {
                        seed.push(Face::new(name, size as f64, weight, mode))
                    }
                }
            }
        }
        for face in seed {
            if let Some(f) = self.resolve(&face, true)
                && f.error < 1.0
                && f.quality > 0.90
            {
                let trial = self.polish(f);
                if trial.error == 0. && trial.exact == 1. {
                    return Some(trial);
                }
            }
        }
        None
    }
    pub(super) fn refine_geometry(&self, mut best: Fit, candidates: &[Face]) -> Fit {
        self.verify_gdi(&mut best);
        if best.positions.is_empty() || (self.cjk && best.error < 0.001) {
            return best;
        }
        let all_wide = self.chars.iter().copied().all(wide);
        if all_wide && self.chars.len() >= 2 && best.exact < 0.99 {
            self.search_em(&mut best, candidates);
        } else if self.chars.iter().all(char::is_ascii) && self.chars.len() > 1 {
            self.search_ascii(&mut best, candidates, true);
        }
        // A mixed line need not have a single predictable advance. Once its
        // family is reliable, refit the glyph shapes at nearby fractional ems
        // without assuming either fixed widths or a Latin-only shaping run.
        if !all_wide && best.exact < 0.99 && best.quality > 0.94 {
            let face = best.face.clone();
            let modes = if self.rgb { [12, 13, 45] } else { [4, 5, 37] };
            for i in [-1., 1., -2., 2., -3., 3., -4., 4.] {
                let size = round_to(face.size, 0.0625) + i / 16.;
                if !(5.0..=180.).contains(&size) {
                    continue;
                }
                for mode in modes {
                    let trial = Face {
                        size,
                        mode,
                        ..face.clone()
                    };
                    let Some(fit) = self.resolve(&trial, true) else {
                        continue;
                    };
                    if fit.error > best.error * 1.5 + 2. {
                        continue;
                    }
                    let fit = self.polish(fit);
                    if fit.error < best.error {
                        best = fit;
                        if best.error < 0.001 {
                            if self.chars.iter().all(char::is_ascii) {
                                self.rebuild_advances(&best.clone(), &mut best);
                            }
                            return best;
                        }
                    }
                }
            }
        }
        best
    }

    /// On a CJK full-width grid the physical advance is usually the nominal
    /// em. A browser at fractional scale may keep the exact em even when the
    /// measured ink height and most native hints round to a whole pixel.
    pub(super) fn search_em(&self, best: &mut Fit, candidates: &[Face]) {
        let base = best.clone();
        let initial = base.face.size + base.tracking;
        let robust = stride(&base.positions).unwrap_or(initial);
        let reasonable = |v: f64| {
            (5.0..=180.).contains(&v)
                && ((v - self.estimate).abs() < (self.estimate * 0.25).max(3.)
                    || (v - self.step).abs() < 1. && v < self.estimate * 2.)
        };
        let preferred = distinct([initial, robust, self.step])
            .into_iter()
            .filter(|&s| reasonable(s))
            .collect::<Vec<_>>();
        if preferred.is_empty() {
            return;
        }
        let mut sizes = vec![];
        for &v in &preferred {
            for fraction in [16., 4., 10., 8.] {
                sizes.push(round_to(v, 1. / fraction));
            }
        }
        for i in 1..=if self.chars.len() > 10 { 2 } else { 5 } {
            for &v in &preferred {
                for sign in [-1., 1.] {
                    sizes.push(round_to(v, 1. / 16.) + sign * (i as f64) / 16.);
                }
            }
        }
        let sizes = distinct(sizes);
        let mut modes = if self.rgb {
            vec![12, 13, 45]
        } else {
            vec![4, 5, 37, 112, 113, 145]
        };
        if !modes.contains(&base.face.mode) && base.face.subpixel() {
            modes.insert(0, base.face.mode);
        }
        let mut families = vec![base.face.family.clone()];
        if base.quality < 0.88 {
            for c in candidates {
                if families.len() >= 3 {
                    break;
                }
                if !families.contains(&c.family) {
                    families.push(c.family.clone())
                }
            }
        }
        let weights = if base.face.weight == 400 {
            vec![400]
        } else {
            vec![base.face.weight, 400]
        };
        let mut ranked = Vec::new();
        for family in families {
            for &weight in &weights {
                for &mode in &modes {
                    for &size in &sizes {
                        if !reasonable(size) {
                            continue;
                        }
                        let face = Face::new(&family, size, weight, mode);
                        if face == base.face {
                            continue;
                        }
                        let mut q = self.rank(&face, 0.);
                        if q < 0.99 && face.subpixel() {
                            q = q.max(self.rank(&face, 0.5))
                        }
                        if q > 0.65 {
                            ranked.push((face, q));
                        }
                    }
                }
            }
        }
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
        for (face, _) in ranked.into_iter().take(16) {
            let Some(fit) = self.resolve(&face, true) else {
                continue;
            };
            let fit = if fit.error < best.error * 1.5 + 1. {
                self.polish(fit)
            } else {
                fit
            };
            if fit.error < best.error {
                *best = fit;
                if best.error < 0.001 {
                    return;
                }
            }
        }
    }

    pub(super) fn search_ascii(&self, best: &mut Fit, candidates: &[Face], broad: bool) {
        if self.chars.len() >= 5 && crate::raster::has_strikes(&best.face) && self.fit_strike(best)
        {
            return;
        }
        let mut variants = vec![best.face.clone()];
        for f in candidates {
            if variants.len() >= 18 {
                break;
            }
            if !variants.contains(f) && f.subpixel() {
                variants.push(f.clone());
            }
        }
        if best.face.subpixel() && best.error < 0.001 {
            let _ = self.rebuild_advances(&best.clone(), best);
            return;
        }
        for (index, face) in variants.iter().enumerate() {
            let trial = if index == 0 {
                best.clone()
            } else if let Some(f) = self.resolve(face, true) {
                f
            } else {
                continue;
            };
            if trial.quality < 0.89 || trial.error > best.error * 3. + 12. {
                continue;
            }
            if self.rebuild_advances(&trial, best) || self.grid_pair(best) {
                return;
            }
        }
        if best.exact < 0.99 && self.search_optical(best) {
            return;
        }
        if !broad || best.exact >= 0.99 || best.error < 0.18 {
            return;
        }
        for face in self.width_candidates() {
            if variants.contains(&face) {
                continue;
            }
            let Some(mut trial) = self.resolve(&face, true) else {
                continue;
            };
            if trial.quality < 0.9 || trial.error > best.error * 2. + 12. {
                continue;
            }
            trial = self.polish(trial);
            if trial.error < best.error {
                *best = trial.clone();
            }
            if self.rebuild_advances(&trial, best) || self.grid_pair(best) || best.error < 0.001 {
                return;
            }
        }
    }

    /// A fractional em inferred from the complete run may need different
    /// grid fitting than the whole-pixel size used to rank the first probes.
    /// Keep the solved positions fixed and accept only a strictly better fit.
    fn grid_pair(&self, best: &mut Fit) -> bool {
        if best.error <= 0.
            || best.error > 2.
            || best.shaped && !crate::raster::operator_pairs(&self.chars)
            || best.positions.len() != self.chars.len()
        {
            return false;
        }
        let mode = match best.face.mode {
            12 | 13 | 4 | 5 | 113 => best.face.mode + 32,
            44 | 45 | 36 | 37 | 145 => best.face.mode - 32,
            _ => return false,
        };
        let test = Face {
            mode,
            ..best.face.clone()
        };
        let (lut, exact, similarity, error) = if best.shaped {
            let (raw, overs) = draw_mask(
                self.area,
                &test,
                &self.chars,
                &best.positions,
                best.baseline,
                true,
                true,
                true,
            );
            let lut = learn_lut(&raw, &self.reference, self.line.bg, self.line.fg);
            let mut drawn = RgbImage::from_pixel(raw.width(), raw.height(), Rgb(self.line.bg));
            paint(&mut drawn, &raw, &lut, None, &overs);
            let (exact, similarity, error, _) = pixel_scores(&drawn, &self.reference, self.line.bg);
            (lut, exact, similarity, error)
        } else {
            self.score_line(&test, &best.positions, best.baseline, true)
        };
        if error < best.error && exact >= best.exact {
            best.face = test;
            best.exact = exact;
            best.error = error;
            best.similarity = similarity;
            best.foreground = lut[255];
            best.lut = lut;
        }
        best.error == 0.
    }

    /// In browser text the optical-size axis can follow the logical CSS
    /// size even when the physical raster size includes display scaling.
    fn search_optical(&self, best: &mut Fit) -> bool {
        let base = best.face.clone();
        let family = crate::font_index::base_family(&base.family);
        let Some((low, high)) = crate::raster::optical_range(family, base.weight) else {
            return false;
        };
        let center = base.size.round();
        let logical = distinct(
            ZOOM.iter()
                .map(|&zoom| (base.size / zoom).round().clamp(low, high)),
        );
        let mut choices = Ranking::new(self);
        let modes = if self.rgb { [12, 13, 45] } else { [4, 5, 113] };
        for size in distinct([center, base.size]) {
            for &axis in &logical {
                let label = format!("{family} [opsz={axis}]");
                for mode in modes {
                    let item = Face::new(&label, size, base.weight, mode);
                    let idx = choices.test(item.clone());
                    if choices.scores[idx].1 < 0.99 {
                        choices.scores[idx].1 = choices.scores[idx].1.max(self.rank(&item, 0.5));
                    }
                }
            }
        }
        for face in choices.leaders(12) {
            let Some(trial) = self.resolve(&face, true) else {
                continue;
            };
            if trial.quality < 0.84 {
                continue;
            }
            let trial = self.polish(trial);
            if trial.error < best.error {
                *best = trial.clone();
            }
            if self.rebuild_advances(&trial, best) || best.error < 0.001 {
                return true;
            }
        }
        false
    }

    /// A bitmap strike selected at logical em size can have integer hinting
    /// followed by fractional scaling. Validate that model separately from
    /// natural layout, carrying the logical size into subsequent reflow.
    fn fit_strike(&self, best: &mut Fit) -> bool {
        let face = best.face.clone();
        if !self.rgb || face.size > 48. || self.chars.len() > 200 {
            return false;
        }
        let initial = best.clone();
        let mut shortlist = vec![];
        let mut seen = HashSet::new();
        for &scale in ZOOM {
            let ppem = (face.size / scale).round() as u16;
            let em = f64::from(ppem) * scale;
            if ppem < 7 || (em - face.size).abs() > 0.76 {
                continue;
            }
            let ink = Face {
                size: em,
                ..face.clone()
            };
            let Some(mut widths) = hinted_widths(&ink, &self.chars, ppem) else {
                continue;
            };
            if widths.contains(&0.) {
                let Some(plain) = hinted_separate(&ink, &self.chars, ppem) else {
                    continue;
                };
                widths = plain;
            }
            let mut sum = 0.;
            let advance = widths
                .iter()
                .map(|w| {
                    let x = sum;
                    sum += w;
                    x
                })
                .collect::<Vec<_>>();
            let residual = (0..self.chars.len())
                .filter(|&i| !self.chars[i].is_whitespace())
                .map(|i| (i as f64, initial.positions[i] - advance[i]))
                .collect::<Vec<_>>();
            let spacing = slope(&residual) / scale;
            let center = round_to(spacing, 0.05);
            for track in distinct([
                0.,
                center * scale,
                (center - 0.05) * scale,
                (center + 0.05) * scale,
            ]) {
                if track.abs() > 1.5 {
                    continue;
                }
                let track = (track / scale * 65536.).round_ties_even() * scale / 65536.;
                let intercept = median(residual.iter().map(|&(i, r)| r - i * track).collect());
                for origin in distinct([
                    round_to(initial.x, scale),
                    initial.x,
                    round_to(intercept, scale),
                    round_to(intercept, 0.25),
                ]) {
                    let pens = advance
                        .iter()
                        .enumerate()
                        .map(|(i, &x)| ((origin + x + i as f64 * track) * 4.).round() / 4.)
                        .collect::<Vec<_>>();
                    let loss = residual
                        .iter()
                        .map(|&(i, _)| {
                            (pens[i as usize] - initial.positions[i as usize])
                                .abs()
                                .min(1.)
                        })
                        .sum::<f64>()
                        / (residual.len().max(1) as f64);
                    if loss > 0.75 {
                        continue;
                    }
                    let key = (
                        ppem,
                        em.to_bits(),
                        pens.iter().map(|p| (4. * p) as i32).collect::<Vec<_>>(),
                    );
                    if seen.insert(key) {
                        shortlist.push((
                            loss + track.abs() * 0.15
                                + if track == 0. { 0. } else { 0.065 }
                                + (origin - round_to(origin, scale)).abs() * 0.05,
                            ppem,
                            origin,
                            pens,
                            track,
                            sum,
                            ink.clone(),
                        ));
                    }
                }
            }
        }
        shortlist.sort_by(|a, b| a.0.total_cmp(&b.0));
        let alternates = crate::raster::ligatures(&face, &self.chars)
            .iter()
            .any(Option::is_some);
        for (_, ppem, x, positions, track, width, ink) in shortlist.into_iter().take(24) {
            for mode in [10, 13, 12] {
                let trial = Face {
                    mode,
                    ..ink.clone()
                };
                let shape = alternates && track == 0.;
                let (raw, overs) = draw_mask(
                    self.area,
                    &trial,
                    &self.chars,
                    &positions,
                    initial.baseline,
                    true,
                    true,
                    shape,
                );
                let lut = learn_lut(&raw, &self.reference, self.line.bg, self.line.fg);
                let mut drawn = RgbImage::from_pixel(raw.width(), raw.height(), Rgb(self.line.bg));
                paint(&mut drawn, &raw, &lut, None, &overs);
                let (exact, similarity, error, _) =
                    pixel_scores(&drawn, &self.reference, self.line.bg);
                if error <= best.error && exact >= 0.99 {
                    *best = Fit {
                        face: trial,
                        x,
                        positions: positions.clone(),
                        latin_ppem: ppem,
                        tracking: track,
                        subpixel: true,
                        advance: width + track * (positions.len() - 1) as f64,
                        shaped: shape,
                        lut,
                        foreground: lut[255],
                        exact,
                        similarity,
                        error,
                        ..initial.clone()
                    };
                    if error < 0.0001 {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Proportional text can have a very different height/width ratio from the
    /// face that happened to win the first three anchors. Independently estimate
    /// the em of each family from the word's shaped width, then inspect that
    /// narrow neighbourhood, allowing regular and bold faces to compete.
    fn width_candidates(&self) -> Vec<Face> {
        let mut css = Ranking::new(self);
        let mut ranked = vec![];
        let modes = if self.rgb { [12, 13, 45] } else { [4, 5, 37] };
        for name in &usable_families(false, &self.probes) {
            for weight in [400, 700] {
                let base = Face::new(name, 32., weight, modes[0]);
                let Some(run) = shape_word(&base, &self.chars) else {
                    continue;
                };
                let advance: f64 = run.iter().map(|g| g.1).sum();
                if advance <= 0. {
                    continue;
                }
                let est = (32. * f64::from(self.line.ink.w) / advance).round_ties_even();
                let h = self.line.ink.h as f64;
                if est < h * 0.68 || est > h * 2.2 {
                    continue;
                }
                if let Some((low, high)) = crate::raster::optical_range(name, weight) {
                    // Optical size can change both width and proportions enough
                    // that a default instance never enters the top candidates.
                    // Try the CSS em which would yield this observed pixel width.
                    for zoom in [1., 1.0625, 1.25, 1.5, 2.] {
                        let center = (est / zoom).round();
                        // Ink ends inside both side bearings. A different
                        // optical size can move the inferred em by one step.
                        for logical in [center, center + 1., center - 1.] {
                            let size = logical * zoom;
                            if !(5.0..=180.).contains(&size) || (est - size).abs() > 1.75 {
                                continue;
                            }
                            let axis = logical.clamp(low, high);
                            let family = format!("{name} [opsz={axis}]");
                            let face = Face::new(&family, size, weight, modes[1]);
                            css.test(face);
                        }
                    }
                }
                for delta in [0., 1., -1.] {
                    let size = est + delta;
                    if !(5.0..=180.).contains(&size) {
                        continue;
                    }
                    for mode in modes {
                        let face = Face::new(name, size, weight, mode);
                        let q = self.word_rank(&face, &run);
                        if q > 0.8 {
                            ranked.push((face, q));
                        }
                    }
                }
            }
        }
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut retained = HashMap::new();
        // With text rendered between pixel columns, a phase-zero comparison
        // can bury the correct optical instance. Keep the leading candidates
        // in their original order and retain a bounded second-phase rescue.
        let mut list = css.leaders(12);
        let mut later = css
            .leaders(48)
            .into_iter()
            .skip(12)
            .map(|f| {
                let score = self.rank(&f, 0.5);
                (f, score)
            })
            .collect::<Vec<_>>();
        later.sort_by(|a, b| b.1.total_cmp(&a.1));
        let budget = list.len() + 40;
        for (f, _) in ranked {
            let n = retained.entry(f.family.clone()).or_insert(0);
            if *n >= 5 {
                continue;
            }
            *n += 1;
            list.push(f);
            if list.len() == budget {
                break;
            }
        }
        list.extend(later.into_iter().take(12).map(|(f, _)| f));
        list
    }

    fn word_rank(&self, face: &Face, run: &[(u16, f64)]) -> f64 {
        let n = self.chars.len();
        let mut indices = Vec::new();
        for idx in [0, n - 1, n / 2, n / 3, n * 2 / 3, n / 4, n * 3 / 4] {
            if let Some(k) = (idx..n).chain((0..idx).rev()).find(|&i| {
                let c = self.chars[i];
                c.is_ascii_alphanumeric() && !indices.iter().any(|&j| self.chars[j] == c)
            }) {
                indices.push(k)
            }
            if indices.len() == 5 {
                break;
            }
        }
        if indices.is_empty() {
            return 0.;
        }
        let probes = indices.iter().map(|&i| self.chars[i]).collect::<Vec<_>>();
        let gs = glyphs(face, &probes, 0.);
        if gs
            .iter()
            .any(|g| !g.present || g.h() == 0 || g.h() > self.line.ink.h + 2)
        {
            return 0.;
        }
        let full = run.iter().map(|v| v.1).sum::<f64>();
        if full <= 0. {
            return 0.;
        }
        let mut total = 0.;
        let mut heights = vec![];
        let window = (face.size * 0.23).round().max(3.) as i32;
        for (k, (i, g)) in indices.iter().zip(gs).enumerate() {
            let x = self.margin as f64
                + self.line.ink.w as f64 * run[..*i].iter().map(|v| v.1).sum::<f64>() / full;
            let (q, _, y) = self.match_glyph(&g, x, window, None);
            if k < 2 && q < 0.69 {
                return 0.;
            }
            heights.push(y);
            total += q;
        }
        let spread = heights.iter().max().unwrap() - heights.iter().min().unwrap();
        total / probes.len() as f64 - (spread as f64 * 0.015).min(0.12)
    }

    /// Search a regular, quarter-pixel layout, fitted against *all* observed
    /// positions. This avoids independent matches collapsing repeated letters
    /// and transfers kerning and fractional sizing to unseen text.
    fn rebuild_advances(&self, fit: &Fit, best: &mut Fit) -> bool {
        let face = &fit.face;
        if !face.subpixel() {
            return false;
        }
        let Some(seq) = shape_word(face, &self.chars) else {
            return false;
        };
        let shaped = browser_advances(face, &self.chars)
            .unwrap_or_else(|| seq.iter().map(|&g| g.1).collect());
        let ligated = crate::raster::ligatures(face, &self.chars)
            .iter()
            .any(Option::is_some);
        let plain: Vec<_> = self
            .chars
            .iter()
            .map(|&c| glyph(face, c, 0.).advance)
            .collect();
        let offsets = crate::raster::mono_offsets(face, &self.chars);
        let mut trials = pen_plans(
            &shaped,
            ligated || offsets.is_some(),
            fit,
            &self.chars,
            offsets.as_deref().unwrap_or_default(),
        );
        if plain != shaped || offsets.is_some() {
            trials.extend(pen_plans(&plain, false, fit, &self.chars, &[]));
        }
        // Nonzero offsets add a second possible layout at each scale.
        let limit = if offsets.is_some() {
            2 * ZOOM.len()
        } else if fit.error < 2. {
            14
        } else {
            7
        };
        trials.sort_by(|a, b| a.loss.total_cmp(&b.loss));
        let mut seen = HashSet::new();
        let mut tried = 0;
        for plan in trials {
            let stamp = (
                plan.size.to_bits(),
                plan.shaped,
                plan.pens
                    .iter()
                    .map(|x| (x * 4.) as i32)
                    .collect::<Vec<_>>(),
            );
            if !seen.insert(stamp) {
                continue;
            }
            if tried >= limit {
                break;
            }
            tried += 1;
            let font = Face {
                size: plan.size,
                ..face.clone()
            };
            let (raw, overs) = draw_mask(
                self.area,
                &font,
                &self.chars,
                &plan.pens,
                fit.baseline,
                true,
                true,
                plan.shaped,
            );
            let lut = learn_lut(&raw, &self.reference, self.line.bg, self.line.fg);
            let mut drawn = RgbImage::from_pixel(raw.width(), raw.height(), Rgb(self.line.bg));
            paint(&mut drawn, &raw, &lut, None, &overs);
            let (exact, similarity, error, _) = pixel_scores(&drawn, &self.reference, self.line.bg);
            if error < best.error || (error == 0. && best.error == 0.) {
                *best = Fit {
                    face: font,
                    x: plan.start,
                    tracking: plan.track,
                    subpixel: true,
                    advance: plan.width,
                    positions: plan.pens,
                    shaped: plan.shaped,
                    lut,
                    exact,
                    similarity,
                    error,
                    foreground: lut[255],
                    ..fit.clone()
                };
                if error == 0. {
                    return true;
                }
            }
        }
        false
    }
}

struct PenPlan {
    size: f64,
    track: f64,
    start: f64,
    width: f64,
    pens: Vec<f64>,
    loss: f64,
    shaped: bool,
}

/// In GDI-compatible layout the hinting applies to nominal advance widths;
/// OpenType kerning is still in design units and added before DPI scaling.
pub(crate) fn hinted_widths(face: &Face, text: &[char], ppem: u16) -> Option<Vec<f64>> {
    hinted(face, text, ppem, false)
}
pub(crate) fn hinted_separate(face: &Face, text: &[char], ppem: u16) -> Option<Vec<f64>> {
    hinted(face, text, ppem, true)
}
fn hinted(face: &Face, text: &[char], ppem: u16, separate: bool) -> Option<Vec<f64>> {
    if ppem == 0 {
        return None;
    }
    let design = Face {
        size: ppem as f64,
        mode: 12,
        ..face.clone()
    };
    let hinted = Face {
        mode: 10,
        ..design.clone()
    };
    let widths = if separate {
        crate::raster::separate_advances(&design, text)?
    } else {
        browser_advances(&design, text)?
    };
    let scale = face.size / f64::from(ppem);
    Some(
        text.iter()
            .zip(widths)
            .map(|(&ch, w)| {
                if w == 0. {
                    0.
                } else {
                    (glyph(&hinted, ch, 0.).advance.round() + w - glyph(&design, ch, 0.).advance)
                        * scale
                }
            })
            .collect(),
    )
}

fn slope(points: &[(f64, f64)]) -> f64 {
    let n = points.len() as f64;
    let (mut sx, mut sy, mut xx, mut xy) = (0., 0., 0., 0.);
    for &(x, y) in points {
        sx += x;
        sy += y;
        xx += x * x;
        xy += x * y;
    }
    let denom = n * xx - sx * sx;
    if denom < 0.000001 {
        0.
    } else {
        (n * xy - sx * sy) / denom
    }
}

fn pen_plans(
    widths: &[f64],
    shaped: bool,
    fit: &Fit,
    text: &[char],
    offsets: &[f64],
) -> Vec<PenPlan> {
    let size = fit.face.size;
    let mut sum = 0.;
    let prefix: Vec<f64> = widths
        .iter()
        .enumerate()
        .map(|(i, &w)| {
            let x = sum + offsets.get(i).copied().unwrap_or_default() / size;
            sum += w / size;
            x
        })
        .collect();
    let ids: Vec<_> = (0..text.len())
        .filter(|&i| !text[i].is_whitespace() && widths[i] > 0.)
        .collect();
    if ids.len() < 2 {
        return vec![];
    }
    let mut points: Vec<_> = ids.iter().map(|&i| (prefix[i], fit.positions[i])).collect();
    let mut estimated = slope(&points);
    if estimated < 5. || (estimated - size).abs() > 2. {
        estimated = size
    }
    let center = median(points.iter().map(|&(x, y)| y - x * estimated).collect());
    points.retain(|&(x, y)| (y - x * estimated - center).abs() < 1.);
    if points.len() > 2 && (estimated - size).abs() < 1.5 {
        let robust = slope(&points);
        if (robust - estimated).abs() < 0.5 {
            estimated = robust
        }
    }
    let ems = distinct([
        size,
        size.round(),
        round_to(estimated, 0.25),
        round_to(estimated, 0.125),
        round_to(estimated, 0.0625),
        round_to(estimated, 0.1),
        round_to(estimated, 0.0625) + 0.0625,
        round_to(estimated, 0.0625) - 0.0625,
    ]);
    let mut plans = vec![];
    // At fractional scale an integer logical origin, point size and decimal
    // CSS tracking become fractional together. Treating them independently
    // works for redraw but causes drift as soon as the character widths change.
    for &zoom in ZOOM {
        let em = round_to(size, zoom);
        let start = round_to(fit.x, zoom);
        if (em - size).abs() > 0.76 || (start - fit.x).abs() > 0.45 || em < 5. {
            continue;
        }
        let residuals = ids
            .iter()
            .filter(|&&i| i > 0)
            .map(|&i| (fit.positions[i] - start - prefix[i] * em) / i as f64)
            .collect();
        let spacing = round_to(median(residuals) / zoom, 0.05);
        for tracking in distinct([0., spacing, spacing - 0.05, spacing + 0.05]) {
            if tracking.abs() > 1.5 || (shaped && tracking != 0.) {
                continue;
            }
            let track = tracking * zoom;
            let pens: Vec<_> = prefix
                .iter()
                .enumerate()
                .map(|(i, &u)| ((start + em * u + i as f64 * track) * 4.).round() / 4.)
                .collect();
            let dist = ids
                .iter()
                .map(|&i| (fit.positions[i] - pens[i]).abs().min(0.5))
                .sum::<f64>()
                / ids.len() as f64;
            let loss = dist
                + (if zoom == 1. { 0. } else { 0.002 })
                + (if track == 0. { 0. } else { 0.003 })
                + track.abs() * 0.002;
            plans.push(PenPlan {
                size: em,
                track,
                start,
                width: sum * em + track * (text.len() - 1) as f64,
                pens,
                loss,
                shaped,
            });
        }
    }
    for em in ems {
        if (em - size).abs() > 1.25 || em < 5. {
            continue;
        }
        let residuals: Vec<_> = ids
            .iter()
            .map(|&i| (i as f64, fit.positions[i] - prefix[i] * em))
            .collect();
        let tracking = slope(&residuals);
        let spacings = if shaped || (em != size && em.fract() != 0.) {
            vec![0.]
        } else {
            distinct([
                0.,
                round_to(tracking, 0.05),
                round_to(tracking, 0.125),
                round_to(tracking, 0.01),
                fit.tracking,
            ])
        };
        for track in spacings {
            if track.abs() > size * 0.5 {
                continue;
            }
            let base = median(residuals.iter().map(|&(j, d)| d - j * track).collect());
            let origins = distinct([
                round_to(fit.x, 0.25),
                round_to(base, 0.25),
                round_to(base, 0.0625),
                round_to(base, 0.1),
                round_to(base, 0.0625) - 0.0625,
                round_to(base, 0.0625) + 0.0625,
            ]);
            for start in origins {
                let pens: Vec<_> = prefix
                    .iter()
                    .enumerate()
                    .map(|(i, &u)| ((start + em * u + i as f64 * track) * 4.).round() / 4.)
                    .collect();
                let dist = ids
                    .iter()
                    .map(|&i| (fit.positions[i] - pens[i]).abs().min(0.5))
                    .sum::<f64>()
                    / ids.len() as f64;
                let cost = dist
                    + 0.014 * (track != 0.) as u8 as f64
                    + 0.006 * (em.fract() != 0.) as u8 as f64
                    + 0.004 * ((start * 4.).fract() != 0.) as u8 as f64
                    + 0.006 * ((em * 16.).fract() != 0.) as u8 as f64
                    + 0.002 * ((start * 16.).fract() != 0.) as u8 as f64
                    + 0.005 * ((track * 20.).fract() != 0.) as u8 as f64;
                plans.push(PenPlan {
                    size: em,
                    track,
                    start,
                    width: sum * em + track * (text.len() - 1) as f64,
                    pens,
                    loss: cost,
                    shaped,
                });
            }
        }
    }
    plans
}
