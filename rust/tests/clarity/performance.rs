//! The ignored benchmark is executed by performance.py. The control only
//! disables prewarming for edited width spans, on this test thread.
use super::{COVERAGE, Cache};
use crate::{
    model::{Document, Face, Fit, Line, Reading, Rect, Segment, Tuning},
    pixels::linear_lut,
    reader::{self, Mode, Quality},
};
use image::{GrayImage, Rgb, RgbImage};
use serde_json::json;
use std::{cell::Cell, time::Instant};

thread_local! {pub(super) static SERIAL:Cell<bool>=const{Cell::new(false)};}
const COLS: usize = 64;
const ROWS: usize = 16;
const EM: f64 = 16.;

fn page(percent: u16, partial: bool, unique: usize) -> (Document, reader::Page) {
    let (w, h) = (1792, 416);
    let mut doc = Document {
        source: RgbImage::from_pixel(w, h, Rgb([255; 3])),
        grid: GrayImage::new(w, h),
        ..Default::default()
    };
    let mut text = Vec::new();
    for row in 0..ROWS {
        let top = row as i32 * 26;
        let fit = Fit {
            face: Face::new("Microsoft YaHei", EM, 400, 12),
            positions: (0..COLS).map(|k| 14. + k as f64 * EM).collect(),
            x: 14.,
            baseline: top + 20,
            advance: COLS as f64 * EM,
            foreground: [34; 3],
            background: [255; 3],
            lut: linear_lut([255; 3], [34; 3]),
            subpixel: true,
            exact: 1.,
            similarity: 1.,
            error: 0.,
            ..Default::default()
        };
        let mut tune = Tuning {
            limit: COLS,
            ..Default::default()
        };
        if percent != 100 {
            let (start, end) = if partial {
                (COLS / 4, COLS * 3 / 4)
            } else {
                (0, COLS)
            };
            tune.segments.push(Segment {
                start,
                end,
                percent,
                transparent: false,
            });
        }
        doc.lines.push(Line {
            zone: Rect::new(0, top, w as i32, 26),
            bg: [255; 3],
            fg: [34; 3],
            reading: Reading {
                text: "中".repeat(COLS),
                score: 1.,
                ..Default::default()
            },
            fit,
            tune,
            ..Default::default()
        });
        text.extend(
            (0..COLS)
                .map(|col| char::from_u32(0x4e00 + ((row * COLS + col) % unique) as u32).unwrap()),
        );
    }
    let page = reader::paginate(&doc, &text, 0, false);
    assert_eq!(page.count(), ROWS * COLS);
    (doc, page)
}

#[test]
#[ignore = "Run rust/tests/clarity/performance.py on an otherwise idle machine"]
fn scaled_pages() {
    let mut cases = vec![];
    let mut comparisons = 0;
    for (percent, partial, unique) in [
        (100, false, 1024),
        (75, false, 1024),
        (125, false, 1024),
        (150, false, 1024),
        (125, true, 1024),
        (125, false, 128),
        (125, false, 32),
    ] {
        let (doc, frame) = page(percent, partial, unique);
        let mut reference = None;
        let mut sample = |doc: &Document, page: &reader::Page| {
            let start = Instant::now();
            let frame = reader::render_with_quality(doc, page, Mode::Replace, Quality::Auto);
            let micros = start.elapsed().as_micros() as u64;
            if let Some(expected) = &reference {
                assert!(expected == &frame, "prewarming changed RGB output");
                comparisons += 1;
            } else {
                reference = Some(frame)
            }
            micros
        };
        let mut cold = [Vec::new(), Vec::new()];
        let mut warm = [Vec::new(), Vec::new()];
        for cycle in 0..6 {
            // Alternate ordering. The first pair primes DWrite and is not
            // included in the timing samples. Timed frames exclude layout.
            for k in [cycle % 2, 1 - cycle % 2] {
                SERIAL.set(k == 0);
                COVERAGE.with_borrow_mut(|cache| *cache = Cache::default());
                let first = sample(&doc, &frame);
                let repeat = sample(&doc, &frame);
                if cycle > 0 {
                    cold[k].push(first);
                    warm[k].push(repeat);
                }
            }
        }
        SERIAL.set(false);
        cases.push(json!({"percent":percent,"partial":partial,"unique":unique,
            "serial":{"cold_us":cold[0],"warm_us":warm[0]},
            "prewarm":{"cold_us":cold[1],"warm_us":warm[1]}}));
    }
    println!(
        "CLARITY_TIMES {}",
        json!({"columns":COLS,"rows":ROWS,"em":EM,
        "processors":std::thread::available_parallelism().map_or(1,usize::from),
        "pixel_comparisons":comparisons,"cases":cases})
    );
}
