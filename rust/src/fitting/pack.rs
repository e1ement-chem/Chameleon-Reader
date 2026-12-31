//! Acceptance tests for the offline font pack. No desktop, network or font
//! installation is required. The optional browser run uses pairs captured
//! separately by tools/fonts_pack.py --samples.
use crate::{
    analysis, font_index,
    model::{Document, Face, Rect},
    pixels::{crop, pixel_scores},
    raster,
    reader::{Mode, paginate, render},
    vision,
};
use image::GrayImage;
use serde_json::Value;
use std::{path::PathBuf, time::Duration};

#[test]
fn bundled_families_resolve_without_system_aliases() {
    let lock: Value =
        serde_json::from_str(include_str!("../../assets/fonts/manifest.json")).unwrap();
    let groups = lock["families"].as_array().unwrap();
    let files: usize = groups
        .iter()
        .map(|g| g["files"].as_array().unwrap().len())
        .sum();
    assert_eq!(font_index::bundled_fonts().len(), files);
    assert_eq!(font_index::bundled_count(), groups.len());
    let catalog = raster::catalog();
    let expected = groups
        .iter()
        .map(|g| g["family"].as_str().unwrap())
        .collect::<std::collections::BTreeSet<_>>();
    let actual = catalog
        .bundle_names
        .keys()
        .map(String::as_str)
        .collect::<std::collections::BTreeSet<_>>();
    assert!(
        expected == actual,
        "DirectWrite catalog mismatch, missing {:?}, unexpected {:?}",
        expected.difference(&actual).collect::<Vec<_>>(),
        actual.difference(&expected).collect::<Vec<_>>()
    );
    for group in groups {
        let name = group["family"].as_str().unwrap();
        let label = catalog.bundle_names.get(name).unwrap();
        assert!(font_index::is_bundled(label));
        let mono = group["kind"].as_str().unwrap().ends_with("mono");
        assert_eq!(font_index::is_mono(label), mono, "{name}");
        if mono {
            let face = Face::new(label, 32., 400, 13);
            let cells = raster::glyphs(&face, &(' '..='~').collect::<Vec<_>>(), 0.);
            assert!(
                cells.iter().all(|g| g.present
                    && g.advance > 0.
                    && (g.advance - cells[0].advance).abs() < 0.001),
                "{name}"
            );
        }
        let chars = if group["kind"].as_str().unwrap().starts_with("CJK") {
            "Aa中英文"
        } else {
            "Ag07"
        };
        // Only probe weights supplied in the release. Simulated bold in
        // DirectWrite is not evidence that a second physical face exists.
        let weights = group["files"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|file| file["weights"].as_array().unwrap())
            .map(|value| value.as_i64().unwrap() as i32)
            .collect::<std::collections::BTreeSet<_>>();
        assert!(weights.contains(&400));
        for weight in weights {
            let face = Face::new(label, 17., weight, 13);
            let sample = raster::glyphs(&face, &chars.chars().collect::<Vec<_>>(), 0.);
            assert!(sample.iter().all(|g| g.present && g.h() > 0), "{face:?}");
        }
        if let Some(original) = group["metric_reference"].as_str() {
            let replacement = font_index::metric_alternative(original).unwrap();
            assert_ne!(replacement, original);
            if catalog.names.iter().any(|(n, _)| n == original) {
                assert_eq!(
                    font_index::available_family(original).as_deref(),
                    Some(original)
                );
            }
        }
    }
}

#[test]
fn fixed_cell_code_uses_contextual_operators_and_ink_offsets() {
    let catalog = raster::catalog();
    let chars = "if (a != b && ok)".chars().collect::<Vec<_>>();
    assert!(raster::operator_pairs(&chars));
    assert!(!raster::operator_pairs(
        &"x = y + 1".chars().collect::<Vec<_>>()
    ));
    let jet = Face::new(&catalog.bundle_names["JetBrains Mono"], 17., 400, 13);
    assert!(raster::ligatures(&jet, &chars).iter().any(Option::is_some));
    let reddit = Face::new(&catalog.bundle_names["Reddit Mono"], 17., 400, 13);
    assert!(raster::mono_offsets(&reddit, &chars).is_some());
}

#[test]
fn bundled_chinese_runs_use_their_own_ink_and_advances() {
    let catalog = raster::catalog();
    for (name, text, pitch) in [
        ("Noto Sans SC", "简体中文通知", 1.0),
        ("Noto Serif SC", "阅读文档附录", 1.0),
        ("Noto Sans TC", "臺灣圖書館與讀者", 1.0),
        ("LXGW WenKai", "薄霧深處有溪聲", 1.0),
        ("Smiley Sans", "限时活动", 0.8),
        ("HarmonyOS Sans SC", "中文标题评论区", 1.0),
        ("DouyinSans", "点赞分享作品", 1.0),
        ("IBM Plex Sans SC", "收藏回复内容", 1.0),
        ("LXGW 975 Hei SC", "正文通知更新", 1.0),
        ("Glow Sans SC Normal", "摘要图书更新", 1.0),
        ("MiSans VF", "系统设置消息", 1.0),
    ] {
        let label = catalog.bundle_names.get(name).unwrap();
        let face = Face::new(label, 20., 400, 13);
        let glyphs = raster::glyphs(&face, &text.chars().collect::<Vec<_>>(), 0.);
        assert!(
            glyphs
                .iter()
                .all(|g| g.present && g.h() > 0 && (g.advance - pitch * face.size).abs() < 0.01),
            "{name}"
        );
    }
}

#[test]
fn app_search_keeps_real_family_names() {
    for (family, term) in [
        ("Mona Sans", "github"),
        ("Monaspace Neon Var", "github"),
        ("DouyinSans", "抖音"),
        ("Stack Sans Text", "stackoverflow"),
        ("HarmonyOS Sans SC", "鸿蒙"),
        ("MiSans VF", "小米"),
        ("Glow Sans SC Normal", "未来荧黑"),
        ("LXGW 975 Hei SC", "975黑体"),
        ("Google Sans Flex", "gemini"),
    ] {
        let label =
            font_index::available_family(family).unwrap_or_else(|| panic!("missing {family}"));
        assert!(font_index::matches_context(&label, term), "{label} {term}");
    }
    for query in [
        "pingfangsc",
        "苹方",
        "微信",
        "飞书",
        "小红书",
        "b站",
        "淘宝",
        "百度贴吧",
        "知乎",
        "掘金",
        "钉钉",
        "wps",
    ] {
        for family in ["LXGW 975 Hei SC", "Glow Sans SC Normal", "MiSans VF"] {
            assert!(
                font_index::web_alternative(family, query),
                "{query} {family}"
            );
            assert!(!font_index::matches_context(family, query));
        }
    }
    assert!(!font_index::matches_context("Noto Sans SC", "apple"));
    assert!(!font_index::matches_context("Google Sans", "chatgpt"));
    assert!(!font_index::matches_context("Mona Sansation", "github"));
}

#[test]
fn bundled_italic_file_remains_distinct_after_directwrite_grouping() {
    let catalog = raster::catalog();
    for (family, _) in font_index::separate_italics() {
        let italic = catalog
            .bundle_labels
            .iter()
            .find(|(label, (name, slant))| {
                name == family && *slant && catalog.variants.iter().any(|(n, _)| n == *label)
            })
            .map(|(n, _)| n)
            .unwrap_or_else(|| panic!("Missing bundled italic for {family}"));
        let sample = |name: &str| {
            let face = Face::new(name, 24., 400, 13);
            raster::glyphs(&face, &['M', 'g', 'h'], 0.)
                .into_iter()
                .map(|g| g.mask)
                .collect::<Vec<_>>()
        };
        assert!(
            sample(italic) != sample(&catalog.bundle_names[family]),
            "{family}"
        );
    }
}

#[test]
fn bundled_optical_instance_preserves_its_origin() {
    let catalog = raster::catalog();
    let family = &catalog.bundle_names["Inter"];
    let Some((low, high)) = raster::optical_range(family, 400) else {
        // The default instance remains usable on older DirectWrite versions.
        return;
    };
    let sample = |axis| {
        let label = format!("{family} [opsz={axis}]");
        assert!(font_index::is_bundled(&label));
        assert_eq!(font_index::base_family(&label), family);
        let face = Face::new(label, 40., 400, 13);
        raster::glyphs(&face, &['W'], 0.).remove(0)
    };
    let (small, large) = (sample(low), sample(high));
    assert!(small.present && large.present);
    assert_ne!(small.mask, large.mask);
}

#[test]
#[ignore = "set CHAMELEON_FONT_PACK_SAMPLES to a directory from fonts_pack.py --samples"]
fn bundled_browser_pairs() {
    let dir = PathBuf::from(
        std::env::var_os("CHAMELEON_FONT_PACK_SAMPLES").expect("set CHAMELEON_FONT_PACK_SAMPLES"),
    );
    let data: Value =
        serde_json::from_slice(&std::fs::read(dir.join("manifest.json")).unwrap()).unwrap();
    font_index::prewarm();
    while font_index::status().busy {
        std::thread::sleep(Duration::from_millis(2));
    }
    let mut ocr = analysis::open_ocr().unwrap();
    let mut total = 0;
    let mut passed = [0; 2];
    for group in data["groups"].as_array().unwrap() {
        let stem = group["stem"].as_str().unwrap();
        let source = image::open(dir.join(format!("{stem}.source.png")))
            .unwrap()
            .into_rgb8();
        let mut predictions = Vec::new();
        for row in group["rows"].as_array().unwrap() {
            let y = row["y"].as_i64().unwrap() as i32;
            let rect = Rect::new(
                0,
                y,
                source.width() as i32,
                row["end"].as_i64().unwrap() as i32 - y,
            );
            let input = crop(&source, rect);
            let grid = GrayImage::new(input.width(), input.height());
            let mut line = vision::manual_line(&input, Rect::image(&input), &grid).unwrap();
            analysis::analyze_line(
                &mut line,
                &input,
                &mut ocr,
                &[],
                false,
                Some(row["source"].as_str().unwrap().to_owned()),
            )
            .unwrap();
            let text = row["replacement"]
                .as_str()
                .unwrap()
                .chars()
                .collect::<Vec<_>>();
            line.tune.limit = text.len();
            let doc = Document {
                source: input,
                lines: vec![line],
                grid,
                ..Default::default()
            };
            let page = paginate(&doc, &text, 0, true);
            let proof = render(&doc, &page, Mode::Proof);
            let exact = pixel_scores(&proof, &doc.source, [255; 3]).0;
            predictions.push((row, rect, exact, render(&doc, &page, Mode::Replace)));
        }
        // Neither the reference image nor the family metadata is an input to fitting.
        let target = image::open(dir.join(format!("{stem}.replacement.png")))
            .unwrap()
            .into_rgb8();
        for (row, rect, a, image) in predictions {
            let b = pixel_scores(&image, &crop(&target, rect), [255; 3]).0;
            total += 1;
            passed[0] += usize::from(a >= 0.99);
            passed[1] += usize::from(b >= 0.99);
            println!("{stem} {} {a:.6} {b:.6}", row["family"]);
        }
    }
    println!(
        "{total} rows. At or above 99%, redraw {} and replacement {}",
        passed[0], passed[1]
    );
    assert!(total > 0);
    assert_eq!(passed, [total; 2]);
}
