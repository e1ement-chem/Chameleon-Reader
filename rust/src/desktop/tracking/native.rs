//! Private Win32 reattachment and clipping tests.
use super::*;
use crate::desktop::{pid, tracking::private, window_rect};
use serde_json::json;
use std::{fs, sync::atomic::Ordering};
use windows_sys::{Win32::Foundation::HWND, core::w};

#[path = "feedback.rs"]
mod feedback;

#[derive(serde::Deserialize)]
struct Step {
    kind: String,
    case: Option<String>,
    expected: Option<Rect>,
    host: usize,
    idle: Option<Rect>,
}

fn own_overlay() -> Result<HWND> {
    let hwnd = unsafe { FindWindowW(w!("STATIC"), w!("变色龙 · 原位覆盖")) };
    ensure!(!hwnd.is_null() && pid(hwnd) == std::process::id());
    Ok(hwnd)
}

fn wait_file(name: &str) -> Result<Step> {
    let start = Instant::now();
    while !std::path::Path::new(name).is_file() {
        ensure!(
            start.elapsed() < Duration::from_secs(12),
            "waiting for {name}"
        );
        thread::sleep(Duration::from_millis(8));
    }
    Ok(serde_json::from_slice(&fs::read(name)?)?)
}

#[test]
#[ignore = "requires dedicated private test desktop"]
fn isolated_reattach() -> Result<()> {
    run(false)
}
pub(super) fn run(edge: bool) -> Result<()> {
    crate::desktop::dpi_aware();
    let plan = private::load()?;
    ensure!(!plan.hosts.is_empty() && plan.hosts.iter().all(|host| host.edge == edge));
    let base = plan.origin;
    let initial = Anchor::at(base).context("initial synthetic host")?;
    ensure!(private::is_fixture(initial));
    let mut mask = Arc::new(private::crop(initial, base)?.crop(Rect::new(0, 0, base.w, base.h))?);
    let (cmd, actions) = mpsc::channel();
    let view = ReaderWindow::with_tools(
        Vec::new(),
        false,
        true,
        || {},
        move |a| {
            let _ = cmd.send(a);
        },
        |_| {},
    )?;
    // Intentionally start without an owner to cover workbench and fixed
    // screen entries as well as a subsequent cross-application rebind.
    let show = |mask: &Arc<RgbImage>, region, anchor| {
        // Synthesize the layout worker's output *from this frame*. No OCR
        // runs in this harness. Test the two-phase window handoff itself.
        let mut replacement = (**mask).clone();
        let mut ink = 0;
        for p in replacement.pixels_mut() {
            if p[0] < 130 && p[1] < 130 && p[2] < 130 {
                p.0 = [54, 146, 129];
                ink += 1;
            }
        }
        ensure!(ink > 40);
        view.present(
            replacement,
            region,
            anchor,
            Some(mask.clone()),
            Some(Presentation::default()),
        )
    };
    if !edge {
        // Exercise the workbench launch state before testing the unbound
        // full-desktop path below. Only this synthetic host may be restored.
        let host = initial.hwnd as HWND;
        ensure!(private::is_fixture(initial) && !crate::desktop::privacy::input_desktop());
        ensure!(unsafe { ShowWindowAsync(host, SW_SHOWMINNOACTIVE) } != 0);
        let deadline = Instant::now();
        while unsafe { IsIconic(host) } == 0 {
            ensure!(
                deadline.elapsed() < Duration::from_secs(2),
                "synthetic host was not minimized"
            );
            thread::sleep(Duration::from_millis(8));
        }
        initial.activate_for_reading();
        let deadline = Instant::now();
        while unsafe { IsIconic(host) } != 0 || initial.point(base, false).is_none() {
            ensure!(
                deadline.elapsed() < Duration::from_secs(2),
                "target did not restore"
            );
            thread::sleep(Duration::from_millis(8));
        }
        let paused_mask = Arc::new((*mask).clone());
        view.present(
            (*paused_mask).clone(),
            base,
            Some(initial),
            Some(paused_mask.clone()),
            Some(Presentation {
                paused: true,
                ..Default::default()
            }),
        )?;
        let paused = own_overlay()?;
        ensure!(unsafe { IsWindowVisible(paused) } == 0);
        view.reattach()?;
        ensure!(actions.recv_timeout(Duration::from_secs(6))? == Action::ReattachDone);
        let (region, owner) = view
            .take_reattach()
            .context("no workbench result")?
            .map_err(|e| anyhow::anyhow!("workbench reattachment failed: {e}"))?;
        ensure!(
            region == base && owner.same_owner(&initial) && view.take_reattach_image().is_none()
        );
        // As in Live::action(ReattachDone), only unpause after confirmation.
        show(&paused_mask, region, Some(owner))?;
        ensure!(unsafe { IsWindowVisible(paused) } != 0 && window_rect(paused) == Some(base));
    }
    show(&mask, base, None)?;
    let overlay = own_overlay()?;
    ensure!(unsafe { IsWindowVisible(overlay) } != 0 && window_rect(overlay) == Some(base));
    fs::write("ready", b"")?;
    let mut rows = Vec::new();
    let mut idle_samples = 0;
    let mut hidden_previous = 0;
    let mut old = None::<(Rect, isize)>;
    let mut success = 0;
    let mut refusals = 0;
    let mut boss_us = 0;
    let mut layouts = 0;
    let mut pending_aborted = 0;
    let counters = || {
        [
            &private::REQUESTS,
            &private::READS,
            &private::SHOWS,
            &private::HIDES,
        ]
        .map(|v| v.load(Ordering::Acquire))
    };
    let mut idle_time = Duration::ZERO;
    for i in 0..plan.steps {
        let step = wait_file(&format!("{i}.json"))?;
        let before = counters();
        if let Some(still) = step.idle {
            // Allow a pure window translation to be processed. Scrolling
            // alone must neither launch a search nor toggle visibility.
            let idle_start = Instant::now();
            thread::sleep(Duration::from_millis(65));
            let previous_visible = !view.position_lost();
            let moving = !edge && i == 1;
            if moving {
                fs::write("moving.ready", b"")?;
            }
            let mut n = 0;
            while n < if !edge && i == 0 { 220 } else { 14 }
                || (moving && !std::path::Path::new("moving.done").exists())
            {
                ensure!(
                    idle_start.elapsed() < Duration::from_secs(14),
                    "motion timeout"
                );
                ensure!(
                    (unsafe { IsWindowVisible(overlay) } != 0) == previous_visible,
                    "unexpected visibility change before action {i}"
                );
                ensure!(
                    window_rect(overlay) == Some(still),
                    "automatic movement before {i}: {:?} != {still:?}",
                    window_rect(overlay)
                );
                ensure!(
                    counters() == before,
                    "sampling or visibility change during idle"
                );
                idle_samples += 1;
                n += 1;
                thread::sleep(Duration::from_millis(9));
            }
            idle_time += idle_start.elapsed();
        }
        let start = Instant::now();
        if step.kind == "cancel" {
            private::HOLD.store(true, Ordering::Release);
        }
        view.reattach()?;
        if step.kind == "cancel" {
            let began = Instant::now();
            view.set_boss(true)?;
            boss_us = began.elapsed().as_micros();
            ensure!(
                unsafe { IsWindowVisible(overlay) } == 0,
                "boss key failed to hide"
            );
        }
        ensure!(actions.recv_timeout(Duration::from_secs(6))? == Action::ReattachDone);
        let result = view.take_reattach().context("result lost")?;
        let us = start.elapsed().as_micros();
        let verdict = 'verdict: {
            match result {
                Ok((r, a)) => {
                    ensure!(
                        Some(r) == step.expected,
                        "unexpected match {r:?} at step {i}"
                    );
                    ensure!(
                        a.hwnd == plan.hosts[step.host].hwnd,
                        "step {i} chose the wrong host"
                    );
                    if let Some(image) = view.take_reattach_image() {
                        ensure!(step.kind != "match", "expected exact image at {i}");
                        ensure!(view.take_reattach_image().is_none() && *mask != image);
                        let image = Arc::new(image);
                        let unseen = || {
                            (unsafe { IsWindowVisible(overlay) } == 0)
                                && view.position_lost()
                                && view.tracked_region().is_none()
                                && view.attachment().map(|(r, a)| (r, a.hwnd)) == old
                        };
                        ensure!(unseen(), "old mask visible while waiting for layout at {i}");
                        // A late page from the previous document must not leak.
                        show(&mask, base, None)?;
                        ensure!(unseen(), "stale frame shown at {i}");
                        let verified = || crate::desktop::confirm_reattach(r, a, &image);
                        ensure!(verified(), "second check failed at {i}");
                        ensure!(!crate::desktop::confirm_reattach(
                            r.shifted(1, 0),
                            a,
                            &image
                        ));
                        if step.kind == "change_again" || step.kind == "occlude_late" {
                            fs::write(format!("{i}.waiting"), b"")?;
                            let _ = wait_file(&format!("{i}.changed.json"))?;
                            ensure!(!verified(), "second mutation accepted at {i}");
                        }
                        if step.kind == "changed" {
                            show(&image, r, Some(a))?;
                            mask = image;
                            layouts += 1;
                        } else {
                            if step.kind == "boss_pending" {
                                view.set_boss(true)?;
                                view.set_boss(false)?;
                            } else if step.kind == "bad_frame" {
                                ensure!(
                                    view.present(
                                        RgbImage::new(1, 1),
                                        r,
                                        Some(a),
                                        Some(image.clone()),
                                        None
                                    )
                                    .is_err()
                                );
                            } else {
                                view.cancel_reattach()?;
                            }
                            ensure!(
                                show(&image, r, Some(a)).is_err(),
                                "late layout accepted at {i}"
                            );
                            ensure!(unseen(), "stale frame on cancellation at {i}");
                            pending_aborted += 1;
                            break 'verdict "layout_aborted";
                        }
                    } else {
                        ensure!(step.kind == "match", "missing updates for {}", step.kind);
                    }
                    ensure!(
                        window_rect(overlay) == Some(r) && unsafe { IsWindowVisible(overlay) } != 0,
                        "overlay misplaced"
                    );
                    ensure!(
                        !view.position_lost()
                            && !view.refresh_blocked()
                            && view.tracked_region() == Some(r)
                    );
                    old = Some((r, a.hwnd));
                    success += 1;
                    show(&mask, base, None)?;
                    ensure!(
                        window_rect(overlay) == Some(r),
                        "a stale page update undid the new binding"
                    );
                    "matched"
                }
                Err(reason) => {
                    ensure!(step.expected.is_none(), "step {i} failed: {reason}");
                    if step.kind == "duplicate" {
                        ensure!(reason.contains("多个"), "wrong refusal: {reason}");
                    }
                    if step.kind != "cancel" {
                        ensure!(
                            unsafe { IsWindowVisible(overlay) } == 0 && view.position_lost(),
                            "showing a stale position at {i}"
                        );
                        hidden_previous += 1;
                    }
                    if step.kind == "cancel" {
                        ensure!(reason.contains("取消"));
                        private::HOLD.store(false, Ordering::Release);
                        view.set_boss(false)?;
                    }
                    refusals += 1;
                    "refused"
                }
            }
        };
        ensure!(
            view.attachment().map(|(r, a)| (r, a.hwnd)) == old,
            "binding changed on refusal"
        );
        ensure!(view.take_reattach().is_none());
        rows.push(json!({"step":i,"case":step.case.unwrap_or(step.kind),"outcome":verdict,"elapsed_us":us}));
        fs::write(format!("{i}.ok"), b"")?;
    }
    view.hide();
    ensure!(unsafe { IsWindow(overlay) } == 0);
    let result = json!({"ok":true,"version":env!("CARGO_PKG_VERSION"),
        "observed_idle_ticks":idle_samples,"idle_searches":0,"unexpected_hides":0,
        "idle_observation_us":idle_time.as_micros(),"idle_client_reads":0,"idle_show_transitions":0,"idle_hide_transitions":0,
        "manual_searches":private::REQUESTS.load(Ordering::Acquire),
        "workbench_minimized_host_to_reading": !edge,
        "fixture_prints":private::PAINTS.load(Ordering::Acquire),"boss_hide_us":boss_us,
        "matched":success,"refused":refusals,"observations":rows,
        "changed_layouts":layouts,"pending_aborted":pending_aborted,
        "verified_previous_restored":0,"stale_previous_hidden":hidden_previous,
        "layout_scope":"New mask hand-off, old overlay suppression and second content check. The replacement renderer is synthetic, OCR is tested separately."});
    fs::write("result.json", result.to_string())?;
    Ok(())
}
