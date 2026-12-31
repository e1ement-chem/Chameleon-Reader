//! Offline PP-OCR inference. The line recognizers carry their own CTC dictionaries.
use crate::model::{Reading, Rect};
use crate::vision::connected;
use anyhow::{Context, Result, ensure};
use image::{Rgb, RgbImage};
use ort::session::Session;
use ort::value::Tensor;
use std::path::{Path, PathBuf};

pub(crate) type Lattice = Vec<Vec<Vec<char>>>;

pub struct Ocr {
    models: Models,
    detector: Option<Session>,
    readers: Option<(Recognizer, Recognizer)>,
    candidates: Lattice,
}

struct Models {
    detector: PathBuf,
    recognizer: PathBuf,
    server: PathBuf,
}

impl Models {
    fn resolve(root: &Path) -> Result<Self> {
        let model = |name: &str| {
            let path = root.join(name);
            ensure!(path.is_file(), "缺少 {name}，请解压完整的便携包");
            Ok::<_, anyhow::Error>(path)
        };
        Ok(Self {
            detector: model("PP-OCRv6_det_medium.onnx")?,
            recognizer: model("PP-OCRv6_rec_medium.onnx")?,
            server: model("ch_PP-OCRv5_rec_server.onnx")?,
        })
    }
}

struct Recognizer {
    session: Session,
    alphabet: Alphabet,
}

// The CTC dictionary can contain multi-scalar labels. Keep one flat UTF-8
// buffer and boundaries rather than allocating a String for each label.
struct Alphabet {
    labels: String,
    ends: Vec<usize>,
}
impl Alphabet {
    fn new(raw: &str) -> Self {
        let mut labels = String::with_capacity(raw.len() + 1);
        let mut ends = vec![0]; // CTC blank
        for symbol in raw.lines().chain([" "]) {
            labels.push_str(symbol);
            ends.push(labels.len());
        }
        Self { labels, ends }
    }
    fn label(&self, i: usize) -> &str {
        &self.labels[self.ends[i.saturating_sub(1)]..self.ends[i]]
    }
    fn len(&self) -> usize {
        self.ends.len()
    }
}

fn session(path: &Path) -> Result<Session> {
    fn build(path: &Path) -> ort::Result<Session> {
        let n = std::thread::available_parallelism().map_or(4, usize::from);
        Session::builder()?
            // Screen selections change shape on almost every invocation.
            // Do not retain the largest activation arena for the next crop.
            .with_execution_providers([ort::ep::CPU::default()
                .with_arena_allocator(false)
                .build()
                .error_on_failure()])?
            .with_memory_pattern(false)?
            .with_intra_threads((n / 2).clamp(1, 8))?
            .with_inter_threads(1)?
            .with_intra_op_spinning(false)?
            .with_inter_op_spinning(false)?
            .with_log_level(ort::logging::LogLevel::Error)?
            .commit_from_file(path)
    }
    build(path).with_context(|| format!("无法载入 OCR 模型 {}", path.display()))
}

impl Ocr {
    pub fn new(model_dir: &Path, dll_path: &Path) -> Result<Self> {
        let models = Models::resolve(model_dir)?;
        ort::init_from(dll_path)
            .with_context(|| format!("无法加载 ONNX Runtime {}", dll_path.display()))?
            .commit();
        Ok(Self {
            models,
            detector: None,
            readers: None,
            candidates: Vec::new(),
        })
    }

    /// The locator needs no text decoder. Avoid retaining both recognizers
    /// while the detector processes a potentially full-window screenshot.
    pub fn prepare_detector(&mut self) -> Result<()> {
        if self.detector.is_none() {
            self.readers = None;
            self.detector = Some(session(&self.models.detector)?);
        }
        Ok(())
    }

    pub(super) fn detect(&mut self, rgb: &RgbImage) -> Result<Vec<Rect>> {
        const BORDER: i32 = 20;
        let (w, h) = rgb.dimensions();
        if w.min(h) < 4 {
            return Ok(Vec::new());
        }
        self.prepare_detector()?;
        let iw = w as i32 + BORDER * 2;
        let ih = h as i32 + BORDER * 2;
        let long = iw.max(ih) as f64;
        let scale = (1100. / long).clamp(1., 3.).min(1900. / long);
        let size = |s: i32| ((f64::from(s) * scale / 32.).round_ties_even() as usize).max(1) * 32;
        let (dw, dh) = (size(iw), size(ih));
        // Pad and resize directly into planar BGR. Padding is replicated so very
        // small selections retain the context of a full-size screenshot.
        let xmap = bilinear_axis(iw, dw, BORDER);
        let ymap = bilinear_axis(ih, dh, BORDER);
        let mut pixels = vec![0f32; 3 * dh * dw];
        for (dy, &(y0, y1, fy)) in ymap.iter().enumerate() {
            for (dx, &(x0, x1, fx)) in xmap.iter().enumerate() {
                let mix = |y| {
                    let a = rgb.get_pixel(x0, y).0;
                    let b = rgb.get_pixel(x1, y).0;
                    let mut row = [0; 3];
                    for c in 0..3 {
                        row[c] = (a[c] as i32) * (2048 - fx) + (b[c] as i32) * fx;
                    }
                    row
                };
                let (u, v) = (mix(y0), mix(y1));
                for c in 0..3 {
                    // Match the two fixed-point passes of the 8-bit linear filter.
                    let value =
                        ((((u[c] >> 4) * (2048 - fy)) >> 16) + (((v[c] >> 4) * fy) >> 16) + 2) >> 2;
                    pixels[(2 - c) * dh * dw + dy * dw + dx] = value as f32 * (1. / 127.5) - 1.;
                }
            }
        }
        let input = Tensor::from_array(([1usize, 3, dh, dw], pixels))?;
        let results = self.detector.as_mut().unwrap().run(ort::inputs![input])?;
        let (shape, probs) = results[0].try_extract_tensor::<f32>()?;
        ensure!(
            shape.len() == 4 && shape[0] == 1 && shape[1] == 1 && shape[2] > 0 && shape[3] > 0,
            "检测器返回了异常维度 {shape:?}"
        );
        let (mw, mh) = (shape[3] as usize, shape[2] as usize);
        let (sx, sy) = (iw as f64 / mw as f64, ih as f64 / mh as f64);
        let mut flags: Vec<_> = probs.iter().map(|p| u8::from(*p > 0.23)).collect();
        let mut boxes = Vec::new();
        connected(mw, &mut flags, true, |r, points| {
            if points.len() < 6 || (f64::from(r.w) * sx).max(f64::from(r.h) * sy) < 3. {
                return;
            }
            let conf = points.iter().map(|&id| probs[id]).sum::<f32>() / points.len() as f32;
            if conf < 0.43 {
                return;
            }
            let core = Rect::new(
                (r.x as f64 * sx).round_ties_even() as i32 - BORDER,
                (r.y as f64 * sy).round_ties_even() as i32 - BORDER,
                ((r.w as f64 * sx).round_ties_even() as i32).max(1),
                ((r.h as f64 * sy).round_ties_even() as i32).max(1),
            )
            .intersect(Rect::image(rgb));
            if core.area() > 0 {
                boxes.push(core)
            }
        });
        boxes.sort_by_key(|r| (r.y, r.x));
        Ok(boxes)
    }

    pub fn read_line(&mut self, crop: &RgbImage) -> Result<(Reading, Vec<Reading>)> {
        self.candidates.clear();
        if crop.width() == 0 || crop.height() == 0 {
            return Ok((Reading::default(), Vec::new()));
        }
        if self.readers.is_none() {
            self.detector = None;
            self.readers = Some((
                Recognizer::open(&self.models.recognizer)?,
                Recognizer::open(&self.models.server)?,
            ));
        }
        let (reader, server) = self.readers.as_mut().unwrap();
        let primary = reader.read(crop, 0.16, &mut self.candidates)?;
        let mut runs = vec![primary, server.read(crop, 0.14, &mut self.candidates)?];
        let dark = crop.as_raw().iter().filter(|&&x| x < 100).count() > crop.as_raw().len() / 2;
        if runs[0].score < 0.87 || runs[0].text != runs[1].text || dark {
            runs.push(reader.read(&monochrome(crop), 0.22, &mut self.candidates)?);
        }
        let votes: Vec<_> = runs
            .iter()
            .map(|r| {
                let count = runs.iter().filter(|v| v.text == r.text).count();
                r.score + 0.06 * (count - 1) as f64
            })
            .collect();
        let mut rank: Vec<_> = (0..runs.len()).collect();
        rank.sort_by(|&a, &b| votes[b].total_cmp(&votes[a]));
        let first = std::mem::take(&mut runs[rank[0]]);
        let mut alternatives = Vec::<Reading>::new();
        for &index in &rank[1..] {
            if runs[index].text != first.text
                && !alternatives.iter().any(|a| a.text == runs[index].text)
            {
                alternatives.push(std::mem::take(&mut runs[index]));
            }
        }
        Ok((first, alternatives))
    }

    /// Keep hypotheses from both CTC decoders, including alternatives that
    /// were not present in either top-1 transcript. Only compare aligned runs.
    pub(crate) fn hypotheses(&self) -> &Lattice {
        &self.candidates
    }
    pub(crate) fn take_hypotheses(&mut self) -> Lattice {
        std::mem::take(&mut self.candidates)
    }
}
pub(crate) fn choices(candidates: &Lattice, idx: usize, len: usize) -> Vec<char> {
    let mut out = Vec::new();
    for lattice in candidates {
        if lattice.len() == len {
            for &ch in &lattice[idx] {
                if !out.contains(&ch) {
                    out.push(ch);
                }
            }
        }
    }
    out
}

fn bilinear_axis(src: i32, dst: usize, border: i32) -> Vec<(u32, u32, i32)> {
    let clamp = |x: i32| (x - border).clamp(0, src - 2 * border - 1) as u32;
    (0..dst)
        .map(|x| {
            let pos = ((x as f64 + 0.5) * src as f64 / dst as f64 - 0.5) as f32;
            let left = pos.floor() as i32;
            let frac = ((pos - pos.floor()) * 2048.).round_ties_even() as i32;
            (clamp(left), clamp(left + 1), frac)
        })
        .collect()
}

fn cubic_axis(src: u32, dst: usize) -> Vec<[(u32, f32); 4]> {
    const A: f32 = -0.75;
    (0..dst)
        .map(|i| {
            let pos = ((i as f64 + 0.5) * src as f64 / dst as f64 - 0.5) as f32;
            let p = pos.floor() as i32;
            let t = pos - p as f32;
            let outer = |u: f32| ((A * u - 5. * A) * u + 8. * A) * u - 4. * A;
            let inner = |u: f32| ((A + 2.) * u - (A + 3.)) * u * u + 1.;
            let a = outer(1. + t);
            let b = inner(t);
            let c = inner(1. - t);
            let weights = [a, b, c, 1. - a - b - c];
            std::array::from_fn(|n| {
                (
                    (p + n as i32 - 1).clamp(0, src as i32 - 1) as u32,
                    weights[n],
                )
            })
        })
        .collect()
}

fn normalized_line(
    src: &RgbImage,
    width: usize,
    stride: usize,
    bg: Rgb<u8>,
    px: u32,
    py: u32,
) -> Vec<f32> {
    let mut input = vec![0.; 3 * 48 * stride];
    let xm = cubic_axis(src.width() + 2 * px, width);
    let ym = cubic_axis(src.height() + 2 * py, 48);
    // Bicubic interpolation touches at most four consecutive source rows.
    // Cache just those four rows and sample the padding virtually.
    let mut tmp = vec![[0f32; 3]; width * 4];
    let mut rows = [u32::MAX; 4];
    for (dy, weights) in ym.iter().enumerate() {
        for &(y, _) in weights {
            let slot = y as usize % 4;
            if rows[slot] == y {
                continue;
            }
            rows[slot] = y;
            for (dx, columns) in xm.iter().enumerate() {
                let mut v = [0f32; 3];
                for &(x, coeff) in columns {
                    let pixel = src
                        .get_pixel_checked(x.wrapping_sub(px), y.wrapping_sub(py))
                        .unwrap_or(&bg);
                    for c in 0..3 {
                        v[c] += pixel[c] as f32 * coeff;
                    }
                }
                tmp[slot * width + dx] = v;
            }
        }
        for x in 0..width {
            for c in 0..3 {
                let value: f32 = weights
                    .iter()
                    .map(|&(y, k)| tmp[y as usize % 4 * width + x][c] * k)
                    .sum();
                input[((2 - c) * 48 + dy) * stride + x] =
                    value.round_ties_even().clamp(0., 255.) * (1. / 127.5) - 1.;
            }
        }
    }
    input
}

fn percentile(hist: &[usize; 256], p: f64) -> f64 {
    let total = hist.iter().sum::<usize>();
    let rank = total.saturating_sub(1) as f64 * p;
    let at = |n: usize| {
        let mut sum = 0;
        for (i, &cnt) in hist.iter().enumerate() {
            sum += cnt;
            if sum > n {
                return i as f64;
            }
        }
        0.
    };
    let low = at(rank.floor() as usize);
    low + (at(rank.ceil() as usize) - low) * rank.fract()
}

fn monochrome(crop: &RgbImage) -> RgbImage {
    let mut levels = [0usize; 256];
    let grayscale: Vec<_> = crop
        .pixels()
        .map(|p| {
            let value = ((p[0] as u32 * 4899 + p[1] as u32 * 9617 + p[2] as u32 * 1868 + 8192)
                >> 14) as usize;
            levels[value] += 1;
            value as u8
        })
        .collect();
    let invert = percentile(&levels, 0.5) < 128.;
    if invert {
        levels.reverse();
    }
    let lo = percentile(&levels, 0.01);
    let hi = percentile(&levels, 0.97);
    let mut result = RgbImage::new(crop.width(), crop.height());
    for (dest, gray) in result.pixels_mut().zip(grayscale) {
        let g = if invert { 255 - gray } else { gray };
        *dest = Rgb([((g as f64 - lo) * 255. / (hi - lo).max(10.)) as u8; 3]);
    }
    result
}

impl Recognizer {
    fn open(path: &Path) -> Result<Self> {
        let session = session(path)?;
        let alphabet = session
            .metadata()?
            .custom("character")
            .context("识别模型没有 CTC 字典")?;
        Ok(Self {
            session,
            alphabet: Alphabet::new(&alphabet),
        })
    }

    fn read(
        &mut self,
        crop: &RgbImage,
        padding: f64,
        candidates: &mut Vec<Vec<Vec<char>>>,
    ) -> Result<Reading> {
        let (w, h) = crop.dimensions();
        let mut hist = [[0usize; 256]; 3];
        for p in crop.pixels() {
            for channel in 0..3 {
                hist[channel][p[channel] as usize] += 1;
            }
        }
        let bg = Rgb(hist.map(|h| percentile(&h, 0.5) as u8));
        let px = (0.14 * h as f64).round_ties_even().max(1.) as u32;
        let py = (padding * h as f64).round_ties_even() as u32;
        let padded_width = w + px * 2;
        let width = ((48. * padded_width as f64 / (h + py * 2) as f64).round_ties_even() as usize)
            .clamp(8, 3072);
        let stride = width.max(320).next_multiple_of(8);
        let input = Tensor::from_array((
            [1usize, 3, 48, stride],
            normalized_line(crop, width, stride, bg, px, py),
        ))?;
        let output = self.session.run(ort::inputs![input])?;
        let (shape, probs) = output[0].try_extract_tensor::<f32>()?;
        ensure!(
            shape.len() == 3 && shape[0] == 1 && shape[2] as usize == self.alphabet.len(),
            "识别结果与 CTC 字典不匹配 {shape:?}"
        );
        let mut result = Reading::default();
        let mut lattice = Vec::new();
        let mut last = 0;
        for (i, step) in probs.chunks_exact(self.alphabet.len()).enumerate() {
            let mut best = 0;
            for index in 1..step.len() {
                if step[index] > step[best] {
                    best = index;
                }
            }
            if best != 0 && best != last {
                let mut top = [(0.0f32, 0usize); 16];
                for (j, &p) in step.iter().enumerate().skip(1) {
                    if p <= top[15].0 {
                        continue;
                    }
                    let i = top.partition_point(|&(v, _)| v >= p);
                    top.copy_within(i..15, i + 1);
                    top[i] = (p, j);
                }
                lattice.push(
                    top.into_iter()
                        .filter_map(|(_, i)| self.alphabet.label(i).chars().next())
                        .collect(),
                );
                result.text.push_str(self.alphabet.label(best));
                result.scores.push(step[best] as f64);
                result.centers.push(
                    (i as f64 + 0.5) / shape[1] as f64 * stride as f64 / width as f64
                        * padded_width as f64
                        - px as f64,
                );
            }
            last = best;
        }
        if !result.scores.is_empty() {
            result.score = result.scores.iter().sum::<f64>() / result.scores.len() as f64;
        }
        candidates.push(lattice);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_model_set_is_required_before_loading() -> Result<()> {
        use std::{
            fs,
            time::{SystemTime, UNIX_EPOCH},
        };
        let folder = std::env::temp_dir().join(format!(
            "chameleon-models-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
        ));
        fs::create_dir(&folder)?;
        let det = folder.join("PP-OCRv6_det_medium.onnx");
        let rec = folder.join("PP-OCRv6_rec_medium.onnx");
        let server = folder.join("ch_PP-OCRv5_rec_server.onnx");
        for f in [&det, &rec, &server] {
            assert!(Models::resolve(&folder).is_err());
            fs::write(f, [])?;
        }
        let models = Models::resolve(&folder)?;
        assert_eq!(models.detector, det);
        assert_eq!(models.recognizer, rec);
        assert_eq!(models.server, server);
        for f in [det, rec, server] {
            fs::remove_file(f)?;
        }
        fs::remove_dir(folder)?;
        Ok(())
    }
    #[test]
    fn alphabet_preserves_multiscalar_labels_and_ctc_blank() {
        let labels = Alphabet::new("你\r\n🚀\nAB\ne\u{301}\n");
        assert_eq!(
            (0..labels.len())
                .map(|i| labels.label(i))
                .collect::<Vec<_>>(),
            ["", "你", "🚀", "AB", "e\u{301}", " "]
        );
    }
    #[test]
    fn rolling_rows_match_bicubic_resampling_with_physical_padding() {
        for (w, h, p, q, width) in [
            (7, 1, 1, 0, 10),
            (63, 13, 3, 2, 221),
            (14, 75, 2, 7, 8),
            (119, 275, 5, 14, 31),
        ] {
            let image = RgbImage::from_fn(w, h, |x, y| {
                Rgb([(x * 7) as u8, (y * 11) as u8, (x * y) as u8])
            });
            let bg = Rgb([105, 14, 227]);
            let mut padded = RgbImage::from_pixel(w + 2 * p, h + 2 * q, bg);
            image::imageops::replace(&mut padded, &image, p as i64, q as i64);
            let found = normalized_line(&image, width, width, bg, p, q);
            let xm = cubic_axis(padded.width(), width);
            let ym = cubic_axis(padded.height(), 48);
            for (i, sample) in found.into_iter().enumerate() {
                let (row, x) = (i / width, i % width);
                let c = 2 - row / 48;
                let value = ym[row % 48]
                    .iter()
                    .map(|&(y, k)| {
                        let mut pixel = 0f32;
                        for &(x, weight) in &xm[x] {
                            pixel += padded[(x, y)][c] as f32 * weight;
                        }
                        pixel * k
                    })
                    .sum::<f32>();
                let expected = value.round_ties_even().clamp(0., 255.) * (1. / 127.5) - 1.;
                assert_eq!(sample.to_bits(), expected.to_bits());
            }
        }
    }

    #[test]
    fn constant_line_and_padding() {
        let im = RgbImage::from_pixel(21, 5, Rgb([255, 0, 127]));
        let tensor = normalized_line(&im, 89, 320, Rgb([255; 3]), 0, 0);
        for row in 0..48 {
            assert!(
                tensor[row * 320 + 89..(row + 1) * 320]
                    .iter()
                    .all(|p| *p == 0.)
            );
            assert!(
                tensor[(48 + row) * 320..(48 + row) * 320 + 89]
                    .iter()
                    .all(|p| *p == -1.0)
            );
            assert!(
                tensor[(96 + row) * 320..(96 + row) * 320 + 89]
                    .iter()
                    .all(|p| *p == 1.)
            );
        }
    }
}
