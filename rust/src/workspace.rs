use super::*;
use chameleon::{desktop::Placement, locator::LayoutMemory};
#[path = "scene_preview.rs"]
mod scene_preview;
pub(crate) use scene_preview::Preview;

pub const SAMPLE: &str = "builtin-journey";
#[derive(Deserialize)]
pub struct Classic {
    pub key: String,
    pub name: String,
    pub author: String,
    pub chapters: usize,
    pub chars: usize,
    file: String,
}

pub static CLASSICS: std::sync::LazyLock<Vec<Classic>> = std::sync::LazyLock::new(|| {
    serde_json::from_str(include_str!("../assets/books/catalog.json")).expect("embedded catalog")
});

pub fn classic(key: &str) -> Option<&'static Classic> {
    CLASSICS.iter().find(|b| b.key == key)
}
impl Classic {
    // Only inflate the active book. Unopened titles contribute metadata,
    // never a permanent UTF-32 copy of their text.
    pub(crate) fn load(&self, paragraphs: bool) -> Result<(Reader, Vec<(usize, String)>)> {
        use std::io::{Cursor, Read};
        let bytes = include_bytes!("../assets/books/classics.zip");
        let mut z = zip::ZipArchive::new(Cursor::new(bytes.as_slice()))?;
        let mut item = z.by_name(&self.file)?;
        let mut text = String::with_capacity(item.size() as usize);
        item.read_to_string(&mut text)?;
        let reader = Reader {
            text: text.chars().collect(),
            paragraphs,
            ..Default::default()
        };
        ensure!(reader.text.len() == self.chars, "内置书籍数据不完整");
        let mut offset = 0;
        let mut chapters = Vec::with_capacity(self.chapters);
        for line in text.split('\n') {
            if line.starts_with('第')
                && line
                    .split_once("回　")
                    .is_some_and(|(a, _)| a.chars().count() <= 9)
            {
                chapters.push((offset, line.to_string()))
            }
            offset += line.chars().count() + 1;
        }
        ensure!(chapters.len() == self.chapters, "内置目录与书籍不符");
        Ok((reader, chapters))
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Book {
    pub key: String,
    pub title: String,
    pub path: PathBuf,
    pub len: usize,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Scene {
    pub name: String,
    pub place: Placement,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plain: Option<chameleon::plain::Style>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub regions: Vec<Rect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_id: Option<u64>,
    pub rows: Vec<(Rect, Tuning)>,
    #[serde(default)]
    pub holes: Vec<Rect>,
    #[serde(default)]
    pub icon_groups: Vec<Vec<Rect>>,
    pub uses: u32,
    #[serde(default)]
    pub auto_mount: bool,
    /// This contains no screenshot text, title or original pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structure: Option<LayoutMemory>,
    #[serde(default)]
    pub automatic_rows: Vec<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<Step>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus_row: Option<usize>,
}
impl Scene {
    // No OCR text, pasted content, screenshots, window title or book data
    // belongs to a reusable template. A fixed literal becomes a retained row.
    pub fn save(name: &str, target: Target, doc: &Document) -> Result<Self> {
        ensure!(!doc.lines.is_empty(), "请先框选含有文字的区域");
        let place = Placement::from_capture(target.owner, target.rect)?;
        let rows = doc
            .lines
            .iter()
            .map(|line| {
                let mut t = line.tune.clone();
                if t.literal.take().is_some() {
                    t.enabled = false;
                }
                (line.ink, t)
            })
            .collect();
        Ok(Self {
            name: name.trim().to_owned(),
            place,
            preview_id: None,
            plain: None,
            regions: vec![],
            rows,
            structure: target
                .owner
                .map(|a| LayoutMemory::from_document(doc, a.dpi())),
            automatic_rows: doc
                .lines
                .iter()
                .map(|l| {
                    !l.manual
                        && l.tune.literal.is_none()
                        && l.tune.enabled == l.review.reason.is_none()
                })
                .collect(),
            holes: doc.holes.clone(),
            icon_groups: doc.icon_groups.clone(),
            uses: 0,
            auto_mount: false,
            step: None,
            focus_row: None,
        })
    }
    pub fn fitted_regions(&self, bounds: Rect) -> Vec<Rect> {
        let sx = bounds.w as f64 / self.place.area.w.max(1) as f64;
        let sy = bounds.h as f64 / self.place.area.h.max(1) as f64;
        self.regions
            .iter()
            .map(|r| {
                let x = (r.x as f64 * sx).round() as i32;
                let y = (r.y as f64 * sy).round() as i32;
                Rect::new(
                    x,
                    y,
                    (r.right() as f64 * sx).round() as i32 - x,
                    (r.bottom() as f64 * sy).round() as i32 - y,
                )
                .intersect(bounds)
            })
            .collect()
    }
    fn remember_reading(&mut self, editor: &Editor) {
        self.plain = editor.plain_active.then(|| editor.config.plain.clone());
        self.regions = editor.view.committed_regions().to_vec();
        if self.plain.is_some() {
            self.structure = None;
            self.auto_mount = false;
        }
        let step = editor.config.reading.step;
        self.step = Some(step);
        self.focus_row = if step == Step::Single {
            editor.config.reading.active_row(&editor.doc, editor.index)
        } else {
            Some(editor.index)
        }
    }
    pub(super) fn preview(
        &mut self,
        doc: &Document,
        book: &Reader,
        focus: usize,
        options: Reading,
        owner: Option<Anchor>,
    ) {
        let page = options.page(book, doc, focus);
        self.preview_id = Preview::capture(doc, &page, options.quality, owner).save();
    }
    pub fn apply(&self, doc: &mut Document) -> (usize, Option<usize>) {
        let mut focus = None;
        let w = doc.source.width() as f64 / self.place.area.w.max(1) as f64;
        let h = doc.source.height() as f64 / self.place.area.h.max(1) as f64;
        let bounds = Rect::image(&doc.source);
        doc.holes = self
            .holes
            .iter()
            .map(|r| {
                Rect::new(
                    (r.x as f64 * w).round() as i32,
                    (r.y as f64 * h).round() as i32,
                    (r.w as f64 * w).round() as i32,
                    (r.h as f64 * h).round() as i32,
                )
                .intersect(bounds)
            })
            .filter(|b| b.area() > 0)
            .collect();
        doc.restore_icon_groups(&self.icon_groups, w, h);
        let mut links = vec![];
        for (i, (ink, _)) in self.rows.iter().enumerate() {
            let r = Rect::new(
                (ink.x as f64 * w).round() as _,
                (ink.y as f64 * h).round() as _,
                (ink.w as f64 * w).round() as _,
                (ink.h as f64 * h).round() as _,
            );
            for (j, l) in doc.lines.iter().enumerate() {
                let hit = r.intersect(l.ink);
                if hit.h * 2 < r.h.max(l.ink.h) || hit.w * 2 < r.w.min(l.ink.w) {
                    continue;
                }
                let aligned =
                    (r.x - l.ink.x).abs().min((r.right() - l.ink.right()).abs()) <= 8.max(l.ink.h);
                let iou = hit.area() as f64 / (r.area() + l.ink.area() - hit.area()).max(1) as f64;
                if aligned || iou > 0.62 {
                    links.push((iou, i, j))
                }
            }
        }
        links.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
        let mut used = vec![false; self.rows.len()];
        let mut assigned = vec![false; doc.lines.len()];
        for (_, i, j) in links {
            if used[i] || assigned[j] {
                continue;
            }
            let l = &mut doc.lines[j];
            let mut t = self.rows[i].1.clone();
            if self.automatic_rows.get(i).copied().unwrap_or(false) {
                t.enabled = l.tune.enabled;
            } else {
                t.enabled &= l.tune.enabled;
            }
            t.width = (w * t.width as f64).round().clamp(0., l.zone.w as f64) as i32;
            t.dx = (w * t.dx as f64).round() as i32;
            t.dy = (h * t.dy as f64).round() as i32;
            t.size *= h;
            if let Some(latin) = &mut t.latin {
                latin.size = (latin.size * h).clamp(4., 240.);
            }
            t.tracking *= w;
            let n = l.fit.positions.len().max(t.limit);
            t.segments.retain(|s| s.end <= n);
            t.styles.retain(|s| s.end <= n);
            for style in &mut t.styles {
                if let Some(size) = &mut style.size {
                    *size = (*size * h).clamp(4., 240.)
                }
            }
            t.cuts.retain(|&x| x <= n);
            l.tune = t;
            used[i] = true;
            assigned[j] = true;
            if self.focus_row == Some(i) {
                focus = Some(j)
            }
        }
        if self.auto_mount {
            for (used, l) in assigned.iter().zip(&mut doc.lines) {
                if !used {
                    l.tune.enabled = false;
                }
            }
        }
        (assigned.iter().filter(|&&matched| matched).count(), focus)
    }
}

fn chapter_title(name: &str) -> Option<&str> {
    let raw = name.trim();
    let heading = raw.trim_start_matches('#');
    let level = raw.len() - heading.len();
    let markdown = (1..=6).contains(&level) && heading.starts_with(char::is_whitespace);
    let title = heading.trim();
    if title.is_empty() {
        return None;
    }
    if markdown {
        let tail = title.trim_end_matches('#');
        return Some(if tail.ends_with(char::is_whitespace) {
            tail.trim_end()
        } else {
            title
        });
    }
    // Require a number between 第 and the unit. An ordinary sentence
    // such as “第二天他回家了” has no heading despite the later 回.
    let ordinal = |c: char| {
        c.is_ascii_digit()
            || ('０'..='９').contains(&c)
            || "零〇一二三四五六七八九十百千万两壹贰叁肆伍陆柒捌玖拾佰仟萬兩廿卅上中下".contains(c)
    };
    if let Some(after) = title.strip_prefix('第') {
        let mut digit = false;
        for c in after.chars().take(16) {
            if c.is_whitespace() {
                continue;
            }
            if digit && "章回卷节部话篇集幕節話".contains(c) {
                return Some(title);
            }
            if !ordinal(c) {
                break;
            }
            digit = true
        }
    }
    let english = title.to_ascii_lowercase();
    let first = english
        .split([' ', '\t', '\u{3000}', ':', '：', '—'])
        .next()
        .unwrap_or("");
    let named = matches!(
        first,
        "prologue"
            | "epilogue"
            | "foreword"
            | "preface"
            | "序章"
            | "序言"
            | "前言"
            | "引子"
            | "楔子"
            | "终章"
            | "后记"
            | "尾声"
            | "番外"
            | "終章"
            | "後記"
            | "尾聲"
    );
    let numbered = matches!(first, "chapter" | "part" | "book" | "volume" | "ch.")
        && english[first.len()..]
            .trim()
            .starts_with(|c: char| ordinal(c) || "ivxlcdm".contains(c));
    let volume = title
        .strip_prefix('卷')
        .is_some_and(|s| s.trim_start().starts_with(ordinal));
    (named || numbered || volume || title.starts_with("番外") || english.starts_with("chapter "))
        .then_some(title)
}

pub fn chapters(text: &[char]) -> Vec<(usize, String)> {
    let mut chapters = vec![];
    let mut pos = 0;
    let mut fenced = None;
    for line in text.split(|&c| c == '\n') {
        let leading = line
            .iter()
            .position(|c| !c.is_whitespace())
            .unwrap_or(line.len());
        let content = &line[leading..];
        if let [c @ ('`' | '~'), b, d, ..] = content
            && c == b
            && b == d
        {
            if fenced == Some(*c) {
                fenced = None
            } else if fenced.is_none() {
                fenced = Some(*c)
            }
        } else if fenced.is_none() && !content.is_empty() && line.len() <= 90 {
            let name = line.iter().collect::<String>();
            if let Some(title) = chapter_title(&name) {
                chapters.push((pos, title.to_owned()));
            }
        }
        pos += line.len() + 1;
    }
    chapters
}

// A Windows reader can briefly hold the old file without FILE_SHARE_DELETE.
// Retry just the rename so readers always see one complete JSON document.
pub(super) fn replace_json(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let staging = path.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&staging, data)?;
    for delay in [1, 3, 7, 12] {
        match std::fs::rename(&staging, path) {
            Err(e) if matches!(e.raw_os_error(), Some(5 | 32 | 33)) => {
                thread::sleep(Duration::from_millis(delay))
            }
            result => return result,
        }
    }
    std::fs::rename(staging, path)
}

pub(super) fn write_progress(key: &str, offset: usize) {
    if !cfg!(test) {
        let path = config_path().with_file_name("progress.json");
        let data = serde_json::json!({"key":key,"offset":offset}).to_string();
        let _ = replace_json(&path, data.as_bytes());
    }
}
pub(crate) fn app_label(process: &str) -> &str {
    let base = process
        .rsplit_once('.')
        .filter(|(_, ext)| ext.eq_ignore_ascii_case("exe"))
        .map_or(process, |(stem, _)| stem);
    match base.to_ascii_lowercase().as_str() {
        "chrome" => "Chrome",
        "msedge" => "Edge",
        "firefox" => "Firefox",
        "winword" => "Word",
        "excel" => "Excel",
        "powerpnt" => "PowerPoint",
        "wechat" | "weixin" => "微信",
        "wxwork" => "企业微信",
        "lark" | "feishu" => "飞书",
        "dingtalk" => "钉钉",
        "bilibili" => "B站",
        "code" => "VS Code",
        "powershell" | "windowsterminal" => "终端",
        "" | "固定屏幕位置" => "阅读区",
        _ => base,
    }
}

impl Editor {
    pub fn scene_for_active_app(&self) -> usize {
        self.config
            .scenes
            .iter()
            .position(|s| s.place.in_foreground())
            .or_else(|| {
                self.config
                    .scenes
                    .iter()
                    .position(|s| !s.place.window_bound())
            })
            .unwrap_or_else(|| {
                if desktop::minimized(self.hwnd) && self.config.restore_direct {
                    usize::MAX
                } else {
                    0
                }
            })
    }
    pub fn open_builtin(&mut self, key: &str) {
        if let Some(item) = classic(key) {
            match item.load(self.config.paragraphs) {
                Ok((reader, toc)) => {
                    self.save();
                    self.install_reader(item.key.clone(), item.name.clone(), reader, toc)
                }
                Err(e) => self.notify(e.to_string(), true),
            }
        }
    }
    #[cfg(test)]
    pub(super) fn load_book(&mut self, key: String, title: String, text: &str) {
        let book = Reader::new(text, self.config.paragraphs);
        let toc = chapters(&book.text);
        self.install_reader(key, title, book, toc)
    }
    pub fn forget(&mut self, key: &str) {
        self.config.shelf.retain(|b| b.key != key);
        self.config.bookmarks.remove(key);
        self.config.marks.remove(key);
        if self.config.last_book.as_deref() == Some(key) {
            self.config.last_book = None;
        }
        if self.book_key.as_deref() == Some(key) {
            self.book_key = None;
        }
        if !cfg!(test)
            && let Some(dir) = config_path().parent()
            && let Ok(bytes) = std::fs::read(dir.join("progress.json"))
            && let Ok(progress) = serde_json::from_slice::<serde_json::Value>(&bytes)
            && progress["key"].as_str() == Some(key)
        {
            let _ = std::fs::remove_file(dir.join("progress.json"));
        }
        self.config.save();
    }
    fn unused_name(&self, summary: &str) -> String {
        let base = app_label(summary).chars().take(24).collect::<String>();
        let mut n = 1;
        while self
            .config
            .scenes
            .iter()
            .any(|s| s.name == format!("{base} {n:02}"))
        {
            n += 1;
        }
        format!("{base} {n:02}")
    }
    /// Saving from the tray must not swap the book out of the active
    /// renderer or overwrite the position with the empty editor cursor.
    pub(super) fn remember_live(&mut self) {
        let captured = {
            let live = self.live.lock().unwrap();
            let Some(live) = live.as_ref().filter(|l| {
                !l.boss
                    && !l.waiting_for_place
                    && !l.view.partially_visible()
                    && l.editing.is_none()
                    && l.reattach_started.is_none()
            }) else {
                return;
            };
            let (rect, owner) = live.located_target();
            let target = Target {
                rect,
                owner: owner.or_else(|| self.target.and_then(|t| t.owner)),
            };
            Scene::save("", target, &live.doc).map(|mut scene| {
                scene.plain = live.plain_active.then(|| self.config.plain.clone());
                if scene.plain.is_some() {
                    scene.structure = None;
                }
                scene.regions = live.regions.clone();
                scene.step = Some(live.options.step);
                scene.focus_row = if live.options.step == Step::Single {
                    live.options.active_row(&live.doc, live.index)
                } else {
                    Some(live.index)
                };
                let preview =
                    Preview::capture(&live.doc, &live.page, live.options.quality, target.owner);
                (scene, preview)
            })
        };
        let Ok((mut scene, preview)) = captured else {
            self.tray.pin_result(Some(false));
            return;
        };
        let same = |s: &Scene| {
            s.place.app == scene.place.app
                && s.place.area == scene.place.area
                && s.plain == scene.plain
                && s.regions == scene.regions
                && s.rows == scene.rows
                && s.step == scene.step
                && s.focus_row == scene.focus_row
                && s.holes == scene.holes
                && s.icon_groups == scene.icon_groups
        };
        let index = self.config.scenes.iter().position(same);
        if let Some(i) = index {
            let original = &self.config.scenes[i];
            scene.name = original.name.clone();
            scene.uses = original.uses;
            scene.auto_mount = original.auto_mount && scene.plain.is_none();
        } else {
            scene.name = self.unused_name(&scene.place.app);
        }
        scene.preview_id = preview.save();
        let saved = self.commit_scene(scene, index);
        self.tray.pin_result(Some(saved));
    }
    pub fn scene_dialog(&mut self) {
        let summary = self
            .target
            .and_then(|t| Placement::from_capture(t.owner, t.rect).ok())
            .map(|p| p.app.clone())
            .unwrap_or_default();
        self.scene_name = self.unused_name(&summary);
        self.dialog = Dialog::Scenes;
        self.scene_confirm = None;
        self.scene_rename = None;
        self.scene_notice.clear();
    }
    pub fn rename_scene(&mut self) {
        let Some((original, draft, _)) = &self.scene_rename else {
            return;
        };
        let name = draft.trim();
        if !(1..=32).contains(&name.chars().count()) || name.chars().any(char::is_control) {
            self.scene_notice = "请输入 1 到 32 个字符的名称".into();
            return;
        }
        if name != original && self.config.scenes.iter().any(|s| s.name == name) {
            self.scene_notice = "已有同名场景，请换一个名称".into();
            return;
        }
        if let Some(i) = self.config.scenes.iter().position(|s| s.name == *original) {
            self.config.scenes[i].name = name.to_string();
            if self.config.write().is_err() {
                self.config.scenes[i].name = original.clone();
                self.scene_notice = "无法保存名称".into();
                return;
            }
            if self.active_scene.as_ref() == Some(original) {
                self.active_scene = Some(name.to_string())
            }
            self.scene_notice = "已重命名".into();
        }
        self.scene_rename = None;
    }

    fn discard_preview(&mut self, old: Option<u64>) {
        if let Some(id) = old
            && !self.config.scenes.iter().any(|s| s.preview_id == Some(id))
            && Preview::forget(id).is_err()
        {
            self.scene_notice = "旧预览未能删除".into();
        }
    }

    // Publish the new reference before unlinking the previous file, so a
    // failed write cannot leave the persisted scene pointing at a stale ID.
    pub(super) fn commit_scene(&mut self, scene: Scene, index: Option<usize>) -> bool {
        let old = index.map(|i| (i, self.config.scenes.remove(i)));
        self.config.scenes.insert(0, scene);
        if self.config.write().is_err() {
            let failed = self.config.scenes.remove(0);
            if let Some((i, previous)) = old {
                self.config.scenes.insert(i, previous);
            }
            self.discard_preview(failed.preview_id);
            self.scene_notice = "无法保存场景".into();
            return false;
        }
        self.active_scene = Some(self.config.scenes[0].name.clone());
        self.tray.options(
            self.config.double_ctrl,
            self.config.scenes.iter().any(|s| s.auto_mount),
            self.config.show_tray,
        );
        self.scene_notice = match (old.is_some(), self.config.scenes[0].preview_id.is_some()) {
            (_, false) => "已保存场景，预览不可用",
            (true, true) => "已更新场景",
            (false, true) => "已保存场景",
        }
        .into();
        self.discard_preview(old.and_then(|(_, s)| s.preview_id));
        true
    }

    // Passive focus changes can only resume the currently calibrated document.
    // Do not launch OCR, search a window or try unrelated scene templates.
    fn reusable_scene(&self) -> Option<(usize, Target)> {
        if self.reader_closed
            || !self.config.track
            || !desktop::minimized(self.hwnd)
            || self.busy
            || self.hidden()
            || self.book_loading
            || self.boss.load(Ordering::Acquire)
            || self.view.pocket.is_some()
            || self.view.choosing_regions()
            || !matches!(self.dialog, Dialog::None | Dialog::Scenes | Dialog::Library)
        {
            return None;
        }
        let name = self.active_scene.as_ref()?;
        let index = self.config.scenes.iter().position(|scene| {
            scene.name == *name
                && scene.auto_mount
                && scene.place.window_bound()
                && scene.structure.as_ref().is_some_and(|s| s.count() >= 3)
        })?;
        let target = self.target?;
        let previous = target.owner?;
        let (x, y) = previous.point(target.rect, true)?;
        let rect = Rect {
            x,
            y,
            ..target.rect
        };
        if self.doc.source.dimensions() != (rect.w as u32, rect.h as u32)
            || !self.doc.lines.iter().any(|l| l.tune.enabled)
        {
            return None;
        }
        let owner = Anchor::at(rect)?;
        if !owner.same_owner(&previous)
            || owner.search_bounds()?.intersect(rect) != rect
            || !owner.unobscured(rect)
        {
            return None;
        }
        Some((
            index,
            Target {
                rect,
                owner: Some(owner),
            },
        ))
    }

    pub(super) fn probe_scene(&mut self) {
        if self.scene_probe.is_some() {
            return;
        }
        let Some((_, target)) = self.reusable_scene() else {
            return;
        };
        let tag = Arc::new(());
        let ticket = Arc::downgrade(&tag);
        let (tx, ctx, hwnd) = (self.tx.clone(), self.ctx.clone(), self.hwnd);
        self.scene_probe = Some(tag);
        let run = thread::Builder::new()
            .name("scene-compare".into())
            .spawn(move || {
                let Some(tag) = ticket.upgrade() else { return };
                let rect = target.rect;
                let frame = target
                    .owner
                    .filter(|a| a.point(rect, true) == Some((rect.x, rect.y)) && a.unobscured(rect))
                    .and_then(|_| desktop::capture(rect).ok());
                let _ = tx.send(Event::SceneChecked(tag, target, frame));
                desktop::pulse(hwnd);
                ctx.request_repaint();
            });
        if run.is_err() {
            self.scene_probe = None;
        }
    }

    pub(super) fn resume_verified_scene(
        &mut self,
        tag: Arc<()>,
        target: Target,
        image: Option<RgbImage>,
    ) {
        if !self
            .scene_probe
            .as_ref()
            .is_some_and(|t| Arc::ptr_eq(t, &tag))
        {
            return;
        }
        self.scene_probe = None;
        let Some((index, current)) = self.reusable_scene() else {
            return;
        };
        if current.rect != target.rect
            || !current
                .owner
                .zip(target.owner)
                .is_some_and(|(a, b)| a.same_owner(&b))
            || image.as_ref() != Some(&self.doc.source)
        {
            return;
        }
        self.target = Some(current);
        self.quiet = true;
        self.begin_reading(false);
        self.quiet = false;
        if self.hidden() {
            let mut scene = self.config.scenes.remove(index);
            scene.uses = scene.uses.saturating_add(1);
            self.config.scenes.insert(0, scene);
            self.config.save();
        }
    }

    pub fn rebind_scene(&mut self, i: usize) {
        if self.busy || self.hidden() {
            return;
        }
        if let Some(scene) = self.config.scenes.get(i).cloned() {
            self.pending_scene = Some(scene);
            self.rebind = true;
            self.resume_after = false;
            self.dialog = Dialog::None;
            self.capture_target(None, false);
        }
    }
    pub fn set_scene_from_current(&mut self, i: usize) {
        if let (Some(target), Some(original)) = (self.target, self.config.scenes.get(i)) {
            match Scene::save(&original.name, target, &self.doc) {
                Ok(mut s) => {
                    s.uses = original.uses;
                    s.auto_mount = original.auto_mount && s.place.window_bound();
                    s.remember_reading(self);
                    s.preview(
                        &self.doc,
                        &self.reader,
                        self.index,
                        self.config.reading,
                        target.owner,
                    );
                    self.commit_scene(s, Some(i));
                }
                Err(e) => self.scene_notice = e.to_string(),
            }
        }
    }
    pub fn save_scene(&mut self) {
        let name = self.scene_name.trim();
        if name.is_empty() || name.chars().count() > 32 || name.chars().any(char::is_control) {
            self.scene_notice = "请输入 1 到 32 个字符的名称".into();
            return;
        }
        if self.config.scenes.iter().any(|s| s.name == name) {
            self.scene_notice = "已有同名场景，请换一个名称".into();
            return;
        }
        if let Some(target) = self.target {
            match Scene::save(name, target, &self.doc) {
                Ok(mut scene) => {
                    scene.remember_reading(self);
                    scene.preview(
                        &self.doc,
                        &self.reader,
                        self.index,
                        self.config.reading,
                        target.owner,
                    );
                    if self.commit_scene(scene, None) {
                        self.scene_name = self.unused_name(&self.config.scenes[0].place.app);
                        self.scene_confirm = None;
                        self.scene_rename = None;
                    }
                }
                Err(e) => self.scene_notice = e.to_string(),
            }
        }
    }
    pub fn remove_scene(&mut self, i: usize) {
        if i < self.config.scenes.len() {
            let old = self.config.scenes.remove(i);
            if self.config.write().is_err() {
                self.config.scenes.insert(i, old);
                self.scene_notice = "无法移除场景".into();
                return;
            }
            if self.active_scene.as_ref() == Some(&old.name) {
                self.active_scene = None
            }
            self.tray.options(
                self.config.double_ctrl,
                self.config.scenes.iter().any(|s| s.auto_mount),
                self.config.show_tray,
            );
            self.scene_notice = "已移除场景".into();
            self.discard_preview(old.preview_id);
        }
    }
    pub fn remove_scene_preview(&mut self, i: usize) {
        let old = self.config.scenes[i].preview_id.take();
        if self.config.write().is_err() {
            self.config.scenes[i].preview_id = old;
            self.scene_notice = "无法移除预览".into();
            return;
        }
        self.scene_notice = "已移除预览和窗口标题".into();
        self.discard_preview(old);
    }
    pub fn restore_scene(&mut self, i: usize, cover: bool) {
        if self.busy || self.capturing || self.book_loading {
            return;
        }
        let Some(scene) = self.config.scenes.get(i).cloned() else {
            self.scene_probe = None;
            if cover {
                self.tray.set(desktop::Status::Waiting);
                self.note("当前应用还没有保存的场景，可先框选阅读", false);
            } else {
                self.stop();
                self.scene_dialog();
            }
            return;
        };
        // The restored editor may become foreground. Resolve while the
        // target is still active, then wait for overlay destruction.
        let binding = scene.place.resolve_smart(scene.structure.is_some());
        if self.hidden() {
            self.finish_reader(!cover)
        }
        match binding {
            Err(e) => {
                self.scene_notice = e.to_string();
                self.note(self.scene_notice.clone(), true);
                self.scene_probe = None;
                if cover {
                    self.tray.set(desktop::Status::Waiting)
                } else {
                    self.dialog = Dialog::Scenes;
                    desktop::restore(self.hwnd)
                }
            }
            Ok((rect, owner)) => {
                self.dialog = Dialog::None;
                self.pending_scene = Some(scene);
                self.rebind = false;
                self.resume_after = cover;
                self.capture_target(Some(Target { rect, owner }), false)
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chapters_use_unicode_offsets() {
        let text: Vec<_> = "开头\n第一章 风\nabc\nChapter 2 Lake\n尾声"
            .chars()
            .collect();
        let found = chapters(&text);
        assert_eq!(found.len(), 3);
        assert_eq!(found[0].0, 3);
        assert_eq!(text[found[1].0], 'C');
    }
    #[test]
    fn chapter_heading_formats_preserve_real_offsets() {
        let body:Vec<_>="序言\n🌸\n# 春日 ##\n第３话 远山\n第二天他回家了。\n~~~\n# code\n~~~\n卷二\nCHAPTER VII\nEpilogue".chars().collect();
        let list = chapters(&body);
        assert_eq!(
            list.iter().map(|(_, s)| s.as_str()).collect::<Vec<_>>(),
            [
                "序言",
                "春日",
                "第３话 远山",
                "卷二",
                "CHAPTER VII",
                "Epilogue"
            ]
        );
        assert_eq!(body[list[1].0], '#');
        assert_eq!(body[list[5].0], 'E');
    }

    #[test]
    fn no_private_book_text_in_saved_scene_and_rows_align_by_geometry() {
        let mut doc = Document {
            source: RgbImage::new(220, 90),
            ..Default::default()
        };
        for i in 0..3 {
            let mut line = chameleon::model::Line {
                ink: Rect::new(10, i * 30 + 4, 160, 18),
                zone: Rect::new(0, i * 30, 220, 30),
                ..Default::default()
            };
            line.tune.limit = 5 + i as usize;
            line.reading.text = "never-store-OCR".into();
            doc.lines.push(line);
        }
        doc.lines[0].tune.coherent = true;
        doc.lines[0].tune.latin = Some(chameleon::model::Face::new("Arial", 13., 400, 12));
        doc.lines[1].tune.literal = Some("never-store-literal".into());
        let scene = Scene::save(
            "table",
            Target {
                owner: None,
                rect: Rect::new(20, 30, 220, 90),
            },
            &doc,
        )
        .unwrap();
        assert!(
            !serde_json::to_string(&scene)
                .unwrap()
                .contains("never-store")
        );
        doc.lines.swap(0, 2);
        for l in &mut doc.lines {
            l.tune = Tuning::default()
        }
        let mut scene: Scene =
            serde_json::from_str(&serde_json::to_string(&scene).unwrap()).unwrap();
        scene.focus_row = Some(2);
        scene.step = Some(Step::Single);
        assert_eq!(scene.apply(&mut doc), (3, Some(0)));
        assert_eq!(doc.lines[0].tune.limit, 7);
        assert!(!doc.lines[1].tune.enabled);
        assert_eq!(doc.lines[2].tune.limit, 5);
        assert!(doc.lines[2].tune.coherent);
        assert_eq!(doc.lines[2].tune.latin.as_ref().unwrap().size, 13.);
    }
}

#[cfg(test)]
#[test]
fn bundled_long_books_have_complete_seekable_chapters() {
    let mut total = 0;
    assert_eq!(CLASSICS.len(), 1);
    for (b, expected) in CLASSICS.iter().zip([100]) {
        let (mut book, toc) = b.load(true).unwrap();
        assert_eq!(toc.len(), expected);
        assert_eq!(toc[0].0, 0);
        assert!(toc.windows(2).all(|p| p[1].0 > p[0].0 + 1150));
        for (offset, name) in &toc {
            book.seek(*offset);
            assert!(
                book.text[book.offset..]
                    .iter()
                    .copied()
                    .take(name.chars().count())
                    .eq(name.chars())
            );
        }
        total += toc.len();
    }
    assert_eq!(total, 100);
}
