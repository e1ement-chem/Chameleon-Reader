//! Fit installed Windows fonts to the ink using shape correlation followed by
//! an RGB error search. Coordinates are physical pixel pen origins.
use crate::model::{Face, Fit, Line, Lut, Reading, Rect};
use crate::pixels::{colorize, crop, learn_lut, linear_lut, pixel_scores, place, row_mask};
use crate::raster::{DEFAULT_FONT, Glyph, families, glyph, glyphs, phase_at};
use image::{Rgb, RgbImage};
use std::collections::{HashMap, HashSet};
#[cfg(test)]
mod bench;
mod correlation;
#[cfg(test)]
#[path = "../tests/fonts/regression.rs"]
mod font_regression;
mod indexed;
#[cfg(test)]
mod pack;
#[path = "fitting/refine.rs"]
mod refine;
pub(crate) use refine::{hinted_separate, hinted_widths};

const COMMON_ZH: &[&str] = &[
    "Microsoft YaHei",
    "SimSun",
    "DengXian",
    "SimHei",
    "KaiTi",
    "FangSong",
    "Microsoft YaHei UI",
    "MiSans",
    "STSong",
    "STKaiti",
    "STFangsong",
    "Microsoft JhengHei",
    "YouYuan",
    "STXihei",
    "NSimSun",
    "Noto Sans SC",
    "Source Han Sans SC",
];
const COMMON_EN: &[&str] = &[
    "Arial",
    "Calibri",
    "Segoe UI",
    "Microsoft YaHei",
    "Times New Roman",
    "Consolas",
    "Tahoma",
    "Verdana",
    "Cambria",
    "DengXian",
    "SimSun",
    "Segoe UI Variable Text",
];

pub fn han(ch: char) -> bool {
    matches!(ch as u32,0x3400..=0x9fff|0x3041..=0x30ff|0xac00..=0xd7af|0x20000..)
}
pub fn wide(ch: char) -> bool {
    han(ch)
        || matches!(ch as u32,0x1100..=0x115f|0x2329..=0x232a|0x2e80..=0x303e|
        0x3100..=0x33ff|0xa000..=0xa4cf|0xf900..=0xfaff|0xfe10..=0xfe19|0xfe30..=0xfe6f|
        0xff01..=0xff60|0xffe0..=0xffe6|0x1f300..=0x1faff)
}
fn units(ch: char) -> f64 {
    if wide(ch) {
        1.
    } else if " ilIj.,'!:;|".contains(ch) {
        0.28
    } else if "MWmw@".contains(ch) {
        0.84
    } else {
        0.58
    }
}
fn anchors(chars: &[char]) -> Vec<usize> {
    let mut pool: Vec<_> = (0..chars.len())
        .filter(|&i| han(chars[i]) && !"一二三十了上工人入大小个门口日".contains(chars[i]))
        .collect();
    if pool.is_empty() {
        pool.extend(
            (0..chars.len()).filter(|&i| chars[i].is_alphanumeric() && !"1Ilit".contains(chars[i])),
        );
    }
    if pool.is_empty() {
        pool.extend((0..chars.len()).filter(|&i| !chars[i].is_whitespace()));
    }
    let n = pool.len();
    let mut indices = Vec::new();
    if n > 0 {
        for j in [0, n / 2, n - 1, n / 3, n * 2 / 3] {
            if !indices.iter().any(|&i| chars[i] == chars[pool[j]]) {
                indices.push(pool[j]);
                if indices.len() == 3 {
                    break;
                }
            }
        }
    }
    indices
}

pub(crate) fn median(mut values: Vec<f64>) -> f64 {
    values.sort_unstable_by(f64::total_cmp);
    let n = values.len();
    if n == 0 {
        0.
    } else {
        (values[(n - 1) / 2] + values[n / 2]) / 2.
    }
}

/// Integral squared intensity keeps normalization O(1) per trial. Dot products
/// accumulate a full scanline of candidate positions together for vectorization.
pub(crate) struct Signal {
    stride: usize,
    rows: usize,
    values: Vec<f32>,
    sq: Vec<f64>,
}
impl Signal {
    pub(crate) fn new(w: usize, mut values: Vec<f32>) -> Self {
        let h = values.len() / w;
        let mut sq = vec![0.; (w + 1) * (h + 1)];
        for y in 0..h {
            let mut sum = 0.;
            for x in 0..w {
                let a = values[y * w + x] as f64;
                sum += a * a;
                sq[(y + 1) * (w + 1) + x + 1] = sq[y * (w + 1) + x + 1] + sum;
            }
        }
        values.resize(values.len() + correlation::PADDING, 0.);
        Self {
            stride: w,
            rows: h,
            values,
            sq,
        }
    }
}

fn usable_families(cjk: bool, probes: &[char]) -> Vec<String> {
    let common = if cjk { COMMON_ZH } else { COMMON_EN };
    let available = families();
    let names = common
        .iter()
        .copied()
        .chain(available.iter().map(|(name, _)| name.as_str()));
    let mut seen = HashSet::new();
    // Fallback for the conventional size sweep, including cold starts. The
    // indexed search independently checks the actual anchors for every face.
    names
        .filter(|name| seen.insert(*name) && available.iter().any(|(n, _)| n == name))
        .filter(|name| {
            crate::raster::nominal_ids(name, 400, probes).is_some_and(|ids| !ids.contains(&0))
        })
        .map(String::from)
        .collect()
}

type RankKey = (String, u64, i32, i32, u64);
// One line can receive several OCR transcripts. They often differ only in
// punctuation or whitespace. Reuse glyph bitmaps when the probes agree,
// and numeric scores only when their sampled origins are also identical.
// This cache lives strictly inside one fit, never across unrelated crops.
#[derive(Default)]
struct TrialRanks {
    values: HashMap<RankKey, RankedGlyphs>,
    bytes: usize,
    share: bool,
    probes: Vec<char>,
    origins: Vec<u64>,
    cjk: bool,
}

struct RankedGlyphs {
    score: Option<f64>,
    templates: Vec<Glyph>,
}

impl TrialRanks {
    const MAX_TEMPLATE_BYTES: usize = 6 * 1024 * 1024;
    fn prepare(&mut self, s: &Samples<'_>) {
        let origins = s
            .ids
            .iter()
            .map(|&i| s.origins[i].to_bits())
            .collect::<Vec<_>>();
        if self.probes != s.probes {
            self.values.clear();
            self.bytes = 0;
            self.probes.clone_from(&s.probes);
        } else if self.origins != origins || self.cjk != s.cjk {
            for hit in self.values.values_mut() {
                hit.score = None;
            }
        }
        self.origins = origins;
        self.cjk = s.cjk;
    }
}

struct Samples<'a> {
    rankings: std::cell::RefCell<TrialRanks>,
    line: &'a Line,
    chars: Vec<char>,
    area: Rect,
    margin: i32,
    ids: Vec<usize>,
    probes: Vec<char>,
    reference: RgbImage,
    signal: Signal,
    cjk: bool,
    rgb: bool,
    step: f64,
    estimate: f64,
    origins: Vec<f64>,
}

#[derive(Clone, Copy)]
struct Observation {
    i: usize,
    score: f64,
    x: f64,
    base: i32,
}

impl<'a> Samples<'a> {
    fn new(line: &'a Line, source: &RgbImage, text: &str) -> Self {
        let r = line.ink;
        let margin = r.h.clamp(12, 240);
        let area = r.pad(margin, margin);
        let mut reference = RgbImage::from_pixel(area.w as u32, area.h as u32, Rgb(line.bg));
        for (x, y, m) in line.erase.enumerate_pixels() {
            if m[0] > 0 {
                let (px, py) = (x as i32 + r.x, y as i32 + r.y);
                if let Some(color) = source.get_pixel_checked(px as u32, py as u32) {
                    reference.put_pixel(x + margin as u32, y + margin as u32, *color);
                }
            }
        }
        let strength: Vec<f32> = reference
            .pixels()
            .map(|pix| {
                (pix[0].abs_diff(line.bg[0]) as f32)
                    + (pix[1].abs_diff(line.bg[1]) as f32)
                    + (pix[2].abs_diff(line.bg[2]) as f32)
            })
            .collect();
        let peak = strength.iter().copied().fold(1., f32::max);
        let mut channels = [0, 1, 2];
        channels.sort_by_key(|&i| line.bg[i].abs_diff(line.fg[i]));
        let [_, a, b] = channels;
        let ca = line.bg[a].abs_diff(line.fg[a]).max(10) as f64;
        let cb = line.bg[b].abs_diff(line.fg[b]).max(10) as f64;
        let (mut chroma, mut n) = (0., 0.);
        for (pix, &s) in reference.pixels().zip(&strength) {
            if s > 0.08 * peak {
                chroma += (pix[a].abs_diff(line.bg[a]) as f64 / ca
                    - pix[b].abs_diff(line.bg[b]) as f64 / cb)
                    .abs();
                n += 1.;
            }
        }
        let rgb = chroma > 0.043 * n;
        let signal = Signal::new(area.w as usize, strength);
        let chars: Vec<char> = text.chars().collect();
        let cjk = chars.iter().copied().any(han);
        let ids = anchors(&chars);
        let probes = ids.iter().map(|&i| chars[i]).collect();
        let discount = if chars.last().is_some_and(|&c| "。，、：；”！？".contains(c)) {
            0.55
        } else {
            0.
        };
        let step =
            f64::from(r.w) / (chars.iter().copied().map(units).sum::<f64>() - discount).max(0.25);
        let mut so_far = 0f64;
        let origins = chars
            .iter()
            .map(|&ch| {
                let pen = f64::from(margin) + so_far * step;
                so_far += units(ch);
                pen
            })
            .collect();
        let mut estimate = f64::from(r.h) * if cjk { 1.05 } else { 1.35 };
        if (estimate * 0.78..=estimate * 1.28).contains(&step) {
            estimate = 0.3 * estimate + 0.7 * step;
        }
        Self {
            line,
            rankings: Default::default(),
            chars,
            area,
            margin,
            ids,
            probes,
            reference,
            signal,
            cjk,
            rgb,
            step,
            estimate,
            origins,
        }
    }

    fn match_glyph(&self, g: &Glyph, x: f64, slack: i32, baseline: Option<i32>) -> (f64, f64, i32) {
        let w = g.w();
        let h = g.h();
        if w <= 0 || h <= 0 {
            return (0., x, 0);
        }
        let x0 = ((x + f64::from(g.left - slack)) as i32).max(0);
        let x1 = ((x + f64::from(g.left + w + slack)).ceil() as i32).min(self.area.w);
        let y_slack = (self.line.ink.h / 4).max(3);
        let (y0, y1) = if let Some(base) = baseline {
            (
                (base + g.top - 1).max(0),
                (base + g.top + h + 1).min(self.area.h),
            )
        } else {
            (
                (self.margin - y_slack).max(0),
                (self.margin + self.line.ink.h + y_slack).min(self.area.h),
            )
        };
        if x1 - x0 < w || y1 - y0 < h {
            return (0., x, 0);
        }
        let mono: Vec<f32> = g
            .mask
            .pixels()
            .map(|p| {
                ((4899 * u32::from(p[0]) + 9617 * u32::from(p[1]) + 1868 * u32::from(p[2]) + 8192)
                    >> 14) as f32
            })
            .collect();
        let (q, px, py) = self.signal.correlate(
            &mono,
            w as usize,
            (x0 as usize, y0 as usize, x1 as usize, y1 as usize),
        );
        (q, (px - g.left) as f64, py - g.top)
    }

    fn rank(&self, face: &Face, phase: f64) -> f64 {
        let key = (
            face.family.clone(),
            face.size.to_bits(),
            face.weight,
            face.mode,
            phase.to_bits(),
        );
        let mut ranks = self.rankings.borrow_mut();
        if let Some(hit) = ranks.values.get_mut(&key) {
            if let Some(q) = hit.score {
                return q;
            }
            if !hit.templates.is_empty() {
                let q = self.measure_rank(&hit.templates);
                hit.score = Some(q);
                return q;
            }
        }
        let templates = glyphs(face, &self.probes, phase);
        let score = self.measure_rank(&templates);
        let keep = ranks.share && ranks.bytes < TrialRanks::MAX_TEMPLATE_BYTES;
        let templates = if keep {
            let size = templates
                .iter()
                .map(|g| std::mem::size_of::<Glyph>() + g.mask.len())
                .sum::<usize>();
            if ranks.bytes + size <= TrialRanks::MAX_TEMPLATE_BYTES {
                ranks.bytes += size;
                templates
            } else {
                vec![]
            }
        } else {
            vec![]
        };
        ranks.values.insert(
            key,
            RankedGlyphs {
                score: Some(score),
                templates,
            },
        );
        score
    }

    fn measure_rank(&self, gs: &[Glyph]) -> f64 {
        if gs.len() != self.ids.len()
            || gs.is_empty()
            || gs.iter().any(|g| !g.present || g.h() == 0)
        {
            return 0.;
        }
        let h = f64::from(self.line.ink.h);
        let slack = ((h * if self.cjk { 0.72 } else { 1.35 }).round_ties_even() as i32).max(4);
        let mut scores = [0.; 3];
        let mut bases = [0; 3];
        for (k, (&idx, g)) in self.ids.iter().zip(gs).enumerate() {
            if f64::from(g.h()) > h * 1.4 + 2. {
                return 0.;
            }
            (scores[k], _, bases[k]) = self.match_glyph(g, self.origins[idx], slack, None);
        }
        let n = gs.len();
        let scores = &mut scores[..n];
        let high = scores.iter().copied().fold(0., f64::max);
        let mut count = n;
        if n == 3 {
            let low = (0..n)
                .min_by(|&a, &b| scores[a].total_cmp(&scores[b]))
                .unwrap();
            if high - scores[low] > 0.08 {
                let other = scores.iter().sum::<f64>() - scores[low];
                scores[low] = 0.25 * scores[low] + 0.75 * other * 0.5;
                bases.swap(low, n - 1);
                count -= 1;
            }
        }
        let bases = &bases[..count];
        let spread = bases.iter().max().unwrap() - bases.iter().min().unwrap();
        (scores.iter().sum::<f64>() + high * 0.4) / (n as f64 + 0.4)
            - (spread as f64 * 0.006).min(0.05)
    }
}

struct Ranking<'a> {
    samples: &'a Samples<'a>,
    scores: Vec<(Face, f64)>,
    slots: HashMap<(String, u64, i32, i32), usize>,
}
impl<'a> Ranking<'a> {
    fn new(samples: &'a Samples<'a>) -> Self {
        Self {
            samples,
            scores: Vec::new(),
            slots: HashMap::new(),
        }
    }
    fn test(&mut self, face: Face) -> usize {
        let key = (
            face.family.clone(),
            face.size.to_bits(),
            face.weight,
            face.mode,
        );
        if let Some(&i) = self.slots.get(&key) {
            return i;
        }
        let i = self.scores.len();
        let score = self.samples.rank(&face, 0.);
        self.scores.push((face, score));
        self.slots.insert(key, i);
        i
    }
    fn leaders(&self, count: usize) -> Vec<Face> {
        let mut sorted: Vec<_> = self.scores.iter().collect();
        sorted.sort_by(|a, b| b.1.total_cmp(&a.1));
        sorted
            .into_iter()
            .take(count)
            .map(|a| a.0.clone())
            .collect()
    }
    fn best(&self) -> f64 {
        self.scores.iter().map(|p| p.1).fold(0., f64::max)
    }
}

impl Samples<'_> {
    fn shortlist(&self, prior: &[Face], deep: bool) -> Vec<Face> {
        let h = self.line.ink.h as f64;
        let n = self.estimate;
        let low = (n * 0.88)
            .min(h * if self.cjk { 0.90 } else { 0.86 })
            .floor()
            .max(5.) as i32;
        let high = ((n * 1.13)
            .max(h * if self.cjk { 1.26 } else { 1.55 })
            .ceil()
            + 1.)
            .min(180.) as i32;
        let mut sizes: Vec<i32> = (low..=high)
            .step_by(((high - low) / 14).max(1) as usize)
            .collect();
        // A short label may have no ascenders; some full-width typefaces
        // use just sixty percent of their em for ink. The horizontal
        // advance remains informative even when height is a poor estimate.
        if self.cjk
            && self.chars.iter().copied().all(wide)
            && (h * 0.70..=h * 1.9).contains(&self.step)
        {
            let measured = self.step.round_ties_even() as i32;
            sizes.extend((measured - 1).max(5)..=(measured + 1).min(180));
        }
        // Compression noise and pale shadows can inflate the outside
        // rectangle by more than the entire size search range. Add sizes
        // derived from the darker stroke band; the original samples still
        // decide the winner. Never narrow the ordinary set of candidates.
        if self.cjk && self.ids.len() >= 2 && deep {
            let contrast = self
                .line
                .bg
                .iter()
                .zip(self.line.fg)
                .map(|(&a, b)| a.abs_diff(b))
                .max()
                .unwrap_or(0);
            if contrast >= 42 {
                let mut first = i32::MAX;
                let mut last = 0;
                for (y, row) in self.reference.rows().enumerate() {
                    if row
                        .filter(|p| (0..3).any(|c| p[c].abs_diff(self.line.bg[c]) > contrast / 6))
                        .take(2)
                        .count()
                        == 2
                    {
                        first = first.min(y as i32);
                        last = y as i32;
                    }
                }
                let body = last - first + 1;
                if body >= 5 && body + 3 <= self.line.ink.h {
                    sizes.extend((body - 1).max(5)..=(body + 3).min(180));
                }
            }
        }
        for x in [n, self.step, h, h + 1., h + 2., h + 3., h + 4.] {
            if (f64::from(low - 1)..=f64::from(high + 1)).contains(&x) {
                sizes.push(x.round_ties_even() as i32);
            }
        }
        sizes.sort_unstable();
        sizes.dedup();
        sizes.sort_by(|&x, &y| (x as f64 - n).abs().total_cmp(&(y as f64 - n).abs()));
        if sizes.is_empty() {
            sizes.push(n.round_ties_even().clamp(5., 180.) as i32);
        }
        let main = if self.rgb { [12, 13, 45] } else { [4, 5, 37] };
        let extra: &[i32] = if self.rgb {
            &[10, 11, 20, 23, 44]
        } else {
            &[1, 2, 3, 21, 22, 36, 112, 113, 145]
        };
        let mut cache = Ranking::new(self);
        for face in prior.iter().take(8) {
            cache.test(face.clone());
        }
        if cache.best() > 0.996 && !deep {
            return cache.leaders(3);
        }
        let names = usable_families(self.cjk, &self.probes);
        let common = if self.cjk { COMMON_ZH } else { COMMON_EN };
        let primary: Vec<_> = names
            .iter()
            .map(String::as_str)
            .filter(|n| common.contains(n))
            .collect();
        for &name in &primary {
            for &s in &sizes {
                for m in main {
                    cache.test(Face::new(name, s as f64, 400, m));
                }
            }
        }
        for &name in primary.iter().take(8) {
            for &s in sizes.iter().take(12) {
                for weight in [700, 300] {
                    for &m in main.iter().take(if weight == 700 { 3 } else { 2 }) {
                        cache.test(Face::new(name, s as f64, weight, m));
                    }
                }
            }
        }
        if deep || cache.best() < 0.959 {
            for name in &names {
                if primary.contains(&name.as_str()) {
                    continue;
                }
                for &s in &sizes {
                    for &m in &main[..2] {
                        cache.test(Face::new(name, s as f64, 400, m));
                    }
                }
            }
        }
        for face in cache.leaders(14) {
            for &mode in main.iter().chain(extra) {
                cache.test(Face {
                    mode,
                    ..face.clone()
                });
            }
        }
        if deep || cache.best() < 0.992 {
            for f in cache.leaders(26) {
                if !f.subpixel() {
                    continue;
                }
                for weight in [400, f.weight] {
                    let item = Face {
                        weight,
                        ..f.clone()
                    };
                    let i = cache.test(item.clone());
                    cache.scores[i].1 = cache.scores[i].1.max(self.rank(&item, 0.5));
                    if f.weight == 400 {
                        break;
                    }
                }
            }
        }
        // Half-pixel origins can suppress the correct bold face before the
        // ordinary shortlist. Sample every primary family directly at the
        // observed CJK pitch, rather than only the first few regular faces.
        if self.cjk && (cache.best() < 0.985 || deep) {
            for &name in &primary {
                for &s in sizes.iter().take(3) {
                    for weight in [400, 700, 300] {
                        for mode in main {
                            let face = Face::new(name, s as f64, weight, mode);
                            let i = cache.test(face.clone());
                            let q = self.rank(&face, 0.5);
                            cache.scores[i].1 = cache.scores[i].1.max(q);
                        }
                    }
                }
            }
        }
        if deep || cache.best() < 0.94 {
            let mut names: Vec<String> = Vec::new();
            for face in cache.leaders(40) {
                if !names.contains(&face.family) {
                    names.push(face.family);
                }
                if names.len() == 6 {
                    break;
                }
            }
            for name in names {
                for weight in [300, 400, 500, 600, 700] {
                    for &sz in sizes.iter().take(10) {
                        for mode in main {
                            cache.test(Face::new(&name, sz as f64, weight, mode));
                        }
                    }
                }
            }
            for face in cache.leaders(12) {
                if face.gdi() {
                    continue;
                }
                for ds in [-0.75, -0.5, -1. / 3., -0.25, 0.25, 1. / 3., 0.5, 0.75] {
                    let size = ((face.size + ds) * 10000.).round_ties_even() / 10000.;
                    cache.test(Face {
                        size,
                        ..face.clone()
                    });
                }
            }
        }
        let mut top = cache.leaders(if deep { 20 } else { 12 });
        if !self.cjk || cache.best() < 0.965 {
            // A single family often has a dozen almost identical aliases,
            // weights and native rendering modes. Keep other good families
            // in the RGB pass even if those aliases fill the shortlist.
            let mut names = HashSet::new();
            for face in cache.leaders(cache.scores.len()) {
                if !names.insert(face.family.clone()) {
                    continue;
                }
                if names.len() > if deep { 10 } else { 5 } {
                    break;
                }
                if !top.contains(&face) {
                    top.push(face);
                }
            }
        }
        if !top.is_empty() && !self.chars.iter().copied().all(han) {
            for &mode in &main[..2] {
                let natural = Face {
                    mode,
                    ..top[0].clone()
                };
                top.retain(|item| item != &natural);
                top.insert(0, natural);
            }
        }
        for face in top.iter().take(5).cloned().collect::<Vec<_>>() {
            let regular = Face {
                weight: 400,
                ..face
            };
            if !top.contains(&regular) {
                top.insert(3.min(top.len()), regular);
            }
        }
        top
    }

    fn score_line(
        &self,
        face: &Face,
        positions: &[f64],
        baseline: i32,
        sp: bool,
    ) -> (Lut, f64, f64, f64) {
        let raw = row_mask(self.area, face, &self.chars, positions, baseline, sp);
        let lut = learn_lut(&raw, &self.reference, self.line.bg, self.line.fg);
        let drawn = colorize(&raw, &lut);
        let (exact, similarity, error, _) = pixel_scores(&drawn, &self.reference, self.line.bg);
        (lut, exact, similarity, error)
    }

    /// Break near-ties in shape correlation using actual RGB channel errors.
    fn polish(&self, mut f: Fit) -> Fit {
        if f.positions.is_empty() || f.error < 0.0001 {
            return f;
        }
        let mut positions = f.positions.clone();
        let sp = f.face.subpixel();
        let step = if sp { 0.125 } else { 1. };
        let raw = row_mask(
            self.area,
            &f.face,
            &self.chars,
            &positions,
            f.baseline,
            f.subpixel,
        );
        let old = colorize(&raw, &f.lut);
        let mut bad = vec![false; self.area.w as usize];
        for (i, (a, b)) in old.pixels().zip(self.reference.pixels()).enumerate() {
            if a != b {
                bad[i % self.area.w as usize] = true;
            }
        }
        for (idx, &ch) in self.chars.iter().enumerate() {
            let x = positions[idx];
            let g = glyph(&f.face, ch, 0.);
            if g.w() == 0 {
                continue;
            }
            let local = Rect::new(
                x.floor() as i32 + g.left - 3,
                f.baseline + g.top - 2,
                g.w() + 7,
                g.h() + 4,
            )
            .intersect(self.area);
            if local.area() == 0 {
                continue;
            }
            let src = local.shifted(-self.area.x, -self.area.y);
            if !bad[src.x as usize..src.right() as usize].iter().any(|&v| v) {
                continue;
            }
            let reference = crop(&self.reference, src);
            let mut neighbours = Vec::with_capacity(6);
            let mut offsets = Vec::with_capacity(6);
            let adjacent = idx.saturating_sub(3)..(idx + 4).min(positions.len());
            for (i, &pen) in positions
                .iter()
                .enumerate()
                .take(adjacent.end)
                .skip(adjacent.start)
            {
                if i != idx {
                    neighbours.push(self.chars[i]);
                    offsets.push(pen);
                }
            }
            let base = row_mask(
                local,
                &f.face,
                &neighbours,
                &offsets,
                f.baseline,
                sp || f.subpixel,
            );
            let mut target = base.clone();
            let mut best_x = x;
            let mut best_err = u64::MAX;
            for j in 0..if sp { 10 } else { 3 } {
                for direction in [-1., 1.] {
                    let test_x = x + direction * j as f64 * step;
                    let (ix, phase) = phase_at(test_x, sp);
                    target.as_mut().copy_from_slice(base.as_raw());
                    place(
                        &mut target,
                        &glyph(&f.face, ch, phase),
                        ix - local.x,
                        f.baseline - local.y,
                    );
                    let mut err = 0;
                    for (raw, actual) in target.pixels().zip(reference.pixels()) {
                        for c in 0..3 {
                            err += u64::from(f.lut[raw[c] as usize][c].abs_diff(actual[c]));
                        }
                        if err >= best_err {
                            break;
                        }
                    }
                    if err < best_err {
                        best_x = test_x;
                        best_err = err;
                    }
                    if j == 0 || best_err == 0 {
                        break;
                    }
                }
                if best_err == 0 {
                    break;
                }
            }
            positions[idx] = best_x;
        }
        let subpixel = f.subpixel || (sp && positions.iter().any(|x| x.fract() != 0.));
        let (lut, exact, similarity, error) =
            self.score_line(&f.face, &positions, f.baseline, subpixel);
        if error < f.error {
            f.x = positions[0];
            f.advance = positions.last().unwrap() - f.x
                + glyph(&f.face, *self.chars.last().unwrap(), 0.).advance;
            f.positions = positions;
            f.subpixel = subpixel;
            f.lut = lut;
            f.foreground = f.lut[255];
            f.exact = exact;
            f.similarity = similarity;
            f.error = error;
        }
        f
    }

    fn resolve(&self, face: &Face, refine: bool) -> Option<Fit> {
        let gs: Vec<_> = self.chars.iter().map(|&ch| glyph(face, ch, 0.)).collect();
        let count = gs.len();
        if count == 0 {
            return None;
        }
        let mut accumulated = 0.;
        let prefix: Vec<_> = gs
            .iter()
            .map(|g| {
                let x = accumulated;
                accumulated += g.advance;
                x
            })
            .collect();
        let last = gs.last()?;
        let end = prefix[count - 1]
            + if last.w() > 0 {
                (last.left + last.w()) as f64
            } else {
                last.advance
            };
        let first = f64::from(self.margin - gs[0].left);
        let pitch = (f64::from(self.line.ink.w + gs[0].left) - end) / (count - 1).max(1) as f64;
        let offsets: Vec<_> = prefix
            .iter()
            .enumerate()
            .map(|(i, pen)| first + pen + i as f64 * pitch)
            .collect();
        let radius = (face.size * 0.42).round_ties_even().clamp(3., 24.) as i32;
        let mut observations = Vec::with_capacity(count);
        let mut hist: Vec<(i32, f64)> = Vec::new();
        for (i, g) in gs.iter().enumerate() {
            if g.w() == 0 || g.h() == 0 {
                continue;
            }
            let (score, x, base) = self.match_glyph(g, offsets[i], radius, None);
            observations.push(Observation { i, score, x, base });
            if let Some((_, w)) = hist.iter_mut().find(|(y, _)| *y == base) {
                *w += score.powi(6);
            } else {
                hist.push((base, score.powi(6)));
            }
        }
        // Resolve ties in favour of the first observed baseline.
        let (baseline, _) = hist.into_iter().rev().max_by(|a, b| a.1.total_cmp(&b.1))?;
        if baseline == 0 {
            return None;
        }
        let mut subpixel = false;
        if refine
            && face.subpixel()
            && (observations.iter().any(|o| o.score < 0.978)
                || (pitch - pitch.round_ties_even()).abs() > 0.12)
        {
            for obs in &mut observations {
                if obs.score > 0.995 && obs.base == baseline {
                    continue;
                }
                for phase in [0.25, 0.5, 0.75, 0.125, 0.375, 0.625, 0.875] {
                    let g = glyph(face, self.chars[obs.i], phase);
                    let (q, x, y) = self.match_glyph(&g, offsets[obs.i], radius, Some(baseline));
                    if q > obs.score + 0.0001 && y == baseline {
                        obs.score = q;
                        obs.x = x + phase;
                        obs.base = y;
                    }
                }
            }
            subpixel = observations
                .iter()
                .any(|o| o.x.fract() != 0. && o.score > 0.81);
        }
        let mut good: Vec<_> = observations
            .iter()
            .filter(|p| p.base == baseline && p.score > 0.81)
            .collect();
        if good.is_empty() {
            good.extend(observations.iter().filter(|p| p.base == baseline));
        }
        if good.is_empty() {
            return None;
        }
        // Regress the offset from the font's native advances, rejecting outliers
        // from OCR confusions and foreign faces on mixed lines.
        let points: Vec<_> = good
            .iter()
            .map(|p| (p.i as f64, p.x - prefix[p.i]))
            .collect();
        let mut step = 0.;
        let mut start = points[0].1;
        if points.len() > 1 {
            step = median(
                points
                    .windows(2)
                    .map(|pair| (pair[1].1 - pair[0].1) / (pair[1].0 - pair[0].0))
                    .collect(),
            );
            if (step - pitch).abs() > (face.size * 0.2).max(1.5) {
                step = pitch;
            }
            let intercept = |s: f64| median(points.iter().map(|&(i, a)| a - s * i).collect());
            let middle = intercept(step);
            let mut ok = 0f64;
            let (mut xi, mut yi, mut xy, mut xx) = (0., 0., 0., 0.);
            for &(i, x) in &points {
                if (x - step * i - middle).abs() < (face.size * 0.18).max(1.5) {
                    ok += 1.;
                    xi += i;
                    yi += x;
                    xy += i * x;
                    xx += i * i;
                }
            }
            if ok > 1. {
                step = (ok * xy - xi * yi) / (ok * xx - xi * xi);
            }
            for unit in [1., 0.5, 0.25, 0.125] {
                let snap = (step / unit).round_ties_even() * unit;
                if (snap - step).abs() * ((count - 1).max(1) as f64) < 0.35 {
                    step = snap;
                    break;
                }
            }
            start = intercept(step);
        }
        if step.abs() > (face.size * 0.75).max(9.) {
            step = 0.;
        }
        start = if subpixel {
            (start * 8.).round_ties_even() / 8.
        } else {
            start.round_ties_even()
        };
        let uniform: Vec<_> = prefix
            .iter()
            .enumerate()
            .map(|(i, x)| x + start + i as f64 * step + self.area.x as f64)
            .collect();
        let mut positions = uniform.clone();
        for obs in good {
            let pen = obs.x + self.area.x as f64;
            if obs.score > 0.86 && (pen - positions[obs.i]).abs() < (face.size * 0.4).max(3.) {
                positions[obs.i] = pen;
            }
        }
        // Repeated stems or letters can match the same patch twice. Project
        // the entire conflict onto the fitted pen grid before local polishing.
        for i in 1..positions.len() {
            if positions[i] - positions[i - 1] < 0.4 * gs[i - 1].advance {
                positions[i - 1] = uniform[i - 1];
                positions[i] = uniform[i];
            }
        }
        let baseline = baseline + self.area.y;
        let mut score = self.score_line(face, &positions, baseline, subpixel);
        if score.3 > 0.001
            && positions
                .iter()
                .zip(&uniform)
                .any(|(a, b)| (a - b).abs() > 1e-5 * b.abs() + 1e-8)
        {
            let trial = self.score_line(face, &uniform, baseline, subpixel);
            if trial.3 < score.3 {
                score = trial;
                positions = uniform;
            }
        }
        let (lut, exact, similarity, error) = score;
        let advance = positions[count - 1] + last.advance - positions[0];
        let quality =
            observations.iter().map(|obs| obs.score).sum::<f64>() / observations.len() as f64;
        Some(Fit {
            face: face.clone(),
            x: positions[0],
            baseline,
            tracking: step,
            foreground: lut[255],
            background: self.line.bg,
            lut,
            positions,
            subpixel,
            exact,
            similarity,
            error,
            advance,
            quality,
            ..Default::default()
        })
    }
}

pub fn fallback(line: &Line) -> Fit {
    let size = (line.ink.h as f64 * 1.04).round_ties_even().clamp(6., 240.);
    Fit {
        face: Face::new(DEFAULT_FONT, size, 400, 12),
        x: line.ink.x as f64,
        baseline: line.ink.bottom() - ((line.ink.h as f64 * 0.12).round_ties_even() as i32).max(1),
        foreground: line.fg,
        background: line.bg,
        lut: linear_lut(line.bg, line.fg),
        advance: f64::from(line.ink.w),
        error: 255.,
        ..Default::default()
    }
}

fn spaced(text: &str) -> String {
    let mut result = String::new();
    let mut previous = ' ';
    let is_ideograph = |c: char| ('\u{3400}'..='\u{9fff}').contains(&c);
    for ch in text.chars() {
        if is_ideograph(previous) && ch.is_ascii_alphanumeric()
            || is_ideograph(ch) && previous.is_ascii_alphanumeric()
        {
            result.push(' ');
        }
        result.push(ch);
        previous = ch;
    }
    result
}

fn space_variants(text: &str) -> Vec<String> {
    let mut choices = Vec::new();
    if text.chars().any(han) {
        let mut wide = String::new();
        for (i, part) in text.split('(').enumerate() {
            if i != 0 {
                wide.truncate(wide.trim_end_matches(' ').len());
                wide.push('（');
            }
            wide.push_str(if i == 0 {
                part
            } else {
                part.trim_start_matches(' ')
            });
        }
        let wide = wide.replace(')', "）");
        choices.extend([spaced(&wide), spaced(text), wide]);
    }
    if text.contains(['￥', '¥']) {
        let normalized = text.replace('￥', "¥");
        let mut split = String::new();
        for (i, part) in normalized.split('¥').enumerate() {
            if i != 0 {
                split.push('¥');
                let trimmed = part.trim_start_matches(' ');
                if trimmed.starts_with(|ch: char| ch.is_ascii_digit()) {
                    split.push(' ');
                    split.push_str(trimmed);
                    continue;
                }
            }
            split.push_str(part);
        }
        choices.extend([split, normalized]);
    }
    let mut seen = HashSet::new();
    choices.retain(|s| s != text && seen.insert(s.clone()));
    choices
}

fn advance_error(text: &str, f: &Fit) -> f64 {
    text.chars()
        .zip(f.positions.windows(2))
        .map(|(ch, w)| ((w[1] - w[0]) - glyph(&f.face, ch, 0.).advance - f.tracking).abs())
        .sum()
}

/// CTC frequently omits spaces next to Latin fragments. Accept corrections only
/// when the RGB error or agreement with native advances improves.
pub fn verify_spacing(line: &mut Line, source: &RgbImage) {
    if line.fit.positions.is_empty() {
        return;
    }
    for text in space_variants(line.text()) {
        let s = Samples::new(line, source, &text);
        let Some(f) = s.resolve(&line.fit.face, true) else {
            continue;
        };
        let trial = s.polish(f);
        let best = &line.fit;
        if trial.error + 0.001 < best.error
            || ((trial.error - best.error).abs() < 0.001
                && trial.exact >= best.exact
                && advance_error(&text, &trial) + 0.5 < advance_error(line.text(), best))
        {
            line.fit = trial;
            line.reading = Reading {
                text,
                score: line.reading.score,
                centers: vec![],
                scores: vec![],
            };
        }
    }
}

pub fn fit_line(line: &Line, source: &RgbImage, prior: &[Face], deep: bool) -> Fit {
    if line.text().trim().is_empty() || line.ink.h < 2 {
        return fallback(line);
    }
    crate::font_index::prewarm();
    let index = crate::font_index::snapshot();
    fit_using(line, source, prior, deep, index.as_deref())
}

pub(crate) fn fit_alternatives(line: &mut Line, source: &RgbImage, prior: &[Face], deep: bool) {
    let candidates = line
        .alternatives
        .iter()
        .filter(|alt| alt.score >= 0.4 && !alt.text.trim().is_empty())
        .cloned()
        .collect::<Vec<_>>();
    if candidates.is_empty() {
        line.fit = fit_line(line, source, prior, deep);
        return;
    }
    let mut ranks = TrialRanks {
        share: true,
        ..Default::default()
    };
    let mut run = |row: &Line, prefs: &[Face]| {
        if row.text().trim().is_empty() || row.ink.h < 2 {
            return fallback(row);
        }
        crate::font_index::prewarm();
        let index = crate::font_index::snapshot();
        let s = Samples::new(row, source, row.text());
        ranks.prepare(&s);
        s.rankings.replace(std::mem::take(&mut ranks));
        let fit = fit_prepared(&s, prefs, deep, index.as_deref());
        ranks = s.rankings.into_inner();
        fit
    };
    line.fit = run(line, prior);
    if line.fit.error > 1. {
        let mut best = line.reading.clone();
        for alt in candidates {
            line.reading = alt;
            let mut choices = vec![line.fit.face.clone()];
            choices.extend_from_slice(prior);
            let trial = run(line, &choices);
            if trial.error < line.fit.error && trial.quality > 0.58 {
                best = line.reading.clone();
                line.fit = trial;
            }
        }
        line.reading = best;
    }
}

fn fit_using(
    line: &Line,
    source: &RgbImage,
    prior: &[Face],
    deep: bool,
    index: Option<&crate::font_index::Index>,
) -> Fit {
    let s = Samples::new(line, source, line.text());
    fit_prepared(&s, prior, deep, index)
}
fn fit_prepared(
    s: &Samples<'_>,
    prior: &[Face],
    deep: bool,
    index: Option<&crate::font_index::Index>,
) -> Fit {
    let line = s.line;
    if s.ids.is_empty() {
        return fallback(line);
    }
    if let Some(exact) = s.short_label(prior) {
        return exact;
    }
    if !deep && let Some(fit) = prior.first().and_then(|face| s.exact_prior(face)) {
        return fit;
    }
    if !deep
        && s.ids.len() >= 3
        && let Some(fit) = crate::analysis::style_memory::try_faces(
            &s.chars,
            line.ink.h,
            s.estimate,
            |face| {
                if (s.cjk && prior.first() == Some(face))
                    || s.rgb != matches!(face.mode, 10..=13 | 20 | 23 | 44 | 45)
                {
                    return 0.;
                }
                let mut score = s.rank(face, 0.);
                if face.subpixel() && score < 0.985 {
                    score = score.max(s.rank(face, 0.5));
                }
                score
            },
            |face| {
                if s.cjk {
                    s.exact_prior(face)
                } else {
                    s.exact_latin(face)
                }
            },
        )
    {
        return fit;
    }

    let solve = |faces: &[Face], mut best: Option<Fit>| {
        for (i, f) in faces.iter().enumerate() {
            let Some(mut fit) = s.resolve(f, i < 5 || deep || !s.cjk) else {
                continue;
            };
            if f.subpixel()
                && best
                    .as_ref()
                    .is_none_or(|b| fit.error > 0. && fit.error < (b.error * 1.8 + 0.3).min(55.))
            {
                fit = s.polish(fit);
            }
            if best.as_ref().is_none_or(|b| {
                fit.error < b.error - 1e-6
                    || ((fit.error - b.error).abs() < 1e-6 && fit.exact > b.exact)
            }) {
                best = Some(fit);
            }
            if best.as_ref().is_some_and(|b| b.error < 0.001) {
                break;
            }
        }
        best.map(|f| s.polish(f))
    };
    // Preserve the inexpensive style reuse path across adjacent rows.
    let reuse = !deep && prior.iter().take(8).any(|face| s.rank(face, 0.) > 0.996);
    let text_like = s.chars.iter().any(|c| c.is_alphanumeric()) && line.ink.h >= 5;
    let mut indexed = if deep || (!reuse && text_like) {
        s.indexed(deep, index)
    } else {
        Vec::new()
    };
    let mut initial = None;
    if !deep && !indexed.is_empty() {
        initial = solve(&indexed, None);
        if let Some(fit) = initial.as_mut() {
            if s.chars.len() > 1 && fit.quality > 0.86 {
                if s.cjk && fit.exact < 0.99 && s.chars.iter().copied().all(wide) {
                    s.search_em(fit, &indexed);
                } else if s.chars.iter().all(char::is_ascii) {
                    s.search_ascii(fit, &indexed, false);
                }
            }
            if fit.error < 0.001 && fit.exact >= 0.9999 {
                s.verify_gdi(fit);
                return fit.clone();
            }
        }
    }
    // Some faces use far less than their full em for ink. If the coarse
    // size was misleading, an independent width estimate can recover an
    // exact match before the expensive search over many sizes and weights.
    if !deep && !indexed.is_empty() && initial.as_ref().is_none_or(|f| f.exact < 0.99) {
        let retry = s.narrow_retry();
        if let Some(mut fit) = solve(&retry, None) {
            if s.cjk && fit.exact < 0.99 && fit.quality > 0.88 {
                s.search_em(&mut fit, &retry);
            } else if s.chars.iter().all(char::is_ascii) {
                s.search_ascii(&mut fit, &retry, false);
            }
            s.verify_gdi(&mut fit);
            if s.full_match(&fit) {
                return fit;
            }
        }
    }
    let mut candidates = s.shortlist(prior, deep);
    if deep {
        for face in &indexed {
            if !candidates.contains(face) {
                candidates.push(face.clone());
            }
        }
    }
    let mut result = solve(&candidates, initial);
    if !deep
        && text_like
        && result
            .as_ref()
            .is_none_or(|f| f.error > 3. || (f.exact < 0.99 && f.error > 0.25))
    {
        let mut other: Vec<_> = s
            .shortlist(prior, true)
            .into_iter()
            .filter(|f| !candidates.contains(f))
            .collect();
        if line.reading.score >= 0.4 || result.as_ref().is_some_and(|f| f.quality > 0.72) {
            for f in s.indexed(true, index) {
                if !indexed.contains(&f) && !other.contains(&f) && !candidates.contains(&f) {
                    other.push(f);
                }
            }
        }
        result = solve(&other, result);
        indexed.extend(other);
    }
    candidates.extend(indexed);
    result
        .map(|f| s.refine_geometry(f, &candidates))
        .unwrap_or_else(|| fallback(line))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paragraph_line(face: &Face, text: &str, left: f64, baseline: i32) -> (RgbImage, Line) {
        let chars = text.chars().collect::<Vec<_>>();
        let positions = (0..chars.len())
            .map(|i| left + face.size * (i as f64))
            .collect::<Vec<_>>();
        let region = Rect::new(0, 0, 360, 44);
        let src = colorize(
            &row_mask(region, face, &chars, &positions, baseline, true),
            &linear_lut([255; 3], [0; 3]),
        );
        let mut line =
            crate::vision::manual_line(&src, region, &image::GrayImage::new(360, 44)).unwrap();
        line.reading.text = text.into();
        line.reading.score = 1.;
        (src, line)
    }

    #[test]
    fn faint_outer_noise_does_not_exclude_the_native_cjk_size() {
        let face = Face::new(DEFAULT_FONT, 16., 400, 113);
        let text = "风停在旧车站，长街上灯火渐明。";
        let (mut source, _) = paragraph_line(&face, text, 4., 22);
        for x in (15..160).step_by(7) {
            source[(x, 32)] = Rgb([245; 3]);
        }
        let mut line = crate::vision::manual_line(
            &source,
            Rect::image(&source),
            &image::GrayImage::new(360, 44),
        )
        .unwrap();
        assert!(line.ink.h >= 24);
        line.reading.text = text.into();
        line.reading.score = 1.;
        let samples = Samples::new(&line, &source, text);
        let shortlist = samples.shortlist(&[], true);
        assert!(shortlist.iter().any(
            |candidate| (candidate.size - 16.).abs() < 0.05 && candidate.family == face.family
        ));
    }

    #[test]
    fn alternative_ocr_can_share_bitmaps_but_rechecks_moved_origins() {
        let face = Face::new("Noto Sans SC (本地)", 17., 400, 113);
        let (src, line) = paragraph_line(&face, "晨雨刚停沿街开窗", 16., 29);
        let mut ranks = TrialRanks {
            share: true,
            ..Default::default()
        };
        for (i, text) in [
            "晨雨刚停沿街开窗",
            "晨雨刚停沿街开窗",
            "晨雨 刚停沿街开窗",
            "晚雨 刚停沿街开窗",
        ]
        .into_iter()
        .enumerate()
        {
            let s = Samples::new(&line, &src, text);
            ranks.prepare(&s);
            match i {
                1 => assert!(ranks.values.values().all(|v| v.score.is_some())),
                2 => {
                    assert_eq!(ranks.values.len(), 3);
                    assert!(
                        ranks
                            .values
                            .values()
                            .all(|v| v.score.is_none() && !v.templates.is_empty())
                    );
                }
                3 => assert!(ranks.values.is_empty()),
                _ => {}
            }
            s.rankings.replace(ranks);
            let fresh = Samples::new(&line, &src, text);
            for phase in [0., 0.25, 0.5] {
                assert_eq!(s.rank(&face, phase), fresh.rank(&face, phase));
            }
            ranks = s.rankings.into_inner();
            assert!(ranks.bytes > 0 && ranks.bytes <= TrialRanks::MAX_TEMPLATE_BYTES);
        }
    }

    #[test]
    fn ocr_alternative_still_wins_when_initial_text_is_incorrect() {
        let face = Face::new("Microsoft YaHei", 17., 400, 12);
        let good = "晨雨刚停沿街开窗";
        let (src, mut row) = paragraph_line(&face, good, 16., 29);
        row.alternatives = vec![
            Reading {
                text: "".into(),
                score: 0.95,
                ..Default::default()
            },
            row.reading.clone(),
        ];
        row.reading.text = "晨雨刚停街窗".into();
        fit_alternatives(&mut row, &src, std::slice::from_ref(&face), false);
        assert_eq!(row.text(), good);
        assert_eq!(row.fit.exact, 1.);
    }

    #[test]
    fn paragraph_prior_remeasures_rare_glyphs_and_moved_origins() {
        let font = Face::new("Noto Sans SC (本地)", 17., 400, 113);
        let (source, line) = paragraph_line(&font, "龘麤爨鱻淼森垚鑫", 19., 30);
        let sample = Samples::new(&line, &source, line.text());
        let fit = sample.exact_prior(&font).expect("exact native glyphs");
        assert_eq!(fit.exact, 1.);
        assert_eq!(fit.x, 19.);
        assert_eq!(fit.baseline, 30);
        assert!(
            sample
                .exact_prior(&Face {
                    weight: 700,
                    ..font.clone()
                })
                .is_none()
        );
        assert!(
            sample
                .exact_prior(&Face {
                    size: 18.,
                    ..font.clone()
                })
                .is_none()
        );
        assert!(
            Samples::new(&line, &source, "龘麤爨鱻淼森垚鑫\u{2ffff}")
                .exact_prior(&font)
                .is_none()
        );
    }

    #[test]
    fn paragraph_changed_first_line_font_must_not_override_body() {
        let first = Face::new("Noto Serif SC (内置)", 17., 400, 113);
        let body = Face::new("Noto Sans SC (本地)", 17., 400, 113);
        let (header, heading) = paragraph_line(&first, "本周采购进度和安排", 8., 26);
        let previous = fit_line(&heading, &header, &[], false);
        let (src, line) = paragraph_line(&body, "请及时确认所有交付日期", 16., 29);
        assert!(
            Samples::new(&line, &src, line.text())
                .exact_prior(&previous.face)
                .is_none()
        );
        let fit = fit_line(&line, &src, &[previous.face], false);
        assert_eq!(fit.face.family, body.family);
        assert_eq!(fit.exact, 1.);
        assert_eq!((fit.x, fit.baseline), (16., 29));
    }

    #[test]
    fn selects_distinct_useful_anchors() {
        let chars: Vec<_> = "一行行分组匹配字形".chars().collect();
        let pick = anchors(&chars);
        assert_eq!(pick.len(), 3);
        assert_eq!(
            pick.iter().map(|&i| chars[i]).collect::<HashSet<_>>().len(),
            3
        );
        assert!(anchors(&[]).is_empty());
        assert_eq!(anchors(&['字']), vec![0]);
        assert!(wide('。') && wide('Ａ') && !wide('9'));
    }

    #[test]
    fn normalized_shape_search_respects_crop_and_intensity() {
        let mut data = vec![0.; 9 * 8];
        for (x, y, brightness) in [(1, 0, 4.), (6, 4, 2.)] {
            let p = y * 9 + x;
            data[p] = brightness;
            data[p + 1] = brightness * 2.;
            data[p + 9] = brightness * 3.;
        }
        let signal = Signal::new(9, data);
        let matched = signal.correlate(&[1., 2., 3., 0.], 2, (4, 1, 8, 6));
        assert_eq!(matched, (1., 6, 4));
        assert_eq!(signal.correlate(&[0.; 4], 2, (4, 1, 8, 6)).0, 0.);
        assert_eq!(signal.correlate(&[1.; 4], 2, (4, 1, 5, 2)).0, 0.);
    }

    #[test]
    fn spacing_candidates_keep_ocr_script_and_currency_distinct() {
        let choices = space_variants("项目A的问题反馈 (第2版)");
        assert!(choices.contains(&"项目 A 的问题反馈（第 2 版）".to_string()));
        assert!(space_variants("￥13,567.89").contains(&"¥ 13,567.89".to_string()));
        assert!(space_variants("   ").is_empty());
    }

    #[test]
    fn missing_text_gets_editable_fallback_without_claiming_a_fit() {
        let line = Line {
            ink: Rect::new(4, 3, 25, 12),
            bg: [230; 3],
            fg: [30; 3],
            ..Line::default()
        };
        let fit = fit_line(&line, &RgbImage::new(40, 20), &[], false);
        assert_eq!(fit.x, 4.);
        assert_eq!(fit.advance, 25.);
        assert_eq!(fit.exact, 0.);
        assert_eq!(fit.lut[0], line.bg);
        assert_eq!(fit.lut[255], line.fg);
    }
}
