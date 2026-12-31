//! Estimate a physical text grid for a single column. An OCR bounding
//! rectangle describes ink; the pen can be left or right of that rectangle
//! because every glyph has its own side bearings.
use super::{ColumnGuide, Observation, glyph, han, phase_at};
use crate::model::Align;

pub(super) struct Grid {
    pub(super) columns: Vec<ColumnGuide>,
    pub(super) ys: Vec<i32>,
    pub(super) changed: bool,
}

fn median(mut values: Vec<f64>) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let n = values.len();
    Some((values[n / 2] + values[(n - 1) / 2]) * 0.5)
}

fn horizontal_reference(o: Observation<'_>) -> bool {
    let t = &o.line.tune;
    super::body::reference(o)
        && t.width == 0
        && t.dx == 0
        && t.align == Align::Left
        && t.tracking == 0.
        && t.segments.is_empty()
        && t.styles.is_empty()
}

fn height_reference(o: Observation<'_>) -> bool {
    super::body::reference(o)
        && !o.mixed_sizes
        && o.line.tune.dy == 0
        && o.line.tune.size == 0.
        && o.line.tune.styles.iter().all(|s| s.size.is_none())
}

fn gap(a: Observation<'_>, b: Observation<'_>) -> f64 {
    (b.baseline() - a.baseline()) as f64
}

/// A paragraph space can be narrower than two ordinary lines. A displaced
/// single row, on the other hand, increases one gap and decreases the next.
pub(super) fn sections(group: &[usize], rows: &[Observation<'_>]) -> Vec<std::ops::Range<usize>> {
    let mut out = vec![];
    if group.len() >= 4 {
        let gaps = group
            .windows(2)
            .map(|p| gap(rows[p[0]], rows[p[1]]))
            .collect::<Vec<_>>();
        let typical = median(gaps.clone()).unwrap_or_default();
        let mut start = 0;
        for (i, &dy) in gaps.iter().enumerate() {
            let em = rows[group[i]].ink.face.size;
            let extra = dy - typical;
            if extra < 4_f64.max(typical * 0.18).max(em * 0.28) {
                continue;
            }
            let compensated = i
                .checked_sub(1)
                .and_then(|k| gaps.get(k))
                .into_iter()
                .chain(gaps.get(i + 1))
                .any(|&other| typical - other > extra * 0.55);
            if compensated && extra < em * 0.52 {
                continue;
            }
            out.push(start..i + 1);
            start = i + 1
        }
        if start != 0 {
            out.push(start..group.len());
        }
    }
    out
}

/// A fractional line height such as 27.6 px is represented by an alternating
/// series of 27 and 28 px gaps. Preserve a sequence that is already explained
/// by rounding one constant step, including its subpixel intercept.
fn regular(ys: &[i32]) -> bool {
    if ys.len() < 3 {
        return true;
    }
    let first = ys[0] as f64;
    let (mut low, mut high) = (0f64, f64::INFINITY);
    for (i, &y) in ys.iter().enumerate() {
        for j in (i.saturating_sub(16)..i).chain((i > 16).then_some(0)) {
            let dt = (i - j) as f64;
            let dy = f64::from(y - ys[j]);
            low = low.max((dy - 1.) / dt);
            high = high.min((dy + 1.) / dt);
            if low >= high {
                return false;
            }
        }
    }
    let step = (f64::from(*ys.last().unwrap()) - first) / (ys.len() - 1) as f64;
    let slope = step.clamp(low, high);
    let offsets = ys
        .iter()
        .enumerate()
        .map(|(i, &v)| v as f64 - slope * i as f64);
    let a = offsets.clone().fold(f64::INFINITY, f64::min);
    let b = offsets.fold(f64::NEG_INFINITY, f64::max);
    b - a < 1.0001
}

fn heights(rows: &[Observation<'_>], em: f64) -> (Vec<i32>, f64) {
    let raw = rows.iter().map(|r| r.baseline()).collect::<Vec<_>>();
    let nominal =
        median(raw.windows(2).map(|w| (w[1] - w[0]) as f64).collect()).unwrap_or_default();
    if regular(&raw) {
        let step = if raw.len() >= 2 {
            (raw[raw.len() - 1] - raw[0]) as f64 / (raw.len() - 1) as f64
        } else {
            nominal
        };
        return (raw, step);
    }
    let mut points: Vec<_> = rows
        .iter()
        .enumerate()
        .filter(|(_, o)| height_reference(**o) && o.line.fit.exact >= 0.92)
        .map(|(i, o)| (i as f64, o.baseline() as f64))
        .collect();
    if points.len() < 3 {
        points = rows
            .iter()
            .enumerate()
            .filter(|(_, o)| height_reference(**o))
            .map(|(i, o)| (i as f64, o.baseline() as f64))
            .collect()
    }
    if points.len() < 3 {
        return (raw, nominal);
    }
    let mut slopes = Vec::new();
    for (k, &(i, y)) in points.iter().enumerate() {
        for &(j, z) in points.iter().skip(k + 1).take(16) {
            if j - i >= 2. {
                slopes.push((z - y) / (j - i));
            }
        }
    }
    let Some(step) = median(slopes) else {
        return (raw, nominal);
    };
    if step < em || step > em * 2.4 {
        return (raw, nominal);
    }
    let intercept =
        |stride: f64| median(points.iter().map(|&(i, y)| y - i * stride).collect()).unwrap_or(0.);
    let origin = intercept(step);
    let tolerance = (em * 0.27).clamp(2., 7.);
    let support = points
        .iter()
        .filter(|&&(i, y)| (origin + i * step - y).abs() <= tolerance)
        .count();
    if support * 4 < points.len() * 3 {
        return (raw, nominal);
    }
    // Median slopes resist outliers. Use least squares only within the
    // supported band to retain a precise long-range trajectory.
    let mut count = 0.;
    let (mut sx, mut sy, mut xx, mut xy) = (0., 0., 0., 0.);
    for &(i, y) in &points {
        if (y - origin - i * step).abs() > tolerance {
            continue;
        }
        count += 1.;
        sx += i;
        sy += y;
        xx += i * i;
        xy += i * y;
    }
    let det = count * xx - sx * sx;
    let fit = if det > 0. {
        (count * xy - sx * sy) / det
    } else {
        step
    };
    let stride = if (step - step.round()).abs() * (rows.len() - 1) as f64 <= 1.0
        && (fit - step.round()).abs() * (rows.len() - 1) as f64 <= 1.65
    {
        step.round()
    } else {
        ((0.6 * step + 0.4 * fit) * 64.).round() / 64.
    };
    let anchor = intercept(stride);
    let mut lo = f64::NEG_INFINITY;
    let mut hi = f64::INFINITY;
    for (i, o) in rows.iter().enumerate() {
        let advance = i as f64 * stride;
        let y = raw[i] as f64;
        let top = o.line.zone.y as f64;
        let bottom = o.line.zone.bottom() as f64;
        let rise = (y - o.line.ink.y as f64).clamp(em * 0.72, em * 0.93);
        let fall = (o.line.ink.bottom() as f64 - y).clamp(em * 0.08, em * 0.23);
        let min_y = (top + rise).min(y).max(y - tolerance).ceil();
        let max_y = (bottom - fall).max(y).min(y + tolerance).floor();
        lo = lo.max(min_y - advance - 0.499);
        hi = hi.min(max_y - advance + 0.499);
    }
    if lo > hi {
        return (raw, nominal);
    }
    let base = anchor.clamp(lo, hi);
    let mut corrected = Vec::with_capacity(rows.len());
    for (i, o) in rows.iter().enumerate() {
        let y = (base + stride * i as f64).round() as i32;
        corrected.push(if o.line.tune.dy != 0 { raw[i] } else { y })
    }
    let jitter = |ys: &[i32]| {
        ys.windows(2)
            .map(|p| (p[1] - p[0]) as f64 - stride)
            .map(f64::abs)
            .sum::<f64>()
    };
    if jitter(&corrected) + 0.01 < jitter(&raw) {
        (corrected, stride)
    } else {
        (raw, nominal)
    }
}

fn start(o: Observation<'_>) -> f64 {
    let pen = o.line.fit.x;
    if o.line.fit.exact >= 0.95 || !o.line.icons.is_empty() {
        return pen;
    }
    let Some(c) = o.line.text().chars().next().filter(|&c| han(c)) else {
        return pen;
    };
    let (p, phase) = phase_at(pen, o.ink.face.subpixel());
    let g = glyph(o.ink.face, c, phase);
    // The same left edge of the ink can correspond to different pen
    // positions for a box-shaped glyph and a narrow vertical glyph.
    let delta = o.line.ink.x - p - g.left;
    if delta.abs() as f64 <= o.ink.face.size * 0.45 {
        pen + delta as f64
    } else {
        pen
    }
}

fn end(o: Observation<'_>) -> f64 {
    let f = &o.line.fit;
    let natural = f.x
        + if f.advance > 0. {
            f.advance
        } else {
            o.line.ink.w as f64
        };
    if f.exact >= 0.95 || !o.line.icons.is_empty() {
        return natural;
    }
    let Some(c) = o.line.text().chars().last().filter(|&c| han(c)) else {
        return natural;
    };
    let Some(&last) = f.positions.last() else {
        return natural;
    };
    let (p, phase) = phase_at(last, o.ink.face.subpixel());
    let g = glyph(o.ink.face, c, phase);
    let delta = o.line.ink.right() - (p + g.left + g.w());
    if delta.abs() as f64 <= o.ink.face.size * 0.45 {
        natural + delta as f64
    } else {
        natural
    }
}

fn cluster(values: &[f64], tolerance: f64, upper: bool) -> Option<f64> {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let (mut low, mut best) = (0, 0..0);
    for high in 0..sorted.len() {
        while low < high && sorted[high] - sorted[low] > tolerance {
            low += 1
        }
        let size = high + 1 - low;
        if size > best.len() || upper && size == best.len() {
            best = low..high + 1
        }
    }
    (best.len() >= 2).then(|| {
        // A paragraph may have adjacent capacities of e.g. 19 and 20
        // cells. The upper quartile keeps the observed last whole cell;
        // averaging would shorten every longer line by half a character.
        let section = &sorted[best];
        if upper {
            section[(3 * section.len() / 4).min(section.len() - 1)]
        } else {
            median(section.to_vec()).unwrap()
        }
    })
}

pub(super) fn measure(samples: &[Observation<'_>], anchor: Observation<'_>, pitch: f64) -> Grid {
    let em = anchor.ink.face.size;
    let (ys, line_gap) = heights(samples, em);
    let starts: Vec<_> = samples.iter().map(|&o| start(o)).collect();
    let ends: Vec<_> = samples.iter().map(|&o| end(o)).collect();
    let refs: Vec<_> = samples
        .iter()
        .enumerate()
        .filter_map(|(i, &o)| horizontal_reference(o).then_some(i))
        .collect();
    let tol = (em * 0.22).clamp(1.5, 5.);
    let measured = refs.iter().map(|&i| starts[i]).collect::<Vec<_>>();
    let voted = cluster(&measured, 2. * tol, false);
    let mut left = voted.unwrap_or(anchor.line.fit.x);
    // If most rows use a hanging indent, retain the earlier left margin
    // only when the smaller coordinate is itself repeatedly supported.
    if let Some(earlier) = cluster(
        &measured
            .iter()
            .copied()
            .filter(|x| *x < left - tol)
            .collect::<Vec<_>>(),
        2. * tol,
        false,
    ) && ((left - earlier) / pitch).round() >= 1.
    {
        left = earlier
    }
    let quant = if anchor.ink.face.subpixel() { 4. } else { 1. };
    left = (left * quant).round() / quant;
    let mut widths = refs.iter().map(|&i| ends[i]).collect::<Vec<_>>();
    widths.sort_by(f64::total_cmp);
    let sentence = |o: Observation<'_>| {
        o.line
            .text()
            .trim_end()
            .ends_with(['。', '！', '？', '；', '.', '!', '?'])
    };
    let independent = refs.iter().filter(|&&i| sentence(samples[i])).count() * 3 >= 2 * refs.len();
    let joint = cluster(&widths, pitch * 1.25, true).map(|right| {
        // Resolve a half-advance caused by terminal punctuation only when
        // adjacent lines support the same integral column width.
        let cells = ((right - left) / pitch).round();
        let full = left + cells * pitch;
        if cells >= 10. && (full - right).abs() <= tol {
            full
        } else {
            right
        }
    });
    let mut changed = false;
    let mut columns = Vec::with_capacity(samples.len());
    for (i, &o) in samples.iter().enumerate() {
        let l = o.line;
        let manual = l.tune.dx != 0 || l.tune.width > 0 || l.tune.align != Align::Left;
        let offset = starts[i] - left;
        let blocks = (offset / pitch).round();
        let tentative = if manual || !l.icons.is_empty() {
            l.fit.x
        } else if offset.abs() <= tol {
            left
        } else if (1.0..=3.0).contains(&blocks) && (offset - blocks * pitch).abs() <= tol {
            left + blocks * pitch
        } else {
            l.fit.x
        };
        let origin = tentative
            .max(l.zone.x as f64)
            .min((l.zone.right() as f64 - em).max(l.zone.x as f64));
        let natural = if l.fit.advance > 0. {
            l.fit.advance
        } else {
            l.ink.w as f64
        };
        let common = joint.filter(|&right| {
            horizontal_reference(o)
                && l.tune.limit == 0
                && (ends[i] - right).abs() <= pitch * 1.2
                && ends[i] <= right + pitch * 0.4
                && (!independent || !sentence(o) || (ends[i] - right).abs() <= tol)
                && (i + 1 < samples.len() || ends[i] >= right - tol)
                && natural >= pitch * 10.
        });
        let limit = l
            .icons
            .iter()
            .filter(|icon| icon.at >= l.fit.positions.len())
            .fold(l.zone.right(), |x, icon| x.min(icon.rect.x));
        let right = common
            .unwrap_or(origin + natural)
            .min(limit as f64)
            .max(origin);
        let base = left.min(origin);
        columns.push(ColumnGuide {
            left: base,
            right,
            indent: origin - base,
            pitch,
            line_gap,
        });
        if samples.len() >= 3 && refs.len() >= 2 {
            changed |= ys[i] != o.baseline()
                || !manual && voted.is_some() && (origin - l.fit.x).abs() >= 0.45
                || common.is_some()
                    && refs.len() >= 3
                    && (right - origin - natural).abs() > tol
                    && o.ascii == 0;
        }
    }
    Grid {
        columns,
        ys,
        changed,
    }
}
