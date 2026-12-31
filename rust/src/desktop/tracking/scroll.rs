//! Follow the original selection across a *single visible client*. The same
//! source bitmap is used for every move, avoiding cumulative registration drift.
//! No OCR, resampling, foreground activation or desktop-wide fallback here.
use super::{
    Anchor, Located, eligible,
    matcher::{Template, View},
    screen,
};
use crate::model::Rect;
use anyhow::{Context, Result, ensure};
use image::{GrayImage, RgbImage};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

// At fractional display scales, a scroll can move the rasterisation origin
// by a fraction of a pixel. A change bounded by half the local contrast is
// consistent with resampling a stroke. Flat backgrounds keep their old limit.
pub(in crate::desktop) fn edge_tolerance(source: &RgbImage, x: u32, y: u32) -> u8 {
    let p = source[(x, y)].0;
    let contrast = [
        (x.saturating_sub(1), y),
        ((x + 1).min(source.width() - 1), y),
        (x, y.saturating_sub(1)),
        (x, (y + 1).min(source.height() - 1)),
    ]
    .into_iter()
    .map(|at| {
        let v = source[at].0;
        p[0].abs_diff(v[0])
            .max(p[1].abs_diff(v[1]))
            .max(p[2].abs_diff(v[2]))
    })
    .max()
    .unwrap_or(0);
    contrast / 2 + 4
}

// A browser may change the antialiasing of the same glyph after a scroll.
// Permit a modest shade change on strokes, but keep the strict threshold
// on flat paper. Otherwise a similarly coloured sticky header can look
// like an extension of the page.
fn agrees(source: &RgbImage, x: u32, y: u32, pixel: u32, moving: bool) -> bool {
    let [b, g, r, _] = pixel.to_le_bytes();
    let p = source[(x, y)].0;
    let delta = p[0].abs_diff(r).max(p[1].abs_diff(g)).max(p[2].abs_diff(b));
    if delta <= 10 {
        return true;
    }
    if moving && delta <= 131 && delta <= edge_tolerance(source, x, y) {
        return true;
    }
    if delta > 36 {
        return false;
    }
    let w = source.width() - 1;
    let h = source.height() - 1;
    [1, 2, 3, 5].into_iter().any(|d| {
        [
            (x.saturating_sub(d), y),
            ((x + d).min(w), y),
            (x, y.saturating_sub(d)),
            (x, (y + d).min(h)),
        ]
        .into_iter()
        .any(|at| (0..3).any(|c| p[c].abs_diff(source[at][c]) > 40))
    })
}

/// The browser may repaint the same text at different antialias strengths
/// while OCR is running. Only accept differences around existing strokes.
pub(super) fn same_strokes(source: &RgbImage, current: &RgbImage) -> bool {
    source.dimensions() == current.dimensions()
        && !source.is_empty()
        && current
            .enumerate_pixels()
            .all(|(x, y, p)| agrees(source, x, y, super::matcher::packed(p.0), false))
}

/// Largest rectangle whose pixels still agree, in client/display coordinates.
/// Clipping by a sticky toolbar or a pane edge may happen *inside* the HWND.
/// Row histograms let us trim both axes at once without assuming a direction.
fn agreeing_rect(
    source: &RgbImage,
    frame: View<'_>,
    full: Rect,
    stationary: bool,
    guard: Option<&GrayImage>,
    cancel: &AtomicBool,
) -> Result<Rect> {
    let overlap = full.intersect(frame.area);
    // A blink in the original viewport should not split a recovered page
    // in half. Only admit one narrow, internal caret at the known position.
    let mut caret = stationary && full == overlap;
    let mut drift = Rect::default();
    let width = overlap.w as usize;
    let mut heights = vec![0i32; width + 1];
    let mut stack = Vec::<(usize, i32)>::with_capacity(width + 1);
    let mut best = Rect::default();
    for y in overlap.y..overlap.bottom() {
        ensure!(!cancel.load(Ordering::Relaxed), "已取消跟随");
        for (i, h) in heights[..width].iter_mut().enumerate() {
            let x = overlap.x + i as i32;
            let (sx, sy) = ((x - full.x) as u32, (y - full.y) as u32);
            // A protected icon is always transparent to both the reader and
            // its input layer. Its own animation must not split the match.
            let close = guard.is_some_and(|g| g[(sx, sy)][0] == 0)
                || agrees(source, sx, sy, frame.at(x, y), true);
            if !close && caret {
                let point = Rect::new(x, y, 1, 1);
                drift = if drift.w == 0 {
                    point
                } else {
                    drift.union(point)
                };
                caret = drift.w <= 3 && drift.h <= 64;
            }
            *h = if close { *h + 1 } else { 0 };
        }
        stack.clear();
        for (i, &h) in heights.iter().enumerate() {
            let mut left = i;
            while let Some(&(start, height)) = stack.last() {
                if height <= h {
                    break;
                }
                stack.pop();
                left = start;
                let w = (i - start) as i32;
                if w * height > best.area() {
                    best = Rect::new(overlap.x + start as i32, y + 1 - height, w, height);
                }
            }
            if h > 0 && stack.last().is_none_or(|&(_, v)| v < h) {
                stack.push((left, h));
            }
        }
    }
    if caret && drift.h >= 8 && full.intersect(drift.pad(2, 2)) == drift.pad(2, 2) {
        return Ok(full);
    }
    Ok(best)
}

#[derive(Debug, Clone, Copy)]
struct Match {
    area: Rect,
    visible: Rect,
    evidence: usize,
}

fn identify(
    source: &Arc<RgbImage>,
    guard: Option<&GrayImage>,
    view: View<'_>,
    expected: Rect,
    previous: Option<Rect>,
    cancel: &AtomicBool,
    allowed: impl Fn(Rect) -> bool,
) -> Result<Match> {
    let reference = Template::with_guard(source.clone(), guard).context("选区没有足够特征")?;
    let (w, h) = reference.size();
    let (mw, mh) = (w.min(24), h.min(10));
    let locations = Rect::new(
        view.area.x - w + mw,
        view.area.y - h + mh,
        view.area.w + w - 2 * mw + 1,
        view.area.h + h - 2 * mh + 1,
    );
    let mut votes = reference.votes(view, locations, cancel, 5)?;
    votes.sort_unstable_by_key(|(_, n)| std::cmp::Reverse(*n));
    let best = votes.first().context("原区域不在窗口中")?.1;
    let mut winner = None::<Match>;
    // Comparable votes cannot be silently dropped: repeated tables and
    // paragraphs can otherwise jump to another instance of the same text.
    let mut pixels = 0i64;
    for (area, n) in votes {
        if u32::from(n) * 3 < u32::from(best) {
            break;
        }
        let overlap = area.intersect(view.area);
        pixels += i64::from(overlap.area());
        ensure!(pixels <= 80_000_000, "窗口包含大量重复内容");
        let visible = agreeing_rect(source, view, area, area == expected, guard, cancel)?;
        if visible.w < mw || visible.h < mh || visible.area() < ((area.area() + 11) / 12).min(3200)
        {
            continue;
        }
        let prev = previous.unwrap_or(Rect::new(0, 0, w, h));
        // An edit in the middle of a document must not masquerade as an
        // edge clipping. Accept trimming only along a moved or clipped axis.
        if (visible.x > overlap.x && area.x >= expected.x && prev.x == 0)
            || (visible.right() < overlap.right() && area.x <= expected.x && prev.right() == w)
            || (visible.y > overlap.y && area.y >= expected.y && prev.y == 0)
            || (visible.bottom() < overlap.bottom() && area.y <= expected.y && prev.bottom() == h)
        {
            continue;
        }
        let Some(evidence) = reference.evidence(view, area, visible) else {
            continue;
        };
        if !allowed(visible) {
            continue;
        }
        let hit = Match {
            area,
            visible,
            evidence,
        };
        if let Some(other) = winner {
            // A .5 px compositor offset can give both neighbouring integer
            // origins identical support. They describe one page, not copies.
            if (other.area.x - hit.area.x).abs() <= 1 && (other.area.y - hit.area.y).abs() <= 1 {
                if (hit.visible.area(), hit.evidence) > (other.visible.area(), other.evidence) {
                    winner = Some(hit);
                }
                continue;
            }
            // When the whole selection is back, one of its own repeated
            // paragraphs may also predict a clipped copy. That does not
            // identify another place unless it has ink outside the full hit.
            if other.area == other.visible
                && hit.visible != hit.area
                && other.visible.intersect(hit.visible) == hit.visible
            {
                continue;
            }
            if hit.area == hit.visible
                && other.visible != other.area
                && hit.visible.intersect(other.visible) == other.visible
            {
                winner = Some(hit);
                continue;
            }
            let (a, b) = if hit.evidence > other.evidence {
                (hit, other)
            } else {
                (other, hit)
            };
            ensure!(
                a.evidence >= 2 * b.evidence && a.visible.intersect(b.visible).area() > 0,
                "存在多个相似位置"
            );
            winner = Some(a);
        } else {
            winner = Some(hit);
        }
    }
    winner.context("没有唯一且可验证的区域")
}

pub(super) fn locate(
    source: Arc<RgbImage>,
    guard: Option<Arc<GrayImage>>,
    expected: Rect,
    previous: Option<Rect>,
    owner: Anchor,
    cancel: &AtomicBool,
) -> Result<Located> {
    let active = || !cancel.load(Ordering::Acquire) && eligible(owner);
    ensure!(active(), "原窗口不在前台");
    let frame = screen::Snapshot::bound(owner, cancel)?;
    let guard = guard
        .as_deref()
        .filter(|g| g.dimensions() == source.dimensions());
    let found = identify(
        &source,
        guard,
        frame.view(),
        expected,
        previous,
        cancel,
        |r| frame.allows(r),
    )?;
    // Test temporal stability against the first live observation. The
    // source has already been checked for location, ink and clipping.
    let mut observed = frame.crop(found.visible)?;
    drop(frame);
    ensure!(active(), "原窗口已变化");
    let check = screen::read_visible(found.visible, owner)?;
    if let Some(guard) = guard
        && observed != check
    {
        let ox = (found.visible.x - found.area.x) as u32;
        let oy = (found.visible.y - found.area.y) as u32;
        for (x, y, pixel) in observed.enumerate_pixels_mut() {
            if guard[(x + ox, y + oy)][0] == 0 {
                *pixel = check[(x, y)];
            }
        }
    }
    ensure!(active() && screen::stable(&observed, &check), "页面滚动中");
    Ok(Located {
        area: found.area,
        visible: found.visible,
        owner,
        changed: None,
    })
}

#[cfg(test)]
mod tests {
    use super::super::matcher::packed;
    use super::*;
    const CLIENT: Rect = Rect {
        x: -1600,
        y: -203,
        w: 1540,
        h: 940,
    };
    const PANE: Rect = Rect {
        x: -1520,
        y: -129,
        w: 1336,
        h: 736,
    };

    fn original() -> Arc<RgbImage> {
        Arc::new(
            image::load_from_memory(include_bytes!("../../../assets/example.png"))
                .unwrap()
                .into_rgb8(),
        )
    }
    fn scene(source: &RgbImage, regions: &[Rect], pane: Rect) -> Vec<u32> {
        let mut data = vec![packed([222, 234, 242]); CLIENT.area() as usize];
        for r in regions {
            let visible = r.intersect(pane).intersect(CLIENT);
            for y in visible.y..visible.bottom() {
                for x in visible.x..visible.right() {
                    let i = ((y - CLIENT.y) * CLIENT.w + x - CLIENT.x) as usize;
                    data[i] = packed(source[((x - r.x) as u32, (y - r.y) as u32)].0);
                }
            }
        }
        data
    }
    fn solve(
        source: &Arc<RgbImage>,
        data: &[u32],
        previous: Rect,
        clip: Option<Rect>,
    ) -> Result<Match> {
        identify(
            source,
            None,
            View {
                area: CLIENT,
                pixels: data,
            },
            previous,
            clip,
            &AtomicBool::new(false),
            |_| true,
        )
    }
    #[test]
    fn subpixel_scroll_preserves_margin_and_recovers_across_scales() {
        use image::imageops::{FilterType, resize};
        let original = original();
        for scale in [100, 125, 150, 175, 200] {
            let source = Arc::new(resize(
                &*original,
                original.width() * scale / 100,
                original.height() * scale / 100,
                FilterType::Lanczos3,
            ));
            let base = Rect::image(&source).shifted(-1410, 104);
            for (dx, dy, numerator) in [
                (0, -3, 1),
                (0, 27, 2),
                (34, 0, 1),
                (0, -291, 1),
                (-61, 0, 2),
                (0, 8, 3),
                (-47, 0, 3),
                (0, -73, 4),
                (107, 0, 4),
            ] {
                let mut ink = (*source).clone();
                for (x, y, p) in ink.enumerate_pixels_mut() {
                    let a = source[(x, y)].0;
                    let b = source[if dx == 0 {
                        (x, (y + 1).min(source.height() - 1))
                    } else {
                        ((x + 1).min(source.width() - 1), y)
                    }]
                    .0;
                    p.0 = std::array::from_fn(|c| {
                        (((8 - numerator) * u32::from(a[c]) + numerator * u32::from(b[c]) + 4) / 8)
                            as u8
                    });
                }
                let area = base.shifted(dx, dy);
                let frame = scene(&ink, &[area], PANE);
                let hit = solve(&source, &frame, base, None);
                let hit = hit.unwrap_or_else(|e| {
                    panic!("scale {scale} ({dx},{dy}) phase {numerator}/8: {e}")
                });
                let tolerance = i32::from(numerator == 4);
                assert!(
                    (hit.area.x - area.x).abs() <= tolerance
                        && (hit.area.y - area.y).abs() <= tolerance,
                    "unexpected origin {hit:?}"
                );
                assert_eq!(hit.visible, hit.area.intersect(PANE));
            }
        }
    }
    #[test]
    fn animated_badges_cannot_interrupt_but_altered_passages_still_do() {
        let source = original();
        let base = Rect::image(&source).shifted(-1120, 104);
        let badge = Rect::new(58, 31, 89, 109);
        let mut mask = GrayImage::from_pixel(source.width(), source.height(), image::Luma([128]));
        for (x, y, p) in mask.enumerate_pixels_mut() {
            if badge.contains(x as i32, y as i32) {
                p[0] = 0;
            }
        }
        let stop = AtomicBool::new(false);
        for dy in [-3, 0, 31, -292] {
            let here = base.shifted(0, dy);
            let mut frame = scene(&source, &[here], PANE);
            let covered = badge.shifted(here.x, here.y).intersect(PANE);
            let query = |pixels: &[u32]| {
                identify(
                    &source,
                    Some(&mask),
                    View {
                        area: CLIENT,
                        pixels,
                    },
                    base,
                    None,
                    &stop,
                    |_| true,
                )
            };
            for row in covered.y..covered.bottom() {
                let start = ((row - CLIENT.y) * CLIENT.w + covered.x - CLIENT.x) as usize;
                frame[start..start + covered.w as usize].fill(packed([72, 120, 252]));
            }
            let result = query(&frame).unwrap();
            assert_eq!((result.area, result.visible), (here, here.intersect(PANE)));
            for row in here.y + 70..here.y + 113 {
                let start = ((row - CLIENT.y) * CLIENT.w + here.x + 230 - CLIENT.x) as usize;
                frame[start..start + 72].fill(packed([0, 0, 0]));
            }
            assert!(query(&frame).is_err());
        }
    }

    #[test]
    fn follows_both_axes_at_monitor_and_inner_viewport_edges() {
        let source = original();
        let base = Rect::image(&source).shifted(-1120, 104);
        for pane in [CLIENT, PANE] {
            for (x, y) in [
                (-1119, 103),
                (-1493, 401),
                (-732, -126),
                (pane.x - 274, 106),
                (pane.right() - 285, 81),
                (-885, pane.y - 102),
                (-775, pane.bottom() - 91),
                (pane.x - 150, pane.y - 42),
                (pane.right() - 246, pane.y - 85),
                (pane.x - 238, pane.bottom() - 102),
                (pane.right() - 385, pane.bottom() - 82),
            ] {
                let r = Rect::image(&source).shifted(x, y);
                let clip = r.intersect(pane);
                let data = scene(&source, &[r], pane);
                let m = solve(&source, &data, base, None)
                    .unwrap_or_else(|e| panic!("{e} at {r:?} in {pane:?}"));
                assert_eq!((m.area, m.visible), (r, clip));
                let original = scene(&source, &[base], pane);
                let restored = solve(&source, &original, r, Some(clip.shifted(-x, -y))).unwrap();
                assert_eq!((restored.area, restored.visible), (base, base));
            }
        }
    }
    #[test]
    fn stationary_caret_can_recover_but_a_new_panel_cannot() {
        let source = original();
        let base = Rect::image(&source).shifted(-1120, 104);
        let mut frame = scene(&source, &[base], PANE);
        for dy in 0..18 {
            let i = ((base.y + 28 + dy - CLIENT.y) * CLIENT.w + base.x + 343 - CLIENT.x) as usize;
            frame[i..i + 2].fill(0);
        }
        let found = solve(&source, &frame, base, None).unwrap();
        assert_eq!((found.area, found.visible), (base, base));
        for dy in 0..39 {
            let i = ((base.y + 28 + dy - CLIENT.y) * CLIENT.w + base.x + 343 - CLIENT.x) as usize;
            frame[i..i + 80].fill(0);
        }
        assert!(solve(&source, &frame, base, None).is_err());
    }
    #[test]
    fn recheck_accepts_repainted_strokes_but_not_changed_or_shifted_text() {
        let source = original();
        let mut repaint = (*source).clone();
        for pixel in repaint.pixels_mut() {
            pixel.0 = pixel
                .0
                .map(|n| if n < 205 { n.saturating_add(22) } else { n });
        }
        assert!(same_strokes(&source, &repaint));
        assert!(!screen::stable(&source, &repaint));
        let other = image::load_from_memory(include_bytes!("../../../assets/example_target.png"))
            .unwrap()
            .into_rgb8();
        assert!(!same_strokes(&source, &other));
        let mut shifted = (*source).clone();
        image::imageops::replace(&mut shifted, source.as_ref(), 1, 0);
        assert!(!same_strokes(&source, &shifted));
        repaint.put_pixel(4, 4, image::Rgb([188; 3]));
        assert!(!same_strokes(&source, &repaint));
    }
    #[test]
    fn rerasterized_text_tracks_without_bleeding_into_a_sticky_header() {
        let source = original();
        let base = Rect::image(&source).shifted(-1120, 104);
        let mut ink = (*source).clone();
        for p in ink.pixels_mut() {
            p.0 = p.0.map(|n| {
                if n < 205 {
                    (0.88 * f64::from(n) + 0.12 * 255.) as u8
                } else {
                    n
                }
            });
        }
        for dy in [-64, -128, -260, 55] {
            let next = base.shifted(0, dy);
            let frame = scene(&ink, &[next], PANE);
            let hit = solve(&source, &frame, base, None).unwrap();
            assert_eq!(hit.area, next);
            assert_eq!(hit.visible, next.intersect(PANE));
        }
    }
    #[test]
    fn resumed_clip_is_revalidated_even_after_a_settings_round_trip() {
        let source = original();
        let area = Rect::image(&source).shifted(-1120, PANE.y - 52);
        let frame = scene(&source, &[area], PANE);
        let clip = area.intersect(PANE).shifted(-area.x, -area.y);
        assert!(solve(&source, &frame, area, None).is_err());
        let resumed = solve(&source, &frame, area, Some(clip)).unwrap();
        assert_eq!(resumed.visible, area.intersect(PANE));
        let missing = scene(&source, &[], PANE);
        assert!(solve(&source, &missing, area, Some(clip)).is_err());
    }
    #[test]
    fn rejects_hidden_duplicated_and_corrupted_support() {
        let source = original();
        let left = Rect::image(&source).shifted(-1450, 60);
        let right = left.shifted(685, 68);
        let missing = scene(&source, &[], PANE);
        assert!(solve(&source, &missing, left, None).is_err());
        let duplicate = scene(&source, &[left, right], PANE);
        assert!(solve(&source, &duplicate, left, None).is_err());
        let pair = scene(
            &source,
            &[left.shifted(0, -275), right.shifted(0, -343)],
            PANE,
        );
        assert!(solve(&source, &pair, left, None).is_err());
        let mut edited = scene(&source, &[right], PANE);
        for y in right.y + 40..right.y + 130 {
            let i = ((y - CLIENT.y) * CLIENT.w + right.x - CLIENT.x) as usize;
            edited[i..i + right.w as usize].fill(0);
        }
        assert!(solve(&source, &edited, left, None).is_err());
        let pixels = scene(&source, &[right], PANE);
        let view = View {
            area: CLIENT,
            pixels: &pixels,
        };
        assert!(
            identify(
                &source,
                None,
                view,
                left,
                None,
                &AtomicBool::new(false),
                |_| { false }
            )
            .is_err()
        );
        assert!(
            identify(
                &source,
                None,
                view,
                left,
                None,
                &AtomicBool::new(true),
                |_| true
            )
            .is_err()
        );
    }
}
