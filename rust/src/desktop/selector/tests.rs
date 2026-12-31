//! Pure synthetic frames and private DIBs. No desktop screenshots or input.
use super::*;
use image::{Rgb, RgbImage};
use snap::Type;

fn scene(image: &RgbImage) -> Scene {
    let display = Screen::new().unwrap();
    let physical = Rect::image(image).shifted(-1610, -200);
    let mut source = Dib::new(&display, physical.w, physical.h).unwrap();
    source.set_rgb(image, None).unwrap();
    let initial = POINT {
        x: physical.x,
        y: physical.y,
    };
    let mut scene = Scene::new(&display, source, physical, initial, true).unwrap();
    scene.last_probe = Some((0, 0));
    scene
}

#[test]
#[ignore = "requires a dedicated noninteractive desktop"]
fn isolated_right_click_waits_for_release() -> Result<()> {
    assert!(std::env::var_os("CHAMELEON_SELECTOR_DESKTOP").is_some());
    let image = RgbImage::from_pixel(400, 240, Rgb([255; 3]));
    for down in [WM_RBUTTONDOWN, WM_RBUTTONDBLCLK] {
        let mut s = scene(&image);
        // A private hidden window has a real Win32 capture and message
        // queue, but never shows or takes focus. No system input is sent.
        let window = Popup(handle(
            unsafe {
                CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    w!("STATIC"),
                    w!("Chameleon selector test"),
                    WS_POPUP,
                    0,
                    0,
                    400,
                    240,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null(),
                )
            },
            "test popup failed",
        )?);
        let point = 40 | (60 << 16);
        for event in [down, WM_MOUSEMOVE, WM_RBUTTONUP, CANCEL] {
            assert_ne!(unsafe { PostMessageW(window.0, event, 0, point) }, 0);
        }
        assert_eq!(s.run(&window, &AtomicBool::new(false))?, None);
        assert_ne!(unsafe { GetCapture() }, window.0);
        let mut next = MSG::default();
        assert_ne!(
            unsafe { PeekMessageW(&mut next, window.0, 0, 0, PM_REMOVE) },
            0
        );
        assert_eq!(next.message, CANCEL, "right-button up escaped the selector");
    }
    Ok(())
}

fn card(bg: [u8; 3], fill: [u8; 3], rect: Rect) -> RgbImage {
    let mut image = RgbImage::from_pixel(660, 380, Rgb(bg));
    for y in rect.y..rect.bottom() {
        for x in rect.x..rect.right() {
            image.put_pixel(x as _, y as _, Rgb(fill));
        }
    }
    image
}

#[test]
fn component_click_and_micro_drag_use_the_same_bounds() {
    let button = Rect::new(122, 157, 220, 54);
    for (bg, fill) in [
        ([255; 3], [245; 3]),
        ([32, 39, 48], [52, 72, 94]),
        ([226, 241, 239], [255; 3]),
    ] {
        let mut s = scene(&card(bg, fill, button));
        for dpi in [96, 102, 120, 144, 192] {
            s.dpi = dpi;
            s.cursor = button.center();
            s.find_candidates();
            assert_eq!(s.selection(), Some(button));
            // A small involuntary movement retains the selected component.
            s.start = Some(s.cursor);
            s.track((s.cursor.0 + 1, s.cursor.1 - 2), null_mut());
            assert_eq!(s.selection(), Some(button));
            s.start = Some((button.right() + 2, button.bottom() - 2));
            s.track((button.x - 2, button.y + 2), null_mut());
            assert!(s.dragging);
            assert_eq!(s.selection(), Some(button));
            s.held = true;
            assert_eq!(s.selection(), s.rect());
            s.held = false;
            s.enabled = false;
            assert_eq!(s.selection(), s.rect());
            s.enabled = true;
            s.start = None;
            s.dragging = false;
            s.hover.clear();
        }
    }
}

#[test]
fn text_line_and_larger_group_are_cyclable() {
    let image = image::load_from_memory(include_bytes!("../../../assets/example.png"))
        .unwrap()
        .to_rgb8();
    let mut s = scene(&image);
    s.cursor = (142, 61);
    s.find_candidates();
    assert_eq!(s.hover[0].kind, Type::Text, "{:?}", s.hover);
    let exact = s.selection().unwrap();
    assert!((14..=26).contains(&exact.h));
    assert!(exact.x <= 25 && exact.right() >= 330);
    s.cycle(false);
    assert_eq!(s.hover[s.index].kind, Type::Group, "{:?}", s.hover);
    let block = s.selection().unwrap();
    assert!(block.h >= 132 && block.y <= 27 && block.bottom() >= 160);
    s.cycle(true);
    assert_eq!(s.selection(), Some(exact));
    s.held = true;
    assert!(s.selection().is_none());
}

#[test]
fn scaled_sidebar_and_full_bleed_highlight() {
    for (frame, dpi, pt, expected) in [
        (
            &include_bytes!("../../../tests/lists/nav_list_1.0625.png")[..],
            102,
            (58, 85),
            Rect::new(5, 69, 181, 32),
        ),
        (
            &include_bytes!("../../../tests/lists/files_list_1.25.png")[..],
            120,
            (60, 93),
            Rect::new(0, 75, 438, 38),
        ),
    ] {
        let image = image::load_from_memory(frame).unwrap().to_rgb8();
        let mut s = scene(&image);
        s.dpi = dpi;
        s.cursor = pt;
        s.find_candidates();
        assert_eq!(s.hover[s.index].kind, Type::Control, "{:?}", s.hover);
        let selected = s.selection().unwrap();
        assert!(
            (selected.x - expected.x).abs() <= 2
                && (selected.y - expected.y).abs() <= 2
                && (selected.w - expected.w).abs() <= 2
                && (selected.h - expected.h).abs() <= 2,
            "{:?}",
            s.hover
        );
    }
}

#[test]
fn no_panic_at_the_corners_of_small_or_offset_monitors() {
    let img = card([64, 61, 72], [245, 249, 252], Rect::new(166, 167, 200, 70));
    let mut s = scene(&img);
    for dpi in [96, 102, 144, 192, 300, 480] {
        s.dpi = dpi;
        for clip in [
            Rect::new(0, 0, 1, 1),
            Rect::new(183, 4, 390, 273),
            Rect::new(160, 165, 300, 200),
        ] {
            s.monitor = clip;
            for y in [clip.y, clip.bottom() - 1, clip.bottom()] {
                for x in [clip.x, clip.right() - 1, clip.right()] {
                    for candidate in s.image().candidates((x, y)) {
                        assert_eq!(candidate.area.intersect(clip), candidate.area);
                        assert!(candidate.area.contains(x, y));
                    }
                }
            }
        }
    }
}

#[test]
fn cells_blank_images_and_cross_monitor_selection() {
    let mut image = RgbImage::from_pixel(660, 380, Rgb([249; 3]));
    let mut blank = scene(&image);
    blank.cursor = (220, 124);
    blank.find_candidates();
    assert!(blank.selection().is_none());
    for (x, y, color) in image.enumerate_pixels_mut() {
        if x % 116 == 0 || y % 36 == 0 {
            *color = Rgb([207, 217, 225]);
        }
    }
    let mut s = scene(&image);
    s.cursor = (162, 82);
    s.find_candidates();
    assert_eq!(s.selection(), Some(Rect::new(117, 73, 115, 35)));
    s.monitor = Rect::new(200, 0, 460, 380);
    s.dragging = true;
    s.start = Some((117, 72));
    s.cursor = (231, 109);
    assert_eq!(s.selection(), s.rect());
    // No attraction beyond the small snap radius.
    s.monitor = Rect::image(&image);
    s.start = Some((125, 81));
    s.cursor = (226, 102);
    assert_eq!(s.selection(), s.rect());
}

#[test]
fn paint_hud_on_each_edge_keeps_source_untouched() {
    let image = card([241, 245, 246], [255; 3], Rect::new(120, 54, 310, 170));
    let mut s = scene(&image);
    for (x, y) in [(0, 0), (659, 379), (658, 0), (0, 377), (120, 50)] {
        s.cursor = (x, y);
        s.dpi = 144;
        s.find_candidates();
        s.compose().unwrap();
        unsafe {
            GdiFlush();
        }
        assert_eq!(s.source.crop(Rect::image(&image)).unwrap(), image);
    }
}

#[test]
#[ignore = "write an isolated illustration of the synthetic selector"]
fn selector_preview() {
    let content = image::load_from_memory(include_bytes!("../../../assets/example.png"))
        .unwrap()
        .to_rgb8();
    let mut image = RgbImage::from_pixel(900, 520, Rgb([241, 245, 249]));
    let region = Rect::new(179, 130, 514, 186);
    image::imageops::replace(&mut image, &content, region.x as i64, region.y as i64);
    for (x, y, p) in image.enumerate_pixels_mut() {
        if y < 66 || y > 350 && (179..693).contains(&x) {
            *p = Rgb([255; 3]);
        }
        if x < 146 && y >= 66 {
            *p = Rgb([233, 240, 246]);
        }
    }
    let mut s = scene(&image);
    for (name, point, cycle) in [
        ("snap-row", (295, 191), 0),
        ("snap-paragraph", (295, 191), 1),
        ("snap-card", (411, 194), 2),
    ] {
        s.cursor = point;
        s.hover.clear();
        s.index = 0;
        s.find_candidates();
        eprintln!("{:?}", s.hover);
        for _ in 0..cycle {
            s.cycle(false);
        }
        s.compose().unwrap();
        unsafe {
            GdiFlush();
        }
        s.back
            .crop(Rect::image(&image))
            .unwrap()
            .save(format!("reports/{name}.png"))
            .unwrap();
    }
}

fn report_scene() -> Scene {
    // An artificial document client, including a gradient canvas, an outer
    // panel, nested card, sibling coloured labels and the app's example.
    let mut img = RgbImage::new(1152, 702);
    let window = Rect::new(52, 36, 1048, 626);
    let panel = Rect::new(226, 95, 874, 567);
    let card = Rect::new(260, 190, 553, 359);
    let paper = Rect::new(278, 253, 514, 186);
    for (x, y, pixel) in img.enumerate_pixels_mut() {
        let (x, y) = (x as i32, y as i32);
        let d = (x * 15 / 1152 + y * 23 / 702) as u8;
        *pixel = Rgb(if !window.contains(x, y) {
            [33 + d, 80 + d, 91 + d]
        } else if y < 95 {
            [255; 3]
        } else if !panel.contains(x, y) {
            [21, 44, 63]
        } else if card.contains(x, y) {
            [230 + d / 3, 238 + d / 3, 249]
        } else if (836..1076).contains(&x) && (190..549).contains(&y) {
            [255; 3]
        } else {
            [252, 253, 255]
        });
    }
    for (r, c) in [
        (Rect::new(66, 182, 144, 38), [41, 78, 93]),
        (Rect::new(279, 473, 140, 36), [212, 236, 243]),
        (Rect::new(687, 473, 104, 36), [24, 127, 111]),
    ] {
        for y in r.y..r.bottom() {
            for x in r.x..r.right() {
                img.put_pixel(x as _, y as _, Rgb(c));
            }
        }
    }
    let sample = image::load_from_memory(include_bytes!("../../../assets/example.png"))
        .unwrap()
        .to_rgb8();
    image::imageops::replace(&mut img, &sample, paper.x as _, paper.y as _);
    let original = scene(&img);
    for (x, y, size, text, color) in [
        (74, 66, 18, "北岸工作室     /     项目空间", 0x0f4c50),
        (87, 144, 15, "工作台", 0xd1e3eb),
        (87, 201, 15, "协作文档", 0x5df0ca),
        (87, 258, 15, "项目周报", 0xd1e3eb),
        (87, 315, 15, "知识库", 0xd1e3eb),
        (87, 372, 15, "归档", 0xd1e3eb),
        (260, 143, 23, "项目进展", 0x0b2a42),
        (279, 222, 16, "本周例会    /    会议记录", 0x21515c),
        (299, 491, 14, "5 条任务更新", 0x134b68),
        (710, 492, 14, "查看详情", 0xffffff),
        (859, 221, 17, "待办事项", 0x153541),
        (859, 274, 14, "核对项目数据", 0x556978),
        (859, 318, 14, "整理会议纪要", 0x556978),
        (859, 362, 14, "安排上线时间", 0x556978),
        (859, 406, 14, "确认测试计划", 0x556978),
        (260, 602, 13, "最近编辑    今天   09:42", 0x556978),
    ] {
        paint::text(
            original.source.dc,
            Rect::new(x, y - 18, 380, 36),
            text,
            size,
            color,
            size > 15,
            DT_LEFT,
        );
    }
    unsafe {
        GdiFlush();
    }
    let mut s = scene(&original.source.crop(Rect::image(&img)).unwrap());
    s.windows = vec![
        layout::Window {
            area: window,
            children: vec![panel],
        },
        layout::Window {
            area: Rect::new(0, 0, 600, 470),
            children: vec![],
        },
    ];
    s.cursor = (400, 313);
    s.find_candidates();
    s
}

#[test]
fn strong_nested_chain_wheel_lock_and_no_wrap() {
    let mut s = report_scene();
    let all: Vec<_> = s.hover.iter().map(|h| h.area).collect();
    assert_eq!(s.hover[0].kind, Type::Text, "{:?}", s.hover);
    assert_eq!(
        s.hover.iter().filter(|c| c.kind == Type::Content).count(),
        0
    );
    assert!(s.hover.iter().any(|h| h.kind == Type::Group));
    for required in [
        Rect::new(278, 253, 514, 186),
        Rect::new(260, 190, 553, 359),
        Rect::new(226, 95, 874, 567),
        Rect::new(52, 36, 1048, 626),
        s.monitor,
    ] {
        assert!(all.contains(&required), "missing {required:?} in {all:?}");
    }
    for p in all.windows(2) {
        assert_eq!(p[0].intersect(p[1]), p[0]);
        assert!(p[0].area() < p[1].area());
    }
    assert_eq!(s.index, 0);
    s.wheel(-120);
    assert_eq!(s.index, 0);
    for i in 1..all.len() {
        s.wheel(30);
        s.wheel(30);
        s.wheel(30);
        assert_eq!(s.selection(), Some(all[i - 1]));
        s.wheel(30);
        assert_eq!(s.selection(), Some(all[i]));
        s.track((401 + i as i32, 318), null_mut());
        assert_eq!(s.selection(), Some(all[i]));
    }
    s.wheel(120);
    assert_eq!(s.selection(), Some(s.monitor));
    for area in all.iter().rev().skip(1) {
        s.wheel(-120);
        assert_eq!(s.selection(), Some(*area));
    }
    s.wheel(-120);
    assert_eq!(s.selection(), Some(all[0]));
}

#[test]
fn adjust_corners_edges_move_reselect_and_confirm() {
    use review::{Action, Hit};
    let mut s = report_scene();
    s.enabled = false;
    s.track((222, 180), null_mut());
    s.begin();
    s.track((514, 292), null_mut());
    s.finish();
    let initial = Rect::new(222, 180, 292, 112);
    assert_eq!(s.selection(), Some(initial));
    let mut review = s.review.unwrap();
    for (x, h) in [(222, -1), (368, 0), (514, 1)] {
        for (y, v) in [(180, -1), (236, 0), (292, 1)] {
            let hit = review.hit((x, y));
            if (h, v) == (0, 0) {
                assert_eq!(hit, Hit::Move)
            } else {
                assert_eq!(hit, Hit::Edge(h, v))
            }
            assert!(review.begin((x, y)));
            let next = (x + 9, y + 7);
            review.adjust(next, &s.image(), s.bounds, false, 96);
            let moved = review.area;
            if hit == Hit::Move {
                assert_eq!(moved, initial.shifted(9, 7));
            } else {
                assert_eq!(moved.x, initial.x + if h < 0 { 9 } else { 0 });
                assert_eq!(moved.y, initial.y + if v < 0 { 7 } else { 0 });
                assert_eq!(moved.right(), initial.right() + if h > 0 { 9 } else { 0 });
                assert_eq!(moved.bottom(), initial.bottom() + if v > 0 { 7 } else { 0 });
            }
            assert_eq!(review.finish(next), None);
            review.area = initial;
        }
    }
    for (action, r) in review.bar().buttons {
        let pt = r.center();
        assert!(review.begin(pt));
        assert_eq!(review.finish((0, 0)), None);
        s.track(pt, null_mut());
        s.begin();
        assert_eq!(s.finish(), Some(action));
    }
    assert!(s.arrows(VK_RIGHT, 1));
    assert!(s.arrows(VK_UP, 10));
    assert_eq!(s.selection(), Some(initial.shifted(1, -10)));
    s.track(s.review.unwrap().bar().buttons[0].1.center(), null_mut());
    s.begin();
    assert_eq!(s.finish(), Some(Action::Reset));
    s.reset();
    assert!(s.review.is_none());
    assert!(s.selection().is_none());
}

#[test]
fn manual_rectangle_survives_expansion_and_shift() {
    let mut s = report_scene();
    let area = Rect::new(330, 290, 129, 90);
    s.review = Some(review::Review::new(area, s.monitor, s.dpi));
    s.wheel(120);
    let parent = s.selection().unwrap();
    assert_eq!(parent.intersect(area), area);
    assert_ne!(parent, area);
    s.wheel(-120);
    assert_eq!(s.selection(), Some(area));
    let mut edit = s.review.unwrap();
    edit.begin(area.center());
    edit.adjust((-500, -600), &s.image(), s.bounds, true, s.dpi);
    assert_eq!(edit.area, Rect::new(0, 0, area.w, area.h));
    edit.adjust((2000, 1600), &s.image(), s.bounds, true, s.dpi);
    assert_eq!(edit.area.right(), s.bounds.w);
    assert_eq!(edit.area.bottom(), s.bounds.h);
}

#[test]
fn weak_boundaries_and_whitespace_produce_nested_regions() {
    let mut img = RgbImage::from_pixel(800, 520, Rgb([251, 251, 251]));
    let gradient = Rect::new(104, 56, 556, 382);
    for (x, y, c) in img.enumerate_pixels_mut() {
        if gradient.contains(x as _, y as _) {
            let n = (x / 31 + y / 14) as u8;
            *c = Rgb([145 + n, 167 + n, 192 + n]);
            if [
                (139, 258, 120),
                (139, 310, 144),
                (139, 222, 171),
                (335, 483, 121),
                (335, 483, 145),
            ]
            .iter()
            .any(|&(a, b, t)| x >= a && x <= b && y >= t && y < t + 13 && x % 13 < 9 && y % 7 < 5)
            {
                *c = Rgb([30, 37, 56]);
            }
        }
    }
    let mut s = scene(&img);
    s.cursor = (173, 124);
    s.find_candidates();
    assert!(
        s.hover.iter().any(|h| h.kind == Type::Content),
        "{:?}",
        s.hover
    );
    assert!(s.hover.iter().any(|h| h.area == gradient), "{:?}", s.hover);
    for pair in s.hover.windows(2) {
        assert_eq!(pair[1].area.intersect(pair[0].area), pair[0].area);
    }
}

#[test]
#[ignore = "render the synthetic selection hierarchy and toolbar, never the real desktop"]
fn hierarchy_preview() {
    let mut s = report_scene();
    s.quick = true;
    let original = s.source.crop(s.monitor).unwrap();
    let mut layers = vec![];
    for i in 0..s.hover.len() {
        let name = match s.hover[i].kind {
            Type::Text => Some("snap-line"),
            Type::Group => Some("snap-group"),
            Type::Window => Some("snap-window"),
            Type::Panel if s.hover[i].area.w == 553 => Some("snap-panel"),
            _ => None,
        };
        s.index = i;
        s.compose().unwrap();
        unsafe {
            GdiFlush();
        }
        if let Some(name) = name {
            s.back
                .crop(s.monitor)
                .unwrap()
                .save(format!("reports/{name}.png"))
                .unwrap();
        }
        layers.push(
            serde_json::json!({"order":i+1,"label":s.hover[i].kind.label(),"rect":s.hover[i].area}),
        );
    }
    s.index = s.hover.iter().position(|c| c.kind == Type::Group).unwrap();
    s.begin();
    s.finish();
    let area = s.selection().unwrap();
    s.track((area.right(), area.bottom()), null_mut());
    s.begin();
    s.track((area.right() + 126, area.bottom() + 10), null_mut());
    s.finish();
    s.compose().unwrap();
    unsafe {
        GdiFlush();
    }
    s.back
        .crop(s.monitor)
        .unwrap()
        .save("reports/snap-review.png")
        .unwrap();
    assert_eq!(s.source.crop(s.monitor).unwrap(), original);
    let record = serde_json::json!({"source":"synthetic document client and sample text","live_desktop":false,"scaled_layouts":scaled_layouts(),"hover_chain":layers,"adjusted_rect":s.selection(),"source_pixels_unchanged":true});
    std::fs::write(
        "reports/snap-check.json",
        serde_json::to_vec_pretty(&record).unwrap(),
    )
    .unwrap();
}

/// Replay the same nested layout at five physical scales. The white field
/// has an actual one-pixel border, a dimmer gradient card and a separate
/// right-hand column. Check every level at several non-central positions.
fn scaled_layouts() -> Vec<serde_json::Value> {
    let mut results = vec![];
    for dpi in [96, 102, 120, 144, 192] {
        let px = |n: i32| (n * dpi + 48) / 96;
        // Shared CSS boundaries round once at a fractional device scale.
        let box_ = |x, y, w, h| Rect::new(px(x), px(y), px(x + w) - px(x), px(y + h) - px(y));
        let display = box_(0, 0, 820, 520);
        let window = box_(21, 30, 774, 440);
        let card = box_(114, 104, 416, 314);
        let field = box_(132, 142, 378, 40);
        let sibling = box_(564, 104, 177, 314);
        let panel = box_(99, 60, 696, 410);
        let image = RgbImage::from_fn(display.w as _, display.h as _, |x, y| {
            let (x, y) = (x as i32, y as i32);
            let xx = x * 96 / dpi;
            let yy = y * 96 / dpi;
            let grad = (xx / 20 + yy / 14) as u8;
            let color = if !window.contains(x, y) {
                [190, 187, 191]
            } else if !panel.contains(x, y) {
                [46, 49, 54]
            } else if field.contains(x, y) {
                if (154..305).contains(&xx) && xx % 12 < 8 && (154..170).contains(&yy) && yy % 5 < 3
                {
                    [24, 40, 48]
                } else {
                    [255; 3]
                }
            } else if field.pad(1, 1).contains(x, y) {
                [144, 159, 167]
            } else if card.contains(x, y) {
                [124 + grad, 174 + grad, 185 + grad]
            } else if sibling.contains(x, y) {
                [235, 242, 249]
            } else {
                [255; 3]
            };
            Rgb(color)
        });
        let mut s = scene(&image);
        s.dpi = dpi;
        s.windows.push(layout::Window {
            area: window,
            children: vec![panel],
        });
        let mut count = 0;
        for x in [162, 176, 201, 230, 260, 341, 414, 488] {
            for y in [149, 159, 165, 175] {
                let pos = (px(x), px(y));
                let levels = s.chain(pos);
                for want in [field, card, panel, window, display] {
                    assert!(
                        levels.iter().any(|h| h.area == want),
                        "dpi {dpi} {pos:?} missing {want:?} from {levels:?}"
                    );
                }
                for pair in levels.windows(2) {
                    assert_eq!(pair[1].area.intersect(pair[0].area), pair[0].area);
                    assert!(pair[0].area.area() < pair[1].area.area());
                }
                count += 1;
            }
        }
        results.push(serde_json::json!({"dpi":dpi,"locations":count,"required_ancestors":5}));
    }
    results
}

#[test]
fn control_panel_and_window_do_not_jump_across_scales() {
    scaled_layouts();
}

#[test]
#[ignore = "requires a dedicated noninteractive desktop"]
fn isolated_release_selects_once_without_confirmation() {
    assert!(std::env::var_os("CHAMELEON_SELECTOR_DESKTOP").is_some());
    assert!(!crate::desktop::privacy::input_desktop());
    let sample = RgbImage::from_pixel(510, 270, Rgb([245; 3]));
    for quick in [true, false] {
        let mut s = scene(&sample);
        s.enabled = false;
        s.quick = quick;
        let window = Popup(unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("Chameleon selector release"),
                WS_POPUP,
                0,
                0,
                510,
                270,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            )
        });
        assert!(!window.0.is_null());
        let pos = |x: i32, y: i32| (x | (y << 16)) as isize;
        for (event, at) in [
            (WM_LBUTTONDOWN, pos(411, 209)),
            (WM_MOUSEMOVE, pos(36, 45)),
            (WM_LBUTTONUP, pos(36, 45)),
            (CANCEL, 0),
        ] {
            assert_ne!(unsafe { PostMessageW(window.0, event, 0, at) }, 0);
        }
        let chosen = s.run(&window, &AtomicBool::new(false)).unwrap();
        assert_eq!(chosen, quick.then_some(Rect::new(36, 45, 375, 164)));
        if quick {
            let mut msg = MSG::default();
            assert_ne!(
                unsafe { PeekMessageW(&mut msg, window.0, CANCEL, CANCEL, PM_REMOVE) },
                0
            );
            assert_eq!(msg.message, CANCEL);
        } else {
            assert!(s.review.is_some())
        }
        assert_ne!(unsafe { GetCapture() }, window.0);
    }
}
