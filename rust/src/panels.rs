use super::*;
#[path = "scene_cards.rs"]
mod scene_cards;
#[path = "shelf.rs"]
mod shelf;
pub(super) use shelf::{cover_id, dismiss_source_search, library, sources};

fn main_button(title: &str) -> Button<'_> {
    Button::new(
        RichText::new(title)
            .font(bold(13.))
            .color(palette().on_solid),
    )
    .fill(palette().solid)
    .min_size(vec2(88., 32.))
}
pub(super) fn cover(ui: &Ui, r: Rect, i: usize) {
    let p = ui.painter().with_clip_rect(r);
    let (base, tint) = match i % 6 {
        0 => (
            Color32::from_rgb(15, 101, 98),
            Color32::from_rgb(134, 211, 181),
        ),
        1 => (
            Color32::from_rgb(47, 54, 97),
            Color32::from_rgb(157, 166, 232),
        ),
        3 => (
            Color32::from_rgb(76, 63, 99),
            Color32::from_rgb(213, 174, 199),
        ),
        4 => (
            Color32::from_rgb(59, 87, 105),
            Color32::from_rgb(164, 209, 218),
        ),
        5 => (
            Color32::from_rgb(105, 100, 59),
            Color32::from_rgb(223, 221, 147),
        ),
        _ => (
            Color32::from_rgb(128, 84, 49),
            Color32::from_rgb(240, 197, 114),
        ),
    };
    let at = |x: f32, y: f32| pos2(r.left() + r.width() * x, r.top() + r.height() * y);
    if i == 7 {
        let (title, cloth) = ("西游记", [143, 65, 46]);
        let [red, green, blue] = cloth;
        p.rect_filled(r, 3, Color32::from_rgb(red, green, blue));
        p.rect_filled(
            Rect::from_min_max(at(0.02, 0.), at(0.13, 1.)),
            1,
            Color32::from_black_alpha(37),
        );
        p.line_segment(
            [at(0.15, 0.06), at(0.15, 0.94)],
            Stroke::new(0.8, Color32::from_white_alpha(155)),
        );
        for j in 0..4 {
            let y = 0.14 + j as f32 * 0.24;
            p.line_segment(
                [at(0.03, y), at(0.16, y)],
                Stroke::new(0.8, Color32::from_white_alpha(180)),
            );
        }
        p.rect_filled(
            Rect::from_min_max(at(0.48, 0.08), at(0.87, 0.89)),
            1,
            Color32::from_rgb(253, 246, 221),
        );
        let n = title.chars().count() as f32;
        let size = (r.height() * 0.68 / n).min(r.width() * 0.275);
        for (j, c) in title.chars().enumerate() {
            let pos = at(0.675, 0.48) + vec2(0., (j as f32 - 0.5 * (n - 1.)) * size * 1.06);
            p.text(pos, MID, c, reg(size), palette().text);
        }
        p.rect_filled(
            Rect::from_min_max(at(0.24, 0.74), at(0.39, 0.86)),
            1,
            Color32::from_rgb(225, 128, 96),
        );
        return;
    }
    p.rect_filled(r, 5, base);
    p.circle_filled(
        at(0.67, 0.28),
        r.width() * 0.135,
        Color32::from_rgb(255, 233, 169),
    );
    for depth in 0..3 {
        let delta = depth as f32 * 0.115;
        let mut points = vec![
            at(0.01, 0.90),
            at(0.01, 0.56 + delta),
            at(0.34 + delta, 0.36 + delta),
            at(0.84, 0.63 + delta),
            at(0.99, 0.89),
        ];
        if depth == 1 {
            for p in &mut points {
                p.x = 2. * r.center().x - p.x
            }
        }
        p.add(Shape::convex_polygon(
            points,
            tint.gamma_multiply(0.38 + 0.21 * depth as f32),
            Stroke::NONE,
        ));
    }
    p.line_segment(
        [at(0.11, 0.02), at(0.11, 0.98)],
        Stroke::new(1., Color32::from_white_alpha(88)),
    );
}

pub(super) fn scenes(a: &mut Editor, ui: &mut Ui) {
    let ready = a.target.is_some() && !a.doc.lines.is_empty();
    let width = ui.available_width();
    let mut previous = scene_cards::Cache::take(ui);
    if ready {
        ui.add_enabled_ui(a.scene_rename.is_none(), |ui| {
            ui.horizontal(|ui| {
                let name = ui.add_sized(
                    [(width - 304.).clamp(80., 370.), 36.],
                    TextEdit::singleline(&mut a.scene_name)
                        .margin(Margin::symmetric(12, 8))
                        .char_limit(32)
                        .hint_text("场景名称，例如 B站评论区"),
                );
                if ui
                    .add(main_button("保存当前区域"))
                    .on_hover_text("在本机加密保存原图、修改后缩略图和窗口标题")
                    .clicked()
                    || name.lost_focus() && confirmed_enter(ui)
                {
                    a.save_scene()
                }
                if ui.button("重新框选").clicked() {
                    a.create_scene()
                }
            })
        });
    } else if !a.config.scenes.is_empty() {
        ui.horizontal(|ui| {
            ui.label(RichText::new("场景").font(bold(18.)));
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(main_button("新建选区")).clicked() {
                    a.create_scene()
                }
            });
        });
    }
    if !a.scene_notice.is_empty() && a.scene_rename.is_none() {
        ui.colored_label(
            if a.scene_notice.starts_with("已") {
                palette().accent
            } else {
                palette().caution
            },
            &a.scene_notice,
        );
    }
    if a.config.scenes.is_empty() {
        ui.add_space(30.);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new("保存常用位置").font(bold(19.)));
            ui.add_space(8.);
            ui.label(
                RichText::new(if ready {
                    "为当前选区起个名字。"
                } else {
                    "选好常用区域，下次一键续读。"
                })
                .color(palette().label),
            );
            ui.add_space(18.);
            if !ready && ui.add(main_button("框选屏幕")).clicked() {
                a.create_scene()
            }
        });
        return;
    }
    ui.add_space(9.);
    let mut open = None;
    let mut cache = previous.next_frame();
    for (i, scene) in a.config.scenes.iter().enumerate() {
        if i > 0 {
            ui.add_space(5.);
        }
        let editing = a
            .scene_rename
            .as_ref()
            .is_some_and(|(n, _, _)| *n == scene.name);
        let Some(card) = scene_cards::Card::show(ui, scene, i, &mut previous, &mut cache, editing)
        else {
            continue;
        };
        let r = card.r;
        let y = card.actions_y;
        if let Some((original, draft, focus)) = &mut a.scene_rename
            && *original == scene.name
        {
            let text = ui.put(
                card.title.expand2(vec2(8., 0.)),
                TextEdit::singleline(draft)
                    .id_source(("rename-scene", i))
                    .font(bold(15.))
                    .char_limit(32)
                    .margin(Margin::symmetric(9, 7)),
            );
            if std::mem::take(focus) {
                text.request_focus();
                if let Some(mut state) = TextEdit::load_state(ui.ctx(), text.id) {
                    let end = egui::text::CCursor::new(draft.chars().count());
                    state
                        .cursor
                        .set_char_range(Some(egui::text::CCursorRange::two(
                            egui::text::CCursor::new(0),
                            end,
                        )));
                    state.store(ui.ctx(), text.id);
                }
            }
            let hint = if a.scene_notice.is_empty() {
                "输入新名称，按 Enter 保存"
            } else {
                a.scene_notice.as_str()
            };
            clip_text(
                ui,
                card.title.translate(vec2(0., 36.)),
                hint,
                reg(12.5),
                if a.scene_notice.is_empty() {
                    palette().label
                } else {
                    palette().caution
                },
            );
            let cancel = btn(
                ui,
                rect(r.right() - 156., y - 16., 66., 32.),
                ("cancel-name", i),
                "",
                "取消",
                Kind::Flat,
            );
            let save = btn(
                ui,
                rect(r.right() - 83., y - 16., 66., 32.),
                ("save-name", i),
                "",
                "保存",
                Kind::Tint,
            );
            let cancel = cancel.clicked()
                || ui.input(|input| {
                    input.pointer.any_pressed()
                        && input
                            .pointer
                            .interact_pos()
                            .is_some_and(|p| cancel.rect.contains(p))
                });
            let blur = text.lost_focus() && ui.input(|input| input.pointer.any_pressed());
            if cancel || (blur && draft.trim().is_empty()) {
                a.scene_rename = None;
                a.scene_notice.clear();
            } else if save.clicked() || blur || text.lost_focus() && confirmed_enter(ui) {
                open = Some((i, 7))
            }
            continue;
        }
        if card.rename(ui, &scene.name, i) {
            open = Some((i, 6))
        }
        if a.scene_confirm == Some(i) {
            label(
                ui,
                pos2(r.right() - 292., y),
                LEFT,
                "移除这个场景？",
                reg(13.),
                palette().caution,
            );
            if btn(
                ui,
                rect(r.right() - 156., y - 16., 66., 32.),
                ("cancel-rem", i),
                "",
                "取消",
                Kind::Plain,
            )
            .clicked()
            {
                a.scene_confirm = None;
            }
            if btn(
                ui,
                rect(r.right() - 83., y - 16., 66., 32.),
                ("remove-sc", i),
                "",
                "移除",
                Kind::Flat,
            )
            .clicked()
            {
                open = Some((i, 4));
            }
        } else {
            let (label, hint, command) = if !scene.place.window_bound() {
                ("绑定窗口", "重新选择一个窗口内的正文，保存相对位置", 2)
            } else if scene.structure.as_ref().is_none_or(|s| s.count() < 3) {
                ("重新定位", "框选至少三行文字，让这个场景支持自动恢复", 2)
            } else if !a.config.track {
                ("跟随设置", "开启窗口跟随后可自动恢复场景", 8)
            } else if scene.auto_mount {
                ("自动 · 开", "关闭这个场景的自动恢复", 5)
            } else {
                (
                    "自动 · 关",
                    "主窗口最小化时，切入对应应用且位置吻合后自动续读",
                    5,
                )
            };
            if btn(
                ui,
                rect(r.right() - 280., y - 17., 92., 34.),
                ("rebind", i),
                "",
                label,
                Kind::Flat,
            )
            .on_hover_text(hint)
            .clicked()
            {
                open = Some((i, command));
            }
            if btn(
                ui,
                rect(r.right() - 180., y - 17., 111., 34.),
                ("use", i),
                "play",
                "继续阅读",
                Kind::Tint,
            )
            .on_hover_text("在目标应用里查找原布局，位置不确定时确认选区")
            .clicked()
            {
                open = Some((i, 0));
            }
            let more = btn(
                ui,
                rect(r.right() - 56., y - 17., 40., 34.),
                ("manage", i),
                "more",
                "",
                Kind::Flat,
            );
            popup(ui, &more, &format!("scene-items-{i}"), false, 196., |ui| {
                if menu(ui, "先预览再调整") {
                    open = Some((i, 1))
                }
                if menu(ui, "重命名") {
                    open = Some((i, 6))
                }
                if command != 2 && menu(ui, "重新定位选区") {
                    open = Some((i, 2))
                }

                if ready && menu(ui, "用当前选区更新") {
                    open = Some((i, 3))
                }
                if scene.preview_id.is_some() && menu(ui, "移除预览和窗口标题") {
                    open = Some((i, 9))
                }
                if menu(ui, "移除场景") {
                    a.scene_rename = None;
                    a.scene_confirm = Some(i);
                }
            });
        }
    }
    cache.keep(ui);
    if let Some((i, cmd)) = open {
        a.scene_confirm = None;
        if cmd != 7 {
            a.scene_rename = None;
        }
        match cmd {
            6 => {
                let name = a.config.scenes[i].name.clone();
                a.scene_notice.clear();
                a.scene_rename = Some((name.clone(), name, true));
            }
            7 => a.rename_scene(),
            9 => a.remove_scene_preview(i),
            8 => {
                a.view.settings_tab = 0;
                screens::go(a, Dialog::Settings);
            }
            2 => a.rebind_scene(i),
            3 => a.set_scene_from_current(i),
            4 => a.remove_scene(i),
            5 => {
                let scene = &mut a.config.scenes[i];
                if !scene.auto_mount && !a.config.track {
                    a.scene_notice = "请先在设置中开启「随窗口移动」，然后开启自动恢复。".into();
                } else if !scene.auto_mount
                    && (!scene.place.window_bound()
                        || scene.structure.as_ref().is_none_or(|l| l.count() < 3))
                {
                    a.scene_notice =
                        "自动恢复需要绑定应用窗口并有至少三行文字，可在更多菜单重新定位。".into();
                } else {
                    scene.auto_mount = !scene.auto_mount;
                    a.scene_notice = if scene.auto_mount {
                        "已开启自动恢复".into()
                    } else {
                        "已关闭自动恢复".into()
                    };
                    a.save();
                }
            }
            _ => a.restore_scene(i, cmd == 0),
        }
    }
    let key = &a.config.shortcuts[6];
    ui.add_space(8.);
    if !key.is_empty() && !a.keys.failed().contains(&Action::Scene) {
        field(ui, &format!("恢复最近场景    {key}"))
    }
}

include!("preferences.rs");
