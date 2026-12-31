//! Estimate the underlying, unsnapped pen trajectory for mixed-style replacements.
//! Font raster size is in physical pixels, but advance widths may have been
//! computed at a different logical pixel size before display scaling.
use super::*;
use crate::raster::browser_advances;

struct Chunk<'a> {
    start: usize,
    end: usize,
    face: &'a Face,
    han: bool,
    widths: Vec<f64>,
    before: bool,
    after: bool,
}
impl<'a> Chunk<'a> {
    fn chunks(f: &'a Fit, src: &[char]) -> Option<Vec<Self>> {
        Self::for_faces(src, |i| replacement_face(f, i, src[i]))
    }
    fn for_faces(src: &[char], at: impl Fn(usize) -> &'a Face) -> Option<Vec<Self>> {
        let mut chunks = vec![];
        let mut i = 0;
        while i < src.len() {
            let ch = src[i];
            if ch.is_whitespace() {
                i += 1;
                continue;
            }
            let han = wide(ch);
            let face = at(i);
            let end = (i + 1..src.len())
                .find(|&j| src[j].is_whitespace() || wide(src[j]) != han || at(j) != face)
                .unwrap_or(src.len());
            let before = han && i >= 2 && src[i - 1] == ' ' && !wide(src[i - 2]);
            let after = end < src.len()
                && src[end] == ' '
                && (han || src.get(end + 1).is_none_or(|&c| !wide(c)));
            let widths = widths(face, &src[i..end])?;
            chunks.push(Self {
                start: i,
                end,
                face,
                han,
                widths,
                before,
                after,
            });
            i = end;
        }
        Some(chunks)
    }
}
fn widths(face: &Face, chars: &[char]) -> Option<Vec<f64>> {
    if chars.iter().all(char::is_ascii) {
        // Legacy kern and GPOS may disagree. A font with working OpenType
        // pairs doesn't use its legacy table merely because the current word
        // happened to have no GPOS adjustment.
        if let Some(control) = crate::raster::shape_word(face, &['A', 'V'])
            && (control[0].1 - glyph(face, 'A', 0.).advance).abs() > 0.001
        {
            return crate::raster::shape_word(face, chars)
                .map(|pairs| pairs.into_iter().map(|(_, w)| w).collect());
        }
        browser_advances(face, chars)
    } else {
        Some(
            chars
                .iter()
                .map(|&ch| glyph(face, ch, 0.).advance)
                .collect(),
        )
    }
}
/// If the same baseline, em, weight and ink continue across a script
/// boundary, the Latin run is evidence for the CSS family that supplied
/// the space. Use it to break ties between indistinguishable snapped grids.
fn space_hint<'a>(f: &Fit, chunks: &[Chunk<'a>], text: &[char]) -> Option<&'a str> {
    let style = |i| {
        f.runs
            .iter()
            .find(|r| r.start <= i && i < r.end)
            .map(|r| (r.dy, r.lut[255]))
    };
    let mut hint = None;
    for pair in chunks.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        if a.han == b.han
            || a.end + 1 != b.start
            || text[a.end] != ' '
            || a.face.size != b.face.size
            || a.face.weight != b.face.weight
            || style(a.start)? != style(b.start)?
        {
            continue;
        }
        let latin = if a.han { b } else { a };
        if !text[latin.start..latin.end]
            .iter()
            .any(char::is_ascii_alphabetic)
        {
            continue;
        }
        let family = latin.face.family.as_str();
        if hint.is_some_and(|other| other != family) {
            return None;
        }
        hint = Some(family)
    }
    hint
}
#[derive(Clone, Copy)]
struct Plan<'a> {
    scale: f64,
    start: f64,
    spacer: Option<&'a str>,
    ceil: bool,
}
fn quarter(x: f64) -> f64 {
    (x * 4.).round() / 4.
}
fn project(chunks: &[Chunk<'_>], src: &[char], plan: Plan<'_>) -> Option<Vec<f64>> {
    let mut x = plan.start;
    let mut xs = vec![f64::NAN; src.len()];
    let quantize = |x: f64| {
        if plan.ceil {
            (x * 64. / plan.scale - 1e-6).ceil() * plan.scale / 64.
        } else {
            x
        }
    };
    for chunk in chunks {
        let size = chunk.face.size;
        let logical = (size / plan.scale).round() * plan.scale;
        if (logical - size).abs() > 0.55 {
            return None;
        }
        let factor = logical / size;
        let is_bitmap = chunk.face.family == "SimSun" && size <= 18.;
        let mut spacer = chunk.face.clone();
        if chunk.han
            && !is_bitmap
            && let Some(font) = plan.spacer
        {
            spacer.family = font.into()
        }
        let space = if is_bitmap {
            (logical / plan.scale / 2.).round() * plan.scale
        } else {
            glyph(&spacer, ' ', 0.).advance * factor
        };
        // A leading space inherits the CJK span's CSS face, including
        // when the actual ideographs come from a fallback family. Blink
        // advances to the next style on a 1/64 logical-pixel boundary.
        let origin = x;
        if chunk.before {
            xs[chunk.start - 1] = x;
            x += space;
        }
        let mut dx = 0.;
        for (i, &w) in (chunk.start..chunk.end).zip(&chunk.widths) {
            xs[i] = x + dx;
            dx += w * factor;
        }
        if chunk.after {
            xs[chunk.end] = x + dx;
            dx += space;
        }
        x = origin + quantize(x - origin + dx);
    }
    xs.iter().all(|x| x.is_finite()).then_some(xs)
}

/// Relative positions for same-slot Latin substitutions. Recover a scale
/// and whitespace model using the *source* before shaping the new text.
/// Leave arbitrary reflow and all-CJK replacement to the regular reader.
pub fn run_positions(f: &Fit, src: &[char], incoming: &[char]) -> Option<Vec<f64>> {
    if let Some(run) = &f.uniform_replacement
        && !incoming.is_empty()
        && incoming.iter().copied().all(wide)
    {
        let step = run.face.size + f.tracking;
        if step > 0. {
            return Some(
                (0..incoming.len())
                    .map(|i| quarter(f.x + step * i as f64) - f.x)
                    .collect(),
            );
        }
    }
    if src.len() != f.positions.len()
        || src.len() < 3
        || src.len() > 256
        || f.runs.len() < 2
        || f.exact < 0.96
        || !f.subpixel
        || !src.iter().any(char::is_ascii_alphabetic)
        || !incoming.iter().any(char::is_ascii_alphabetic)
        || incoming.len() != src.len()
        || !src
            .iter()
            .zip(incoming)
            .all(|(&a, &b)| wide(a) == wide(b) && a.is_whitespace() == b.is_whitespace())
    {
        return None;
    }
    let chunks = Chunk::chunks(f, src)?;
    let plan = infer_plan(f, src, &chunks)?;
    let mut new = chunks;
    for c in &mut new {
        c.widths = widths(c.face, &incoming[c.start..c.end])?;
    }
    let result = project(&new, incoming, plan)?;
    Some(result.into_iter().map(|x| quarter(x) - f.x).collect())
}

/// Reflow newly positioned words with the measured source's script
/// boundary spaces and device scale, including fractional CSS advances.
pub(crate) fn script_positions(
    f: &Fit,
    src: &[char],
    incoming: &[char],
    runs: &[StyleRun],
) -> Option<Vec<f64>> {
    if f.exact < 0.96
        || !f.subpixel
        || f.runs.len() < 2
        || src.len() != f.positions.len()
        || !(3..=256).contains(&src.len())
        || incoming.len() > 512
        || !incoming.iter().any(char::is_ascii_alphabetic)
    {
        return None;
    }
    let chunks = Chunk::chunks(f, src)?;
    let plan = infer_plan(f, src, &chunks)?;
    let words = Chunk::for_faces(incoming, |i| {
        &runs[runs.partition_point(|r| r.end <= i)].face
    })?;
    project(&words, incoming, plan)
}

fn infer_plan<'a>(f: &Fit, src: &[char], chunks: &[Chunk<'a>]) -> Option<Plan<'a>> {
    let has_cjk = chunks.iter().any(|c| c.han);
    let hint = space_hint(f, chunks, src);
    let mut best = None;
    let mut loss = f64::INFINITY;
    let bitmap = matches!(f.face.family.as_str(), "SimSun" | "NSimSun") && f.face.size <= 18.;
    let mut spacers = vec![None];
    if has_cjk {
        for family in hint
            .into_iter()
            .chain(["Segoe UI", "Arial", "Microsoft YaHei"])
        {
            if !spacers.contains(&Some(family)) {
                spacers.push(Some(family))
            }
        }
    }
    for scale in [
        1., 1.25, 1.5, 1.75, 2., 1.125, 1.375, 1.625, 1.875, 1.0625, 1.1875, 1.1, 1.2, 0.9, 0.8,
    ] {
        for &spacer in &spacers {
            for ceil in [true, false] {
                let plan = Plan {
                    scale,
                    start: 0.,
                    spacer,
                    ceil,
                };
                let Some(xs) = project(chunks, src, plan) else {
                    continue;
                };
                let mut starts = vec![(f.x / scale).round() * scale, f.x];
                if bitmap {
                    starts.extend([f.x + 0.5, f.x - 0.5])
                }
                for start in starts {
                    if (start - f.x).abs() > if bitmap { 0.76 } else { 0.13 } {
                        continue;
                    }
                    let mut error = if scale == 1. { 0. } else { 0.005 };
                    if spacer.is_some() {
                        error += 0.004
                    }
                    if !ceil {
                        error += 0.01
                    }
                    if (start / scale).fract() != 0. {
                        error += 0.002
                    }
                    for c in chunks {
                        if c.face.family == "SimSun" && c.face.size <= 18. {
                            continue;
                        }
                        for (i, &x) in xs.iter().enumerate().take(c.end).skip(c.start) {
                            if c.widths[i - c.start] > 0. {
                                error += (quarter(start + x) - f.positions[i]).abs().min(2.);
                            }
                        }
                    }
                    if error < loss {
                        loss = error;
                        best = Some(Plan { start, ..plan })
                    }
                }
            }
        }
    }
    best.filter(|_| loss <= 0.16 * src.len() as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inherited_latin_space_breaks_fractional_grid_tie() {
        if !["Arial", "Microsoft YaHei"]
            .iter()
            .all(|name| families().iter().any(|(n, _)| n == name))
        {
            return;
        }
        // Independent Edge measurements for plain Arial 15 px with Chinese
        // fallback, 23 CSS px left padding and device scale 1.5.
        let a: Vec<_> = "窗口 Button 模式".chars().collect();
        let b: Vec<_> = "页面 Summer 状态".chars().collect();
        let han = Face::new("Microsoft YaHei", 23., 400, 45);
        let latin = Face::new("Arial", 23., 400, 13);
        let mut f = Fit {
            face: han.clone(),
            x: 34.5,
            subpixel: true,
            exact: 1.,
            tracking: -0.5,
            positions: vec![
                34.5, 57., 79.5, 85.75, 100.75, 113.25, 119.5, 125.75, 138.25, 150.75, 157., 179.5,
            ],
            ..Default::default()
        };
        for (start, end, face) in [(0, 3, &han), (3, 10, &latin), (10, 12, &han)] {
            f.runs.push(StyleRun {
                start,
                end,
                face: face.clone(),
                subpixel: true,
                dy: 0,
                lut: [[25; 3]; 256],
            });
        }
        let positions = run_positions(&f, &a, &b).unwrap();
        assert_eq!(f.x + positions[10], 177.);
        assert_eq!(f.x + positions[11], 199.5);
        assert_eq!(
            space_hint(&f, &Chunk::chunks(&f, &a).unwrap(), &a),
            Some("Arial")
        );
        f.runs[1].lut[255] = [30, 100, 180];
        assert_eq!(space_hint(&f, &Chunk::chunks(&f, &a).unwrap(), &a), None);
    }
}
