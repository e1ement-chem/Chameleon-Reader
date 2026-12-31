// Keep inspection independent of the selected reading row. Inspecting a
// diagnostic frame must not move the reader in single-line mode.
use chameleon::spacing::SpacingEstimate;

/// Western advances are proportional. Their average is shown for inspection
/// only. Typography lookup still uses the Han measurement exclusively.
struct SourceSpacing {
    estimate: SpacingEstimate,
    latin: bool,
}
impl SourceSpacing {
    fn read(line: &model::Line) -> Option<Self> {
        if let Some(estimate) = chameleon::spacing::estimate(line) {
            return Some(Self {
                estimate,
                latin: false,
            });
        }
        chameleon::spacing::estimate_latin(line)
            .filter(|s| s.reliable)
            .map(|estimate| Self {
                estimate,
                latin: true,
            })
    }
    fn title(&self) -> &'static str {
        if self.latin {
            "西文平均步距"
        } else {
            "汉字步距"
        }
    }
    fn usage(&self) -> &'static str {
        if self.latin {
            "仅供查看，不用于汉字排版"
        } else if self.estimate.reliable {
            "可用于换文"
        } else {
            "仅供参考"
        }
    }
}

fn spacing_value(v: f64, plus: bool, compact: bool) -> String {
    if !v.is_finite() {
        return "—".into();
    }
    let digits = if compact || v.abs() >= 100. { 3 } else { 4 };
    let rounded = if v.abs() < 0.5 * 10f64.powi(-(digits as i32)) {
        0.
    } else {
        v
    };
    let raw = format!("{:.digits$}", rounded);
    let display = raw.trim_end_matches('0').trim_end_matches('.');
    if plus && rounded > 0. {
        format!("+{display}")
    } else {
        display.to_string()
    }
}

fn spacing_details(source: &SourceSpacing) -> String {
    let reading = &source.estimate;
    let gap = reading.gap.map_or_else(
        || "未测得".to_owned(),
        |v| format!("{} px", spacing_value(v, false, false)),
    );
    format!(
        "原图{} {:.5} px\n{} {:.5} px　附加间距 {:+.5} px\n笔画留白 {gap}　{}\n可靠度 {:.1}%　{} 对相邻字　{}",
        source.title(),
        reading.pitch,
        if source.latin {
            "平均前进宽度"
        } else {
            "正常前进宽度"
        },
        reading.advance,
        reading.tracking,
        if reading.from_mask {
            "有原图笔画佐证"
        } else {
            "按字位估计"
        },
        reading.confidence.clamp(0., 1.) * 100.,
        reading.samples,
        source.usage()
    )
}

fn inspection_tiles(a: &mut Editor, ui: &Ui, pick: usize) {
    if a.view.compare.as_ref().is_some_and(|(i, _)| *i == pick) {
        return;
    }
    let l = &a.doc.lines[pick];
    let area = l.ink.pad(6, 4).intersect(model::Rect::image(&a.doc.source));
    if area.area() <= 0 {
        a.view.compare = None;
        return;
    }
    let max = ui.ctx().input(|i| i.max_texture_side) as u32;
    let mut original = chameleon::pixels::crop(&a.doc.source, area);
    let proof = chameleon::reader::render(&a.doc, &Default::default(), Mode::Proof);
    let mut rebuilt = chameleon::pixels::crop(&proof, area);
    drop(proof);
    let mut diff = original.clone();
    for ((out, raw), copy) in diff
        .pixels_mut()
        .zip(original.pixels())
        .zip(rebuilt.pixels())
    {
        out.0 = if raw != copy {
            [220, 37, 65]
        } else {
            raw.0.map(|v| 184 + (v as f64 * 0.28) as u8)
        }
    }
    if original.width().max(original.height()) > max {
        let factor = max as f32 / original.width().max(original.height()) as f32;
        let width = (original.width() as f32 * factor).max(1.) as u32;
        let height = (original.height() as f32 * factor).max(1.) as u32;
        for band in [&mut original, &mut rebuilt, &mut diff] {
            *band = image::imageops::thumbnail(band, width, height)
        }
    }
    let tiles = [original, rebuilt, diff]
        .iter()
        .map(|band| {
            ui.ctx()
                .load_texture("check", im(band), TextureOptions::NEAREST)
        })
        .collect();
    a.view.compare = Some((pick, tiles))
}
fn trace_pane(a: &mut Editor, ui: &mut Ui, pick: usize) {
    inspection_tiles(a, ui, pick);
    let Some((_, textures)) = &a.view.compare else {
        return;
    };
    let ppp = ui.ctx().pixels_per_point();
    let size = textures[0].size_vec2();
    let width = ui.available_width();
    let (line, _) = ui.allocate_exact_size(vec2(width, 35.), Sense::hover());
    let x = line.left();
    clip_text(
        ui,
        rect(x, line.top(), line.width() - 224., 35.),
        "红色表示至少一个颜色通道不同",
        reg(12.5),
        palette().label,
    );
    for (i, caption) in ["自动", "1×", "2×", "3×"].into_iter().enumerate() {
        if btn(
            ui,
            rect(
                line.right() - 200. + 50. * i as f32,
                line.top() + 2.,
                48.,
                30.,
            ),
            ("inspect-zoom", i),
            "",
            caption,
            if a.view.trace_zoom == i {
                Kind::Tint
            } else {
                Kind::Flat
            },
        )
        .clicked()
        {
            a.view.trace_zoom = i
        }
    }
    let zoom = if a.view.trace_zoom == 0 {
        (((width - 100.) * ppp / size.x).min(76. * ppp / size.y))
            .floor()
            .clamp(1., 3.)
    } else {
        a.view.trace_zoom as f32
    };
    let scale = zoom / ppp;
    let row = (size.y * scale + 25.).max(58.);
    let h = 3. * row + 12.;
    let (b, _) = ui.allocate_exact_size(vec2(width, h), Sense::hover());
    ui.painter().rect(
        b,
        9,
        palette().base,
        Stroke::new(1., palette().border),
        StrokeKind::Inside,
    );
    for (i, caption) in ["原图", "重绘", "差异"].into_iter().enumerate() {
        let y = b.top() + 6. + (i as f32 + 0.5) * row;
        label(
            ui,
            pos2(b.left() + 17., y),
            LEFT,
            caption,
            bold(13.),
            palette().label,
        );
        if i < 2 {
            rule(ui, b.left() + 12., y + row / 2., width - 24.)
        }
    }
    let bounds = rect(b.left() + 76., b.top(), width - 87., h);
    let mut content = sub_ui(ui, bounds, "trace-strip");
    ScrollArea::horizontal()
        .id_salt(("trace-union", pick, a.view.trace_zoom))
        .auto_shrink([false, false])
        .show(&mut content, |ui| {
            let (inner, _) = ui.allocate_exact_size(vec2(size.x * scale, h - 6.), Sense::hover());
            for (i, t) in textures.iter().enumerate() {
                let y = b.top() + 6. + (i as f32 + 0.5) * row - size.y * scale * 0.5;
                let origin = pos2((inner.left() * ppp).round() / ppp, (y * ppp).round() / ppp);
                ui.painter().image(
                    t.id(),
                    Rect::from_min_size(origin, size * scale),
                    Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                    Color32::WHITE,
                );
            }
        });
}
fn diagnostic_panel(a: &mut Editor, ui: &mut Ui) {
    let n = a.doc.lines.len();
    let skipped = a.doc.lines.iter().filter(|l| !l.tune.enabled).count();
    let worst = diagnostics::lowest(&a.doc);
    if a.doc.source.width() == 0 {
        ui.add_space(48.);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new("还没有可检查的画面").font(bold(18.)));
            ui.label(
                RichText::new("框选文字后，可以检查每一行的重绘效果。")
                    .color(palette().label),
            );
            ui.add_space(12.);
            if ui.button("打开日志文件夹").clicked() {
                a.open_log_dir()
            }
            if let Some(err) = &a.archive_error {
                ui.colored_label(palette().caution, err);
            }
        });
        return;
    }
    let (header, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.), Sense::hover());
    label(
        ui,
        header.left_center(),
        LEFT,
        format!("检测到 {n} 行    ·    保留 {skipped} 行"),
        bold(15.),
        palette().text,
    );
    if let Some(s) = &a.scan {
        label(
            ui,
            header.right_center(),
            RIGHT,
            format!(
                "{} × {} px      {} ms      复用 {} 行",
                a.doc.source.width(),
                a.doc.source.height(),
                s.elapsed_ms,
                s.reused
            ),
            reg(12.5),
            palette().label,
        );
        ui.interact(header, ui.id().with("number"), Sense::hover())
            .on_hover_text(format!("本次识别编号  {}", s.id));
    }
    ui.horizontal_wrapped(|ui|{
        if ui.button("导出原图").clicked(){a.export(true);}
        if ui.button("导出覆盖图").clicked(){a.export(false);}
        if ui.button("复制识别文字").clicked(){
            ui.ctx().copy_text(a.doc.lines.iter().map(|l|l.text()).collect::<Vec<_>>().join("\n"));
            a.notify("已复制",false);
        }
    });
    let mut pick = a
        .view
        .trace_line
        .unwrap_or_else(|| {
            if a.view.selected {
                a.index
            } else {
                worst.unwrap_or(a.index)
            }
        })
        .min(n.saturating_sub(1));
    if n != 0 {
        ui.horizontal(|ui| {
            ComboBox::from_id_salt("trace-selector")
                .width(168.)
                .height(238.)
                .selected_text(format!("第 {} 行", pick + 1))
                .show_ui(ui, |ui| {
                    for (i, l) in a.doc.lines.iter().enumerate() {
                        ui.selectable_value(
                            &mut pick,
                            i,
                            format!("第 {} 行     {:.2}%", i + 1, 100. * l.fit.exact),
                        );
                    }
                });
            if let Some(index) = worst
                && ui.button("最低分").clicked()
            {
                pick = index
            }
            if ui.button("校正当前行").clicked() {
                a.view.end_selection();
                a.mode = Mode::Replace;
                a.select_line(pick);
                a.view.drawer = true;
                a.view.focus_line = true;
                a.dialog = Dialog::None;
                a.dirty = true;
            }
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .button("重新搜索全部字体")
                    .on_hover_text("绕过行缓存，用当前截图进行深度匹配")
                    .clicked()
                {
                    a.search_fonts()
                }
            });
        });
        a.view.trace_line = Some(pick);
        let l = &a.doc.lines[pick];
        let f = &l.fit;
        let width = ui.available_width();
        ui.add_space(9.);
        let (stats, _) = ui.allocate_exact_size(vec2(width, 64.), Sense::hover());
        let start = stats.left();
        let font = format!(
            "{}   ·   {:.2} px   ·   字重 {}",
            raster::localized(&f.face.family),
            f.face.size,
            f.face.weight
        );
        let reason = l.review.reason.map_or(
            if l.review.approximate {
                "字形近似"
            } else {
                "正常"
            },
            |r| r.title(),
        );
        for (idx, (title, body, warn)) in [
            (
                "原文重绘一致率",
                format!("{:.3}%", 100. * f.exact),
                diagnostics::low(l),
            ),
            (
                "OCR 置信度",
                format!("{:.1}%", 100. * l.reading.score),
                l.reading.score < 0.8,
            ),
            ("文字状态", reason.to_string(), l.review.reason.is_some()),
            ("自动匹配字体", font, false),
        ]
        .into_iter()
        .enumerate()
        {
            let x = start + width * 0.183 * idx as f32;
            if idx > 0 {
                ui.painter().vline(
                    x - 16.,
                    stats.top() + 7.0..=stats.bottom() - 7.,
                    Stroke::new(1., palette().border),
                );
            }
            let w = if idx == 3 {
                stats.right() - x
            } else {
                width * 0.183 - 19.
            };
            clip_text(
                ui,
                rect(x, stats.top() + 1., w, 22.),
                title,
                reg(12.5),
                palette().muted,
            );
            clip_text(
                ui,
                rect(x, stats.top() + 25., w, 32.),
                &body,
                bold(if idx < 2 { 18. } else { 14. }),
                if warn {
                    palette().caution
                } else {
                    palette().text
                },
            );
        }
        if let Some(source) = SourceSpacing::read(l) {
            let m = &source.estimate;
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("原图间距")
                        .font(bold(13.))
                        .color(palette().text),
                );
                for text in [
                    format!(
                        "{} {} px",
                        source.title(),
                        spacing_value(m.pitch, false, false)
                    ),
                    format!(
                        "{} {} px",
                        if source.latin {
                            "平均前进"
                        } else {
                            "正常前进"
                        },
                        spacing_value(m.advance, false, false)
                    ),
                    format!("附加间距 {} px", spacing_value(m.tracking, true, false)),
                    m.gap.map_or_else(
                        || "笔画留白未测得".to_owned(),
                        |n| format!("笔画留白 {} px", spacing_value(n, false, false)),
                    ),
                    format!("{} 对相邻字", m.samples),
                ] {
                    ui.label(RichText::new(text).size(12.5).color(palette().label));
                }
                ui.label(
                    RichText::new(format!(
                        "可靠度 {:.1}%　{}",
                        m.confidence.clamp(0., 1.) * 100.,
                        source.usage()
                    ))
                    .size(12.5)
                    .color(if m.reliable {
                        palette().accent
                    } else {
                        palette().caution
                    }),
                )
                .on_hover_text(spacing_details(&source));
            });
        } else {
            field(ui, "原图中相邻字样本不足，暂无法测量步距。");
        }
        if l.review.reason.is_some() {
            field(
                ui,
                "疑似图标、编号或残缺文字会自动保留。如果是姓名或短标签，可在工作台手动勾选。",
            )
        } else if diagnostics::low(l) {
            field(
                ui,
                "内容可读，已允许换文。重绘分数低可能来自字体版本、背景或抗锯齿差异。",
            )
        }
        ui.add_space(3.);
        trace_pane(a, ui, pick);
    } else {
        field(ui, "未检测到文字。可回工作台补一行，或导出原始选区。");
    }
    ui.add_space(13.);
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(
                n > 0 && !a.exporting,
                Button::new(
                    RichText::new("导出当前行")
                        .font(bold(13.))
                        .color(palette().on_solid),
                )
                .fill(palette().solid)
                .min_size(vec2(111., 34.)),
            )
            .clicked()
        {
            a.save_diagnostics(Scope::Line(pick))
        }
        if ui
            .add_enabled(!a.exporting, Button::new("导出整区 ZIP"))
            .clicked()
        {
            a.save_diagnostics(Scope::Selection)
        }
        if ui.button("打开日志文件夹").clicked() {
            a.open_log_dir()
        }
        if let Some(path) = &a.archive
            && ui.button("复制 ZIP 路径").clicked()
        {
            ui.ctx().copy_text(path.to_string_lossy().into_owned());
            a.notify("已复制路径", false)
        }
        if a.exporting {
            ui.spinner();
        }
    });
    if let Some(path) = &a.archive {
        let filename = path.file_name().unwrap_or_default().to_string_lossy();
        ui.add(
            Label::new(RichText::new(format!("已保存    {filename}")).color(palette().accent))
                .truncate(),
        );
    }
    for e in [&a.log_error, &a.archive_error].into_iter().flatten() {
        ui.colored_label(palette().caution, e);
    }
    ui.add_space(5.);
    let mut auto = a.config.auto_samples;
    if ui
        .checkbox(&mut auto, "低于 99% 或未检测到文字时，自动保存整个选区")
        .changed()
    {
        a.auto_samples(auto)
    }
    field(
        ui,
        "日常日志不含正文。诊断包包含原图和识别文字，只保存在本机，分享前请检查隐私。自动保存满 20 个后暂停。",
    );
}
