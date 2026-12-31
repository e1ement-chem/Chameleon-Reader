#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod app;
mod cpu_painter;
mod native_ui;
mod ui;
use chameleon::{
    analysis, desktop,
    pixels::{pixel_scores, pixel_scores_image},
    reader::{Mode, paginate, render},
};
use eframe::egui;
use std::{path::Path, sync::atomic::AtomicBool};

fn self_test(dst: &Path) -> anyhow::Result<()> {
    let mut engine = analysis::open_ocr()?;
    let src = image::load_from_memory(include_bytes!("../assets/example.png"))?.into_rgb8();
    let mut doc = analysis::analyze(&mut engine, src, false, &AtomicBool::new(false), |_, _| {})?;
    chameleon::review::inspect(&mut doc);
    let default_selected = doc.lines.iter().filter(|l| l.tune.enabled).count();
    for l in &mut doc.lines {
        l.tune.limit = 25
    }
    let novel = "秋雨落在瓦片上，风从远处的松林吹进来。\n小巷深处传来一声清脆的铃响，他抬起了头。\n码头已经空了，只有一条旧船还系在岸边。\n门外有人轻轻敲了两下，像是多年前的约定。\n她打开信封，里面只装着一枚小小的铜钥匙。";
    let page = paginate(&doc, &novel.chars().collect::<Vec<_>>(), 0, true);
    let proof = render(&doc, &page, Mode::Proof);
    let output = render(&doc, &page, Mode::Replace);
    let target =
        image::load_from_memory(include_bytes!("../assets/example_target.png"))?.into_rgb8();
    let (p, _, _, np) = pixel_scores(&proof, &doc.source, [255; 3]);
    let (q, _, _, nq) = pixel_scores(&output, &target, [255; 3]);
    let auto = chameleon::reader::render_with_quality(
        &doc,
        &page,
        Mode::Replace,
        chameleon::reader::Quality::Auto,
    );
    let auto_exact = pixel_scores(&auto, &target, [255; 3]).0;
    let imported = chameleon::epub::decode(include_bytes!("../tests/reading/fixture.epub"))?;
    let epub_ok = imported == include_str!("../tests/reading/fixture.txt");
    let private_families = chameleon::font_index::bundled_count();
    let private_files = chameleon::font_index::bundled_fonts().len();
    let font_manifest: serde_json::Value =
        serde_json::from_str(include_str!("../assets/fonts/manifest.json"))?;
    let groups = font_manifest["families"].as_array().unwrap();
    let font_pack_ok = private_families == groups.len()
        && private_files
            == groups
                .iter()
                .map(|f| f["files"].as_array().unwrap().len())
                .sum::<usize>();
    let mut ok = doc.lines.len() == 5
        && default_selected == 5
        && p >= 0.99
        && q >= 0.99
        && auto_exact >= 0.99
        && font_pack_ok
        && epub_ok;
    // Exercise the real detectors, per-line substitutions and the native
    // synthetic-weight renderer *after* packaging, without touching the desktop.
    let expected = [
        "填写仓库出入记录",
        "合同付款进度查询",
        "春季开放日活动安排",
        "文印申请与设备维护",
        "供应商考核资料",
        "临时办公需求变更",
    ];
    let new_text = [
        "乌云压低了山脊",
        "萤火落进了草丛",
        "田埂伸向了芦苇荡",
        "渡口停着一条老船",
        "晚霞落在窗边",
        "山路旁立着路标",
    ];
    macro_rules! case {
        ($name:literal, $id:literal) => {
            (
                $name,
                &include_bytes!(concat!("../tests/validation/", $id, "_0.png"))[..],
                &include_bytes!(concat!("../tests/validation/", $id, "_1.png"))[..],
                &include_bytes!(concat!("../tests/validation/", $id, "_bg.png"))[..],
            )
        };
    }
    let mut checks = Vec::new();
    for (name, input, target, background) in [case!("list", "0"), case!("synthetic_bold", "7")] {
        let src = image::load_from_memory(input)?.into_rgb8();
        let mut document =
            analysis::analyze(&mut engine, src, false, &AtomicBool::new(false), |_, _| {})?;
        let correct = document.lines.iter().map(|line| line.text()).eq(expected);
        for (line, content) in document.lines.iter_mut().zip(new_text) {
            line.tune.literal = Some(content.to_owned());
            line.tune.limit = content.chars().count();
        }
        let page = paginate(&document, &[], 0, false);
        let redraw = render(&document, &page, Mode::Proof);
        let replacement = render(&document, &page, Mode::Replace);
        let target = image::load_from_memory(target)?.into_rgb8();
        let bg = image::load_from_memory(background)?.into_rgb8();
        let r = pixel_scores_image(&redraw, &document.source, &bg).0;
        let t = pixel_scores_image(&replacement, &target, &bg).0;
        let passed = correct && r >= 0.99 && t >= 0.99;
        ok &= passed;
        checks.push(serde_json::json!({"name":name, "ok":passed, "rows":document.lines.len(), "ocr_exact":correct, "redraw":r, "replacement":t}));
    }
    let mut classics = vec![];
    for book in app::workspace::CLASSICS.iter() {
        let (mut reader, chapters) = book.load(false)?;
        let mut anchors = 0;
        for (index, title) in &chapters {
            reader.seek(*index);
            if reader.text[reader.offset..]
                .iter()
                .copied()
                .take(title.chars().count())
                .eq(title.chars())
            {
                anchors += 1
            }
        }
        ok &= anchors == book.chapters;
        classics.push(
            serde_json::json!({"key":book.key,"chapters":anchors,"length":reader.text.len()}),
        );
    }
    let report = serde_json::json!({"classics":classics,"program":"变色龙","version":env!("CARGO_PKG_VERSION"),"ok":ok,
   "default_selected":default_selected,"auto_exact":auto_exact,"epub_text":epub_ok,
   "bundled_families":private_families,"bundled_font_files":private_files,
   "detected_lines":doc.lines.len(),"redraw":{"rgb_exact":p,"ink_pixels":np},"replacement":{"rgb_exact":q,"ink_pixels":nq},"additional_checks":checks});
    std::fs::write(dst, serde_json::to_vec_pretty(&report)?)?;
    anyhow::ensure!(ok, "像素自测未通过");
    Ok(())
}

fn work_area() -> egui::Vec2 {
    use windows_sys::Win32::{
        Foundation::RECT,
        UI::{
            HiDpi::GetDpiForSystem,
            WindowsAndMessaging::{SPI_GETWORKAREA, SystemParametersInfoW},
        },
    };
    let mut area = RECT::default();
    // Startup is centred on the primary display. Only its available native
    // work area is measured. No screen image or monitor name is read.
    let ok =
        unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut area as *mut RECT).cast(), 0) };
    if ok == 0 || area.right <= area.left || area.bottom <= area.top {
        return egui::vec2(1280., 920.);
    }
    let dpi = unsafe { GetDpiForSystem() }.max(96) as f32;
    egui::vec2(
        (area.right - area.left) as f32,
        (area.bottom - area.top) as f32,
    ) * (96. / dpi)
}
fn viewport_for(area: egui::Vec2) -> egui::ViewportBuilder {
    let size = (area - egui::vec2(48., 86.))
        .min(egui::vec2(1210., 830.))
        .max(egui::vec2(400., 280.));
    let minimum = egui::vec2(752., 440.).min(size);
    egui::ViewportBuilder::default()
        .with_title("变色龙")
        .with_decorations(false)
        .with_inner_size(size)
        .with_min_inner_size(minimum)
        .with_maximized(area.x < 970. || area.y < 645.)
}
fn main() {
    desktop::dpi_aware();
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() == 2 && args[0] == "--self-test" {
        let path = Path::new(&args[1]);
        if let Err(err) = self_test(path) {
            if !path.exists() {
                let _ = std::fs::write(
                    path,
                    serde_json::json!({"ok":false,"error":format!("{err:#}")}).to_string(),
                );
            }
            std::process::exit(1)
        }
        return;
    }
    if args.is_empty() && desktop::recall_editor() {
        return;
    }
    let icon = image::load_from_memory(include_bytes!("../chameleon.png"))
        .unwrap()
        .into_rgba8();
    let viewport = viewport_for(work_area()).with_icon(egui::IconData {
        width: icon.width(),
        height: icon.height(),
        rgba: icon.into_raw(),
    });
    let path = args.first().map(std::path::PathBuf::from);
    if std::env::var_os("CHAMELEON_COMPAT_GL").is_none() {
        if let Err(e) = native_ui::run(viewport, path) {
            show_error(e);
        }
        return;
    }
    let options = eframe::NativeOptions {
        // The preview is already quantized in the original 8-bit color space.
        dithering: false,
        viewport,
        centered: true,
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    if let Err(error) = eframe::run_native(
        "变色龙",
        options,
        Box::new(move |cc| Ok(Box::new(app::Editor::new(cc, path)?))),
    ) {
        show_error(error)
    }
}
fn show_error(error: impl std::fmt::Display) {
    let msg: Vec<u16> = format!("变色龙无法启动\n{error}\0")
        .encode_utf16()
        .collect();
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::MessageBoxW(
            std::ptr::null_mut(),
            msg.as_ptr(),
            windows_sys::core::w!("变色龙"),
            16,
        );
    }
}
