//! Only the named offline fixture subscribes to its own uploaded bitmap.
//! No code in this module is present in a release build.
use super::*;
use crate::{
    desktop::{ReaderWindow, checked, window_rect},
    model::{InlineIcon, Segment, Underline},
    pixels::crop,
    reader::{Quality, Row},
};
use anyhow::Context;
use image::Rgb;
use serde_json::{Value, json};
use std::{
    ffi::c_void,
    fs,
    ptr::{null, null_mut},
    sync::{
        Mutex,
        atomic::AtomicBool,
        mpsc::{self, Sender},
    },
    time::Duration,
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, POINT},
        Graphics::Gdi::*,
        System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
        UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
    },
    core::w,
};

struct Frame {
    hwnd: isize,
    bits: Vec<u32>,
    alpha: u8,
}
static SUBSCRIBER: Mutex<Option<Sender<Frame>>> = Mutex::new(None);
pub(in crate::desktop) fn published(h: HWND, dib: &Dib, alpha: u8) {
    if let Some(tx) = SUBSCRIBER.lock().unwrap().as_ref() {
        let _ = tx.send(Frame {
            hwnd: h as isize,
            bits: dib.pixels().to_vec(),
            alpha,
        });
    }
}

fn synthetic_doc(src: &RgbImage, paper: &RgbImage) -> (Document, Page) {
    let mut ink = Rect::default();
    for (x, y, p) in src.enumerate_pixels() {
        if p != &paper[(x, y)] {
            let r = Rect::new(x as i32, y as i32, 1, 1);
            ink = if ink.area() == 0 { r } else { ink.union(r) };
        }
    }
    let origin = |x, y| (ink.x as u32 + x, ink.y as u32 + y);
    let erase = GrayImage::from_fn(ink.w as _, ink.h as _, |x, y| {
        Luma([if paper[origin(x, y)] == src[origin(x, y)] {
            0
        } else {
            255
        }])
    });
    let line = Line {
        ink,
        zone: Rect::image(src),
        erase,
        fill: crop(paper, ink),
        ..Default::default()
    };
    let doc = Document {
        source: src.clone(),
        grid: GrayImage::new(src.width(), src.height()),
        lines: vec![line],
        ..Default::default()
    };
    let page = Page {
        rows: vec![Row::default()],
        ..Default::default()
    };
    (doc, page)
}

#[test]
fn protect_only_local_ink_and_its_clean_background() {
    let paper = RgbImage::from_fn(120, 40, |x, _| Rgb([(x / 2 + 154) as u8, 200, 234]));
    let mut src = paper.clone();
    for x in [10, 11, 12, 24, 25, 31, 52, 62, 66, 72, 80, 104] {
        for y in 12..28 {
            src.put_pixel(x, y, Rgb([7, 27, 32]))
        }
    }
    let (mut doc, mut page) = synthetic_doc(&src, &paper);
    let l = &mut doc.lines[0];
    l.zone = Rect::new(0, 11, 120, 18);
    l.reading.text = "一二三四五六七八九十".into();
    l.fit.positions = (0..10).map(|i| 10. + 10. * f64::from(i)).collect();
    l.tune.segments.push(Segment {
        start: 2,
        end: 3,
        percent: 100,
        transparent: true,
    });
    l.icons.push(InlineIcon {
        at: 5,
        rect: Rect::new(51, 12, 3, 16),
    });
    l.underlines.push(Underline {
        rect: Rect::new(43, 27, 6, 1),
        ..Default::default()
    });
    doc.icon_groups.push(vec![Rect::new(61, 12, 2, 16)]);
    page.rows[0].separators.push(InlineIcon {
        at: 7,
        rect: Rect::new(71, 12, 2, 16),
    });
    doc.grid[(81, 14)] = Luma([255]);
    doc.holes.push(Rect::new(64, 12, 4, 16));
    doc.lines.push(Line {
        ink: Rect::new(7, 11, 1, 20),
        ..Default::default()
    });
    page.rows.push(Row {
        keep: true,
        ..Default::default()
    });
    doc.source[(14, 19)] = Rgb([255, 21, 55]);
    let guard = Presentation::replacement_guard(&doc, &page, Mode::Replace).unwrap();
    for point in [(10, 13), (8, 15), (14, 14), (43, 27), (44, 28), (106, 23)] {
        assert_eq!(guard[point][0], COVER, "{point:?}");
    }
    for point in [
        (14, 19),
        (10, 10),
        (10, 29),
        (18, 19),
        (45, 21),
        (70, 3),
        (108, 26),
    ] {
        assert_eq!(guard[point][0], COMPARE, "{point:?}");
    }
    for point in [
        (7, 14),
        (31, 15),
        (52, 17),
        (62, 17),
        (66, 17),
        (72, 17),
        (81, 14),
    ] {
        assert_eq!(guard[point][0], KEEP, "{point:?}");
    }
    for mode in [Mode::Source, Mode::Proof, Mode::Diff] {
        assert!(Presentation::replacement_guard(&doc, &page, mode).is_none());
    }
    page.rows[0].keep = true;
    assert!(Presentation::replacement_guard(&doc, &page, Mode::Replace).is_none());
}

fn isolated() -> Result<()> {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetThreadDesktop(id: u32) -> *mut c_void;
        fn GetUserObjectInformationW(
            h: *mut c_void,
            index: i32,
            info: *mut c_void,
            bytes: u32,
            written: *mut u32,
        ) -> i32;
    }
    let token = std::env::var("CHAMELEON_OVERLAY_DESKTOP")?;
    ensure!(token.starts_with("ChameleonOverlayTest") && token.len() > 40);
    let mut actual = [0u16; 256];
    unsafe {
        let h = GetThreadDesktop(GetCurrentThreadId());
        ensure!(
            !h.is_null()
                && GetUserObjectInformationW(h, 2, actual.as_mut_ptr().cast(), 512, null_mut())
                    != 0
        );
    }
    let n = actual.iter().position(|&c| c == 0).unwrap_or(actual.len());
    ensure!(
        String::from_utf16(&actual[..n])? == token && fs::read_to_string("session.txt")? == token
    );
    Ok(())
}

fn dib(img: &RgbImage) -> Result<Dib> {
    let mut out = Dib::compatible(null_mut(), img.width() as _, img.height() as _)?;
    out.set_rgb(img, None)?;
    Ok(out)
}
fn composite(paper: &RgbImage, top: &Dib, alpha: u8) -> Result<RgbImage> {
    let out = dib(paper)?;
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: alpha,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    unsafe {
        checked(
            AlphaBlend(
                out.dc, 0, 0, out.w, out.h, top.dc, 0, 0, top.w, top.h, blend,
            ),
            "alpha composition failed",
        )?;
        checked(GdiFlush(), "alpha flush")?;
    }
    out.crop(Rect::image(paper))
}
fn shifted(src: &RgbImage, paper: &RgbImage, dx: i32, dy: i32) -> RgbImage {
    let r = Rect::image(src);
    let mut out = paper.clone();
    for (x, y, p) in src.enumerate_pixels() {
        let (u, v) = (x as i32 + dx, y as i32 + dy);
        if p != &paper[(x, y)] && r.contains(u, v) {
            out.put_pixel(u as _, v as _, *p);
        }
    }
    out
}

fn mistakes(a: &RgbImage, b: &RgbImage) -> (usize, usize) {
    let mut total = 0;
    let mut strong = 0;
    for (p, q) in a.pixels().zip(b.pixels()) {
        if p != q {
            total += 1;
            strong += usize::from((0..3).any(|c| p[c].abs_diff(q[c]) > 16));
        }
    }
    (total, strong)
}

fn evaluate(
    name: &str,
    doc: &Document,
    page: &Page,
    target: &RgbImage,
    paper: &RgbImage,
) -> Result<Value> {
    let src = &doc.source;
    let guard = Presentation::replacement_guard(doc, page, Mode::Replace).unwrap();
    let mut prior = dib(target)?;
    prior.set_layer(target, Some(src), None, &[])?;
    let mut current = dib(target)?;
    current.set_layer(target, Some(src), Some(&guard), &[])?;
    let covered = current.pixels().iter().filter(|&&p| p != 0).count();
    let unchanged = prior.pixels().iter().filter(|&&p| p != 0).count();
    let mut original_errors = 0;
    let mut errors = 0;
    let mut strong = 0;
    let mut observations = Vec::new();
    for dy in -2..=2 {
        for dx in -2..=2 {
            let bottom = shifted(src, paper, dx, dy);
            let was = composite(&bottom, &prior, 255)?;
            let is = composite(&bottom, &current, 255)?;
            let a = mistakes(&was, target);
            let b = mistakes(&is, target);
            if dx == 0 && dy == 0 {
                ensure!(
                    a.0 == 0 && b.0 == 0,
                    "aligned mismatch in {name}: {a:?} {b:?}"
                )
            }
            if matches!((dx, dy), (0, 0) | (1, 0) | (0, 1) | (2, -2)) {
                observations
                    .push(json!({"dx":dx,"dy":dy,"before":a.0,"after":b.0,"after_strong":b.1}));
            }
            if name == "list-102" && (dx, dy) == (0, 1) {
                was.save("legacy.png")?;
                is.save("guarded.png")?;
                target.save("reference.png")?;
            }
            original_errors += a.0;
            errors += b.0;
            strong += b.1;
        }
    }
    let mut changed = shifted(src, paper, 1, 1);
    for px in changed.pixels_mut() {
        px.0 = px.0.map(|v| v.saturating_sub(3));
    }
    let bg = mistakes(&composite(&changed, &current, 255)?, target);
    let expected_new_origin = mistakes(&composite(src, &current, 255)?, target);
    let low_opacity = mistakes(&composite(src, &current, 204)?, target);
    ensure!(original_errors > 0);
    Ok(
        json!({"label":name,"aligned_wrong":expected_new_origin.0,"legacy_covered":unchanged,
        "guarded_covered":covered,"pixels":src.width()*src.height(),
        "offset_count":25,"before_mismatches":original_errors,"after_mismatches":errors,
        "after_strong":strong,"background_minus_three":{"any":bg.0,"strong":bg.1},
        "opacity_80_mismatch":low_opacity.0,"examples":observations}),
    )
}

fn demo() -> RgbImage {
    image::load_from_memory(include_bytes!("../../../assets/example.png"))
        .unwrap()
        .into_rgb8()
}

#[test]
fn unchanged_hollow_glyphs_guard_only_the_border() {
    let paper = RgbImage::from_pixel(44, 39, Rgb([229, 237, 244]));
    let mut source = paper.clone();
    for y in 9..=30 {
        for x in 8..=35 {
            if x == 8 || x == 35 || y == 9 || y == 30 {
                source.put_pixel(x, y, Rgb([32, 48, 75]));
            }
        }
    }
    let (doc, page) = synthetic_doc(&source, &paper);
    let guard = Presentation::replacement_guard(&doc, &page, Mode::Replace).unwrap();
    for (x, y, v) in guard.enumerate_pixels() {
        let reach = (x.saturating_sub(2)..=x + 2).any(|u| {
            (y.saturating_sub(2)..=y + 2).any(|w| {
                u < source.width() && w < source.height() && source[(u, w)] != paper[(u, w)]
            })
        });
        assert_eq!(v[0] == COVER, reach, "{x},{y}");
    }
    assert_eq!(guard[(21, 19)][0], COMPARE, "centre must stay transparent");
    assert_eq!(guard[(10, 18)][0], COVER, "inside of hollow stroke");
    assert_eq!(guard[(6, 18)][0], COVER, "outside of hollow stroke");
    assert_eq!(guard[(5, 18)][0], COMPARE, "no extension beyond two pixels");
}

fn unchanged_gdi() -> Result<Value> {
    let img = demo();
    let paper = RgbImage::from_pixel(img.width(), img.height(), Rgb([255; 3]));
    let (doc, page) = synthetic_doc(&img, &paper);
    let report = evaluate("unchanged-glyphs", &doc, &page, &img, &paper)?;
    ensure!(report["legacy_covered"] == 0 && report["after_mismatches"] == 0);
    Ok(report)
}

fn real_session(doc: &Document, page: &Page, expected: &RgbImage) -> Result<Value> {
    let original = Arc::new(doc.source.clone());
    let guard = Presentation::replacement_guard(doc, page, Mode::Replace).unwrap();
    let region = Rect::image(&original).shifted(100, 120);
    let hit = |(x, y)| unsafe { WindowFromPoint(POINT { x, y }) };
    let host = unsafe {
        // WindowFromPoint skips a STATIC text control. Use an actual client
        // so retained holes can be checked against its HWND.
        let class = WNDCLASSW {
            lpfnWndProc: Some(DefWindowProcW),
            hInstance: GetModuleHandleW(null()),
            lpszClassName: w!("Chameleon.GuardHost"),
            ..Default::default()
        };
        ensure!(RegisterClassW(&class) != 0);
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.lpszClassName,
            w!("Overlay private reference"),
            WS_POPUP | WS_VISIBLE,
            50,
            60,
            region.w + 120,
            region.h + 140,
            null_mut(),
            null_mut(),
            class.hInstance,
            null(),
        )
    };
    ensure!(!host.is_null() && hit(region.center()) == host);
    let dpi = unsafe { GetDpiForWindow(host) };
    // Draw the synthetic background into our own client. Its position stays
    // fixed as the uploaded overlay is translated by -2 to +2 physical pixels.
    let bottom = dib(&original)?;
    let dc = unsafe { GetDC(host) };
    ensure!(!dc.is_null());
    let painted = unsafe {
        BitBlt(
            dc,
            region.x - 50,
            region.y - 60,
            region.w,
            region.h,
            bottom.dc,
            0,
            0,
            SRCCOPY,
        ) != 0
            && GdiFlush() != 0
    };
    unsafe {
        ReleaseDC(host, dc);
    }
    ensure!(painted);
    let (tx, rx) = mpsc::channel();
    *SUBSCRIBER.lock().unwrap() = Some(tx);
    let reader = ReaderWindow::with_tools(vec![], false, false, || {}, |_| {}, |_| {})?;
    let mut count = 0;
    let mut checked_pixels = 0usize;
    let mut overlay = null_mut();
    let mut fill = dib(&original)?;
    fill.set_layer(expected, Some(&original), Some(&guard), &[])?;
    let mut restricted = doc.clone();
    let mut retained = page.clone();
    retained.rows[1].keep = true;
    let first = &mut restricted.lines[0];
    first.tune.segments.push(Segment {
        start: 1,
        end: 5,
        percent: 100,
        transparent: true,
    });
    let segment = reader::visible_span(first, retained.rows.first(), 1, 5);
    let keep = restricted.lines[1].ink;
    let hole = restricted.lines[2].ink;
    restricted.holes.push(hole);
    let icon = restricted.lines[3].ink;
    restricted.lines[3]
        .icons
        .push(InlineIcon { at: 1, rect: icon });
    let separator = restricted.lines[4].ink;
    retained.rows[4].separators.push(InlineIcon {
        at: 1,
        rect: separator,
    });
    let cutouts = [segment, keep, hole, icon, separator];
    let (protected, excluded) =
        Presentation::replacement_layer(&restricted, &retained, Mode::Replace);
    let protected = protected.unwrap();
    let mut blanked = dib(&original)?;
    blanked.set_layer(expected, Some(&original), Some(&protected), &[])?;
    let mut identical = dib(&original)?;
    identical.set_layer(&original, Some(&original), Some(&guard), &[])?;
    ensure!(identical.pixels().iter().any(|&p| p != 0));
    let mut clear_count = 0u64;
    for i in 0..48 {
        let mut state = Presentation::default();
        let compare = i % 4 == 1;
        state.compare = compare;
        state.guard = match i % 4 {
            1 => None,
            2 => {
                state.excluded.clone_from(&excluded);
                Some(protected.clone())
            }
            _ => Some(guard.clone()),
        };
        state.reading.wheel = i % 2 == 0;
        state.reading.opacity = 100;
        let area = region.shifted(i % 5 - 2, 2 - i % 5);
        let image = if compare || i % 4 == 3 {
            (*original).clone()
        } else {
            expected.clone()
        };
        reader.present(image, area, None, Some(original.clone()), Some(state))?;
        let frame = rx.recv_timeout(Duration::from_secs(2))?;
        overlay = frame.hwnd as HWND;
        ensure!(frame.alpha == 255 && unsafe { GetDpiForWindow(overlay) } == dpi);
        ensure!(
            unsafe { IsWindowVisible(overlay) } != 0 && window_rect(overlay) == Some(area),
            "DPI or frame placement drift"
        );
        ensure!(frame.bits.len() == fill.pixels().len());
        if compare {
            ensure!(hit(area.center()) == host);
            ensure!(
                frame.bits.iter().all(|&p| p == 0),
                "source comparison retained old guard"
            );
        } else if i % 4 == 2 {
            ensure!(
                frame.bits.as_slice() == blanked.pixels(),
                "restrictions did not replace previous coverage"
            );
            for rect in cutouts {
                ensure!(
                    hit(rect.shifted(area.x, area.y).center()) == host,
                    "protected hit blocked"
                );
                for y in rect.y..rect.bottom() {
                    for x in rect.x..rect.right() {
                        let at = (y * region.w + x) as usize;
                        ensure!(frame.bits[at] == 0, "a protected pixel was covered");
                        clear_count += 1;
                    }
                }
            }
        } else if i % 4 == 3 {
            let input = unsafe { FindWindowW(w!("Chameleon.ReadingInput"), null()) };
            ensure!(
                crate::desktop::pid(input) == std::process::id() && hit(area.center()) == input
            );
            ensure!(
                frame.bits.as_slice() == identical.pixels(),
                "shared ink lost after a masked frame"
            );
        } else {
            ensure!(frame.bits.as_slice() == fill.pixels(), "stale upload");
        }
        checked_pixels += frame.bits.len();
        count += 1;
        if i % 7 == 2 {
            reader.set_boss(true)?;
            ensure!(unsafe { IsWindowVisible(overlay) } == 0 && hit(area.center()) == host);
            reader.set_boss(false)?;
            ensure!(unsafe { IsWindowVisible(overlay) } != 0 && window_rect(overlay) == Some(area));
        }
    }
    // Switch the same HWND to a blank region and turn twelve pages at
    // alternating opacity. There must be no hide between uploads or stale
    // pixels, even where the preceding page contained antialiased strokes.
    let plain_source = Arc::new(RgbImage::from_pixel(
        original.width(),
        original.height(),
        Rgb([251; 3]),
    ));
    let plain_doc = crate::plain::document((*plain_source).clone(), &Default::default());
    let mut book = crate::reader::Reader::new(
        &"清晨窗外的树枝上停着一只小鸟，树林里有人轻轻走过。Alice 把书合上，坐在桌边。".repeat(250),
        false,
    );
    let mut plain_cleared = 0_u64;
    let mut previous = None::<Vec<u32>>;
    let hides = crate::desktop::tracking::private::HIDES.load(std::sync::atomic::Ordering::Relaxed);
    for i in 0..12 {
        let mut state = Presentation::default();
        state.reading.watch_region = false;
        state.reading.opacity = if i % 2 == 0 { 100 } else { 65 };
        let page = state.reading.page(&book, &plain_doc, 0);
        let (coverage, color) =
            crate::plain::overlay_ink(&plain_doc, &page).context("plain ink")?;
        state.overlay_ink = Some((coverage.clone(), color));
        let options = state.reading;
        reader.present(
            (*plain_source).clone(),
            region,
            None,
            Some(plain_source.clone()),
            Some(state),
        )?;
        let frame = rx.recv_timeout(Duration::from_secs(2))?;
        ensure!(
            overlay == frame.hwnd as HWND
                && unsafe { IsWindowVisible(overlay) } != 0
                && window_rect(overlay) == Some(region)
        );
        ensure!(frame.alpha == if i % 2 == 0 { 255 } else { 166 });
        let input = unsafe { FindWindowW(w!("Chameleon.ReadingInput"), null()) };
        ensure!(
            crate::desktop::pid(input) == std::process::id()
                && hit((region.x + 1, region.y + 1)) == input
        );
        let mut solid = 0;
        for (&pixel, &a) in frame.bits.iter().zip(coverage.as_raw()) {
            let [b, g, r, z] = pixel.to_le_bytes();
            ensure!(z == a && b <= z && g <= z && r <= z);
            if z > 0 {
                solid += 1
            } else {
                ensure!(pixel == 0)
            }
        }
        ensure!(solid > 0 && solid < frame.bits.len() / 2);
        if let Some(prior) = previous.take() {
            let clear = prior
                .iter()
                .zip(&frame.bits)
                .filter(|(before, after)| **before != 0 && **after == 0)
                .count();
            ensure!(clear > 0);
            plain_cleared += clear as u64;
        }
        previous = Some(frame.bits);
        ensure!(options.turn(true, &mut book, &plain_doc, 0, &page));
    }
    ensure!(
        hides
            == crate::desktop::tracking::private::HIDES.load(std::sync::atomic::Ordering::Relaxed)
    );
    reader.hide();
    *SUBSCRIBER.lock().unwrap() = None;
    ensure!(unsafe { IsWindow(overlay) } == 0 && unsafe { DestroyWindow(host) } != 0);
    Ok(
        json!({"dpi":dpi,"uploads":count,"uploaded_pixels":checked_pixels,
        "plain_pages":12,"plain_cleared":plain_cleared,"plain_hides":0,
        "position_errors":0,"stale_pixels":0,"wheel_toggle":true,"boss_cycles":7,"source_frames":12,
        "protected_frames":12,"protected_pixels_checked":clear_count,"protected_errors":0,"same_rgb_frames":12}),
    )
}

#[test]
#[ignore = "must use tools/overlay_check.py on an inactive desktop"]
fn isolated_overlay_sequence() -> Result<()> {
    isolated()?;
    crate::desktop::dpi_aware();
    let src = demo();
    let paper = RgbImage::from_pixel(src.width(), src.height(), Rgb([255; 3]));
    let target =
        image::load_from_memory(include_bytes!("../../../assets/example_target.png"))?.into_rgb8();
    let mut sets = Vec::new();
    let mut actual_sets = Vec::new();
    let mut engine = crate::analysis::open_ocr()?;
    let (doc, page) = synthetic_doc(&src, &paper);
    sets.push(evaluate("demo", &doc, &page, &target, &paper)?);
    macro_rules! sample {
        ($kind:literal,$id:literal) => {{
            let src = image::load_from_memory(include_bytes!(concat!(
                "../../../tests/validation/",
                $id,
                "_0.png"
            )))?
            .into_rgb8();
            let paper = image::load_from_memory(include_bytes!(concat!(
                "../../../tests/validation/",
                $id,
                "_bg.png"
            )))?
            .into_rgb8();
            let target = image::load_from_memory(include_bytes!(concat!(
                "../../../tests/validation/",
                $id,
                "_1.png"
            )))?
            .into_rgb8();
            let (doc, page) = synthetic_doc(&src, &paper);
            sets.push(evaluate($kind, &doc, &page, &target, &paper)?);
            let mut measured = crate::analysis::analyze(
                &mut engine,
                src,
                false,
                &AtomicBool::new(false),
                |_, _| {},
            )?;
            ensure!(
                measured.lines.len() == 6,
                "unexpected row count at {}",
                $kind
            );
            let body = if $id == "3" {
                [
                    "蓝色的小船",
                    "云散了山峰露出",
                    "风铃在夜里响了",
                    "那封信藏在袖里",
                    "落日染红了远山",
                    "苍苔间落满松针",
                ]
            } else {
                [
                    "乌云压低了山脊",
                    "萤火落进了草丛",
                    "田埂伸向了芦苇荡",
                    "渡口停着一条老船",
                    "晚霞落在窗边",
                    "山路旁立着路标",
                ]
            };
            for (l, text) in measured.lines.iter_mut().zip(body) {
                l.tune.enabled = true;
                l.tune.literal = Some(text.into());
                l.tune.limit = text.chars().count();
            }
            let page = reader::paginate(&measured, &[], 0, false);
            let paint = reader::render_with_quality(&measured, &page, Mode::Replace, Quality::Auto);
            actual_sets.push(evaluate(
                concat!("detected-", $kind),
                &measured,
                &page,
                &paint,
                &paper,
            )?);
        }};
    }
    sample!("list-102", "0");
    sample!("dark-120", "1");
    sample!("checkbox-120", "2");
    sample!("mixed-96", "3");
    sample!("small-96", "4");
    sample!("fractional-110pct", "5");
    sample!("muted-96", "6");
    sample!("bold-96", "7");
    let mut doc =
        crate::analysis::analyze(&mut engine, src, false, &AtomicBool::new(false), |_, _| {})?;
    ensure!(doc.lines.len() == 5);
    for l in &mut doc.lines {
        l.tune.enabled = true;
        l.tune.limit = 25;
    }
    let page = reader::paginate(
        &doc,
        &include_str!("../../../assets/night.txt")
            .chars()
            .collect::<Vec<_>>(),
        0,
        false,
    );
    let actual = reader::render_with_quality(&doc, &page, Mode::Replace, Quality::Auto);
    let runtime = evaluate("ocr-and-auto", &doc, &page, &actual, &paper)?;
    let windows = real_session(&doc, &page, &actual)?;
    let report = json!({"version":env!("CARGO_PKG_VERSION"),"fixtures":sets,"real_pipeline":runtime,
        "detected_lists":actual_sets,"unchanged_glyphs":unchanged_gdi()?,
        "native":windows,"alpha_path":"Win32 GDI AlphaBlend over synthetic client buffers; compare actual uploaded BGRA and HWND geometry separately."});
    fs::write("overlay.json", serde_json::to_vec_pretty(&report)?)?;
    Ok(())
}
