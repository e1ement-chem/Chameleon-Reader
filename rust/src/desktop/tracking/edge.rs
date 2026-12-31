//! Private Edge page reattachment tests.
use super::*;
use crate::desktop::{pid, tracking::private, window_rect};
use serde_json::json;
use std::{fs, path::Path, sync::atomic::Ordering};
use windows_sys::{
    Win32::{
        Foundation::RECT,
        Graphics::Gdi::{GetWindowRgnBox, SIMPLEREGION},
    },
    core::w,
};

#[test]
#[ignore = "requires the dedicated local document started by tools/reattach_edge.py"]
fn isolated_edge_reattach() -> anyhow::Result<()> {
    super::tracking_native::run(true)
}

#[derive(serde::Deserialize)]
struct Observation {
    kind: String,
    expected: Rect,
    // Visible intersection measured independently by the browser.
    idle: Option<Rect>,
}

fn wait_until(reason: &str, timeout: Duration, mut ready: impl FnMut() -> bool) -> Result<()> {
    let start = Instant::now();
    while !ready() {
        ensure!(start.elapsed() < timeout, "timeout: {reason}");
        thread::sleep(Duration::from_millis(9));
    }
    Ok(())
}

#[test]
#[ignore = "tools/reattach_edge.py --automatic, isolated local Edge renderer"]
fn isolated_edge_autofollow() -> Result<()> {
    crate::desktop::dpi_aware();
    let plan = private::load()?;
    ensure!(!crate::desktop::privacy::input_desktop());
    ensure!(plan.hosts.len() == 1 && plan.hosts[0].edge && plan.steps >= 6);
    motion::PRIVATE.store(true, Ordering::Release);
    let base = plan.origin;
    let owner = Anchor::at(base).context("private Edge owner")?;
    ensure!(private::is_fixture(owner));
    let mask = Arc::new(private::crop(owner, base)?.crop(Rect::new(0, 0, base.w, base.h))?);
    let mut frame = (*mask).clone();
    let mut strokes = 0;
    for p in frame.pixels_mut() {
        if p.0.iter().all(|&c| c < 150) {
            p.0 = [29, 120, 95];
            strokes += 1;
        }
    }
    ensure!(
        strokes > 200 && strokes < base.area() / 2,
        "empty Edge render ({strokes} ink pixels)"
    );
    let (tx, rx) = mpsc::channel();
    let view = ReaderWindow::with_tools(
        Vec::new(),
        false,
        false,
        || {},
        move |a| {
            let _ = tx.send(a);
        },
        |_| {},
    )?;
    // Supply a fixed original target even after a scroll. An ordinary page
    // refresh must keep the location learned by the native reader thread.
    let show = || {
        view.present(
            frame.clone(),
            base,
            Some(owner),
            Some(mask.clone()),
            Some(Presentation {
                reading: Reading {
                    watch_region: true,
                    wheel: false,
                    ..Default::default()
                },
                ..Default::default()
            }),
        )
    };
    show()?;
    let overlay = unsafe { FindWindowW(w!("STATIC"), w!("变色龙 · 原位覆盖")) };
    ensure!(!overlay.is_null() && pid(overlay) == std::process::id());
    let visible = || unsafe { IsWindowVisible(overlay) != 0 };
    wait_until("initial reading", Duration::from_secs(2), || {
        visible() && window_rect(overlay) == Some(base)
    })?;
    fs::write("ready", b"")?;
    let mut rows = Vec::new();
    let mut hidden = 0;
    let mut partial = 0;
    let mut complete = 0;
    for i in 0..plan.steps {
        let name = format!("{i}.json");
        wait_until(&name, Duration::from_secs(8), || Path::new(&name).is_file())?;
        let step: Observation = serde_json::from_slice(&fs::read(&name)?)?;
        let start = Instant::now();
        let full = step.expected;
        ensure!(
            window_rect(owner.hwnd as _) == Some(owner.original),
            "host moved"
        );
        // The DOM rectangle is exclusively an assertion oracle. No scroll
        // coordinates, refresh or reattach action go to the detector.
        let matches = || {
            let Some(crop) = step.idle else {
                return !visible() && view.position_lost();
            };
            if !visible() || view.position_lost() || window_rect(overlay) != Some(full) {
                return false;
            }
            if i > 0
                && !view
                    .attachment()
                    .is_some_and(|(r, a)| r == full && a.same_owner(&owner))
            {
                return false;
            }
            if crop == full {
                return !view.partially_visible() && !view.refresh_blocked();
            }
            let mut r = RECT::default();
            let kind = unsafe { GetWindowRgnBox(overlay, &mut r) };
            let actual = Rect::new(
                r.left + full.x,
                r.top + full.y,
                r.right - r.left,
                r.bottom - r.top,
            );
            view.partially_visible() && kind == SIMPLEREGION && actual == crop
        };
        wait_until(&step.kind, Duration::from_millis(1750), matches).with_context(|| {
            format!("step {i}: wanted {full:?}, clip {:?}, found {:?}, visible={}, attachment={:?}, reads={}, error={:?}",
                    step.idle, window_rect(overlay), visible(), view.attachment(),
                    private::READS.load(Ordering::Acquire), view.error())
        })?;
        let wait = start.elapsed().as_millis();
        match step.idle {
            None => hidden += 1,
            Some(crop) => {
                if crop == full {
                    complete += 1
                } else {
                    partial += 1
                }
                show()?;
            }
        }
        thread::sleep(Duration::from_millis(if step.idle.is_none() {
            310
        } else {
            95
        }));
        ensure!(matches(), "lost location after step {i}");
        ensure!(rx.try_recv().is_err() && view.error().is_none());
        rows.push(json!({
            "step":i, "case":step.kind, "dx":full.x-base.x, "dy":full.y-base.y,
            "visible":step.idle, "dom_notice_to_verified_ms":wait,
        }));
        fs::write(format!("{i}.ok"), b"")?;
    }
    ensure!(hidden > 0 && partial > 0 && complete >= 4);
    ensure!(private::REQUESTS.load(Ordering::Acquire) == 0);
    view.hide();
    fs::write(
        "result.json",
        json!({
            "ok":true, "version":env!("CARGO_PKG_VERSION"),
            "observations":rows, "complete":complete, "partial":partial, "offscreen":hidden,
            "automatic":true, "manual_searches":0, "host_stationary":true,
            "continuous_refresh_preserved":true, "ink_pixels":strokes,
            "fixture_prints":private::PAINTS.load(Ordering::Acquire),
            "fixture_reads":private::READS.load(Ordering::Acquire),
        })
        .to_string(),
    )?;
    Ok(())
}
