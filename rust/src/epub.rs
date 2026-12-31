//! Offline text import from an unencrypted EPUB container.
use crate::reader;
use anyhow::{Context, Result, ensure};
use container::Book;
use package::Kind;

mod container;
mod package;
#[cfg(test)]
#[path = "../tests/epub/import.rs"]
mod tests;
mod text;

pub const MAX_BOOK_BYTES: usize = 128 * 1024 * 1024;
const MAX_ENTRIES: usize = 16384;
const MAX_CHAPTER: usize = 8 * 1024 * 1024;
const MAX_TEXT: usize = 32 * 1024 * 1024;

/// Import the linear spine only. No content is written to disk. Chapters
/// share the TXT reader's Unicode and newline normalization.
pub fn decode(bytes: &[u8]) -> Result<String> {
    let mut book = Book::open(bytes)?;
    if book.contains("mimetype") {
        let mime = book.read("mimetype", 128)?;
        ensure!(
            mime.trim_ascii() == b"application/epub+zip",
            "文件不是 EPUB 电子书"
        );
    }
    let descriptor = book
        .read("META-INF/container.xml", 256 * 1024)
        .context("无法读取 EPUB 容器目录")?;
    let opf = package::rootfile(&reader::decode(&descriptor)?)?;
    let directory = book
        .read(&opf, 4 * 1024 * 1024)
        .context("无法读取 EPUB 书籍目录")?;
    let chapters = package::chapters(&reader::decode(&directory)?, &opf)?;
    let mut output = String::new();
    for (i, (path, kind)) in chapters.iter().enumerate() {
        let source = book
            .read(path, MAX_CHAPTER)
            .with_context(|| format!("无法读取第 {} 个正文文件", i + 1))?;
        if source.trim_ascii().is_empty() {
            continue;
        }
        let raw = reader::decode(&source)
            .with_context(|| format!("第 {} 个正文文件的字符编码无效", i + 1))?;
        let body = match kind {
            Kind::Html => reader::normalize(&text::extract(&raw)?),
            Kind::Plain => raw,
        };
        let part = body.trim_matches('\n');
        if part.trim().is_empty() {
            continue;
        }
        let gap = if output.is_empty() { "" } else { "\n\n" };
        ensure!(
            output.len() + part.len() + gap.len() <= MAX_TEXT,
            "EPUB 纯正文不能超过 32 MiB"
        );
        output.push_str(gap);
        output.push_str(part);
    }
    ensure!(
        !output.is_empty(),
        "EPUB 没有可读取的纯正文，暂不支持仅含图片的书籍"
    );
    Ok(output)
}
