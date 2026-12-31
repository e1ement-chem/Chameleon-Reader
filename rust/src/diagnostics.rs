//! Local recognition diagnostics. Routine logs use an allow-list. Screenshots
//! and OCR strings are only written by an explicit diagnostic export.
use crate::{
    model::{Document, Line, Rect},
    reader::{Mode, Page, render},
};
use anyhow::{Context, Result, ensure};
use image::{ImageEncoder, RgbImage, codecs::png::PngEncoder};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    fs::{self, File, OpenOptions},
    io::{BufWriter, Seek, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};
use zip::{ZipWriter, write::SimpleFileOptions};

pub const THRESHOLD: f64 = 0.99;
const ROTATE: u64 = 4 * 1024 * 1024;
const AUTO_LIMIT: usize = 20;

#[derive(Clone, Debug, Serialize)]
pub struct Scan {
    pub id: String,
    pub origin: &'static str,
    pub operation: &'static str,
    pub deep: bool,
    pub target_dpi: Option<u32>,
    pub elapsed_ms: u64,
    pub reused: usize,
    #[serde(skip)]
    pub measured_spacing: bool,
}

fn unique_id() -> String {
    static SERIAL: AtomicU32 = AtomicU32::new(1);
    let mut date = windows_sys::Win32::Foundation::SYSTEMTIME::default();
    // SAFETY: GetLocalTime initializes the caller-owned SYSTEMTIME.
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut date) }
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}-{:03}-{}-{:03}",
        date.wYear,
        date.wMonth,
        date.wDay,
        date.wHour,
        date.wMinute,
        date.wSecond,
        date.wMilliseconds,
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    )
}
impl Scan {
    pub fn new(
        origin: &'static str,
        operation: &'static str,
        deep: bool,
        target_dpi: Option<u32>,
    ) -> Self {
        Self {
            id: unique_id(),
            origin,
            operation,
            deep,
            target_dpi,
            elapsed_ms: 0,
            reused: 0,
            measured_spacing: false,
        }
    }
}

pub fn directory() -> Result<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA").context("找不到本机应用数据目录")?)
        .join("Chameleon")
        .join("logs");
    fs::create_dir_all(&dir)?;
    Ok(dir)
}
pub fn exact(line: &Line) -> Option<f64> {
    (!line.fit.positions.is_empty() && line.fit.exact.is_finite()).then_some(line.fit.exact)
}
pub fn low(line: &Line) -> bool {
    !(line.manual && line.text().is_empty()) && exact(line).is_none_or(|s| s < THRESHOLD)
}
pub fn lowest(doc: &Document) -> Option<usize> {
    doc.lines
        .iter()
        .enumerate()
        .filter(|(_, l)| low(l))
        .min_by(|(_, a), (_, b)| exact(a).unwrap_or(-1.).total_cmp(&exact(b).unwrap_or(-1.)))
        .map(|(i, _)| i)
}
pub fn needs_sample(doc: &Document) -> bool {
    doc.lines.is_empty() || doc.lines.iter().any(low)
}
fn metadata(scan: &Scan, doc: &Document) -> Value {
    json!({"schema":1,"version":env!("CARGO_PKG_VERSION"),"id":scan.id,
        "origin":scan.origin,"operation":scan.operation,"deep":scan.deep,
        "target_dpi":scan.target_dpi,"reused":scan.reused,"elapsed_ms":scan.elapsed_ms,
        "width":doc.source.width(),"height":doc.source.height(),
        "threshold":THRESHOLD,"line_count":doc.lines.len(),"frame_count":doc.frames.len(),
        "low_count":doc.lines.iter().filter(|l| low(l)).count(),
        "lowest_row":lowest(doc).map(|i|i+1),"no_text":doc.lines.is_empty()})
}
fn brief(i: usize, l: &Line, area: Rect) -> Value {
    let f = &l.fit;
    json!({"index":i+1,"ink":l.ink.shifted(-area.x,-area.y),
           "zone":l.zone.intersect(area).shifted(-area.x,-area.y),
           "manual":l.manual,"preserve_reason":l.review.reason,"approximate":l.review.approximate,"word_coverage":l.review.coverage,"enabled":l.tune.enabled,"low":low(l),
           "characters":l.text().chars().count(),"ocr_score":l.reading.score,
           "exact":exact(l),"similarity":f.similarity,"mae":f.error,
           "face":f.face,"foreground":f.foreground,"background":l.bg,
           "baseline":f.baseline-area.y,"tracking":f.tracking,"advance":f.advance,
           "subpixel":f.subpixel,"shaped":f.shaped,"runs":f.runs.len(),"icons":l.icons.len(),"underlines":l.underlines.len()})
}
fn summary(scan: &Scan, doc: &Document) -> Value {
    let mut v = metadata(scan, doc);
    let rect = Rect::image(&doc.source);
    v["lines"] = Value::Array(
        doc.lines
            .iter()
            .enumerate()
            .map(|(i, l)| brief(i, l, rect))
            .collect(),
    );
    v
}
fn append(dir: &Path, record: &Value) -> Result<()> {
    append_to(dir, "matches", record)
}
fn append_to(dir: &Path, base: &str, record: &Value) -> Result<()> {
    let path = dir.join(format!("{base}.jsonl"));
    let mut data = serde_json::to_vec(record)?;
    data.push(b'\n');
    if fs::metadata(&path).is_ok_and(|m| m.len() + data.len() as u64 > ROTATE) {
        fs::rename(&path, dir.join(format!("{base}.previous.jsonl")))?;
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(&data)?;
    Ok(())
}
/// Keep manual relocation diagnostics separate from OCR rows. Never log
/// window names, coordinates, pixels, user text, or a raw native error.
pub fn log_relocation(
    status: &'static str,
    elapsed_ms: u64,
    size: (i32, i32),
    rows: usize,
    hover: bool,
    reused: usize,
) -> Result<()> {
    append_to(
        &directory()?,
        "reattach",
        &json!({
            "id":unique_id(),"version":env!("CARGO_PKG_VERSION"),"status":status,
            "elapsed_ms":elapsed_ms,"width":size.0,"height":size.1,
            "rows":rows,"hover_only":hover,"reused":reused
        }),
    )
}
pub fn log_opening(
    scan: &Scan,
    first_ms: Option<u64>,
    extensions: usize,
    rows: usize,
) -> Result<()> {
    append_to(
        &directory()?,
        "opening",
        &json!({"version":env!("CARGO_PKG_VERSION"),"id":scan.id,
        "first_ready_ms":first_ms,"completed_ms":scan.elapsed_ms,"extensions":extensions,"rows":rows}),
    )
}
pub fn log(scan: &Scan, doc: &Document) -> Result<()> {
    append(&directory()?, &summary(scan, doc))
}

// Record one aggregate per row of the first preview, never the novel,
// glyph sequence, positions, book offset, or any rendered bitmap.
fn preview_summary(
    scan: &Scan,
    doc: &Document,
    page: &Page,
    options: crate::reading::Reading,
) -> Value {
    let mut v = summary(scan, doc);
    v["adaptive_text"] = json!(options.adaptive_text);
    v["layout_mode"] = json!(options.layout_mode().label());
    v["opacity"] = json!(options.opacity);
    v["quality"] = json!(options.quality);
    if let Some(rows) = v["lines"].as_array_mut() {
        for ((value, line), row) in rows.iter_mut().zip(&doc.lines).zip(&page.rows) {
            let route = crate::reader::raster_path(row, line, options.quality);
            let mut pairs = 0usize;
            let mut crowded = 0usize;
            let mut pen_steps = Vec::new();
            let mut previous = None;
            for (i, (ch, &x)) in row.text.chars().zip(&row.positions).enumerate() {
                if !crate::fitting::han(ch) {
                    previous = None;
                    continue;
                }
                if let Some((p, em)) = previous {
                    pairs += 1;
                    pen_steps.push(x - p);
                    if x - p < em * 0.88 {
                        crowded += 1;
                    }
                }
                let size = row
                    .adaptive_run(i)
                    .map_or(line.fit.face.size, |a| a.face.size);
                previous = Some((x, size * row.scales.get(i).copied().unwrap_or(1.)));
            }
            let cjk = crate::spacing::estimate(line);
            if let Some(m) = cjk.or_else(|| crate::spacing::estimate_latin(line)) {
                pen_steps.sort_by(f64::total_cmp);
                value["source_spacing"] = json!({"kind":if cjk.is_some(){"han"}else{"latin_average"},"pitch":m.pitch,"tracking":m.tracking,"gap":m.gap,
                    "confidence":m.confidence,"samples":m.samples,"reliable":m.reliable,"from_mask":m.from_mask,
                    "replacement_median_pitch":pen_steps.get(pen_steps.len()/2)});
            }
            value["layout"] = json!({"path":route,"unified_body":row.adaptive.as_ref().is_some_and(|body|body.body),
                "adjacent_han":pairs,"tight_han":crowded,"clipped":row.clipped});
        }
    }
    v
}
pub fn log_preview(
    scan: &Scan,
    doc: &Document,
    page: &Page,
    options: crate::reading::Reading,
) -> Result<()> {
    append(&directory()?, &preview_summary(scan, doc, page, options))
}

#[derive(Clone, Copy, Debug)]
pub enum Scope {
    Selection,
    Line(usize),
    Automatic,
}
fn area(doc: &Document, scope: Scope) -> Result<Rect> {
    let bounds = Rect::image(&doc.source);
    ensure!(bounds.area() > 0, "没有可导出的图像");
    let Scope::Line(i) = scope else {
        return Ok(bounds);
    };
    let l = doc.lines.get(i).context("请先选择要诊断的一行")?;
    let padded = l
        .ink
        .pad(3, 3)
        .intersect(l.zone)
        .union(l.ink)
        .intersect(bounds);
    let r = if doc
        .lines
        .iter()
        .enumerate()
        .any(|(j, other)| i != j && padded.intersect(other.ink).area() > 0)
    {
        l.ink.intersect(bounds)
    } else {
        padded
    };
    ensure!(r.area() > 0, "行框不在原图中");
    Ok(r)
}
fn details(scan: &Scan, doc: &Document, scope: Scope, area: Rect) -> Value {
    let mut v = metadata(scan, doc);
    let one = matches!(scope, Scope::Line(_));
    v["scope"] = json!(if one { "line" } else { "selection" });
    v["automatic"] = json!(matches!(scope, Scope::Automatic));
    v["width"] = json!(area.w);
    v["height"] = json!(area.h);
    v["metric"] = json!("RGB-exact redraw, evaluated before cropping");
    v["origin_in_selection"] = json!([area.x, area.y]);
    v["original_size"] = json!(doc.source.dimensions());
    let rows:Vec<_>=doc.lines.iter().enumerate().filter(|(i,_)|!matches!(scope,Scope::Line(j) if *i!=j)).map(|(i,l)|{
        let mut row=brief(i,l,area);
        let f=&l.fit;
        row["text"]=json!(l.text());
        row["scores"]=json!(l.reading.scores);
        row["centers"]=json!(l.reading.centers);
        row["alternatives"]=Value::Array(l.alternatives.iter().map(|r|json!({"text":r.text,"score":r.score})).collect());
        row["positions"]=json!(f.positions.iter().map(|x|x-area.x as f64).collect::<Vec<_>>());
        let local=|r:Rect|r.intersect(area).shifted(-area.x,-area.y);
        row["inline_icons"]=Value::Array(l.icons.iter().map(|icon|json!({"at":icon.at,"rect":local(icon.rect)})).collect());
        row["underlines"]=Value::Array(l.underlines.iter().map(|u|json!({"start":u.start,"end":u.end,"rect":local(u.rect),"color":u.color})).collect());
        row["detected_spans"]=Value::Array(crate::reader::detected_spans(l).into_iter().map(|s|json!({"start":s.start,"end":s.end,"rect":local(s.rect),"face":s.face,"color":s.color,"underline":s.underline})).collect());
        row["latin_ppem"]=json!(f.latin_ppem);
        row["fit_quality"]=json!(f.quality);
        let (body,latin,_)=crate::reader::line_faces(l);
        row["body_face"]=json!(body);
        row["latin_face"]=json!(latin);
        row["coherent"]=json!(l.tune.coherent);
        row["editable_span_count"]=json!(crate::reader::effective_spans(l).len());
        row["styles"]=Value::Array(f.runs.iter().map(|r|json!({"start":r.start,"end":r.end,"face":r.face,"dy":r.dy,"subpixel":r.subpixel,"foreground":r.lut[255]})).collect());
        // Whitelist numeric adjustments; never serialize Tuning.literal, the
        // reader, the TXT title, clipboard or any path to the original file.
        let t=&l.tune;
        row["adjustments"]=json!({"effective_face":l.face(),"limit":t.limit,"dx":t.dx,"dy":t.dy,
            "width":t.width,"color":t.color,"tracking":t.tracking,"align":format!("{:?}",t.align),"fixed":t.literal.is_some(),"segments":t.segments,"cuts":t.cuts,"styles":t.styles});
        row
    }).collect();
    if one {
        v["line_count"] = json!(1);
        v["low_count"] = json!(usize::from(rows[0]["low"] == true));
        v["lowest_row"] = if rows[0]["low"] == true {
            rows[0]["index"].clone()
        } else {
            Value::Null
        };
    }
    v["lines"] = Value::Array(rows);
    v["icon_groups"] = json!(
        doc.icon_groups
            .iter()
            .map(|g| g
                .iter()
                .map(|r| r.intersect(area))
                .filter(|r| r.area() > 0)
                .map(|r| r.shifted(-area.x, -area.y))
                .collect::<Vec<_>>())
            .filter(|g| !g.is_empty())
            .collect::<Vec<_>>()
    );
    v["transparent_areas"] = json!(
        doc.holes
            .iter()
            .map(|b| b.intersect(area))
            .filter(|r| r.area() > 0)
            .map(|r| r.shifted(-area.x, -area.y))
            .collect::<Vec<_>>()
    );
    let frames: Vec<_> = doc
        .frames
        .iter()
        .map(|f| f.intersect(area))
        .filter(|r| r.area() > 0)
        .map(|r| r.shifted(-area.x, -area.y))
        .collect();
    v["frame_count"] = json!(frames.len());
    v["frames"] = json!(frames);
    v
}

fn write_bundle<W: Write + Seek>(out: W, scan: &Scan, doc: &Document, scope: Scope) -> Result<W> {
    let rect = area(doc, scope)?;
    let mut report = details(scan, doc, scope, rect);
    let mut zip = ZipWriter::new(out);
    let opt = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    // Proof and differences use only the original OCR text. Cropping after
    // rendering preserves the exact font/spacing learned from adjacent lines.
    let mut put_png = |name: &str, img: &RgbImage| -> Result<()> {
        zip.start_file(name, opt)?;
        PngEncoder::new(&mut zip).write_image(
            img.as_raw(),
            img.width(),
            img.height(),
            image::ExtendedColorType::Rgb8,
        )?;
        Ok(())
    };
    let source = crate::pixels::crop(&doc.source, rect);
    let proof = crate::pixels::crop(&render(doc, &Page::default(), Mode::Proof), rect);
    put_png("source.png", &source)?;
    put_png("proof.png", &proof)?;
    let mut diff = source.clone();
    let mut different = 0usize;
    for (p, r) in diff.pixels_mut().zip(proof.pixels()) {
        p.0 = if p != r {
            different += 1;
            [220, 37, 65]
        } else {
            p.0.map(|v| 184 + (v as f64 * 0.28) as u8)
        };
    }
    put_png("diff.png", &diff)?;
    drop(diff);
    drop(proof);
    drop(source);
    if matches!(scope, Scope::Selection) {
        // The refill is made from OCR strings only. Never use the user's
        // book or fixed replacement captions in the diagnostic bundle.
        let page = crate::reader::refill_original(doc, scan.measured_spacing);
        let mut image = render(doc, &page, Mode::Replace);
        put_png("refill.png", &image)?;
        let stats = crate::refill::compare(doc, &page, &mut image, true);
        put_png("refill-diff.png", &image)?;
        report["refill"] = json!(stats);
        report["refill"]["rate"] = json!(stats.rate());
        report["refill"]["measured_spacing"] = json!(scan.measured_spacing);
    }
    report["different_pixels"] = json!(different);
    zip.start_file("report.json", opt)?;
    serde_json::to_writer_pretty(&mut zip, &report)?;
    zip.start_file("summary.txt", opt)?;
    writeln!(
        zip,
        "\u{feff}变色龙 {}   {}",
        env!("CARGO_PKG_VERSION"),
        scan.id
    )?;
    writeln!(
        zip,
        "{} × {} px    共 {} 行    重绘差异 {} 像素",
        rect.w, rect.h, report["line_count"], different
    )?;
    writeln!(
        zip,
        "source.png 原图    proof.png 重绘    diff.png 红色差异    report.json 逐行参数"
    )?;
    if matches!(scope, Scope::Selection) {
        writeln!(
            zip,
            "refill.png 原文回填    refill-diff.png 回填差异（红色）"
        )?;
    }
    writeln!(
        zip,
        "分数按原选区拟合。单行裁图缺少相邻行的辅助信息。分享前请检查图像和识别文字。"
    )?;
    for row in report["lines"].as_array().unwrap() {
        let score = row["exact"]
            .as_f64()
            .map(|n| format!("{:.3}%", n * 100.))
            .unwrap_or_else(|| "无分数".into());
        writeln!(
            zip,
            "第 {} 行    {}    {}    {} px    字重 {}    {}",
            row["index"],
            score,
            row["face"]["family"].as_str().unwrap_or_default(),
            row["face"]["size"],
            row["face"]["weight"],
            row["text"]
        )?;
    }
    Ok(zip.finish()?)
}

pub fn export(scan: &Scan, doc: &Document, scope: Scope) -> Result<PathBuf> {
    save_in(&directory()?, scan, doc, scope)
}

fn save_in(dir: &Path, scan: &Scan, doc: &Document, scope: Scope) -> Result<PathBuf> {
    let label = match scope {
        Scope::Line(i) => format!("row-{:03}", i + 1),
        Scope::Selection => "selection".to_owned(),
        Scope::Automatic => {
            let count = fs::read_dir(dir)?
                .filter_map(Result::ok)
                .filter(|e| {
                    let n = e.file_name();
                    let n = n.to_string_lossy();
                    n.starts_with("Chameleon-auto-") && n.ends_with(".zip")
                })
                .count();
            ensure!(
                count < AUTO_LIMIT,
                "已有 {AUTO_LIMIT} 个自动诊断包，请移走旧包后再试"
            );
            "auto".to_owned()
        }
    };
    let name = format!("Chameleon-{label}-{}", scan.id);
    for suffix in 0..1000 {
        let stem = if suffix == 0 {
            name.clone()
        } else {
            format!("{name}-{suffix}")
        };
        let path = dir.join(format!("{stem}.zip"));
        let staging = dir.join(format!("{stem}.part"));
        if path.exists() {
            continue;
        }
        let file = match File::create_new(&staging) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        };
        let result = (|| -> Result<()> {
            let mut out = write_bundle(BufWriter::new(file), scan, doc, scope)?;
            out.flush()?;
            drop(out);
            fs::rename(&staging, &path)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&staging);
        }
        result?;
        return Ok(path);
    }
    anyhow::bail!("同名诊断包过多，请移走旧包")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Line;
    use std::io::{Cursor, Read};
    #[test]
    fn excludes_reading_text_and_other_rows() {
        let mut doc = Document {
            source: RgbImage::from_pixel(80, 40, image::Rgb([247, 248, 249])),
            grid: image::GrayImage::new(80, 40),
            ..Default::default()
        };
        for (i, s) in ["第一行", "其他行隐私"].into_iter().enumerate() {
            let mut line = Line {
                ink: Rect::new(6, i as i32 * 20 + 5, 44, 13),
                zone: Rect::new(0, i as i32 * 20, 80, 20),
                ..Default::default()
            };
            line.reading.text = s.into();
            line.tune.literal = Some("小说正文不导出".into());
            doc.lines.push(line);
        }
        let scan = Scan::new("image", "analyze", false, None);
        let log = summary(&scan, &doc).to_string();
        assert!(!log.contains("第一行") && !log.contains("其他行") && !log.contains("小说正文"));
        let page = Page {
            rows: vec![crate::reader::Row {
                text: "保密内容".into(),
                positions: vec![0., 1., 18., 35.],
                ..Default::default()
            }],
            ..Default::default()
        };
        let debug = preview_summary(&scan, &doc, &page, Default::default());
        assert_eq!(debug["lines"][0]["layout"]["tight_han"], 1);
        let plain = debug.to_string();
        assert!(
            !plain.contains("保密内容")
                && !plain.contains("第一行")
                && !plain.contains("小说正文")
                && !plain.contains("positions")
        );
        let bytes = write_bundle(Cursor::new(Vec::new()), &scan, &doc, Scope::Line(0)).unwrap();
        let mut archive = zip::ZipArchive::new(bytes).unwrap();
        assert_eq!(archive.len(), 5);
        for name in ["report.json", "summary.txt"] {
            let mut text = String::new();
            archive
                .by_name(name)
                .unwrap()
                .read_to_string(&mut text)
                .unwrap();
            assert!(
                text.contains("第一行") && !text.contains("其他行") && !text.contains("小说正文")
            );
        }
        for member in ["source.png", "proof.png", "diff.png"] {
            let mut bytes = Vec::new();
            archive
                .by_name(member)
                .unwrap()
                .read_to_end(&mut bytes)
                .unwrap();
            let image = image::load_from_memory(&bytes).unwrap();
            assert_eq!((image.width(), image.height()), (50, 18));
        }
        assert!(area(&doc, Scope::Line(2)).is_err());
        let bytes = write_bundle(Cursor::new(Vec::new()), &scan, &doc, Scope::Selection).unwrap();
        let mut all = zip::ZipArchive::new(bytes).unwrap();
        let meta: Value = serde_json::from_reader(all.by_name("report.json").unwrap()).unwrap();
        assert!(!meta.to_string().contains("小说正文"));
        assert!(meta["refill"]["changed"].as_u64().is_some());
        for name in ["refill.png", "refill-diff.png"] {
            let mut bytes = Vec::new();
            all.by_name(name).unwrap().read_to_end(&mut bytes).unwrap();
            assert_eq!(image::load_from_memory(&bytes).unwrap().width(), 80);
        }
    }
    #[test]
    fn rotates_summary_and_stops_auto_before_overwriting_any_sample() {
        let dir = std::env::temp_dir().join(format!("anytext-log-test-{}", unique_id()));
        fs::create_dir(&dir).unwrap();
        let log = dir.join("matches.jsonl");
        let previous = dir.join("matches.previous.jsonl");
        for i in 0..2 {
            File::create(&log).unwrap().set_len(ROTATE).unwrap();
            append(&dir, &json!({"round":i})).unwrap();
            assert_eq!(fs::metadata(&previous).unwrap().len(), ROTATE);
            assert_eq!(
                fs::read_to_string(&log).unwrap(),
                format!("{{\"round\":{i}}}\n")
            );
        }
        let samples: Vec<_> = (0..AUTO_LIMIT)
            .map(|n| dir.join(format!("Chameleon-auto-{n}.zip")))
            .collect();
        for sample in &samples {
            File::create_new(sample).unwrap();
        }
        let scan = Scan::new("image", "analyze", false, None);
        let doc = Document {
            source: RgbImage::new(5, 5),
            grid: image::GrayImage::new(5, 5),
            ..Default::default()
        };
        assert!(save_in(&dir, &scan, &doc, Scope::Automatic).is_err());
        let first = save_in(&dir, &scan, &doc, Scope::Selection).unwrap();
        let second = save_in(&dir, &scan, &doc, Scope::Selection).unwrap();
        assert_ne!(first, second);
        for sample in samples {
            assert_eq!(fs::metadata(&sample).unwrap().len(), 0);
            fs::remove_file(sample).unwrap();
        }
        for path in [log, previous, first, second] {
            fs::remove_file(path).unwrap();
        }
        fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn threshold_and_blank_rows() {
        let mut doc = Document::default();
        assert!(needs_sample(&doc));
        let mut l = Line::default();
        l.reading.text = "字".into();
        l.fit.positions = vec![0.];
        l.fit.exact = 0.99;
        assert!(!low(&l));
        doc.lines.push(l.clone());
        doc.lines.push(Line {
            manual: true,
            ..Line::default()
        });
        assert!(!needs_sample(&doc));
        l.fit.exact = 0.98999;
        doc.lines.push(l);
        assert_eq!(lowest(&doc), Some(2));
    }
}
