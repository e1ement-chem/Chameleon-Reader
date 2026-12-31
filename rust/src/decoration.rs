//! Split a marker fused to a caption by the detector. Detection is independent
//! of the text to be substituted. Only commit a split after reading the body
//! again and comparing it to the alphanumeric content of the unsplit OCR.
use crate::model::{Line, Rect};

#[derive(Debug)]
pub(super) struct Candidate {
    pub line: Line,
    leading: bool,
    allowed_drop: usize,
}
fn significant(s: &str) -> Vec<char> {
    s.chars().filter(|c| c.is_alphanumeric()).collect()
}
impl Candidate {
    pub fn confirmed(&self, old: &Line) -> bool {
        let full = significant(old.text());
        let body = significant(self.line.text());
        if self.line.reading.score < 0.81
            || body.len() < 2
            || body.len() > full.len()
            || full.len() - body.len() > self.allowed_drop
        {
            return false;
        }
        if self.leading {
            full.ends_with(&body)
        } else {
            full.starts_with(&body)
        }
    }
}

fn marker_at(s: &str, leading: bool) -> bool {
    let ch = if leading {
        s.trim_start().chars().next()
    } else {
        s.trim_end().chars().next_back()
    };
    ch.is_some_and(|c| {
        matches!(c,'\u{2190}'..='\u{21ff}'|'\u{25a0}'..='\u{27bf}'|'\u{e000}'..='\u{f8ff}')
            || "√•·●◉○◆■▶▸☐☑☒★☆✓✔✗✘＋+›‹»«".contains(c)
    })
}

/// A list number has an explicit terminator, a gap, and language following
/// it. Dates, decimals and ordinary counted phrases have different geometry.
fn ordinal(s: &str) -> usize {
    let mut chars = s.trim_start().chars().peekable();
    let parenthesis = chars.next_if(|c| "（(".contains(*c)).is_some();
    let mut count = 0;
    while chars.next_if(char::is_ascii_digit).is_some() {
        count += 1
    }
    if !(1..=4).contains(&count) {
        return 0;
    }
    let Some(sign) = chars.next() else { return 0 };
    if !"．.、)）".contains(sign) || parenthesis && !"）)".contains(sign) {
        return 0;
    }
    // A wrapped Chinese line may start with a closing stop or quote,
    // especially in clipped tables. An explicit gap and a second OCR pass
    // are still required by body() before removing the list marker.
    let mut after = chars.filter(|v| !v.is_whitespace());
    for _ in 0..=3 {
        let Some(c) = after.next() else { return 0 };
        if c.is_alphabetic() {
            return count;
        }
        if !"，。！？、：；“”‘’「」『』《》〈〉【】（）〔〕—…,.!?:;()[]\"'".contains(c)
        {
            return 0;
        }
    }
    0
}
/// Treat the smaller, spaced-out clock at a caption's right edge as UI
/// metadata. The read-back must keep every character before the clock.
fn clock_digits(s: &str) -> usize {
    let Some((prefix, minute)) = s.trim_end().rsplit_once([':', '：']) else {
        return 0;
    };
    if minute.len() != 2
        || !minute.bytes().all(|d| d.is_ascii_digit())
        || minute.as_bytes()[0] > b'5'
    {
        return 0;
    }
    let left = prefix.trim_end();
    let before = left.trim_end_matches(|c: char| c.is_ascii_digit());
    let hour = &left[before.len()..];
    if !(1..=2).contains(&hour.len())
        || hour.parse::<u8>().unwrap_or(24) > 23
        || before.chars().filter(|c| c.is_alphabetic()).count() < 2
    {
        return 0;
    }
    hour.len() + 2
}
fn vertical(l: &Line, start: i32, end: i32) -> Rect {
    let mut top = l.ink.h;
    let mut bottom = 0;
    for y in 0..l.ink.h {
        if (start..end).any(|x| l.erase.get_pixel(x as _, y as _)[0] != 0) {
            top = top.min(y);
            bottom = y + 1;
        }
    }
    Rect::new(start, top, end - start, (bottom - top).max(0))
}
fn enclosed(l: &Line, r: Rect) -> bool {
    if r.h < 8 || r.w * 4 < r.h * 3 || r.w * 3 > r.h * 4 {
        return false;
    }
    let on = |x: i32, y: i32| l.erase.get_pixel(x as _, y as _)[0] != 0;
    let along_x = |y: i32| (r.x..r.right()).filter(|&x| on(x, y)).count() as i32;
    let along_y = |x: i32| (r.y..r.bottom()).filter(|&y| on(x, y)).count() as i32;
    let y_border = |y: i32, d: i32| along_x(y).max(along_x(y + d)) * 4 >= 3 * r.w;
    let x_border = |x: i32, d: i32| along_y(x).max(along_y(x + d)) * 4 >= 3 * r.h;
    x_border(r.x, 1)
        && x_border(r.right() - 1, -1)
        && y_border(r.y, 1)
        && y_border(r.bottom() - 1, -1)
}
pub(super) fn body(l: &Line) -> Option<Candidate> {
    let r = l.ink;
    if l.manual
        || r.h < 6
        || r.w < r.h * 2
        || l.erase.dimensions() != (r.w as u32, r.h as u32)
        || l.fill.dimensions() != l.erase.dimensions()
    {
        return None;
    }
    if l.text()
        .chars()
        .filter(|c| c.is_alphabetic())
        .take(2)
        .count()
        < 2
    {
        return None;
    }
    let digits = ordinal(l.text());
    let clock = clock_digits(l.text());
    let mut gaps = vec![];
    let mut start = None;
    for x in 0..r.w {
        if !(0..r.h).any(|y| l.erase.get_pixel(x as _, y as _)[0] != 0) {
            start.get_or_insert(x);
        } else if let Some(a) = start.take()
            && a > 0
            && x - a >= 2.max(r.h / 8)
        {
            gaps.push((a, x))
        }
    }
    // Prefer a wide gutter to the tiny gaps between the dots of a menu icon.
    gaps.sort_by_key(|&(a, b)| a - b);
    for (left, right) in gaps.into_iter().take(10) {
        for leading in [true, false] {
            let (ma, mb, ta, tb) = if leading {
                (0, left, right, r.w)
            } else {
                (right, r.w, 0, left)
            };
            if mb - ma > r.h * 4 || tb - ta < r.h || mb - ma < 2 {
                continue;
            }
            let gap = right - left;
            let is_number = leading && digits > 0;
            let is_symbol = marker_at(l.text(), leading);
            if !is_number && !is_symbol && gap * 6 < r.h {
                continue;
            }
            let tag = vertical(l, ma, mb);
            let content = vertical(l, ta, tb);
            let h = content.h;
            if h < 5 || content.w * 3 < h * 4 || tag.h == 0 || tag.w > h * 4 {
                continue;
            }
            let separated = gap * 5 >= h;
            let centered = (tag.y * 2 + tag.h - content.y * 2 - h).abs() * 2 <= h;
            // A normal word space and the half-width blank in a CJK
            // parenthesis are part of the sentence. Require a separate
            // list gutter before excluding an ordinal from reflow.
            let number = is_number
                && gap * 4 > 3 * h
                && tag.w * 10 >= h * (digits as i32 * 3 + 1)
                && tag.w * 10 <= h * (digits as i32 * 10 + 10);
            let symbol = is_symbol && gap * 6 >= h && tag.w * 2 <= h * 3 && tag.h * 3 >= h;
            let badge = separated && tag.h * 5 >= h * 6 && enclosed(l, tag);
            let dots =
                centered && gap * 3 >= h && tag.h * 5 <= h * 2 && tag.w <= h * 2 && tag.h >= 2;
            // The detector often includes a bell, arrow or status glyph
            // that OCR has already omitted. Re-read the inner candidate
            // only for detached edge components. No body letters may go.
            let text = l.text().trim();
            let edge = if leading {
                text.chars().next()
            } else {
                text.chars().next_back()
            };
            let detached = (gap * 2 >= h || gap * 3 >= h && tag.h * 5 >= h * 6)
                && centered
                && tag.h * 2 >= h
                && tag.h * 2 <= h * 3
                && tag.w * 4 >= h
                && tag.w * 3 <= h * 4
                && edge.is_some_and(char::is_alphanumeric)
                && (!text.is_ascii() || gap * 3 >= h * 2 || tag.h * 5 >= h * 6 || text != l.text());
            let timestamp = !leading
                && clock > 0
                && gap * 2 >= h
                && tag.h * 8 <= h * 7
                && tag.w * 2 >= h * 3
                && tag.w <= h * 4;
            if !number && !symbol && !badge && !dots && !detached && !timestamp {
                continue;
            }
            // Geometrical dot detection must never split a normal upper-case
            // abbreviation (for example I / i) or remove leading body digits.
            if dots
                && !is_symbol
                && l.text()
                    .trim()
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_digit())
            {
                continue;
            }
            let cut = (
                content.x as u32,
                content.y as u32,
                content.w as u32,
                content.h as u32,
            );
            let mut zone = l.zone;
            if leading {
                let edge = r.x + left + gap / 2;
                zone.w = zone.right() - edge;
                zone.x = edge;
            } else {
                zone.w = r.x + left + gap / 2 - zone.x
            }
            let line = Line {
                ink: content.shifted(r.x, r.y),
                zone,
                bg: l.bg,
                fg: l.fg,
                erase: image::imageops::crop_imm(&l.erase, cut.0, cut.1, cut.2, cut.3).to_image(),
                fill: image::imageops::crop_imm(&l.fill, cut.0, cut.1, cut.2, cut.3).to_image(),
                tune: l.tune.clone(),
                ..Line::default()
            };
            return Some(Candidate {
                line,
                leading,
                allowed_drop: if timestamp {
                    clock
                } else if number {
                    digits
                } else {
                    usize::from(badge && !is_symbol)
                },
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detached_clock_syntax() {
        assert_eq!(clock_digits("姓名 09:20"), 4);
        assert_eq!(clock_digits("陈立9：20"), 3);
        for s in [
            "今天 10:30 开会",
            "提醒 25:80",
            "工单 31",
            "14:15",
            "版本 2026:12",
        ] {
            assert_eq!(clock_digits(s), 0)
        }
    }
    #[test]
    fn only_explicit_list_numbers() {
        for x in [
            "1. 打开文档",
            "01．每月汇总",
            "（2）已提交",
            "3、会议室信息",
            "08.　。怀表的秒针倒着走",
            "15.　。船夫说",
            "31.　“临近码头”",
        ] {
            assert_ne!(ordinal(x), 0, "{x}")
        }
        for x in [
            "3 个任务",
            "12.50 元",
            "3.14",
            "03.。01",
            "12.‘’",
            "15. 09:30 开会",
            "2026.12.15",
            "2FA 登录",
            "第9项",
            "2026 年计划",
        ] {
            assert_eq!(ordinal(x), 0, "{x}")
        }
    }
    #[test]
    fn crop_keeps_physical_bounds_and_needs_matching_text() {
        let mut l = Line {
            ink: Rect::new(20, 12, 88, 20),
            zone: Rect::new(0, 0, 240, 54),
            erase: image::GrayImage::new(88, 20),
            fill: image::RgbImage::new(88, 20),
            ..Default::default()
        };
        l.reading.text = "☆申请记录".into();
        for (x, y, p) in l.erase.enumerate_pixels_mut() {
            if x < 18 || x >= 24 && (2..18).contains(&y) {
                p[0] = 255
            }
        }
        let mut c = body(&l).unwrap();
        assert_eq!(c.line.ink, Rect::new(44, 14, 64, 16));
        assert_eq!(c.line.zone.right(), l.zone.right());
        assert!(c.line.zone.x >= 38);
        c.line.reading.score = 0.999;
        c.line.reading.text = "申请记录".into();
        assert!(c.confirmed(&l));
        c.line.reading.text = "请记录".into();
        assert!(!c.confirmed(&l));
        l.manual = true;
        assert!(body(&l).is_none());
    }
}
