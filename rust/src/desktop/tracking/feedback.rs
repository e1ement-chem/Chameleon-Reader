//! Real overlay HWNDs and posted messages on an inactive test desktop.
//! Pointer positions are in-process fixture coordinates, never system input.
use super::*;
use crate::{
    analysis,
    reader::{self, Mode, Reader},
    review,
};
use std::sync::mpsc::Receiver;

fn wait_for(why: &str, test: impl Fn() -> bool) -> Result<()> {
    let start = Instant::now();
    while !test() {
        ensure!(
            start.elapsed() < Duration::from_millis(1450),
            "timed out: {why}"
        );
        thread::sleep(Duration::from_millis(8));
    }
    Ok(())
}
fn is_visible(h: HWND) -> bool {
    !h.is_null() && pid(h) == std::process::id() && unsafe { IsWindowVisible(h) != 0 }
}
fn popup(hint: bool) -> HWND {
    let title = if hint {
        w!("变色龙 · 操作提示")
    } else {
        w!("变色龙 · 阅读工具栏")
    };
    unsafe { FindWindowW(w!("Chameleon.Rust.ReaderTools"), title) }
}
const AWAY: (i32, i32) = (-30000, -30000);
fn pointer(p: (i32, i32)) {
    *private::POINTER.lock().unwrap() = p;
}
fn open(enabled: bool) -> Result<(ReaderWindow, Receiver<Action>)> {
    let (tx, rx) = mpsc::channel();
    let view = ReaderWindow::with_tools(
        Vec::new(),
        true,
        enabled,
        || {},
        move |a| {
            let _ = tx.send(a);
        },
        |_| {},
    )?;
    Ok((view, rx))
}
fn display(
    view: &ReaderWindow,
    mask: &Arc<RgbImage>,
    r: Rect,
    owner: Option<Anchor>,
    paused: bool,
) -> Result<()> {
    let mut rgb = (**mask).clone();
    for p in rgb.pixels_mut() {
        if p[0] < 110 {
            p.0 = [0, 103, 81];
        }
    }
    let mut state = Presentation {
        hover_only: Some(true),
        paused,
        ..Default::default()
    };
    state.reading.toolbar_on_hover = true;

    state.reading.hover_delay_ms = 40;
    view.present(rgb, r, owner, Some(mask.clone()), Some(state))
}
fn click(r: Rect, body: HWND, rx: &Receiver<Action>) -> Result<()> {
    pointer((r.center().0, r.y + r.h / 20));
    wait_for("hover enters body", || {
        is_visible(body) && is_visible(popup(false))
    })?;
    let strip = popup(false);
    let b = window_rect(strip).context("strip")?;
    // Reattach is followed by pin, settings, workbench and close. Probe
    // its painted centre across both orientations of the reading bar.
    let (x, y) = if b.w > b.h {
        (b.w * 64 / 100, b.h / 2)
    } else {
        (b.w / 2, b.h * 64 / 100)
    };
    pointer((b.x + x, b.y + y));
    thread::sleep(Duration::from_millis(130));
    ensure!(
        is_visible(body) && is_visible(strip),
        "moving to the toolbar hid the page"
    );
    ensure!(pid(strip) == std::process::id());
    let pt = ((y << 16) | (x & 0xffff)) as isize;
    unsafe {
        ensure!(SendMessageW(strip, WM_MOUSEACTIVATE, 0, 0) == MA_NOACTIVATE as isize);
        ensure!(PostMessageW(strip, WM_LBUTTONDOWN, 1, pt) != 0);
        ensure!(PostMessageW(strip, WM_LBUTTONUP, 0, pt) != 0);
    }
    ensure!(
        rx.recv_timeout(Duration::from_secs(2))? == Action::Reattach,
        "wrong toolbar command"
    );
    pointer(AWAY);
    Ok(())
}
fn no_locator(body: HWND) -> Result<()> {
    ensure!(
        !is_visible(popup(true)) && !is_visible(body) && !is_visible(popup(false)),
        "an unsolicited overlay remained visible outside the reading area"
    );
    Ok(())
}
fn next(view: &ReaderWindow, rx: &Receiver<Action>) -> Result<(Rect, Anchor)> {
    view.reattach()?;
    ensure!(rx.recv_timeout(Duration::from_secs(6))? == Action::ReattachDone);
    view.take_reattach()
        .context("result missing")?
        .map_err(anyhow::Error::msg)
}

#[test]
#[ignore = "requires the dedicated offline OCR fixture and a private desktop"]
fn isolated_ocr() -> Result<()> {
    crate::desktop::dpi_aware();
    let plan = private::load()?;
    ensure!(plan.steps == 2 && plan.hosts.len() == 1 && !plan.hosts[0].edge);
    pointer(AWAY);
    fs::write("ready", b"")?;
    let original = wait_file("0.json")?;
    let base = plan.origin;
    ensure!(original.kind == "original" && original.expected == Some(base));
    let initial = Anchor::at(base).context("initial client")?;
    ensure!(private::is_fixture(initial));
    let image = private::crop(initial, base)?.crop(Rect::new(0, 0, base.w, base.h))?;
    let mut ocr = analysis::open_ocr()?;
    let mut cache = analysis::RecognitionCache::default();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let initial_generation = crate::font_index::generation();
    let started = Instant::now();
    let mut old = cache.analyze(&mut ocr, image, true, &cancel, |_, _| {})?;
    review::inspect(&mut old);
    let initial_ms = started.elapsed().as_millis();
    ensure!(!old.lines.is_empty(), "no original rows");
    let chapter = concat!(
        "晨雾散开的时候，街角的书店刚刚开门。",
        "窗外有一棵高大的梧桐树，落叶铺满了石板路。",
        "旅人取出折起的地图，沿小河向镇外走去。",
    );
    let mut book = Reader::new(&chapter.repeat(48), true);
    book.seek(23);
    let reading = Reading {
        toolbar_on_hover: true,

        adaptive_text: true,
        hover_delay_ms: 40,
        ..Default::default()
    };
    let old_page = reading.page(&book, &old, 0);
    ensure!(old_page.start == 23 && old_page.count() > 0);
    let old_rgb = reader::render(&old, &old_page, Mode::Replace);
    let old_mask = Arc::new(old.source.clone());
    let old_state = Presentation {
        guard: Presentation::replacement_guard(&old, &old_page, Mode::Replace),
        hover_only: Some(true),
        reading,
        ..Default::default()
    };
    let (view, rx) = open(true)?;
    view.present(
        old_rgb.clone(),
        base,
        Some(initial),
        Some(old_mask.clone()),
        Some(old_state.clone()),
    )?;
    let body = own_overlay()?;
    click(base, body, &rx)?;
    fs::write("0.ok", b"")?;
    let changed = wait_file("1.json")?;
    let search = Instant::now();
    let (r, a) = next(&view, &rx)?;
    let search_ms = search.elapsed().as_millis();
    ensure!(
        changed.kind == "changed"
            && changed.expected == Some(r)
            && base != r
            && initial.same_owner(&a)
    );
    let source = view
        .take_reattach_image()
        .context("partial rewrite did not request layout")?;
    let changed_pixels = old
        .source
        .pixels()
        .zip(source.pixels())
        .filter(|(p, q)| p != q)
        .count();
    ensure!(changed_pixels > 100 && source != old_rgb && !is_visible(body) && view.position_lost());
    let before = private::SHOWS.load(Ordering::Relaxed);
    view.present(
        old_rgb,
        base,
        Some(initial),
        Some(old_mask),
        Some(old_state),
    )?;
    ensure!(
        !is_visible(body) && view.attachment().is_none(),
        "old frame became visible"
    );
    let layout = Instant::now();
    let changed_generation = crate::font_index::generation();
    let mut fresh = cache.analyze_relocation(&mut ocr, source, true, &cancel, &old)?;
    review::inspect(&mut fresh);
    let ocr_ms = layout.elapsed().as_millis();
    let differences = old
        .lines
        .iter()
        .zip(&fresh.lines)
        .filter(|(p, q)| p.text() != q.text())
        .count();
    ensure!(differences > 0, "updated OCR saw no changed text");
    let page = reading.page(&book, &fresh, 0);
    let adaptive_rows = page
        .rows
        .iter()
        .filter(|row| !row.keep && row.adaptive.is_some())
        .count();
    let start_text = |p: &reader::Page| {
        p.rows
            .iter()
            .filter(|row| !row.keep)
            .flat_map(|row| row.text.chars())
            .filter(|c| !c.is_whitespace())
            .take(8)
            .collect::<String>()
    };
    let head = start_text(&page);
    let expected: String = book.text[book.offset..]
        .iter()
        .copied()
        .filter(|c| !c.is_whitespace())
        .take(8)
        .collect();
    ensure!(
        book.offset == 23
            && page.start == old_page.start
            && head.chars().count() == 8
            && head == start_text(&old_page)
            && head == expected,
        "reader position changed during layout"
    );
    let rgb = reader::render(&fresh, &page, Mode::Replace);
    let guard = Presentation::replacement_guard(&fresh, &page, Mode::Replace)
        .context("no replaceable rows")?;
    let mask = Arc::new(fresh.source.clone());
    let mut dib = crate::desktop::Dib::compatible(null_mut(), r.w, r.h)?;
    dib.set_layer(&rgb, Some(&mask), Some(&guard), &[])?;
    let mut replacement = 0usize;
    let mut in_edit = 0usize;
    for (i, ((target, original), pixel)) in rgb
        .pixels()
        .zip(mask.pixels())
        .zip(dib.pixels())
        .enumerate()
    {
        if target != original && guard.as_raw()[i] != 0 {
            let [red, green, blue] = target.0;
            ensure!(
                *pixel == u32::from_le_bytes([blue, green, red, 255]),
                "stale source pixel in layer"
            );
            replacement += 1;
            if old.source.as_raw()[i * 3..i * 3 + 3] != original.0 {
                in_edit += 1;
            }
        }
    }
    ensure!(
        replacement > 100 && in_edit > 10,
        "changed pixels were skipped"
    );
    ensure!(
        crate::desktop::confirm_reattach(r, a, &mask),
        "fresh frame not confirmed"
    );
    ensure!(
        !crate::desktop::confirm_reattach(r, a, &old.source),
        "old frame wrongly confirmed"
    );
    let state = Presentation {
        guard: Some(guard),
        hover_only: Some(true),
        reading,
        ..Default::default()
    };
    view.present(rgb, r, Some(a), Some(mask), Some(state))?;
    let layout_ms = layout.elapsed().as_millis();
    ensure!(
        view.tracked_region() == Some(r)
            && view
                .attachment()
                .is_some_and(|(p, h)| p == r && h.same_owner(&a))
    );
    no_locator(body)?;
    ensure!(
        private::SHOWS.load(Ordering::Relaxed) == before,
        "reader shown before hover"
    );
    pointer(r.center());
    wait_for("hover after OCR", || {
        is_visible(body) && window_rect(body) == Some(r)
    })?;
    pointer(AWAY);
    wait_for("leave after OCR", || !is_visible(body))?;
    view.hide();
    ensure!(unsafe { IsWindow(body) } == 0);
    // Inspect the pre-fit candidate geometry outside the timed handoff.
    let (detected, _, _) = crate::vision::locate(&fresh.source, &mut ocr)?;
    let mut failures = std::collections::BTreeMap::<&str, usize>::new();
    for l in &detected {
        let reason = if let Some(p) = old.lines.iter().find(|p| p.ink == l.ink) {
            let crop = l.ink.pad(5, 5).intersect(Rect::image(&fresh.source));
            if !((crop.y..crop.bottom()).all(|y| {
                (crop.x..crop.right()).all(|x| {
                    let pos = (x as u32, y as u32);
                    old.source[pos] == fresh.source[pos]
                })
            })) {
                "changed_pixels"
            } else if p.zone.intersect(l.ink.pad(4, 4)) != l.zone.intersect(l.ink.pad(4, 4)) {
                "zone"
            } else if p.bg != l.bg {
                "background"
            } else if p.erase != l.erase {
                "erase"
            } else if p.fill != l.fill {
                "fill"
            } else if !p.icons.is_empty() || !p.underlines.is_empty() {
                "decoration"
            } else if p.manual
                || p.text().is_empty()
                || p.fit.positions.len() != p.text().chars().count()
            {
                "positions"
            } else {
                "byte_identical"
            }
        } else {
            "ink_bounds"
        };
        *failures.entry(reason).or_default() += 1;
    }
    fs::write("result.json",json!({
        "ok":true,"version":env!("CARGO_PKG_VERSION"),"deep":true,"adaptive":reading.adaptive_text,
        "initial_ocr_ms":initial_ms,"search_ms":search_ms,"changed_ocr_ms":ocr_ms,"layout_and_present_ms":layout_ms,
        "initial_lines":old.lines.len(),"new_lines":fresh.lines.len(),"reused_lines":cache.reused,
        "font_generation_at_first_analysis":initial_generation,
        "font_generation_at_reattachment":changed_generation,
        "initial_fit_at_least_99":old.lines.iter().filter(|l|l.fit.exact>=0.99).count(),
        "initial_ocr_at_least_90":old.lines.iter().filter(|l|l.reading.score>=0.90).count(),
        "initial_review_enabled":old.lines.iter().filter(|l|l.tune.enabled).count(),
        "adaptive_rows":adaptive_rows,
        "relocation_candidate_check":failures,
        "ocr_lines_with_changed_text":differences,"changed_source_pixels":changed_pixels,
        "old_offset":old_page.start,"new_offset":page.start,"first_eight_characters_equal":true,
        "visible_characters":page.count(),"replaced_pixels_checked":replacement,"edited_region_pixels_checked":in_edit,
        "verified_new_mask":true,"old_mask_rejected":true,"stale_frame_never_shown":true,
        "hover_entry_visible":true,"hover_exit_hidden":true,"toolbar_command":true,
        "scope_ocr":"Real offline PP-OCR, deep analysis, automatic review, adaptive reading, guard, DIB and native overlay. Synthetic book and host. The runner drives the API sequence directly, without the workbench event dispatcher."
    }).to_string())?;
    fs::write("1.ok", b"")?;
    Ok(())
}

#[test]
#[ignore = "requires the isolated hover and timeout fixture"]
fn isolated_feedback() -> Result<()> {
    crate::desktop::dpi_aware();
    let plan = private::load()?;
    ensure!(plan.hosts.len() == 1 && !plan.hosts[0].edge);
    let base = plan.origin;
    let initial = Anchor::at(base).context("initial synthetic client")?;
    ensure!(private::is_fixture(initial));
    let mut mask = Arc::new(private::crop(initial, base)?.crop(Rect::new(0, 0, base.w, base.h))?);
    let (view, rx) = open(true)?;
    pointer(AWAY);
    display(&view, &mask, base, None, true)?;
    let body = own_overlay()?;
    ensure!(!is_visible(body));
    fs::write("ready", b"")?;
    let mut measured = Vec::new();
    let mut previous = base;
    for i in 0..plan.steps {
        let step = wait_file(&format!("{i}.json"))?;
        if step.kind == "toolbar" {
            click(previous, body, &rx)?;
        }
        let started = Instant::now();
        let (r, a) = next(&view, &rx).with_context(|| format!("search {}", step.kind))?;
        ensure!(
            Some(r) == step.expected && private::is_fixture(a),
            "wrong target for {}",
            step.kind
        );
        let locate = started.elapsed().as_millis();
        let mut observed = 0;
        let mut applied = true;
        if let Some(updated) = view.take_reattach_image() {
            ensure!(
                matches!(step.kind.as_str(), "layout" | "timeout" | "recover"),
                "unnecessary OCR for {}",
                step.kind
            );
            let fresh = Arc::new(updated);
            let begin = Instant::now();
            no_locator(body)?;
            thread::sleep(Duration::from_millis(680));
            no_locator(body)?;
            observed = begin.elapsed().as_millis();
            ensure!(
                crate::desktop::confirm_reattach(r, a, &fresh),
                "target changed before verification"
            );
            if step.kind == "timeout" {
                ensure!(rx.recv_timeout(Duration::from_secs(70))? == Action::ReattachDone);
                let message = view
                    .take_reattach()
                    .context("timeout result missing")?
                    .unwrap_err();
                observed = begin.elapsed().as_millis();
                ensure!(message.contains("超时") && (64500..70000).contains(&observed));
                ensure!(view.attachment().is_some_and(|(old, _)| old == previous));
                ensure!(
                    display(&view, &fresh, r, Some(a), false).is_err(),
                    "expired bitmap accepted"
                );
                ensure!(!is_visible(body));
                applied = false;
            } else {
                display(&view, &fresh, r, Some(a), false)?;
                mask = fresh;
            }
        } else {
            ensure!(!matches!(
                step.kind.as_str(),
                "layout" | "timeout" | "recover"
            ));
            if step.kind == "workbench" {
                display(&view, &mask, r, Some(a), false)?;
            }
        }
        if applied {
            previous = r;
            ensure!(view.tracked_region() == Some(r));
            no_locator(body)?;
            if step.kind == "workbench" {
                thread::sleep(Duration::from_millis(650));
                no_locator(body)?;
            }
            if step.kind == "toolbar" {
                view.set_boss(true)?;
                ensure!(!is_visible(body) && !is_visible(popup(true)) && !is_visible(popup(false)));
                view.set_boss(false)?;
                ensure!(!is_visible(body));
            }
            if step.kind == "layout" {
                pointer(r.center());
                wait_for("reading after new layout", || {
                    is_visible(body) && !is_visible(popup(true))
                })?;
                pointer(AWAY);
                wait_for("hover exit", || !is_visible(body))?;
            }
        }
        measured.push(json!({"case":step.kind,"search_ms":locate,"notice_or_timeout_ms":observed,"applied":applied}));
        fs::write(format!("{i}.ok"), b"")?;
    }
    view.hide();
    ensure!(unsafe { IsWindow(body) } == 0);
    let no_session = next(&view, &rx).unwrap_err().to_string();
    ensure!(no_session.contains("关闭"));
    drop(view);
    let (plain, rx) = open(false)?;
    display(&plain, &mask, previous, None, true)?;
    let (r, a) = next(&plain, &rx)?;
    ensure!(r == previous && plain.take_reattach_image().is_none());
    display(&plain, &mask, r, Some(a), false)?;
    no_locator(own_overlay()?)?;
    plain.hide();
    fs::write("result.json",json!({
        "ok":true,"version":env!("CARGO_PKG_VERSION"),"checks":measured,
        "hover_only":true,"real_button_command":true,"body_hidden_outside":true,
        "locator_absent":true,"pending_hidden":true,"pending_recheck":true,
        "toolbar_disabled_no_locator":true,"boss_hides_reader":true,"no_session_error":true,
        "pointer_scope":"Private in-process coordinates and posted Win32 messages to the test toolbar only.",
        "layout_scope":"Uses the native reader with a synthetic replacement renderer. The slow test leaves a layout uncommitted until the real deadline."
    }).to_string())?;
    Ok(())
}

// Reproduce a short selection on a host with exclusion disabled. The
// private desktop supplies all pointer samples and renders every pixel.
fn pointer_stability(owner: Anchor, base: Rect, source: &RgbImage) -> Result<()> {
    use crate::desktop::privacy;
    use image::{GrayImage, Luma};
    ensure!(!privacy::input_desktop());
    let area = Rect::new(base.x, base.y, 626, 103);
    let mask = Arc::new(crate::pixels::crop(source, Rect::new(0, 0, area.w, area.h)));
    let mut cover = GrayImage::from_pixel(626, 103, Luma([128]));
    for (x, y, p) in cover.enumerate_pixels_mut() {
        if (480..606).contains(&x) && (12..91).contains(&y) {
            p[0] = 0;
        }
    }
    let guard = Arc::new(cover);
    privacy::configure(0, false);
    let (view, rx) = open(true)?;
    let show = |i: u32, hover| {
        let page = RgbImage::from_fn(626, 103, |x, y| mask[((x + i * 13) % 626, y)]);
        view.present(
            page,
            area,
            Some(owner),
            Some(mask.clone()),
            Some(Presentation {
                reading: Reading {
                    wheel: true,
                    toolbar_on_hover: true,
                    ..Default::default()
                },
                hover_only: Some(hover),
                guard: Some(guard.clone()),
                ..Default::default()
            }),
        )
    };
    pointer(AWAY);
    show(1, false)?;
    let body = own_overlay()?;
    wait_for("visible with cursor outside", || is_visible(body))?;
    let counter = private::HIDES.load(Ordering::Acquire);
    for i in 0..36 {
        pointer(match i % 6 {
            0 => (area.x + 11, area.y + 1),
            1 => area.center(),
            2 => (area.x + 3, area.bottom() - 1),
            3 => (area.right() - 1, area.bottom() - 1),
            4 => (area.x - 1, area.bottom() + 1),
            _ => AWAY,
        });
        if i % 3 == 0 {
            show(i + 2, false)?
        }
        thread::sleep(Duration::from_millis(24));
        ensure!(
            is_visible(body) && !view.position_lost(),
            "pointer step {i}"
        );
    }
    let initial = private::READS.load(Ordering::Acquire);
    fs::write("0.waiting", b"")?;
    wait_file("0.changed.json")?;
    wait_for("follow drag and return", || {
        window_rect(body) == Some(area) && is_visible(body)
    })?;
    thread::sleep(Duration::from_millis(260));
    ensure!(initial + 3 <= private::READS.load(Ordering::Acquire));
    ensure!(
        private::HIDES.load(Ordering::Acquire) == counter
            && is_visible(body)
            && !view.position_lost()
            && rx.try_recv().is_err(),
        "ordinary pointer movement, page flip, changing badge or same-client drag hid the text"
    );
    // Deliberate hover-only is distinct from ordinary reading.
    pointer(AWAY);
    show(18, true)?;
    wait_for("explicit hover hides", || !is_visible(body))?;
    pointer(area.center());
    wait_for("explicit hover shows", || is_visible(body))?;
    pointer(AWAY);
    wait_for("explicit hover leaves", || !is_visible(body))?;
    show(19, false)?;
    wait_for("ordinary mode restored", || is_visible(body))?;
    view.hide();
    drop(view);
    // Drive the private native session synchronously as well so we can
    // assert strip visibility on *every* tick across the hover gap, not
    // only after the new asynchronous check has completed.
    let mut session = Session::new(area, Some(owner), true, true)?;
    session.mask = Some(mask.clone());
    session.configure(&mut Presentation {
        hover_only: Some(true),
        reading: Reading {
            toolbar_on_hover: true,
            wheel: false,
            ..Default::default()
        },
        ..Default::default()
    })?;
    let page = RgbImage::from_fn(626, 103, |x, y| mask[((x + 103) % 626, y)]);
    session.frame(&page, area, Some(owner), Some(&mask), &[])?;
    let enter = (area.x + 10, area.y + 1);
    let before = Instant::now();
    while !session.view.visible {
        ensure!(before.elapsed() < Duration::from_secs(2), "hover reentry");
        session.tick_at(Some(enter))?;
        thread::sleep(Duration::from_millis(13));
    }
    let strip = popup(false);
    ensure!(is_visible(strip));
    let over = window_rect(strip).context("hover toolbar")?.center();
    ensure!(!area.contains(over.0, over.1));
    for loc in [over, over, enter, over, enter] {
        session.tick_at(Some(loc))?;
        ensure!(
            session.view.visible && is_visible(strip),
            "hover transition hid the text or toolbar"
        );
        thread::sleep(Duration::from_millis(20));
    }
    ensure!(session.watcher.needs_wheel_hint());
    let before = private::HIDES.load(Ordering::Acquire);
    for i in 0..32 {
        if i < 12 {
            session.watcher.host_wheel();
        }
        session.tick_at(Some(enter))?;
        ensure!(
            session.view.visible && session.recovery.is_none(),
            "unchanged host scroll triggered recovery"
        );
        thread::sleep(Duration::from_millis(18));
    }
    ensure!(private::HIDES.load(Ordering::Acquire) == before);
    drop(session);
    privacy::configure(0, true);
    Ok(())
}

// No pointer entry, toolbar click, presentation or hotkey after the initial
// frame. Only the synthetic host eligibility changes on this private desktop.
fn focus_cycles(owner: Anchor, base: Rect, mask: &Arc<RgbImage>) -> Result<serde_json::Value> {
    pointer(AWAY);
    private::COVERED.store(true, Ordering::Release);
    let (view, rx) = open(true)?;
    let mut frame = (**mask).clone();
    for pixel in frame.pixels_mut() {
        if pixel[0] < 110 {
            pixel.0 = [0, 89, 63];
        }
    }
    view.present(
        frame,
        base,
        Some(owner),
        Some(mask.clone()),
        Some(Presentation {
            hover_only: Some(false),
            ..Default::default()
        }),
    )?;
    let body = own_overlay()?;
    let input = unsafe { FindWindowW(w!("Chameleon.ReadingInput"), std::ptr::null()) };
    ensure!(!input.is_null() && pid(input) == std::process::id());
    ensure!(!is_visible(body) && !is_visible(input));
    let mut hiding = Vec::new();
    let mut showing = Vec::new();
    for i in 0..6 {
        let start = Instant::now();
        private::COVERED.store(false, Ordering::Release);
        wait_for("activate without clicking", || {
            is_visible(body) && is_visible(input)
        })?;
        showing.push(start.elapsed().as_millis());
        ensure!(window_rect(body) == Some(base) && !view.position_lost());
        if i == 2 {
            // Windows may hide a tool HWND independently of a read session.
            // Geometry remains cached and must not keep the layer invisible.
            for layer in [body, input] {
                ensure!(unsafe { ShowWindow(layer, SW_HIDE) } != 0);
                wait_for("native visibility repair", || is_visible(layer))?;
            }
        }
        let start = Instant::now();
        private::COVERED.store(true, Ordering::Release);
        wait_for("switch away without a pointer event", || {
            !is_visible(body) && !is_visible(input)
        })?;
        hiding.push(start.elapsed().as_millis());
        ensure!(view.position_lost() && rx.try_recv().is_err() && view.error().is_none());
        ensure!(unsafe { IsWindow(body) } != 0 && unsafe { IsWindow(input) } != 0);
    }
    view.hide();
    private::COVERED.store(false, Ordering::Release);
    Ok(
        json!({"show_ms":showing,"hide_ms":hiding,"same_hwnds":true,"no_input":true,"native_repaired":true}),
    )
}

#[test]
#[ignore = "tools/reattach_feedback.py --motion on a private Win32 desktop"]
fn isolated_motion() -> Result<()> {
    crate::desktop::dpi_aware();
    let plan = private::load()?;
    ensure!(
        !crate::desktop::privacy::input_desktop() && plan.hosts.len() == 1 && !plan.hosts[0].edge
    );
    crate::desktop::reader_window::motion::PRIVATE.store(true, Ordering::Release);
    let base = plan.origin;
    let owner = Anchor::at(base).context("host")?;
    let mask = Arc::new(private::crop(owner, base)?.crop(Rect::new(0, 0, base.w, base.h))?);
    fs::write("ready", b"")?;
    ensure!(wait_file("0.json")?.kind == "pointer_hold");
    let focus = focus_cycles(owner, base, &mask)?;
    pointer_stability(owner, base, &mask)?;
    fs::write("0.ok", b"")?;
    let (view, rx) = open(true)?;
    let mut frame = (*mask).clone();
    for pixel in frame.pixels_mut() {
        if pixel[0] < 110 {
            pixel.0 = [0, 89, 63]
        }
    }
    let mut pane = image::GrayImage::from_pixel(mask.width(), mask.height(), image::Luma([128]));
    for y in 250..360 {
        for x in 734..876 {
            pane[(x, y)][0] = 0;
        }
    }
    let pane = Arc::new(pane);
    let show = || {
        view.present(
            frame.clone(),
            base,
            Some(owner),
            Some(mask.clone()),
            Some(Presentation {
                reading: Reading {
                    toolbar_on_hover: false,
                    toolbar_pinned: false,
                    wheel: true,
                    ..Default::default()
                },
                hover_only: Some(true),
                guard: Some(pane.clone()),
                ..Default::default()
            }),
        )
    };
    pointer(AWAY);
    private::COVERED.store(true, Ordering::Release);
    show()?;
    let body = own_overlay()?;
    let mut timings = Vec::new();
    let mut returns = Vec::new();
    let mut same_owner = Vec::new();
    let mut partials = Vec::new();
    let mut inside = base.center();
    let mut glide = 0;
    let mut duplicates = false;
    let reads = || private::READS.load(Ordering::Acquire);
    let off = || -> Result<()> {
        thread::sleep(Duration::from_millis(140));
        let n = reads();
        thread::sleep(Duration::from_millis(260));
        ensure!(n == reads(), "captured while hidden");
        ensure!(!is_visible(body) && !is_visible(popup(true)) && !is_visible(popup(false)));
        Ok(())
    };
    for i in 1..plan.steps {
        let step = wait_file(&format!("{i}.json"))?;
        let start = Instant::now();
        let kind = step.kind.as_str();
        match kind {
            "away" => {
                thread::sleep(Duration::from_millis(2210));
                off()?;
                ensure!(
                    view.error().is_none() && rx.try_recv().is_err(),
                    "first frame expired"
                );
                private::COVERED.store(false, Ordering::Release);
            }
            "enter" => {
                pointer(base.center());
                wait_for("reading after first validation", || is_visible(body))?;
                let initial = reads();
                wait_for("region check", || reads() > initial + 1)?;
                ensure!(is_visible(body) && !is_visible(popup(false)));
                // Repeated presentations must refresh without hiding.
                let hides = private::HIDES.load(Ordering::Acquire);
                for _ in 0..8 {
                    show()?;
                }
                ensure!(is_visible(body) && hides == private::HIDES.load(Ordering::Acquire));
                // A failed manual update suspends the layer. The previous
                // session can recover only after the same client is checked.
                view.suspend()?;
                wait_for("suspended area is hidden", || !is_visible(body))?;
                let count = reads();
                ensure!(view.recover_previous());
                wait_for("old binding revalidated", || {
                    is_visible(body) && reads() > count
                })?;
                ensure!(!is_visible(popup(true)) && window_rect(body) == Some(base));
            }
            "verify" => {
                thread::sleep(Duration::from_millis(210));
                ensure!(is_visible(body));
                let counter = private::HIDES.load(Ordering::Acquire);
                let (r, _) = next(&view, &rx)?;
                ensure!(r == base);
                if crate::desktop::privacy::state().1
                    == crate::desktop::privacy::CaptureState::Verified
                {
                    ensure!(
                        is_visible(body) && private::HIDES.load(Ordering::Acquire) == counter,
                        "same-position verification blinked"
                    );
                }
            }
            "pane_updates" | "fractional_repaint" => {
                let before = private::HIDES.load(Ordering::Acquire);
                thread::sleep(Duration::from_millis(315));
                ensure!(
                    is_visible(body)
                        && !view.position_lost()
                        && before == private::HIDES.load(Ordering::Acquire),
                    "unrelated scroll or fractional repaint interrupted the reader"
                );
            }
            "caret" | "tint" | "static" => {
                thread::sleep(Duration::from_millis(265));
                ensure!(
                    is_visible(body) && rx.try_recv().is_err(),
                    "false movement signal: {kind}"
                );
            }
            "boss" => {
                view.set_boss(true)?;
                off()?;
            }
            "resume" => {
                view.set_boss(false)?;
                wait_for("boss resume", || is_visible(body))?;
            }
            "typing" | "selection" => {
                wait_for("expose the edited row", || {
                    view.refresh_blocked() && is_visible(body)
                })?;
                thread::sleep(Duration::from_millis(120));
                ensure!(is_visible(body) && view.refresh_blocked());
                use windows_sys::Win32::Graphics::Gdi::*;
                let region = unsafe { CreateRectRgn(0, 0, 0, 0) };
                ensure!(!region.is_null());
                let y = if kind == "selection" { 232 } else { 77 };
                let keep = unsafe {
                    let result = GetWindowRgn(body, region) == COMPLEXREGION
                        && PtInRegion(region, 203, y) == 0
                        && PtInRegion(region, 203, 400) != 0;
                    DeleteObject(region);
                    result
                };
                ensure!(keep, "unexpected gap shape");
                ensure!(rx.try_recv().is_err() && !view.position_lost());
            }
            "clear_row" => {
                wait_for("return original row", || {
                    is_visible(body) && !view.refresh_blocked()
                })?;
                ensure!(rx.try_recv().is_err());
            }
            "blur" | "cover" => {
                if kind == "blur" {
                    private::COVERED.store(true, Ordering::Release);
                }
                wait_for("temporarily lost focus", || !is_visible(body))?;
                off()?;
            }
            "focus" | "uncover" => {
                private::COVERED.store(false, Ordering::Release);
                wait_for("focus returns", || is_visible(body))?;
                ensure!(rx.try_recv().is_err() && !view.position_lost());
            }
            "duplicate" | "other_content" => {
                duplicates |= kind == "duplicate";
                wait_for("reveals host", || !is_visible(body))?;
                thread::sleep(Duration::from_millis(850));
                ensure!(rx.try_recv().is_err() && !is_visible(body) && view.position_lost());
                pointer(AWAY);
                inside = base.center();
                off()?;
            }
            k if k == "scroll" || k.starts_with("pan") => {
                use windows_sys::Win32::{Foundation::RECT, Graphics::Gdi::*};
                let full = step.expected.context("missing scrolled offset")?;
                if k == "pan_glide" {
                    fs::write(format!("{i}.waiting"), b"")?;
                    wait_file(&format!("{i}.changed.json"))?;
                    glide += 1;
                }
                let started = Instant::now();
                let shown = base.intersect(full);
                let local = shown.shifted(-full.x, -full.y);
                inside = shown.center();
                pointer(inside);
                if k == "scroll" {
                    wait_for("scroll reveals host", || !is_visible(body))?;
                    timings.push(start.elapsed().as_millis() as usize);
                }
                wait_for(&format!("correct partial {k} {full:?}"), || {
                    is_visible(body) && window_rect(body) == Some(full)
                })?;
                let delay = started.elapsed().as_millis();
                wait_for("scroll input respects partial viewport", || {
                    *WHEEL_CROP.lock().unwrap() == Some(shown)
                })?;
                let mut clipped = RECT::default();
                ensure!(unsafe { GetWindowRgnBox(body, &mut clipped) } == SIMPLEREGION);
                let seen = Rect::new(
                    clipped.left,
                    clipped.top,
                    clipped.right - clipped.left,
                    clipped.bottom - clipped.top,
                );
                ensure!(seen == local, "{k}: {seen:?}, expected {local:?}");
                ensure!(
                    view.partially_visible()
                        && view.refresh_blocked()
                        && !view.position_lost()
                        && rx.try_recv().is_err()
                );
                show()?;
                wait_for("partial page retains clip", || {
                    is_visible(body) && view.partially_visible()
                })?;
                let outside = (
                    if full.x < shown.x {
                        full.x
                    } else {
                        full.right() - 1
                    },
                    if full.y < shown.y {
                        full.y
                    } else {
                        full.bottom() - 1
                    },
                );
                ensure!(!shown.contains(outside.0, outside.1));
                pointer(outside);
                wait_for("pointer outside clip", || {
                    !is_visible(body) && WHEEL_CROP.lock().unwrap().is_none()
                })?;
                ensure!(view.partially_visible());
                pointer(inside);
                wait_for("return to visible intersection", || is_visible(body))?;
                partials.push(json!({"dx":full.x-base.x,"dy":full.y-base.y,"visible":shown,"locate_ms":delay}));
            }
            "restore" => {
                pointer(inside);
                wait_for("automatic return", || {
                    is_visible(body) && window_rect(body) == Some(base) && !view.partially_visible()
                })?;
                ensure!(!view.position_lost() && !view.refresh_blocked());
                returns.push(start.elapsed().as_millis() as usize);
                pointer(base.center());
                ensure!(rx.try_recv().is_err());
            }
            "expand_for_pan" | "jump" | "jump_back" | "shrink_after_pan" | "centered"
            | "center_back" | "trailing" | "trailing_back" | "move" | "shift" | "resize"
            | "resize_back" => {
                let expected = step.expected.context("missing actual location")?;
                pointer(expected.center());
                wait_for("same host following", || {
                    is_visible(body)
                        && window_rect(body) == Some(expected)
                        && (kind == "move"
                            || view.attachment().is_some_and(|(r, a)| {
                                r == expected && Some(a.original) == window_rect(a.hwnd as HWND)
                            }))
                })?;
                if kind != "move" {
                    let (target, attached) = view.attachment().context("missing new anchor")?;
                    ensure!(
                        attached.same_owner(&owner) && target == expected,
                        "wrong anchor"
                    );
                }
                let ms = start.elapsed().as_millis() as usize;
                if kind == "resize" {
                    thread::sleep(Duration::from_millis(820));
                    ensure!(
                        view.error().is_none() && is_visible(body),
                        "resized reader was dropped"
                    );
                }
                show()?;
                thread::sleep(Duration::from_millis(100));
                ensure!(
                    is_visible(body)
                        && window_rect(body) == Some(expected)
                        && rx.try_recv().is_err()
                );
                same_owner.push(json!({"case":kind,"ms":ms}));
            }
            "off_start" => {
                let mut state = Presentation::default();
                state.reading.watch_region = false;
                view.present(
                    frame.clone(),
                    base,
                    Some(owner),
                    Some(mask.clone()),
                    Some(state),
                )?;
                wait_for("disable movement", || is_visible(body))?;
            }
            "off_resize" => {
                wait_for("resize without a detector", || {
                    view.position_lost() && !is_visible(body)
                })?;
                off()?;
                thread::sleep(Duration::from_millis(530));
                ensure!(view.error().is_none() && !is_visible(body) && rx.try_recv().is_err());
            }
            "off_return" => {
                wait_for("return to original size", || is_visible(body))?;
                ensure!(!view.position_lost() && window_rect(body) == Some(base));
            }
            "orphan" => {
                // This is the paused template Live rebuilds for an explicit
                // retry after the previous HWND has been destroyed.
                ensure!(private::REQUESTS.load(Ordering::Acquire) == 1);
                view.hide();
                let old = Anchor { hwnd: 0, ..owner };
                view.present(
                    frame.clone(),
                    base,
                    Some(old),
                    Some(mask.clone()),
                    Some(Presentation {
                        paused: true,
                        ..Default::default()
                    }),
                )?;
                view.suspend()?;
                let (rect, attached) = next(&view, &rx)?;
                ensure!(rect == base && owner.same_owner(&attached));
                show()?;
                wait_for("manual retry after owner closed", || {
                    own_overlay().is_ok_and(is_visible)
                })?;
            }
            _ => anyhow::bail!("unknown test step"),
        }
        fs::write(format!("{i}.ok"), b"")?;
    }
    view.hide();
    ensure!(timings.len() == 3);
    ensure!(
        private::REQUESTS.load(Ordering::Acquire) == 2,
        "automatic mode searched the desktop"
    );
    fs::write("result.json",json!({"ok":true,"version":env!("CARGO_PKG_VERSION"),
        "focus_cycles":focus,"guard_hidden_while_away":true,"idle_hidden_reads":0,"silent_detach":true,
        "automatic_restore_ms":returns,"same_owner":same_owner,"partial_matches":partials,"continuous":glide,"duplicate_refused":duplicates,"wheel_clip_verified":true,
        "input_row_protected":true,"focus_resumed":true,"occlusion_resumed":true,"late_entry":true,"previous_binding_recovered":true,
        "pointer_samples":36,"unprotected_page_flips":12,"window_drag_steps":180,"hover_switch_verified":true,
        "changing_cutout_frames":3,"ordinary_pointer_hides":0,
        "separate_pane_hides":0,"fractional_repaint_hides":0,"fractional_scrolls":3,
        "toolbar_return_no_blink":true,"toolbar_text_visible":true,"stationary_host_wheel_hints":12,"stationary_host_wheel_hides":0,
        "full_desktop_requests":private::REQUESTS.load(Ordering::Acquire),
        "automatic_full_desktop_requests":0,"explicit_retries":2,
        "unverified_resize_hidden":true,"closed_owner_retry_verified":true,
        "static_unchanged":true,"boss_stops_reads":true,"same_frame_hide_transitions":0,
        "sampled_crops":reads(),"scroll_to_hide_ms":timings,
        "scope_guard":"Private client image on a separate desktop. OS capture exclusion and foreground eligibility simulated. Latency starts at the test step notification."}).to_string())?;
    Ok(())
}
