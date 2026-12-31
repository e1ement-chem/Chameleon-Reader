//! Recover an unsnapped, full-width pen grid from visible glyphs. The ink
//! rectangle starts at the first non-paper pixel, not at the pen. In
//! particular, punctuation, digits and an inset can all have different
//! side bearings. Fit absolute glyph origins and never expand the score
//! region to include the blank parts of a container.
use crate::{
    fitting::{han, wide},
    model::{Face, Fit, Line},
    raster::{glyph, phase_at},
};

#[derive(Clone, Copy)]
pub(crate) struct PenGrid {
    pub(crate) origin: f64,
    pub(crate) pitch: f64,
}

fn snap(x: f64) -> f64 {
    (x * 4.).round() / 4.
}

fn screen_pen(origin: f64, offset: f64) -> f64 {
    // Blink sends the translation and the relative glyph position to the
    // rasterizer as separate single-precision values. Merge at the same
    // precision before resolving quarter-pixel ties on nonbinary zooms.
    snap(f64::from(origin as f32 + offset as f32))
}

impl PenGrid {
    pub(crate) fn pen(self, index: usize) -> f64 {
        screen_pen(self.origin, self.pitch * index as f64)
    }

    pub(crate) fn accepts(self, face: &Face, ch: char) -> bool {
        full(ch) && (glyph(face, ch, 0.).advance - face.size).abs() < 1e-5
    }
}

fn full(c: char) -> bool {
    wide(c) || matches!(c, '“' | '”' | '‘' | '’' | '…' | '—')
}

fn eligible(f: &Fit, text: &[char]) -> bool {
    (8..=512).contains(&text.len())
        && text.len() == f.positions.len()
        && matches!(f.face.mode, 12 | 13 | 45 | 112 | 113 | 145)
        && f.subpixel
        && f.exact >= 0.99
        && f.x.is_finite()
        && f.tracking.is_finite()
        && !f.shaped
        && f.runs.is_empty()
        && f.blend.is_none()
        && f.uniform_replacement.is_none()
        && (6.0..=128.).contains(&f.face.size)
        && text.iter().filter(|c| han(**c)).take(6).count() == 6
        && text
            .iter()
            .all(|&c| full(c) || c.is_ascii_digit() || c.is_ascii_punctuation())
        && !text[0].is_whitespace()
        && !text[text.len() - 1].is_whitespace()
}

/// Cheap revalidation at layout time. The fitting pass does the search.
/// A later correction to the text, position or spacing invalidates the
/// extrapolation if even one existing pen no longer agrees.
pub(crate) fn grid(f: &Fit, text: &[char]) -> Option<PenGrid> {
    if !eligible(f, text) {
        return None;
    }
    let result = PenGrid {
        origin: f.x,
        pitch: f.face.size + f.tracking,
    };
    // The visible strike can be rounded separately from the logical em.
    // A single compatible em must explain the narrow slots on this row.
    let mut lo = f.face.size - 0.76;
    let mut hi = f.face.size + 0.76;
    let mut narrow: f64 = 0.;
    for (i, (&c, &observed)) in text.iter().zip(&f.positions).enumerate() {
        if !observed.is_finite() || snap(observed) != observed {
            return None;
        }
        let unsnapped = result.origin + i as f64 * result.pitch;
        if narrow.abs() < 1e-6 {
            if result.pen(i) != observed {
                return None;
            }
        } else {
            let radius = 0.125 + f64::from(f32::EPSILON) * observed.abs();
            let a = (observed - unsnapped - radius) / narrow;
            let b = (observed - unsnapped + radius) / narrow;
            lo = lo.max(a.min(b));
            hi = hi.min(a.max(b));
            if lo >= hi {
                return None;
            }
        }
        let g = glyph(&f.face, c, 0.);
        if !g.present || (han(c) && (g.advance - f.face.size).abs() > 1e-5) {
            return None;
        }
        narrow += g.advance / f.face.size - 1.;
    }
    Some(result)
}

/// An eighth-pixel local fit can be indistinguishable from an adjacent
/// browser quarter phase. Require exactly the same raster and pixel origin.
fn equivalent(face: &Face, ch: char, old: f64, new: f64) -> bool {
    let (x, p) = phase_at(old, true);
    let (y, q) = phase_at(new, true);
    let a = glyph(face, ch, p);
    let b = glyph(face, ch, q);
    a.present && b.present && x + a.left == y + b.left && a.top == b.top && a.mask == b.mask
}

struct Slot {
    index: f64,
    narrow: f64,
    pen: f64,
}

fn observations(f: &Fit, text: &[char]) -> Option<Vec<Slot>> {
    let mut slots = Vec::with_capacity(text.len());
    let mut narrow = 0.;
    for (i, (&ch, &measured)) in text.iter().zip(&f.positions).enumerate() {
        if !measured.is_finite() {
            return None;
        }
        let g = glyph(&f.face, ch, 0.);
        if !g.present || (han(ch) && (g.advance - f.face.size).abs() > 1e-5) {
            return None;
        }
        if !ch.is_whitespace() {
            let pen = if (measured - snap(measured)).abs() < 1e-6 {
                snap(measured)
            } else {
                let lo = (4. * measured).floor() / 4.;
                let hi = lo + 0.25;
                match (
                    equivalent(&f.face, ch, measured, lo),
                    equivalent(&f.face, ch, measured, hi),
                ) {
                    (true, false) => lo,
                    (false, true) => hi,
                    _ => return None,
                }
            };
            slots.push(Slot {
                index: i as f64,
                narrow,
                pen,
            });
        } else if g.w() != 0 {
            return None;
        }
        narrow += g.advance / f.face.size - 1.;
    }
    Some(slots)
}

/// Each snapped pen constrains the true origin to a half-open interval of
/// width 1/4 pixel. Their intersection includes the effects of every glyph,
/// so a wrong advance cannot hide behind a favourable average or an inset.
fn origin(slots: &[Slot], pitch: f64, em: f64, zoom: f64) -> Option<(f64, f64)> {
    let mut low = f64::NEG_INFINITY;
    let mut high = f64::INFINITY;
    for s in slots {
        let offset = s.pen - s.index * pitch - s.narrow * em;
        low = low.max(offset - 0.125);
        high = high.min(offset + 0.125);
        if high <= low {
            return None;
        }
    }
    let centre = (low + high) * 0.5;
    // Whole logical CSS offsets are common, as are integer translations
    // introduced by cropping. Prefer those only when all the ink agrees.
    for (unit, penalty) in [
        (zoom, 0.),
        (1., 0.04),
        (zoom / 2., 0.06),
        (0.5, 0.10),
        (zoom / 4., 0.11),
        (0.25, 0.12),
        (zoom / 16., 0.21),
        (1. / 16., 0.22),
        (1. / 64., 0.28),
    ] {
        let x = (centre / unit).round() * unit;
        if x + 1e-8 >= low && x < high {
            return Some((x, penalty));
        }
    }
    Some((centre, 0.40))
}

fn solve(f: &Fit, slots: &[Slot]) -> Option<(PenGrid, f64)> {
    let first = slots.first()?;
    let last = slots.last()?;
    let range = last.index - first.index;
    let size = f.face.size;
    let slope = |em: f64| (last.pen - first.pen - (last.narrow - first.narrow) * em) / range;
    if (slope(size) - size).abs() > (size * 0.16).max(2.) {
        return None;
    }
    // A constant observed quarter-pixel pitch needs no decomposition
    // into CSS size and zoom. In particular, keep a measured negative
    // tracking value exact instead of choosing a neighbouring decimal.
    let pitch = slope(size);
    if snap(pitch) == pitch
        && slots
            .iter()
            .all(|s| s.narrow == 0. && first.pen + s.index * pitch == s.pen)
    {
        return Some((
            PenGrid {
                origin: first.pen,
                pitch,
            },
            size,
        ));
    }
    let mut best = None;
    let mut cost = f64::INFINITY;
    for &zoom in super::ZOOMS {
        // The browser can use an integral ppem for the raster but advance
        // at a fractional em. Search logical sizes without changing the face.
        let lo = ((size - 0.76) * 4. / zoom).ceil() as i32;
        let hi = ((size + 0.76) * 4. / zoom).floor() as i32;
        for base in lo..=hi {
            let em = f64::from(base) * zoom / 4.;
            let step = (slope(em) - em) / zoom;
            let tolerance = 0.251 / range / zoom;
            // Decimal tracking and binary CSS fractions on the same 16.16
            // logical grid. Rank simple descriptions of equivalent pixels.
            for (den, fee) in [
                (10., 0.03),
                (4., 0.05),
                (8., 0.08),
                (20., 0.12),
                (16., 0.19),
                (64., 0.30),
                (100., 0.32),
            ] {
                let first = ((step - tolerance) * den).ceil() as i32;
                let end = ((step + tolerance) * den).floor() as i32;
                for v in first..=end {
                    let css = f64::from(v) / den;
                    if css.abs() > 2. {
                        continue;
                    }
                    let pitch = em + (css * 65536.).trunc() * zoom / 65536.;
                    let Some((x, bias)) = origin(slots, pitch, em, zoom) else {
                        continue;
                    };
                    let score =
                        bias + if base % 4 == 0 {
                            0.
                        } else if base % 2 == 0 {
                            0.13
                        } else {
                            0.35
                        } + if v == 0 { 0. } else { fee }
                            + css.abs().min(1.) * 0.02
                            + if zoom == 1. {
                                0.
                            } else if (zoom * 4.).fract() == 0. {
                                0.02
                            } else if (zoom * 16.).fract() == 0. {
                                0.04
                            } else {
                                0.07
                            }
                            + (pitch - size - f.tracking).abs() * range * 0.015;
                    let ratio = f64::from(zoom as f32) / zoom;
                    let pitch = pitch * ratio;
                    let em = em * ratio;
                    if score < cost
                        && slots
                            .iter()
                            .all(|s| screen_pen(x, s.index * pitch + s.narrow * em) == s.pen)
                    {
                        best = Some((PenGrid { origin: x, pitch }, em));
                        cost = score;
                    }
                }
            }
        }
    }
    best
}

pub(crate) fn refine(line: &mut Line) {
    if !line.icons.is_empty()
        || !line.underlines.is_empty()
        || !line.tune.enabled
        || !line.text().chars().any(han)
    {
        return;
    }
    let text = line.text().chars().collect::<Vec<_>>();
    let f = &mut line.fit;
    if !eligible(f, &text) {
        return;
    }
    let Some(slots) = observations(f, &text) else {
        return;
    };
    let Some((grid, em)) = solve(f, &slots) else {
        return;
    };
    let mut narrow = 0.;
    for (i, (&c, x)) in text.iter().zip(&mut f.positions).enumerate() {
        *x = screen_pen(grid.origin, grid.pitch * i as f64 + narrow * em);
        narrow += glyph(&f.face, c, 0.).advance / f.face.size - 1.;
    }
    f.advance += f.x - grid.origin;
    f.x = grid.origin;
    f.tracking = grid.pitch - f.face.size;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Reading, Rect};

    fn measured(text: &str, scale: f64, size: f64, spacing: f64, left: f64) -> Line {
        let face = Face::new("Microsoft YaHei", (size * scale).round(), 400, 12);
        let mut pos = 0.;
        let origin = left * scale;
        let positions = text
            .chars()
            .map(|c| {
                let x = screen_pen(origin, pos);
                let advance = glyph(&face, c, 0.).advance * size / face.size;
                pos += (advance + (spacing * 65536.).trunc() / 65536.) * scale;
                x
            })
            .collect::<Vec<_>>();
        let advance = positions.last().unwrap() - positions[0] + face.size;
        Line {
            reading: Reading {
                text: text.into(),
                score: 1.,
                ..Default::default()
            },
            ink: Rect::new(14, 8, 420, 18),
            zone: Rect::new(0, 0, 720, 36),
            fit: Fit {
                x: positions[0],
                positions,
                advance,
                face,
                subpixel: true,
                exact: 1.,
                similarity: 1.,
                tracking: 0.3125,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn extend_fractional_tracking_from_origin_without_accumulated_rounding() {
        let scale = 1.0625;
        let mut l = measured(
            "春日的清晨窗边传来一阵清新的花香远处的街上渐渐热闹了起来",
            scale,
            16.,
            0.3,
            13.,
        );
        let text = l.text().chars().collect::<Vec<_>>();
        let old = l.fit.clone();
        refine(&mut l);
        assert_eq!(old.positions, l.fit.positions);
        assert_eq!(old.advance + old.x, l.fit.advance + l.fit.x);
        let model = grid(&l.fit, &text).unwrap();
        let expected = 13. * scale;
        let pitch = (16. + (0.3_f64 * 65536.).trunc() / 65536.) * scale;
        assert_eq!(model.origin, expected);
        assert!((model.pitch - pitch).abs() < 1e-6);
        for i in 0..100 {
            assert_eq!(model.pen(i), screen_pen(expected, i as f64 * pitch));
        }
        assert!(model.accepts(&l.fit.face, '“'));
        assert!(!model.accepts(&l.fit.face, '2'));
    }

    #[test]
    fn digit_prefix_does_not_shrink_the_ideographic_advance() {
        let mut line = measured(
            "20年后这座城市的街道是否还会像现在这样安静",
            1.0625,
            16.,
            0.3,
            11.,
        );
        let original = line.fit.positions.clone();
        refine(&mut line);
        assert_eq!(original, line.fit.positions);
        let text = line.text().chars().collect::<Vec<_>>();
        let pens = grid(&line.fit, &text).unwrap();
        assert!((pens.pitch - 17.31874).abs() < 0.0001);
        assert!(pens.pen(1) - pens.pen(0) > original[1] - original[0] + 4.);
        line.fit.positions[6] += 0.5;
        assert!(grid(&line.fit, &text).is_none());
    }

    #[test]
    fn reject_unverified_and_irregular_coordinates() {
        let mut line = measured("大风卷起路边的落叶从身边掠过", 1., 20., -0.25, 40.);
        let text = line.text().chars().collect::<Vec<_>>();
        refine(&mut line);
        assert_eq!(grid(&line.fit, &text).unwrap().pitch, 19.75);
        line.fit.positions[4] += 1.;
        let old = line.fit.clone();
        refine(&mut line);
        assert_eq!(line.fit.positions, old.positions);
        assert!(grid(&line.fit, &text).is_none());
        line.fit.positions[4] -= 1.;
        line.fit.exact = 0.6;
        assert!(grid(&line.fit, &text).is_none());
        line.fit.exact = 1.;
        line.fit.positions[4] = f64::NAN;
        assert!(grid(&line.fit, &text).is_none());
    }
}
