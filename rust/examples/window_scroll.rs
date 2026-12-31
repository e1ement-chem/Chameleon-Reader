//! Opt-in foreground check. Only accepts the self-authored window created
//! by tools/window_scroll.py. No global input or stored desktop images.
use anyhow::{Context, Result, ensure};
use chameleon::{
    desktop::{self, Anchor, Presentation, ReaderWindow},
    model::Rect,
};
use std::{
    sync::Arc,
    thread::sleep,
    time::{Duration, Instant},
};
use windows_sys::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};

fn main() -> Result<()> {
    desktop::dpi_aware();
    let host = std::env::args()
        .nth(1)
        .context("run tools/window_scroll.py")?
        .parse::<usize>()? as HWND;
    let mut name = [0; 80];
    let n = unsafe { GetClassNameW(host, name.as_mut_ptr(), 80) };
    ensure!(String::from_utf16_lossy(&name[..n as usize]) == "Chameleon.ScrollProbe63");
    let active = || desktop::privacy::input_desktop() && unsafe { GetForegroundWindow() } == host;
    ensure!(active(), "test window inactive");
    let mut win = Default::default();
    ensure!(unsafe { GetWindowRect(host, &mut win) } != 0);
    let r = Rect::new(win.left + 115, win.top + 148, 514, 186);
    let owner = Anchor::at(r).context("no host")?;
    ensure!(owner.unobscured(r) && owner.point(r, true) == Some((r.x, r.y)) && active());
    // Compare to the known artwork in memory before using any pixel data.
    let source =
        Arc::new(image::load_from_memory(include_bytes!("../assets/example.png"))?.into_rgb8());
    ensure!(
        &desktop::capture(r)? == source.as_ref(),
        "host graphics differ"
    );
    let mut rgb = (*source).clone();
    for p in rgb.pixels_mut() {
        if p[0] < 128 {
            p.0 = [8, 127, 113]
        }
    }
    let view = ReaderWindow::new(|| {})?;
    let protected = std::env::args().nth(2).as_deref() != Some("plain");
    desktop::privacy::configure(0, protected);
    view.present(
        rgb,
        r,
        Some(owner),
        Some(source),
        Some(Presentation::default()),
    )?;
    let mut samples = Vec::new();
    for (i, (dx, dy)) in [
        (0, 0),
        (0, -64),
        (0, -128),
        (0, -182),
        (0, -64),
        (0, 0),
        (64, 0),
        (-75, 0),
        (0, 0),
        (0, -64),
        (0, 0),
    ]
    .into_iter()
    .enumerate()
    {
        ensure!(active(), "test window lost focus");
        let start = Instant::now();
        if i > 0 {
            let msg = if (6..=8).contains(&i) {
                WM_MOUSEHWHEEL
            } else {
                WM_MOUSEWHEEL
            };
            ensure!(
                unsafe {
                    PostMessageW(
                        host,
                        msg,
                        ((if [4, 5, 7, 10].contains(&i) {
                            120i16
                        } else {
                            -120i16
                        }) as u16 as usize)
                            << 16,
                        i as isize,
                    )
                } != 0
            );
        }
        let want = r.shifted(dx, dy);
        let mut hits = 0;
        loop {
            sleep(Duration::from_millis(12));
            ensure!(active(), "test window lost focus");
            let mut pos = Default::default();
            let mut pid = 0;
            let visible = unsafe {
                let layer = FindWindowW(
                    windows_sys::core::w!("STATIC"),
                    windows_sys::core::w!("变色龙 · 原位覆盖"),
                );
                GetWindowThreadProcessId(layer, &mut pid);
                pid == std::process::id()
                    && IsWindowVisible(layer) != 0
                    && GetWindowRect(layer, &mut pos) != 0
            };
            if visible
                && (pos.left, pos.top) == (want.x, want.y)
                && view.partially_visible() == (i == 3)
            {
                hits += 1;
            } else {
                hits = 0;
            }
            if hits >= 5 {
                break;
            }
            ensure!(
                start.elapsed() < Duration::from_secs(3),
                "step {i} failed, position {:?}, monitor unavailable {}, affinity {:?}, error {:?}",
                view.tracked_region(),
                desktop::motion_unavailable(),
                desktop::privacy::state(),
                view.error()
            );
        }
        samples.push(serde_json::json!({"dx":dx,"dy":dy,"ms":start.elapsed().as_millis(),"partial":view.partially_visible()}));
        if i == 0 {
            sleep(Duration::from_millis(160));
        }
    }
    println!(
        "{}",
        serde_json::json!({"ok":true,"protected":protected,"steps":samples,"affinity":format!("{:?}",desktop::privacy::state())})
    );
    Ok(())
}
