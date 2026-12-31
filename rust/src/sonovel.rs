//! So Novel jobs are independent of the active reader and OCR lifecycle.
use super::{Book, Editor, books};
use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender, TryRecvError},
    },
    thread,
};
#[path = "book_merge.rs"]
pub(crate) mod book_merge;
use book_merge::Pending;
#[path = "so_process.rs"]
mod process;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Hit {
    pub source_id: u32,
    #[serde(default)]
    pub capacity: usize,
    pub title: String,
    #[serde(default)]
    pub author: String,
    pub source: String,
    pub url: String,
    #[serde(default)]
    pub size: String,
    #[serde(default)]
    pub total: usize,
    #[serde(default)]
    pub latest: String,
    #[serde(skip)]
    pub checked: bool,
    #[serde(skip)]
    pub local: Option<PathBuf>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Listing {
    source_id: u32,
    url: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Info {
    source_id: u32,
    url: String,
    #[serde(default)]
    total: usize,
    #[serde(default)]
    size: String,
    #[serde(default)]
    latest: String,
}
#[derive(Debug, Deserialize)]
pub(crate) struct Preview {
    pub title: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub intro: String,
    pub total: usize,
    pub chapter: usize,
    pub heading: String,
    #[serde(default)]
    pub latest: String,
    #[serde(default)]
    pub size: String,
    pub text: String,
}
impl Hit {
    fn needs_details(&self) -> bool {
        !self.checked && (self.size.is_empty() || self.total == 0 || self.latest.trim().is_empty())
    }

    fn update_latest(&mut self, title: &str) {
        let title = title.trim();
        if !title.is_empty() && self.latest != title {
            self.latest = title.to_owned();
        }
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DownloadProgress {
    done: usize,
    total: usize,
    written: usize,
    failed: usize,
    bytes: u64,
    workers: usize,
    requests: usize,
    elapsed_ms: u64,
    chapters_per_sec: f64,
}
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Packet {
    Book(Hit),
    Preview(Preview),
    Metadata(Info),
    Progress(DownloadProgress),
    Toc {
        start: usize,
        total: usize,
        titles: Vec<String>,
    },
    Done,
    Error {
        message: String,
    },
}
#[derive(Serialize, PartialEq, Eq, Clone, Copy, Debug)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Op {
    Search,
    Metadata,
    Toc,
    Saving,
    Preview,
    Download,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    op: Op,
    term: String,
    source_id: u32,
    url: String,
    chapter: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    items: Vec<Listing>,
    #[serde(skip)]
    filename: String,
    #[serde(skip)]
    destination: Option<Delivery>,
}
struct Delivery {
    folder: PathBuf,
    title: String,
    author: String,
}
enum Update {
    Item(Hit),
    Progress(DownloadProgress),
    Info(Info),
    Complete(Result<Finished>),
}
enum Finished {
    Results,
    ServerError(String),
    Page(Preview),
    Download(Book),
    Toc(Vec<String>),
    Review(Pending),
    Merged(Book),
    Discarded,
}

struct Task {
    op: Op,
    receiver: Receiver<Update>,
    stop: Arc<AtomicBool>,
}
impl Drop for Task {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
#[derive(Default)]
pub(crate) struct Catalog {
    pub input: String,
    pub hits: Vec<Hit>,
    pub selected: Option<usize>,
    pub preview: Option<Preview>,
    pub progress: Option<(usize, usize)>,
    pub error: Option<String>,
    pub saved: Option<Book>,
    pub submitted: bool,
    pub reset_scroll: bool,
    pub reset_list: bool,
    pub downloading: Option<usize>,
    pub bytes: u64,
    pub workers: usize,
    pub failed: usize,
    pub written: usize,
    pub speed: f64,
    pub requests: usize,
    pub elapsed_ms: u64,
    pub pending: Option<Pending>,
    pub repair_index: Option<usize>,
    pub recommended: Option<usize>,
    pub toc: Vec<String>,
    pub folder: Option<PathBuf>,
    pub restored: bool,
    pub focus_query: bool,
    pub merged_path: Option<PathBuf>,
    pub pending_unseen: bool,
    task: Option<Task>,
    metadata: Option<Task>,
    commands: Option<process::Queue>,
    lookups: Option<process::Queue>,
    engine: Option<process::Engine>,
    #[cfg(test)]
    fixture: Option<PathBuf>,
}
impl Catalog {
    pub fn configured(folder: Option<PathBuf>) -> Self {
        Self {
            folder,
            ..Default::default()
        }
    }
    pub fn progress_text(&self) -> String {
        let Some((n, total)) = self.progress else {
            return "正在读取目录…".into();
        };
        let gaps = if self.failed == 0 {
            String::new()
        } else {
            format!("   ·   缺 {} 章", self.failed)
        };
        format!(
            "已收 {} / {total} 章   ·   {:.1} 章/秒   ·   {} 路上限{gaps}",
            n - self.failed,
            self.speed,
            self.workers
        )
    }
    pub fn progress_tip(&self) -> String {
        format!(
            "已顺序写入 {} 章，共 {} 次页面请求，耗时 {:.1} 秒，已接收约 {:.2} MiB",
            self.written,
            self.requests,
            self.elapsed_ms as f64 / 1000.,
            self.bytes as f64 / 1048576.
        )
    }
    pub fn reset_repair(&mut self) {
        if self.merging() {
            return;
        }
        self.back();
        self.repair_index = None;
        self.toc.clear();
        self.recommended = None;
    }
    pub fn finish_review(&mut self) {
        self.reset_repair();
        self.pending = None;
        self.pending_unseen = false;
        self.hits.clear();
        self.input.clear();
        self.submitted = false;
    }
    pub fn find_replacement(&mut self, index: usize) {
        self.reset_repair();
        let Some(book) = &self.pending else {
            return;
        };
        self.repair_index = Some(index);
        self.input.clone_from(&book.title);
        self.hits.clear();
        self.submitted = false;
        self.focus_query = true;
    }
    pub fn lookup_chapter(&mut self, n: usize, ctx: &egui::Context) {
        if !self.merging() && n < self.toc.len() {
            self.submit(Op::Preview, n, ctx);
        }
    }
    pub fn fill(&mut self, ctx: &egui::Context) {
        let (Some(index), Some(page)) = (self.repair_index, self.preview.as_ref()) else {
            return;
        };
        if page.chapter >= self.toc.len() || page.text.trim().is_empty() {
            return;
        }
        let body = page.text.clone();
        self.apply(ctx, move |mut draft, _| {
            draft.replace(index, &body)?;
            Ok(Finished::Review(draft))
        });
    }
    pub fn merge(&mut self, ctx: &egui::Context) {
        self.apply(ctx, |draft, dest| Ok(Finished::Merged(draft.merge(&dest)?)));
    }
    pub fn discard(&mut self, ctx: &egui::Context) {
        self.apply(ctx, |draft, _| {
            draft.discard()?;
            Ok(Finished::Discarded)
        });
    }
    fn apply(
        &mut self,
        ctx: &egui::Context,
        action: impl FnOnce(Pending, PathBuf) -> Result<Finished> + Send + 'static,
    ) {
        if self.busy() {
            return;
        }
        let Some(draft) = self.pending.clone() else {
            return;
        };
        let dest = self.destination();
        let (tx, receiver) = mpsc::channel();
        let wake = ctx.clone();
        self.error = None;
        match thread::Builder::new()
            .name("book-save".into())
            .spawn(move || {
                let _ = tx.send(Update::Complete(action(draft, dest)));
                wake.request_repaint();
            }) {
            Ok(_) => {
                self.task = Some(Task {
                    op: Op::Saving,
                    receiver,
                    stop: Arc::new(AtomicBool::new(false)),
                })
            }
            Err(_) => self.error = Some("无法启动文件保存任务".into()),
        }
    }
    pub fn merging(&self) -> bool {
        self.op() == Some(Op::Saving)
    }
    fn data(&self) -> PathBuf {
        #[cfg(test)]
        if let Some(work) = &self.fixture {
            return work.clone();
        }
        super::config_path().with_file_name("books")
    }
    pub fn destination(&self) -> PathBuf {
        self.folder
            .clone()
            .unwrap_or_else(|| self.data().join("downloads"))
    }
    pub fn restore_once(&mut self) {
        if self.restored {
            return;
        }
        self.restored = true;
        match book_merge::restore(&self.data()) {
            Ok(v) => self.pending = v,
            Err(e) => self.error = Some(e.to_string()),
        }
    }
    pub fn metadata_pending(&self) -> bool {
        self.metadata.is_some()
    }
    pub fn busy(&self) -> bool {
        self.task.is_some()
    }
    pub fn op(&self) -> Option<Op> {
        self.task.as_ref().map(|t| t.op)
    }
    pub fn stop(&mut self) {
        self.task = None;
        self.progress = None;
        self.downloading = None;
    }
    pub fn polling(&self) -> bool {
        self.busy() || self.metadata.is_some()
    }
    pub fn shutdown(&mut self) {
        self.stop();
        self.metadata = None;
        self.commands = None;
        self.lookups = None;
        self.engine = None;
    }
    fn enqueue(&mut self, req: Request, ctx: &egui::Context) -> Result<Task> {
        let engine = self.engine.get_or_insert_with(|| {
            #[cfg(test)]
            let engine = process::Engine {
                fixture: self.fixture.clone(),
                ..process::Engine::installed()
            };
            #[cfg(not(test))]
            let engine = process::Engine::installed();
            engine
        });
        let secondary = req.op == Op::Metadata;
        let lane = if secondary {
            &mut self.lookups
        } else {
            &mut self.commands
        };
        if lane.is_none() {
            *lane = Some(process::Queue::start(
                engine.clone(),
                if secondary { 12 } else { 45 },
            )?);
        }
        lane.as_ref().unwrap().task(req, ctx)
    }
    pub fn details(&mut self, visible: std::ops::Range<usize>, ctx: &egui::Context) {
        if self.metadata.is_some() || self.op() == Some(Op::Download) {
            return;
        }
        let items: Vec<_> = self.hits[visible]
            .iter_mut()
            .filter(|h| h.needs_details())
            .take(10)
            .map(|h| {
                h.checked = true;
                Listing {
                    source_id: h.source_id,
                    url: h.url.clone(),
                }
            })
            .collect();
        if !items.is_empty() {
            let req = Request {
                op: Op::Metadata,
                source_id: 0,
                term: String::new(),
                url: String::new(),
                chapter: 0,
                filename: String::new(),
                destination: None,
                items,
            };
            self.metadata = self.enqueue(req, ctx).ok();
        }
    }
    fn poll_details(&mut self) {
        while let Some(job) = &self.metadata {
            match job.receiver.try_recv() {
                Ok(Update::Info(info)) => {
                    if let Some(h) = self
                        .hits
                        .iter_mut()
                        .find(|x| x.source_id == info.source_id && x.url == info.url)
                    {
                        if info.total > 0 {
                            h.total = info.total;
                        }
                        if !info.size.is_empty() {
                            h.size = info.size;
                        }
                        h.update_latest(&info.latest);
                    }
                }
                Err(TryRecvError::Empty) => break,
                _ => {
                    self.metadata = None;
                    break;
                }
            }
        }
    }
    pub fn back(&mut self) {
        if self.op() == Some(Op::Download) {
            return;
        }
        self.stop();
        self.selected = None;
        self.preview = None;
        self.saved = None;
        self.error = None;
    }
    pub fn submit(&mut self, op: Op, chapter: usize, ctx: &egui::Context) {
        if self.merging()
            || (op == Op::Download && self.pending.is_some())
            || self.op() == Some(Op::Download)
        {
            return;
        }
        let req = if op == Op::Search {
            let term = self.input.trim().to_string();
            if term.is_empty() || term.chars().count() > 120 {
                return;
            }
            self.back();
            self.hits.clear();
            self.metadata = None;
            self.merged_path = None;
            self.submitted = true;
            self.reset_list = true;
            Request {
                op,
                term,
                source_id: 0,
                url: String::new(),
                chapter: 0,
                filename: String::new(),
                destination: None,
                items: vec![],
            }
        } else {
            let Some(item) = self
                .selected
                .or(self.downloading)
                .and_then(|i| self.hits.get(i))
            else {
                return;
            };
            Request {
                op,
                term: String::new(),
                source_id: item.source_id,
                url: item.url.clone(),
                chapter,
                filename: filename(item),
                destination: (op == Op::Download).then(|| Delivery {
                    folder: self.destination(),
                    title: item.title.clone(),
                    author: item.author.clone(),
                }),
                items: vec![],
            }
        };
        let which = self.selected.or(self.downloading);
        self.stop();
        self.error = None;
        if op == Op::Preview && self.repair_index.is_some() {
            self.preview = None;
        }
        if op == Op::Toc {
            self.toc.clear();
            self.preview = None;
            self.recommended = None;
        }
        if op == Op::Download {
            self.written = 0;
            self.failed = 0;
            self.speed = 0.;
            self.requests = 0;
            self.elapsed_ms = 0;
            self.merged_path = None;
            self.downloading = which;
            self.saved = None;
            self.bytes = 0;
            self.workers = 0;
        }
        match self.enqueue(req, ctx) {
            Ok(task) => self.task = Some(task),
            Err(_) => {
                self.downloading = None;
                self.error = Some("无法启动书源任务".into());
            }
        }
    }
    fn poll(&mut self, ctx: &egui::Context) -> Option<Book> {
        self.poll_details();
        while let Some(job) = &self.task {
            match job.receiver.try_recv() {
                Ok(Update::Item(entry)) => {
                    if self.hits.len() < 300 && !self.hits.iter().any(|e| e.url == entry.url) {
                        self.hits.push(entry);
                    }
                }
                Ok(Update::Progress(info)) => {
                    let DownloadProgress {
                        done: n,
                        total,
                        bytes,
                        workers,
                        ..
                    } = info;
                    self.written = info.written;
                    self.failed = info.failed;
                    self.speed = info.chapters_per_sec;
                    self.requests = info.requests;
                    self.elapsed_ms = info.elapsed_ms;
                    self.progress = Some((n, total));
                    self.bytes = bytes;
                    self.workers = workers;
                    if let Some(hit) = self.downloading.and_then(|i| self.hits.get_mut(i)) {
                        hit.total = total;
                    }
                }
                Ok(Update::Info(_)) => unreachable!(),
                Ok(Update::Complete(result)) => {
                    let index = self.downloading;
                    self.stop();
                    match result {
                        Ok(Finished::Results) => {}
                        Ok(Finished::Review(book)) => {
                            self.reset_repair();
                            self.pending = Some(book);
                            self.pending_unseen = true;
                        }
                        Ok(Finished::Toc(chapters)) => {
                            self.toc = chapters;
                            if let Some(idx) = self.repair_index
                                && let Some(gap) = self
                                    .pending
                                    .as_ref()
                                    .and_then(|b| b.missing.iter().find(|m| m.index == idx))
                            {
                                self.recommended = recommend(&gap.heading, &self.toc);
                                if let Some(n) = self.recommended {
                                    self.submit(Op::Preview, n, ctx);
                                }
                            }
                        }
                        Ok(Finished::Discarded) => {
                            self.finish_review();
                        }
                        Ok(Finished::Merged(book)) => return Some(book),
                        Ok(Finished::ServerError(reason)) => self.error = Some(reason),
                        Ok(Finished::Page(page)) => {
                            if let Some(h) = self.selected.and_then(|i| self.hits.get_mut(i)) {
                                h.total = page.total;
                                if page.latest.trim().is_empty()
                                    && page.total > 0
                                    && page.chapter == page.total - 1
                                {
                                    h.update_latest(&page.heading);
                                } else {
                                    h.update_latest(&page.latest);
                                }
                                if !page.size.is_empty() {
                                    h.size.clone_from(&page.size);
                                }
                            }
                            self.preview = Some(page);
                            self.reset_scroll = true;
                        }
                        Ok(Finished::Download(book)) => {
                            if let Some(h) = index.and_then(|i| self.hits.get_mut(i)) {
                                h.local = Some(book.path.clone());
                                if let Ok(file) = book.path.metadata() {
                                    h.size = format!("{} KiB", (file.len().div_ceil(1024)).max(1));
                                }
                            }
                            return Some(book);
                        }
                        Err(e) => self.error = Some(e.to_string()),
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.error = Some("任务意外中断，请重试".into());
                    self.stop();
                }
            }
        }
        None
    }
}
impl Editor {
    pub(crate) fn set_download_folder(&mut self, folder: Option<PathBuf>) -> Result<()> {
        if let Some(path) = &folder {
            ensure!(path.is_absolute() && path.is_dir(), "请选择可用的下载目录");
        }
        let previous = std::mem::replace(&mut self.config.download_folder, folder.clone());
        if let Err(e) = self.config.write() {
            self.config.download_folder = previous;
            return Err(e);
        }
        self.catalog.folder = folder;
        Ok(())
    }
    pub(super) fn poll_catalog(&mut self) {
        let Some(book) = self.catalog.poll(&self.ctx) else {
            return;
        };
        // A completed download never replaces the open book or moves its cursor.
        let previous = self.config.shelf.clone();
        self.config
            .shelf
            .retain(|old| old.key != book.key && old.path != book.path);
        self.config.shelf.insert(0, book.clone());
        if self.config.write().is_err() {
            self.config.shelf = previous;
            self.catalog.error = Some("文件已下载，保存书架失败，请检查本机存储".into());
        } else {
            if let Some(pending) = self.catalog.pending.as_ref() {
                if let Err(e) = pending.discard() {
                    self.catalog.error = Some(e.to_string());
                    return;
                }
                self.catalog.finish_review();
                self.catalog.merged_path = Some(book.path.clone());
            }
            self.catalog.saved = Some(book);
        }
    }
}

fn part_name(name: &str) -> (Option<u32>, String) {
    let compact: String = name.trim().chars().filter(|c| !c.is_whitespace()).collect();
    let raw = compact.strip_prefix('第').unwrap_or(&compact);
    let number_len = raw
        .chars()
        .take_while(|c| c.is_ascii_digit() || "〇零一二三四五六七八九十百千两".contains(*c))
        .map(char::len_utf8)
        .sum::<usize>();
    let (digits, tail) = raw.split_at(number_len);
    let mut num = digits.parse::<u32>().ok();
    if num.is_none() && !digits.is_empty() {
        let (mut value, mut d) = (0u32, 0u32);
        for c in digits.chars() {
            let scale = match c {
                '十' => 10,
                '百' => 100,
                '千' => 1000,
                _ => 0,
            };
            if scale > 0 {
                value = value.saturating_add(scale * d.max(1));
                d = 0;
            } else {
                d = d
                    .saturating_mul(10)
                    .saturating_add(match c {
                        '两' => 2,
                        _ => "零一二三四五六七八九".find(c).unwrap_or(0) as u32 / 3,
                    })
                    .min(99999);
            }
        }
        num = value.checked_add(d);
    }
    let title = if num.is_some() {
        tail.trim_start_matches(['章', '话', '回', '节', '卷'])
    } else {
        &compact
    };
    (
        num,
        title
            .chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect(),
    )
}
// A recommendation is only a preview. Even an exact match requires confirmation.
fn recommend(original: &str, toc: &[String]) -> Option<usize> {
    let (id, name) = part_name(original);
    let mut same_title = None;
    let mut same_id = None;
    let mut duplicate_title = false;
    let mut duplicate_id = false;
    for (i, entry) in toc.iter().enumerate() {
        let (num, title) = part_name(entry);
        let named = !name.is_empty() && title == name;
        let numbered = id.is_some() && id == num;
        if named && numbered {
            return Some(i);
        }
        if named && same_title.replace(i).is_some() {
            duplicate_title = true;
        }
        if numbered && same_id.replace(i).is_some() {
            duplicate_id = true;
        }
    }
    same_title
        .filter(|_| !duplicate_title)
        .or_else(|| same_id.filter(|_| !duplicate_id))
}
fn filename(item: &Hit) -> String {
    let text = if item.author.trim().is_empty() {
        item.title.clone()
    } else {
        format!("{} - {}", item.title, item.author)
    };
    let safe: String = text
        .chars()
        .filter(|c| !c.is_control() && !r#"\/:*?"<>|"#.contains(*c))
        .take(62)
        .collect();
    let name = safe.trim_matches([' ', '.']);
    format!("《{}》.txt", if name.is_empty() { "未命名" } else { name })
}

#[cfg(test)]
#[path = "sonovel_checks.rs"]
mod checks;
