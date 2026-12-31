//! For a missing body face we can sometimes do better than a substitute.
//! Use isolated strokes of the same character, observed on *another* line.
//! Nothing is persisted or inserted in a system font. Proof mode deliberately
//! bypasses this path so its score still measures the fitted font itself.
use super::{Document, Line, Page, Rect, RgbImage, Row};
use crate::{fitting::median, model::Color};
use image::GrayImage;
use std::collections::HashMap;

#[derive(PartialEq, Eq, Hash, Clone, Copy)]
struct Paper<'a> {
    family: &'a str,
    background: Color,
    foreground: Color,
    pitch: i32,
    size: u64,
    weight: i32,
    mode: i32,
}
fn ideograph(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{9fff}')
}
impl Paper<'_> {
    fn from(l: &Line) -> Option<Paper<'_>> {
        let f = &l.fit;
        // Uniform replacement is only created after independently checking
        // foreground, background, script, spacing, and a fragmented weak fit.
        let unified = f.uniform_replacement.as_ref()?;
        let pitch = unified.face.size + f.tracking;
        let step = pitch.round() as i32;
        if l.manual
            || l.review.reason.is_some()
            || !l.tune.enabled
            || l.tune.literal.is_some()
            || !l.tune.family.is_empty()
            || l.tune.color.is_some()
            || l.tune.size != 0.
            || l.tune.weight != 0
            || l.tune.tracking != 0.
            || l.tune.mode != 0
            || !l.tune.segments.is_empty()
            || !l.tune.styles.is_empty()
            || !l.icons.is_empty()
            || !l.underlines.is_empty()
            || f.exact >= 0.8
            || f.similarity < 0.86
            || l.reading.score < 0.97
            || !(12..=40).contains(&step)
            || (pitch - step as f64).abs() > 0.03
            || l.ink.h * 3 < step * 2
            || l.ink.h > step + 4
            || l.fill.pixels().any(|p| p.0 != l.bg)
            || l.erase.dimensions() != (l.ink.w as _, l.ink.h as _)
            || !l.fg.iter().zip(l.bg).any(|(&p, b)| p.abs_diff(b) > 42)
        {
            return None;
        }
        Some(Paper {
            family: &unified.face.family,
            background: l.bg,
            foreground: l.fg,
            pitch: step,
            size: unified.face.size.to_bits(),
            weight: unified.face.weight,
            mode: unified.face.mode,
        })
    }
}
#[derive(Clone, Copy)]
struct Point {
    dx: i8,
    dy: i8,
    color: Color,
}

struct Sample<'a> {
    line: &'a Line,
    ink: Vec<Point>,
    priority: f64,
}
#[derive(Default)]
pub(super) struct Bank<'a> {
    shapes: HashMap<(Paper<'a>, char), Vec<Sample<'a>>>,
}
pub(super) struct Stamp<'a> {
    ink: &'a [Point],
    x: i32,
    y: i32,
}
impl Stamp<'_> {
    pub fn paint(&self, out: &mut RgbImage, area: Rect) {
        for point in self.ink {
            let p = (
                ((self.x - area.x) + point.dx as i32) as u32,
                ((self.y - area.y) + point.dy as i32) as u32,
            );
            out[p].0 = point.color;
        }
    }
}
fn strength(color: Color, bg: Color) -> u8 {
    (0..3).map(|i| color[i].abs_diff(bg[i])).max().unwrap_or(0)
}

impl<'a> Bank<'a> {
    pub fn new(doc: &'a Document, page: &Page) -> Self {
        let mut bank = Self::default();
        // An adaptive body is rendered entirely from its common style. Do
        // not let any of its old, line-specific estimates become a donor
        // for another row, or spend time collecting unusable samples.
        let eligible = doc
            .lines
            .iter()
            .zip(&page.rows)
            .filter(|(l, row)| {
                !row.keep && row.adaptive.is_none() && l.fit.uniform_replacement.is_some()
            })
            .map(|(l, _)| l);
        if eligible.clone().take(2).count() < 2 {
            return bank;
        }
        let mut budget = 2_000_000usize;
        for l in eligible {
            let Some(key) = Paper::from(l) else { continue };
            let chars: Vec<_> = l.text().chars().collect();
            if l.ink.intersect(Rect::image(&doc.source)) != l.ink
                || chars.len() != l.fit.positions.len()
                || chars.len() > 2048
            {
                continue;
            }
            let mass: Vec<_> = (0..l.ink.w)
                .map(|x| {
                    let mut sum = 0;
                    let px = (l.ink.x + x) as u32;
                    for y in 0..l.ink.h {
                        if l.erase[(x as u32, y as u32)][0] != 0 {
                            sum +=
                                u32::from(strength(doc.source[(px, (l.ink.y + y) as u32)].0, l.bg))
                        }
                    }
                    sum
                })
                .collect();
            let column = |x: i32| {
                x.checked_sub(l.ink.x)
                    .and_then(|i| mass.get(i as usize))
                    .copied()
                    .unwrap_or(0)
            };
            let step = key.pitch;
            let mut i = 0;
            while i < chars.len() {
                if !crate::fitting::wide(chars[i]) {
                    i += 1;
                    continue;
                }
                let start = i;
                while i < chars.len() && crate::fitting::wide(chars[i]) {
                    i += 1
                }
                let end = i;
                if end - start < 4 {
                    continue;
                }
                let pen = median(
                    (start..end)
                        .map(|j| l.fit.positions[j] - (j - start) as f64 * step as f64)
                        .collect(),
                );
                let origin = pen.round() as i32;
                let seam = |x: i32| {
                    (x - 1..=x + 1)
                        .min_by_key(|&k| {
                            let left = column(k - 1);
                            let right = column(k);
                            (
                                left.min(right) * 2
                                    + left.max(right) / 8
                                    + 50 * (x - k).unsigned_abs(),
                                (x - k).abs(),
                            )
                        })
                        .unwrap_or(x)
                };
                for (j, &c) in chars.iter().enumerate().take(end).skip(start) {
                    if !ideograph(c) || l.reading.scores.get(j).is_some_and(|&p| p < 0.95) {
                        continue;
                    }
                    let x = origin + (j - start) as i32 * step;
                    if (x as f64 - l.fit.positions[j]).abs() > 1.1 {
                        continue;
                    }
                    let a = seam(x);
                    let b = seam(x + step);
                    if column(a - 1).min(column(a)) > 120 || column(b - 1).min(column(b)) > 120 {
                        continue;
                    }
                    let bounds = Rect::new(a, l.ink.y, b - a, l.ink.h).intersect(l.ink);
                    if bounds.w < step - 2
                        || doc.holes.iter().any(|h| h.intersect(bounds).area() > 0)
                    {
                        continue;
                    }
                    let mut points = vec![];
                    let mut off_axis = 0;
                    let mut core = 0;
                    let axis = (0..3).max_by_key(|&k| l.fg[k].abs_diff(l.bg[k])).unwrap();
                    for u in bounds.x..bounds.right() {
                        for v in bounds.y..bounds.bottom() {
                            if l.erase[((u - l.ink.x) as _, (v - l.ink.y) as _)][0] == 0 {
                                continue;
                            }
                            let color = doc.source[(u as _, v as _)].0;
                            let contrast = strength(color, l.bg);
                            if contrast == 0 {
                                continue;
                            }
                            let dx = u - x;
                            let dy = v - l.fit.baseline;
                            if !(-1..=step).contains(&dx) || !(-step - 3..=step / 2).contains(&dy) {
                                off_axis += 1;
                                continue;
                            }
                            let coverage = (color[axis] as f64 - l.bg[axis] as f64)
                                / (l.fg[axis] as f64 - l.bg[axis] as f64);
                            if !(0.0..=1.02).contains(&coverage)
                                || (0..3).any(|k| {
                                    (color[k] as f64
                                        - l.bg[k] as f64
                                        - coverage * (l.fg[k] as f64 - l.bg[k] as f64))
                                        .abs()
                                        > 3.5
                                })
                            {
                                off_axis += 1;
                                continue;
                            }
                            if coverage > 0.45 {
                                core += 1
                            }
                            points.push(Point {
                                dx: dx as i8,
                                dy: dy as i8,
                                color,
                            })
                        }
                    }
                    if off_axis > 0
                        || core < step / 2
                        || points.len() < step as usize
                        || points.len() > budget
                    {
                        continue;
                    }
                    // Bound work even for pathological inputs with thousands
                    // of rows, and never let one frequent letter monopolise it.
                    let group = bank.shapes.entry((key, c)).or_default();
                    let priority = (x as f64 - l.fit.positions[j]).abs()
                        + ((a - x).abs() + (b - x - step).abs()) as f64 * 0.25;
                    if group.iter().any(|s| std::ptr::eq(s.line, l)) || group.len() >= 4 {
                        continue;
                    }
                    budget -= points.len();
                    group.push(Sample {
                        line: l,
                        ink: points,
                        priority,
                    });
                }
            }
        }
        bank
    }

    pub fn select(
        &self,
        l: &'a Line,
        row: &Row,
        chars: &mut [char],
        area: Rect,
        base: &RgbImage,
        grid: &GrayImage,
    ) -> Vec<Stamp<'_>> {
        let mut stamps = vec![];
        if self.shapes.is_empty() || row.keep || row.adaptive.is_some() {
            return stamps;
        }
        let Some(key) = Paper::from(l) else {
            return stamps;
        };
        let pitch = key.pitch as f64;
        for (i, (c, &pos)) in chars.iter_mut().zip(&row.positions).enumerate() {
            if i > 0 && (pos - row.positions[i - 1] - pitch).abs() > 0.2
                || row
                    .positions
                    .get(i + 1)
                    .is_some_and(|next| (next - pos - pitch).abs() > 0.2)
            {
                continue;
            }
            let Some(options) = self.shapes.get(&(key, *c)) else {
                continue;
            };
            let Some(glyph) = options
                .iter()
                .filter(|s| s.line.ink.intersect(l.ink).area() == 0 && s.line.ink.y != l.ink.y)
                .min_by(|a, b| a.priority.total_cmp(&b.priority))
            else {
                continue;
            };
            let (x, y) = (pos.round() as i32, row.baseline);
            if !glyph.ink.iter().all(|p| {
                let (cx, cy) = (x + p.dx as i32, y + p.dy as i32);
                let dest = ((cx - area.x) as u32, (cy - area.y) as u32);
                area.contains(cx, cy) && base[dest].0 == key.background && grid[dest][0] == 0
            }) {
                continue;
            }
            stamps.push(Stamp {
                ink: &glyph.ink,
                x,
                y,
            });
            *c = '\u{3000}';
        }
        stamps
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Face, StyleRun};

    fn measured_line() -> Line {
        let mut l = Line {
            ink: Rect::new(0, 0, 160, 19),
            erase: GrayImage::from_pixel(160, 19, image::Luma([255])),
            bg: [255; 3],
            fg: [30; 3],
            ..Default::default()
        };
        l.reading.score = 1.;
        l.reading.text = "云开日出春暖花开".into();
        l.fit.positions = (0..8).map(|i| 20. * f64::from(i)).collect();
        l.fit.baseline = 17;
        l.fit.similarity = 0.96;
        l.fit.uniform_replacement = Some(StyleRun {
            start: 0,
            end: 8,
            face: Face::new("Microsoft YaHei", 20., 400, 113),
            dy: 0,
            subpixel: true,
            lut: crate::pixels::linear_lut(l.bg, l.fg),
        });
        l
    }

    #[test]
    fn adaptive_and_kept_rows_are_neither_donors_nor_targets() {
        use crate::reader::AdaptiveStyle;
        use std::sync::Arc;
        let first = measured_line();
        let mut second = first.clone();
        second.ink.y += 24;
        second.fit.baseline += 24;
        let source = RgbImage::from_fn(160, 48, |x, y| {
            image::Rgb(
                if (4..16).contains(&(x % 20)) && (3..17).contains(&(y % 24)) {
                    first.fg
                } else {
                    first.bg
                },
            )
        });
        let doc = Document {
            source,
            lines: vec![first, second],
            grid: GrayImage::new(160, 48),
            ..Default::default()
        };
        let mut page = Page {
            rows: doc
                .lines
                .iter()
                .map(|l| Row {
                    text: l.text().to_owned(),
                    positions: l.fit.positions.clone(),
                    baseline: l.fit.baseline,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let bank = Bank::new(&doc, &page);
        let base = RgbImage::from_pixel(160, 48, image::Rgb([255; 3]));
        let count = |r: &Row| {
            let mut chars = r.text.chars().collect::<Vec<_>>();
            bank.select(
                &doc.lines[0],
                r,
                &mut chars,
                Rect::image(&base),
                &base,
                &doc.grid,
            )
            .len()
        };
        assert_eq!(count(&page.rows[0]), 8);
        page.rows[0].keep = true;
        assert!(Bank::new(&doc, &page).shapes.is_empty());
        assert_eq!(count(&page.rows[0]), 0);
        page.rows[0].keep = false;
        page.rows[0].adaptive = Some(Arc::new(AdaptiveStyle {
            body: true,
            reliable: false,
            runs: vec![doc.lines[0].fit.uniform_replacement.clone().unwrap()],
        }));
        assert!(Bank::new(&doc, &page).shapes.is_empty());
        assert_eq!(count(&page.rows[0]), 0);
    }

    #[test]
    fn identical_pitch_cannot_merge_different_physical_strokes() {
        let mut l = measured_line();
        let regular = Paper::from(&l).unwrap();
        for (em, weight, mode) in [(19., 400, 113), (20., 500, 113), (20., 400, 112)] {
            let mut other = l.clone();
            let run = other.fit.uniform_replacement.as_mut().unwrap();
            run.face = Face::new(&run.face.family, em, weight, mode);
            other.fit.tracking = 20. - em;
            assert!(Paper::from(&other).is_some_and(|key| key != regular));
        }
        l.tune.literal = Some("固定标题".into());
        assert!(Paper::from(&l).is_none());
        l.tune.literal = None;
        l.tune.enabled = false;
        assert!(Paper::from(&l).is_none());
    }
}
