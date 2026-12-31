//! Fit punctuation to fixed-width lines without rewriting the book. Offsets
//! include every original space and paragraph mark.
use super::{Line, Row, adaptive, layout_projected};

const OPEN: &str = "（《【〔〈「『〖〘〚〝“‘«‹［｛｟｢﹙﹛﹝([{";
const CLOSE: &str = "，。！？；：、）》】〕〉」』〗〙〛〞〟”’»›］｝｠｣｡､﹐﹑﹒﹔﹕﹖﹗﹚﹜﹞︰．…⋯‥‼⁉⁈⁇％‰‱℃℉°～,.!?;:%)]}";

/// A right bearing may extend past the slot only when all actual ink fits.
pub(super) fn can_hang(ch: char) -> bool {
    CLOSE.contains(ch) || ch.is_ascii_punctuation() || "“‘＂＇".contains(ch)
}

fn digit(c: char) -> bool {
    c.is_ascii_digit() || matches!(c, '０'..='９')
}

fn numeric(text: &[char], i: usize) -> bool {
    let c = text[i];
    if digit(c) {
        return true;
    }
    let left = i > 0 && digit(text[i - 1]);
    let right = text.get(i + 1).is_some_and(|&x| digit(x));
    left && right && ".．,:：/／-－".contains(c)
        || right && "￥¥$＄£€+＋-－−".contains(c)
        || left && "%％‰‱℃℉°".contains(c)
}

fn apostrophe(text: &[char], i: usize) -> bool {
    matches!(text[i], '\'' | '’' | '＇')
        && i > 0
        && text[i - 1].is_ascii_alphabetic()
        && text.get(i + 1).is_some_and(char::is_ascii_alphabetic)
}

// Straight quotes in TXT have a single code point for both directions.
// Resolve the unambiguous cases locally, then look back within this paragraph
// for the other half of a quote embedded in an unspaced Chinese sentence.
fn opens_quote(text: &[char], i: usize) -> bool {
    if i == 0
        || text[i - 1].is_whitespace()
        || OPEN.contains(text[i - 1])
        || matches!(text[i - 1], ':' | '：')
    {
        return true;
    }
    if text
        .get(i + 1)
        .is_none_or(|&c| c.is_whitespace() || CLOSE.contains(c))
    {
        return false;
    }
    (i.saturating_sub(96)..i)
        .rev()
        .take_while(|&j| text[j] != '\n')
        .filter(|&j| text[j] == text[i] && !apostrophe(text, j))
        .count()
        .is_multiple_of(2)
}

enum Attach {
    Left,
    Right,
    Both,
    Free,
}
fn attach(text: &[char], i: usize) -> Attach {
    let c = text[i];
    if apostrophe(text, i) || matches!(c, '·' | '・') {
        Attach::Both
    } else if matches!(c, '"' | '\'' | '＂' | '＇') {
        if opens_quote(text, i) {
            Attach::Right
        } else {
            Attach::Left
        }
    } else if OPEN.contains(c) {
        Attach::Right
    } else if CLOSE.contains(c) {
        Attach::Left
    } else {
        Attach::Free
    }
}

/// Adjust an absolute, exclusive fit offset to a nearby punctuation boundary.
/// If a group will not fit by itself, prefer keeping a phrase-ending mark
/// with its last letter over keeping a whole number or word on one line.
pub fn line_end(text: &[char], start: usize, fit: usize, paragraphs: bool) -> usize {
    let end = fit.min(text.len());
    if end <= start || end == text.len() {
        return end;
    }
    let visible = |&i: &usize| !text[i].is_whitespace() || paragraphs && text[i] == '\n';
    let Some(mut right) = (end..text.len()).take(24).find(visible) else {
        return end;
    };
    let mut cut = end;
    let mut fallback = None;
    let mut before_dots = None;
    // Bounded even for unbroken codes, very long decimals or a row of dots.
    let floor = start.max(end.saturating_sub(24));
    while let Some(left) = (floor..cut).rev().find(visible) {
        let a = text[left];
        let b = text[right];
        if a == '\n' || b == '\n' {
            return end;
        }
        let adjacent = left + 1 == right;
        let pair = adjacent && a == b && "—―─-…⋯‥.".contains(a);
        let stranded = matches!(attach(text, left), Attach::Right | Attach::Both)
            || matches!(attach(text, right), Attach::Left | Attach::Both);
        if !pair && !stranded {
            let number = adjacent && numeric(text, left) && numeric(text, right);
            let word = cut < end && adjacent && a.is_ascii_alphabetic() && b.is_ascii_alphabetic();
            if !number && !word {
                return cut;
            }
            fallback.get_or_insert(cut);
        } else if !pair && cut < end && "…⋯‥.".contains(b) && text.get(right + 1) == Some(&b)
        {
            // Even if a tiny slot cannot hold both a word and its ellipsis,
            // prefer a complete ellipsis over two isolated halves.
            before_dots = Some(cut);
        }
        cut = left;
        right = left;
    }
    fallback.or(before_dots).unwrap_or(end)
}

pub(super) fn projected(
    line: &Line,
    text: &[char],
    offset: usize,
    paragraphs: bool,
    model: Option<(&adaptive::Model<'_>, usize)>,
) -> (Row, usize) {
    let (row, end) = layout_projected(line, text, offset, text.len(), paragraphs, model);
    let t = &line.tune;
    if row.keep
        || end >= text.len()
        || t.limit > 0
        || t.literal.is_some()
        || !t.segments.is_empty()
        || !t.styles.is_empty()
        || row.text == line.text()
        || row.positions.len() < 2
    {
        return (row, end);
    }
    let stop = line_end(text, offset, end, paragraphs);
    if stop < end {
        let (shorter, n) = layout_projected(line, text, offset, stop, paragraphs, model);
        if n == stop
            && !shorter.keep
            && !shorter.text.trim().is_empty()
            && row.text.starts_with(shorter.text.as_str())
        {
            return (shorter, n);
        }
    }
    (row, end)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opening_and_closing_marks_never_cost_a_character() {
        for (s, end, want) in [
            ("风从山里，吹向江南。", 4, 3),
            ("街上《旧事》", 3, 2),
            ("有人说：“明天见。”", 5, 4),
            ("他们回来……”", 5, 3),
            ("前面——就是", 3, 2),
            ("风，雨", 1, 1),
            ("门外。", 3, 3),
            ("凌晨08:30", 5, 2),
        ] {
            let c = s.chars().collect::<Vec<_>>();
            let cut = line_end(&c, 0, end, true);
            assert_eq!(cut, want, "{s}");
            assert_eq!(c[..cut].iter().chain(&c[cut..]).collect::<String>(), s);
        }
        assert_eq!(line_end(&['山', '高', '\n', '，', '水'], 0, 3, true), 3);
    }

    #[test]
    fn quotes_names_and_clusters_move_together() {
        for (s, fit, expected) in [
            ("他说\"走吧\"就离开", 3, "他说"),
            ("他说\"走吧\"就离开", 5, "他说\"走"),
            ("她问：\"OK?\"然后", 7, "她问："),
            ("桌上放着［上卷］", 5, "桌上放着"),
            ("他说「快走！」", 6, "他说「快"),
            ("去找爱丽丝·李", 6, "去找爱丽"),
            ("她说don't，别急", 6, "她说"),
            ("她说don’t，别急", 5, "她说"),
            ("回头一看⋯⋯", 5, "回头一"),
            ("前面——就是", 3, "前面"),
            ("他还在等...后来", 6, "他还在"),
            ("等……", 2, "等"),
            ("走…", 1, "走"),
            ("旁白：『好。』", 4, "旁白："),
            ("门前　，风起", 3, "门"),
        ] {
            let text: Vec<_> = s.chars().collect();
            let n = line_end(&text, 0, fit, true);
            assert_eq!(text[..n].iter().collect::<String>(), expected, "{s}");
        }
    }

    #[test]
    fn formatted_numbers_bind_to_their_own_signs_and_units() {
        for token in [
            "08:15:30",
            "１２：３０",
            "−12.50％",
            "2026-12-31",
            "￥1,234.50",
            "１２．５℃",
        ] {
            let text: Vec<_> = format!("先付 {token}，好").chars().collect();
            for fit in 4..=3 + token.chars().count() {
                assert_eq!(line_end(&text, 0, fit, true), 3, "{token}: {fit}");
            }
        }
        let text: Vec<_> = "前言。第一句\n，第二句".chars().collect();
        assert_eq!(line_end(&text, 3, 7, true), 7);
        assert_eq!(line_end(&text, 3, 7, false), 5);
        for s in ["………......", "123456789".repeat(10).as_str(), "（『雨？』）"] {
            let text: Vec<_> = s.chars().collect();
            for start in 0..text.len() {
                for fit in start + 1..=text.len() {
                    assert!((start + 1..=fit).contains(&line_end(&text, start, fit, true)));
                }
            }
        }
    }

    fn slot(n: i32) -> Line {
        use crate::model::{Face, Fit, Reading, Rect};
        Line {
            zone: Rect::new(0, 0, n * 16 + 3, 28),
            ink: Rect::new(2, 4, n * 16, 18),
            fit: Fit {
                face: Face::new("Microsoft YaHei", 16., 400, 12),
                positions: (0..n).map(|i| (2 + i * 16) as f64).collect(),
                x: 2.,
                baseline: 20,
                subpixel: true,
                advance: (n * 16) as f64,
                ..Default::default()
            },
            reading: Reading {
                text: "原".repeat(n as usize),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn wrap_respects_caption_and_explicit_count() {
        let text: Vec<_> = "春山落日，桥下有船。".chars().collect();
        let mut line = slot(4);
        let render = |line: &Line| super::super::layout(line, &text, 0, false);
        assert_eq!(render(&line).0.text, "春山落");
        line.tune.limit = 4;
        assert_eq!(render(&line).0.text, "春山落日");
        line.tune.limit = 0;
        line.tune.literal = Some("春山落日，桥下有船。".into());
        assert_eq!(render(&line).0.text, "春山落日");
    }

    #[test]
    fn a_hanging_comma_cannot_push_an_aligned_first_letter_out_of_view() {
        use crate::{model::Align, raster::glyph};
        let mut line = slot(5);
        let body: Vec<_> = "春山落日，桥下".chars().collect();
        let g = glyph(&line.fit.face, '，', 0.);
        let ink = g.left + g.w();
        assert!(g.present && ink > 0 && ink < 16);
        line.tune.width = 4 * 16 + ink;
        for align in [Align::Left, Align::Center, Align::Right] {
            line.tune.align = align;
            let (row, next) = super::super::layout(&line, &body, 0, false);
            assert_eq!(next, 5);
            assert_eq!(row.text, "春山落日，");
            assert!(row.positions[0] >= line.fit.x);
            assert!(row.positions[4] + ink as f64 <= line.fit.x + line.tune.width as f64);
        }
        line.tune.width -= 1;
        let (row, next) = super::super::layout(&line, &body, 0, false);
        assert_eq!(next, 3);
        assert_eq!(row.text, "春山落");
    }

    #[test]
    fn punctuation_wrap_preserves_offsets_in_every_reading_mode() {
        use crate::{
            model::Document,
            reader::Reader,
            reading::{LayoutMode, Reading, Step},
        };
        let doc = Document {
            lines: vec![slot(6), slot(9)],
            ..Default::default()
        };
        let story =
            "明天出发 08:15:30，别迟到。她问：「真的？」\n他答\"OK!\"——余款 ￥1,238.50，已经付清……";
        for mode in [
            LayoutMode::Adaptive,
            LayoutMode::Measured,
            LayoutMode::Original,
        ] {
            for step in [Step::Page, Step::Row, Step::Single] {
                let mut opts = Reading {
                    step,
                    ..Default::default()
                };
                opts.set_layout_mode(mode);
                let mut book = Reader::new(story, true);
                let mut history = vec![];
                loop {
                    let page = opts.page(&book, &doc, 0);
                    let shown = page
                        .rows
                        .iter()
                        .filter(|r| !r.keep)
                        .map(|r| r.text.as_str())
                        .collect::<String>();
                    assert_eq!(
                        shown,
                        book.text[page.start..page.end]
                            .iter()
                            .filter(|&&c| c != '\n')
                            .collect::<String>()
                    );
                    assert!(page.end > page.start);
                    if !opts.turn(true, &mut book, &doc, 0, &page) {
                        assert_eq!(page.end, book.text.len());
                        break;
                    }
                    assert!(book.offset > page.start && book.offset <= page.end);
                    history.push((page.start, page.end));
                }
                for expected in history.into_iter().rev() {
                    let page = opts.page(&book, &doc, 0);
                    // After restart there is no page history. The previous
                    // view may overlap the bookmark, but cannot skip a gap.
                    let mut reopened = Reader::new(story, true);
                    reopened.seek(page.start);
                    assert!(opts.turn(false, &mut reopened, &doc, 0, &page));
                    let restored = opts.page(&reopened, &doc, 0);
                    assert!(restored.start < page.start && restored.end >= page.start);
                    assert!(opts.turn(false, &mut book, &doc, 0, &page));
                    let previous = opts.page(&book, &doc, 0);
                    assert_eq!((previous.start, previous.end), expected);
                }
                assert_eq!(book.offset, 0);
                assert_eq!(book.text.iter().collect::<String>(), story);
            }
        }
    }
}
