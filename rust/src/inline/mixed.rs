//! Mixed Latin/CJK rows. Estimate fonts separately using the actual ink,
//! then select a monotonic sequence of glyph origins and shared baselines.
//! This prevents narrow digits and punctuation from moving a whole row.
use super::*;
use crate::pixels::paint_runs_shaped;
use crate::raster::{Glyph, phase_at};
#[path = "body.rs"]
pub(super) mod body;
#[path = "composite.rs"]
pub(super) mod composite;
#[path = "words.rs"]
mod words;

const SHADES: &[u8; 2048] = include_bytes!("../../assets/coverage.bin");

#[derive(Debug, Copy, Clone)]
struct Sample {
    idx: usize,
    face: usize,
    pen: f64,
    baseline: i32,
    advance: f64,
    quality: f64,
    color: Option<Color>,
}

struct Source<'a> {
    area: Rect,
    reference: &'a RgbImage,
    bg: Color,
    fg: Color,
    signal: Signal,
    em: f64,
    offsets: Vec<f64>,
    order: Vec<usize>,
    script: Vec<bool>,
    chars: Vec<char>,
    lcd: bool,
}

impl<'a> Source<'a> {
    fn new(line: &Line, area: Rect, reference: &'a RgbImage) -> Option<Self> {
        let chars: Vec<char> = line.text().chars().collect();
        let n = chars.len();
        if !(2..=192).contains(&n) || line.fit.positions.len() != n {
            return None;
        }
        let order: Vec<usize> = (0..n).filter(|&i| !chars[i].is_whitespace()).collect();
        if order.len() < 2 {
            return None;
        }
        let mut offsets: Vec<_> = line
            .fit
            .positions
            .iter()
            .map(|x| x - area.x as f64)
            .collect();
        let fg = foreground(reference, line.bg);
        let bg = line.bg;
        let values = reference
            .pixels()
            .map(|p| {
                let v = [0, 1, 2].map(|c| p[c].abs_diff(bg[c]));
                v.into_iter().map(f32::from).sum()
            })
            .collect();
        let signal = Signal::new(area.w as usize, values);
        let script = chars.iter().map(|&c| wide(c)).collect();
        let em = line.fit.face.size.round();
        if !(6.0..=100.).contains(&em) {
            return None;
        }
        // Fitting one width to a row of several faces may send the start
        // of a run completely outside the search window. In that case the
        // OCR centres are a better seed than the previous row-wide fit.
        if line.reading.centers.len() == n {
            for (i, x) in offsets.iter_mut().enumerate() {
                let ink = f64::from(line.ink.x - area.x) + line.reading.centers[i];
                let start = ink - if wide(chars[i]) { em * 0.5 } else { em * 0.27 };
                if (*x - start).abs() > em * 0.55 {
                    *x = start;
                }
            }
        }
        Some(Self {
            area,
            reference,
            bg,
            fg,
            signal,
            em,
            offsets,
            order,
            script,
            chars,
            lcd: lcd_edges(reference),
        })
    }

    fn nominal(&self, i: usize) -> f64 {
        self.offsets[i].clamp(-self.em, self.area.w as f64 + self.em)
    }

    /// Approximate the foreground coverage. It only biases the initial
    /// registration search. Final transfer levels come from observed colours.
    fn opacity(&self, raw: u8, c: usize, face: &Face) -> f32 {
        if matches!(face.mode, 12 | 13 | 45) {
            let q = SHADES[(self.fg[c] as usize / 32) * 256 + raw as usize] as usize;
            if c == 1 {
                q as f32 * 255. / 63.
            } else {
                (q / 2) as f32 * 255. / 31.
            }
        } else {
            raw as f32
        }
    }

    fn locate(
        &self,
        i: usize,
        face: &Face,
        phase: f64,
        base: Option<i32>,
        center: f64,
        slack: f64,
    ) -> Option<Sample> {
        let g = glyph(face, self.chars[i], phase);
        let (w, h) = (g.w(), g.h());
        if w == 0 || h == 0 || !g.present {
            return None;
        }
        let nominal = center + f64::from(g.left);
        let left = (nominal - slack).floor().max(0.) as usize;
        let right = ((nominal + slack).ceil() as i32 + w).clamp(0, self.area.w) as usize;
        let (top, bottom) = base.map_or((0, self.area.h), |b| {
            let origin = b - self.area.y + g.top;
            (
                (origin - 1).clamp(0, self.area.h),
                (origin + h + 1).clamp(0, self.area.h),
            )
        });
        if right < left + w as usize || bottom < top + h {
            return None;
        }
        let tpl: Vec<f32> = g
            .mask
            .pixels()
            .map(|p| {
                self.opacity(p[0], 0, face)
                    + self.opacity(p[1], 1, face)
                    + self.opacity(p[2], 2, face)
            })
            .collect();
        let (nc, x, y) = self.signal.correlate(
            &tpl,
            w as usize,
            (left, top as usize, right, bottom as usize),
        );
        if nc < 0.40 {
            return None;
        }
        let (q, color) = self.registration(&g, x, y, face);
        let pen = (x + self.area.x - g.left) as f64 + phase;
        Some(Sample {
            idx: i,
            face: 0,
            pen,
            baseline: y + self.area.y - g.top,
            advance: g.advance,
            quality: q,
            color,
        })
    }

    fn registration(&self, g: &Glyph, x: i32, y: i32, f: &Face) -> (f64, Option<Color>) {
        let mut ab = [0f64; 3];
        let mut aa = [0f64; 3];
        let mut bb = [0f64; 3];
        let mut paint = Vec::new();
        for (dx, dy, u) in g.mask.enumerate_pixels() {
            let p = self.reference.get_pixel(x as u32 + dx, y as u32 + dy);
            if u.0.iter().all(|&a| a > 251) {
                paint.push(p.0)
            }
            for c in 0..3 {
                let a = f64::from(self.opacity(u[c], c, f));
                let b = f64::from(p[c].abs_diff(self.bg[c]));
                aa[c] += a * a;
                ab[c] += a * b;
                bb[c] += b * b;
            }
        }
        let mut sum = 0.;
        let mut weights = 0.;
        for c in 0..3 {
            if aa[c] * bb[c] > 0. {
                let weight = bb[c].sqrt();
                sum += weight * ab[c] / (aa[c] * bb[c]).sqrt();
                weights += weight;
            }
        }
        let color = if paint.is_empty() {
            None
        } else {
            paint.sort_unstable();
            Some(paint[paint.len() / 2])
        };
        (sum / weights.max(1.), color)
    }

    fn probes(&self, cjk: bool) -> Vec<usize> {
        let mut ids: Vec<usize> = self
            .order
            .iter()
            .copied()
            .filter(|&i| self.script[i] == cjk && self.chars[i].is_alphanumeric())
            .collect();
        if ids.is_empty() {
            ids = self
                .order
                .iter()
                .copied()
                .filter(|&i| self.script[i] == cjk)
                .collect()
        }
        if ids.len() <= 4 {
            return ids;
        }
        let mut seen = HashSet::new();
        let mut result = vec![];
        for i in [
            0,
            ids.len() - 1,
            ids.len() / 2,
            ids.len() / 4,
            3 * ids.len() / 4,
        ]
        .into_iter()
        .chain(0..ids.len())
        {
            let ch = self.chars[ids[i]];
            if !seen.insert(ch) || "Iil1一二".contains(ch) {
                continue;
            }
            result.push(ids[i]);
            if result.len() == 4 {
                break;
            }
        }
        if result.is_empty() {
            result.push(ids[0])
        }
        result
    }

    fn rank(&self, face: Face, probes: &[usize]) -> (f64, Face, i32) {
        let mut best = Vec::new();
        let mut votes = HashMap::<i32, f64>::new();
        for &i in probes {
            let mut top = None::<Sample>;
            let phases: &[f64] = if face.subpixel() {
                &[0., 0.5, 0.25, 0.75]
            } else {
                &[0.]
            };
            for &phase in phases {
                if let Some(s) = self.locate(i, &face, phase, None, self.nominal(i), self.em * 0.86)
                    && top.is_none_or(|b| s.quality > b.quality)
                {
                    top = Some(s)
                }
            }
            if let Some(s) = top {
                *votes.entry(s.baseline).or_default() += s.quality.powi(5);
                best.push(s.quality);
            } else {
                best.push(0.)
            }
        }
        let base = votes
            .into_iter()
            .max_by(|a, b| a.1.total_cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
            .map_or(0, |v| v.0);
        best.sort_by(|a, b| b.total_cmp(a));
        let weight = best.iter().map(|v| v * v).sum::<f64>() / best.len() as f64;
        let high = best[0];
        (weight * 0.65 + high * 0.35, face, base)
    }

    fn shortlist(&self, base: &Face, cjk: bool, preferred: f64) -> Vec<(Face, i32)> {
        let ids = self.probes(cjk);
        if ids.is_empty() {
            return vec![];
        }
        let names: &[&str] = if cjk {
            &[
                &base.family,
                "Microsoft YaHei",
                "SimSun",
                "DengXian",
                "KaiTi",
                "SimHei",
                "FangSong",
                "MiSans",
            ]
        } else {
            &[
                &base.family,
                "Arial",
                "Segoe UI",
                "Calibri",
                "Microsoft YaHei",
                "Microsoft YaHei UI",
                "Times New Roman",
                "Consolas",
                "Tahoma",
                "Verdana",
                "DengXian",
                "SimSun",
                "Segoe UI Variable Text",
                "Cambria",
            ]
        };
        let mut seen = HashSet::new();
        let primary: Vec<&str> = names
            .iter()
            .copied()
            .filter(|name| seen.insert(*name) && families().iter().any(|(font, _)| name == font))
            .filter(|name| !cjk || has_han(&Face::new(*name, self.em, 400, 12)))
            .collect();
        let main: &[i32] = if self.lcd {
            &[12, 13, 45, 4]
        } else {
            &[112, 113, 145, 4, 5, 37, 1]
        };
        let mut ranks = vec![];
        for &name in &primary {
            for &mode in main {
                for weight in [400, 700] {
                    ranks.push(self.rank(Face::new(name, preferred, weight, mode), &ids));
                }
            }
        }
        ranks.sort_by(|a, b| b.0.total_cmp(&a.0));
        if ranks.is_empty() {
            return vec![];
        }
        if ranks[0].0 < 0.987 {
            let mut first = HashSet::new();
            let names: Vec<_> = ranks
                .iter()
                .filter(|r| first.insert(r.1.family.clone()))
                .take(5)
                .map(|r| r.1.family.clone())
                .collect();
            for name in names {
                for size in [preferred - 1., preferred + 1.] {
                    for &mode in main {
                        for weight in [400, 700] {
                            ranks.push(self.rank(Face::new(&name, size, weight, mode), &ids));
                        }
                    }
                }
            }
            ranks.sort_by(|a, b| b.0.total_cmp(&a.0));
        }
        let mut chosen = vec![];
        let mut unique = HashSet::new();
        for (_, face, base) in &ranks {
            if *base == 0 || !unique.insert((face.family.clone(), face.weight)) {
                continue;
            }
            chosen.push((face.clone(), *base));
            if chosen.len() >= 3 {
                break;
            }
        }
        if let Some((f, baseline)) = chosen.first().cloned() {
            for weight in [400, 700] {
                for &mode in &main[..3] {
                    let other = Face {
                        mode,
                        weight,
                        ..f.clone()
                    };
                    if !chosen.iter().any(|(old, _)| *old == other) {
                        chosen.push((other, baseline));
                    }
                }
            }
            if !cjk
                && (f.family.starts_with("Microsoft YaHei")
                    || base.family.starts_with("Microsoft YaHei"))
            {
                // The two YaHei variants share many Han glyphs but differ in
                // numeral outlines, particularly at small bold sizes.
                for family in ["Microsoft YaHei", "Microsoft YaHei UI"] {
                    if !primary.contains(&family) {
                        continue;
                    }
                    for weight in [400, 700] {
                        let other = Face::new(family, preferred, weight, main[0]);
                        if !chosen.iter().any(|(old, _)| *old == other) {
                            chosen.push((other, baseline));
                        }
                    }
                }
            }
        }
        chosen
    }
}

struct Choice {
    sample: Sample,
    parent: usize,
    cost: f64,
}

fn spacing(f: &Face) -> f64 {
    glyph(f, ' ', 0.).advance.max(1.)
}

/// Estimate the run's foreground even when a thin face has no fully opaque
/// pixel. Test the calibrated coverage curves against the observed colours
/// and use only channels with enough stroke coverage.
fn stroke_color(src: &Source<'_>, point: &Sample, face: &Face) -> Color {
    let (x, phase) = phase_at(point.pen, face.subpixel());
    let g = glyph(face, src.chars[point.idx], phase);
    let (x, y) = (x + g.left - src.area.x, point.baseline + g.top - src.area.y);
    let covered: Vec<_> = g
        .mask
        .enumerate_pixels()
        .filter_map(|(dx, dy, u)| {
            let p = src
                .reference
                .get_pixel_checked((dx as i32 + x) as u32, (dy as i32 + y) as u32)?;
            Some((u.0, p.0))
        })
        .collect();
    let mut rgb = point.color.unwrap_or(src.fg);
    for c in 0..3 {
        let bg = f64::from(src.bg[c]);
        let mut strongest = 0;
        let mut sums = [(0., 0., 0.); 8];
        for &(u, p) in &covered {
            let level = u[c];
            strongest = strongest.max(level);
            if level < 68 {
                continue;
            }
            for (i, (aa, ab, bb)) in sums.iter_mut().enumerate() {
                let q = SHADES[i * 256 + level as usize] as usize;
                let a = if matches!(face.mode, 12 | 13 | 45) {
                    if c == 1 {
                        q as f64 / 63.
                    } else {
                        (q / 2) as f64 / 31.
                    }
                } else {
                    f64::from(level) / 255.
                };
                let b = f64::from(p[c]) - bg;
                *aa += a * a;
                *ab += a * b;
                *bb += b * b;
            }
        }
        if strongest < 128 {
            continue;
        }
        let mut best = f64::INFINITY;
        for (i, (aa, ab, bb)) in sums.into_iter().enumerate() {
            if aa < 0.5 {
                continue;
            }
            let fg = (bg + ab / aa).clamp((i * 32) as f64, (i * 32 + 31) as f64);
            let k = fg - bg;
            let residual = bb - 2. * ab * k + aa * k * k;
            if residual < best {
                best = residual;
                rgb[c] = fg.round() as u8;
            }
        }
    }
    rgb
}

fn align(src: &Source<'_>, faces: &[(Face, i32)], split: usize) -> Option<Vec<Sample>> {
    let mut path = Vec::<Vec<Choice>>::new();
    let mut prev = None::<usize>;
    for &i in &src.order {
        let is_han = src.script[i];
        let range = if is_han { 0..split } else { split..faces.len() };
        let mut samples = vec![];
        for j in range {
            let (face, base) = &faces[j];
            let phases: &[f64] = if !face.subpixel() {
                &[0.]
            } else if src.lcd {
                &[0., 0.25, 0.5, 0.75]
            } else {
                &[0., 0.25, 0.5, 0.75, 0.125, 0.375, 0.625, 0.875]
            };
            let center = src.nominal(i);
            let mut windows = vec![(center, src.em * 0.70)];
            if let Some(entries) = path.last() {
                let p = entries
                    .iter()
                    .min_by(|a, b| a.cost.total_cmp(&b.cost))?
                    .sample;
                let guess = p.pen + p.advance - src.area.x as f64;
                for expected in [guess, guess + spacing(face), guess + src.em] {
                    if (expected - center).abs() < src.em * 2.0
                        && ((expected - center).abs() > src.em * 0.5
                            || src.chars[p.idx] == src.chars[i]
                            || !src.chars[i].is_alphanumeric())
                    {
                        windows.push((expected, src.em * 0.22));
                    }
                }
            }
            for (nominal, slack) in windows {
                for &phase in phases {
                    if let Some(mut s) = src.locate(i, face, phase, Some(*base), nominal, slack) {
                        s.face = j;
                        if samples.iter().any(|v: &Sample| {
                            v.face == j && v.pen == s.pen && v.baseline == s.baseline
                        }) {
                            continue;
                        }
                        samples.push(s);
                    }
                }
            }
        }
        if samples.is_empty() {
            return None;
        }
        let mut entries = vec![];
        for s in samples {
            let g = &faces[s.face].0;
            let gap = spacing(g);
            let score =
                (1. - s.quality).max(0.) + 0.0002 * (s.baseline - faces[s.face].1).abs() as f64;
            let prior = (s.pen - f64::from(src.area.x) - src.nominal(i)).abs();
            let mut best = f64::INFINITY;
            let mut parent = 0;
            if let (Some(before), Some(j)) = (path.last(), prev) {
                let same = src.script[j] == is_han;
                for (k, b) in before.iter().enumerate() {
                    let a = b.sample;
                    if s.pen <= a.pen + 0.15 {
                        continue;
                    }
                    let step = s.pen - a.pen - a.advance;
                    let expected = if i - j > 1 {
                        gap * (i - j - 1) as f64
                    } else {
                        0.
                    };
                    let delta = (step - expected).abs();
                    let extra = (step / gap).round().clamp(0., 3.) * gap;
                    let error = delta.min((step - extra).abs() + 0.5);
                    let penalty = 0.001 * error
                        + 0.009 * (error - 1.).max(0.)
                        + if same && s.face != a.face { 0.0025 } else { 0. }
                        + 0.0005 * f64::from((s.baseline - a.baseline).abs());
                    let candidate = b.cost + penalty;
                    if candidate < best {
                        best = candidate;
                        parent = k;
                    }
                }
            } else {
                best = 0.
            }
            if best.is_finite() {
                entries.push(Choice {
                    sample: s,
                    parent,
                    cost: score + best + 0.0001 * prior,
                });
            }
        }
        if entries.is_empty() {
            return None;
        }
        path.push(entries);
        prev = Some(i);
    }
    let mut k = path
        .last()?
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| a.cost.total_cmp(&b.cost))?
        .0;
    let mut ordered = Vec::new();
    for row in path.into_iter().rev() {
        ordered.push(row[k].sample);
        k = row[k].parent;
    }
    ordered.reverse();
    Some(ordered)
}

fn spans(
    src: &Source<'_>,
    faces: &[(Face, i32)],
    points: &[Sample],
    baseline: i32,
    positions: &[f64],
    shaped: bool,
) -> Vec<StyleRun> {
    let start = |s: &Sample| s.idx;
    let mut palette = vec![src.fg];
    let mut colors: Vec<Color> = points
        .iter()
        .map(|p| {
            let fg = stroke_color(src, p, &faces[p.face].0);
            if let Some(&known) = palette
                .iter()
                .find(|color| (0..3).all(|c| color[c].abs_diff(fg[c]) <= 12))
            {
                known
            } else {
                palette.push(fg);
                fg
            }
        })
        .collect();
    // A narrow glyph in a ligature can have no opaque colour samples.
    for j in 1..points.len() - 1 {
        if (points[j].quality < 0.985 || shaped)
            && points[j].advance < src.em * 0.45
            && colors[j - 1] == colors[j + 1]
            && src.chars[points[j].idx].is_ascii_alphabetic()
        {
            colors[j] = colors[j - 1];
        }
    }
    let color = |j: usize| colors[j];
    let mut cuts = vec![0usize];
    for j in 1..points.len() {
        let curr = points[j];
        let old = points[j - 1];
        if curr.face != old.face || curr.baseline != old.baseline || color(j) != color(j - 1) {
            cuts.push(j)
        }
    }
    cuts.push(points.len());
    let mut transfer = HashMap::new();
    let mut result = vec![];
    for pair in cuts.windows(2) {
        let a = pair[0];
        let b = pair[1];
        let first = if a == 0 { 0 } else { start(&points[a]) };
        let end = if b == points.len() {
            src.chars.len()
        } else {
            start(&points[b])
        };
        let s = points[a];
        let face = &faces[s.face].0;
        let fg = color(a);
        let lut = *transfer.entry((s.face, s.baseline, fg)).or_insert_with(|| {
            let mut letters = vec![];
            let mut pens = vec![];
            for (j, p) in points.iter().enumerate() {
                if p.face == s.face && p.baseline == s.baseline && color(j) == fg {
                    letters.push(src.chars[p.idx]);
                    pens.push(positions[p.idx]);
                }
            }
            let (mut sample, overs) = crate::pixels::draw_mask(
                src.area,
                face,
                &letters,
                &pens,
                s.baseline,
                face.subpixel(),
                true,
                shaped,
            );
            for overlap in overs {
                sample.as_mut()[overlap.channel_index()] = 0
            }
            let mut lut = learn_lut(&sample, src.reference, src.bg, fg);
            if matches!(face.mode, 12 | 13 | 45) {
                crate::pixels::infer_ink(&sample, src.reference, &[], &mut lut);
            }
            if matches!(face.mode, 112 | 113 | 145) {
                composite::complete(&sample, src.reference, &mut lut);
            }
            lut
        });
        result.push(StyleRun {
            start: first,
            end,
            face: face.clone(),
            dy: s.baseline - baseline,
            lut,
            subpixel: face.subpixel(),
        });
    }
    result
}

fn recompose(
    src: &Source<'_>,
    background: &RgbImage,
    runs: &[StyleRun],
    positions: &[f64],
    baseline: i32,
) -> (f64, f64, f64, usize) {
    let mut dst = background.clone();
    paint_runs(
        &mut dst, src.area, &src.chars, positions, baseline, runs, None, false,
    );
    pixel_scores_image(&dst, src.reference, background)
}

/// Rank the contribution of a glyph against the pixels left after rendering
/// its neighbours. This disambiguates narrow overlapping forms like "Ti".
fn contribution(
    g: &Glyph,
    pen: (i32, i32),
    other: &RgbImage,
    target: &RgbImage,
    fg: Color,
    lcd: bool,
) -> i64 {
    let mut gain = 0i64;
    for (dx, dy, u) in g.mask.enumerate_pixels() {
        let x = (pen.0 + dx as i32 + g.left) as u32;
        let y = (pen.1 + dy as i32 + g.top) as u32;
        let Some(prior) = other.get_pixel_checked(x, y) else {
            continue;
        };
        let reference = target.get_pixel(x, y);
        for c in 0..3 {
            if u[c] == 0 {
                continue;
            }
            let a = if lcd {
                let q = SHADES[(fg[c] as usize / 32) * 256 + u[c] as usize] as u32;
                if c == 1 {
                    (q * 255 + 31) / 63
                } else {
                    ((q / 2) * 255 + 15) / 31
                }
            } else {
                u[c] as u32
            };
            let filled = ((fg[c] as u32 * a + prior[c] as u32 * (255 - a) + 127) / 255) as u8;
            gain += i64::from(reference[c].abs_diff(prior[c]))
                - i64::from(reference[c].abs_diff(filled));
        }
    }
    gain
}
fn polish(
    src: &Source<'_>,
    faces: &[(Face, i32)],
    split: usize,
    points: &mut [Sample],
    prediction: &RgbImage,
) {
    let errors: Vec<bool> = (0..src.area.w as u32)
        .map(|x| (0..src.area.h as u32).any(|y| prediction[(x, y)] != src.reference[(x, y)]))
        .collect();
    let mut colors: Vec<_> = points
        .iter()
        .map(|p| stroke_color(src, p, &faces[p.face].0))
        .collect();
    let mut again = true;
    for _ in 0..2 {
        if !again {
            break;
        }
        again = false;
        for j in 0..points.len() {
            let p = points[j];
            let ch = src.chars[p.idx];
            let left = (p.pen as i32 - src.area.x - 3).clamp(0, src.area.w) as usize;
            let right = ((p.pen + p.advance) as i32 - src.area.x + 4).clamp(0, src.area.w) as usize;
            if right <= left || !errors[left..right].iter().any(|&bad| bad) {
                continue;
            }
            let mut other = RgbImage::from_pixel(src.area.w as u32, src.area.h as u32, Rgb(src.bg));
            for k in j.saturating_sub(2)..(j + 3).min(points.len()) {
                if k == j {
                    continue;
                }
                let neighbour = points[k];
                let f = &faces[neighbour.face].0;
                let (x, phase) = phase_at(neighbour.pen, f.subpixel());
                let g = glyph(f, src.chars[neighbour.idx], phase);
                for (dx, dy, u) in g.mask.enumerate_pixels() {
                    let px = (x - src.area.x + g.left + dx as i32) as u32;
                    let py = (neighbour.baseline - src.area.y + g.top + dy as i32) as u32;
                    if let Some(dst) = other.get_pixel_mut_checked(px, py) {
                        for c in 0..3 {
                            let a = u[c] as u32;
                            dst[c] = ((colors[k][c] as u32 * a + dst[c] as u32 * (255 - a) + 127)
                                / 255) as u8;
                        }
                    }
                }
            }
            let mut best = p;
            let mut score = i64::MIN;
            let mut palette = vec![src.fg];
            if colors[j] != src.fg {
                palette.push(colors[j]);
            }
            let options = if src.script[p.idx] {
                0..split
            } else {
                split..faces.len()
            };
            for fidx in options {
                let (face, base) = &faces[fidx];
                let unit = if face.subpixel() { 0.125 } else { 1. };
                // Small punctuation can correlate perfectly with a terminal
                // on the preceding letter. Search the gap between letters.
                let radius = if ch.is_ascii_punctuation() {
                    src.em * 0.45
                } else {
                    1.5
                };
                let steps = (radius / unit).ceil() as i32;
                for step in -steps..=steps {
                    let candidate = (p.pen / unit).round() * unit + step as f64 * unit;
                    if (j > 0 && candidate <= points[j - 1].pen)
                        || (j + 1 < points.len() && candidate >= points[j + 1].pen)
                    {
                        continue;
                    }
                    let (x, phase) = phase_at(candidate, face.subpixel());
                    let g = glyph(face, ch, phase);
                    if g.w() == 0 {
                        continue;
                    }
                    let baseline = if p.face == fidx { p.baseline } else { *base };
                    for &fg in &palette {
                        let gain = contribution(
                            &g,
                            (x - src.area.x, baseline - src.area.y),
                            &other,
                            src.reference,
                            fg,
                            matches!(face.mode, 12 | 13 | 45),
                        );
                        let gain = gain
                            - i64::from(fidx != p.face)
                            - ((candidate - p.pen).abs() * 4.).round() as i64;
                        if gain > score {
                            best = Sample {
                                pen: candidate,
                                face: fidx,
                                baseline,
                                advance: g.advance,
                                color: Some(fg),
                                ..p
                            };
                            score = gain;
                        }
                    }
                }
            }
            if best.pen != p.pen || best.face != p.face || best.baseline != p.baseline {
                points[j] = best;
                colors[j] = stroke_color(src, &best, &faces[best.face].0);
                again = true;
            }
        }
    }
}

/// OCR can assign full-width punctuation to a narrow time or number.
/// Verify that both adjacent digits have the same style, that the measured
/// gap has room for a narrow mark, and that its own rendering improves the
/// source. Keep the other glyph origins and colours entirely unchanged.
pub(super) fn verify_numeric_marks(
    line: &mut Line,
    area: Rect,
    reference: &RgbImage,
    background: &RgbImage,
) {
    let mut chars: Vec<_> = line.text().chars().collect();
    let f = &mut line.fit;
    if chars.len() != f.positions.len() || chars.len() < 3 || f.runs.len() < 3 {
        return;
    }
    let mut changed = false;
    for i in 1..chars.len() - 1 {
        let original = chars[i];
        if !('！'..='～').contains(&original)
            || !chars[i - 1].is_ascii_digit()
            || !chars[i + 1].is_ascii_digit()
        {
            continue;
        }
        let Some(mark) =
            char::from_u32(original as u32 - 0xfee0).filter(char::is_ascii_punctuation)
        else {
            continue;
        };
        let Some(k) = f
            .runs
            .windows(3)
            .position(|r| r[1].start == i && r[1].end == i + 1)
        else {
            continue;
        };
        let (left, right) = (&f.runs[k], &f.runs[k + 2]);
        if left.face != right.face || left.dy != right.dy || left.lut != right.lut || !left.subpixel
        {
            continue;
        }
        let lead = f.positions[i - 1] + glyph(&left.face, chars[i - 1], 0.).advance;
        let trail = f.positions[i + 1] - glyph(&left.face, mark, 0.).advance;
        if (lead - trail).abs() > left.face.size * 0.12 {
            continue;
        }
        let mut runs = f.runs.clone();
        runs[k].end = right.end;
        runs.drain(k + 1..=k + 2);
        let mut pens = f.positions.clone();
        let center = ((lead + trail) * 2.).round() / 4.;
        chars[i] = mark;
        let mut best = None;
        let mut error = f.error;
        for offset in [0., -0.25, 0.25, -0.5, 0.5, -0.75, 0.75, -1., 1.] {
            pens[i] = center + offset;
            let mut canvas = background.clone();
            paint_runs_shaped(
                &mut canvas,
                area,
                &chars,
                &pens,
                f.baseline,
                &runs,
                None,
                false,
                f.shaped,
            );
            let (exact, sim, mae, _) = pixel_scores_image(&canvas, reference, background);
            if exact > f.exact && mae < error {
                best = Some((pens[i], exact, sim));
                error = mae;
                if error == 0. {
                    break;
                }
            }
        }
        if let Some((pen, exact, sim)) = best {
            f.positions[i] = pen;
            f.runs = runs;
            f.exact = exact;
            f.error = error;
            f.similarity = sim;
            changed = true;
        } else {
            chars[i] = original
        }
    }
    if changed {
        line.reading.text = chars.into_iter().collect();
    }
}

pub(super) fn recover(
    line: &mut Line,
    area: Rect,
    reference: &RgbImage,
    background: &RgbImage,
    manual: bool,
) {
    let original = line.reading.clone();
    fit_once(line, area, reference, background);
    if manual || line.fit.exact >= 0.9999 {
        return;
    }
    let mut variants = Vec::new();
    let s = &original.text;
    if s.contains(['(', ')', '（', '）']) {
        variants.push(s.replace('(', "（").replace(')', "）"));
        variants.push(s.replace('（', "(").replace('）', ")"));
    }
    if s.contains(['·', '•']) {
        variants.push(s.replace('·', "•"));
        variants.push(s.replace('•', "·"));
    }
    let mut chosen = s.clone();
    for variant in variants {
        if variant == *s {
            continue;
        }
        line.reading.text = variant.clone();
        let old = line.fit.error;
        fit_once(line, area, reference, background);
        if line.fit.error < old {
            chosen = variant
        }
    }
    line.reading.text = chosen;
    // A short all-cap abbreviation can emerge from OCR as a title-case
    // word. Retest only visibly fragmented runs and demand a decisive
    // whole-line pixel improvement before changing any letter.
    if (0.82..0.99).contains(&line.fit.exact) && line.fit.runs.len() >= 3 {
        let chars = line.text().chars().collect::<Vec<_>>();
        let mut i = 0;
        while i < chars.len() {
            if !chars[i].is_ascii_alphabetic() {
                i += 1;
                continue;
            }
            let a = i;
            while i < chars.len() && chars[i].is_ascii_alphabetic() {
                i += 1
            }
            if !(2..=5).contains(&(i - a))
                || !chars[a].is_ascii_uppercase()
                || !chars[a + 1..i].iter().any(char::is_ascii_lowercase)
                || !line.fit.runs.iter().any(|r| a < r.start && r.start < i)
            {
                continue;
            }
            let mut trial = line.clone();
            let mut text = chars.clone();
            text[a..i].iter_mut().for_each(char::make_ascii_uppercase);
            trial.reading.text = text.into_iter().collect();
            fit_once(&mut trial, area, reference, background);
            if trial.fit.exact >= 0.995 && trial.fit.error < line.fit.error * 0.1 {
                *line = trial;
                break;
            }
        }
    }
}
fn fit_once(line: &mut Line, area: Rect, reference: &RgbImage, background: &RgbImage) {
    let Some(src) = Source::new(line, area, reference) else {
        return;
    };
    let mut faces = src.shortlist(&line.fit.face, true, src.em);
    let split = faces.len();
    if split > 0 {
        faces.extend(src.shortlist(&line.fit.face, false, faces[0].0.size));
        attempt(
            line,
            area,
            reference,
            background,
            &src,
            faces.clone(),
            split,
        );
    }
    if line.fit.exact < 0.99 && src.script.iter().any(|wide| !wide) {
        let (expanded, cut) = words::expand(&src, &line.fit.face, faces, split);
        if !expanded.is_empty() {
            attempt(line, area, reference, background, &src, expanded, cut);
        }
    } else if line.fit.exact < 0.94
        && src.chars.iter().copied().all(wide)
        && let Some(refined) = Source::new(line, area, reference)
        && let Some(candidates) = words::variable_cjk(&refined, &line.fit.face, faces)
    {
        let cut = candidates.len();
        attempt(line, area, reference, background, &refined, candidates, cut);
    }
}

/// A rejected inline icon may have biased the whole-line search window.
/// Verify physical CJK pitch again after removing it from the OCR sequence.
pub(super) fn retry_han(line: &mut Line, area: Rect, reference: &RgbImage, background: &RgbImage) {
    let Some(src) = Source::new(line, area, reference) else {
        return;
    };
    if !src.chars.iter().copied().all(wide) || line.fit.runs.len() > 16 {
        return;
    }
    let mut choices = vec![];
    for run in &line.fit.runs {
        let item = (run.face.clone(), line.fit.baseline + run.dy);
        if !choices.contains(&item) {
            choices.push(item)
        }
    }
    let prior = choices.len();
    for (i, pair) in line.fit.positions.windows(3).enumerate() {
        let stride = (pair[2] - pair[0]) / 2.;
        if (pair[1] - pair[0] - stride).abs() > 0.6 {
            continue;
        }
        let (face, dy) = super::objects::style(&line.fit, i);
        let distance = (face.size - stride.round()).abs();
        if !(0.8..=3.).contains(&distance) {
            continue;
        }
        let mut new = face.clone();
        new.size = stride.round();
        let item = (new, line.fit.baseline + dy);
        if !choices.contains(&item) {
            choices.push(item)
        }
    }
    if choices.len() > prior {
        let count = choices.len();
        attempt(line, area, reference, background, &src, choices, count);
    }
}

fn attempt(
    line: &mut Line,
    area: Rect,
    reference: &RgbImage,
    background: &RgbImage,
    src: &Source<'_>,
    mut faces: Vec<(Face, i32)>,
    split: usize,
) {
    let Some(mut points) = align(src, &faces, split) else {
        return;
    };
    let mut counts = vec![0; faces.len()];
    for p in &points {
        counts[p.face] += 1
    }
    let primary = (0..if split == 0 { faces.len() } else { split })
        .max_by_key(|&i| counts[i])
        .unwrap();
    // Several small SimSun sizes share bitmap strikes. The Latin run's em
    // size can distinguish identical Chinese outlines at different bearings.
    if matches!(faces[primary].0.family.as_str(), "SimSun" | "NSimSun") {
        normalize_bitmap_strikes(src, &mut faces, &mut points, primary, split);
    }
    let (face, base) = &faces[primary];
    let mut positions = line.fit.positions.clone();
    for p in &points {
        positions[p.idx] = p.pen
    }
    let mut runs = spans(src, &faces, &points, *base, &positions, false);
    let old = line.fit.error;
    let (mut exact, mut sim, mut err, _) = recompose(src, background, &runs, &positions, *base);
    if exact < 1.0 {
        let mut prediction = background.clone();
        paint_runs(
            &mut prediction,
            area,
            &src.chars,
            &positions,
            *base,
            &runs,
            None,
            false,
        );
        let mut updated = points.clone();
        polish(src, &faces, split, &mut updated, &prediction);
        let mut measured = positions.clone();
        for p in &updated {
            measured[p.idx] = p.pen
        }
        let trial = spans(src, &faces, &updated, *base, &measured, false);
        let score = recompose(src, background, &trial, &measured, *base);
        if score.2 < err {
            points = updated;
            runs = trial;
            positions = measured;
            (exact, sim, err, _) = score;
        }
    }
    let mut shaped = false;
    if exact < 1.0
        && let Some(clusters) = words::cluster_samples(src, &faces, &points)
    {
        let shaped_runs = spans(src, &faces, &clusters, *base, &positions, true);
        let mut joined = background.clone();
        paint_runs_shaped(
            &mut joined,
            area,
            &src.chars,
            &positions,
            *base,
            &shaped_runs,
            None,
            false,
            true,
        );
        let score = pixel_scores_image(&joined, reference, background);
        if score.2 < err {
            shaped = true;
            runs = shaped_runs;
            (exact, sim, err, _) = score;
        }
    }
    if !(exact > line.fit.exact && err < old) {
        return;
    }
    let first = points[0].pen;
    let last = points.last().unwrap();
    let advance = last.pen + last.advance - first;
    let mut tracking = vec![];
    for pair in points.windows(2) {
        if pair[1].idx == pair[0].idx + 1
            && pair[1].face == pair[0].face
            && src.script[pair[0].idx]
            && src.script[pair[1].idx]
        {
            let step = pair[1].pen - pair[0].pen - pair[0].advance;
            if step.abs() <= src.em * 0.15 {
                tracking.push(step)
            }
        }
    }
    let tracking = if tracking.is_empty() {
        0.
    } else {
        median(tracking)
    };
    let tracking = if tracking.abs() > face.size * 0.3 {
        0.
    } else {
        tracking
    };
    let primary_lut = runs
        .iter()
        .find(|r| r.face == *face)
        .map(|r| r.lut)
        .unwrap_or(line.fit.lut);
    let f = &mut line.fit;
    f.shaped = shaped;
    f.runs = runs;
    f.foreground = primary_lut[255];
    f.lut = primary_lut;
    f.face = face.clone();
    f.baseline = *base;
    f.x = first;
    f.advance = advance;
    f.tracking = tracking;
    f.positions = positions;
    f.subpixel = face.subpixel();
    f.exact = exact;
    f.error = err;
    f.similarity = sim;
}

fn normalize_bitmap_strikes(
    src: &Source<'_>,
    faces: &mut [(Face, i32)],
    points: &mut [Sample],
    primary: usize,
    split: usize,
) {
    let latin: Vec<_> = points
        .iter()
        .filter(|p| p.face >= split && src.chars[p.idx].is_ascii_alphanumeric())
        .map(|p| faces[p.face].0.size)
        .collect();
    if latin.len() < 2 {
        return;
    }
    let size = median(latin);
    if (size - faces[primary].0.size).abs() > 1. {
        return;
    }
    let face = Face {
        size,
        ..faces[primary].0.clone()
    };
    let mut updated = points.to_vec();
    let mut votes = Vec::new();
    for (old, new) in points.iter().zip(&mut updated) {
        if old.face >= split {
            continue;
        }
        let (pen, phase) = phase_at(old.pen, faces[old.face].0.subpixel());
        let reference = glyph(&faces[old.face].0, src.chars[old.idx], phase);
        if faces[old.face].0.weight != face.weight {
            let base = glyph(&faces[old.face].0, src.chars[old.idx], 0.);
            if reference.mask == base.mask
                && base.mask.as_raw().iter().all(|&a| matches!(a, 0 | 255))
            {
                new.pen = f64::from(pen + reference.left - base.left);
            }
            continue;
        }
        let trial = glyph(&face, src.chars[old.idx], 0.);
        if !trial.mask.as_raw().iter().all(|&a| matches!(a, 0 | 255)) {
            if old.face == primary {
                return;
            }
            continue;
        }
        if reference.mask == trial.mask {
            new.pen = f64::from(pen + reference.left - trial.left);
            new.baseline = old.baseline + reference.top - trial.top;
        } else {
            // A sparse isolated ideograph may fit by thresholding a different
            // antialiased face. Prefer a matching bitmap from this line.
            let x = nearest(old.pen) + trial.left - src.area.x;
            let y = faces[primary].1 + trial.top - src.area.y;
            if !trial.mask.enumerate_pixels().all(|(dx, dy, m)| {
                let expected = if m[0] != 0 { src.fg } else { src.bg };
                src.reference
                    .get_pixel_checked((x + dx as i32) as u32, (y + dy as i32) as u32)
                    .is_some_and(|p| p.0 == expected)
            }) {
                if old.face == primary {
                    return;
                }
                continue;
            }
            new.pen = f64::from(nearest(old.pen));
            new.baseline = faces[primary].1;
        }
        new.face = primary;
        new.advance = trial.advance;
        votes.push(new.baseline as f64);
    }
    if votes.is_empty() {
        return;
    }
    faces[primary] = (face, median(votes).round() as i32);
    points.copy_from_slice(&updated);
}

/// Offsets on a successfully matched line give stronger evidence for blank
/// spaces than a CTC decoder. Only alter separators at script boundaries and
/// leave the non-space characters' exact physical positions untouched.
pub(super) fn recover_spaces(line: &mut Line) {
    let old: Vec<_> = line.text().chars().collect();
    let f = &mut line.fit;
    if old.len() < 2 || f.positions.len() != old.len() {
        return;
    }
    let ids: Vec<usize> = (0..old.len())
        .filter(|&i| !old[i].is_whitespace())
        .collect();
    if ids.len() < 2 {
        return;
    }
    let face = |i| {
        f.runs
            .iter()
            .find(|r| r.start <= i && i < r.end)
            .map_or(&f.face, |r| &r.face)
    };
    let latin = ids
        .iter()
        .copied()
        .find(|&i| old[i].is_ascii_alphanumeric())
        .map(face);
    let bitmap = matches!(f.face.family.as_str(), "SimSun" | "NSimSun") && f.face.size <= 18.;
    let mut letters = String::new();
    let mut xs = Vec::new();
    let mut map = vec![0; old.len() + 1];
    for (j, &i) in ids.iter().enumerate() {
        if j > 0 {
            let prev = ids[j - 1];
            let left = old[prev];
            let right = old[i];
            let gap = f.positions[i] - f.positions[prev] - glyph(face(prev), left, 0.).advance;
            let mut blanks: Vec<_> = old[prev + 1..i].to_vec();
            let cross = wide(left)
                || wide(right)
                || left == '/' && right.is_ascii_digit()
                || right == '/' && left.is_ascii_digit()
                || "•·".contains(left)
                || "•·".contains(right)
                || face(prev) != face(i);
            let spacer = if wide(left) && wide(right) {
                latin.unwrap_or_else(|| face(i))
            } else if wide(left) {
                face(i)
            } else {
                face(prev)
            };
            let space = spacing(spacer);
            let track = if !bitmap && f.tracking.abs() < 0.8 {
                f.tracking
            } else {
                0.
            };
            // An aliased strike can move by a whole device pixel at a weight
            // boundary, plus up to half a pixel of phase quantisation.
            let tolerance = if bitmap { 1.5 } else { 0.8 };
            if cross
                && blanks.len() <= 1
                && space > 2.
                && !line.icons.iter().any(|a| a.at > prev && a.at <= i)
            {
                if (gap - track).abs() < tolerance {
                    blanks.clear();
                } else if [
                    space,
                    spacing(face(prev)),
                    spacing(face(i)),
                    spacing(&f.face),
                ]
                .iter()
                .any(|&w| (gap - track * 2. - w).abs() < tolerance)
                {
                    blanks = vec![' '];
                } else if [f.face.size, face(prev).size, face(i).size]
                    .iter()
                    .any(|size| (gap - track * 2. - size).abs() < tolerance)
                {
                    blanks = vec!['\u{3000}'];
                }
            }
            for (k, &ch) in blanks.iter().enumerate() {
                xs.push(
                    f.positions[i]
                        - (blanks.len() - k) as f64
                            * if ch == '\u{3000}' { f.face.size } else { space },
                );
                letters.push(ch);
            }
        }
        for item in &mut map[if j == 0 { 0 } else { ids[j - 1] + 1 }..=i] {
            *item = xs.len();
        }
        letters.push(old[i]);
        xs.push(f.positions[i]);
    }
    for item in &mut map[ids[ids.len() - 1] + 1..] {
        *item = xs.len()
    }
    if letters != line.reading.text {
        for icon in &mut line.icons {
            icon.at = map[icon.at.min(old.len())]
        }
        for u in &mut line.underlines {
            u.start = map[u.start.min(old.len())];
            u.end = map[u.end.min(old.len())];
        }
        for run in &mut f.runs {
            run.start = map[run.start];
            run.end = map[run.end];
        }
        f.runs.retain(|r| r.end > r.start);
        f.positions = xs;
        line.reading.text = letters;
        line.reading.centers.clear();
        line.reading.scores.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{model::Reading, pixels::linear_lut};

    #[test]
    fn numeric_marks_require_the_width_and_colour_of_the_surrounding_digits() {
        if !["Arial", "Microsoft YaHei"]
            .iter()
            .all(|name| families().iter().any(|(n, _)| n == name))
        {
            return;
        }
        let area = Rect::new(0, 0, 112, 36);
        let paper = [33, 36, 44];
        let blank = RgbImage::from_pixel(112, 36, Rgb(paper));
        let latin = Face::new("Arial", 17., 700, 12);
        let han = Face::new("Microsoft YaHei", 17., 400, 12);
        let style = |start, end, face: &Face| StyleRun {
            start,
            end,
            face: face.clone(),
            dy: 0,
            subpixel: true,
            lut: linear_lut(paper, [224, 182, 140]),
        };
        for (symbol, full) in [(':', '：'), ('/', '／'), ('.', '．')] {
            let right = ['2', '1', symbol, '4', '7'];
            let mut x = 8.25_f64;
            let pens: Vec<_> = right
                .iter()
                .map(|&ch| {
                    let xt = (4. * x).round() / 4.;
                    x += glyph(&latin, ch, 0.).advance;
                    xt
                })
                .collect();
            let mut expected = blank.clone();
            paint_runs(
                &mut expected,
                area,
                &right,
                &pens,
                25,
                &[style(0, 5, &latin)],
                None,
                false,
            );
            let mut input = Line {
                reading: Reading {
                    text: format!("21{full}47"),
                    ..Default::default()
                },
                fit: Fit {
                    face: latin.clone(),
                    positions: pens.clone(),
                    baseline: 25,
                    subpixel: true,
                    runs: vec![style(0, 2, &latin), style(2, 3, &han), style(3, 5, &latin)],
                    ..Default::default()
                },
                ..Default::default()
            };
            input.fit.positions[2] -= 1.;
            let mut intentional = input.clone();
            for pen in &mut intentional.fit.positions[3..] {
                *pen += 11.
            }
            verify_numeric_marks(&mut intentional, area, &expected, &blank);
            assert_eq!(intentional.text(), input.text());
            let mut different = input.clone();
            different.fit.runs[2].lut[255] = [240, 0, 0];
            verify_numeric_marks(&mut different, area, &expected, &blank);
            assert_eq!(different.text(), input.text());
            verify_numeric_marks(&mut input, area, &expected, &blank);
            assert_eq!(input.text(), right.iter().collect::<String>());
            assert_eq!(input.fit.exact, 1.);
            assert_eq!(input.fit.runs.len(), 1);
            assert_eq!(input.fit.positions, pens);
        }
    }

    #[test]
    fn separated_single_digits_share_probes_but_keep_independent_pens() {
        if !["Microsoft YaHei", "Arial", "Verdana"]
            .iter()
            .all(|key| families().iter().any(|(name, _)| name == key))
        {
            return;
        }
        let area = Rect::new(0, 0, 202, 40);
        let bg = [249; 3];
        let fg = [43; 3];
        let text = "今天3件昨日8件";
        let han = Face::new("Microsoft YaHei", 18., 400, 113);
        for (family, size) in [("Arial", 14.), ("Verdana", 16.)] {
            let latin = Face::new(family, size, 400, 113);
            let mut img = RgbImage::from_pixel(202, 40, Rgb(bg));
            let pens = vec![8., 26., 49., 65., 83., 101., 124.5, 141.];
            for (ch, &x) in text.chars().zip(&pens) {
                let face = if wide(ch) { &han } else { &latin };
                let (mask, over) = row_overlaps(area, face, &[ch], &[x], 26, true);
                paint(&mut img, &mask, &linear_lut(bg, fg), None, &over);
            }
            let line = Line {
                bg,
                fg,
                reading: Reading {
                    text: text.into(),
                    ..Default::default()
                },
                fit: Fit {
                    face: han.clone(),
                    positions: pens.clone(),
                    baseline: 26,
                    ..Default::default()
                },
                ..Default::default()
            };
            let src = Source::new(&line, area, &img).unwrap();
            let (faces, split) = words::expand(&src, &han, vec![(han.clone(), 26)], 1);
            assert!(
                faces[split..]
                    .iter()
                    .any(|(f, _)| f.family == family && f.size == size),
                "{faces:?}"
            );
            assert_eq!(src.offsets, pens);
        }
    }

    #[test]
    fn separates_numerals_from_cjk_and_restores_measured_spaces() {
        if !["Microsoft YaHei", "Arial"]
            .iter()
            .all(|key| families().iter().any(|(name, _)| name == key))
        {
            return;
        }
        let area = Rect::new(0, 0, 200, 38);
        let bg = [255; 3];
        let fg = [33; 3];
        let blank = RgbImage::from_pixel(200, 38, Rgb(bg));
        let mut img = blank.clone();
        let han = Face::new("Microsoft YaHei", 16., 400, 12);
        let latin = Face::new("Arial", 16., 400, 12);
        let lut = linear_lut(bg, fg);
        let clock = "版本 2026 更新";
        let mut pens = vec![];
        let mut x = 8.;
        for ch in clock.chars() {
            let face = if wide(ch) { &han } else { &latin };
            if !ch.is_whitespace() {
                let (mask, over) = row_overlaps(area, face, &[ch], &[x], 25, true);
                paint(&mut img, &mask, &lut, None, &over);
                pens.push(x.round());
            }
            x += glyph(face, ch, 0.).advance;
        }
        let mut line = Line {
            bg,
            fg,
            reading: Reading {
                text: clock.replace(' ', ""),
                ..Default::default()
            },
            fit: Fit {
                face: han,
                positions: pens,
                baseline: 25,
                ..Default::default()
            },
            ..Default::default()
        };
        recover(&mut line, area, &img, &blank, false);
        assert!(line.fit.exact > 0.99, "{}", line.fit.exact);
        assert!(line.fit.runs.iter().any(|r| r.face.family == "Arial"));
        recover_spaces(&mut line);
        assert_eq!(line.text(), clock);
        assert_eq!(line.fit.positions.len(), clock.chars().count());
        let mut proof = blank.clone();
        paint_runs(
            &mut proof,
            area,
            &clock.chars().collect::<Vec<_>>(),
            &line.fit.positions,
            line.fit.baseline,
            &line.fit.runs,
            None,
            false,
        );
        assert_eq!(img, proof);
        assert_eq!(
            replacement_face(&line.fit, 3, '书').family,
            "Microsoft YaHei"
        );
    }
}
