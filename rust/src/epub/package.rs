//! Container descriptor, manifest and primary reading order.
use super::{MAX_ENTRIES, container::resolve};
use anyhow::{Context, Result, ensure};
use quick_xml::{
    Reader,
    escape::unescape,
    events::{BytesStart, Event},
};
use std::collections::{HashMap, HashSet};

const INVALID: &str = "EPUB 目录结构不完整或格式不正确";

fn attr(tag: &BytesStart<'_>, field: &[u8]) -> Result<Option<String>> {
    for (i, item) in tag.attributes().enumerate() {
        ensure!(i < 128, INVALID);
        let item = item.map_err(|_| anyhow::anyhow!(INVALID))?;
        if item.key.as_ref().eq_ignore_ascii_case(field) {
            ensure!(item.value.len() <= 16 * 1024, INVALID);
            let value = unescape(std::str::from_utf8(&item.value)?).context(INVALID)?;
            return Ok(Some(value.trim().to_owned()));
        }
    }
    Ok(None)
}

/// Only direct grandchildren are meaningful here. Ignore look-alike tags in
/// metadata and foreign extensions. No DTD or user-defined entity expansion.
fn children(
    source: &str,
    root: &str,
    mut visit: impl FnMut(&str, &str, &BytesStart<'_>) -> Result<()>,
) -> Result<()> {
    let mut xml = Reader::from_str(source);
    xml.config_mut().expand_empty_elements = true;
    let mut stack: Vec<String> = Vec::new();
    let mut seen = false;
    loop {
        match xml.read_event().map_err(|_| anyhow::anyhow!(INVALID))? {
            Event::Start(e) => {
                let name = e.local_name();
                ensure!(stack.len() < 64 && name.as_ref().len() <= 256, INVALID);
                let name = std::str::from_utf8(name.as_ref())?.to_ascii_lowercase();
                if stack.is_empty() {
                    ensure!(!seen && name == root, INVALID);
                    seen = true;
                } else if stack.len() == 2 {
                    visit(&stack[1], &name, &e)?;
                }
                stack.push(name)
            }
            Event::End(_) => {
                stack.pop().context(INVALID)?;
            }
            Event::DocType(e) => ensure!(!e.contains(&b'['), "不支持自定义 XML 实体"),
            Event::Eof => break,
            _ => (),
        }
    }
    ensure!(seen && stack.is_empty(), INVALID);
    Ok(())
}

pub(super) fn rootfile(source: &str) -> Result<String> {
    let mut first = None;
    let mut preferred = None;
    children(source, "container", |parent, name, e| {
        if parent == "rootfiles"
            && name == "rootfile"
            && preferred.is_none()
            && let Some(path) = attr(e, b"full-path")?
        {
            let kind = attr(e, b"media-type")?;
            if kind.as_deref() == Some("application/oebps-package+xml") {
                preferred = Some(path)
            } else if first.is_none() {
                first = Some(path)
            }
        }
        Ok(())
    })?;
    let path = preferred.or(first).context("EPUB 没有指定书籍目录")?;
    resolve("", &path)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Html,
    Plain,
}
struct Entry {
    href: String,
    kind: Option<Kind>,
    fallback: Option<String>,
    nav: bool,
}

impl Entry {
    fn from_tag(e: &BytesStart<'_>) -> Result<Self> {
        let href = attr(e, b"href")?.context(INVALID)?;
        let mime = attr(e, b"media-type")?
            .unwrap_or_default()
            .to_ascii_lowercase();
        let path = href
            .split(['?', '#'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let extension = path.rsplit_once('.').map_or("", |(_, ext)| ext);
        let kind = match mime.split(';').next().unwrap_or("").trim() {
            "application/xhtml+xml" | "text/html" => Some(Kind::Html),
            "text/plain" => Some(Kind::Plain),
            "" | "application/octet-stream" | "text/xml" | "application/xml" => match extension {
                "html" | "htm" | "xhtml" | "xht" => Some(Kind::Html),
                "txt" => Some(Kind::Plain),
                _ => None,
            },
            _ => None,
        };
        let nav = attr(e, b"properties")?
            .is_some_and(|values| values.split_ascii_whitespace().any(|v| v == "nav"));
        Ok(Self {
            href,
            kind,
            nav,
            fallback: attr(e, b"fallback")?,
        })
    }
}

pub(super) fn chapters(source: &str, opf: &str) -> Result<Vec<(String, Kind)>> {
    let mut entries = HashMap::new();
    let mut order = Vec::new();
    children(source, "package", |parent, name, e| {
        match (parent, name) {
            ("manifest", "item") => {
                let id = attr(e, b"id")?.context(INVALID)?;
                ensure!(
                    !id.is_empty() && id.len() <= 1024 && entries.len() < MAX_ENTRIES,
                    INVALID
                );
                ensure!(entries.insert(id, Entry::from_tag(e)?).is_none(), INVALID);
            }
            ("spine", "itemref")
                if !attr(e, b"linear")?.is_some_and(|s| s.eq_ignore_ascii_case("no")) =>
            {
                ensure!(order.len() < MAX_ENTRIES, INVALID);
                order.push(attr(e, b"idref")?.context(INVALID)?)
            }
            _ => (),
        }
        Ok(())
    })?;
    ensure!(!order.is_empty(), "EPUB 缺少有效的正文阅读顺序");
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    for first in &order {
        let mut next = Some(first);
        let mut chain = HashSet::new();
        while let Some(id) = next {
            ensure!(
                chain.len() < 32 && chain.insert(id),
                "EPUB 备用章节引用异常"
            );
            let item = entries.get(id).context("EPUB 阅读顺序引用了缺失的章节")?;
            if item.nav {
                break;
            }
            if let Some(kind) = item.kind {
                let path = resolve(opf, &item.href)?;
                // Fragment links into the same XHTML document should not
                // repeat the entire chapter.
                if seen.insert(path.clone()) {
                    result.push((path, kind))
                }
                break;
            }
            next = item.fallback.as_ref();
        }
    }
    Ok(result)
}
