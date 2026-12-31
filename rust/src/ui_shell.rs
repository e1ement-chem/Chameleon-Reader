// Workbench composition. The original, proof and replacement share one
// coordinate system; all controls edit the document the reader will receive.
use chameleon::reading::{Reading, Step};
const BOOK: f32 = 70.;
const ACTIONS:f32=66.;
const RAIL_MIN:f32=308.;

fn popup(
    ui: &Ui,
    response: &Response,
    key: &str,
    above: bool,
    wide: f32,
    content: impl FnOnce(&mut Ui),
) {
    let popup_id = ui.id().with(("menu", key));
    if response.clicked() {
        ui.memory_mut(|m| m.toggle_popup(popup_id))
    }
    egui::popup_above_or_below_widget(
        ui,
        popup_id,
        response,
        if above {
            AboveOrBelow::Above
        } else {
            AboveOrBelow::Below
        },
        PopupCloseBehavior::CloseOnClickOutside,
        |ui| {
            ui.set_width(wide);
            ui.spacing_mut().item_spacing = vec2(6., 5.);
            content(ui)
        },
    );
}
fn menu(ui: &mut Ui, caption: &str) -> bool {
    let clicked = ui
        .add_sized(
            [ui.available_width(), 31.],
            Button::new(caption).frame(false),
        )
        .clicked();
    if clicked {
        ui.memory_mut(|m| m.close_popup());
    }
    clicked
}

fn turn_mode(ui: &mut Ui, opts: &mut Reading) {
    panels::segments(
        ui,
        "turn",
        &mut opts.step,
        &[
            (Step::Page, "整页"),
            (Step::Row, "逐行"),
            (Step::Single, "单行"),
        ],
    );
}
fn bookshelf_bar(a: &mut Editor, ui: &mut Ui, b: Rect) {
    let x = b.left() + 21.;
    let end = b.right() - if a.target.is_some(){142.}else{18.};
    let y = b.center().y;
    ui.painter().rect_filled(b, 0, palette().paper);
    rule(ui, b.left(), b.top(), b.width());
    let save=rect(b.right()-129.,y-18.,115.,36.);
    if a.target.is_some() && btn(ui,save,"save-scene","scenes","保存为场景",Kind::Plain)
            .on_hover_text("保存当前区域和行样式，稍后可改名").clicked(){
            a.scene_dialog();
            a.save_scene();
    }
    let cover = rect(x, y - 22., 33., 44.);
    panels::cover(ui, cover, panels::cover_id(a.book_key.as_deref()));
    let book_w = (b.width() * 0.19).clamp(130., 250.);
    let book = rect(x, y - 25., book_w, 50.);
    if ui
        .interact(book, ui.id().with("book-title"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text("打开书架")
        .clicked()
    {
        screens::go(a, Dialog::Library)
    }
    let (reading_at,length)=a.live_home.unwrap_or((a.reader.offset,a.reader.text.len()));
    let chapter = a
        .chapters
        .iter()
        .rev()
        .find(|(off, _)| *off <= reading_at)
        .map_or("打开书架", |(_, s)| s.as_str());
    clip_text(
        ui,
        rect(x + 44., y - 23., book_w - 44., 23.),
        &a.title,
        bold(14.),
        palette().text,
    );
    clip_text(
        ui,
        rect(x + 44., y + 1., book_w - 44., 22.),
        chapter,
        reg(12.),
        palette().label,
    );
    let left = x + book_w + 84.;
    let right = (end - 220.).max(left + 38.);
    let track = rect(left, y - 16., right - left, 32.);
    let slide = ui
        .interact(track, ui.id().with("book-seek"), Sense::click_and_drag())
        .on_hover_cursor(CursorIcon::PointingHand);
    let total=length.max(1);
    let preview = a.view.seek_preview.unwrap_or(reading_at);
    let ratio = (preview as f32 / total as f32).clamp(0., 1.);
    ui.painter()
        .rect_filled(rect(left, y - 2., track.width(), 4.), 2, palette().border);
    ui.painter().rect_filled(
        rect(left, y - 2., ratio * track.width(), 4.),
        2,
        palette().accent,
    );
    ui.painter().circle(
        pos2(left + ratio * track.width(), y),
        5.5,
        palette().paper,
        Stroke::new(2., palette().accent),
    );
    for &mark in a.marks() {
        let x = left + track.width() * (mark as f32 / total as f32).clamp(0., 1.);
        ui.painter()
            .vline(x, y - 9.0..=y - 5., Stroke::new(2., palette().accent));
    }
    if (slide.dragged() || slide.hovered() || slide.clicked())
        && let Some(pt) = ui.input(|i| i.pointer.latest_pos())
    {
        let at = ((((pt.x - left) / track.width().max(1.)).clamp(0., 1.) * total as f32).round()
            as usize)
            .min(total.saturating_sub(1));
        if slide.dragged() {
            a.view.seek_preview = Some(at)
        }
        let percent = at as f32 / total as f32 * 100.;
        let caption = a
            .chapters
            .iter()
            .rev()
            .find(|(off, _)| *off <= at)
            .map(|(_, name)| name.as_str())
            .unwrap_or("正文");
        let text = format!("{caption}    {percent:.1}%");
        if slide.dragged() {
            let width = ui
                .painter()
                .layout_no_wrap(text.clone(), reg(12.), palette().paper)
                .size()
                .x
                .min(254.)
                + 26.;
            let r = rect(
                (pt.x - width / 2.).clamp(b.left(), (b.right() - width).max(b.left())),
                y - 53.,
                width,
                30.,
            );
            ui.painter().rect_filled(r, 6, palette().text);
            clip_text(
                ui,
                r.shrink2(vec2(13., 0.)),
                &text,
                reg(12.),
                palette().paper,
            )
        }
        if slide.clicked() {
            a.jump(at)
        }
        slide.clone().on_hover_text(text);
    }
    if slide.drag_stopped()
        && let Some(at) = a.view.seek_preview.take()
    {
        a.jump(at)
    } else if !ui.input(|i| i.pointer.primary_down()) {
        a.view.seek_preview = None
    }
    if btn(
        ui,
        rect(left - 43., y - 17., 34., 34.),
        "prev",
        "prev",
        "",
        Kind::Flat,
    )
    .on_hover_text("后退")
    .clicked()
    {
        a.action(Action::Previous)
    }
    if btn(
        ui,
        rect(right + 7., y - 17., 34., 34.),
        "next",
        "next",
        "",
        Kind::Flat,
    )
    .on_hover_text("前进")
    .clicked()
    {
        a.action(Action::Next)
    }
    label(
        ui,
        pos2(right + 102., y),
        MID,
        format!("{:.1}%", ratio * 100.),
        reg(12.),
        palette().label,
    );
    for (forward, x) in [(false, left - 78.), (true, right + 42.)] {
        let tip = if forward {
            "下一章"
        } else {
            "上一章"
        };
        let key = if forward {
            "chapter-next"
        } else {
            "chapter-prev"
        };
        let size = rect(x, y - 17., 32., 34.);
        if a.adjacent_chapter(forward).is_some() {
            if btn(ui, size, key, key, "", Kind::Flat)
                .on_hover_text(tip)
                .clicked()
            {
                a.change_chapter(forward);
            }
        } else {
            pict(ui, size.center(), key, Color32::from_rgb(183, 194, 200))
        }
    }
    if btn(
        ui,
        rect(end - 80., y - 17., 34., 34.),
        "lookup",
        "diag",
        "",
        Kind::Flat,
    )
    .on_hover_text("搜索正文")
    .clicked()
    {
        a.find_book()
    }
    if btn(
        ui,
        rect(end - 38., y - 17., 36., 34.),
        "read-toc",
        "list",
        "",
        Kind::Flat,
    )
    .on_hover_text("目录")
    .clicked()
    {
        a.show_toc()
    }
}

include!("workbench.rs");
include!("fragment_controls.rs");

fn workspace(a: &mut Editor, ui: &mut Ui, r: Rect) {
    if a.view.choosing_regions(){
        label(ui,pos2(r.left()+20.,r.top()+ACTIONS*0.5),LEFT,"手动分区（更准确）",bold(18.),palette().text);
    }else{
        hub::work_actions(a,ui,rect(r.left(),r.top(),r.width(),ACTIONS));
    }
    if a.live_home.is_none() && a.hidden(){return}
    // Opening the workbench is passive. Transfer editing ownership only on
    // an actual workspace interaction, before the press can be consumed.
    if a.live_home.is_some() && ui.input(|i| i.pointer.any_pressed() &&
        i.pointer.interact_pos().is_some_and(|p| r.contains(p)&&p.y>r.top()+ACTIONS)) {
        a.reclaim_reader();
    }
    rule(ui,r.left(),r.top()+ACTIONS-1.,r.width());
    let work=rect(r.left(),r.top()+ACTIONS,r.width(),r.height()-BOOK-ACTIONS);
    let limit=(work.width()*0.53).min(work.width()-415.).max(RAIL_MIN);
    let auto=(work.width()*0.357).clamp(RAIL_MIN,438.);
    let width = if a.view.rail_width > 0. {
        a.view.rail_width
    } else {
        auto
    }
    .clamp(RAIL_MIN, limit);
    let split = work.right() - width;
    let proof_width = a.doc.source.width() as f32 / ui.ctx().pixels_per_point();
    // At native zoom, a narrow window may clip the first character. When the
    // user hides editing guides, make the full width available to the proof.
    let proof_only = !a.plain_active && !a.view.choosing_regions() && a.view.frames_hidden
        && a.view.zoom == 1.
        && !a.view.selected
        && proof_width > work.width() - width - 32.;
    let line = if proof_only { work.right() } else { split };
    if !proof_only {
        let divider = ui
            .interact(
                rect(line - 3., work.top(), 6., work.height()),
                ui.id().with("dock-size"),
                Sense::click_and_drag(),
            )
            .on_hover_cursor(CursorIcon::ResizeHorizontal);
        if divider.dragged() {
            a.view.rail_width = (width - divider.drag_delta().x).clamp(RAIL_MIN, limit);
        }
        if divider.double_clicked() {
            a.view.rail_width = 0.
        }
        ui.painter().vline(
            line,
            work.y_range(),
            Stroke::new(
                if divider.hovered() { 2. } else { 1. },
                if divider.hovered() {
                    palette().accent
                } else {
                    palette().border
                },
            ),
        );
    }
    let panel = rect(line + 3., work.top(), width - 3., work.height());
    let left = rect(
        work.left() + 16.,
        work.top(),
        line - work.left() - 32.,
        work.height(),
    );
    let controls_height=if left.width()<590. && !a.plain_active && !a.view.choosing_regions(){92.}else{52.};
    let sheet = rect(
        left.left(),
        work.top() + controls_height,
        left.width(),
        work.height() - controls_height-11.,
    );
    a.view.view_rect = Some(sheet);
    a.view.rail_rect = (!proof_only).then_some(panel);
    let controls_area=rect(left.left()-7.,work.top(),left.width()+12.,controls_height);
    controls(a, ui, controls_area);
    stage::draw(a, ui, sheet);
    if a.view.choosing_regions(){stage::region_list(a,ui,panel);}
    else if a.plain_active {
        plain_panel::show(a,ui,panel);
    } else if !proof_only {
        rail(a, ui, panel);
    } else {
        a.view.row_boxes.clear();
    }
    if a.view.choosing_regions(){
        let bar=rect(r.left(),r.bottom()-BOOK,r.width(),BOOK);
        rule(ui,bar.left(),bar.top(),bar.width());
        label(ui,bar.center(),MID,"拖动添加区域   ·   Delete 删除   ·   Enter 重新识别   ·   Esc 取消",reg(13.),palette().muted);
    }else{
        bookshelf_bar(a,ui,rect(r.left(),r.bottom()-BOOK,r.width(),BOOK));
    }
}

fn page(a: &mut Editor, ui: &mut Ui, r: Rect) {
    if matches!(a.dialog, Dialog::None | Dialog::Book) {
        workspace(a, ui, r);
        return;
    }
    let b = r.shrink2(vec2(24., 12.));
    let mut child = sub_ui(ui, b, "page-body");
    if a.dialog == Dialog::Sources {
        panels::sources(a, &mut child,b);
        return;
    }
    if a.dialog == Dialog::Library {
        panels::library(a, &mut child);
        return;
    }
    if a.dialog == Dialog::Fonts {
        screens::fonts(a, &mut child);
        return;
    }
    if a.dialog == Dialog::Settings {
        panels::preferences(a, &mut child);
        if a.dialog == Dialog::Settings {
            a.autosave_preferences(false);
        }
        return;
    }
    let dialog = a.dialog;
    ScrollArea::vertical()
        .id_salt(dialog as u8)
        .auto_shrink([false, false])
        .show(&mut child, |ui| {
            ui.set_width(ui.available_width().min(1140.));
            match dialog {
                Dialog::Scenes => panels::scenes(a, ui),
                Dialog::Diagnostics => diagnostic_panel(a, ui),
                _ => {}
            }
        });
}
fn shortcuts(a: &mut Editor, ctx: &Context) {
    if a.dialog==Dialog::About && a.enlarge_code && ctx.input(|i|i.key_pressed(Key::Escape)){
        a.enlarge_code=false;
        return;
    }
    if panels::detect_shortcut(a, ctx) {
        return;
    }
    if a.busy || a.book_loading || matches!(a.dialog, Dialog::Book) {
        return;
    }
    if a.dialog==Dialog::None && a.view.choosing_regions(){stage::keys(a,ctx);return}
    if ctx.input(|i| i.key_pressed(Key::Escape)) {
        if a.dialog == Dialog::Sources && panels::dismiss_source_search(a) {return;}
        if a.dialog == Dialog::Scenes && a.scene_rename.take().is_some() {
            a.scene_notice.clear();
            return;
        }
        if a.dialog == Dialog::Settings {
            a.close_settings(false);
            return;
        }
        if a.dialog == Dialog::Library && a.return_to_reading {
            a.continue_reading();
            return;
        }
        if a.dialog != Dialog::None {
            screens::go(a, Dialog::None);
        } else if !row_tools::cancel(a) {
            stage::cancel(a)
        }
        return;
    }
    if a.dialog == Dialog::Sources {return;}
    if a.dialog == Dialog::Settings {
        if ctx.input(|i| i.modifiers.command && !i.modifiers.alt && i.key_pressed(Key::S)) {
            a.autosave_preferences(true)
        }
        return;
    }
    // Only consume a paste event explicitly directed to this focused
    // workbench. No polling and no access to the system clipboard here.
    if matches!(a.dialog, Dialog::None | Dialog::Library)
        && !ctx.wants_keyboard_input()
        && let Some(text) = ctx.input_mut(|input| {
            let i = input
                .events
                .iter()
                .position(|e| matches!(e,Event::Paste(s) if !s.trim().is_empty()))?;
            if let Event::Paste(s) = input.events.remove(i) {
                Some(s)
            } else {
                None
            }
        })
    {
        a.paste_text(&text);
        return;
    }
    if a.dialog == Dialog::None
        && !ctx.wants_keyboard_input()
        && ctx.input(|i| i.modifiers.command && !i.modifiers.alt)
    {
        if ctx.input(|i| i.key_pressed(Key::PageUp) || i.key_pressed(Key::PageDown)) {
            a.change_chapter(ctx.input(|i| i.key_pressed(Key::PageDown)));
            return;
        }
        if ctx.input(|i| i.key_pressed(Key::T)) {
            a.show_toc();
            return;
        }
    }
    if ctx.input(|i| i.key_pressed(Key::F6)) {
        pocket::enter(a);
        return;
    }
    if a.dialog == Dialog::None && !ctx.wants_keyboard_input() && ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::E)) {
        a.edit_book();
        return;
    }
    if ctx.input(|i| i.modifiers.command && !i.modifiers.alt) {
        if a.dialog == Dialog::None
            && !ctx.input(|i| i.modifiers.shift)
            && stage::fragment_key(a, ctx)
        {
            return;
        }
        for (key, page) in [(Key::B, Dialog::Library), (Key::L, Dialog::Scenes)] {
            if !ctx.wants_keyboard_input()
                && ctx.input(|i| i.key_pressed(key) && (key != Key::B || i.modifiers.shift))
            {
                screens::go(a, page)
            }
        }
        if ctx.input(|i| i.modifiers.shift && i.key_pressed(Key::D)) {
            screens::go(a, Dialog::Diagnostics)
        }
        if ctx.input(|i| i.modifiers.shift && i.key_pressed(Key::O)) {
            a.import()
        }
        if ctx.input(|i| i.key_pressed(Key::M))
            && matches!(a.dialog, Dialog::None | Dialog::Library)
        {
            a.toggle_mark(if a.dialog == Dialog::Library {
                a.shelf_position()
            } else {
                a.reader.offset
            })
        }
        if ctx.input(|i| i.key_pressed(Key::F)) {
            a.find_book()
        }
    }
    if a.dialog == Dialog::None
        && ctx.input(|i| i.key_pressed(Key::F3))
        && !ctx.wants_keyboard_input()
    {
        a.cycle_match(!ctx.input(|i| i.modifiers.shift));
        return;
    }
    if a.dialog == Dialog::None {
        if a.home||a.doc.source.is_empty(){return}
        if a.plain_active{
            if !ctx.wants_keyboard_input(){
                if ctx.input(|i|i.modifiers.command && i.key_pressed(Key::Enter)){a.start()}
                if ctx.input(|i|i.key_pressed(Key::Num1)){set_view(a,Mode::Source)}
                if ctx.input(|i|i.key_pressed(Key::Num3)){set_view(a,Mode::Replace)}
            }
        }else{stage::keys(a,ctx)}
    }
}

fn progress_view(a: &mut Editor, ui: &mut Ui, r: Rect) {
    let c = palette();
    let x = r.center().x;
    let cancelled = a.cancel.load(Ordering::Acquire);
    let (done, total) = a.progress;
    ui.painter().rect_filled(r, 0, c.paper);
    let width = (r.width() - 74.).clamp(260., 562.);
    let top = r.top() + (r.height() * 0.12).clamp(38., 96.);
    let img = r.shrink2(vec2(42., 24.));
    let scene = Rect::from_min_max(
        pos2(img.left(), top),
        pos2(img.right(), (img.bottom() - 155.).max(top + 90.)),
    );
    ui.painter().rect_filled(scene, 12, c.workspace);
    if let Some(texture) = &a.scan_preview {
        let size = texture.size_vec2();
        let s = ((scene.width() - 36.) / size.x)
            .min((scene.height() - 38.) / size.y)
            .min(1.8);
        ui.painter().image(
            texture.id(),
            Rect::from_center_size(scene.center(), size * s),
            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
            Color32::WHITE,
        );
    } else {
        let side = scene.height().min(144.) * 0.76;
        ui.painter().image(
            a.brand.id(),
            Rect::from_center_size(scene.center(), Vec2::splat(side)),
            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
            Color32::WHITE,
        );
    }
    let y = scene.bottom() + 39.;
    let title = if cancelled {
        "正在取消"
    } else if total == 0 {
        "正在查找文字"
    } else if done >= total {
        "正在排版"
    } else {
        "正在匹配字体"
    };
    label(ui, pos2(x - width / 2., y), LEFT, title, bold(16.), c.text);
    if total != 0 {
        label(
            ui,
            pos2(x + width / 2., y),
            RIGHT,
            format!("{} / {} 行", done.min(total), total),
            reg(14.),
            c.label,
        );
    }
    let track = rect(x - width / 2., y + 23., width, 6.);
    ui.painter().rect_filled(track, 3, c.border);
    let bar = if total > 0 {
        rect(
            track.left(),
            track.top(),
            track.width() * done.min(total) as f32 / total as f32,
            6.,
        )
    } else {
        let phase = ui.input(|i| i.time * 3.6).cos() as f32 * 0.5 + 0.5;
        rect(
            track.left() + width * 0.72 * phase,
            track.top(),
            width * 0.28,
            6.,
        )
    };
    ui.painter().rect_filled(bar, 3, c.solid);
    if !cancelled
        && (btn(
            ui,
            Rect::from_center_size(pos2(x, y + 71.), vec2(110., 36.)),
            "cancel-scan",
            "",
            "取消  Esc",
            Kind::Plain,
        )
        .clicked()
            || ui.input(|i| i.key_pressed(Key::Escape)))
    {
        a.cancel.store(true, Ordering::Release);
    }
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(if total == 0 {
            24
        } else {
            130
        }));
}
fn compact_scale(native_points: Vec2) -> f32 {
    // Re-rasterize widgets at the target DPI instead of downsampling a
    // screen-sized framebuffer. Native reader dimensions never change.
    let factor = (native_points.x / 890.)
        .min(native_points.y / 565.)
        .clamp(0.45, 1.);
    (factor * 200.).floor() / 200.
}
pub fn show(a: &mut Editor, ctx: &Context) {
    let points = ctx.screen_rect().size() * ctx.zoom_factor();
    let compact = compact_scale(points);
    if points.x >= 400. && points.y >= 270. && (compact - ctx.zoom_factor()).abs() > 0.006 {
        ctx.set_zoom_factor(compact);
    }
    apply_theme(ctx, a.dark);
    if a.live_home.is_some() {
        if a.dialog==Dialog::None && ctx.input(|i|i.key_pressed(Key::Escape)) {
            a.return_to_target();
            return;
        }
        if a.dialog==Dialog::None && ctx.input(|i|i.key_pressed(Key::F6)){
            a.reclaim_reader(); pocket::enter(a); return;
        }
        if a.dialog!=Dialog::None && ctx.input(|i|i.key_pressed(Key::Escape)) && !panels::dismiss_source_search(a){
            screens::go(a,Dialog::None);
        }
    } else {shortcuts(a, ctx);}
    if a.live_home.is_none() && a.hidden() {
        return;
    }
    CentralPanel::default()
        .frame(Frame::new().fill(palette().paper))
        .show(ctx, |ui| {
            let r = ui.max_rect();
            window_frame::drag(ui, r);
            let mut contents = ui.new_child(UiBuilder::new().max_rect(r));
            if a.busy && !a.inline_scan {
                progress_view(a, ui, r);
                if window_frame::controls(ui,r,a.config.close_to_tray){a.background();return;}
                return;
            }
            if a.book_loading || a.busy {
                contents.disable()
            }
            hub::draw(a, &mut contents, r);
            if a.live_home.is_none() && a.hidden() {
                return;
            }
            if window_frame::controls(ui,r,a.config.close_to_tray){a.background();return;}
            if a.book_loading && !a.busy {
                let b = Rect::from_center_size(r.center(), vec2(210., 62.));
                ui.painter()
                    .rect_filled(r, 0, Color32::from_black_alpha(26));
                surface(ui, b, palette().paper);
                label(
                    ui,
                    b.center(),
                    MID,
                    "正在打开书籍…",
                    bold(14.),
                    palette().text,
                );
            }
        });
    if a.busy {
        return;
    }
    if a.live_home.is_some()|| !a.hidden() {
        modal(a, ctx);
        if let Some((message, alert, until)) = &a.toast {
            let now = std::time::Instant::now();
            if *until > now {
                ctx.request_repaint_after(*until - now);
                Area::new(Id::new("toast"))
                    .anchor(Align2::CENTER_BOTTOM, vec2(0., -88.))
                    .order(Order::Foreground)
                    .interactable(false)
                    .show(ctx, |ui| {
                        Frame::new()
                            .corner_radius(8.)
                            .inner_margin(Margin::symmetric(17, 10))
                            .fill(if *alert {
                                Color32::from_rgb(122, 64, 21)
                            } else {
                                palette().text
                            })
                            .show(ui, |ui| {
                                ui.set_max_width(465.);
                                ui.label(
                                    RichText::new(message).font(reg(13.)).color(palette().paper),
                                );
                            });
                    });
            } else {
                a.toast = None
            }
        }
    }
    stage::track(a, ctx);
}
