use super::*;
use std::{os::windows::ffi::OsStrExt, path::PathBuf};

pub(crate) fn manual_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let packaged = exe.parent()?.join("使用文档.html");
    if packaged.is_file() {
        return Some(packaged);
    }
    let project = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let dev = project.join("reports/guide.html");
    (exe.starts_with(project.join("target")) && dev.is_file()).then_some(dev)
}
fn manual(a: &mut Editor) {
    use windows_sys::{
        Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
        core::w,
    };
    let Some(path) = manual_path() else {
        a.notify("未找到使用文档.html，请完整解压软件包", true);
        return;
    };
    let file: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // Launch only our bundled, fixed-name local page with the default viewer.
    let opened = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            w!("open"),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    if opened <= 32 {
        a.notify("请用浏览器打开程序目录中的「使用文档.html」", true);
    }
}

fn image_box(ui: &Ui, id: TextureId, r: Rect) {
    egui::Image::new((id, r.size()))
        .corner_radius(12)
        .paint_at(ui, r)
}

pub(super) fn about(a: &mut Editor, ui: &mut Ui, area: Rect) {
    let c = palette();
    let center = area.center().x;
    let small = area.height() < 620.;
    let logo = if small { 100. } else { 112. };
    let space = if small { 19. } else { 30. };
    let code = (area.height() - logo - 2. * space - 143.).clamp(190., 322.);
    let height = logo + space * 2. + code + 49.;
    let top = area.center().y - height * 0.5 + 10.;
    let art = a
        .about_code
        .get_or_insert_with(|| {
            let source = image::load_from_memory(include_bytes!("../assets/support.png"))
                .expect("packaged support code")
                .to_rgba8();
            ui.ctx().load_texture(
                "support-code",
                ColorImage::from_rgba_unmultiplied(
                    [source.width() as _, source.height() as _],
                    source.as_raw(),
                ),
                TextureOptions::LINEAR,
            )
        })
        .id();
    if a.enlarge_code {
        let edge = (area.height() - 110.).min(area.width() - 90.).min(760.);
        let r = Rect::from_center_size(area.center(), Vec2::splat(edge));
        image_box(ui, art, r);
        if ui
            .interact(r, ui.id().with("shrink-code"), Sense::click())
            .on_hover_cursor(CursorIcon::ZoomOut)
            .clicked()
            || btn(
                ui,
                rect(center - 57., r.bottom() + 9., 114., 36.),
                "close-code",
                "",
                "返回",
                Kind::Plain,
            )
            .clicked()
        {
            a.enlarge_code = false;
        }
        return;
    }
    let w = logo + 24. + 275.;
    let x = center - w / 2.;
    image_box(ui, a.brand.id(), rect(x, top, logo, logo));
    let t = x + logo + 24.;
    label(ui, pos2(t, top + 15.), LEFT, "变色龙", bold(26.), c.text);
    label(
        ui,
        pos2(t + 100., top + 17.),
        LEFT,
        format!("版本 {}    ·    Windows x64", env!("CARGO_PKG_VERSION")),
        reg(13.),
        c.muted,
    );
    label(
        ui,
        pos2(t, top + 43.),
        LEFT,
        "一款追求极致隐藏的变色龙阅读器",
        reg(13.5),
        c.label,
    );
    if btn(
        ui,
        rect(t, top + logo - 34., 116., 35.),
        "open-user-guide",
        "book",
        "使用文档",
        Kind::Tint,
    )
    .clicked()
    {
        manual(a);
    }
    let url = "https://github.com/freeok/so-novel";
    if btn(
        ui,
        rect(t + 125., top + logo - 34., 152., 35.),
        "source-credits",
        "",
        "致谢  So Novel  ↗",
        Kind::Plain,
    )
    .on_hover_text(url)
    .clicked()
    {
        ui.ctx().open_url(OpenUrl::new_tab(url));
    }
    let mid = top + logo + space;
    rule(ui, center - 191., mid, 382.);
    label(
        ui,
        pos2(center, mid + space + 12.),
        MID,
        "请我喝咖啡",
        bold(18.),
        c.text,
    );
    let r = rect(center - code * 0.5, mid + space + 49., code, code);
    image_box(ui, art, r);
    let hit = ui
        .interact(r, ui.id().with("support-code"), Sense::click())
        .on_hover_cursor(CursorIcon::ZoomIn)
        .on_hover_text("放大赞赏码");
    focus_ring(ui, &hit);
    if hit.clicked() {
        a.enlarge_code = true;
    }
}
