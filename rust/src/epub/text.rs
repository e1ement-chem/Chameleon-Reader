//! Streaming plain text extraction. Never resolve links, external entities,
//! stylesheets, scripts or embedded objects.
use anyhow::{Context, Result, ensure};
use quick_xml::{
    Reader,
    escape::resolve_predefined_entity,
    events::{BytesStart, Event},
};
use std::io::BufRead;

const INVALID: &str = "EPUB 章节标记不完整或格式不正确";
const MAX_DEPTH: usize = 128;

#[derive(Default)]
struct Text {
    value: String,
    space: bool,
    wrap: bool,
}

impl Text {
    fn line(&mut self, force: bool) {
        self.space = false;
        self.wrap = false;
        if !self.value.is_empty()
            && (!self.value.ends_with('\n') || force && !self.value.ends_with("\n\n"))
        {
            self.value.push('\n')
        }
    }

    fn add(&mut self, s: &str, pre: bool) {
        if pre {
            self.value.push_str(s);
            return;
        }
        for ch in s.chars() {
            if matches!(ch, '\u{feff}' | '\u{200b}' | '\u{ad}') {
                continue;
            }
            if ch.is_ascii_whitespace() || ch == '\u{a0}' {
                self.space = true;
                self.wrap |= matches!(ch, '\r' | '\n');
                continue;
            }
            if self.space
                && let Some(prev) = self.value.chars().next_back()
                && !prev.is_whitespace()
                && !(self.wrap && crate::fitting::wide(prev) && crate::fitting::wide(ch))
            {
                self.value.push(' ')
            }
            self.space = false;
            self.wrap = false;
            self.value.push(ch)
        }
    }
}

fn block(name: &str) -> bool {
    matches!(
        name,
        "p" | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "div"
            | "blockquote"
            | "li"
            | "ul"
            | "ol"
            | "section"
            | "article"
            | "pre"
            | "main"
            | "aside"
            | "header"
            | "footer"
            | "figure"
            | "figcaption"
            | "hr"
            | "dt"
            | "dd"
            | "tr"
            | "table"
            | "address"
    )
}

fn void(name: &str) -> bool {
    matches!(
        name,
        "br" | "hr"
            | "img"
            | "area"
            | "link"
            | "meta"
            | "wbr"
            | "source"
            | "input"
            | "base"
            | "embed"
            | "col"
            | "track"
            | "param"
    )
}

fn hidden(name: &str, e: &BytesStart<'_>) -> Result<bool> {
    if matches!(
        name,
        "head"
            | "title"
            | "script"
            | "noscript"
            | "style"
            | "template"
            | "nav"
            | "svg"
            | "object"
            | "iframe"
            | "video"
            | "audio"
            | "canvas"
            | "rt"
            | "rp"
            | "rtc"
    ) {
        return Ok(true);
    }
    for (i, a) in e.html_attributes().enumerate() {
        ensure!(i < 128, INVALID);
        let Ok(a) = a else { continue };
        if a.key.as_ref().eq_ignore_ascii_case(b"hidden") {
            return Ok(true);
        }
        let value = std::str::from_utf8(&a.value)?.trim();
        match a.key.as_ref().to_ascii_lowercase().as_slice() {
            b"aria-hidden" if value.eq_ignore_ascii_case("true") => return Ok(true),
            b"role" if value == "doc-pagebreak" => return Ok(true),
            b"epub:type"
                if value
                    .split_ascii_whitespace()
                    .any(|v| matches!(v, "toc" | "pagebreak")) =>
            {
                return Ok(true);
            }
            b"style" => {
                for rule in value.split(';') {
                    if let Some((key, value)) = rule.split_once(':') {
                        let value = value.split('!').next().unwrap_or("").trim();
                        if key.trim().eq_ignore_ascii_case("display")
                            && value.eq_ignore_ascii_case("none")
                            || key.trim().eq_ignore_ascii_case("visibility")
                                && value.eq_ignore_ascii_case("hidden")
                        {
                            return Ok(true);
                        }
                    }
                }
            }
            _ => (),
        }
    }
    Ok(false)
}

struct Element {
    name: String,
    hidden: bool,
    pre: bool,
}

// A raw '<' in a legacy HTML comparison can otherwise consume the closing
// tag as part of a bogus XML element. Leave the closing tag for the reader
// to process, and never interpret anything in the raw-text region.
fn skip_raw_text(xml: &mut Reader<&[u8]>, name: &[u8]) -> Result<()> {
    let source = *xml.get_ref();
    let mut pos = 0;
    while let Some(n) = source[pos..].iter().position(|&ch| ch == b'<') {
        pos += n;
        let tail = &source[pos..];
        if tail.starts_with(b"<![CDATA[") {
            let end = tail.windows(3).position(|w| w == b"]]>").context(INVALID)?;
            pos += end + 3;
            continue;
        }
        if let Some(rest) = tail.strip_prefix(b"</")
            && rest.len() > name.len()
            && rest[..name.len()].eq_ignore_ascii_case(name)
            && rest[name.len()..].trim_ascii_start().starts_with(b">")
        {
            xml.stream().consume(pos);
            return Ok(());
        }
        pos += 1;
    }
    anyhow::bail!(INVALID)
}

pub(super) fn extract(source: &str) -> Result<String> {
    let mut xml = Reader::from_str(source);
    // Permit ordinary HTML void tags and legacy unquoted attributes. Bound
    // our own element stack independently of XML well-formedness.
    let cfg = xml.config_mut();
    cfg.allow_unmatched_ends = true;
    cfg.check_end_names = false;
    cfg.allow_dangling_amp = true;
    let mut parents = Vec::<Element>::new();
    let mut text = Text::default();
    let mut body = false;
    loop {
        let invisible = parents.last().is_some_and(|e| e.hidden);
        let pre = parents.last().is_some_and(|e| e.pre);
        let event = xml.read_event().map_err(|_| anyhow::anyhow!(INVALID))?;
        let empty = matches!(event, Event::Empty(_));
        match event {
            Event::Start(e) | Event::Empty(e) => {
                let key = e.local_name();
                ensure!(e.name().as_ref().len() <= 256, INVALID);
                let name = std::str::from_utf8(key.as_ref())?.to_ascii_lowercase();
                if !empty && matches!(name.as_str(), "script" | "style") {
                    skip_raw_text(&mut xml, e.name().as_ref())?;
                }
                if name == "body" && !body && !invisible {
                    text = Text::default();
                    body = true;
                }
                if matches!(name.as_str(), "p" | "li")
                    && parents.last().is_some_and(|e| e.name == name && !e.hidden)
                {
                    parents.pop();
                }
                let hidden = invisible || hidden(&name, &e)?;
                if !hidden {
                    if name == "br" || block(&name) {
                        text.line(name == "br")
                    } else if matches!(name.as_str(), "td" | "th") {
                        text.space = true
                    }
                }
                if !empty && !void(&name) {
                    ensure!(parents.len() < MAX_DEPTH, "EPUB 章节嵌套层级过多");
                    parents.push(Element {
                        pre: pre || name == "pre",
                        name,
                        hidden,
                    })
                }
            }
            Event::End(e) => {
                let key = e.local_name();
                ensure!(key.as_ref().len() <= 256, INVALID);
                if let Some(index) = parents
                    .iter()
                    .rposition(|p| p.name.as_bytes().eq_ignore_ascii_case(key.as_ref()))
                {
                    let node = &parents[index];
                    if node.name == "body" && body {
                        break;
                    }
                    if !node.hidden && block(&node.name) {
                        text.line(false)
                    }
                    parents.truncate(index)
                }
            }
            Event::Text(s) if !invisible => text.add(&s.decode()?, pre),
            Event::CData(s) if !invisible => text.add(&s.decode()?, pre),
            Event::GeneralRef(e) if !invisible => {
                ensure!(e.len() <= 128, INVALID);
                if let Some(ch) = e.resolve_char_ref().context(INVALID)? {
                    text.add(ch.encode_utf8(&mut [0; 4]), pre)
                } else {
                    let name = e.decode()?;
                    if let Some(value) = resolve_predefined_entity(&name) {
                        text.add(value, pre)
                    } else {
                        text.add(&format!("&{name};"), pre)
                    }
                }
            }
            Event::DocType(e) => ensure!(!e.contains(&b'['), "不支持自定义 XML 实体"),
            Event::Eof => break,
            _ => (),
        }
    }
    Ok(text.value)
}
