use super::*;
use chameleon::font_index;
use std::path::Path;

pub(super) fn go(a: &mut Editor, page: Dialog) {
    if page != Dialog::About {
        a.about_code = None;
        a.enlarge_code = false;
    }
    if page != Dialog::Library {
        a.return_to_reading = false;
    }
    if page == Dialog::Diagnostics {
        a.view.trace_line = None
    }
    if page == Dialog::Library && a.dialog != Dialog::Library {
        a.show_shelf_body();
        a.view.jump_toc = true;
        a.view.forget_book = None
    }
    if a.dialog == Dialog::Settings && page != Dialog::Settings {
        a.settings_done(true);
        if a.dialog == Dialog::Settings {
            return;
        }
    }
    if page == Dialog::Settings && a.dialog != Dialog::Settings {
        a.settings()
    } else if page == Dialog::Scenes {
        a.scene_dialog()
    } else {
        a.dialog = page
    }
}
pub(super) fn drawer(a: &mut Editor, ui: &mut Ui, r: Rect) {
    let i = a.index;
    if i >= a.doc.lines.len() {
        a.view.drawer = false;
        return;
    }
    let mut ui = sub_ui(ui, r, "properties");
    let ui = &mut ui;
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("第 {} 行", i + 1)).font(bold(15.)));
        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("收起").clicked() {
                a.view.drawer = false;
            }
            if ui.button("重置").clicked() {
                a.doc.lines[i].tune = Tuning {
                    enabled: a.doc.lines[i].review.reason.is_none(),
                    ..Default::default()
                };
                a.select_line(i);
                a.change();
            }
        });
    });
    ui.separator();
    let mut refit = false;
    let mut box_again = false;
    let old = a.doc.lines[i].tune.clone();
    let l = &mut a.doc.lines[i];
    let f = &l.fit;
    let t = &mut l.tune;
    ScrollArea::vertical()
        .id_salt("style-fields")
        .show(ui, |ui| {
            ui.push_id(i, |ui| {
                ui.set_width(ui.available_width());
                if let Some(reason) = l.review.reason {
                    ui.colored_label(
                        palette().caution,
                        format!("{} · 重绘 {:.2}%", reason.title(), 100. * f.exact),
                    );
                }
                ui.checkbox(&mut t.enabled, "覆盖本行");
                field(ui, "识别文字");
                ui.horizontal(|ui| {
                    let res = ui.add_sized(
                        [ui.available_width() - 64., 31.],
                        TextEdit::singleline(&mut a.corrected).margin(Margin::symmetric(6, 6)),
                    );
                    refit = ui.button("重配").clicked()
                        || (res.lost_focus() && confirmed_enter(ui));
                });
                let mut mode = usize::from(t.literal.is_some());
                choice(
                    ui,
                    "flow",
                    &mut mode,
                    [(0, "按阅读顺序填入".into()), (1, "固定文字".into())],
                );
                if mode == 1 {
                    ui.add_sized(
                        [ui.available_width(), 32.],
                        TextEdit::singleline(t.literal.get_or_insert_with(String::new))
                            .hint_text("留空擦除原字"),
                    );
                } else {
                    t.literal = None
                }
                ui.columns(2, |c| {
                    field(&mut c[0], "字数上限");
                    c[0].add_sized(
                        [c[0].available_width(), 30.],
                        DragValue::new(&mut t.limit)
                            .range(0..=10000)
                            .custom_formatter(|v, _| {
                                if v == 0. {
                                    "自动".into()
                                } else {
                                    format!("{v:.0}")
                                }
                            }),
                    );
                    field(&mut c[1], "对齐");
                    choice(
                        &mut c[1],
                        "align",
                        &mut t.align,
                        [
                            (TextAlign::Left, "左侧".into()),
                            (TextAlign::Center, "居中".into()),
                            (TextAlign::Right, "右侧".into()),
                        ],
                    );
                });
                ui.separator();
                field(ui, "字体");
                let family = if t.family.is_empty() {
                    f.face.family.clone()
                } else {
                    t.family.clone()
                };
                if ui
                    .add_sized(
                        [ui.available_width(), 32.],
                        Button::new(format!("{}   ›", raster::localized(&family))).truncate(),
                    )
                    .clicked()
                {
                    a.view.font_query.clear();
                    a.view.font_filter = 0;
                    a.view.sample_font = family;
                    a.dialog = Dialog::Fonts;
                }
                let mut size = if t.size == 0. { f.face.size } else { t.size };
                let mut weight = if t.weight == 0 {
                    f.face.weight
                } else {
                    t.weight
                };
                ui.columns(2, |c| {
                    field(&mut c[0], "字号 px");
                    numeric(&mut c[0], &mut size, 4., 240., 0.125);
                    field(&mut c[1], "字重");
                    numeric(&mut c[1], &mut weight, 1, 999, 1.);
                    c[0].label(RichText::new("字距微调 px").size(12.5).color(palette().label))
                        .on_hover_text("在当前排版基础上增加或减少每字间距。0 表示不手动调整。原图的测量值显示在工作台下方。");
                    numeric(&mut c[0], &mut t.tracking, -30., 100., 0.1);
                    field(&mut c[1], "宽度 px");
                    numeric(&mut c[1], &mut t.width, 0, 32000, 1.);
                    field(&mut c[0], "横移 px");
                    numeric(&mut c[0], &mut t.dx, -4096, 4096, 1.);
                    field(&mut c[1], "纵移 px");
                    numeric(&mut c[1], &mut t.dy, -4096, 4096, 1.);
                });
                t.size = if size == f.face.size { 0. } else { size };
                t.weight = if weight == f.face.weight { 0 } else { weight };
                let mut color = t.color.unwrap_or(f.foreground);
                ui.horizontal(|ui| {
                    field(ui, "字色");
                    if ui.color_edit_button_srgb(&mut color).changed() {
                        t.color = Some(color)
                    }
                    ui.label(format!("#{:02X}{:02X}{:02X}", color[0], color[1], color[2]));
                });
                ui.collapsing("渲染与基线", |ui| {
                    let mut mode = if t.mode == 0 { f.face.mode } else { t.mode };
                    choice(
                        ui,
                        "render",
                        &mut mode,
                        f.face
                            .outlined()
                            .then(|| (f.face.mode, "轮廓加粗".to_owned()))
                            .into_iter()
                            .chain(MODES.iter().map(|(n, s)| (*n, s.to_string()))),
                    );
                    t.mode = if mode == f.face.mode { 0 } else { mode };
                    field(
                        ui,
                        &format!(
                            "基线 {} px · OCR {:.1}%",
                            f.baseline,
                            l.reading.score * 100.
                        ),
                    );
                });
                box_again = ui.button("重新框选这一行").clicked();
            });
        });
    if old != *t {
        a.change()
    }
    if refit {
        a.refit()
    } else if box_again {
        stage::begin_box(a, false, true)
    }
}

include!("font_browser.rs");
