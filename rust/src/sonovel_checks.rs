use super::super::{Dialog, Settings, Theme};
use super::*;
use crate::cpu_painter::Painter;
use egui::{Color32, Event, Modifiers, PointerButton};
use std::time::{Duration, Instant};

#[test]
fn request_and_protocol_keep_camel_case_and_validate_progress() {
    let hit:Packet=serde_json::from_str(r#"{"kind":"book","sourceId":1,"title":"渡口","author":"甲","source":"样书","url":"https://example.org/b"}"#).unwrap();
    let Packet::Book(hit) = hit else { panic!() };
    assert_eq!(hit.source_id, 1);
    assert!(hit.latest.is_empty());
    let req = Request {
        op: Op::Download,
        term: String::new(),
        source_id: 1,
        url: hit.url,
        chapter: 0,
        filename: "示例.txt".into(),
        destination: None,
        items: vec![],
    };
    let json = serde_json::to_value(req).unwrap();
    assert_eq!(json["sourceId"], 1);
    assert_eq!(json["op"], "download");
    assert!(json.get("filename").is_none());
}

#[test]
fn latest_title_is_completed_per_source_without_erasing_a_known_name() {
    let Packet::Book(mut hit) = serde_json::from_str(
        r#"{"kind":"book","sourceId":1,"title":"渡口","source":"甲","url":"https://example.org/b","total":3,"size":"482字","latest":"第2章 晚风"}"#,
    ).unwrap() else { panic!() };
    assert_eq!(hit.latest, "第2章 晚风");
    assert!(!hit.needs_details());
    hit.total = 0;
    assert!(hit.needs_details());
    hit.total = 3;
    hit.size.clear();
    assert!(hit.needs_details());
    hit.size = "482字".into();
    hit.latest.clear();
    assert!(hit.needs_details());
    hit.checked = true;
    assert!(!hit.needs_details());
    let mut other = hit.clone();
    other.source_id = 2;
    other.latest = "第二章".into();
    let (tx, receiver) = mpsc::channel();
    let mut c = Catalog {
        hits: vec![hit, other],
        metadata: Some(Task {
            op: Op::Metadata,
            receiver,
            stop: Arc::new(AtomicBool::new(false)),
        }),
        ..Default::default()
    };
    for latest in ["第3章 黎明", "  "] {
        let packet = serde_json::json!({
            "kind":"metadata", "sourceId":1, "url":"https://example.org/b", "latest":latest
        });
        let Packet::Metadata(info) = serde_json::from_value(packet).unwrap() else {
            panic!()
        };
        tx.send(Update::Info(info)).unwrap();
        c.poll(&egui::Context::default());
        assert_eq!(c.hits[0].latest, "第3章 黎明");
        assert_eq!(c.hits[1].latest, "第二章");
    }
    let Packet::Preview(page) = serde_json::from_str(
        r#"{"kind":"preview","total":4,"chapter":0,"heading":"第1章 河岸","text":"河水潺潺","title":"渡口","latest":"第4章 清晨"}"#,
    ).unwrap() else { panic!() };
    let (tx, receiver) = mpsc::channel();
    c.selected = Some(0);
    c.task = Some(Task {
        op: Op::Preview,
        receiver,
        stop: Arc::new(AtomicBool::new(false)),
    });
    tx.send(Update::Complete(Ok(Finished::Page(page)))).unwrap();
    c.poll(&egui::Context::default());
    assert_eq!(c.hits[0].latest, "第4章 清晨");
    assert_eq!(c.hits[0].total, 4);
}

#[test]
fn latest_title_is_clipped_before_counts_and_buttons_at_each_width() {
    let ctx = egui::Context::default();
    let mut a = Editor::construct(
        ctx.clone(),
        0,
        None,
        Settings {
            shortcuts: Default::default(),
            theme: Theme::Light,
            ..Default::default()
        },
    )
    .unwrap();
    a.wait_for_books_and_ocr();
    a.dialog = Dialog::Sources;
    a.catalog.submitted = true;
    a.catalog.hits = vec![Hit {
        source_id: 1,
        title: "山海".repeat(80),
        author: "小川".into(),
        source: "样书".into(),
        url: "https://example.org/b".into(),
        size: "425万字".into(),
        total: 1500,
        latest: format!("第1500章 {}", "暮色".repeat(90)),
        checked: true,
        local: None,
    }];
    for (width, height) in [(1210., 830.), (890., 565.), (752., 440.)] {
        let mut draw = || {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, height),
                    )),
                    ..Default::default()
                },
                |ctx| a.update_view(ctx),
            )
        };
        for _ in 0..3 {
            draw();
        }
        let frame = draw();
        let find = |snippet: &str| {
            frame
                .shapes
                .iter()
                .find_map(|shape| {
                    if let egui::Shape::Text(t) = &shape.shape
                        && t.galley.text().contains(snippet)
                    {
                        let r = t.galley.rect.translate(t.pos.to_vec2());
                        assert!(
                            shape.clip_rect.contains(r.center()),
                            "label '{snippet}' outside clip at {width}"
                        );
                        return Some((r, t.galley.elided));
                    }
                    None
                })
                .unwrap_or_else(|| panic!("missing '{snippet}' at {width}"))
        };
        let (title, clipped) = find("第1500章");
        assert!(clipped);
        let (author, elided) = find("小川    ·    样书");
        assert!(!elided && !author.intersects(title));
        assert!(!frame.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(t) if t.galley.text().contains("路上限"))
        }));
        let (count, _) = find("共 1500 章");
        let (size, _) = find("425万字");
        let (read, _) = find("试读");
        let (download, _) = find("下载");
        assert!(title.right() < count.left() && title.right() < size.left());
        assert!(count.right().max(size.right()) < read.left() && read.right() < download.left());
        assert!(!find("山海").0.intersects(title));
    }
}

#[test]
fn network_metadata_cannot_set_the_output_directory() {
    let hit = Hit {
        source_id: 5,
        latest: String::new(),
        total: 0,
        size: String::new(),
        checked: false,
        local: None,
        title: "..\\..\\a:b/../".into(),
        author: "*?<>:\"".into(),
        source: "".into(),
        url: "".into(),
    };
    let name = filename(&hit);
    assert_eq!(Path::new(&name).components().count(), 1);
    assert!(name.starts_with('《') && name.ends_with("》.txt") && !name.contains(':'));
}
#[test]
fn leaving_reading_does_not_interrupt_an_explicit_download() {
    let mut c = Catalog::default();
    let (send, receiver) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    c.task = Some(Task {
        op: Op::Download,
        receiver,
        stop: stop.clone(),
    });
    c.back();
    assert!(c.busy());
    send.send(Update::Progress(DownloadProgress {
        done: 2,
        total: 5,
        written: 1,
        failed: 0,
        bytes: 0,
        requests: 2,
        elapsed_ms: 1000,
        chapters_per_sec: 2.0,
    }))
    .unwrap();
    c.poll(&egui::Context::default());
    assert_eq!(c.progress, Some((2, 5)));
    assert_eq!(c.progress_text(), "已收 2 / 5 章   ·   2.0 章/秒");
    c.failed = 1;
    assert_eq!(
        c.progress_text(),
        "已收 1 / 5 章   ·   2.0 章/秒   ·   缺 1 章"
    );
    c.stop();
    assert!(stop.load(Ordering::Acquire) && !c.busy());
}

struct Screen {
    editor: Editor,
    p: Painter,
    pixels: Vec<u32>,
    ctx: egui::Context,
}
impl Screen {
    fn draw(&mut self, events: Vec<Event>) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1210., 830.),
            )),
            events,
            focused: true,
            ..Default::default()
        };
        let output = self.ctx.run(input, |c| self.editor.update_view(c));
        let meshes = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        self.p
            .paint(
                &mut self.pixels,
                [1210, 830],
                Color32::WHITE,
                output.pixels_per_point,
                &meshes,
                &output.textures_delta,
            )
            .unwrap();
    }
    fn click(&mut self, x: f32, y: f32) {
        let pos = egui::pos2(x, y);
        self.draw(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            self.draw(vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
        self.draw(vec![]);
    }
    fn complete(&mut self) {
        let at = Instant::now();
        while self.editor.catalog.busy() {
            assert!(at.elapsed() < Duration::from_secs(40));
            self.editor.poll_catalog();
            thread::sleep(Duration::from_millis(10));
        }
        self.draw(vec![Event::PointerGone]);
        self.draw(vec![]);
    }
    fn snapshot(&mut self, name: &str) {
        if let Some(dir) = std::env::var_os("CHAMELEON_CPU_REPORT") {
            let original = self
                .editor
                .catalog
                .folder
                .replace(PathBuf::from(r"D:\阅读\小说"));
            self.draw(vec![Event::PointerGone]);
            let img = image::RgbImage::from_fn(1210, 830, |x, y| {
                let [_, r, g, b] = self.pixels[y as usize * 1210 + x as usize].to_be_bytes();
                image::Rgb([r, g, b])
            });
            self.editor.catalog.folder = original;
            img.save(PathBuf::from(dir).join(format!("{name}.png")))
                .unwrap();
        }
    }
}

#[test]
#[ignore = "tools/sonovel_check.py supplies a private synthetic HTML catalogue"]
fn bundled_search_preview_and_import() {
    let work = PathBuf::from(std::env::var_os("CHAMELEON_SO_FIXTURE").unwrap());
    assert!(work.join("rules/main.json").is_file());
    let ctx = egui::Context::default();
    let mut editor = Editor::construct(
        ctx.clone(),
        0,
        None,
        Settings {
            shortcuts: Default::default(),
            theme: Theme::Light,
            ..Default::default()
        },
    )
    .unwrap();
    editor.wait_for_books_and_ocr();
    editor.catalog.fixture = Some(work.clone());
    editor.dialog = Dialog::Sources;
    editor.reader.seek(24);
    let old = (editor.book_key.clone(), editor.reader.offset);
    let mut s = Screen {
        editor,
        ctx,
        p: Painter::default(),
        pixels: vec![0; 1210 * 830],
    };
    s.draw(vec![]);
    s.draw(vec![]);
    s.snapshot("cpu-sources");
    s.draw(vec![Event::Text("渡口的灯".into())]);
    assert!(!s.editor.catalog.busy());
    assert_eq!(s.editor.catalog.input, "渡口的灯");
    s.click(956., 404.);
    assert_eq!(s.editor.catalog.op(), Some(Op::Search));
    s.complete();
    assert_eq!(
        s.editor.catalog.hits.len(),
        1,
        "{:?}",
        s.editor.catalog.error
    );
    let before = Instant::now();
    while s.editor.catalog.polling() {
        assert!(before.elapsed() < Duration::from_secs(20));
        s.editor.poll_catalog();
        thread::sleep(Duration::from_millis(10));
    }
    s.draw(vec![]);
    assert_eq!(s.editor.catalog.hits[0].total, 3);
    assert!(!s.editor.catalog.hits[0].size.is_empty());
    assert!(s.editor.catalog.hits[0].latest.contains("黎明"));
    s.snapshot("so-results");
    // The download button works without opening a preview. Redownloading
    // via the preview below must reuse the same file and shelf entry.
    s.click(1120., 227.);
    assert!(s.editor.catalog.preview.is_none() && s.editor.catalog.selected.is_none());
    s.complete();
    assert!(
        s.editor.catalog.error.is_none(),
        "{:?}",
        s.editor.catalog.error
    );
    assert_eq!(s.editor.config.shelf.len(), 1);
    assert_eq!(s.editor.catalog.written, 3);
    assert!(s.editor.catalog.bytes > 0);
    s.snapshot("so-list-saved");
    let baseline = s.editor.config.shelf.remove(0);
    s.editor.catalog.hits[0].local = None;
    s.editor.catalog.saved = None;
    s.click(600., 223.);
    assert_eq!(s.editor.catalog.op(), Some(Op::Preview));
    s.complete();
    assert!(
        s.editor
            .catalog
            .preview
            .as_ref()
            .is_some_and(|v| v.total == 3 && v.chapter == 0 && v.text.contains("细雨落下")),
        "{:?}",
        s.editor.catalog.error
    );
    s.snapshot("so-preview");
    s.click(1136., 748.);
    s.complete();
    assert!(
        s.editor
            .catalog
            .preview
            .as_ref()
            .unwrap()
            .text
            .contains("纸船")
    );
    s.click(1028., 748.);
    s.complete();
    assert_eq!(s.editor.catalog.preview.as_ref().unwrap().chapter, 0);
    let first = s.editor.catalog.hits[0].url.clone();
    s.editor.catalog.hits[0].url = first.replace("/book/1/", "/book/2/");
    s.click(1100., 69.);
    s.complete();
    assert!(
        s.editor.config.shelf.is_empty() && s.editor.catalog.pending.is_some(),
        "{:?}",
        s.editor.catalog.error
    );
    assert!(baseline.path.is_file());
    assert_eq!(
        std::fs::read_dir(work.join("downloads")).unwrap().count(),
        1
    );
    // Recreate the catalogue as if the program had been closed mid-repair.
    s.editor.catalog.shutdown();
    s.editor.catalog = Catalog {
        fixture: Some(work.clone()),
        ..Default::default()
    };
    s.draw(vec![]);
    s.draw(vec![]);
    let missing = &s.editor.catalog.pending.as_ref().unwrap().missing;
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].index, 1);
    let folder = work.join("自选目录");
    std::fs::create_dir(&folder).unwrap();
    s.editor.set_download_folder(Some(folder.clone())).unwrap();
    let saved_cfg = serde_json::to_vec(&s.editor.config).unwrap();
    let restored: Settings = serde_json::from_slice(&saved_cfg).unwrap();
    assert_eq!(restored.download_folder, Some(folder.clone()));
    s.draw(vec![]);
    s.snapshot("so-review");
    s.click(1108., 167.);
    assert_eq!(s.editor.catalog.repair_index, Some(1));
    s.click(1139., 118.);
    s.complete();
    assert_eq!(s.editor.catalog.hits.len(), 1);
    s.click(1116., 223.);
    s.complete();
    assert_eq!(
        s.editor.catalog.recommended,
        Some(1),
        "{:?}",
        s.editor.catalog.error
    );
    assert!(
        s.editor
            .catalog
            .preview
            .as_ref()
            .unwrap()
            .text
            .contains("纸船")
    );
    s.snapshot("so-patch");
    s.click(1109., 751.);
    s.complete();
    assert!(s.editor.catalog.pending.as_ref().unwrap().missing[0].filled);
    assert!(s.editor.config.shelf.is_empty());
    s.snapshot("so-ready");
    s.click(1109., 751.);
    s.complete();
    assert!(
        s.editor.catalog.pending.is_none(),
        "{:?}",
        s.editor.catalog.error
    );
    assert_eq!(s.editor.config.shelf.len(), 1);
    let restored = s.editor.config.shelf.remove(0);
    assert_eq!(
        std::fs::read(&restored.path).unwrap(),
        std::fs::read(&baseline.path).unwrap()
    );
    assert!(restored.path.starts_with(&folder));
    // A different failed edition is also allowed to merge with a blank.
    s.editor.catalog.input = "渡口".into();
    s.editor.catalog.submit(Op::Search, 0, &s.ctx);
    s.complete();
    s.editor.catalog.hits[0].url = first.replace("/book/1/", "/book/4/");
    s.click(1120., 227.);
    s.complete();
    assert!(s.editor.catalog.pending.is_some());
    s.click(1109., 751.);
    s.complete();
    assert!(s.editor.catalog.pending.is_none());
    let empty = s.editor.config.shelf.remove(0);
    assert_ne!(empty.path, restored.path);
    let data = std::fs::read_to_string(&empty.path).unwrap();
    assert!(data.contains("第2章 晚风\n\n\n\n第3章") && !data.contains("纸船转了"));
    s.editor.set_download_folder(None).unwrap();
    s.editor.catalog.input = "渡口".into();
    s.editor.catalog.submit(Op::Search, 0, &s.ctx);
    s.complete();
    s.click(600., 223.);
    s.complete();
    s.click(1100., 69.);
    assert_eq!(s.editor.catalog.op(), Some(Op::Download));
    s.click(1100., 69.);
    assert!(!s.editor.catalog.busy() && s.editor.config.shelf.is_empty());
    s.click(1100., 69.);
    s.editor.dialog = Dialog::None;
    s.editor.home = true;
    s.complete();
    assert!(s.editor.dialog == Dialog::None && s.editor.home);
    assert_eq!((s.editor.book_key.clone(), s.editor.reader.offset), old);
    assert_eq!(
        s.editor.config.shelf.len(),
        1,
        "{:?}",
        s.editor.catalog.error
    );
    let saved = s.editor.config.shelf[0].clone();
    assert!(saved.path.starts_with(work.join("downloads")));
    assert_eq!(saved.path, baseline.path);
    let text = std::fs::read_to_string(&saved.path).unwrap();
    assert_eq!(text.matches("✨").count(), 3);
    assert!(text.contains("旧码头") && text.contains("细雨落下"));
    let key = saved.key;
    s.editor.dialog = Dialog::Sources;
    s.draw(vec![]);
    s.snapshot("so-saved");
    s.click(1100., 69.);
    s.editor.wait_for_books_and_ocr();
    assert!(s.editor.dialog == Dialog::Library);
    assert_eq!(s.editor.book_key.as_deref(), Some(key.as_str()));
    assert_eq!(s.editor.chapters.len(), 3);
    assert_eq!(s.editor.config.shelf.len(), 1);
    let mut batch = s.editor.config.shelf[0].clone();
    for i in 0..33 {
        batch.key = format!("test-book-{i}");
        batch.path = work.join(format!("book-{i}.txt"));
        s.editor.config.shelf.push(batch.clone());
    }
    s.editor.open_path(saved.path.clone());
    s.editor.wait_for_books_and_ocr();
    assert_eq!(s.editor.config.shelf.len(), 34);
    s.editor.catalog.shutdown();
    assert!(
        std::fs::read_dir(work.join("jobs"))
            .unwrap()
            .next()
            .is_none()
    );
}

#[test]
fn chapter_matching_uses_title_or_number_but_never_an_unverified_index() {
    let toc = vec![
        "序言".into(),
        "第1章 雨".into(),
        "第二章 旧桥".into(),
        "第3章 渡口".into(),
    ];
    assert_eq!(recommend("第2章 旧桥", &toc), Some(2));
    assert_eq!(recommend("第三章 渡口", &toc), Some(3));
    assert_eq!(recommend("第十章：雨", &toc), Some(1));
    assert!(recommend("第5章 陌生小路", &toc).is_none());
}
