//! Preserve the original chapter order and headers. Only the small insertion
//! files change while a book is under review. Nothing here needs a live JVM.
use super::{Book, books};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufReader, BufWriter, Read, Write},
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

const LIMIT: u64 = 128 * 1024 * 1024;
const RECORD: &str = "pending.json";
static STORAGE: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Missing {
    /// Index in the original book, not the (usually much shorter) failure list.
    pub index: usize,
    pub heading: String,
    offset: u64,
    #[serde(skip)]
    pub filled: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Pending {
    pub filename: String,
    pub title: String,
    pub author: String,
    pub total: usize,
    pub missing: Vec<Missing>,
    id: String,
    length: u64,
    #[serde(skip)]
    folder: PathBuf,
}

fn unique() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "{:x}-{:x}-{:x}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

fn valid_name(name: &str) -> Result<&str> {
    let stem = name.strip_suffix(".txt").context("文件名须以 .txt 结尾")?;
    let device = stem
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let reserved = matches!(
        device.as_str(),
        "CON" | "AUX" | "NUL" | "PRN" | "CONIN$" | "CONOUT$"
    ) || device
        .strip_prefix("COM")
        .or_else(|| device.strip_prefix("LPT"))
        .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n));
    ensure!(
        !reserved
            && !stem.trim_matches([' ', '.']).is_empty()
            && !stem
                .chars()
                .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
            && name.encode_utf16().count() <= 230,
        "书名无法用作 TXT 文件名"
    );
    Ok(stem)
}

fn text(path: &Path, limit: u64) -> Result<String> {
    let f = File::open(path)?;
    let n = f.metadata()?.len();
    ensure!(n <= limit, "合并后单本不能超过 128 MiB");
    let mut data = String::with_capacity(n as usize);
    f.take(limit + 1)
        .read_to_string(&mut data)
        .context("正文不是有效的 UTF-8 文本")?;
    ensure!(
        data.len() as u64 == n && !data.contains('\0'),
        "正文文件已变化或不完整"
    );
    Ok(data)
}

// Windows rename() may replace an existing target. Use a same-directory,
// no-replace move so another writer cannot lose a race to a stale exists().
fn commit(path: &Path, dest: &Path) -> io::Result<()> {
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    // std converts long Windows paths automatically. The raw Win32 call
    // needs an extended path, including when the chosen folder is a share.
    let dir = path.parent().unwrap().canonicalize()?;
    let src = wide(&dir.join(path.file_name().unwrap()));
    let out = wide(&dir.join(dest.file_name().unwrap()));
    // Both pointers refer to owned, nul-terminated UTF-16 strings for the call.
    if unsafe { MoveFileExW(src.as_ptr(), out.as_ptr(), 0) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

struct Temporary(PathBuf);
impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn temporary(
    dir: &Path,
    write: impl FnOnce(&mut BufWriter<File>) -> Result<()>,
) -> Result<Temporary> {
    let path = dir.join(format!(".sonovel-{}.tmp", unique()));
    let f = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&path)
        .context("无法写入保存目录，请检查权限或更换位置")?;
    let temp = Temporary(path);
    let mut out = BufWriter::new(f);
    write(&mut out)?;
    out.flush()?;
    out.get_ref().sync_all()?;
    Ok(temp)
}

fn clean_job(work: &Path) {
    for file in ["book.txt", "missing.json"] {
        let _ = fs::remove_file(work.join(file));
    }
}

fn same_file_contents(a: &Path, b: &Path) -> io::Result<bool> {
    let (mut a, mut b) = (File::open(a)?, File::open(b)?);
    if a.metadata()?.len() != b.metadata()?.len() {
        return Ok(false);
    }
    let (mut buf, mut other) = ([0u8; 16384], [0u8; 16384]);
    loop {
        let n = a.read(&mut buf)?;
        if n == 0 {
            return Ok(b.read(&mut other[..1])? == 0);
        }
        b.read_exact(&mut other[..n])?;
        if buf[..n] != other[..n] {
            return Ok(false);
        }
    }
}

fn save(
    dest: &Path,
    name: &str,
    write: impl FnOnce(&mut BufWriter<File>) -> Result<()>,
) -> Result<Book> {
    let stem = valid_name(name)?;
    ensure!(!dest.as_os_str().is_empty(), "请选择保存目录");
    let dir = std::path::absolute(dest)?;
    fs::create_dir_all(&dir).context("无法创建下载目录，请更换位置")?;
    let file = temporary(&dir, write)?;
    // The usual reader performs the same normalization, key and length
    // calculation that a later manual import will use. Drop its text now.
    let mut book = books::load(file.0.clone())
        .context("无法读取合并后的 TXT")?
        .0;
    for i in 1..=10_000 {
        let title = if i == 1 {
            name.to_owned()
        } else {
            format!("{stem} ({i}).txt")
        };
        let path = dir.join(&title);
        match commit(&file.0, &path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists || path.try_exists()? => {
                if !path.symlink_metadata()?.is_file() || !same_file_contents(&file.0, &path)? {
                    continue;
                }
            }
            Err(e) => return Err(e).context("无法保存 TXT，请检查磁盘空间或更换目录"),
        }
        book.path = path;
        book.title = title;
        return Ok(book);
    }
    anyhow::bail!("同名文件过多，请更换下载目录")
}

pub(crate) fn publish(work: &Path, dest: &Path, filename: &str) -> Result<Book> {
    ensure!(dest != work, "请选择下载缓存之外的保存位置");
    let book = save(dest, filename, |out| {
        let raw = text(&work.join("book.txt"), LIMIT)?;
        ensure!(!raw.trim().is_empty(), "没有可保存的正文");
        out.write_all(raw.as_bytes())?;
        Ok(())
    })?;
    clean_job(work);
    Ok(book)
}

impl Pending {
    fn base(&self) -> PathBuf {
        self.folder.join(format!("{}.txt", self.id))
    }
    fn patch(&self, index: usize) -> PathBuf {
        self.folder.join(format!("{}-{index}.txt", self.id))
    }

    fn validate(&self, raw: Option<&str>) -> Result<()> {
        valid_name(&self.filename)?;
        ensure!(
            !self.id.is_empty()
                && self.id.len() < 80
                && self.id.bytes().all(|v| v.is_ascii_hexdigit() || v == b'-')
                && (1..=LIMIT).contains(&self.length)
                && (1..=50_000).contains(&self.total)
                && !self.missing.is_empty()
                && self.missing.len() <= self.total,
            "待合并记录不完整"
        );
        let mut last = None;
        for m in &self.missing {
            ensure!(
                m.index < self.total
                    && m.offset <= self.length
                    && !m.heading.trim().is_empty()
                    && !m.heading.contains(['\0', '\r', '\n'])
                    && last.is_none_or(|(i, end)| m.index > i && m.offset > end),
                "缺章顺序或位置有误"
            );
            last = Some((m.index, m.offset));
            if let Some(data) = raw {
                let (before, after) = data
                    .split_at_checked(m.offset as usize)
                    .context("章节位置不是字符边界")?;
                let boundary = before
                    .strip_suffix("\n\n")
                    .and_then(|before| before.strip_suffix(&m.heading));
                ensure!(
                    boundary.is_some_and(|prefix| prefix.is_empty() || prefix.ends_with('\n'))
                        && (after.is_empty() || after.starts_with("\n\n")),
                    "章节位置与标题不符"
                );
            }
        }
        Ok(())
    }

    fn current(&self) -> Result<Pending> {
        let pending = read_record(&self.folder)?.context("待合并任务已结束")?;
        ensure!(pending.id == self.id, "请重新打开当前待合并任务");
        Ok(pending)
    }

    pub(crate) fn replace(&mut self, index: usize, body: &str) -> Result<()> {
        let _guard = STORAGE.lock().unwrap();
        let mut pending = self.current()?;
        let body = body.trim_end_matches(['\n', '\r']);
        ensure!(
            !body.trim().is_empty() && !body.contains('\0'),
            "所选章节没有有效正文"
        );
        let mut size = pending.length + body.len() as u64;
        for m in &pending.missing {
            if m.filled && m.index != index {
                size += pending.patch(m.index).metadata()?.len();
            }
        }
        ensure!(size <= LIMIT, "合并后单本不能超过 128 MiB");
        let path = pending.patch(index);
        let gap = pending
            .missing
            .iter_mut()
            .find(|m| m.index == index)
            .context("请选择待补章节")?;
        let tmp = temporary(&pending.folder, |out| {
            out.write_all(body.as_bytes())?;
            Ok(())
        })?;
        fs::rename(&tmp.0, path).context("补文未保存，原有进度保留")?;
        gap.filled = true;
        *self = pending;
        Ok(())
    }

    pub(crate) fn merge(&self, dest: &Path) -> Result<Book> {
        let _guard = STORAGE.lock().unwrap();
        let pending = self.current()?;
        save(dest, &pending.filename, |out| {
            let raw = text(&pending.base(), LIMIT)?;
            ensure!(raw.len() as u64 == pending.length, "待合并的原文已变化");
            pending.validate(Some(&raw))?;
            let mut start = 0;
            let mut remaining = LIMIT - pending.length;
            for m in &pending.missing {
                if !m.filled {
                    continue;
                }
                let pos = m.offset as usize;
                out.write_all(&raw.as_bytes()[start..pos])?;
                let body = text(&pending.patch(m.index), remaining)?;
                ensure!(!body.trim().is_empty(), "补文已损坏，请重新选择该章");
                out.write_all(body.as_bytes())?;
                remaining -= body.len() as u64;
                start = pos;
            }
            out.write_all(&raw.as_bytes()[start..])?;
            Ok(())
        })
    }

    pub(crate) fn discard(&self) -> Result<()> {
        let _guard = STORAGE.lock().unwrap();
        let pending = self.current()?;
        fs::remove_file(pending.folder.join(RECORD)).context("无法移除待合并记录")?;
        for m in &pending.missing {
            if m.filled {
                fs::remove_file(pending.patch(m.index))?;
            }
        }
        fs::remove_file(pending.base())?;
        let _ = fs::remove_dir(&pending.folder);
        Ok(())
    }
}

fn read_record(folder: &Path) -> Result<Option<Pending>> {
    let record = folder.join(RECORD);
    if !record.try_exists()? {
        return Ok(None);
    }
    let mut p: Pending = serde_json::from_reader(BufReader::new(File::open(record)?.take(LIMIT)))
        .context("无法打开待合并记录")?;
    p.validate(None)?;
    p.folder = folder.to_owned();
    ensure!(p.base().metadata()?.len() == p.length, "待合并原文已损坏");
    // Even a long interrupted book normally has few saved replacements.
    // Inspect the directory once instead of probing thousands of absent files.
    let prefix = format!("{}-", p.id);
    for entry in fs::read_dir(&p.folder)? {
        let entry = entry?;
        let name = entry.file_name();
        if let Some(id) = name
            .to_str()
            .and_then(|s| s.strip_prefix(&prefix))
            .and_then(|s| s.strip_suffix(".txt"))
            .and_then(|s| s.parse::<usize>().ok())
            && let Ok(position) = p.missing.binary_search_by_key(&id, |m| m.index)
            && p.patch(id).file_name() == Some(name.as_os_str())
            && entry.file_type()?.is_file()
        {
            p.missing[position].filled = true;
        }
    }
    Ok(Some(p))
}

pub(crate) fn restore(data: &Path) -> Result<Option<Pending>> {
    let _guard = STORAGE.lock().unwrap();
    read_record(&data.join("pending"))
}

pub(crate) fn stage(
    work: &Path,
    data: &Path,
    filename: &str,
    total: usize,
    title: &str,
    author: &str,
) -> Result<Option<Pending>> {
    let gaps = work.join("missing.json");
    if !gaps.try_exists()? {
        return Ok(None);
    }
    let mut missing: Vec<Missing> =
        serde_json::from_reader(BufReader::new(File::open(gaps)?.take(LIMIT)))
            .context("无法读取缺章清单")?;
    if missing.is_empty() {
        return Ok(None);
    }
    let _guard = STORAGE.lock().unwrap();
    let folder = std::path::absolute(data)?.join("pending");
    let record = folder.join(RECORD);
    ensure!(!record.try_exists()?, "请先处理上一本待合并的书");
    fs::create_dir_all(&folder)?;
    missing.sort_unstable_by_key(|m| m.index);
    let raw = text(&work.join("book.txt"), LIMIT)?;
    let pending = Pending {
        filename: filename.into(),
        title: title.into(),
        author: author.into(),
        total,
        missing,
        id: unique(),
        length: raw.len() as u64,
        folder,
    };
    pending.validate(Some(&raw))?;
    let body = temporary(&pending.folder, |out| {
        out.write_all(raw.as_bytes())?;
        Ok(())
    })?;
    drop(raw);
    let info = temporary(&pending.folder, |out| {
        serde_json::to_writer(out, &pending)?;
        Ok(())
    })?;
    commit(&body.0, &pending.base())?;
    if let Err(err) = commit(&info.0, &record) {
        let _ = fs::remove_file(pending.base());
        return Err(err).context("无法保存待合并记录");
    }
    clean_job(work);
    Ok(Some(pending))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("变色龙 合并 {}", unique()));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
        fn work(&self) -> PathBuf {
            let d = self.0.join("工作目录");
            fs::create_dir_all(&d).unwrap();
            d
        }
        fn dest(&self) -> PathBuf {
            self.0.join("我的 下载📚")
        }
        fn seed(&self) {
            let work = self.work();
            let first = "第一章 渡口\n\n停靠。🌙\n\n第二章 纸船\n\n";
            let second = format!("{first}\n\n第三章 晚风\n\n");
            let whole = format!("{second}\n\n第四章 灯塔\n\n");
            fs::write(work.join("book.txt"), &whole).unwrap();
            fs::write(
                work.join("missing.json"),
                json!([
                    {"index":3,"heading":"第四章 灯塔","offset":whole.len()},
                    {"index":1,"heading":"第二章 纸船","offset":first.len()},
                    {"index":2,"heading":"第三章 晚风","offset":second.len()}
                ])
                .to_string(),
            )
            .unwrap();
        }
        fn stage(&self) -> Result<Option<Pending>> {
            stage(
                &self.work(),
                &self.0,
                "《合成样书》.txt",
                4,
                "合成样书",
                "陈",
            )
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let parent = std::env::temp_dir().canonicalize().unwrap();
            let root = self.0.canonicalize().unwrap();
            assert_eq!(root.parent(), Some(parent.as_path()));
            assert!(
                root.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("变色龙 合并 ")
            );
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn pending_keeps_original_headers_and_utf8_offsets_across_restart() -> Result<()> {
        let t = Scratch::new();
        t.seed();
        let mut waiting = t.stage()?.unwrap();
        assert!(!t.work().join("book.txt").exists() && !t.work().join("missing.json").exists());
        assert_eq!(waiting.missing[0].index, 1);
        waiting.replace(3, "旧结尾")?;
        waiting.replace(1, "　　河岸的🛶。\n\n")?;
        let mut restored = restore(&t.0)?.unwrap();
        assert_eq!(restored.title, "合成样书");
        assert_eq!(restored.author, "陈");
        assert_eq!(restored.total, 4);
        assert_eq!(
            restored
                .missing
                .iter()
                .map(|g| g.filled)
                .collect::<Vec<_>>(),
            [true, false, true]
        );
        assert!(restored.replace(0, "不可替换").is_err());
        assert!(restored.replace(3, " \n").is_err());
        restored.replace(3, "新结尾")?;
        let book = waiting.merge(&t.dest())?;
        assert_eq!(book.path, t.dest().join("《合成样书》.txt"));
        let contents = fs::read_to_string(&book.path)?;
        assert_eq!(
            contents,
            "第一章 渡口\n\n停靠。🌙\n\n第二章 纸船\n\n　　河岸的🛶。\n\n第三章 晚风\n\n\n\n第四章 灯塔\n\n新结尾"
        );
        let (reread, _) = books::load(book.path.clone())?;
        assert_eq!((book.key, book.len), (reread.key, reread.len));
        assert_eq!(restored.merge(&t.dest())?.path, book.path);
        restored.discard()?;
        assert!(restore(&t.0)?.is_none());
        assert!(book.path.is_file());
        Ok(())
    }

    #[test]
    fn damaged_or_overlapping_jobs_do_not_displace_pending_data() -> Result<()> {
        let t = Scratch::new();
        t.seed();
        let work = t.work();
        for offset in [1, 21, 900] {
            fs::write(
                work.join("missing.json"),
                json!([{"index":1,"heading":"第二章 纸船","offset":offset}]).to_string(),
            )?;
            assert!(t.stage().is_err());
            assert!(restore(&t.0)?.is_none());
        }
        t.seed();
        let old = t.stage()?.unwrap();
        t.seed();
        assert!(t.stage().is_err());
        let blocked = t.0.join("现有文件");
        fs::write(&blocked, "保留")?;
        assert!(old.merge(&blocked).is_err());
        assert!(restore(&t.0)?.is_some());
        old.discard()?;
        let new = t.stage()?.unwrap();
        assert!(old.discard().is_err());
        let book = new.merge(&t.dest())?;
        assert!(fs::read_to_string(book.path)?.contains("第二章 纸船\n\n\n\n第三章 晚风"));
        new.discard()?;
        assert_eq!(fs::read_to_string(blocked)?, "保留");
        Ok(())
    }

    #[test]
    fn complete_download_reuses_identical_content_without_overwriting_names() -> Result<()> {
        let t = Scratch::new();
        let work = t.work();
        let dest = t.dest();
        fs::create_dir(&dest)?;
        let name = "《合成样书》.txt";
        fs::write(dest.join(name), "用户原件")?;
        for n in 0..2 {
            fs::write(work.join("book.txt"), "首章\r\n正文\t片段")?;
            if n == 0 {
                fs::write(work.join("missing.json"), "[]")?;
            }
            assert!(t.stage()?.is_none());
            let book = publish(&work, &dest, name)?;
            assert_eq!(book.title, "《合成样书》 (2).txt");
            assert_eq!(book.path, dest.join(&book.title));
            assert_eq!(fs::read_to_string(&book.path)?, "首章\r\n正文\t片段");
            assert_eq!(fs::read_to_string(dest.join(name))?, "用户原件");
            assert_eq!(books::load(book.path)?.0.key, book.key);
            assert_eq!(fs::read_dir(&dest)?.count(), 2);
            assert_eq!(fs::read_dir(&work)?.count(), 0);
        }
        Ok(())
    }

    #[test]
    fn large_gap_list_recovers_only_completed_replacements() -> Result<()> {
        let t = Scratch::new();
        let work = t.work();
        let mut book = String::from("第1章 晨起\n\n正文\n\n");
        let mut gaps = Vec::new();
        for i in 1..1500 {
            let heading = format!("第{}章 航行", i + 1);
            book.push_str(&format!("{heading}\n\n"));
            gaps.push(json!({"index":i,"heading":heading,"offset":book.len()}));
            book.push_str("\n\n");
        }
        fs::write(work.join("book.txt"), book)?;
        fs::write(work.join("missing.json"), serde_json::to_vec(&gaps)?)?;
        let mut pending = stage(&work, &t.0, "旅途.txt", 1500, "旅途", "测试作者")?.unwrap();
        pending.replace(1499, "最后一段。")?;
        let restored = restore(&t.0)?.unwrap();
        assert_eq!(restored.missing.iter().filter(|g| g.filled).count(), 1);
        let long = t.dest().join("旅".repeat(111)).join("行".repeat(111));
        let output = restored.merge(&long)?;
        assert!(fs::read_to_string(output.path)?.ends_with("第1500章 航行\n\n最后一段。\n\n"));
        restored.discard()?;
        Ok(())
    }

    #[test]
    fn bad_names_and_oversize_files_never_reach_the_library() -> Result<()> {
        let t = Scratch::new();
        let work = t.work();
        for name in [
            "../a.txt",
            r"..\a.txt",
            r"C:\a.txt",
            "ab:c.txt",
            "NUL.txt",
            "aux.TXT",
            "lpt1.txt",
            "CON.log.txt",
            "a.exe",
            "..txt",
        ] {
            assert!(valid_name(name).is_err(), "{name}");
        }
        let file = work.join("book.txt");
        fs::write(&file, [0xfe, 0x00])?;
        assert!(publish(&work, &t.dest(), "书.txt").is_err());
        File::create(&file)?.set_len(LIMIT + 1)?;
        assert!(publish(&work, &t.dest(), "书.txt").is_err());
        assert!(file.exists());
        assert_eq!(fs::read_dir(t.dest())?.count(), 0);
        Ok(())
    }
}
