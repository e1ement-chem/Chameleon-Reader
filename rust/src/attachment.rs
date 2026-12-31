//! One manual reattachment may find the same component with different ink.
//! Keep the old page hidden until its replacement has been measured, checked
//! against the visible client again, and acknowledged by the native reader.
use super::*;
use std::sync::Weak;

type Session = Mutex<Option<Live>>;

pub(super) struct Task {
    pub image: RgbImage,
    pub area: Rect,
    pub owner: Anchor,
    pub token: Arc<AtomicBool>,
    pub session: Weak<Session>,
    pub deep: bool,
}

pub(super) fn enqueue(
    live: &mut Live,
    session: &Arc<Session>,
    jobs: &Sender<Job>,
    image: RgbImage,
) -> Result<()> {
    let Some(place) = live.view.take_reattach() else {
        return Ok(());
    };
    let (area, owner) = place.map_err(anyhow::Error::msg)?;
    let token = Arc::new(AtomicBool::new(false));
    live.cancel_rebuild();
    live.report_search("updating", 0);
    live.pending_rebuild = Some(token.clone());
    jobs.send(Job::Rebuild(Task {
        image,
        area,
        owner,
        token,
        session: Arc::downgrade(session),
        deep: live.deep,
    }))
    .map_err(|_| anyhow::anyhow!("无法更新排版，请重新框选"))
}

fn active<'a>(guard: &'a mut Option<Live>, token: &Arc<AtomicBool>) -> Option<&'a mut Live> {
    guard.as_mut().filter(|l| {
        !l.boss
            && !token.load(Ordering::Acquire)
            && l.pending_rebuild
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, token))
    })
}

pub(super) fn rebuild(
    task: Task,
    ocr: &mut Option<chameleon::ocr::Ocr>,
    cache: &mut analysis::RecognitionCache,
) {
    let Task {
        image,
        area,
        owner,
        session,
        token,
        deep,
    } = task;
    let Some(shared) = session.upgrade() else {
        return;
    };
    if token.load(Ordering::Acquire) {
        return;
    }
    let mut failure = "measurement_failed";
    let result = (|| -> Result<()> {
        // Never hold the input controller lock during detection or recognition.
        let started = Instant::now();
        // Snapshot only after the worker actually accepts the request. A
        // cancelled or superseded job must not copy an obsolete capture.
        let (baseline, regions) = {
            let mut guard = shared.lock().unwrap();
            let Some(live) = active(&mut guard, &token) else {
                return Ok(());
            };
            (live.doc.clone(), live.regions.clone())
        };
        let (mut fresh, reused) = if !regions.is_empty() && image != baseline.source {
            if ocr.is_none() {
                *ocr = Some(analysis::open_ocr()?)
            }
            let doc = chameleon::regions::analyze(
                ocr.as_mut().unwrap(),
                image,
                &regions,
                deep,
                &token,
                |_, _| {},
            )?;
            (doc, 0)
        } else {
            measure(image, deep, &token, ocr, cache, &baseline)?
        };
        drop(baseline);
        if token.load(Ordering::Acquire) {
            return Ok(());
        }
        failure = "changed_during_update";
        ensure!(
            desktop::confirm_reattach(area, owner, &fresh.source),
            "原区域再次变动，请等页面稳定后重吸附"
        );
        let mut state = shared.lock().unwrap();
        let Some(l) = active(&mut state, &token) else {
            return Ok(());
        };
        failure = "rows_changed";
        let index = transfer(&l.doc, &mut fresh, l.index, l.options.step)?;
        let page = l.options.page(&l.reader, &fresh, index);
        failure = "no_replacement_rows";
        ensure!(
            page.rows.iter().any(|r| !r.keep),
            "新区域排不下文字，请重新框选"
        );
        let mask = Arc::new(fresh.source.clone());
        let old_doc = std::mem::replace(&mut l.doc, fresh);
        let old_page = std::mem::replace(&mut l.page, page);
        let old_mask = l.mask.replace(mask);
        let previous = (l.index, l.region, l.anchor, l.paused, l.waiting_for_place);
        l.index = index;
        l.region = area;
        l.anchor = Some(owner);
        if std::mem::take(&mut l.waiting_for_place) {
            l.paused = false;
        }
        failure = "upload_failed";
        if let Err(e) = l.show() {
            (l.index, l.region, l.anchor, l.paused, l.waiting_for_place) = previous;
            l.doc = old_doc;
            l.page = old_page;
            l.mask = old_mask;
            // The native upload may already have replaced the old bitmap.
            // Restore it while the session is hidden. A pending proposal
            // cannot use this update to change its verified binding.
            if l.show().is_err() {
                l.report_search("upload_failed", 0);
                l.suspend("暂时无法显示，请在原页面重吸附");
                return Ok(());
            }
            return Err(e);
        }
        l.report_search("updated", reused);
        l.reattach_started = None;
        l.pending_rebuild = None;
        l.hold_reason = None;
        l.sync_status();
        l.remeasured = Some((started.elapsed().as_millis() as u64, reused));
        Ok(())
    })();
    if let Err(e) = result {
        let mut state = shared.lock().unwrap();
        if let Some(l) = active(&mut state, &token) {
            l.report_search(failure, 0);
            l.resume_previous_or_suspend(&format!("重吸附未完成，{e:#}"));
        }
    }
}

fn measure(
    image: RgbImage,
    deep: bool,
    token: &AtomicBool,
    ocr: &mut Option<chameleon::ocr::Ocr>,
    cache: &mut analysis::RecognitionCache,
    baseline: &Document,
) -> Result<(Document, usize)> {
    ensure!(!token.load(Ordering::Acquire), "重吸附已取消");
    if image == baseline.source {
        return Ok((baseline.clone(), baseline.lines.len()));
    }
    let (mut fresh, reused) = if let Some(doc) = cache.matching_frame(&image, deep) {
        let count = doc.lines.len();
        (doc, count)
    } else {
        if ocr.is_none() {
            *ocr = Some(analysis::open_ocr()?)
        }
        let fresh =
            cache.analyze_relocation(ocr.as_mut().unwrap(), image, deep, token, baseline)?;
        (fresh, cache.reused)
    };
    chameleon::review::inspect(&mut fresh);
    Ok((fresh, reused))
}

// Pair by geometry first. Matching the same row twice would duplicate a
// user's edits if the OCR split an old row into two new components.
fn transfer(old: &Document, new: &mut Document, focus: usize, step: Step) -> Result<usize> {
    ensure!(
        old.source.dimensions() == new.source.dimensions() && !new.lines.is_empty(),
        "未找到可用文字"
    );
    new.holes.clone_from(&old.holes);
    new.restore_icon_groups(&old.icon_groups, 1., 1.);
    let mut pairs = Vec::new();
    for (i, a) in old.lines.iter().enumerate() {
        for (j, b) in new.lines.iter().enumerate() {
            let (u, v) = (a.ink, b.ink);
            let hit = u.intersect(v);
            if hit.h * 2 < u.h.max(v.h) || hit.w * 2 < u.w.min(v.w) {
                continue;
            }
            let overlap = hit.area() as f64 / u.area().max(v.area()).max(1) as f64;
            let aligned = (u.x - v.x).abs().min((u.right() - v.right()).abs()) <= u.h.max(5);
            if overlap < 0.48 && !aligned {
                continue;
            }
            let score = overlap
                + if a.text() == b.text() { 2. } else { 0. }
                + if aligned { 0.15 } else { 0. };
            pairs.push((score, i, j))
        }
    }
    pairs.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut mapped = vec![None; old.lines.len()];
    let mut used = vec![false; new.lines.len()];
    for (_, i, j) in pairs {
        if mapped[i].is_some() || used[j] {
            continue;
        }
        mapped[i] = Some(j);
        used[j] = true;
        let a = &old.lines[i];
        let b = &mut new.lines[j];
        let auto = b.tune.enabled;
        let mut t = a.tune.clone();
        if a.text() != b.text() {
            // Word-indexed changes have meaning only where the same original
            // characters remain. Width, offsets, fixed captions and manual
            // exclusions still belong to this row even when a date changes.
            let same = |from: usize, to: usize| {
                to <= a.fit.positions.len()
                    && to <= b.fit.positions.len()
                    && to > from
                    && a.text().chars().skip(from).take(to - from).eq(b
                        .text()
                        .chars()
                        .skip(from)
                        .take(to - from))
            };
            t.segments.retain(|s| same(s.start, s.end));
            t.styles.retain(|s| same(s.start, s.end));
            t.cuts.retain(|&x| x <= b.fit.positions.len());
        }
        t.enabled = if !a.tune.enabled && a.review.reason.is_some() {
            auto
        } else {
            t.enabled && (auto || (a.text() == b.text() && a.review.reason == b.review.reason))
        };
        b.tune = t;
    }
    // Never silently widen the reading area into a new line or icon.
    for (j, line) in new.lines.iter_mut().enumerate() {
        if !used[j] {
            line.tune.enabled = false
        }
    }
    let idx = mapped.get(focus).copied().flatten();
    if step == Step::Single {
        ensure!(
            idx.is_some_and(|j| new.lines[j].tune.enabled),
            "原选中的一行已变化，请重新选择"
        )
    }
    Ok(idx.unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chameleon::model::{Line, Segment};
    #[test]
    fn changed_image_reuses_stable_text_and_preserves_page_start() {
        let source = image::load_from_memory(include_bytes!("../assets/example.png"))
            .unwrap()
            .into_rgb8();
        let target = image::load_from_memory(include_bytes!("../assets/example_target.png"))
            .unwrap()
            .into_rgb8();
        assert_eq!(source.dimensions(), target.dimensions());
        let mut cache = analysis::RecognitionCache::default();
        // The first index publication invalidates older font fits. Use a
        // stable catalog here, as in the production editor after startup.
        chameleon::font_index::prewarm();
        let mut engine = Some(analysis::open_ocr().unwrap());
        let start = Instant::now();
        while chameleon::font_index::status().busy && start.elapsed() < Duration::from_secs(60) {
            thread::sleep(Duration::from_millis(40));
        }
        let cancel = AtomicBool::new(false);
        let mut old = cache
            .analyze(
                engine.as_mut().unwrap(),
                source.clone(),
                false,
                &cancel,
                |_, _| {},
            )
            .unwrap();
        chameleon::review::inspect(&mut old);
        // Even a low-scoring but unchanged row keeps the user's accepted fit.
        old.lines[0].fit.exact = 0.81;
        old.lines[0].reading.score = 0.72;
        assert_eq!(old.lines.len(), 5);
        old.lines[1].tune.enabled = false;
        old.lines[3].tune.limit = 12;
        let mut book = Reader::new(include_str!("../assets/sample.txt"), false);
        book.seek(73);
        let opts = Reading::default();
        let mut changed = source.clone();
        let bounds = old.lines[2].zone;
        for y in bounds.y..bounds.bottom() {
            for x in bounds.x..bounds.right() {
                changed.put_pixel(x as u32, y as u32, *target.get_pixel(x as u32, y as u32));
            }
        }
        assert_ne!(changed, source);
        let (mut new, reused) = measure(
            changed.clone(),
            false,
            &cancel,
            &mut engine,
            &mut cache,
            &old,
        )
        .unwrap();
        assert_eq!(reused, 4);
        assert_eq!(new.lines[0].reading.score, old.lines[0].reading.score);
        assert!(cache.matching_frame(&changed, false).is_none());
        assert!(cache.matching_frame(&source, false).is_some());
        assert_ne!(old.lines[2].text(), new.lines[2].text());
        let focus = transfer(&old, &mut new, 3, opts.step).unwrap();
        assert_eq!(focus, 3);
        let page = opts.page(&book, &new, focus);
        assert_eq!(page.start, 73);
        assert!(page.rows[1].keep);
        assert_eq!(page.rows[3].positions.len(), 12);
        assert_eq!(new.source, changed);
        let (_, same) =
            measure(changed.clone(), false, &cancel, &mut None, &mut cache, &new).unwrap();
        assert_eq!(same, 5);
        cancel.store(true, Ordering::Release);
        assert!(measure(changed, false, &cancel, &mut None, &mut cache, &new).is_err());
    }
    fn line(text: &str, x: i32, y: i32) -> Line {
        let mut l = Line::default();
        l.reading.text = text.to_owned();
        let n = text.chars().count();
        l.ink = Rect::new(x, y, n as i32 * 16, 16);
        l.fit.positions = (0..n).map(|i| f64::from(x) + 16. * i as f64).collect();
        l
    }
    #[test]
    fn remap_only_unambiguous_ranges_on_updated_rows() {
        let mut old = Document {
            holes: vec![Rect::new(4, 2, 8, 8)],
            lines: vec![line("今日已更新三项", 12, 2), line("不参与阅读", 12, 27)],
            ..Default::default()
        };
        let row = &mut old.lines[0];
        row.tune.width = 118;
        row.tune.tracking = 0.125;
        row.tune.segments = vec![
            Segment {
                start: 0,
                end: 2,
                percent: 120,
                transparent: false,
            },
            Segment {
                start: 5,
                end: 6,
                percent: 100,
                transparent: true,
            },
        ];
        old.lines[1].tune.enabled = false;
        let mut fresh = Document {
            lines: vec![
                line("不参与阅读", 14, 27),
                line("今日已更新四项", 13, 3),
                line("新控件", 172, 3),
            ],
            ..Default::default()
        };
        assert_eq!(transfer(&old, &mut fresh, 0, Step::Single).unwrap(), 1);
        let row = &fresh.lines[1];
        assert!(row.tune.enabled);
        assert_eq!(row.tune.width, 118);
        assert_eq!(row.tune.tracking, 0.125);
        assert_eq!(&row.tune.segments, &old.lines[0].tune.segments[..1]);
        assert_eq!(fresh.holes, old.holes);
        assert!(!fresh.lines[0].tune.enabled && !fresh.lines[2].tune.enabled);
        assert!(transfer(&old, &mut fresh, 1, Step::Single).is_err());
    }
    #[test]
    fn split_row_cannot_duplicate_a_pinned_caption() {
        let mut old = Document {
            lines: vec![line("原先的行拆成两半", 12, 2)],
            ..Default::default()
        };
        old.lines[0].tune.literal = Some("固定".to_owned());
        let mut fresh = Document {
            lines: vec![line("原先的行", 12, 2), line("拆成两半", 76, 2)],
            ..Default::default()
        };
        transfer(&old, &mut fresh, 0, Step::Page).unwrap();
        assert_eq!(fresh.lines.iter().filter(|l| l.tune.enabled).count(), 1);
        assert_eq!(
            fresh
                .lines
                .iter()
                .filter(|l| l.tune.literal.is_some())
                .count(),
            1
        );
        fresh.source = RgbImage::new(1, 1);
        assert!(transfer(&old, &mut fresh, 0, Step::Page).is_err());
    }
}
