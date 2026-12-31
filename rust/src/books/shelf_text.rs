//! A shelf location is tentative until the reader explicitly accepts it.
//! Only lay out text near the visible position. UTF-8 byte offsets never
//! enter the reader, which indexes Unicode scalars.
use super::*;

const BLOCK: usize = 1024;
const LEADING: f32 = 26.;

fn window(text: &[char], anchor: usize) -> std::ops::Range<usize> {
    let base = anchor.min(text.len()) / BLOCK * BLOCK;
    let left = base.saturating_sub(BLOCK);
    // Prefer a paragraph boundary so scrolling across a block keeps the
    // previous line breaks. Scanning the entire paragraph is unnecessary.
    let from = left.saturating_sub(256);
    let start = text[from..left]
        .iter()
        .rposition(|c| *c == '\n')
        .map_or(left, |i| from + i + 1);
    start..(base + 3 * BLOCK).min(text.len())
}

struct Page {
    layout: std::sync::Arc<Galley>,
    starts: Vec<usize>,
}

impl Page {
    fn new(ui: &Ui, text: &[char], anchor: usize, width: f32) -> Self {
        let range = window(text, anchor);
        let mut job = egui::text::LayoutJob::default();
        job.wrap.max_width = width;
        job.append(
            &text[range.clone()].iter().collect::<String>(),
            0.,
            TextFormat {
                font_id: reg(16.),
                color: palette().text,
                line_height: Some(LEADING),
                ..Default::default()
            },
        );
        let layout = ui.fonts(|f| f.layout_job(job));
        let mut offset = range.start;
        let starts = layout
            .rows
            .iter()
            .map(|r| {
                let at = offset;
                offset += r.char_count_including_newline();
                at
            })
            .collect();
        Self { layout, starts }
    }

    fn row(&self, at: usize) -> usize {
        self.starts
            .partition_point(|&start| start <= at)
            .saturating_sub(1)
    }

    fn first(&self, y: f32) -> usize {
        self.layout
            .rows
            .partition_point(|r| r.max_y() <= y)
            .min(self.starts.len() - 1)
    }

    fn point(&self, x: f32, y: f32) -> Option<usize> {
        let i = self.first(y);
        let row = &self.layout.rows[i];
        if row.glyphs.is_empty()
            || y < row.min_y()
            || y >= row.max_y()
            || x > row.rect.right() + 12.
        {
            return None;
        }
        // Hit the painted glyph even on its right half. A nearest-caret
        // calculation would choose the next character for that half.
        let pos = row
            .glyphs
            .partition_point(|g| g.max_x() <= x)
            .min(row.glyphs.len() - 1);
        Some(self.starts[i] + pos)
    }

    fn end_scroll(&self, height: f32) -> f32 {
        (self.layout.rect.bottom() - height).max(0.)
    }
}

fn reading_position(a: &Editor, pos: usize) -> usize {
    let text = &a.reader.text;
    let at = pos.min(text.len().saturating_sub(1));
    if text.get(at).is_none_or(|c| !c.is_whitespace()) {
        return at;
    }
    // Consecutive empty lines or trailing blanks must never cause a scan
    // through the rest of a long document on a slider drag.
    text[at..(at + BLOCK).min(text.len())]
        .iter()
        .position(|c| !c.is_whitespace())
        .map_or(at, |i| at + i)
}

/// Only handle paging gestures over this pane. The independent book list
/// owns its own wheel events, and active input fields keep all edit keys.
pub(super) fn body(a: &mut Editor, ui: &mut Ui, area: Rect) -> bool {
    let c = palette();
    if a.reader.text.is_empty() {
        label(ui, area.center(), MID, "选择一本书", reg(14.), c.label);
        return false;
    }
    let response = ui.interact(area, ui.id().with("shelf-original"), Sense::click());
    if response.has_focus() {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                response.id,
                egui::EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    ..Default::default()
                },
            )
        });
    }
    ui.painter().rect_filled(area, 8, c.base);
    let viewport = area.shrink2(vec2(if area.width() < 360. { 12. } else { 19. }, 11.));
    let width = viewport.width().clamp(40., 592.);
    let x = viewport.center().x - width * 0.5;
    let focused = response.has_focus();
    let keyboard = focused || !ui.ctx().wants_keyboard_input();
    // Resolve long jumps before layout so switching chunks never flashes
    // an empty body, even across a multi-megabyte novel.
    if keyboard {
        let key = ui.input(|i| {
            (!i.modifiers.command && !i.modifiers.alt)
                .then(|| {
                    [Key::Home, Key::End, Key::F3]
                        .into_iter()
                        .find(|&k| i.key_pressed(k))
                })
                .flatten()
        });
        match key {
            Some(Key::Home) => a.preview_book_at(0, 0),
            Some(Key::End) => {
                let last = a.reader.text.len() - 1;
                let lo = last.saturating_sub(BLOCK);
                let end = a.reader.text[lo..]
                    .iter()
                    .rposition(|c| !c.is_whitespace())
                    .map_or(last, |i| lo + i);
                a.preview_book_at(end, 0);
            }
            Some(Key::F3) if a.lookup.complete() && a.lookup.len() > 0 => {
                let idx = a
                    .lookup
                    .neighbour(a.shelf_position(), !ui.input(|i| i.modifiers.shift));
                if let Some(hit) = a.lookup.position(idx) {
                    a.lookup.select(idx);
                    a.preview_book_at(hit, a.lookup.width());
                }
            }
            _ => {}
        }
        if key.is_some() {
            response.request_focus();
            ui.ctx().request_repaint();
        }
    }
    let mut pos = a.shelf_position();
    if a.lookup.preview.origin != a.reader.offset {
        a.preview_book_at(pos, 0);
    }
    let front = a.lookup.preview.top.unwrap_or(pos);
    let page = Page::new(ui, &a.reader.text, front, width);
    let mut y = page.layout.rows[page.row(front)].min_y() + a.lookup.preview.inset;
    let step = page.layout.rows[0].height().max(1.);
    let extent = (viewport.height() / step).floor().max(1.) * step;
    let viewport = Rect::from_center_size(viewport.center(), vec2(width, extent)).intersect(area);
    if a.lookup.preview.top.is_none()
        && a.chapters
            .binary_search_by_key(&pos, |(offset, _)| *offset)
            .is_err()
    {
        y -= (extent / step * 0.2).floor() * step;
    }
    y = y.clamp(0., page.end_scroll(extent));
    let old_y = y;
    let mut commit = false;
    let mut seek = None;
    let mut key_active = false;
    if keyboard {
        ui.input(|i| {
            if !i.modifiers.command && !i.modifiers.alt {
                let page_step = ((extent / step).round() - 1.).max(1.) * step;
                if i.key_pressed(Key::PageDown) {
                    y += page_step;
                }
                if i.key_pressed(Key::PageUp) {
                    y -= page_step;
                }
                let (left, right) = (
                    i.key_pressed(Key::ArrowLeft),
                    i.key_pressed(Key::ArrowRight),
                );
                if left || right {
                    let next = if left {
                        pos.saturating_sub(1)
                    } else {
                        (pos + 1).min(a.reader.text.len() - 1)
                    };
                    let text = &a.reader.text;
                    seek = Some(if left && text[next].is_whitespace() {
                        let lo = next.saturating_sub(BLOCK);
                        text[lo..next]
                            .iter()
                            .rposition(|c| !c.is_whitespace())
                            .map_or(next, |k| lo + k)
                    } else {
                        next
                    });
                }
                let (up, down) = (i.key_pressed(Key::ArrowUp), i.key_pressed(Key::ArrowDown));
                if up || down {
                    let row = page.row(pos);
                    let column = pos.saturating_sub(page.starts[row]);
                    let mut j = row;
                    while let Some(index) = if up {
                        j.checked_sub(1)
                    } else {
                        (j + 1 < page.starts.len()).then_some(j + 1)
                    } {
                        let target = &page.layout.rows[index];
                        if !target.glyphs.is_empty() {
                            seek = Some(page.starts[index] + column.min(target.glyphs.len() - 1));
                            break;
                        }
                        j = index;
                    }
                }
                key_active = seek.is_some() || old_y != y;
                commit = focused && i.key_pressed(Key::Enter);
            }
        });
    }
    if response.hovered() {
        y -= ui.input(|i| {
            if i.modifiers.command || i.modifiers.alt {
                0.
            } else {
                i.smooth_scroll_delta.y
            }
        });
    }
    y = y.clamp(0., page.end_scroll(extent));
    let mut origin = pos2(x, viewport.top() - y);
    if let Some(mouse) = response.hover_pos().filter(|p| viewport.contains(*p)) {
        let local = mouse - origin;
        if let Some(index) = page.point(local.x, local.y) {
            ui.ctx().set_cursor_icon(CursorIcon::Text);
            if response.clicked_by(PointerButton::Primary) {
                a.lookup.preview.picked = Some([mouse.x, mouse.y]);
                seek = Some(index);
                response.request_focus();
            }
        }
    }
    if let Some(index) = seek {
        pos = reading_position(a, index);
        if pos < page.starts[0] || pos >= page.starts[0] + page.layout.text().chars().count() {
            a.preview_book_at(pos, 0);
            ui.ctx().request_repaint();
            return false;
        }
        let row = &page.layout.rows[page.row(pos)];
        if row.min_y() < y {
            y = row.min_y()
        }
        if row.max_y() > y + extent {
            y = (row.max_y() - extent).max(0.)
        }
        a.lookup.preview.selected = Some(pos);
        a.lookup.preview.match_chars = 0;
    } else if old_y != y {
        let selected = &page.layout.rows[page.row(pos)];
        if selected.max_y() <= y || selected.min_y() >= y + extent {
            let j = page.first(y + step * 0.6);
            pos = reading_position(a, page.starts[j]);
            a.lookup.preview.selected = Some(pos);
            a.lookup.preview.match_chars = 0;
        }
    }
    if key_active {
        response.request_focus()
    }
    if key_active || old_y != y {
        a.lookup.preview.picked = None;
    }
    let first = page.first(y);
    a.lookup.preview.top = Some(page.starts[first]);
    a.lookup.preview.inset = y - page.layout.rows[first].min_y();
    origin.y = viewport.top() - y;
    let painter = ui
        .painter()
        .with_clip_rect(viewport.intersect(ui.clip_rect()));
    let end = pos + a.lookup.preview.match_chars.max(1);
    for (i, row) in page.layout.rows.iter().enumerate().skip(page.row(pos)) {
        let row_start = page.starts[i];
        if row_start >= end {
            break;
        }
        let start = pos.saturating_sub(row_start);
        let beyond = (end - row_start).min(row.glyphs.len());
        if beyond <= start {
            continue;
        }
        let bounds = rect(
            origin.x + row.x_offset(start),
            origin.y + row.min_y() + 2.,
            row.x_offset(beyond) - row.x_offset(start),
            row.height() - 4.,
        );
        let gold = if c.dark {
            Color32::from_rgb(106, 82, 25)
        } else {
            Color32::from_rgb(255, 230, 145)
        };
        painter.rect_filled(bounds, 3, gold);
        if row_start <= pos {
            painter.vline(bounds.left(), bounds.y_range(), Stroke::new(1.6, c.accent));
        }
    }
    let top_clipped = y - page.layout.rows[first].min_y() > 2.;
    let bottom_clipped = page.layout.rows[page.first(y + extent - 0.1)].max_y() - y - extent > 2.;
    painter.galley(origin, page.layout, c.text);
    for (clipped, edge, sign) in [
        (top_clipped, viewport.top(), 1.),
        (bottom_clipped, viewport.bottom(), -1.),
    ] {
        if !clipped {
            continue;
        }
        let steps = 12;
        for i in 0..steps {
            let t = i as f32 / steps as f32;
            painter.hline(
                viewport.x_range(),
                edge + sign * (i as f32 + 0.5),
                Stroke::new(1., c.base.gamma_multiply(1. - t)),
            );
        }
    }
    if response.has_focus() && !response.hovered() {
        ui.painter()
            .rect_stroke(area, 8, Stroke::new(1., c.accent), StrokeKind::Inside);
    }
    if seek.is_some() || old_y != y {
        ui.ctx().request_repaint();
    }
    commit
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn windows_stay_bounded_and_cover_the_anchor() {
        let mut text = vec!['文'; 5_000_000];
        text[2016] = '\n';
        for at in [0, 1024, 1777, 3072, 4_999_999] {
            let r = window(&text, at);
            assert!(r.contains(&at) && r.len() <= 4 * BLOCK + 256);
        }
        assert_eq!(window(&text, 3072).start, 2017);
    }

    #[test]
    fn hit_testing_uses_real_glyph_edges_and_unicode_scalar_offsets() {
        let ctx = egui::Context::default();
        let text = "iWW中文🍎\n第二行很长很长\n\ntail"
            .chars()
            .collect::<Vec<_>>();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let page = Page::new(ui, &text, 0, 86.);
                assert!(page.layout.rows.len() >= 4);
                for (i, row) in page.layout.rows.iter().enumerate() {
                    let start = page.starts[i];
                    for (col, g) in row.glyphs.iter().enumerate() {
                        if g.advance_width > 0. {
                            let x = g.max_x() - g.advance_width * 0.15;
                            let hit = page.point(x, row.rect.center().y);
                            assert_eq!(hit, Some(start + col));
                            assert_eq!(text[hit.unwrap()], g.chr);
                        }
                    }
                }
            });
        });
    }
}
