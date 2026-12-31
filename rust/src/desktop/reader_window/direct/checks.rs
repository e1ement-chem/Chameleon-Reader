//! No active desktop input. Interactive checks below only run when launched
//! in the named isolated desktop created by tools/direct_check.py.
use super::super::{DirectLine, Segment, geometry::Button};
use super::*;

fn editable() -> DirectFrame {
    let lines = (0..5)
        .map(|i| {
            let y = 14 + i * 33;
            let n = if i == 2 { 12 } else { 18 };
            DirectLine {
                area: Rect::new(27, y, n * 15, 16),
                zone: Rect::new(0, y - 7, 416, 31),
                cells: (0..n).map(|k| Rect::new(27 + k * 15, y, 15, 16)).collect(),
                count: n as usize,
                enabled: i != 4,
                ..Default::default()
            }
        })
        .collect();
    DirectFrame {
        lines,
        selected: 1,
        can_undo: true,
        icon_groups: vec![],
    }
}
fn standard() -> (State, Layout) {
    let state = State::new(editable());
    let src = Rect::new(-1300, 220, 416, 180);
    let monitor = Display {
        work: Rect::new(-1920, 0, 1920, 1040),
        dpi: 96,
    };
    let layout = Layout::place(src, monitor, &state.frame, None);
    (state, layout)
}

#[test]
#[ignore = "offscreen editing strip, optional CHAMELEON_NATIVE_UI output"]
fn native_ui_preview_direct() -> Result<()> {
    use crate::desktop::labels::checks::{DPIS, save};
    for dpi in DPIS {
        let state = State::new(editable());
        let display = Display {
            work: Rect::new(-2500, 0, 2500, 1680),
            dpi,
        };
        let layout = Layout::place(Rect::new(-1300, 600, 416, 180), display, &state.frame, None);
        let frame = layout.strip.frame;
        let mut dib = Dib::compatible(null_mut(), frame.w, frame.h)?;
        paint::strip(&mut dib, layout, &state);
        save(&dib, Rect::new(0, 0, frame.w, frame.h), "direct", dpi, true);
    }
    Ok(())
}
#[test]
fn native_palette_direct_targets_have_full_height_and_no_overlap() -> Result<()> {
    use crate::desktop::{
        chrome,
        labels::checks::{DPIS, save},
    };
    let mut state = State::new(editable());
    state.frame.lines[1].limit = 10000;
    for (value, name) in [(22, "night"), (250, "day")] {
        chrome::set_dark(value < 124);
        for dpi in DPIS {
            let display = Display {
                work: Rect::new(-2600, 0, 2600, 1650),
                dpi,
            };
            let layout =
                Layout::place(Rect::new(-1500, 700, 416, 180), display, &state.frame, None);
            let strip = layout.strip;
            let min_side = display.px(32);
            for (i, button) in Button::ORDER.iter().enumerate() {
                let rect = strip.button(*button);
                assert!(
                    rect.w >= min_side && rect.h >= min_side,
                    "{button:?} {rect:?} {dpi}"
                );
                for point in [
                    (rect.x, rect.y),
                    rect.center(),
                    (rect.right() - 1, rect.bottom() - 1),
                ] {
                    assert_eq!(strip.hit(point), Hit::Control(*button));
                }
                for other in &Button::ORDER[..i] {
                    assert_eq!(rect.intersect(strip.button(*other)).area(), 0);
                }
            }
            let b = strip.frame;
            let mut dib = Dib::compatible(null_mut(), b.w, b.h)?;
            paint::strip(&mut dib, layout, &state);
            save(
                &dib,
                Rect::new(0, 0, b.w, b.h),
                &format!("edit-{name}"),
                dpi,
                true,
            );
        }
    }
    Ok(())
}

#[test]
fn spanning_capture_places_tools_on_the_active_line() {
    let source = Rect::new(-600, 200, 1000, 100);
    let mut frame = DirectFrame {
        lines: vec![DirectLine {
            area: Rect::new(750, 32, 140, 20),
            zone: Rect::new(0, 0, 1000, 100),
            enabled: true,
            ..Default::default()
        }],
        ..Default::default()
    };
    let left = Display {
        work: Rect::new(-1920, -100, 1920, 1040),
        dpi: 96,
    };
    for dpi in [96, 120, 144, 192, 240, 288] {
        let right = Display {
            work: Rect::new(0, 0, 2560, 1380),
            dpi,
        };
        frame.lines[0].area = Rect::new(750, 32, 140, 20);
        let check = |layout: Layout, f: &DirectFrame, expected: Display| {
            assert_eq!(layout.display, expected);
            assert_eq!(
                layout.strip.frame.intersect(expected.work),
                layout.strip.frame
            );
            for g in layout.grips.iter().flatten() {
                assert!(
                    [left, right]
                        .iter()
                        .any(|d| d.work.intersect(g.mark) == g.mark)
                );
                assert_eq!(layout.hit(g.mark.center(), f), g.hit);
            }
        };
        // The larger fraction of the full capture is on the left. The
        // selected line and all three controls are entirely to its right.
        let a = Layout::across(source, &[left, right], &frame, None).unwrap();
        assert_eq!(a.grips.iter().flatten().count(), 3);
        check(a, &frame, right);
        // Stretch one line over both screens, then select a run on the far
        // side. Both outer handles must stay available on their own monitor.
        frame.lines[0].area = Rect::new(160, 32, 700, 20);
        frame.lines[0].cells = (0..35)
            .map(|i| Rect::new(160 + i * 20, 32, 20, 20))
            .collect();
        let b = Layout::across(source, &[right, left], &frame, None).unwrap();
        check(b, &frame, left);
        let span = super::super::Selection {
            line: 0,
            start: 31,
            end: 34,
        };
        let c = Layout::across(source, &[left, right], &frame, Some(span)).unwrap();
        check(c, &frame, right);
        assert_eq!(c.grips.iter().flatten().count(), 4);
        for layout in [b, c] {
            assert!(layout.grips[0].unwrap().mark.right() <= 0);
            assert!(layout.grips[1].unwrap().mark.x >= 0);
        }
    }
}

#[test]
fn row_span_and_history() {
    let (mut state, l) = standard();
    let first = state.frame.lines[2].cells[7]
        .shifted(l.source.x, l.source.y)
        .center();
    let last = state.frame.lines[2].cells[2]
        .shifted(l.source.x, l.source.y)
        .center();
    assert_eq!(state.press(&l, first), Some(Action::Select(2)));
    state.motion(&l, last);
    assert!(state.release(&l, last).is_empty());
    let segment = Segment {
        start: 2,
        end: 8,
        percent: 100,
        transparent: false,
    };
    assert_eq!(state.segment(), Some(segment.clone()));
    assert_eq!(
        state.button(Button::Plus),
        [
            Action::Span {
                line: 2,
                segment: Segment {
                    percent: 105,
                    ..segment.clone()
                }
            },
            Action::Commit
        ]
    );
    assert_eq!(
        state.button(Button::Visibility),
        [
            Action::Span {
                line: 2,
                segment: Segment {
                    transparent: true,
                    percent: 105,
                    ..segment
                }
            },
            Action::Commit
        ]
    );
    assert_eq!(state.button(Button::Row), [Action::Select(2)]);
    assert_eq!(
        state.button(Button::Minus),
        [Action::Count { line: 2, delta: -1 }]
    );
    assert_eq!(
        state.button(Button::Plus),
        [Action::Count { line: 2, delta: 1 }]
    );
    assert!(state.flashing());
    assert_eq!(state.button(Button::Visibility), [Action::Toggle(2)]);
    assert_eq!(state.button(Button::All), [Action::SelectAll(true)]);
    assert_eq!(state.button(Button::Reset), [Action::Reset(2)]);
    assert_eq!(state.button(Button::Undo), [Action::Undo]);
    assert_eq!(state.button(Button::Done), [Action::Done]);
    assert_eq!(state.button(Button::Cancel), [Action::Cancel]);
}

#[test]
fn preserving_mixed_widths_is_one_atomic_edit() {
    let (mut state, _) = standard();
    let segment = |start, end, percent, transparent| Segment {
        start,
        end,
        percent,
        transparent,
    };
    let old = vec![
        segment(1, 4, 80, false),
        segment(7, 12, 130, false),
        segment(13, 16, 90, true),
    ];
    state.frame.lines[1].segments = old.clone();
    state.selection = Some(super::super::Selection {
        line: 1,
        start: 2,
        end: 10,
    });
    assert_eq!(
        state.button(Button::Visibility),
        [Action::Spans {
            line: 1,
            segments: vec![
                segment(2, 4, 80, true),
                segment(4, 7, 100, true),
                segment(7, 10, 130, true)
            ]
        }]
    );
    assert!(state.segment().unwrap().transparent);
    assert_eq!(
        state.button(Button::Visibility),
        [Action::Spans {
            line: 1,
            segments: vec![
                segment(2, 4, 80, false),
                segment(4, 7, 100, false),
                segment(7, 10, 130, false)
            ]
        }]
    );
    assert_eq!(state.frame.lines[1].segments, old);
}

#[test]
fn stretching_across_a_transparent_slot_preserves_its_visibility() {
    let (mut state, _) = standard();
    let hidden = Segment {
        start: 3,
        end: 5,
        percent: 100,
        transparent: true,
    };
    state.frame.lines[1].segments = vec![hidden];
    state.selection = Some(super::super::Selection {
        line: 1,
        start: 1,
        end: 8,
    });
    assert!(matches!(
        &state.button(Button::Plus)[..],
        [Action::Resize { line: 1, .. }, Action::Commit]
    ));
    let parts = &state.frame.lines[1].segments;
    assert_eq!(parts.len(), 3);
    assert!(parts.iter().all(|x| x.percent == 105));
    assert_eq!(
        parts.iter().map(|x| x.transparent).collect::<Vec<_>>(),
        [false, true, false]
    );
    state.button(Button::Value);
    assert_eq!(state.frame.lines[1].segments.len(), 1);
    assert!(state.frame.lines[1].segments[0].transparent);
}

#[test]
fn resizing_and_moving_are_absolute() {
    for (hit, expected) in [
        (
            Hit::Move,
            Action::Move {
                line: 1,
                dx: 19,
                dy: 4,
            },
        ),
        (
            Hit::Left,
            Action::Width {
                line: 1,
                left: 46,
                width: 251,
            },
        ),
        (
            Hit::Right,
            Action::Width {
                line: 1,
                left: 27,
                width: 289,
            },
        ),
    ] {
        let (mut state, l) = standard();
        let (x, y) = l
            .grips
            .iter()
            .flatten()
            .find(|g| g.hit == hit)
            .unwrap()
            .mark
            .center();
        assert_eq!(state.press(&l, (x, y)), None);
        let initial = state.motion(&l, (x + 14, y + 3));
        assert!(initial.is_some());
        let mut f = state.frame.clone();
        match initial.unwrap() {
            Action::Move { dx, dy, .. } => {
                f.lines[1].dx = dx;
                f.lines[1].dy = dy;
                f.lines[1].area = f.lines[1].area.shifted(dx, dy);
            }
            Action::Width { left, width, .. } => {
                f.lines[1].area.x = left;
                f.lines[1].area.w = width;
            }
            _ => unreachable!(),
        }
        state.update(f);
        assert_eq!(state.motion(&l, (x + 19, y + 4)), Some(expected));
        assert_eq!(state.motion(&l, (x + 19, y + 4)), None);
        assert_eq!(state.release(&l, (x + 19, y + 4)), [Action::Commit]);
        assert!(!state.interrupt());
    }
    let (mut state, l) = standard();
    let (x, y) = l.grips[0].unwrap().mark.center();
    state.press(&l, (x, y));
    assert_eq!(
        state.release(&l, (x + 800, y)),
        [
            Action::Width {
                line: 1,
                left: 282,
                width: 15
            },
            Action::Commit
        ]
    );
}

#[test]
fn stretch_and_preserve_adjacent_spans() {
    let (mut s, l) = standard();
    s.frame.lines[1].segments.push(Segment {
        start: 3,
        end: 8,
        percent: 110,
        transparent: true,
    });
    let pt = s.frame.lines[1].cells[4]
        .shifted(l.source.x, l.source.y)
        .center();
    s.press(&l, pt);
    s.release(&l, pt);
    let l = Layout::place(l.source, l.display, &s.frame, s.selection);
    let (x, y) = l.grips[3].unwrap().mark.center();
    s.press(&l, (x, y));
    assert_eq!(
        s.release(&l, (x + 15, y)),
        [
            Action::Span {
                line: 1,
                segment: Segment {
                    start: 3,
                    end: 8,
                    percent: 132,
                    transparent: true
                }
            },
            Action::Commit
        ]
    );
    assert_eq!(
        s.button(Button::Reset),
        [Action::Restore {
            line: 1,
            start: 3,
            end: 8
        }]
    );
    assert!(s.selection.is_none());
    let disabled = s.frame.lines[4]
        .area
        .shifted(l.source.x, l.source.y)
        .center();
    assert_eq!(s.press(&l, disabled), Some(Action::Select(4)));
    s.release(&l, disabled);
    assert!(s.button(Button::Plus).is_empty());
    assert_eq!(s.button(Button::Visibility), [Action::Toggle(4)]);
}

#[test]
fn two_letters_or_icons_are_independent() {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_B, VK_J, VK_TAB, VK_U};
    let (mut s, l) = standard();
    let cells = &s.frame.lines[1].cells;
    let points: Vec<_> = cells
        .iter()
        .map(|v| v.shifted(l.source.x, l.source.y).center())
        .collect();
    let (a, b) = (cells[4], cells[9]);
    s.frame.lines[1].ranges = vec![(0, 4), (4, 6), (6, 18)];
    s.press(&l, points[4]);
    assert!(s.release(&l, points[4]).is_empty());
    let span = s.segment().unwrap();
    assert_eq!((span.start, span.end), (4, 6));
    assert_eq!(
        s.key(VK_B, true),
        [Action::Bold {
            line: 1,
            start: 4,
            end: 6
        }]
    );
    assert_eq!(
        s.key(VK_U, true),
        [Action::Underline {
            line: 1,
            start: 4,
            end: 6
        }]
    );
    assert_eq!(
        s.key(VK_J, true),
        [Action::Split {
            line: 1,
            start: 4,
            end: 6
        }]
    );
    s.key(VK_TAB, false);
    assert_eq!(s.segment().unwrap().start, 6);
    s.frame.lines[1].icons = vec![a, b];
    s.press(&l, points[4]);
    assert_eq!(s.release(&l, points[9]), [Action::Protect(a.union(b))]);
    s.frame.icon_groups = vec![vec![a, b]];
    s.press(&l, points[9]);
    assert_eq!(s.release(&l, points[9]), [Action::Protect(a.union(b))]);
    assert!(s.selection.is_none());
    assert!(s.button(Button::Plus).is_empty());
    let pos = l.strip.button(Button::Visibility).center();
    s.press(&l, pos);
    assert_eq!(s.release(&l, pos), [Action::Ungroup(a.union(b))]);
    assert!(s.icon_selection.is_none());
}
#[test]
fn local_keys_and_cancellation() {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
    let (mut s, l) = standard();
    assert_eq!(s.key(VK_Z, false), []);
    assert_eq!(s.key(VK_Z, true), [Action::Undo]);
    assert_eq!(s.key(VK_UP, false), [Action::Select(0)]);
    assert_eq!(s.key(VK_UP, false), []);
    assert_eq!(s.key(VK_DOWN, false), [Action::Select(1)]);
    assert_eq!(s.key(VK_SPACE, false), [Action::Toggle(1)]);
    assert_eq!(
        s.key(VK_LEFT, false),
        [Action::Count { line: 1, delta: -1 }]
    );
    assert_eq!(
        s.key(VK_OEM_PLUS, false),
        [Action::Count { line: 1, delta: 1 }]
    );
    assert_eq!(s.key(VK_ESCAPE, false), [Action::Cancel]);
    assert_eq!(s.key(VK_RETURN, false), [Action::Done]);
    let press = l.strip.button(Button::Done).center();
    s.press(&l, press);
    assert!(
        s.release(&l, l.strip.button(Button::Cancel).center())
            .is_empty()
    );
    let (x, y) = l.grips[2].unwrap().mark.center();
    s.press(&l, (x, y));
    s.motion(&l, (x + 50, y));
    assert!(s.interrupt());
    assert!(s.release(&l, (x + 130, y)).is_empty());
}

fn scales() -> usize {
    let mut checks = 0;
    for work in [
        Rect::new(-1920, -215, 1920, 1040),
        Rect::new(0, 0, 1366, 768),
        Rect::new(50, 50, 370, 570),
        Rect::new(-420, 0, 320, 200),
    ] {
        for dpi in [96, 102, 120, 144, 192, 240, 288] {
            let display = Display { work, dpi };
            for src in [
                Rect::new(work.x, work.y, 14, 19),
                Rect::new(work.right() - 16, work.bottom() - 20, 16, 20),
                Rect::new(work.x + 20, work.y + 5, 185, 39),
                Rect::new(work.center().0 - 80, work.center().1 - 16, 160, 32),
                Rect::new(work.right() - 118, work.y, 118, work.h),
                Rect::new(work.x - 164, work.y + 4, 410, 73),
                work,
            ] {
                let area = Rect::new(0, 0, src.w.min(230), src.h.min(16));
                let f = DirectFrame {
                    lines: vec![DirectLine {
                        area,
                        zone: Rect::new(0, 0, src.w, src.h),
                        enabled: true,
                        ..Default::default()
                    }],
                    ..Default::default()
                };
                let l = Layout::place(src, display, &f, None);
                assert_eq!(l.strip.frame.intersect(work), l.strip.frame, "{l:?}");
                for b in Button::ORDER {
                    let button = l.strip.button(b);
                    assert!(button.area() > 0);
                    assert_eq!(button.intersect(l.strip.frame), button);
                    assert_eq!(l.hit(button.center(), &f), Hit::Control(b));
                }
                if l.selected.is_some_and(|r| r.intersect(work) == r) {
                    assert_eq!(l.grips.iter().flatten().count(), 3, "{l:?}");
                    for g in l.grips.iter().flatten() {
                        assert_eq!(
                            g.mark.intersect(l.selected.unwrap()).area(),
                            0,
                            "{g:?} overlaps ink in {l:?}"
                        );
                        let (x, y) = g.mark.center();
                        assert!(work.contains(x, y));
                        assert_eq!(l.hit((x, y), &f), g.hit, "{g:?} in {l:?}");
                    }
                }
                checks += 1;
            }
        }
    }
    checks
}

#[test]
fn edges_narrow_rows_and_scaling() {
    assert_eq!(scales(), 196);
}

fn draw(dest: &mut image::RgbImage, bitmap: &Dib, area: Rect) {
    let bounds = Rect::image(dest);
    for (n, &value) in bitmap.pixels().iter().enumerate() {
        let [b, g, r, a] = value.to_le_bytes();
        assert!(r <= a && g <= a && b <= a, "non-premultiplied DIB at {n}");
        let (x, y) = (
            area.x + (n as i32 % bitmap.w),
            area.y + (n as i32 / bitmap.w),
        );
        if a == 0 || !bounds.contains(x, y) {
            continue;
        }
        let pixel = dest.get_pixel_mut(x as u32, y as u32);
        for (ch, v) in pixel.0.iter_mut().zip([r, g, b]) {
            *ch = v + ((u32::from(*ch) * u32::from(255 - a) + 127) / 255) as u8;
        }
    }
}

fn synthetic(
    state: &State,
    source: &image::RgbImage,
    dpi: i32,
    work: Rect,
    name: &str,
) -> Result<()> {
    use image::{Rgb, RgbImage};
    let mut canvas = RgbImage::from_pixel(work.w as _, work.h as _, Rgb([242, 245, 250]));
    let region = Rect::image(source).shifted(
        (work.w - source.width() as i32) / 2,
        (work.h - source.height() as i32) / 2 + 24,
    );
    for (x, y, c) in canvas.enumerate_pixels_mut() {
        if region.pad(25, 17).contains(x as _, y as _) {
            *c = Rgb([255, 255, 255]);
        }
    }
    image::imageops::replace(&mut canvas, source, region.x as i64, region.y as i64);
    let work_area = Display { work, dpi };
    let l = Layout::place(region, work_area, &state.frame, state.selection);
    let screen = Screen::new()?;
    let mut outline = Dib::new(&screen, l.canvas.w, l.canvas.h)?;
    paint::outline(&mut outline, l, state);
    assert!(outline.pixels().iter().any(|&v| v != 0));
    for line in &state.frame.lines {
        let r = line
            .area
            .shifted(region.x - l.canvas.x, region.y - l.canvas.y);
        for y in r.y..r.bottom() {
            for x in r.x..r.right() {
                assert_eq!(outline.pixels()[(y * outline.w + x) as usize], 0);
            }
        }
    }
    draw(&mut canvas, &outline, l.canvas);
    let strip = l.strip.frame;
    let mut panel = Dib::new(&screen, strip.w, strip.h)?;
    paint::strip(&mut panel, l, state);
    draw(&mut canvas, &panel, strip);
    if let Some(title) = state.hint() {
        let avoid = region;
        if let Some(r) = l.strip.hint(
            work_area,
            l.strip.button(Button::Value).center(),
            avoid,
            &title,
        ) {
            let mut hint = Dib::new(&screen, r.w, r.h)?;
            paint::hint(&mut hint, l.strip.dpi, &title);
            draw(&mut canvas, &hint, r)
        }
    }
    let mut changed = Vec::new();
    for (x, y, pixel) in source.enumerate_pixels() {
        if pixel.0 != [255; 3]
            && pixel != canvas.get_pixel(region.x as u32 + x, region.y as u32 + y)
        {
            changed.push((x, y));
        }
    }
    assert!(
        changed.is_empty(),
        "{name} changed {} ink pixels. First changed pixel {:?}",
        changed.len(),
        changed.first()
    );
    if name != "blank"
        && let Some(dir) = std::env::var_os("CHAMELEON_DIRECT_PREVIEWS")
    {
        let dir = std::path::Path::new(&dir);
        let ink = source.pixels().filter(|p| p.0 != [255; 3]).count();
        let result = serde_json::json!({"dpi":dpi,"rows":state.frame.lines.len(),"ink_pixels":ink,"changed":changed.len(),"two_rows":l.strip.split});
        std::fs::write(
            dir.join(format!("direct-{name}.json")),
            serde_json::to_vec(&result)?,
        )?;
        canvas.save(dir.join(format!("direct-{name}.png")))?;
    }
    Ok(())
}

#[test]
fn chrome_is_zero_over_text() -> Result<()> {
    let (mut state, _) = standard();
    let source = image::RgbImage::from_pixel(416, 180, image::Rgb([255, 255, 255]));
    for dpi in [96, 102, 120, 144, 192, 288] {
        state.hover = Hit::Control(Button::Plus);
        synthetic(&state, &source, dpi, Rect::new(0, 0, 1450, 710), "blank")?;
    }
    Ok(())
}

#[test]
#[ignore = "Generate the direct editor proof with synthetic text and a private DIB"]
fn render_editor_controls() -> Result<()> {
    use crate::{
        analysis,
        reader::{self, Mode, Page},
    };
    use std::sync::atomic::AtomicBool;
    let src =
        image::load_from_memory(include_bytes!("../../../../assets/example.png"))?.into_rgb8();
    let mut engine = analysis::open_ocr()?;
    let mut doc = analysis::analyze(&mut engine, src, false, &AtomicBool::new(false), |_, _| {})?;
    ensure!(doc.lines.len() == 5, "missing example lines");
    let text = include_str!("../../../../assets/sample.txt")
        .chars()
        .collect::<Vec<_>>();
    let region = Rect::new(0, 0, 820, 456);
    let next = |doc: &crate::model::Document| reader::paginate(doc, &text, 0, false);
    let build = |doc: &crate::model::Document, p: &Page, i, undo| {
        State::new(DirectFrame::build(doc, p, i, undo))
    };
    let page = next(&doc);
    let mut s = build(&doc, &page, 1, false);
    s.hover = Hit::Label(3);
    let cover = reader::render(&doc, &page, Mode::Replace);
    synthetic(&s, &cover, 96, region, "line")?;
    synthetic(&s, &cover, 120, Rect::new(0, 0, 620, 536), "narrow")?;
    s.button(Button::Minus);
    doc.lines[1].tune.limit = page.rows[1].positions.len() - 1;
    let shortened = next(&doc);
    s.update(DirectFrame::build(&doc, &shortened, 1, true));
    s.hover = Hit::Control(Button::Minus);
    synthetic(
        &s,
        &reader::render(&doc, &shortened, Mode::Replace),
        102,
        region,
        "count",
    )?;
    let segment = Segment {
        start: 4,
        end: 10,
        transparent: false,
        percent: 115,
    };
    reader::set_segment(&mut doc.lines[1].tune, segment.clone());
    let stretched = next(&doc);
    let mut s = build(&doc, &stretched, 1, true);
    s.selection = Some(super::super::Selection {
        line: 1,
        start: 4,
        end: 10,
    });
    synthetic(
        &s,
        &reader::render(&doc, &stretched, Mode::Replace),
        120,
        region,
        "span",
    )?;
    reader::set_segment(
        &mut doc.lines[1].tune,
        Segment {
            transparent: true,
            ..segment
        },
    );
    let transparent = next(&doc);
    s.update(DirectFrame::build(&doc, &transparent, 1, true));
    synthetic(
        &s,
        &reader::render(&doc, &transparent, Mode::Replace),
        96,
        region,
        "slot",
    )?;
    let mut varied = doc.clone();
    reader::set_segment(
        &mut varied.lines[1].tune,
        Segment {
            start: 1,
            end: 4,
            percent: 85,
            transparent: false,
        },
    );
    let original = next(&varied);
    let mut mixed = build(&varied, &original, 1, true);
    mixed.selection = Some(super::super::Selection {
        line: 1,
        start: 2,
        end: 11,
    });
    let commands = mixed.button(Button::Visibility);
    let [Action::Spans { line, segments }] = commands.as_slice() else {
        panic!("expected one edit")
    };
    for part in segments {
        reader::set_segment(&mut varied.lines[*line].tune, part.clone());
    }
    let after = next(&varied);
    assert_eq!(original.end, after.end);
    for (old, new) in original.rows.iter().zip(&after.rows) {
        assert_eq!(old.positions, new.positions);
        assert_eq!(old.text, new.text);
    }
    mixed.update(DirectFrame::build(&varied, &after, 1, true));
    synthetic(
        &mixed,
        &reader::render(&varied, &after, Mode::Replace),
        96,
        region,
        "mixed",
    )?;
    doc.lines[1].tune.enabled = false;
    let kept = next(&doc);
    s.update(DirectFrame::build(&doc, &kept, 1, true));
    synthetic(
        &s,
        &reader::render(&doc, &kept, Mode::Replace),
        96,
        region,
        "kept",
    )?;
    Ok(())
}

// Guard the two tests creating real HWNDs with a name checked against the
// actual Win32 desktop of this thread. An ordinary --include-ignored run
// must never put these windows on a developer's active desktop.
fn isolated() -> Result<std::path::PathBuf> {
    use std::ffi::c_void;
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetThreadDesktop(thread: u32) -> *mut c_void;
        fn GetUserObjectInformationW(
            h: *mut c_void,
            index: i32,
            out: *mut c_void,
            bytes: u32,
            needed: *mut u32,
        ) -> i32;
    }
    let expected = std::env::var("CHAMELEON_DIRECT_DESKTOP")?;
    ensure!(expected.starts_with("ChameleonDirectTest"));
    let mut name = [0u16; 256];
    let mut bytes = 0;
    unsafe {
        let desktop = GetThreadDesktop(GetCurrentThreadId());
        ensure!(!desktop.is_null());
        ensure!(
            GetUserObjectInformationW(
                desktop,
                2,
                name.as_mut_ptr().cast(),
                size_of_val(&name) as u32,
                &mut bytes
            ) != 0
        );
    }
    let n = name.iter().position(|&x| x == 0).unwrap_or(name.len());
    ensure!(
        String::from_utf16(&name[..n])? == expected,
        "refusing to show test windows outside the private desktop"
    );
    let folder = std::path::PathBuf::from(
        std::env::var_os("CHAMELEON_DIRECT_PREVIEWS").context("missing private test directory")?,
    );
    let log = folder.join("test-failure.log");
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |error| {
        let _ = std::fs::write(&log, error.to_string());
        default(error);
    }));
    Ok(folder)
}

struct Host(HWND);
impl Host {
    fn new() -> Result<Self> {
        unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(DefWindowProcW),
                hInstance: GetModuleHandleW(null()),
                lpszClassName: w!("Chameleon.DirectSyntheticHost"),
                ..Default::default()
            };
            ensure!(RegisterClassW(&class) != 0 || GetLastError() == ERROR_CLASS_ALREADY_EXISTS);
            let h = handle(
                CreateWindowExW(
                    WS_EX_TOOLWINDOW,
                    class.lpszClassName,
                    w!("Test document"),
                    WS_POPUP,
                    8,
                    8,
                    760,
                    520,
                    null_mut(),
                    null_mut(),
                    class.hInstance,
                    null(),
                ),
                "test host",
            )?;
            ShowWindow(h, SW_SHOW);
            Ok(Self(h))
        }
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.0);
        }
    }
}
fn screen_hit((x, y): Point) -> HWND {
    unsafe { WindowFromPoint(POINT { x, y }) }
}

fn local_point(h: HWND, (x, y): Point) -> isize {
    let mut pt = POINT { x, y };
    assert_ne!(unsafe { ScreenToClient(h, &mut pt) }, 0);
    ((pt.x as u16 as u32) | ((pt.y as u16 as u32) << 16)) as isize
}

fn dispatch(editor: &mut Direct, h: HWND, msg: u32, pt: Point) -> Vec<Action> {
    unsafe {
        SendMessageW(h, msg, 0, local_point(h, pt));
        let mut commands = Vec::new();
        let mut m = MSG::default();
        for _ in 0..50 {
            if PeekMessageW(&mut m, null_mut(), DOWN, RIGHT_END, PM_REMOVE) == 0 {
                break;
            }
            if let Some(a) = editor.message(&m) {
                commands.push(a)
            }
        }
        commands
    }
}

#[test]
#[ignore = "requires tools/direct_check.py and a separate noninteractive desktop"]
fn isolated_native_route() -> Result<()> {
    let out = isolated()?;
    let host = Host::new()?;
    let src = Rect::new(154, 183, 416, 180);
    let mut d = Direct::new(editable())?;
    let spot = d.state.frame.lines[2].area.shifted(src.x, src.y).center();
    let previous = unsafe { GetForegroundWindow() };
    d.tick(src, Some(spot))?;
    let layout = d.painted.unwrap().layout;
    let (input, bar, mark) = (d.input.hwnd, d.bar.hwnd, d.outline.hwnd);
    assert_eq!(
        previous,
        unsafe { GetForegroundWindow() },
        "editor activation on entry"
    );
    assert_ne!(
        unsafe { GetWindowLongPtrW(input, GWL_EXSTYLE) as u32 } & WS_EX_NOREDIRECTIONBITMAP,
        0
    );
    assert_ne!(
        unsafe { GetWindowLongPtrW(mark, GWL_EXSTYLE) as u32 } & WS_EX_TRANSPARENT,
        0
    );
    assert_eq!(
        unsafe { SendMessageW(input, WM_MOUSEACTIVATE, 0, 0) },
        MA_NOACTIVATE as isize
    );
    assert_eq!(screen_hit(spot), input, "text area must intercept input");
    assert_eq!(
        screen_hit((src.x - 9, src.y - 5)),
        host.0,
        "transparent gap"
    );
    assert_eq!(
        screen_hit(layout.strip.button(Button::Plus).center()),
        bar,
        "button hit target"
    );
    for g in layout.grips.iter().flatten() {
        assert_eq!(screen_hit(g.mark.center()), input, "grip {:?}", g.hit);
    }
    assert!(
        !keyboard_owner(input),
        "merely showing the editor must not take focus"
    );
    assert!(dispatch(&mut d, input, WM_RBUTTONDOWN, spot).is_empty());
    assert!(dispatch(&mut d, input, WM_RBUTTONUP, (src.x - 10, src.y - 20)).is_empty());
    assert_eq!(
        dispatch(&mut d, input, WM_LBUTTONDOWN, spot),
        [Action::Select(2)]
    );
    assert!(dispatch(&mut d, input, WM_LBUTTONUP, spot).is_empty());
    d.tick(src, Some(spot))?;
    let layout = d.painted.unwrap().layout;
    assert!(dispatch(&mut d, input, WM_RBUTTONDOWN, spot).is_empty());
    assert_eq!(
        dispatch(&mut d, input, WM_RBUTTONUP, spot),
        [Action::Toggle(2)]
    );
    let keyboard = keyboard_owner(input);
    assert!(
        keyboard,
        "focused={:?}, foreground={:?}, input={:?}",
        unsafe { GetFocus() },
        unsafe { GetForegroundWindow() },
        input
    );
    if keyboard {
        unsafe {
            SendMessageW(input, WM_KEYDOWN, VK_SPACE as usize, 0);
        }
        let mut key = MSG::default();
        assert_ne!(
            unsafe { PeekMessageW(&mut key, input, KEY, KEY, PM_REMOVE) },
            0
        );
        assert_eq!(d.message(&key), Some(Action::Toggle(2)));
    }
    let range = (2usize, 7usize);
    let cell = |i: usize| editable().lines[2].cells[i].shifted(src.x, src.y).center();
    assert!(dispatch(&mut d, input, WM_LBUTTONDOWN, cell(range.0)).is_empty());
    dispatch(&mut d, input, WM_MOUSEMOVE, cell(range.1 - 1));
    dispatch(&mut d, input, WM_LBUTTONUP, cell(range.1 - 1));
    d.tick(src, Some(cell(range.1 - 1)))?;
    let grip = d.painted.unwrap().layout.grips[3].unwrap();
    let (x, y) = grip.mark.center();
    assert_eq!(screen_hit((x, y)), input);
    dispatch(&mut d, input, WM_LBUTTONDOWN, (x, y));
    let first = dispatch(&mut d, input, WM_MOUSEMOVE, (x + 10, y));
    assert!(matches!(first.as_slice(), [Action::Span { line: 2, .. }]));
    for n in 11..=20 {
        dispatch(&mut d, input, WM_MOUSEMOVE, (x + n, y));
    }
    let last = dispatch(&mut d, input, WM_LBUTTONUP, (x + 30, y));
    assert_eq!(
        last,
        [
            Action::Span {
                line: 2,
                segment: Segment {
                    start: 2,
                    end: 7,
                    percent: 140,
                    transparent: false
                }
            },
            Action::Commit
        ]
    );
    let pt = layout.strip.button(Button::Visibility).center();
    assert!(dispatch(&mut d, bar, WM_LBUTTONDOWN, pt).is_empty());
    assert_eq!(
        dispatch(&mut d, bar, WM_LBUTTONUP, pt),
        [
            Action::Span {
                line: 2,
                segment: Segment {
                    start: 2,
                    end: 7,
                    percent: 140,
                    transparent: true
                }
            },
            Action::Commit
        ]
    );
    let pt = layout.strip.button(Button::Row).center();
    dispatch(&mut d, bar, WM_LBUTTONDOWN, pt);
    assert_eq!(dispatch(&mut d, bar, WM_LBUTTONUP, pt), [Action::Select(2)]);
    d.tick(src, Some(pt))?;
    for (button, action) in [
        (Button::Minus, Action::Count { line: 2, delta: -1 }),
        (Button::Plus, Action::Count { line: 2, delta: 1 }),
        (Button::Value, Action::Count { line: 2, delta: 0 }),
        (Button::Visibility, Action::Toggle(2)),
        (Button::All, Action::SelectAll(true)),
        (Button::Reset, Action::Reset(2)),
        (Button::Undo, Action::Undo),
        (Button::Cancel, Action::Cancel),
        (Button::Done, Action::Done),
    ] {
        let at = layout.strip.button(button).center();
        d.tick(src, Some(at))?;
        assert!(dispatch(&mut d, bar, WM_LBUTTONDOWN, at).is_empty());
        assert_eq!(dispatch(&mut d, bar, WM_LBUTTONUP, at), [action]);
    }
    for (index, expected) in [
        (
            0,
            Action::Width {
                line: 2,
                left: 32,
                width: 175,
            },
        ),
        (
            1,
            Action::Width {
                line: 2,
                left: 27,
                width: 185,
            },
        ),
        (
            2,
            Action::Move {
                line: 2,
                dx: 5,
                dy: 3,
            },
        ),
    ] {
        let (x, y) = layout.grips[index].unwrap().mark.center();
        dispatch(&mut d, input, WM_LBUTTONDOWN, (x, y));
        assert_eq!(
            dispatch(&mut d, input, WM_LBUTTONUP, (x + 5, y + 3)),
            [expected, Action::Commit]
        );
    }
    // A cancelled drag must release Windows mouse capture without applying
    // a queued trailing adjustment or letting it commit on the next click.
    let (x, y) = layout.grips[1].unwrap().mark.center();
    dispatch(&mut d, input, WM_LBUTTONDOWN, (x, y));
    assert_eq!(unsafe { GetCapture() }, input);
    assert_eq!(
        dispatch(&mut d, input, WM_MOUSEMOVE, (x + 23, y)),
        [Action::Width {
            line: 2,
            left: 27,
            width: 203
        }]
    );
    dispatch(&mut d, input, WM_MOUSEMOVE, (x + 25, y));
    unsafe {
        SendMessageW(input, WM_KEYDOWN, VK_ESCAPE as usize, 0);
    }
    let mut key = MSG::default();
    assert_ne!(
        unsafe { PeekMessageW(&mut key, input, KEY, KEY, PM_REMOVE) },
        0
    );
    assert_eq!(d.message(&key), Some(Action::Cancel));
    assert!(unsafe { GetCapture() }.is_null());
    assert!(dispatch(&mut d, input, WM_LBUTTONUP, (x + 125, y)).is_empty());

    // Real involuntary loss (e.g. an OS modal dialog) finalizes at the last
    // valid position. No other application or real pointer is involved.
    dispatch(&mut d, input, WM_LBUTTONDOWN, (x, y));
    assert_eq!(
        dispatch(&mut d, input, WM_MOUSEMOVE, (x + 9, y)),
        [Action::Width {
            line: 2,
            left: 27,
            width: 189
        }]
    );
    unsafe {
        ReleaseCapture();
    }
    let mut external = MSG::default();
    assert_ne!(
        unsafe { PeekMessageW(&mut external, input, LOST, LOST, PM_REMOVE) },
        0
    );
    assert_eq!(d.message(&external), Some(Action::Commit));
    assert!(dispatch(&mut d, input, WM_LBUTTONUP, (x + 29, y)).is_empty());
    d.hide();
    assert_eq!(screen_hit(spot), host.0);
    assert_eq!(unsafe { IsWindowVisible(input) }, 0);
    assert_eq!(unsafe { IsWindowVisible(bar) }, 0);
    d.tick(src, Some(spot))?;
    assert_eq!(screen_hit(spot), input);
    drop(d);
    assert_eq!(screen_hit(spot), host.0);
    for h in [input, bar, mark] {
        assert_eq!(unsafe { IsWindow(h) }, 0);
    }
    let data = serde_json::json!({"body_intercepts":true,"controls_intercept":true,"grips_intercept":true,
      "transparent_gap":true,"restored_on_hide_and_drop":true,"keyboard_focus_after_click":keyboard,
      "row_commands":9,"drag_range":[range.0,range.1],"span_percent":140,"coalesced_commit":true,
      "escape_releases_capture":true,"capture_loss_finishes_once":true});
    std::fs::write(out.join("native.json"), serde_json::to_vec(&data)?)?;
    Ok(())
}

fn owned_window(name: *const u16) -> HWND {
    let h = unsafe { FindWindowW(w!("Chameleon.DirectEdit"), name) };
    assert_ne!(h, null_mut());
    assert_eq!(crate::desktop::pid(h), std::process::id());
    assert_ne!(unsafe { IsWindowVisible(h) }, 0);
    h
}

fn post_pointer(h: HWND, input: u32, p: Point) {
    assert_eq!(crate::desktop::pid(h), std::process::id());
    assert_ne!(unsafe { PostMessageW(h, input, 0, local_point(h, p)) }, 0);
}

#[test]
#[ignore = "requires tools/direct_check.py and a separate noninteractive desktop"]
fn isolated_reader_loop() -> Result<()> {
    use crate::desktop::{Presentation, ReaderWindow};
    use std::sync::mpsc;
    let output = isolated()?;
    let host = Host::new()?;
    let (tx, rx) = mpsc::channel::<Action>();
    let reader = ReaderWindow::with_tools(
        vec![],
        false,
        false,
        || {},
        |_| {},
        move |a| {
            let _ = tx.send(a);
        },
    )?;
    let source = image::RgbImage::from_pixel(416, 180, image::Rgb([252, 253, 254]));
    let click = |h: HWND, p: Point| {
        post_pointer(h, WM_LBUTTONDOWN, p);
        post_pointer(h, WM_LBUTTONUP, p);
    };
    let receive = |stage: &str| {
        rx.recv_timeout(Duration::from_secs(3))
            .unwrap_or_else(|e| panic!("missing {stage} / {e:?}, renderer {:?}", reader.error()))
    };
    let mut completed = 0;
    let mut previews = 0;
    let mut moves = 0;
    for cycle in 0..8 {
        let region = Rect::new(158 + cycle * 3, 185 + cycle * 2, 416, 180);
        let present = |frame: Option<DirectFrame>| {
            reader.present(
                source.clone(),
                region,
                None,
                None,
                Some(Presentation {
                    direct: frame,
                    ..Default::default()
                }),
            )
        };
        let mut data = editable();
        let base = data.lines[1].area.shifted(region.x, region.y).center();
        present(None)?;
        let reading = unsafe { FindWindowW(w!("Chameleon.ReadingInput"), std::ptr::null()) };
        assert_eq!(crate::desktop::pid(reading), std::process::id());
        assert_eq!(screen_hit(base), reading, "normal reader must own this hit");
        present(Some(data.clone()))?;
        assert_eq!(unsafe { IsWindowVisible(reading) }, 0);
        let input = owned_window(w!("变色龙 · 原位编辑"));
        let tools = owned_window(w!("变色龙 · 行内工具"));
        assert_eq!(
            screen_hit(base),
            input,
            "editing window must catch this row"
        );
        let display = display_for(region).unwrap();
        let row = cycle as usize % 3 + 1;
        if row != data.selected {
            let spot = data.lines[row].area.shifted(region.x, region.y).center();
            click(input, spot);
            assert_eq!(receive("select"), Action::Select(row));
            data.selected = row;
            present(Some(data.clone()))?;
        }
        let l = Layout::place(region, display, &data, None);
        let plus = l.strip.button(Button::Plus).center();
        assert_eq!(screen_hit(plus), tools);
        click(tools, plus);
        assert_eq!(
            receive("count button"),
            Action::Count {
                line: row,
                delta: 1
            }
        );
        data.lines[row].limit = data.lines[row].count + 1;
        present(Some(data.clone()))?;

        let (x, y) = l.grips[1].unwrap().mark.center();
        post_pointer(input, WM_LBUTTONDOWN, (x, y));
        post_pointer(input, WM_MOUSEMOVE, (x + 1, y));
        moves += 1;
        let mut intermediate = data.clone();
        intermediate.lines[row].area.w += 1;
        let first = receive("initial drag preview");
        assert_eq!(
            first,
            Action::Width {
                line: row,
                left: data.lines[row].area.x,
                width: intermediate.lines[row].area.w
            }
        );
        previews += 1;
        // Update the real input region *while the button is held*. The
        // final adjustment must still be relative to the original anchor.
        present(Some(intermediate))?;
        for step in 2..45 {
            post_pointer(input, WM_MOUSEMOVE, (x + step, y));
            moves += 1;
        }
        post_pointer(input, WM_LBUTTONUP, (x + 45, y));
        let mut last = None;
        loop {
            match receive("width drag") {
                Action::Width { line, left, width } => {
                    assert_eq!(line, row);
                    assert_eq!(left, data.lines[row].area.x);
                    last = Some(width);
                    previews += 1;
                }
                Action::Commit => break,
                unexpected => panic!("unexpected command {unexpected:?}"),
            }
        }
        assert_eq!(last, Some(data.lines[row].area.w + 45));
        data.lines[row].area.w = last.unwrap();
        present(Some(data.clone()))?;

        let begin = data.lines[row].cells[1]
            .shifted(region.x, region.y)
            .center();
        let end = data.lines[row].cells[4]
            .shifted(region.x, region.y)
            .center();
        post_pointer(input, WM_LBUTTONDOWN, begin);
        post_pointer(input, WM_MOUSEMOVE, end);
        post_pointer(input, WM_LBUTTONUP, end);
        click(tools, l.strip.button(Button::Visibility).center());
        assert_eq!(
            receive("span button"),
            Action::Span {
                line: row,
                segment: Segment {
                    start: 1,
                    end: 5,
                    percent: 100,
                    transparent: true
                }
            }
        );
        assert_eq!(receive("commit span"), Action::Commit);
        click(tools, l.strip.button(Button::Undo).center());
        assert_eq!(receive("undo"), Action::Undo);
        let done = cycle % 2 == 0;
        click(
            tools,
            l.strip
                .button(if done { Button::Done } else { Button::Cancel })
                .center(),
        );
        assert_eq!(
            receive("dismiss"),
            if done { Action::Done } else { Action::Cancel }
        );
        present(None)?;
        for h in [input, tools] {
            assert_eq!(unsafe { IsWindow(h) }, 0);
        }
        assert_eq!(
            screen_hit(base),
            reading,
            "closing must restore reading input"
        );
        assert!(rx.try_recv().is_err());
        assert!(reader.error().is_none());
        completed += 1;
    }
    reader.hide();
    assert_eq!(screen_hit((230, 227)), host.0);
    drop(reader);
    let report = serde_json::json!({
        "cycles":completed,"done":completed/2,"cancelled":completed/2,
        "width_mouse_moves":moves,"width_commands":previews,"all_final_widths_received":true,
        "commit_per_drag":1,"updated_mid_drag":true,
        "span_transparency_before_undo":true,"reading_input_restored":true,"host_after_hide":true
    });
    std::fs::write(output.join("loop.json"), serde_json::to_vec(&report)?)?;
    Ok(())
}

#[test]
#[ignore = "Mixed-font synthetic control proof and glyph geometry"]
fn proportional_english_span() -> Result<()> {
    use crate::{
        analysis,
        reader::{self, Mode},
    };
    use std::sync::atomic::AtomicBool;
    let src = image::load_from_memory(include_bytes!("../../../../tests/multiface/office.png"))?
        .into_rgb8();
    let mut engine = analysis::open_ocr()?;
    let mut doc = analysis::analyze(&mut engine, src, false, &AtomicBool::new(false), |_, _| {})?;
    let spec: serde_json::Value =
        serde_json::from_str(include_str!("../../../../tests/multiface/cases.json"))?;
    let targets = spec["groups"]["mixed"]["replace"].as_array().unwrap();
    assert_eq!(doc.lines.len(), targets.len());
    for (line, target) in doc.lines.iter_mut().zip(targets) {
        let value = target.as_str().unwrap();
        line.tune.limit = value.chars().count();
        line.tune.literal = Some(value.to_owned());
        line.tune.enabled = true;
    }
    let page = reader::paginate(&doc, &[], 0, false);
    let mut s = State::new(DirectFrame::build(&doc, &page, 0, true));
    let work = Rect::new(0, 0, 902, 652);
    let region = Rect::image(&doc.source).shifted(211, 198);
    let layout = Layout::place(region, Display { work, dpi: 120 }, &s.frame, None);
    let word = page.rows[0].text.split(' ').nth(1).unwrap();
    let start = page.rows[0].text.chars().take_while(|c| *c != ' ').count() + 1;
    let end = start + word.chars().count();
    let cells = &s.frame.lines[0].cells;
    assert!(
        cells[start..end].windows(2).any(|w| w[0].w != w[1].w),
        "need proportional glyphs"
    );
    let first = cells[start].shifted(region.x, region.y).center();
    let last = cells[end - 1].shifted(region.x, region.y).center();
    s.press(&layout, last);
    s.motion(&layout, first);
    s.release(&layout, first);
    let range = s.selection.unwrap();
    assert_eq!((range.start, range.end), (start, end));
    synthetic(
        &s,
        &reader::render(&doc, &page, Mode::Replace),
        120,
        work,
        "english",
    )?;
    Ok(())
}
