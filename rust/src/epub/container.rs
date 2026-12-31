//! Resolve only members of the input archive. No filesystem extraction.
use super::{MAX_BOOK_BYTES, MAX_ENTRIES};
use anyhow::{Context, Result, ensure};
use percent_encoding::percent_decode_str;
use std::{
    collections::HashMap,
    io::{Cursor, Read},
};
use zip::ZipArchive;

const MALFORMED: &str = "EPUB 压缩包不完整或格式不正确";
const PROTECTED: &str = "不支持受保护的 EPUB，请选择未加密的版本";
const UNSAFE_PATH: &str = "EPUB 包含无效路径或指向包外的正文";
const MAX_EXPANDED: usize = 64 * 1024 * 1024;
const MAX_PATH: usize = 4096;

/// Bound the central directory *before* the ZIP library allocates records.
/// An EPUB of this size needs neither a split archive nor ZIP64 counts.
fn member_count(data: &[u8]) -> Result<usize> {
    ensure!(data.len() <= MAX_BOOK_BYTES, "EPUB 文件不能超过 128 MiB");
    ensure!(
        data.starts_with(b"PK\x03\x04") && data.len() >= 22,
        MALFORMED
    );
    let end = data.len() - 22;
    let first = end.saturating_sub(u16::MAX as usize);
    let pos = (first..=end)
        .rev()
        .find(|&i| data[i..].starts_with(b"PK\x05\x06"))
        .context(MALFORMED)?;
    let tail = &data[pos..];
    let word = |i: usize| u16::from_le_bytes([tail[i], tail[i + 1]]) as usize;
    let n = word(10);
    ensure!(
        tail.len() == 22 + word(20) && word(4) == 0 && word(6) == 0 && word(8) == n,
        MALFORMED
    );
    ensure!(n > 0 && n <= MAX_ENTRIES, "EPUB 中的文件数量超出限制");
    let size = u32::from_le_bytes(tail[12..16].try_into()?) as usize;
    let start = u32::from_le_bytes(tail[16..20].try_into()?) as usize;
    ensure!(
        size <= 16 * 1024 * 1024 && size >= 46 * n && start.checked_add(size) == Some(pos),
        MALFORMED
    );
    ensure!(
        pos < 20 || !data[pos - 20..].starts_with(b"PK\x06\x07"),
        "暂不支持 ZIP64 格式的 EPUB"
    );
    Ok(n)
}

fn check_path(value: &str) -> Result<()> {
    ensure!(
        !value.is_empty()
            && value.len() <= MAX_PATH
            && !value.starts_with(['/', '\\'])
            && !value.contains(':')
            && !value.chars().any(char::is_control),
        UNSAFE_PATH
    );
    Ok(())
}

/// URI fragments select a position in a document, not a different file.
/// Decode once before testing path components, including encoded separators.
pub(super) fn resolve(base: &str, href: &str) -> Result<String> {
    let path = href.trim().split(['#', '?']).next().unwrap_or_default();
    let path = percent_decode_str(path)
        .decode_utf8()
        .context(UNSAFE_PATH)?;
    check_path(&path)?;
    let mut parts: Vec<_> = base
        .rsplit_once('/')
        .map(|(parent, _)| parent.split('/').collect())
        .unwrap_or_default();
    for part in path.split(['/', '\\']) {
        match part {
            "" | "." => (),
            ".." => {
                parts.pop().context(UNSAFE_PATH)?;
            }
            _ => parts.push(part),
        }
    }
    let result = parts.join("/");
    check_path(&result)?;
    Ok(result)
}

pub(super) struct Book<'a> {
    archive: ZipArchive<Cursor<&'a [u8]>>,
    ids: HashMap<String, usize>,
    remaining: usize,
}

impl<'a> Book<'a> {
    pub(super) fn open(data: &'a [u8]) -> Result<Self> {
        let count = member_count(data)?;
        let mut archive =
            ZipArchive::new(Cursor::new(data)).map_err(|_| anyhow::anyhow!(MALFORMED))?;
        ensure!(archive.len() == count && archive.offset() == 0, MALFORMED);
        let mut ids = HashMap::new();
        let mut ranges = Vec::new();
        for i in 0..count {
            let file = archive
                .by_index_raw(i)
                .map_err(|_| anyhow::anyhow!(MALFORMED))?;
            ensure!(!file.encrypted(), PROTECTED);
            ensure!(!file.is_symlink(), "不支持 EPUB 中的符号链接");
            let raw = std::str::from_utf8(file.name_raw()).unwrap_or_else(|_| file.name());
            check_path(raw)?;
            let mut parts = vec![];
            for part in raw.split(['/', '\\']) {
                ensure!(part != "..", UNSAFE_PATH);
                if !matches!(part, "" | ".") {
                    parts.push(part)
                }
            }
            let name = parts.join("/");
            ensure!(
                !name.eq_ignore_ascii_case("META-INF/encryption.xml"),
                PROTECTED
            );
            if file.is_file() {
                ensure!(!name.is_empty() && ids.insert(name, i).is_none(), MALFORMED);
            }
            let start = file.header_start();
            let end = file
                .data_start()
                .checked_add(file.compressed_size())
                .context(MALFORMED)?;
            ensure!(start < end && end <= data.len() as u64, MALFORMED);
            ensure!(
                data.get(start as usize + 6)
                    .is_some_and(|flags| flags & 1 == 0),
                PROTECTED
            );
            ranges.push((start, end));
        }
        ranges.sort_unstable();
        ensure!(
            ranges.windows(2).all(|pair| pair[0].1 <= pair[1].0),
            MALFORMED
        );
        Ok(Self {
            archive,
            ids,
            remaining: MAX_EXPANDED,
        })
    }

    pub(super) fn contains(&self, path: &str) -> bool {
        self.ids.contains_key(path)
    }

    pub(super) fn read(&mut self, path: &str, limit: usize) -> Result<Vec<u8>> {
        let index = *self.ids.get(path).context("EPUB 中缺少所引用的文件")?;
        let file = self
            .archive
            .by_index(index)
            .map_err(|_| anyhow::anyhow!("无法读取 EPUB 内容或不支持该压缩方式"))?;
        let size = file.size();
        ensure!(size <= limit as u64, "EPUB 中的单个文件过大");
        ensure!(
            size <= self.remaining as u64,
            "EPUB 正文与目录累计解压不能超过 64 MiB"
        );
        let mut out = Vec::with_capacity(size as usize);
        // Reading one byte beyond the declared length both triggers the CRC
        // check at EOF and bounds expansion if the directory lies about size.
        file.take(size + 1)
            .read_to_end(&mut out)
            .context("EPUB 文件校验失败")?;
        ensure!(out.len() as u64 == size, MALFORMED);
        self.remaining -= out.len();
        Ok(out)
    }
}
