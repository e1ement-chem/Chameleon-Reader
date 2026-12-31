// Lightweight previews are rasterized from each installed or private face
// at physical display resolution. Cache only the visible strip and neighbours.
fn preview(ui: &Ui, name: &str) -> TextureHandle {
    let dpi = ui.ctx().pixels_per_point().clamp(0.75, 4.);
    let (w, h) = ((234. * dpi).round() as i32, (36. * dpi).round() as i32);
    let face = model::Face::new(name, 18. * dpi as f64, 400, 12);
    let mut data = vec![0u8; (w * h * 4) as usize];
    let sample = if font_index::is_mono(name) {
        "fn add(x: i32)"
    } else if raster::glyphs(&face, &['字'], 0.)[0].present {
        "文字预览  Aa 123"
    } else {
        "Sample Aa 123"
    };
    let mut x = 2.;
    for c in sample.chars() {
        let g = raster::glyph(&face, c, 0.);
        if !g.present {
            continue;
        }
        for (u, v, m) in g.mask.enumerate_pixels() {
            let xx = x as i32 + g.left + u as i32;
            let yy = (25. * dpi).round() as i32 + g.top + v as i32;
            if (0..w).contains(&xx) && (0..h).contains(&yy) {
                let i = ((yy * w + xx) * 4) as usize;
                let a = ((m[0] as u16 + m[1] as u16 + m[2] as u16 + 1) / 3) as u8;
                data[i..i + 3].copy_from_slice(&[32, 43, 53]);
                data[i + 3] = data[i + 3].max(a);
            }
        }
        x += g.advance;
    }
    ui.ctx().load_texture(
        "font-sample",
        ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &data),
        TextureOptions::NEAREST,
    )
}
fn origin(name: &str) -> usize {
    if font_index::is_bundled(name) {
        1
    } else if name.contains("(本地)") {
        3
    } else {
        2
    }
}
fn source_label(source: usize) -> &'static str {
    ["全部", "内置", "系统", "已添加", "中文", "编程"][source]
}
fn search_key(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|ch| !ch.is_whitespace() && !matches!(ch, '-' | '_' | '·'))
        .collect()
}
fn short(name: &str) -> String {
    name.replace(" (内置)", "").replace(" (本地)", "")
}
pub(super) fn fonts(a: &mut Editor, ui: &mut Ui) {
    font_index::prewarm();
    let status = font_index::status();
    let generation = font_index::generation();
    let stamp = (generation, ui.ctx().pixels_per_point().to_bits());
    if a.view.font_stamp != stamp {
        a.view.font_stamp = stamp;
        a.view.font_textures.clear();
        a.view.han_fonts.clear();
    }
    if status.busy {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(160))
    }
    let count = font_index::bundled_count();
    let (top, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.), Sense::hover());
    let mut x = top.left();
    let y = top.center().y;
    let info = if status.busy {
        ui.put(rect(x, y - 10., 20., 20.), Spinner::new().size(16.));
        x += 29.;
        format!("正在建立索引    {} / {}", status.done, status.total)
    } else if status.ready {
        format!(
            "内置 {count} 个字体家族     ·     共 {} 种字形样式",
            status.faces
        )
    } else {
        status.message.clone()
    };
    clip_text(
        ui,
        rect(x, top.top(), top.right() - x - 459., top.height()),
        &info,
        bold(14.),
        palette().text,
    );
    label(
        ui,
        pos2(top.right() - 178., y),
        RIGHT,
        "本软件使用 MiSans 和 HarmonyOS Sans 字体",
        reg(13.),
        palette().text,
    );
    let menu_button = btn(
        ui,
        rect(top.right() - 160., y - 17., 40., 34.),
        "tools",
        "more",
        "",
        Kind::Flat,
    )
    .on_hover_text("管理本地字体");
    popup(ui, &menu_button, "font-menu", false, 174., |ui| {
        if menu(ui, "打开字体文件夹")
            && let Some(dir) = font_index::private_fonts_dir()
        {
            let _ = std::fs::create_dir_all(&dir);
            if let Some(root) = std::env::var_os("WINDIR") {
                let _ = std::process::Command::new(Path::new(&root).join("explorer.exe"))
                    .arg(dir)
                    .spawn();
            }
        }
        if !status.busy && menu(ui, "重新建立索引") {
            font_index::rebuild()
        }
    });
    if btn(
        ui,
        rect(top.right() - 110., y - 17., 110., 34.),
        "add-font",
        "plus",
        if a.adding_fonts {
            "添加中…"
        } else {
            "添加字体"
        },
        Kind::Main,
    )
    .on_hover_text("可多选或拖入有权使用的 TTF、OTF、TTC、OTC 文件，仅本程序可见")
    .clicked()
        && !a.adding_fonts
        && let Some(files) = a.file_picker(|picker| {
            picker
                .add_filter("字体与字体集合", &["ttf", "otf", "ttc", "otc"])
                .pick_files()
        })
    {
        a.add_fonts(files)
    }
    ui.add_space(2.);
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 41.), Sense::hover());
    for (n, i) in [0, 4, 5, 1, 2, 3].into_iter().enumerate() {
        let active = i == a.view.font_filter;
        let r = rect(row.left() + n as f32 * 73., row.center().y - 16., 69., 32.);
        if btn(
            ui,
            r,
            ("font-source", i),
            "",
            source_label(i),
            if active { Kind::Tint } else { Kind::Flat },
        )
        .clicked()
        {
            a.view.font_filter = i
        }
    }
    let q = rect(row.right() - 264., row.center().y - 17., 264., 34.);
    ui.put(
        q,
        TextEdit::singleline(&mut a.view.font_query)
            .hint_text("搜索字体或应用，如 GitHub")
            .margin(Margin::symmetric(12, 7)),
    );
    if !a.view.font_query.is_empty()
        && btn(
            ui,
            rect(q.right() - 33., q.top() + 1., 32., 32.),
            "clear-query",
            "close",
            "",
            Kind::Flat,
        )
        .clicked()
    {
        a.view.font_query.clear()
    }
    let catalog = raster::families();
    let search = search_key(&a.view.font_query);
    if a.view.font_filter == 4 && a.view.han_fonts.is_empty() {
        a.view.han_fonts = catalog
            .iter()
            .filter(|(name, _)| font_index::supports_han_sample(name))
            .map(|(name, _)| name.clone())
            .collect();
    }
    let metric = if search.is_empty() {
        None
    } else {
        let original = [
            "Arial",
            "Calibri",
            "Cambria",
            "Times New Roman",
            "Courier New",
        ]
        .into_iter()
        .find(|c| search_key(c) == search);
        original.and_then(font_index::metric_alternative)
    };
    let mut items: Vec<_> = catalog
        .iter()
        .filter_map(|(name, local)| {
            let source = origin(name);
            if a.view.font_filter == 5 {
                if !font_index::is_mono(name) {
                    return None;
                }
            } else if a.view.font_filter == 4 {
                if !a.view.han_fonts.contains(name) {
                    return None;
                }
            } else if a.view.font_filter != 0 && source != a.view.font_filter {
                return None;
            }
            let primary = short(local);
            let alt = short(name);
            let equivalent = metric.as_ref() == Some(name);
            (search.is_empty()
                || equivalent
                || search_key(&primary).contains(&search)
                || search_key(&alt).contains(&search)
                || font_index::matches_context(&alt, &search)
                || font_index::web_alternative(&alt, &search))
            .then_some((source, name, primary, alt, equivalent))
        })
        .collect();
    items.sort_by_cached_key(|(source, _, title, name, equivalent)| {
        (*equivalent, *source, title == name, title.to_lowercase())
    });
    if a.view.sample_font.is_empty() {
        a.view.sample_font = if a.plain_active {
            a.config.plain.face.family.clone()
        } else {
            a.doc
                .lines
                .get(a.index)
                .map(|l| l.face().family)
                .unwrap_or_else(|| raster::DEFAULT_FONT.to_owned())
        };
    }
    if !items
        .iter()
        .any(|(_, family, ..)| *family == &a.view.sample_font)
        && let Some((_, family, ..)) = items.first()
    {
        a.view.sample_font = (*family).clone();
    }
    ui.add_space(4.);
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 60.), Sense::hover());
    ui.painter().rect_filled(bar, 8, palette().base);
    let y = bar.center().y;
    let selected = short(&raster::localized(&a.view.sample_font));
    clip_text(
        ui,
        rect(bar.left() + 15., y - 21., bar.width() - 326., 23.),
        &selected,
        bold(14.),
        palette().text,
    );
    let hint = format!(
        "{}    ·    {} 项可选",
        source_label(origin(&a.view.sample_font)),
        items.len()
    );
    clip_text(
        ui,
        rect(bar.left() + 15., y + 2., bar.width() - 326., 19.),
        &hint,
        reg(12.),
        palette().label,
    );
    if a.plain_active {
        if !items.is_empty()
            && btn(
                ui,
                rect(bar.right() - 160., y - 17., 146., 34.),
                "font-plain-apply",
                "check",
                "应用到阅读区",
                Kind::Plain,
            )
            .clicked()
        {
            a.config.plain.face.family.clone_from(&a.view.sample_font);
            a.config.plain.latin = None;
            a.restyle_plain();
            a.home = false;
            a.dialog = Dialog::None;
            ui.ctx().request_repaint();
        }
    } else if !a.doc.lines.is_empty() {
        if !status.busy
            && btn(
                ui,
                rect(bar.right() - 296., y - 16., 146., 32.),
                "font-deep",
                "refresh",
                "重新匹配原图",
                Kind::Flat,
            )
            .on_hover_text("按原图重新识别，扩大字体搜索")
            .clicked()
        {
            a.search_fonts()
        }
        let chosen = a.view.range.filter(|_| a.view.selected);
        let title = chosen.map_or_else(
            || format!("用于第 {} 行", a.index + 1),
            |(i, j)| format!("用于选中 {} 字", j - i),
        );
        if !items.is_empty()
            && btn(
                ui,
                rect(bar.right() - 140., y - 17., 126., 34.),
                "font-apply",
                "check",
                &title,
                Kind::Plain,
            )
            .clicked()
        {
            super::stage::checkpoint(a);
            let t = &mut a.doc.lines[a.index].tune;
            if let Some((i, j)) = chosen {
                t.style_range(i, j, |style| {
                    style.family = Some(a.view.sample_font.clone())
                });
            } else {
                t.family = a.view.sample_font.clone();
                t.size = 0.;
                t.mode = 0;
            }
            t.enabled = true;
            a.dialog = Dialog::None;
            a.view.drawer = chosen.is_none();
            a.view.selected = true;
            a.change();
        }
    }
    ui.add_space(4.);
    if items.is_empty() {
        ui.add_space(10.);
        field(
            ui,
            if search.is_empty() {
                "点击右上角添加有权使用的字体文件。"
            } else {
                "没有找到对应字体，请试试其他名称或切回全部。"
            },
        );
        return;
    }
    let cache = &mut a.view.font_textures;
    ScrollArea::vertical()
        .id_salt(("fonts", a.view.font_filter, &search))
        .auto_shrink([false, false])
        .show_rows(ui, 48., items.len(), |ui, visible| {
            if cache.len() > 52 {
                cache.retain(|k, _| {
                    items[visible.clone()]
                        .iter()
                        .any(|(_, name, _, _, _)| *name == k)
                })
            }
            for j in visible {
                let (source, name, local, english, equivalent) = &items[j];
                let (r, res) =
                    ui.allocate_exact_size(vec2(ui.available_width() - 5., 48.), Sense::click());
                let current = name == &&a.view.sample_font;
                if current || res.hovered() {
                    ui.painter().rect_filled(
                        r,
                        6,
                        if current {
                            palette().tint
                        } else {
                            palette().base
                        },
                    );
                }
                let x = r.left() + 14.;
                let y = r.center().y;
                let color = if current {
                    palette().accent
                } else {
                    palette().text
                };
                let sample_x = r.left() + (r.width() * 0.51).min(r.width() - 380.);
                let space = sample_x - x - 10.;
                if local != english {
                    clip_text(ui, rect(x, y - 22., space, 24.), local, bold(13.5), color);
                    clip_text(
                        ui,
                        rect(x, y + 1., space, 19.),
                        english,
                        reg(12.),
                        palette().label,
                    );
                } else {
                    clip_text(ui, rect(x, y - 16., space, 32.), local, bold(13.5), color);
                }
                let tex = cache
                    .entry((*name).clone())
                    .or_insert_with(|| preview(ui, name));
                let dpi = ui.ctx().pixels_per_point();
                let pos = pos2(
                    (sample_x * dpi).round() / dpi,
                    ((y - 18.) * dpi).round() / dpi,
                );
                ui.painter().image(
                    tex.id(),
                    Rect::from_min_size(pos, tex.size_vec2() / dpi),
                    Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                    Color32::WHITE,
                );
                label(
                    ui,
                    pos2(r.right() - 56., y),
                    RIGHT,
                    if font_index::web_alternative(english, &search) {
                        "备选字体"
                    } else if *equivalent {
                        "字宽相近"
                    } else {
                        source_label(*source)
                    },
                    reg(12.),
                    if *source == 1 {
                        palette().accent
                    } else {
                        palette().label
                    },
                );
                if current {
                    pict(ui, pos2(r.right() - 22., y), "check", palette().accent)
                }
                if res
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(*name)
                    .clicked()
                {
                    a.view.sample_font = (*name).clone()
                }
            }
        });
}
