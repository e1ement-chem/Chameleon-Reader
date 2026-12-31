//! Selection chrome is drawn on the backbuffer only. Direct access to its
//! premultiplied-free 32-bit DIB permits a translucent HUD while the selection
//! itself remains a pixel-for-pixel blit of the original frame.
use super::*;
use crate::desktop::{chrome, labels::Caption};
#[cfg(test)]
use windows_sys::Win32::Foundation::RECT;

const PIXEL_GRID: u32 = 0x17271f;

fn blend(dest: u32, src: u32, opacity: u32) -> u32 {
    let alpha = opacity.min(256);
    let inv = 256 - alpha;
    let rb = ((dest & 0xff00ff) * inv + (src & 0xff00ff) * alpha) >> 8;
    let g = ((dest & 0xff00) * inv + (src & 0xff00) * alpha) >> 8;
    (rb & 0xff00ff) | (g & 0xff00)
}

struct Surface<'a> {
    bits: &'a mut [u32],
    bounds: Rect,
}

impl Surface<'_> {
    fn text(&mut self, area: Rect, message: &str, size: i32, ink: u32, bold: bool, align: u32) {
        Caption {
            text: message,
            size,
            ink,
            bold,
            align,
        }
        .draw(self.bits, self.bounds.w, area);
    }
    fn fill(&mut self, rect: Rect, color: u32, opacity: u32) {
        let r = rect.intersect(self.bounds);
        if r.w == 0 {
            return;
        }
        let w = self.bounds.w as usize;
        for y in r.y..r.bottom() {
            let left = y as usize * w + r.x as usize;
            for dest in &mut self.bits[left..left + r.w as usize] {
                *dest = blend(*dest, color, opacity);
            }
        }
    }
    fn stroke(&mut self, r: Rect, color: u32, opacity: u32) {
        self.fill(Rect::new(r.x, r.y, r.w, 1), color, opacity);
        self.fill(Rect::new(r.x, r.bottom() - 1, r.w, 1), color, opacity);
        self.fill(Rect::new(r.x, r.y + 1, 1, r.h - 2), color, opacity);
        self.fill(
            Rect::new(r.right() - 1, r.y + 1, 1, r.h - 2),
            color,
            opacity,
        );
    }
    fn round(&mut self, rect: Rect, radius: i32, color: u32, opacity: u32) {
        let r = rect.intersect(self.bounds);
        let radius = radius.min(rect.h / 2).min(rect.w / 2);
        let w = self.bounds.w as usize;
        for y in r.y..r.bottom() {
            let dy = (radius as f32 - 0.5 - (y - rect.y).min(rect.bottom() - 1 - y) as f32).max(0.);
            for x in r.x..r.right() {
                let dx =
                    (radius as f32 - 0.5 - (x - rect.x).min(rect.right() - 1 - x) as f32).max(0.);
                let a = if dx == 0. || dy == 0. {
                    opacity
                } else {
                    ((radius as f32 + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0., 1.)
                        * opacity as f32) as u32
                };
                let i = y as usize * w + x as usize;
                self.bits[i] = blend(self.bits[i], color, a);
            }
        }
    }
    fn lens(&mut self, source: &Dib, box_: Rect, cursor: (i32, i32), zoom: i32) {
        let (x, y) = cursor;
        let (cx, cy) = (box_.w / zoom / 2, box_.h / zoom / 2);
        let clip = box_.intersect(self.bounds);
        let w = source.w as usize;
        let rgb = source.pixels();
        for v in clip.y..clip.bottom() {
            let sy = y + (v - box_.y) / zoom - cy;
            if !(0..source.h).contains(&sy) {
                continue;
            }
            for u in clip.x..clip.right() {
                let sx = x + (u - box_.x) / zoom - cx;
                if !(0..source.w).contains(&sx) {
                    continue;
                }
                let p = rgb[sy as usize * w + sx as usize];
                let grid = (v - box_.y) % zoom == 0 || (u - box_.x) % zoom == 0;
                self.bits[v as usize * w + u as usize] =
                    if grid { blend(p, PIXEL_GRID, 19) } else { p };
            }
        }
        let target = Rect::new(box_.x + cx * zoom, box_.y + cy * zoom, zoom, zoom);
        self.stroke(target.pad(2, 2), PIXEL_GRID, 240);
        self.stroke(target.pad(1, 1), chrome::LIGHT.yellow, 256);
        self.stroke(target, chrome::LIGHT.yellow, 256);
        self.stroke(box_.pad(1, 1), chrome::TIP_TEXT, 64);
    }
}

// Keep the independent GDI-generated test page pixel-identical.
#[cfg(test)]
pub(super) fn text(
    dc: HDC,
    area: Rect,
    message: &str,
    size: i32,
    color: u32,
    bold: bool,
    align: u32,
) {
    let glyphs: Vec<u16> = message.encode_utf16().collect();
    let [b, g, r, _] = color.to_le_bytes();
    // SAFETY: the GDI font is restored to the previous object before deletion.
    // DrawTextW borrows the UTF-16 buffer only for the duration of this call.
    unsafe {
        let font = CreateFontW(
            -size,
            0,
            0,
            0,
            if bold { FW_SEMIBOLD } else { FW_NORMAL } as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            0,
            0,
            CLEARTYPE_QUALITY as u32,
            0,
            w!("Microsoft YaHei UI"),
        );
        let old = if font.is_null() {
            null_mut()
        } else {
            SelectObject(dc, font)
        };
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, u32::from_le_bytes([r, g, b, 0]));
        DrawTextW(
            dc,
            glyphs.as_ptr(),
            glyphs.len() as i32,
            &mut RECT {
                left: area.x,
                top: area.y,
                right: area.right(),
                bottom: area.bottom(),
            },
            align | DT_VCENTER | DT_NOPREFIX | DT_SINGLELINE | DT_END_ELLIPSIS,
        );
        if !font.is_null() {
            if !old.is_null() {
                SelectObject(dc, old);
            }
            DeleteObject(font);
        }
    }
}

fn hud_rect(
    monitor: Rect,
    cursor: (i32, i32),
    selection: Option<Rect>,
    width: i32,
    height: i32,
    offset: i32,
) -> Rect {
    let (x, y) = cursor;
    let x0 = monitor.x;
    let y0 = monitor.y;
    let x1 = (monitor.right() - width).max(x0);
    let y1 = (monitor.bottom() - height).max(y0);
    let mut best = Rect::new(x0, y0, width, height);
    let mut smallest = i64::MAX;
    let selected = selection.unwrap_or(Rect::new(x, y, 0, 0));
    let inset = (offset / 3).min((x1 - x0) / 2).min((y1 - y0) / 2);
    for l in [
        x + offset,
        x - width - offset,
        selected.right() + offset / 2,
        selected.x - width - offset / 2,
    ] {
        for t in [
            y + offset,
            y - height - offset,
            selected.bottom() + offset / 2,
            selected.y - height - offset / 2,
        ] {
            let r = Rect::new(
                l.clamp(x0 + inset, x1 - inset),
                t.clamp(y0 + inset, y1 - inset),
                width,
                height,
            );
            let overlap = r.intersect(selected.pad(6, 6)).area() as i64;
            let penalty = if r.pad(offset / 2, offset / 2).contains(x, y) {
                1_000_000_000_000
            } else {
                0
            };
            let distance = (r.center().0 - x).abs() + (r.center().1 - y).abs();
            let cost = overlap * 20 + penalty + i64::from(distance);
            if cost < smallest {
                best = r;
                smallest = cost
            }
        }
    }
    best
}

fn actions(
    paint: &mut Surface,
    review: review::Review,
    cursor: (i32, i32),
    confirming: bool,
    tone: chrome::Scheme,
) {
    use review::{Action, Hit};
    let bar = review.bar();
    let dpi = review.dpi.min(review.monitor.w * 96 / 330).max(48);
    let px = |v: i32| (v * dpi + 48) / 96;
    let r = review.area;
    let hit = review.hit(cursor);
    let half = px(4);
    for (x, y, h, v) in [
        (r.center().0, r.y - 1, 0, -1),
        (r.center().0, r.bottom() + 1, 0, 1),
        (r.x - 1, r.center().1, -1, 0),
        (r.right() + 1, r.center().1, 1, 0),
    ] {
        if (h == 0 && r.w < half * 7) || (v == 0 && r.h < half * 7) {
            continue;
        }
        let dot = Rect::new(x - half, y - half, 2 * half, 2 * half);
        paint.round(dot.pad(1, 1), half + 1, chrome::SHADOW, 138);
        paint.round(dot, half, chrome::TIP_TEXT, 256);
        let hot = hit == Hit::Edge(h, v);
        paint.round(
            dot.pad(-1, -1),
            half - 1,
            if hot { tone.yellow } else { tone.frame },
            256,
        );
    }
    let radius = px(10);
    for margin in (1..=px(4)).rev() {
        paint.round(
            bar.frame.shifted(0, px(2)).pad(margin, margin),
            radius + margin,
            chrome::SHADOW,
            8,
        );
    }
    paint.round(bar.frame, radius, tone.edge, 249);
    paint.round(bar.frame.pad(-1, -1), radius - 1, tone.paper, 256);
    for (action, rect) in bar.buttons {
        let over = hit == Hit::Button(action);
        let down = review.pressed() == Some(Hit::Button(action));
        if action == Action::Confirm {
            paint.round(
                rect,
                px(6),
                if over || down {
                    tone.strong
                } else {
                    tone.accent
                },
                256,
            );
        } else if over {
            paint.round(
                rect,
                px(6),
                if down { tone.pressed } else { tone.hover },
                256,
            );
        }
    }
    let title = if confirming {
        "确认位置".to_owned()
    } else {
        format!("{} × {} px", r.w, r.h)
    };
    paint.text(bar.label, &title, px(13), tone.subtle, false, DT_CENTER);
    for (action, rect) in bar.buttons {
        let (label, color) = match action {
            Action::Reset => ("重选", tone.text),
            Action::Cancel => ("取消", tone.text),
            Action::Confirm => ("确认", tone.on_accent),
        };
        // Size the Return symbol independently. Its ink occupies only a
        // small fraction of the UI font's em and it may need font linking.
        let text_box = if action == Action::Confirm {
            let (x, y) = rect.center();
            paint.text(
                Rect::new(x + px(7), y - px(14), px(23), px(28)),
                "↵",
                px(23),
                color,
                false,
                DT_CENTER,
            );
            rect.shifted(-px(8), 0)
        } else {
            rect
        };
        paint.text(
            text_box,
            label,
            px(14),
            color,
            action == Action::Confirm,
            DT_CENTER,
        );
    }
}

#[test]
fn native_palette_selector_follows_settings_and_keeps_button_bounds() -> Result<()> {
    use crate::desktop::labels::checks::{DPIS, save};
    use review::Hit;
    let bounds = Rect::new(0, 0, 1500, 500);
    let mut dib = Dib::compatible(null_mut(), bounds.w, bounds.h)?;
    for (bg, tone, name) in [
        (0x191d1c, chrome::DARK, "night"),
        (0xf5f6f3, chrome::LIGHT, "day"),
    ] {
        for dpi in DPIS {
            dib.pixels_mut().fill(bg);
            chrome::set_dark(tone == chrome::DARK);
            assert_eq!(chrome::current(), tone);
            let review = review::Review::new(Rect::new(20, 40, 1180, 208), bounds, dpi);
            let mut surface = Surface {
                bits: dib.pixels_mut(),
                bounds,
            };
            actions(&mut surface, review, (0, 0), false, tone);
            let bar = review.bar();
            for (action, b) in bar.buttons {
                assert!(b.w >= 32 * dpi / 96 && b.h >= 32 * dpi / 96);
                for p in [(b.x, b.y), b.center(), (b.right() - 1, b.bottom() - 1)] {
                    assert_eq!(review.hit(p), Hit::Button(action));
                }
                assert_eq!(b.intersect(bar.frame), b);
            }
            save(&dib, bar.frame, &format!("pick-{name}"), dpi, false);
        }
    }
    Ok(())
}

#[test]
#[ignore = "offscreen selection buttons, optional CHAMELEON_NATIVE_UI output"]
fn native_ui_preview_selection() -> Result<()> {
    use crate::desktop::labels::checks::{DPIS, save};
    for dpi in DPIS {
        let bounds = Rect::new(0, 0, 1800, 750);
        let mut dib = Dib::compatible(null_mut(), bounds.w, bounds.h)?;
        let review = review::Review::new(Rect::new(100, 80, 1360, 270), bounds, dpi);
        dib.pixels_mut().fill(0x191d1c);
        chrome::set_dark(true);
        let tone = chrome::current();
        let mut surface = Surface {
            bits: dib.pixels_mut(),
            bounds,
        };
        actions(&mut surface, review, (0, 0), false, tone);
        save(&dib, review.bar().frame, "select", dpi, false);
    }
    Ok(())
}

impl Scene {
    pub(super) fn compose(&mut self) -> Result<()> {
        let dc = self.back.dc;
        let (x, y) = self.cursor;
        let bounds = Rect::new(0, 0, self.bounds.w, self.bounds.h);
        let selected = self.selection().filter(|r| r.w > 0 && r.h > 0);
        let dpi = self.dpi;
        let px = |n: i32| (n * dpi + 48) / 96;
        let tone = chrome::current();
        let active = self.can_snap();
        let candidate = self
            .hover
            .get(self.index)
            .filter(|_| active && !self.dragging);
        let badge = if let Some(r) = self.review {
            if r.pressed() == Some(review::Hit::Move) {
                "移动选框"
            } else {
                "调整大小"
            }
        } else if self.dragging {
            if self.rect() != selected && selected.is_some() {
                "边缘吸附"
            } else {
                "手动框选"
            }
        } else if let Some(hit) = candidate {
            hit.kind.label()
        } else if self.enabled && self.held {
            "自由框选"
        } else {
            "选择区域"
        };
        let heading = if candidate.is_some() && self.hover.len() > 1 && self.review.is_none() {
            format!("{badge}   {}/{}", self.index + 1, self.hover.len())
        } else {
            badge.to_owned()
        };
        let quick = self.quick && !self.held && self.review.is_none();
        let compact = !self.held && self.review.is_none() && self.enabled;
        let guidance = if quick {
            if self.dragging {
                "松开识别　Shift 微调"
            } else if candidate.is_some() {
                "单击识别　滚轮调整范围"
            } else {
                "拖动框选　松开识别"
            }
        } else if self.dragging || self.review.is_some() {
            "松开调整　Enter 确认"
        } else if candidate.is_some() && self.hover.len() > 1 {
            "滚轮调整范围　双击确认"
        } else if candidate.is_some() {
            "单击调整　双击确认"
        } else {
            "拖动框选"
        };
        // SAFETY: both bitmaps were allocated for this virtual screen. Flush
        // all writes to our private DIB before borrowing its underlying pixels.
        unsafe {
            checked(
                BitBlt(dc, 0, 0, bounds.w, bounds.h, self.dim.dc, 0, 0, SRCCOPY),
                "绘制选区遮罩失败",
            )?;
            if let Some(r) = selected {
                checked(
                    BitBlt(dc, r.x, r.y, r.w, r.h, self.source.dc, r.x, r.y, SRCCOPY),
                    "绘制选区失败",
                )?;
            }
            checked(GdiFlush(), "同步截屏画面失败")?;
        }
        let mut paint = Surface {
            bits: self.back.pixels_mut(),
            bounds,
        };
        if let Some(r) = selected {
            let thick = if quick { 1 } else { px(1).clamp(1, 2) };
            if r == self.monitor {
                paint.stroke(r, tone.frame, 240);
            }
            paint.stroke(r.pad(thick + 1, thick + 1), chrome::TIP_TEXT, 120);
            for inset in 1..=thick {
                paint.stroke(r.pad(inset, inset), tone.frame, 256);
            }
            // Eight handles only appear once the selection is adjustable.
            // Before release, corner marks sit wholly outside the source.
            if self.review.is_some() {
                let half = px(4).max(2);
                for sx in [r.x - 1, r.right() + 1] {
                    for sy in [r.y - 1, r.bottom() + 1] {
                        let handle = Rect::new(sx - half, sy - half, half * 2, half * 2);
                        paint.round(handle.pad(1, 1), px(3) + 1, chrome::SHADOW, 150);
                        paint.round(handle, px(3), chrome::TIP_TEXT, 256);
                        paint.round(handle.pad(-1, -1), px(3) - 1, tone.frame, 256);
                    }
                }
            } else {
                let length = px(10).min(r.w / 3).min(r.h / 3).max(1);
                let w = px(2).max(2);
                for (sx, sy) in [(-1, -1), (-1, 1), (1, -1), (1, 1)] {
                    let x = if sx < 0 { r.x - w } else { r.right() };
                    let y = if sy < 0 { r.y - w } else { r.bottom() };
                    let l = if sx < 0 { r.x } else { r.right() - length };
                    let t = if sy < 0 { r.y } else { r.bottom() - length };
                    paint.fill(Rect::new(x, y, w, w), tone.frame, 256);
                    paint.fill(Rect::new(l, y, length, w), tone.frame, 256);
                    paint.fill(Rect::new(x, t, w, length), tone.frame, 256);
                }
            }
        } else {
            let (space, len) = (px(7), px(12));
            for d in [-space - len, space] {
                paint.fill(Rect::new(x + d, y, len, 1), tone.frame, 245);
                paint.fill(Rect::new(x, y + d, 1, len), tone.frame, 245);
            }
        }
        if let Some(review) = self.review
            && !review.moving()
        {
            actions(&mut paint, review, self.cursor, self.restore_hint, tone);
            return Ok(());
        }
        if compact {
            // A compact hint stays clear of the selected text. Ctrl reveals
            // the precision lens during manual placement.
            let font = px(13).max(10);
            let name = crate::desktop::labels::width(&heading, font) + px(4);
            let text_width = crate::desktop::labels::width(guidance, font);
            let width = (px(33) + name + text_width).min(self.monitor.w);
            let height = px(34).min(self.monitor.h);
            if width < px(108) || height < font + 2 {
                return Ok(());
            }
            let tip = hud_rect(self.monitor, self.cursor, selected, width, height, px(20));
            if selected.is_some_and(|r| r.intersect(tip).area() > 0) {
                return Ok(());
            }
            let corner = px(8);
            paint.round(
                tip.pad(px(2), px(2)).shifted(0, 1),
                corner + px(2),
                chrome::SHADOW,
                18,
            );
            paint.round(tip, corner, tone.edge, 245);
            paint.round(tip.pad(-1, -1), corner - 1, tone.paper, 256);
            let label = Rect::new(tip.x + px(11), tip.y, name.min(width - px(22)), tip.h);
            paint.text(label, &heading, font, tone.accent, true, DT_LEFT);
            let left = label.right() + px(9);
            let w = tip.right() - px(10) - left;
            if w > font * 2 {
                paint.text(
                    Rect::new(left, tip.y, w, tip.h),
                    guidance,
                    font,
                    tone.subtle,
                    false,
                    DT_LEFT,
                );
            }
            return Ok(());
        }
        let detail = if let Some(r) = selected {
            format!("{} × {} px", r.w, r.h)
        } else {
            let ix = x.clamp(0, bounds.w - 1);
            let iy = y.clamp(0, bounds.h - 1);
            format!(
                "#{:06X}",
                self.source.pixels()[(iy * bounds.w + ix) as usize] & 0x00ff_ffff
            )
        };
        // Always magnify by an integer, including on fractional-DPI monitors.
        let zoom = px(8);
        let (lw, lh) = (29 * zoom, 11 * zoom);
        let width = (lw + 2 * px(13)).max(px(258));
        let height = px(104) + lh;
        let hud = hud_rect(self.monitor, self.cursor, selected, width, height, px(23));
        if width > self.monitor.w
            || height > self.monitor.h
            || selected.is_some_and(|r| r.intersect(hud).area() > 0)
        {
            return Ok(());
        }
        let radius = px(10);
        for i in (1..=7).rev() {
            paint.round(
                hud.shifted(0, px(3)).pad(i, i),
                radius + i,
                chrome::SHADOW,
                4 + (7 - i) as u32,
            );
        }
        paint.round(hud, radius, tone.edge, 245);
        paint.round(hud.pad(-1, -1), radius - 1, tone.paper, 256);
        let lens = Rect::new(hud.x + (width - lw) / 2, hud.y + px(36), lw, lh);
        paint.lens(&self.source, lens, self.cursor, zoom);
        let head = Rect::new(lens.x, hud.y + px(2), lw, px(32));
        let message = Rect::new(lens.x, lens.bottom() + px(5), lw, px(26));
        let cap1 = Rect::new(lens.x, message.bottom() + px(3), px(33), px(22));
        let cap2 = cap1.shifted(px(149), 0);
        for key in [cap1, cap2] {
            paint.round(key, px(5), tone.rest, 256);
        }
        let title_width = px(102);
        paint.text(
            Rect {
                w: title_width,
                ..head
            },
            &heading,
            px(13),
            tone.accent,
            true,
            DT_LEFT,
        );
        paint.text(
            Rect::new(head.x + title_width, head.y, head.w - title_width, head.h),
            &detail,
            px(13),
            tone.text,
            true,
            DT_RIGHT,
        );
        paint.text(message, guidance, px(13), tone.text, false, DT_LEFT);
        let hint = if active {
            "暂停吸附"
        } else if self.enabled {
            "松开恢复"
        } else {
            "自由框选"
        };
        paint.text(
            cap1,
            if self.enabled { "Ctrl" } else { "拖动" },
            px(12),
            tone.text,
            true,
            DT_CENTER,
        );
        paint.text(
            Rect::new(cap1.right() + px(7), cap1.y, px(100), cap1.h),
            hint,
            px(12),
            tone.subtle,
            false,
            DT_LEFT,
        );
        paint.text(cap2, "Esc", px(12), tone.text, true, DT_CENTER);
        paint.text(
            Rect::new(cap2.right() + px(7), cap2.y, px(38), cap2.h),
            "取消",
            px(12),
            tone.subtle,
            false,
            DT_LEFT,
        );
        Ok(())
    }
}
