//! Compare a small, scale-normalized shape first. Only the best compatible
//! widths, weights and slants need a dense native pixel search on easy rows.
use super::*;
use crate::font_index::{self, EM, N, Template, Variant};

struct Patch {
    summed: Vec<f32>,
    stride: usize,
    rows: usize,
}

impl Patch {
    fn new(s: &Signal) -> Self {
        let stride = s.stride + 1;
        let mut summed = vec![0.; stride * (s.rows + 1)];
        for (y, row) in s.values.chunks_exact(s.stride).take(s.rows).enumerate() {
            let mut line = 0.;
            for (x, &value) in row.iter().enumerate() {
                line += value;
                let base = y * stride + x + 1;
                summed[base + stride] = summed[base] + line;
            }
        }
        Self {
            summed,
            stride,
            rows: s.rows,
        }
    }
    // Integrate the source ink in the same N*N bins as the fixed font
    // templates. Cosine normalisation removes foreground/background contrast.
    fn compare(&self, sample: &Template, x: f64, y: f64, scale: f64) -> f64 {
        let width = (f64::from(sample.width) * scale).round().max(N as f64) as usize;
        let height = (f64::from(sample.height) * scale).round().max(N as f64) as usize;
        let left = x.round() as usize;
        let top = y.round() as usize;
        if width + left + 1 >= self.stride || top + height >= self.rows || left < 1 || top < 1 {
            return 0.;
        }
        let xs: [usize; N + 1] = std::array::from_fn(|i| left + (width * i + N / 2) / N);
        let ys: [usize; N + 1] = std::array::from_fn(|i| top + (height * i + N / 2) / N);
        let norm = sample
            .shape
            .iter()
            .flatten()
            .map(|&v| f32::from(v).powi(2))
            .sum::<f32>();
        if norm == 0. {
            return 0.;
        }
        let mut best = 0f32;
        for dy in 0..=2 {
            for dx in 0..=2 {
                let mut sum = 0f32;
                let mut xy = 0f32;
                for j in 0..N {
                    let a = (ys[j] - 1 + dy) * self.stride + dx;
                    let b = (ys[j + 1] - 1 + dy) * self.stride + dx;
                    let h = ys[j + 1] - ys[j];
                    for i in 0..N {
                        let (l, r) = (xs[i] - 1, xs[i + 1] - 1);
                        let val = (self.summed[b + r] - self.summed[b + l] + self.summed[a + l]
                            - self.summed[a + r])
                            / ((r - l) * h) as f32;
                        sum += val * val;
                        xy += f32::from(sample.shape[j][i]) * val;
                    }
                }
                if sum > 0. {
                    best = best.max(xy / (norm * sum).sqrt());
                }
            }
        }
        f64::from(best)
    }
}

struct Proposal {
    name: String,
    weight: i32,
    size: f64,
    score: f64,
}

impl Samples<'_> {
    fn propose(&self, v: &Variant, patch: &Patch) -> Option<Proposal> {
        if !v.supports(&self.probes) {
            return None;
        }
        let mut requested = Vec::new();
        for &c in &self.probes {
            if v.get(c).is_none() {
                requested.push(c);
            }
        }
        // Characters outside the fixed bank are measured in memory only.
        // In particular, a symbol font is never excluded for missing 'A'.
        let samples = if requested.is_empty() {
            Vec::new()
        } else {
            let face = Face::new(&v.family, EM, v.weight, 5);
            glyphs(&face, &requested, 0.)
                .iter()
                .map(Template::new)
                .collect()
        };
        let lookup = |c: char| {
            v.get(c)
                .copied()
                .or_else(|| requested.iter().position(|&x| x == c).map(|i| samples[i]))
        };
        let mut left = f64::MAX;
        let mut right = f64::MIN;
        let mut top = f64::MAX;
        let mut bottom = f64::MIN;
        let mut pens = [0.; 3];
        let mut pen = 0.;
        for (i, &c) in self.chars.iter().enumerate() {
            if let Some(j) = self.ids.iter().position(|&idx| idx == i) {
                pens[j] = pen;
            }
            let Some(sample) = lookup(c) else {
                pen += units(c) * EM;
                continue;
            };
            if sample.width > 0 {
                let x = pen + f64::from(sample.left);
                let y = f64::from(sample.top);
                left = left.min(x);
                right = right.max(x + f64::from(sample.width));
                top = top.min(y);
                bottom = bottom.max(y + f64::from(sample.height));
            }
            pen += f64::from(sample.advance) / 64.;
        }
        if right <= left || bottom <= top || pen <= 0. {
            return None;
        }
        let w = self.line.ink.w as f64;
        let h = self.line.ink.h as f64;
        let sx = if self.cjk {
            w / pen
        } else {
            w / (right - left)
        };
        let sy = h / (bottom - top);
        let scale = if self.cjk {
            (self.estimate / EM).clamp(sy * 0.72, sy * 1.25)
        } else if (0.83..=1.17).contains(&(sy / sx)) {
            sx * 0.8 + sy * 0.2
        } else {
            sy
        };
        let mut q = 0.;
        for (i, &c) in self.probes.iter().enumerate() {
            let sample = lookup(c)?;
            if sample.width == 0 || sample.height == 0 {
                return None;
            }
            let x = if self.cjk {
                self.origins[self.ids[i]] + f64::from(sample.left) * scale
            } else {
                f64::from(self.margin) + (pens[i] + f64::from(sample.left) - left) * sx
            };
            let y = f64::from(self.margin) + (f64::from(sample.top) - top) * sy;
            q += patch.compare(&sample, x, y, scale);
        }
        q /= self.probes.len() as f64;
        let size = (scale * EM).clamp(5., 180.);
        q -= (sx / sy - 1.).abs().min(0.4) * if self.cjk { 0.02 } else { 0.08 };
        Some(Proposal {
            name: v.family.clone(),
            weight: v.weight,
            size,
            score: q,
        })
    }

    pub(super) fn indexed(&self, deep: bool, index: Option<&font_index::Index>) -> Vec<Face> {
        let mut ranked = if let Some(index) = index {
            let patch = Patch::new(&self.signal);
            index
                .variants
                .iter()
                .filter_map(|v| self.propose(v, &patch))
                .collect::<Vec<_>>()
        } else if self.cjk {
            // On first launch do not wait for the full reference bank. The
            // CJK pitch and the actual requested glyphs are sufficient here.
            let patch = Patch::new(&self.signal);
            crate::raster::catalog()
                .variants
                .iter()
                .filter_map(|(name, weight)| self.propose(&Variant::cold(name, *weight), &patch))
                .collect()
        } else if deep {
            // An explicit full search also works while the background index
            // is still being generated, or when its disk cache is unavailable.
            crate::raster::catalog()
                .variants
                .iter()
                .filter_map(|(name, weight)| {
                    let ids = crate::raster::nominal_ids(name, *weight, &self.probes)?;
                    (!ids.contains(&0)).then(|| Proposal {
                        name: name.clone(),
                        weight: *weight,
                        size: self.estimate,
                        score: 0.,
                    })
                })
                .collect()
        } else {
            return Vec::new();
        };
        let common = if self.cjk { COMMON_ZH } else { COMMON_EN };
        ranked.sort_by(|a, b| {
            b.score.total_cmp(&a.score).then_with(|| {
                common
                    .iter()
                    .position(|&x| x == a.name)
                    .unwrap_or(usize::MAX)
                    .cmp(
                        &common
                            .iter()
                            .position(|&x| x == b.name)
                            .unwrap_or(usize::MAX),
                    )
            })
        });
        let mut cache = Ranking::new(self);
        // Natural grayscale retains small bitmap strikes that symmetric
        // sampling can suppress before the second ranking pass.
        let modes: &[i32] = if self.rgb { &[13, 12] } else { &[4, 5, 113] };
        // Latin widths and kerning make the estimated anchor positions
        // noisier. With many variable families an entire first page of
        // candidates can be near-identical weights. Try a few more regular
        // faces at their estimated size before invoking the full-size sweep.
        let reserve = if self.cjk { 16 } else { 40 };
        for (i, p) in ranked.into_iter().enumerate() {
            if !deep
                && i >= reserve
                && !common
                    .iter()
                    .take(6)
                    .any(|&n| p.name == n && p.weight == 400)
            {
                continue;
            }
            let center = p.size.round();
            let sizes = if i < 16 || common.contains(&p.name.as_str()) {
                &[center, center - 1., center + 1.][..]
            } else {
                &[center][..]
            };
            for &size in sizes {
                if !(5.0..=180.).contains(&size) {
                    continue;
                }
                for &mode in modes.iter().take(if i < reserve { modes.len() } else { 1 }) {
                    cache.test(Face::new(&p.name, size, p.weight, mode));
                }
            }
        }
        // GDI and DirectWrite can both reproduce a row after calibration
        // while disagreeing on unseen glyphs. Rank native coverage before
        // accepting an exact match under the fitted colour curve.
        for f in cache.leaders(if deep { 16 } else { 6 }) {
            let modes: &[i32] = if self.rgb {
                &[12, 13, 45, 10, 11, 20, 23]
            } else {
                &[4, 5, 37, 112, 113, 145]
            };
            for &mode in modes {
                let face = Face { mode, ..f.clone() };
                let idx = cache.test(face.clone());
                if face.subpixel() && cache.scores[idx].1 < 0.993 {
                    cache.scores[idx].1 = cache.scores[idx].1.max(self.rank(&face, 0.5));
                }
            }
        }
        cache.leaders(if deep { 14 } else { 8 })
    }
}

#[test]
fn unseen_linear_coverage_levels_round_once() {
    let paper = [245, 252, 243];
    let expected = linear_lut(paper, [37, 62, 114]);
    let mask = RgbImage::from_fn(61, 1, |x, _| Rgb([(3 * x + 4) as u8; 3]));
    let reference = colorize(&mask, &expected);
    let fitted = learn_lut(&mask, &reference, paper, [58, 65, 118]);
    assert_eq!(fitted, expected);
}

#[test]
fn office_replacement_uses_native_coverage_cold_and_warm() {
    use crate::{
        model::Document,
        reader::{Mode, paginate, render},
        vision,
    };
    use image::GrayImage;
    let fixtures =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/office");
    let source = image::open(fixtures.join("excel_source.png"))
        .unwrap()
        .to_rgb8();
    let target = image::open(fixtures.join("excel_target.png"))
        .unwrap()
        .to_rgb8();
    let manifest: serde_json::Value =
        serde_json::from_str(include_str!("../../tests/cases.json")).unwrap();
    let pair = &manifest["texts"]["font-sample"];
    let text = pair["source"][0].as_str().unwrap();
    let next = pair["replacement"][0]
        .as_str()
        .unwrap()
        .chars()
        .collect::<Vec<_>>();
    font_index::prewarm();
    while font_index::status().busy {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let index = font_index::snapshot().unwrap();
    for y in [94, 135] {
        let area = Rect::new(9, y, 310, 28);
        let input = crop(&source, area);
        let expected = crop(&target, area);
        let grid = GrayImage::new(input.width(), input.height());
        for bank in [None, Some(&*index)] {
            let mut line = vision::manual_line(&input, Rect::image(&input), &grid).unwrap();
            line.reading.text = text.to_owned();
            line.reading.score = 1.;
            line.tune.limit = next.len();
            line.fit = fit_using(&line, &input, &[], false, bank);
            let doc = Document {
                source: input.clone(),
                grid: grid.clone(),
                lines: vec![line],
                ..Default::default()
            };
            let page = paginate(&doc, &next, 0, true);
            for (mode, reference) in [(Mode::Proof, &input), (Mode::Replace, &expected)] {
                let output = render(&doc, &page, mode);
                let exact = pixel_scores(&output, reference, [255; 3]).0;
                assert_eq!(
                    exact,
                    1.,
                    "row {y}, indexed={}, {:?}",
                    bank.is_some(),
                    doc.lines[0].fit.face
                );
            }
        }
    }
}

/// An exact transcribed, flat-background renderer check. The installed set
/// varies by PC, so run explicitly when changing either search or indexing.
#[test]
#[ignore = "sweep every local CJK weight, width and slant, cold and warm"]
fn catalog_cjk_matrix() {
    use crate::{
        model::Document,
        raster,
        reader::{Mode, paginate, render},
        vision,
    };
    use image::GrayImage;
    font_index::prewarm();
    while font_index::status().busy {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let index = font_index::snapshot().unwrap();
    let text = "文字研究中心";
    let chars = text.chars().collect::<Vec<_>>();
    let replacement = "新型城市交通".chars().collect::<Vec<_>>();
    let mut seen = 0;
    let mut passed = [0; 2];
    let mut replaced = [0; 2];
    let mut times = [0.; 2];
    let mut identity = [0; 2];
    for (name, weight) in &raster::catalog().variants {
        let face = Face::new(name, 17., *weight, 113);
        let samples = glyphs(&face, &chars, 0.);
        let target = glyphs(&face, &replacement, 0.);
        if samples
            .iter()
            .chain(&target)
            .any(|g| !g.present || g.w() == 0)
        {
            continue;
        }
        seen += 1;
        let mut x = 8.;
        let positions = samples
            .iter()
            .map(|g| {
                let p = x;
                x += g.advance;
                p
            })
            .collect::<Vec<_>>();
        let area = Rect::new(0, 0, x.ceil() as i32 + 16, 38);
        let source = colorize(
            &row_mask(area, &face, &chars, &positions, 26, true),
            &linear_lut([255; 3], [35; 3]),
        );
        let mut x = 8.;
        let next = target
            .iter()
            .map(|g| {
                let p = x;
                x += g.advance;
                p
            })
            .collect::<Vec<_>>();
        let expected = colorize(
            &row_mask(area, &face, &replacement, &next, 26, true),
            &linear_lut([255; 3], [35; 3]),
        );
        let grid = GrayImage::new(source.width(), source.height());
        let mut line = vision::manual_line(&source, area, &grid).unwrap();
        line.tune.limit = 100;
        line.reading.text = text.to_owned();
        line.reading.score = 1.;
        for (i, bank) in [None, Some(&*index)].into_iter().enumerate() {
            let start = std::time::Instant::now();
            line.fit = fit_using(&line, &source, &[], false, bank);
            times[i] += start.elapsed().as_secs_f64();
            let doc = Document {
                source: source.clone(),
                grid: grid.clone(),
                lines: vec![line.clone()],
                ..Default::default()
            };
            let proof = render(&doc, &Default::default(), Mode::Proof);
            let exact = pixel_scores(&proof, &source, [255; 3]).0;
            let page = paginate(&doc, &replacement, 0, true);
            let changed = render(&doc, &page, Mode::Replace);
            let new = pixel_scores(&changed, &expected, [255; 3]).0;
            if new >= 0.99 {
                replaced[i] += 1;
            }
            if exact >= 0.99 {
                passed[i] += 1;
            }
            if line.fit.face.family == *name && line.fit.face.weight == *weight {
                identity[i] += 1;
            }
            if exact < 0.99 || new < 0.99 {
                println!(
                    "warm={i} {name} {weight} -> {:?} {exact:.6} {new:.6}",
                    line.fit.face
                );
            }
        }
    }
    println!(
        "eligible {seen}, >=99% {passed:?}, replacement {replaced:?}, same family and weight {identity:?}, seconds {times:?}"
    );
    assert!(seen > 0);
    assert_eq!(passed, [seen; 2]);
    assert_eq!(replaced, [seen; 2]);
}
