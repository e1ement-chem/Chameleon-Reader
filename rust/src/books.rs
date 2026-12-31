//! Offline book import. A batch keeps only the first readable body in memory.
//! Other books contribute shelf metadata, so dropping a directory's worth of
//! long novels cannot create that many UTF-32 copies at the same time.
use super::*;
use chameleon::epub;
use std::io::Read;
#[path = "books/search.rs"]
mod search;
pub(crate) use search::Lookup;

// A book opened from Explorer has no captured page. The supplied sample's
// copy and line boxes are known at build time. Fit them with the local font
// renderer, without running a detector or a recognizer on our own artwork.
pub(super) fn preview_sheet() -> Option<Document> {
    let source = image::load_from_memory(include_bytes!("../assets/example.png"))
        .ok()?
        .into_rgb8();
    let grid = image::GrayImage::new(source.width(), source.height());
    let mut lines = Vec::new();
    let face = chameleon::model::Face::new("Microsoft YaHei", 16., 400, 12);
    for (i, s) in [
        "今天上午的例会将于九点开始，请准时参加。",
        "本周的工作计划已经更新，请查收最新文件。",
        "需要调整时间的同事请在今天下班前告知。",
        "项目上线之前，还需要完成最后一轮测试。",
        "如有其他建议，可以直接在评论中回复。",
    ]
    .iter()
    .enumerate()
    {
        let mut line =
            vision::manual_line(&source, Rect::new(12, 18 + i as i32 * 30, 490, 30), &grid)?;
        line.manual = false;
        line.reading.text = (*s).to_owned();
        line.reading.score = 1.;
        line.fit = chameleon::fitting::fit_line(&line, &source, std::slice::from_ref(&face), false);
        lines.push(line);
    }
    let mut doc = Document {
        source,
        grid,
        lines,
        ..Default::default()
    };
    chameleon::review::inspect(&mut doc);
    Some(doc)
}

fn chapter_position(chapters: &[(usize, String)], at: usize, forward: bool) -> Option<usize> {
    let after = chapters.partition_point(|(p, _)| *p <= at);
    let index = if forward {
        after
    } else {
        after.checked_sub(2)?
    };
    chapters.get(index).map(|c| c.0)
}

impl Editor {
    pub fn shelf_position(&self) -> usize {
        let preview = &self.lookup.preview;
        if preview.origin == self.reader.offset {
            preview.selected.unwrap_or(self.reader.offset)
        } else {
            self.reader.offset
        }
        .min(self.reader.text.len().saturating_sub(1))
    }

    pub fn show_shelf_body(&mut self) {
        self.lookup.active = false;
        self.lookup.focus = false;
        self.view.show_marks = false;
        self.lookup.preview = search::ShelfPreview {
            origin: self.reader.offset,
            ..Default::default()
        };
    }

    pub(crate) fn preview_book_at(&mut self, offset: usize, match_chars: usize) {
        self.show_shelf_body();
        let preview = &mut self.lookup.preview;
        preview.selected = Some(offset.min(self.reader.text.len().saturating_sub(1)));
        preview.match_chars = match_chars;
    }

    pub(crate) fn start_at_preview(&mut self) {
        let pos = self.shelf_position();
        if pos != self.reader.offset {
            self.jump(pos);
        }
        self.show_shelf_body();
        if self.return_to_reading && self.target.is_some() {
            self.continue_reading();
        } else {
            self.return_to_reading = false;
            self.dialog = Dialog::None;
        }
    }

    pub fn find_book(&mut self) {
        if self.dialog != Dialog::Library {
            self.show_shelf_body();
        }
        self.lookup.active = true;
        self.lookup.focus = true;
        self.lookup.scroll = true;
        self.lookup.recenter();
        self.dialog = Dialog::Library;
    }
    pub fn show_toc(&mut self) {
        if self.dialog != Dialog::Library {
            self.show_shelf_body();
        }
        self.lookup.preview.contents = true;
        self.lookup.active = false;
        self.view.show_marks = false;
        self.view.toc_query.clear();
        self.view.jump_toc = true;
        self.dialog = Dialog::Library;
    }
    pub fn adjacent_chapter(&self, forward: bool) -> Option<usize> {
        chapter_position(&self.chapters, self.reader.offset, forward)
    }
    pub(crate) fn preview_chapter(&self, forward: bool) -> Option<usize> {
        chapter_position(&self.chapters, self.shelf_position(), forward)
    }
    pub fn change_chapter(&mut self, forward: bool) -> bool {
        let Some(pos) = self.adjacent_chapter(forward) else {
            return false;
        };
        self.jump(pos);
        true
    }
    pub fn cycle_match(&mut self, forward: bool) -> bool {
        if !self.lookup.complete() || self.lookup.len() == 0 {
            self.find_book();
            return false;
        }
        let rank = self.lookup.neighbour(self.reader.offset, forward);
        self.open_match(rank)
    }
    pub(crate) fn open_match(&mut self, rank: usize) -> bool {
        let Some(pos) = self.lookup.position(rank) else {
            return false;
        };
        if pos >= self.reader.text.len() {
            return false;
        }
        if pos != self.reader.offset {
            if self.lookup.last_jump != Some(self.reader.offset) {
                self.return_position = Some(self.reader.offset);
            }
            self.lookup.last_jump = Some(pos);
        }
        self.lookup.select(rank);
        self.view.jump_toc = true;
        if !self.return_to_reading {
            self.dialog = Dialog::None;
        }
        if pos != self.reader.offset {
            self.seek(pos)
        }
        true
    }
}

pub(super) fn is_book(p: &Path) -> bool {
    p.extension().is_some_and(|e| {
        matches!(
            e.to_string_lossy().to_ascii_lowercase().as_str(),
            "txt" | "md" | "text" | "epub"
        )
    })
}
pub(super) struct Imported {
    items: Vec<Book>,
    content: Option<(Reader, Vec<(usize, String)>)>,
    errors: Vec<String>,
}

pub(super) fn load(path: PathBuf) -> Result<(Book, String)> {
    let is_epub = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("epub"));
    let f = std::fs::File::open(&path).context("文件已移动或无法读取，请重新导入")?;
    let size = f.metadata()?.len();
    ensure!(
        size <= epub::MAX_BOOK_BYTES as u64,
        "单本文件不能超过 128 MiB"
    );
    let mut data = Vec::with_capacity(size as usize + 1);
    f.take(epub::MAX_BOOK_BYTES as u64 + 1)
        .read_to_end(&mut data)?;
    ensure!(
        data.len() <= epub::MAX_BOOK_BYTES,
        "单本文件不能超过 128 MiB"
    );
    let text = if is_epub {
        epub::decode(&data)?
    } else {
        reader::decode_owned(data)?
    };
    let mut id = 14695981039346656037u64;
    for &b in text.as_bytes() {
        id = (id ^ b as u64).wrapping_mul(1099511628211)
    }
    let book = Book {
        title: path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string(),
        key: format!("{id:016x}"),
        path: std::path::absolute(&path).unwrap_or(path),
        len: text.chars().count(),
    };
    Ok((book, text))
}
fn read(paths: Vec<PathBuf>) -> Imported {
    let mut batch = Imported {
        items: vec![],
        content: None,
        errors: vec![],
    };
    for p in paths {
        match load(p) {
            Ok((book, text)) => {
                if batch.items.iter().any(|b| b.key == book.key) {
                    continue;
                }
                if batch.content.is_none() {
                    let mut chars = Vec::with_capacity(book.len);
                    chars.extend(text.chars());
                    drop(text);
                    let reader = Reader {
                        text: chars,
                        ..Default::default()
                    };
                    let chapters = workspace::chapters(&reader.text);
                    batch.content = Some((reader, chapters));
                }
                batch.items.push(book)
            }
            Err(e) => batch.errors.push(format!("{e:#}")),
        }
    }
    batch
}

impl Editor {
    pub(super) fn open_books(&mut self, mut paths: Vec<PathBuf>) {
        if self.book_loading || paths.is_empty() {
            return;
        }
        if !self.config.remember {
            paths.truncate(1)
        }
        let (tx, ctx, hwnd) = (self.tx.clone(), self.ctx.clone(), self.hwnd);
        match thread::Builder::new()
            .name("chameleon-book".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(|| read(paths))
                    .map_err(|_| "文件解析失败，之前的阅读位置已保留".to_owned());
                let _ = tx.send(Event::Books(Box::new(result)));
                desktop::pulse(hwnd);
                ctx.request_repaint();
            }) {
            Ok(_) => self.book_loading = true,
            Err(e) => self.notify(format!("无法打开书籍 · {e}"), true),
        }
    }

    pub(super) fn imported(&mut self, result: Result<Imported, String>) {
        self.book_loading = false;
        if !result
            .as_ref()
            .is_ok_and(|batch| batch.content.is_some() && !batch.items.is_empty())
        {
            self.after_import = None;
        }
        let mut batch = match result {
            Ok(batch) => batch,
            Err(error) => {
                self.notify(error, true);
                return;
            }
        };
        let count = batch.items.len();
        if let (Some((reader, chapters)), Some(book)) =
            (batch.content.take(), batch.items.first().cloned())
        {
            self.save();
            if self.config.remember {
                self.config.shelf.retain(|b| {
                    !batch
                        .items
                        .iter()
                        .any(|new| new.key == b.key || new.path == b.path)
                });
                self.config.shelf.splice(0..0, batch.items);
            }
            self.install_reader(book.key, book.title, reader, chapters);
        }
        if let Some(message) = batch.errors.first() {
            let text = if count == 0 && batch.errors.len() == 1 {
                message.clone()
            } else {
                format!(
                    "已导入 {count} 本，{} 本无法打开 · {message}",
                    batch.errors.len()
                )
            };
            self.notify(text, true);
        } else if count > 1 {
            self.notify(format!("已导入 {count} 本，已打开第一本"), false);
        }
    }

    pub(super) fn install_reader(
        &mut self,
        key: String,
        title: String,
        mut book: Reader,
        chapters: Vec<(usize, String)>,
    ) {
        book.paragraphs = self.config.paragraphs;
        if self.config.remember
            && let Some(&at) = self.config.bookmarks.get(&key)
        {
            book.seek(at)
        }
        self.reader = book;
        self.chapters = chapters;
        self.book_key = Some(key.clone());
        self.title = title;
        if self.config.remember {
            self.config.last_book = Some(key)
        }
        self.after_book_change();
        self.save()
    }
    pub(super) fn after_book_change(&mut self) {
        self.lookup = Lookup::default();
        self.dialog = if self.return_to_reading || self.dialog == Dialog::Library {
            Dialog::Library
        } else {
            Dialog::None
        };
        self.return_position = None;
        self.view.seek_preview = None;
        self.view.show_marks = false;
        self.view.toc_query.clear();
        self.view.forget_book = None;
        self.view.jump_toc = true;
        self.view.end_selection();
        self.change()
    }
    pub fn marks(&self) -> &[usize] {
        self.book_key
            .as_ref()
            .filter(|_| self.config.remember)
            .and_then(|key| self.config.marks.get(key))
            .map_or(&[], Vec::as_slice)
    }
    pub fn toggle_mark(&mut self, n: usize) {
        let Some(key) = self.book_key.clone().filter(|_| self.config.remember) else {
            self.notify("请先打开书架中的书并启用进度记忆", true);
            return;
        };
        let marks = self.config.marks.entry(key).or_default();
        let message = match marks.binary_search(&n) {
            Ok(i) => {
                marks.remove(i);
                "已移除书签"
            }
            Err(i) => {
                marks.insert(i, n);
                "已添加书签，可在书架查看"
            }
        };
        self.save();
        self.notify(message, false)
    }
    pub fn jump(&mut self, to: usize) {
        self.lookup.last_jump = None;
        self.lookup.recenter();
        if to != self.reader.offset {
            self.return_position = Some(self.reader.offset)
        }
        self.view.jump_toc = true;
        self.seek(to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{
        Context, Event as UiEvent, Key, Modifiers, Pos2, RawInput, Rect as Box2, vec2,
    };

    #[test]
    fn book_preview_is_five_ready_rows_without_ocr() {
        let doc = preview_sheet().unwrap();
        assert_eq!(doc.lines.len(), 5);
        assert!(
            doc.lines
                .iter()
                .all(|l| l.tune.enabled && !l.fit.positions.is_empty())
        );
        let r = Reader::new(include_str!("../assets/sample.txt"), false);
        let p = r.current(&doc);
        assert!(p.count() > 50);
        assert_eq!(reader::render(&doc, &p, Mode::Proof), doc.source);
    }
    #[test]
    fn utf8_import_reuses_the_original_allocation_and_keeps_scalar_offsets() {
        let bytes = "第 1 章 你好！\nSecond line".as_bytes().to_vec();
        let addr = bytes.as_ptr();
        let text = reader::decode_owned(bytes).unwrap();
        assert_eq!(text.as_ptr(), addr);
        for input in [
            "\u{feff}新章\r\n\tA\rB\u{2028}C\u{2029}D",
            "a\r\r\n",
            "甲\n乙",
            "abc\tdef",
        ] {
            let old = input
                .trim_start_matches('\u{feff}')
                .replace("\r\n", "\n")
                .replace(['\r', '\u{2028}', '\u{2029}'], "\n")
                .replace('\t', "  ");
            assert_eq!(
                reader::decode_owned(input.as_bytes().to_vec()).unwrap(),
                old
            );
        }
        let mut utf16 = vec![255, 254];
        utf16.extend("卷 🐸\r\n终".encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(reader::decode_owned(utf16).unwrap(), "卷 🐸\n终");
    }
    #[test]
    fn chapters_respect_the_current_heading_and_intro() {
        let chapters = [(14, "一".into()), (40, "二".into()), (88, "三".into())];
        assert_eq!(chapter_position(&chapters, 0, true), Some(14));
        assert_eq!(chapter_position(&chapters, 20, false), None);
        assert_eq!(chapter_position(&chapters, 40, false), Some(14));
        assert_eq!(chapter_position(&chapters, 41, true), Some(88));
        assert_eq!(chapter_position(&chapters, 90, true), None);
    }

    fn key_frame(a: &mut Editor, key: Option<Key>, mods: Modifiers) {
        let events = key.map_or_else(Vec::new, |key| {
            [true, false]
                .into_iter()
                .map(|pressed| UiEvent::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: mods,
                })
                .collect()
        });
        frame(a, events, mods)
    }
    fn frame(a: &mut Editor, events: Vec<UiEvent>, mods: Modifiers) {
        let _ = render_frame(a, events, mods);
    }
    fn render_frame(
        a: &mut Editor,
        events: Vec<UiEvent>,
        mods: Modifiers,
    ) -> eframe::egui::FullOutput {
        let ctx = a.ctx.clone();
        let raw = RawInput {
            screen_rect: Some(Box2::from_min_size(
                Pos2::ZERO,
                if a.view.pocket.is_some() {
                    vec2(490., 340.)
                } else {
                    vec2(1210., 830.)
                },
            )),
            modifiers: mods,
            events,
            ..Default::default()
        };
        ctx.run(raw, |ctx| {
            if a.view.pocket.is_some() {
                ui::pocket::draw(a, ctx)
            } else {
                if a.dirty {
                    a.refresh()
                }
                ui::show(a, ctx)
            }
        })
    }

    fn shelf_click(a: &mut Editor, pos: Pos2) {
        frame(a, vec![UiEvent::PointerMoved(pos)], Modifiers::NONE);
        for pressed in [true, false] {
            frame(
                a,
                vec![UiEvent::PointerButton {
                    pos,
                    button: eframe::egui::PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }],
                Modifiers::NONE,
            );
        }
        frame(a, Vec::new(), Modifiers::NONE);
    }
    fn painted_text(
        a: &mut Editor,
        predicate: impl Fn(&str) -> bool,
    ) -> eframe::egui::epaint::TextShape {
        let output = render_frame(a, Vec::new(), Modifiers::NONE);
        for shape in output.shapes {
            if let eframe::egui::Shape::Text(text) = shape.shape
                && predicate(text.galley.text())
            {
                return text;
            }
        }
        panic!("expected visible shelf text");
    }
    fn shelf_point(a: &mut Editor, s: &str) -> Pos2 {
        let t = painted_text(a, |x| x == s);
        t.pos + t.galley.rect.center().to_vec2()
    }

    #[test]
    fn shelf_text_browse_select_and_commit_share_the_same_scalar_offset() {
        let mut w = Editor::construct(
            Context::default(),
            0,
            None,
            Settings {
                shortcuts: Default::default(),
                ..Settings::default()
            },
        )
        .unwrap();
        while w.busy || w.book_loading {
            let event =
                w.rx.recv_timeout(std::time::Duration::from_secs(20))
                    .unwrap();
            w.receive(event);
        }
        let story = "第一章 松风\n有一只小树蛙在🌧里看雨。卷起袖子吹晚风。\n第二章 林荫\n窗边的云散了。\n第三章 花园\n我在屋里看书。";
        w.load_book("shelf-test".into(), "样书".into(), story);
        w.dialog = Dialog::Library;
        w.show_shelf_body();
        frame(&mut w, Vec::new(), Modifiers::NONE);
        let text = painted_text(&mut w, |s| s == story);
        let row = &text.galley.rows[1];
        let glyph = row.glyphs.iter().find(|g| g.chr == '雨').unwrap();
        let clicked = text.pos + glyph.logical_rect().center().to_vec2();
        let cursor = w.reader.text.iter().position(|&c| c == '雨').unwrap();
        shelf_click(&mut w, clicked);
        assert_eq!(w.shelf_position(), cursor);
        assert_eq!(w.reader.offset, 0);
        key_frame(&mut w, Some(Key::ArrowRight), Modifiers::NONE);
        assert_eq!(w.shelf_position(), cursor + 1);
        key_frame(&mut w, Some(Key::M), Modifiers::COMMAND);
        assert_eq!(w.marks(), [cursor + 1]);
        assert_eq!(w.config.bookmarks.get("shelf-test"), Some(&0));
        let commit = shelf_point(&mut w, "从这里读");
        shelf_click(&mut w, commit);
        assert!(w.dialog == Dialog::None);
        assert_eq!(w.reader.offset, cursor + 1);
        assert_eq!(w.config.bookmarks.get("shelf-test"), Some(&(cursor + 1)));
        w.show_toc();
        frame(&mut w, Vec::new(), Modifiers::NONE);
        let chapter = shelf_point(&mut w, "第三章 花园");
        shelf_click(&mut w, chapter);
        assert_eq!(w.shelf_position(), w.chapters[2].0);
        assert_eq!(w.reader.offset, cursor + 1);
        key_frame(&mut w, Some(Key::Escape), Modifiers::NONE);
        assert_eq!(w.reader.offset, cursor + 1);
        assert!(w.dialog == Dialog::None);

        w.find_book();
        w.lookup.query = "云散".into();
        frame(&mut w, Vec::new(), Modifiers::NONE);
        let snippet = painted_text(&mut w, |s| s.contains("窗边的云"));
        shelf_click(&mut w, snippet.pos + vec2(30., 9.));
        let result = w.reader.text.iter().position(|&c| c == '云').unwrap();
        assert!(w.dialog == Dialog::Library && !w.lookup.active);
        assert_eq!(w.lookup.preview.match_chars, 2);
        assert_eq!(w.shelf_position(), result);
        assert_eq!(w.reader.offset, cursor + 1);
        w.open_builtin(workspace::SAMPLE);
        assert!(w.dialog == Dialog::Library);
        assert_eq!(w.lookup.preview.selected, None);
        assert_eq!(w.shelf_position(), w.reader.offset);
    }
    #[test]
    fn shelf_text_long_jumps_and_double_click_do_not_retarget() {
        let mut w = Editor::construct(
            Context::default(),
            0,
            None,
            Settings {
                shortcuts: Default::default(),
                ..Settings::default()
            },
        )
        .unwrap();
        while w.busy || w.book_loading {
            let event =
                w.rx.recv_timeout(std::time::Duration::from_secs(20))
                    .unwrap();
            w.receive(event);
        }
        let story = format!(
            "第一章 秋\n{}\n第二章 冬\n{}\n第三章 春\n{}\n尾声文字\n",
            "窗外的雨声渐渐小了。".repeat(4500),
            "忽然下起新雪。".repeat(4000),
            "春天到了。".repeat(5000)
        );
        w.load_book("shelf-long".into(), "长文".into(), &story);
        w.dialog = Dialog::Library;
        w.show_shelf_body();
        frame(&mut w, Vec::new(), Modifiers::NONE);
        key_frame(&mut w, Some(Key::End), Modifiers::NONE);
        assert_eq!(w.shelf_position(), w.reader.text.len() - 2);
        assert_eq!(w.reader.offset, 0);
        let tail = painted_text(&mut w, |s| s.ends_with("尾声文字\n"));
        assert!(tail.galley.text().chars().count() < 4500);
        key_frame(&mut w, Some(Key::Home), Modifiers::NONE);
        assert_eq!(w.shelf_position(), 0);
        key_frame(&mut w, Some(Key::PageDown), Modifiers::NONE);
        assert!(w.shelf_position() > 0);
        assert_eq!(w.reader.offset, 0);
        w.show_toc();
        for _ in 0..24 {
            frame(&mut w, Vec::new(), Modifiers::NONE)
        }
        let row = shelf_point(&mut w, "第二章 冬");
        let pos = w.chapters[1].0;
        shelf_click(&mut w, row);
        assert_eq!(w.shelf_position(), pos);
        assert_eq!(w.reader.offset, 0);
        shelf_click(&mut w, row);
        assert!(w.dialog == Dialog::None);
        assert_eq!(w.reader.offset, pos);
        assert_eq!(w.return_position, Some(0));
    }
    #[test]
    fn local_search_round_trip_keeps_marks_and_clears_stale_results() {
        let mut w = Editor::construct(
            Context::default(),
            0,
            None,
            Settings {
                shortcuts: Default::default(),
                ..Default::default()
            },
        )
        .unwrap();
        while w.busy || w.book_loading {
            let event =
                w.rx.recv_timeout(std::time::Duration::from_secs(20))
                    .unwrap();
            w.receive(event)
        }
        w.load_book(
            "synthetic-reading-test".into(),
            "临时测试".into(),
            "第一章 雨\n🌂在等车。\n第二章 山\n又在等车。\n第三章 城\n第三次等车。",
        );
        w.seek(2);
        w.toggle_mark(2);
        let hits = w
            .reader
            .text
            .windows(2)
            .enumerate()
            .filter_map(|(i, p)| (p == ['等', '车']).then_some(i))
            .collect::<Vec<_>>();
        w.lookup.query = "等车".into();
        key_frame(&mut w, Some(Key::F), Modifiers::COMMAND);
        key_frame(&mut w, None, Modifiers::NONE);
        assert!(w.dialog == Dialog::Library && w.lookup.active);
        assert_eq!(w.lookup.selected, Some(0));
        key_frame(&mut w, Some(Key::ArrowDown), Modifiers::NONE);
        assert_eq!(w.lookup.selected, Some(1));
        key_frame(&mut w, Some(Key::Enter), Modifiers::NONE);
        assert!(w.dialog == Dialog::None);
        assert_eq!(w.reader.offset, hits[1]);
        key_frame(&mut w, None, Modifiers::NONE);
        key_frame(&mut w, Some(Key::F3), Modifiers::NONE);
        assert_eq!(w.reader.offset, hits[2]);
        key_frame(&mut w, Some(Key::F3), Modifiers::SHIFT);
        assert_eq!(w.reader.offset, hits[1]);
        assert_eq!(w.return_position, Some(2));
        w.jump(w.return_position.unwrap());
        assert_eq!(w.reader.offset, 2);
        assert_eq!(w.marks(), [2]);
        key_frame(&mut w, Some(Key::PageDown), Modifiers::COMMAND);
        assert_eq!(w.reader.offset, w.chapters[1].0);
        key_frame(&mut w, Some(Key::PageUp), Modifiers::COMMAND);
        assert_eq!(w.reader.offset, w.chapters[0].0);
        key_frame(&mut w, Some(Key::T), Modifiers::COMMAND);
        assert!(w.dialog == Dialog::Library && !w.lookup.active && !w.view.show_marks);
        key_frame(&mut w, Some(Key::K), Modifiers::COMMAND);
        frame(&mut w, vec![UiEvent::Text("西游".into())], Modifiers::NONE);
        assert_eq!(w.lookup.shelf, "西游");
        assert_eq!(w.lookup.query, "等车");
        key_frame(&mut w, Some(Key::Escape), Modifiers::NONE);
        assert!(w.dialog == Dialog::None);
        assert!(w.change_chapter(true));
        ui::pocket::enter(&mut w);
        key_frame(&mut w, Some(Key::F), Modifiers::COMMAND);
        key_frame(&mut w, None, Modifiers::NONE);
        key_frame(&mut w, Some(Key::Enter), Modifiers::NONE);
        assert_eq!(w.reader.offset, hits[1]);
        assert!(w.view.pocket.is_some());
        key_frame(&mut w, Some(Key::PageDown), Modifiers::COMMAND);
        assert_eq!(w.reader.offset, w.chapters[2].0);
        key_frame(&mut w, Some(Key::PageUp), Modifiers::COMMAND);
        assert_eq!(w.reader.offset, w.chapters[1].0);
        key_frame(&mut w, Some(Key::T), Modifiers::COMMAND);
        key_frame(&mut w, Some(Key::Escape), Modifiers::NONE);
        assert!(w.view.pocket.is_some());
        key_frame(&mut w, Some(Key::F6), Modifiers::NONE);
        assert!(w.view.pocket.is_none());
        // A query from the overlay must not resume it without the user
        // choosing Continue. Test the session transition without a screen.
        w.return_to_reading = true;
        w.find_book();
        key_frame(&mut w, None, Modifiers::NONE);
        key_frame(&mut w, Some(Key::Enter), Modifiers::NONE);
        assert!(w.dialog == Dialog::Library && w.return_to_reading);
        assert_eq!(w.reader.offset, hits[1]);
        assert!(w.change_chapter(true));
        assert!(w.dialog == Dialog::Library && w.return_to_reading);
        assert_eq!(w.reader.offset, w.chapters[2].0);
        w.return_to_reading = false;
        w.open_builtin(workspace::SAMPLE);
        assert_eq!(w.lookup.len(), 0);
        assert!(w.lookup.shelf.is_empty());
        assert!(w.lookup.query.is_empty());
        assert_eq!(w.return_position, None);
        assert!(w.marks().is_empty());
        // A focused shelf filter owns Enter, even if the body tab also
        // contains matches that could otherwise trigger a second jump.
        w.lookup.query = w.reader.text.iter().take(2).collect();
        w.find_book();
        key_frame(&mut w, None, Modifiers::NONE);
        key_frame(&mut w, Some(Key::K), Modifiers::COMMAND);
        frame(&mut w, vec![UiEvent::Text("西游".into())], Modifiers::NONE);
        key_frame(&mut w, Some(Key::Enter), Modifiers::NONE);
        assert_eq!(w.book_key.as_deref(), Some(workspace::SAMPLE));
        assert_eq!(w.reader.offset, 0);
    }
    #[test]
    fn mixed_batch_dedup_and_corrupt_epub() {
        assert!(is_book(Path::new("导入.EpUb")));
        assert!(!is_book(Path::new("图.png")));
        let root = std::env::temp_dir().join(format!("chameleon-import-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let a = root.join("a.TXT");
        let b = root.join("b.text");
        let c = root.join("bad.epub");
        std::fs::write(&a, "第一章 风\r\n测试").unwrap();
        std::fs::write(&b, "第一章 风\n测试").unwrap();
        std::fs::write(&c, "not an epub").unwrap();
        let batch = read(vec![c.clone(), a.clone(), b.clone()]);
        assert_eq!(batch.items.len(), 1);
        assert_eq!(batch.items[0].len, 8);
        assert_eq!(batch.errors.len(), 1);
        assert_eq!(batch.content.unwrap().1, vec![(0, "第一章 风".into())]);
        for p in [a, b, c] {
            std::fs::remove_file(p).unwrap()
        }
        std::fs::remove_dir(root).unwrap();
    }
}
