#[path = "decoration.rs"]
mod decoration;
mod edge_ink;
mod opening;
mod pipeline;
pub mod style_memory;
use crate::{fitting, inline, model::*, ocr::Ocr, pixels::*, raster, vision};
use anyhow::{Result, bail, ensure};
use image::{GrayImage, RgbImage};
use std::{
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};

pub fn open_ocr() -> Result<Ocr> {
    let dir = std::env::current_exe()?.parent().unwrap().to_owned();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut models = dir.join("models");
    let mut dll = dir.join("onnxruntime.dll");
    // Development builds can use the model source directory. The standalone
    // release loads all runtime files from its own package.
    if dir.starts_with(root.join("target")) {
        if !models.exists() {
            models = root.join("../anytext/models69")
        }
        if !dll.is_file() {
            dll = root.join("runtime/onnxruntime.dll")
        }
    }
    ensure!(dll.is_file(), "缺少 onnxruntime.dll，请解压完整的便携包。");
    ensure!(
        models.is_dir(),
        "找不到 models 目录，请将模型与程序一起解压。"
    );
    Ocr::new(&models, &dll)
}

/// The last successful frame exists in this process only. The optional
/// persistent face hints are separate and never retain any frame data.
#[derive(Default)]
pub struct RecognitionCache {
    last: Option<Document>,
    deep: bool,
    revision: u64,
    pub reused: usize,
}

#[derive(Clone, Copy)]
enum Reuse<'a> {
    Cached(&'a Document),
    Relocated(&'a Document),
}
struct Output<'a, 'b> {
    reused: &'a mut usize,
    preview: Option<&'b mut dyn FnMut(Document)>,
}
impl RecognitionCache {
    /// Moving an accepted overlay preserves its existing glyph decisions
    /// only on byte-identical text regions. Re-run the detector, masks and
    /// review for the new frame. Never let a user-edited relocation poison
    /// the ordinary OCR cache, which can be used by unrelated documents.
    pub fn analyze_relocation(
        &mut self,
        ocr: &mut Ocr,
        source: RgbImage,
        deep: bool,
        cancel: &AtomicBool,
        previous: &Document,
    ) -> Result<Document> {
        self.reused = 0;
        ensure!(!cancel.load(Ordering::Acquire), "重吸附已取消");
        ensure!(
            previous.source.dimensions() == source.dimensions(),
            "选区尺寸已变化，请重新框选"
        );
        recognize(
            ocr,
            source,
            deep,
            cancel,
            |_, _| {},
            Some(Reuse::Relocated(previous)),
            Output {
                reused: &mut self.reused,
                preview: None,
            },
        )
    }
    /// Reopening a byte-identical frame need not reload the OCR sessions
    /// after the user has been reading with the decoder unloaded.
    pub fn matching_frame(&self, source: &RgbImage, deep: bool) -> Option<Document> {
        self.last
            .as_ref()
            .filter(|d| {
                self.deep == deep
                    && self.revision == crate::font_index::generation()
                    && d.source == *source
            })
            .cloned()
    }
    pub fn analyze(
        &mut self,
        ocr: &mut Ocr,
        source: RgbImage,
        deep: bool,
        cancel: &AtomicBool,
        progress: impl FnMut(usize, usize),
    ) -> Result<Document> {
        self.compute(ocr, source, deep, cancel, progress, None)
    }
    /// Show measured and reviewed rows as each complete visual block is
    /// ready. The returned document is the ordinary complete analysis.
    pub fn begin_read(
        &mut self,
        ocr: &mut Ocr,
        source: RgbImage,
        deep: bool,
        cancel: &AtomicBool,
        mut present: impl FnMut(Document),
    ) -> Result<Document> {
        self.compute(ocr, source, deep, cancel, |_, _| {}, Some(&mut present))
    }
    fn compute(
        &mut self,
        ocr: &mut Ocr,
        source: RgbImage,
        deep: bool,
        cancel: &AtomicBool,
        progress: impl FnMut(usize, usize),
        preview: Option<&mut dyn FnMut(Document)>,
    ) -> Result<Document> {
        self.reused = 0;
        ensure!(!cancel.load(Ordering::Relaxed), "已取消识别");
        let revision = crate::font_index::generation();
        // Never overlap a stale full-screen backing image with the detector.
        if self.deep != deep
            || self.revision != revision
            || self
                .last
                .as_ref()
                .is_some_and(|d| d.source.dimensions() != source.dimensions())
        {
            self.last = None;
        }
        let prev = self.last.as_ref();
        if let Some(doc) = prev
            && doc.source == source
        {
            self.reused = doc.lines.len();
            drop(source);
            return Ok(doc.clone());
        }
        let doc = recognize(
            ocr,
            source,
            deep,
            cancel,
            progress,
            prev.map(Reuse::Cached),
            Output {
                reused: &mut self.reused,
                preview,
            },
        )?;
        if !cancel.load(Ordering::Relaxed) {
            self.deep = deep;
            self.revision = revision;
            self.last = None;
            if cacheable(&doc) {
                self.last = Some(doc.clone());
            }
        }
        Ok(doc)
    }
}

// This is an optional second copy of the current document. Count grid,
// erase and fill bitmaps in addition to RGB, plus the large per-run LUTs.
fn cacheable(doc: &Document) -> bool {
    use std::mem::size_of_val;
    let mut bytes = doc.source.len() + doc.grid.len() + size_of_val(doc.lines.as_slice());
    for line in &doc.lines {
        bytes += line.erase.len()
            + line.fill.len()
            + size_of_val(line.fit.runs.as_slice())
            + size_of_val(line.fit.positions.as_slice());
        for reading in std::iter::once(&line.reading).chain(&line.alternatives) {
            bytes += reading.text.len()
                + size_of_val(reading.centers.as_slice())
                + size_of_val(reading.scores.as_slice());
        }
    }
    bytes <= 12 * 1024 * 1024
}

#[test]
fn avoid_retaining_a_second_large_ocr_canvas() {
    let mut d = Document {
        source: RgbImage::new(1920, 1080),
        grid: GrayImage::new(1920, 1080),
        ..Default::default()
    };
    assert!(cacheable(&d));
    d.lines.push(Line {
        fill: RgbImage::new(1920, 600),
        erase: GrayImage::new(1920, 600),
        ..Default::default()
    });
    assert!(!cacheable(&d));
}

fn same_region(a: &RgbImage, b: &RgbImage, r: Rect) -> bool {
    let stride = 3 * a.width() as usize;
    (r.y..r.bottom()).all(|y| {
        let start = y as usize * stride + r.x as usize * 3;
        let range = start..start + r.w as usize * 3;
        a.as_raw()[range.clone()] == b.as_raw()[range]
    })
}

pub fn analyze(
    ocr: &mut Ocr,
    source: RgbImage,
    deep: bool,
    cancel: &AtomicBool,
    progress: impl FnMut(usize, usize),
) -> Result<Document> {
    recognize(
        ocr,
        source,
        deep,
        cancel,
        progress,
        None,
        Output {
            reused: &mut 0,
            preview: None,
        },
    )
}

// A set of manually chosen crops can locate all rows first, then run the
// recognizers once. No neighboring crop participates in detection, style
// prediction or finalization. Only the detector's results are retained.
pub(crate) struct Detection {
    ticket: Option<style_memory::Ticket>,
    pub(crate) lines: Vec<Line>,
    frames: Vec<Rect>,
    pub(crate) grid: GrayImage,
}

impl Detection {
    pub(crate) fn locate(ocr: &mut Ocr, source: &RgbImage) -> Result<Self> {
        let ticket = style_memory::begin();
        let (lines, frames, grid) = vision::locate(source, ocr)?;
        Ok(Self {
            ticket,
            lines,
            frames,
            grid,
        })
    }

    pub(crate) fn analyze(
        self,
        ocr: &mut Ocr,
        source: RgbImage,
        deep: bool,
        cancel: &AtomicBool,
        progress: impl FnMut(usize, usize),
    ) -> Result<Document> {
        fit_detected(
            ocr,
            (source, self),
            deep,
            cancel,
            progress,
            None,
            Output {
                reused: &mut 0,
                preview: None,
            },
        )
    }
}

fn recognize(
    ocr: &mut Ocr,
    source: RgbImage,
    deep: bool,
    cancel: &AtomicBool,
    progress: impl FnMut(usize, usize),
    previous: Option<Reuse<'_>>,
    output: Output<'_, '_>,
) -> Result<Document> {
    let found = Detection::locate(ocr, &source)?;
    fit_detected(
        ocr,
        (source, found),
        deep,
        cancel,
        progress,
        previous,
        output,
    )
}

fn fit_detected(
    ocr: &mut Ocr,
    input: (RgbImage, Detection),
    deep: bool,
    cancel: &AtomicBool,
    mut progress: impl FnMut(usize, usize),
    previous: Option<Reuse<'_>>,
    output: Output<'_, '_>,
) -> Result<Document> {
    let (
        source,
        Detection {
            ticket,
            mut lines,
            frames,
            mut grid,
        },
    ) = input;
    let n = lines.len();
    let mut choices = vec![vec![]; n];
    // Avoid streaming tiny selections or retaining multiple full-screen
    // buffers. The channel is private to this scope; each line is sent once.
    let mut opening = output
        .preview
        .filter(|_| (7..=140).contains(&n) && source.len() <= 13 * 1024 * 1024)
        .map(|cb| opening::Opening::new(cb, &lines));
    let reused = output.reused;
    // OCR sessions stay on their owning thread. For long difficult paragraphs,
    // overlap independent CPU glyph searches while the next row is decoded.
    // Keep one deterministic result slot per row and a bounded number of lanes.
    let lanes =
        std::thread::available_parallelism().map_or(1, |v| v.get().saturating_sub(1).clamp(1, 5));
    let parallel = lanes > 1 && lines.iter().filter(|l| l.ink.w >= 360).count() >= 3;
    let mut context = pipeline::Context::default();
    let mut completed = 0;
    progress(completed, n);
    let sink = opening.as_ref().map(|(_, tx)| tx.clone());
    std::thread::scope(|scope| -> Result<()> {
        let mut workers = std::collections::VecDeque::<pipeline::Worker<'_>>::new();
        for (i, l) in lines.iter_mut().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                bail!("已取消识别")
            }
            if let Some((out, _)) = &mut opening {
                out.poll(&source, &frames, &grid, cancel)
            }
            let old = previous.and_then(|mode| {
                let (prev, relocated) = match mode {
                    Reuse::Cached(doc) => (doc, false),
                    Reuse::Relocated(doc) => (doc, true),
                };
                prev.lines.iter().find(|p| {
                    p.ink == l.ink
                    // A neighbour growing by a pixel can move the boundary
                    // in blank space. Only the actual proof crop matters.
                    && p.zone.intersect(l.ink.pad(4,4)) == l.zone.intersect(l.ink.pad(4,4))
                    && p.bg == l.bg
                    && p.erase == l.erase
                    && p.fill == l.fill
                    // A neighbouring icon or a detached underline may have
                    // changed outside the ordinary four-pixel fit crop.
                    && p.icons.is_empty() && p.underlines.is_empty()
                    && (if relocated {
                        !p.manual && !p.text().is_empty()
                            && p.fit.positions.len()==p.text().chars().count()
                    }else{
                        p.fit.exact>=0.99 && p.reading.score>=0.90 && p.text().chars().count()>=3
                    })
                    && same_region(
                        &source,
                        &prev.source,
                        l.ink.pad(5, 5).intersect(Rect::image(&source)),
                    )
                })
            });
            // In an ordinary paragraph, start fitting the next row while
            // the previous one finishes. When the predicted font context
            // changes, commit() refits before publishing anything.
            let wide = l.ink.w >= 360 && l.ink.h > 3;
            let queue = parallel
                && wide
                && old.is_none()
                && (context.difficult || n >= 7 && !deep && context.can_predict());
            while let Some(work) = workers.front()
                && (work.handle.is_finished()
                    || if queue {
                        workers.len() >= lanes
                    } else {
                        !work.independent
                    })
            {
                let work = workers.pop_front().unwrap();
                context.commit(work, &source, deep, cancel, &mut choices, sink.as_ref())?;
                completed += 1;
                progress(completed, n);
                if let Some((out, _)) = &mut opening {
                    out.poll(&source, &frames, &grid, cancel);
                }
            }
            if let Some(old) = old {
                l.reading = old.reading.clone();
                l.alternatives = old.alternatives.clone();
                l.fit = old.fit.clone();
                *reused += 1;
            } else if queue {
                read(l, &source, ocr)?;
                let job = pipeline::Job::new(i, l, ocr.take_hypotheses(), &context);
                let src = &source;
                let worker = std::thread::Builder::new()
                    .name("chameleon-glyphs".into())
                    .stack_size(8 << 20);
                workers.push_back(pipeline::Worker {
                    independent: context.difficult,
                    handle: worker.spawn_scoped(scope, move || job.fit(src, deep, cancel))?,
                });
                continue;
            } else {
                analyze_one(l, &source, ocr, &context.prior, deep, None)?;
                if l.ink.w >= 360 && l.fit.exact < 0.94 {
                    context.difficult = true;
                }
            }
            if let Some(tx) = &sink {
                let _ = tx.send((i, l.clone()));
            }
            if l.text().chars().count() == 1 && l.reading.score > 0. {
                choices[i] = crate::ocr::choices(ocr.hypotheses(), 0, 1);
            }
            context.observe(l);
            completed += 1;
            progress(completed, n);
        }
        for work in workers {
            context.commit(work, &source, deep, cancel, &mut choices, sink.as_ref())?;
            completed += 1;
            progress(completed, n);
            if let Some((out, _)) = &mut opening {
                out.poll(&source, &frames, &grid, cancel);
            }
        }
        Ok(())
    })?;
    ensure!(!cancel.load(Ordering::Relaxed), "已取消识别");
    crate::peers::refine(&source, &mut lines, &choices);
    finalize(&source, &mut lines, &mut grid);
    ensure!(!cancel.load(Ordering::Relaxed), "已取消识别");
    style_memory::remember(ticket, &lines);
    Ok(Document {
        source,
        lines,
        frames,
        grid,
        holes: vec![],
        icon_groups: vec![],
    })
}

fn finalize(source: &RgbImage, lines: &mut Vec<Line>, grid: &mut GrayImage) {
    // A detached rule is only a provisional glyph. Do not expose it as
    // recognized text unless an actual neighboring font verified it.
    lines.retain(|l| {
        l.manual
            || !(l.text().trim().is_empty()
                || (l.reading.score == 0. && l.text() == "一" && l.fit.positions.is_empty()))
    });
    crate::guards::artwork(lines, grid);
    inline::finalize(source, lines, grid);
    edge_ink::recover(source, grid, lines);
    crate::guards::reserve(source, grid, lines);
    for line in lines {
        crate::spacing::cjk::refine(line);
    }
}

pub fn analyze_line(
    line: &mut Line,
    src: &RgbImage,
    ocr: &mut Ocr,
    prior: &[Face],
    deep: bool,
    corrected: Option<String>,
) -> Result<()> {
    let ticket = style_memory::begin();
    analyze_one(line, src, ocr, prior, deep, corrected)?;
    crate::spacing::cjk::refine(line);
    style_memory::remember(ticket, std::slice::from_ref(line));
    Ok(())
}

// Automatic recognition commits once per document. A manually selected or
// corrected single line above is a complete operation in its own right.
fn analyze_one(
    line: &mut Line,
    src: &RgbImage,
    ocr: &mut Ocr,
    prior: &[Face],
    deep: bool,
    corrected: Option<String>,
) -> Result<()> {
    let manual = corrected.is_some();
    if let Some(s) = corrected {
        line.reading = Reading {
            text: s,
            score: 1.,
            ..Default::default()
        };
        line.alternatives.clear();
    } else if line.ink.h <= 3 && line.reading.text == "一" && line.reading.score == 0. {
        line.tune.enabled = false;
        line.fit = fitting::fallback(line);
        return Ok(());
    } else {
        read(line, src, ocr)?;
    }
    fit_recognized(line, src, ocr.hypotheses(), prior, deep, manual);
    if manual {
        inline::remap_objects(src, line);
    }
    Ok(())
}

fn read(line: &mut Line, src: &RgbImage, ocr: &mut Ocr) -> Result<()> {
    read_ink(line, src, ocr)?;
    for _ in 0..2 {
        let Some(mut candidate) = decoration::body(line) else {
            break;
        };
        read_ink(&mut candidate.line, src, ocr)?;
        if !candidate.confirmed(line) {
            // The OCR lattice is used a second time by the glyph matcher.
            // On rejection restore both the original text and its lattice.
            read_ink(line, src, ocr)?;
            break;
        }
        *line = candidate.line;
    }
    Ok(())
}

fn read_ink(line: &mut Line, src: &RgbImage, ocr: &mut Ocr) -> Result<()> {
    let mut raw = crop(src, line.ink);
    for (p, m) in raw.pixels_mut().zip(line.erase.pixels()) {
        if m[0] == 0 {
            p.0 = line.bg
        }
    }
    (line.reading, line.alternatives) = ocr.read_line(&raw)?;
    Ok(())
}

fn fit_recognized(
    line: &mut Line,
    src: &RgbImage,
    ocr: &crate::ocr::Lattice,
    prior: &[Face],
    deep: bool,
    manual: bool,
) {
    if manual {
        line.fit = fitting::fit_line(line, src, prior, deep);
    } else {
        fitting::fit_alternatives(line, src, prior, deep);
        fitting::verify_spacing(line, src);
    }
    let chars: Vec<char> = line.text().chars().collect();
    crate::outline::recover(line, src, &chars);
    let f = &mut line.fit;
    if !f.positions.is_empty() {
        let area = line
            .ink
            .pad(4, 4)
            .intersect(line.zone)
            .intersect(Rect::image(src));
        let old = crop(src, area);
        let mut bg = old.clone();
        for (x, y, mask) in line.erase.enumerate_pixels() {
            if mask[0] != 0 {
                bg.put_pixel(
                    (line.ink.x - area.x) as u32 + x,
                    (line.ink.y - area.y) as u32 + y,
                    *line.fill.get_pixel(x, y),
                );
            }
        }
        let (mask, overs) = draw_mask(
            area,
            &f.face,
            &chars,
            &f.positions,
            f.baseline,
            f.subpixel,
            f.face.subpixel() || f.latin_ppem != 0,
            false,
        );
        if line.fill.pixels().any(|p| p.0 != line.bg) {
            f.blend = Some(learn_blend(&mask, &old, &bg, f.foreground));
        } else if matches!(f.face.mode, 10..=13 | 44 | 45) || f.face.outlined() {
            infer_ink(&mask, &old, &overs, &mut f.lut);
            f.foreground = f.lut[255];
        }
        let mut proof = bg.clone();
        paint(&mut proof, &mask, &f.lut, f.blend.as_ref(), &overs);
        (f.exact, f.similarity, f.error, _) = pixel_scores_image(&proof, &old, &bg);
        if !f.face.gdi()
            && raster::ligatures(&f.face, &chars)
                .iter()
                .any(Option::is_some)
        {
            let (mask, overs) = draw_mask(
                area,
                &f.face,
                &chars,
                &f.positions,
                f.baseline,
                f.subpixel,
                true,
                true,
            );
            let mut shaped = bg.clone();
            paint(&mut shaped, &mask, &f.lut, f.blend.as_ref(), &overs);
            let (exact, similarity, error, _) = pixel_scores_image(&shaped, &old, &bg);
            if error < f.error {
                f.exact = exact;
                f.similarity = similarity;
                f.error = error;
                f.shaped = true;
                proof = shaped;
            }
        }
        if !manual {
            crate::verify::correct(line, ocr, area, &old, &bg, &mut proof);
        }
        inline::find_styles_with_options(line, area, &old, &bg, &proof, manual);
        // OCR correction and inline style detection may have changed the
        // characters or added visible spaces since the first fitting pass.
        let verified: Vec<_> = line.text().chars().collect();
        crate::spacing::refine(&mut line.fit, &verified);
    }
    if line.text().is_empty() || (line.reading.score < 0.48 && line.fit.similarity < 0.96) {
        line.tune.enabled = false;
    }
}

pub fn blank(doc: &Document, r: Rect) -> Line {
    let fill = crop(&doc.source, r);
    let bg = fill.get_pixel(0, 0).0;
    let fg = if bg.iter().map(|&x| x as u32).sum::<u32>() > 384 {
        [35; 3]
    } else {
        [240; 3]
    };
    let mut fit = Fit {
        face: Face::new(raster::DEFAULT_FONT, (r.h - 2).clamp(6, 16) as f64, 400, 12),
        foreground: fg,
        background: bg,
        lut: linear_lut(bg, fg),
        x: (r.x + 1) as f64,
        advance: (r.w - 2).max(1) as f64,
        ..Default::default()
    };
    if let Some(ref_line) = doc
        .lines
        .iter()
        .filter(|l| l.fit.face.size <= r.h as f64 + 2.)
        .min_by_key(|l| {
            4 * (l.ink.center().1 - r.center().1).abs() + (l.ink.center().0 - r.center().0).abs()
        })
    {
        fit.face = ref_line.fit.face.clone();
        fit.tracking = ref_line.fit.tracking;
        fit.subpixel = ref_line.fit.subpixel;
        if ref_line.bg == bg {
            fit.lut = ref_line.fit.lut;
            fit.foreground = ref_line.fit.foreground
        }
    }
    fit.baseline = (r.center().1 as f64 + fit.face.size * 0.36).round() as _;
    Line {
        ink: r,
        zone: r,
        bg,
        fg: fit.foreground,
        fill,
        fit,
        erase: GrayImage::new(r.w as _, r.h as _),
        manual: true,
        ..Default::default()
    }
}
