//! Reading navigation is expressed in Unicode scalar offsets. A retained
//! region and a pinned caption never consume book text or add a scroll step.
use crate::{
    model::{Document, Line},
    reader::{self, Page, Reader, Row},
};
use serde::{Deserialize, Serialize};

/// Fit by source character count instead of the width of the old text.
/// Each ordinary row can use free space up to its independently measured
/// zone. Explicit widths, protected cells and fixed captions still win.
pub fn apply_source_limits(doc: &mut Document, on: bool) -> usize {
    let mut changed = 0;
    for line in &mut doc.lines {
        if !line.tune.enabled || line.tune.literal.is_some() {
            continue;
        }
        let count = if on {
            let n = line.text().chars().count();
            if n == 0 {
                continue;
            }
            n.min(10_000)
        } else {
            0
        };
        if line.tune.limit != count {
            line.tune.limit = count;
            changed += 1;
        }
    }
    changed
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum Step {
    #[default]
    Page,
    Row,
    Single,
}
impl Step {
    pub fn label(self) -> &'static str {
        match self {
            Self::Page => "整页",
            Self::Row => "逐行",
            Self::Single => "单行",
        }
    }
}
/// Layout affects replacement only. Source and proof always keep their native pens.
#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub enum LayoutMode {
    #[default]
    Adaptive,
    Measured,
    Original,
}
impl LayoutMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Adaptive => "原样",
            Self::Measured => "原字距",
            Self::Original => "原始",
        }
    }
}
#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct Reading {
    pub step: Step,
    /// Keep book paragraphs coherent when replacing a Latin run with Han text.
    pub adaptive_text: bool,
    /// Request the source row's own pitch, independent of neighbouring rows.
    pub measured_spacing: bool,
    pub wheel: bool,
    /// Older profiles silently defaulted to Alt-only. Default to discovery
    /// on hover unless the user chooses a different mode in this version.
    #[serde(rename = "reveal_tools_on_hover")]
    pub toolbar_on_hover: bool,
    pub toolbar_pinned: bool,
    /// Check only the currently bound rectangle for changed background.
    pub watch_region: bool,
    pub reverse_wheel: bool,
    pub opacity: u8,
    pub hover_delay_ms: u16,
    pub wheel_threshold: u16,
    pub quality: reader::Quality,
}
impl Default for Reading {
    fn default() -> Self {
        Self {
            step: Step::Page,
            adaptive_text: true,
            measured_spacing: false,
            wheel: false,
            toolbar_on_hover: true,
            toolbar_pinned: false,
            watch_region: true,
            reverse_wheel: false,
            opacity: 100,
            hover_delay_ms: 0,
            wheel_threshold: 120,
            quality: reader::Quality::Match,
        }
    }
}
impl Reading {
    pub fn layout_mode(self) -> LayoutMode {
        match (self.adaptive_text, self.measured_spacing) {
            (false, _) => LayoutMode::Original,
            (true, true) => LayoutMode::Measured,
            (true, false) => LayoutMode::Adaptive,
        }
    }
    pub fn set_layout_mode(&mut self, mode: LayoutMode) {
        self.adaptive_text = mode != LayoutMode::Original;
        self.measured_spacing = mode == LayoutMode::Measured;
    }
    pub fn active_row(self, doc: &Document, choice: usize) -> Option<usize> {
        let usable = |l: &Line| l.tune.enabled && l.tune.literal.is_none();
        if self.step == Step::Single {
            return doc
                .lines
                .iter()
                .enumerate()
                .filter(|(_, l)| usable(l))
                .min_by_key(|(_, l)| (l.ink.y, l.ink.x))
                .map(|(i, _)| i);
        }
        if doc.lines.get(choice).is_some_and(usable) {
            Some(choice)
        } else {
            doc.lines.iter().position(usable)
        }
    }
    fn rolling(self, doc: &Document) -> bool {
        self.step == Step::Row && doc.lines.first().is_some_and(|l| !crate::plain::is_slot(l))
    }
    fn current_at(self, book: &Reader, doc: &Document, index: usize, start: usize) -> Page {
        if self.rolling(doc) {
            return reader::paginate_scrolling(
                doc,
                book,
                start,
                self.adaptive_text.then_some(self.measured_spacing),
                false,
                None,
            );
        }
        if self.step != Step::Single || self.active_row(doc, index).is_none() {
            return if self.layout_mode() == LayoutMode::Measured {
                reader::paginate_measured(doc, &book.text, start, book.paragraphs)
            } else if self.adaptive_text {
                reader::paginate_adaptive(doc, &book.text, start, book.paragraphs)
            } else {
                reader::paginate(doc, &book.text, start, book.paragraphs)
            };
        }
        let single = self.active_row(doc, index);
        let mut end = start;
        let rows = doc
            .lines
            .iter()
            .enumerate()
            .map(|(i, line)| {
                if Some(i) == single {
                    let (row, next) = if self.layout_mode() == LayoutMode::Measured {
                        reader::layout_measured(doc, i, &book.text, start, book.paragraphs)
                    } else if self.adaptive_text {
                        reader::layout_adaptive(doc, i, &book.text, start, book.paragraphs)
                    } else {
                        reader::layout(line, &book.text, start, book.paragraphs)
                    };
                    end = next;
                    row
                } else {
                    Row {
                        text: line.text().to_owned(),
                        keep: true,
                        ..Default::default()
                    }
                }
            })
            .collect();
        Page {
            rows,
            start,
            end,
            total: book.text.len(),
        }
    }
    pub fn page(self, book: &Reader, doc: &Document, index: usize) -> Page {
        self.current_at(book, doc, index, book.offset.min(book.text.len()))
    }
    /// A successful turn in an unchanged document can reuse the rows
    /// currently visible in the native reader, independently of direction.
    pub fn after_turn(self, book: &Reader, doc: &Document, index: usize, previous: &Page) -> Page {
        if self.rolling(doc)
            && previous.total == book.text.len()
            && previous.rows.len() == doc.lines.len()
        {
            reader::paginate_scrolling(
                doc,
                book,
                book.offset,
                self.adaptive_text.then_some(self.measured_spacing),
                false,
                Some(previous),
            )
        } else {
            self.page(book, doc, index)
        }
    }

    /// Add newly confirmed rows without changing the text a reader has
    /// already seen. Fall back to ordinary pagination if recognition merged
    /// two fragments or changed a protection decision. Page start is invariant.
    pub fn extend_page(
        self,
        book: &Reader,
        doc: &Document,
        focus: usize,
        old: &Document,
        visible: &Page,
    ) -> Page {
        if self.step == Step::Single
            || self.rolling(doc)
            || visible.start != book.offset
            || visible.total != book.text.len()
            || old.lines.len() != visible.rows.len()
            || old.lines.len() > doc.lines.len()
            || !old.lines.iter().zip(&doc.lines).all(|(a, b)| {
                a.ink == b.ink
                    && a.zone == b.zone
                    && a.tune == b.tune
                    && a.text() == b.text()
                    && a.icons == b.icons
                    && a.underlines == b.underlines
            })
        {
            return self.page(book, doc, focus);
        }
        reader::paginate_with(
            doc,
            &book.text,
            book.offset,
            book.paragraphs,
            self.adaptive_text.then_some(self.measured_spacing),
            Some(visible),
        )
    }
    /// Use actual shaping and the first slot that can display text. A
    /// pinned caption or a narrow row that fits no glyph is not progress.
    fn first_end(
        self,
        book: &Reader,
        doc: &Document,
        index: usize,
        mut pos: usize,
    ) -> Option<usize> {
        if self.rolling(doc) {
            let first = reader::paginate_scrolling(
                doc,
                book,
                pos,
                self.adaptive_text.then_some(self.measured_spacing),
                true,
                None,
            );
            return first.rows.first().and_then(|row| row.flow.map(|f| f.end));
        }
        let only = if self.step == Step::Single {
            Some(self.active_row(doc, index)?)
        } else {
            None
        };
        for (i, line) in doc.lines.iter().enumerate() {
            if only.is_some_and(|selected| i != selected)
                || !line.tune.enabled
                || line.tune.literal.is_some()
            {
                continue;
            }
            let (row, end) = if self.layout_mode() == LayoutMode::Measured {
                reader::layout_measured(doc, i, &book.text, pos, book.paragraphs)
            } else if self.adaptive_text {
                reader::layout_adaptive(doc, i, &book.text, pos, book.paragraphs)
            } else {
                reader::layout(line, &book.text, pos, book.paragraphs)
            };
            if !row.keep && end > pos {
                return Some(end);
            }
            pos = end;
            if pos == book.text.len() {
                break;
            }
        }
        None
    }

    fn forward_target(
        self,
        book: &Reader,
        doc: &Document,
        index: usize,
        page: &Page,
    ) -> Option<usize> {
        if page.end >= book.text.len() || book.offset != page.start || page.end <= page.start {
            return None;
        }
        let next = if self.step == Step::Row {
            page.rows
                .iter()
                .find_map(|r| r.flow.map(|f| f.end))
                .or_else(|| self.first_end(book, doc, index, page.start))?
        } else {
            page.end
        };
        if next <= book.offset || next >= book.text.len() {
            return None;
        }
        if self.step == Step::Row
            && page
                .rows
                .iter()
                .any(|r| r.flow.is_some_and(|f| f.end > next))
        {
            return Some(next);
        }
        self.first_end(book, doc, index, next).map(|_| next)
    }
    pub fn can_advance(self, book: &Reader, doc: &Document, index: usize, page: &Page) -> bool {
        self.forward_target(book, doc, index, page).is_some()
    }
    pub fn turn(
        self,
        forward: bool,
        book: &mut Reader,
        doc: &Document,
        index: usize,
        page: &Page,
    ) -> bool {
        if forward {
            let Some(next) = self.forward_target(book, doc, index, page) else {
                return false;
            };
            if book.history.len() >= 4096 {
                book.history.drain(0..1024);
            }
            book.row_turn = if self.step == Step::Row {
                book.row_turn.wrapping_add(1)
            } else {
                0
            };
            book.history.push(book.offset);
            book.offset = next;
            true
        } else {
            if book.offset == 0 {
                return false;
            }
            if let Some(previous) = book.history.pop() {
                book.row_turn = if self.step == Step::Row {
                    book.row_turn.wrapping_sub(1)
                } else {
                    0
                };
                book.offset = previous;
                return true;
            }
            if self.step == Step::Page {
                return if self.layout_mode() == LayoutMode::Measured {
                    book.prev_measured(doc)
                } else if self.adaptive_text {
                    book.prev_adaptive(doc)
                } else {
                    book.prev(doc)
                };
            }
            // Reopening a book clears history. Reconstruct only the needed
            // unit with a bounded binary search, never scan the entire book.
            let phase = book.row_turn;
            if self.rolling(doc) {
                book.row_turn = book.row_turn.wrapping_sub(1);
            }
            let mut lo = 0;
            let mut hi = book.offset;
            while lo < hi {
                let start = lo + (hi - lo) / 2;
                if self.first_end(book, doc, index, start).unwrap_or(start) < book.offset {
                    lo = start + 1
                } else {
                    hi = start
                }
            }
            if lo >= book.offset {
                book.row_turn = phase;
                return false;
            }
            book.offset = lo;
            true
        }
    }
}

/// Transfer only intentional edits to rows still present in the final pass.
/// An automatic classification always follows the most recent review.
pub fn carry_tuning(old: &Document, new: &mut Document, focus: usize) -> usize {
    let mut index = None;
    for (i, prev) in old.lines.iter().enumerate() {
        let Some((j, line)) = new
            .lines
            .iter_mut()
            .enumerate()
            .find(|(_, l)| l.ink == prev.ink && l.text() == prev.text())
        else {
            continue;
        };
        if i == focus {
            index = Some(j);
        }
        let enabled = if prev.tune.enabled == prev.review.reason.is_none() {
            line.tune.enabled
        } else {
            prev.tune.enabled
        };
        line.tune = prev.tune.clone();
        line.tune.enabled = enabled;
    }
    new.holes.clone_from(&old.holes);
    new.restore_icon_groups(&old.icon_groups, 1., 1.);
    index.unwrap_or_else(|| focus.min(new.lines.len().saturating_sub(1)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Rect;
    #[test]
    fn retired_page_timer_is_ignored_on_import() {
        let cfg: Reading =
            serde_json::from_str(r#"{"auto":true,"interval":1,"characters_per_minute":300}"#)
                .unwrap();
        let data = serde_json::to_value(cfg).unwrap();
        for key in ["auto", "interval", "characters_per_minute", "tick_ms"] {
            assert!(data.get(key).is_none());
        }
    }
    fn reader_doc() -> Document {
        let mut doc = Document::default();
        for i in 0..5 {
            let mut l = Line {
                ink: Rect::new(1, i * 20, 240, 19),
                zone: Rect::new(0, i * 20, 270, 20),
                ..Default::default()
            };
            l.tune.enabled = i != 0;
            l.tune.limit = 3 + i as usize;
            if i == 1 {
                l.tune.literal = Some("固定".into());
            }
            l.fit.x = 1.;
            l.fit.advance = 225.;
            doc.lines.push(l);
        }
        doc
    }
    #[test]
    fn source_count_respects_pinned_protected_and_width() {
        let mut doc = reader_doc();
        for l in &mut doc.lines {
            l.reading.text = "A 1中文".to_owned();
            l.tune.width = 190;
        }
        assert_eq!(apply_source_limits(&mut doc, true), 2);
        assert_eq!(doc.lines[0].tune.limit, 3);
        assert_eq!(doc.lines[1].tune.limit, 4);
        for l in &doc.lines[2..] {
            assert_eq!(l.tune.limit, 5);
            assert_eq!(l.tune.width, 190);
        }
        assert_eq!(apply_source_limits(&mut doc, false), 3);
        assert!(doc.lines[2..].iter().all(|l| l.tune.limit == 0));
    }
    #[test]
    fn a_legacy_wheel_flag_no_longer_overrides_page_mode() {
        let old: Reading = serde_json::from_str(
            r#"{"step":"Page","wheel":true,"wheel_by_line":true,"reverse_wheel":true}"#,
        )
        .unwrap();
        assert_eq!(old.step, Step::Page);
        assert!(old.wheel && old.reverse_wheel);
        assert!(
            !serde_json::to_string(&old)
                .unwrap()
                .contains("wheel_by_line")
        );
    }
    #[test]
    fn row_single_paragraph_and_reverse_navigation() {
        let doc = reader_doc();
        for (mode, expected) in [(Step::Page, 18), (Step::Row, 5), (Step::Single, 5)] {
            let opts = Reading {
                step: mode,
                ..Default::default()
            };
            let mut book = Reader::new(
                "一二三四五六七八九十甲乙丙丁戊己庚辛壬癸子丑寅卯辰巳午未申酉戌亥",
                false,
            );
            let page = opts.page(&book, &doc, 4);
            if mode == Step::Single {
                assert!(
                    page.rows
                        .iter()
                        .enumerate()
                        .all(|(i, r)| r.keep == (i != 2))
                );
                assert_eq!(page.rows[2].text, "一二三四五");
            } else {
                assert!(page.rows[0].keep);
                assert_eq!(page.rows[1].text, "固定");
            }
            assert!(opts.turn(true, &mut book, &doc, 4, &page));
            assert_eq!(book.offset, expected);
            let next = opts.page(&book, &doc, 4);
            assert!(opts.turn(false, &mut book, &doc, 4, &next));
            assert_eq!(book.offset, 0);
            book.seek(expected);
            assert!(opts.turn(false, &mut book, &doc, 4, &next));
            assert_eq!(book.offset, 0);
        }
        let mut book = Reader::new("一二\n三四五六七八九十甲乙丙丁戊己庚辛壬癸子丑寅卯", true);
        let opts = Reading {
            step: Step::Row,
            ..Default::default()
        };
        let page = opts.page(&book, &doc, 0);
        assert!(opts.turn(true, &mut book, &doc, 0, &page));
        assert_eq!(book.offset, 3);
    }
}
