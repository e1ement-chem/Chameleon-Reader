//! Self-contained EPUBs generated entirely from synthetic strings in memory.
use super::*;
use std::io::{Cursor, Write};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

const CONTAINER: &str = r#"<?xml version="1.0"?>
<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
 <rootfiles>
  <rootfile full-path="OPS/pkg/content.opf" media-type="application/oebps-package+xml"/>
 </rootfiles>
</container>"#;
const SIMPLE: &str = r#"<package><manifest>
 <item id="a" href="a.xhtml" media-type="application/xhtml+xml"/>
 </manifest><spine><itemref idref="a"/></spine></package>"#;

#[test]
fn three_chapter_epub_matches_the_reader_fixture_exactly() {
    let bytes = include_bytes!("../reading/fixture.epub");
    let expected = reader::decode(include_bytes!("../reading/fixture.txt")).unwrap();
    let actual = decode(bytes).unwrap();
    assert_eq!(actual, expected);
    assert_eq!(actual.split("\n\n").count(), 3);
}

fn archive(parts: &[(&str, &[u8])]) -> Vec<u8> {
    let mut z = ZipWriter::new(Cursor::new(Vec::new()));
    for (i, (path, bytes)) in parts.iter().enumerate() {
        let method = if i == 0 {
            CompressionMethod::Stored
        } else {
            CompressionMethod::Deflated
        };
        z.start_file(
            *path,
            SimpleFileOptions::default().compression_method(method),
        )
        .unwrap();
        z.write_all(bytes).unwrap()
    }
    z.finish().unwrap().into_inner()
}
fn package(opf: &str, extra: &[(&str, &[u8])]) -> Vec<u8> {
    let mut parts = vec![
        ("mimetype", b"application/epub+zip".as_slice()),
        ("META-INF/container.xml", CONTAINER.as_bytes()),
        ("OPS/pkg/content.opf", opf.as_bytes()),
    ];
    parts.extend_from_slice(extra);
    archive(&parts)
}
fn one(body: &str) -> Result<String> {
    decode(&package(SIMPLE, &[("OPS/pkg/a.xhtml", body.as_bytes())]))
}

#[test]
fn follows_spine_instead_of_zip_or_manifest_order() {
    let opf = r#"<opf:package xmlns:opf="http://www.idpf.org/2007/opf" version="3.0">
       <opf:metadata><title>书目信息</title></opf:metadata>
       <opf:manifest>
        <opf:item id="second" href="../Text/part%202.xhtml#start" media-type="application/xhtml+xml" />
        <opf:item id="unused" href="images/cover.png" media-type="image/png" />
        <opf:item id="first" href="..\Text\%E4%B8%80%26A.xhtml" media-type="application/xhtml+xml" />
        <opf:item id="again" href="../Text/part%202.xhtml#end" media-type="application/xhtml+xml" />
        <opf:item id="nav" href="toc.xhtml" properties="nav scripted" media-type="application/xhtml+xml" />
        <opf:item id="note" href="answers.xhtml" media-type="application/xhtml+xml"/>
       </opf:manifest>
       <opf:spine>
        <opf:itemref idref="nav" />
        <opf:itemref idref="first" />
        <opf:itemref idref="note" linear="no" />
        <opf:itemref idref="second" />
        <opf:itemref idref="again" />
       </opf:spine>
       </opf:package>"#;
    let first = r#"<!DOCTYPE html><html xmlns="http://www.w3.org/1999/xhtml">
      <head><title>不要重复这个标题</title><script src="https://example.invalid/ignored.js"/></head>
      <body>
        <h1>第一章　雨后</h1>
        <p>窗前的<em>树叶</em>上，<ruby>露<rt>lù</rt></ruby>珠闪闪。</p>
        <p>A &amp; B&nbsp;<b>Chapter</b> &#x32;<br/>第二行</p>
        <nav>回到目录</nav><p hidden="hidden">不显示</p>
        <script><![CDATA[document.write("不执行")]]></script>
      </body></html>"#;
    let second = r#"<html><body><h2>第二章</h2><p>迎风，
       走过长街&hellip;</p><p>Quiet
       evening</p></body></html>"#;
    let input = package(
        opf,
        &[
            ("OPS/Text/part 2.xhtml", second.as_bytes()),
            ("OPS/Text/一&A.xhtml", first.as_bytes()),
        ],
    );
    assert_eq!(
        decode(&input).unwrap(),
        "第一章　雨后\n窗前的树叶上，露珠闪闪。\nA & B Chapter 2\n第二行\n\n第二章\n迎风，走过长街…\nQuiet evening"
    );
}

#[test]
fn legacy_markup_and_encoded_references_are_read_without_active_content() {
    let text = one(r#"<HTML><head><style>body{color:red}</style></head>
     <BODY><div><p>风从北方来<br>灯在桥下亮
     <p>Rain & snow <a href="https://example.invalid/read">outside</a>.</div>
     <p style=" DISPLAY : none !important">隐藏</p><span aria-hidden=true>隐藏</span>
     <section epub:type="pagebreak">13</section>
     <svg><text>图上的字</text></svg>
     <p>花&#24320;了 &mdash; spring!</p><hr>
     <pre>  一行
   两行</pre>
     <table><tr><td>北</td><td>南</td></tr><tr><td>东</td><td>西</td></tr></table>
     </BODY><script>ignored</script></HTML>"#)
    .unwrap();
    assert_eq!(
        text,
        "风从北方来\n灯在桥下亮\nRain & snow outside.\n花开了 — spring!\n  一行\n   两行\n北 南\n东 西"
    );
}

#[test]
fn accepts_plain_utf16_and_document_fallback() {
    let opf = r#"<package><manifest>
        <item id="x" href="picture.svg" media-type="image/svg+xml" fallback="y"/>
        <item id="y" href="../part%23two.txt?rev=1#start" media-type="text/plain"/>
     </manifest><spine><itemref idref="x"/></spine></package>"#;
    let bytes: Vec<u8> = std::iter::once(0xfeffu16)
        .chain("第三章\r\n这是\t正文".encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect();
    assert_eq!(
        decode(&package(opf, &[("OPS/part#two.txt", &bytes)])).unwrap(),
        "第三章\n这是  正文"
    );
}

#[test]
fn paths_are_book_relative_and_cannot_leave_the_container() {
    assert_eq!(
        container::resolve("pkg/Books/item.opf", "../Text/./a%20b.xhtml#c").unwrap(),
        "pkg/Text/a b.xhtml"
    );
    for href in [
        "../../secret",
        "%2e%2e/%2e%2e/a",
        "%2Foutside",
        "//example.invalid/book",
        "https://example.invalid/chapter",
        "file:///c:/book",
        "C:\\book",
        "%5c%5cserver",
        "a%00b",
    ] {
        assert!(container::resolve("OPS/book.opf", href).is_err(), "{href}")
    }
    let malicious = package(SIMPLE, &[("../a.xhtml", b"<p>bad</p>")]);
    assert!(decode(&malicious).is_err());
    let remote = SIMPLE.replace("a.xhtml", "https://example.invalid/chapter");
    assert!(decode(&package(&remote, &[])).is_err());
}

#[test]
fn protected_content_is_reported_without_decryption() {
    let guarded = package(
        SIMPLE,
        &[
            ("OPS/pkg/a.xhtml", b"<p>unused</p>"),
            ("META-INF/encryption.xml", b"<encryption/>"),
        ],
    );
    assert!(decode(&guarded).unwrap_err().to_string().contains("未加密"));
    let mut flagged = package(SIMPLE, &[("OPS/pkg/a.xhtml", b"<p>unused</p>")]);
    let central = flagged
        .windows(4)
        .rposition(|m| m == b"PK\x01\x02")
        .unwrap();
    flagged[central + 8] |= 1;
    assert!(decode(&flagged).unwrap_err().to_string().contains("未加密"));
}

#[test]
fn malformed_and_empty_books_are_errors() {
    assert!(decode(b"").is_err());
    assert!(decode(b"not epub").is_err());
    assert!(decode(&archive(&[("mimetype", b"application/epub+zip")])).is_err());
    assert!(decode(&package(SIMPLE, &[])).is_err());
    assert!(one("<html><body><img src='cover.jpg' alt='image'/></body></html>").is_err());
    assert!(one("<!DOCTYPE html [<!ENTITY name 'xx'>]><html><body>&name;</body></html>").is_err());
    assert!(decode(&package("<package><manifest/></package>", &[])).is_err());
    let looped = r#"<package><manifest>
      <item id="a" href="a.svg" fallback="b"/><item id="b" href="b.svg" fallback="a"/>
      </manifest><spine><itemref idref="a"/></spine></package>"#;
    assert!(decode(&package(looped, &[])).is_err());
    let long = "<section>".repeat(200) + "text";
    assert!(one(&long).is_err());
}

#[test]
fn entry_limits_and_invalid_sizes_are_enforced() {
    let mut data = package(SIMPLE, &[("OPS/pkg/a.xhtml", b"<p>sample</p>")]);
    let mut book = container::Book::open(&data).unwrap();
    assert!(book.read("OPS/pkg/a.xhtml", 4).is_err());
    let central = data.windows(4).rposition(|m| m == b"PK\x01\x02").unwrap();
    data[central + 24..central + 28].copy_from_slice(&2u32.to_le_bytes());
    assert!(decode(&data).is_err());
    data[central + 24..central + 28].copy_from_slice(&(MAX_CHAPTER as u32 + 1).to_le_bytes());
    assert!(decode(&data).is_err());
    let too_many = (MAX_ENTRIES + 1) as u16;
    let end = data.len() - 22;
    data[end + 8..end + 10].copy_from_slice(&too_many.to_le_bytes());
    data[end + 10..end + 12].copy_from_slice(&too_many.to_le_bytes());
    assert!(decode(&data).is_err());
}

#[test]
fn scripts_and_inline_css_never_leak_into_chapters() {
    let source = r#"<!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.1//EN" "https://example.invalid/no.dtd">
        <html><body><h1>第二节</h1><script>if (n < 3) go();</script>
        <style>.a {display:none}</style><p>上半段</p>
        <div STYLE="visibility:hidden">隐藏</div>
        <p>下半段<span hidden>隐藏</span>。</p>
        <img src="file:///does-not-exist.png"></body></html>"#;
    assert_eq!(one(source).unwrap(), "第二节\n上半段\n下半段。");
}

#[test]
fn consumes_stored_members_and_checks_crc() {
    let mut z = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, body) in [
        ("META-INF/container.xml", CONTAINER),
        ("OPS/pkg/content.opf", SIMPLE),
        ("OPS/pkg/a.xhtml", "<p>original</p>"),
    ] {
        z.start_file(
            name,
            SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
        )
        .unwrap();
        z.write_all(body.as_bytes()).unwrap();
    }
    let mut data = z.finish().unwrap().into_inner();
    assert_eq!(decode(&data).unwrap(), "original");
    let pos = data.windows(8).position(|w| w == b"original").unwrap();
    data[pos] = b'x';
    assert!(decode(&data).is_err());
}

#[test]
fn supports_namespaced_xhtml_bom_and_legacy_latin_entities() {
    let xml = r#"<x:html xmlns:x="http://www.w3.org/1999/xhtml"><x:head><x:title>书名</x:title></x:head>
       <x:body><x:h2>序</x:h2><x:p><![CDATA[3 < 5]]> &eacute; &copy; &amp; &#x1f4d6;</x:p></x:body></x:html>"#;
    let encoded: Vec<u8> = std::iter::once(0xfeffu16)
        .chain(xml.encode_utf16())
        .flat_map(u16::to_be_bytes)
        .collect();
    let path = SIMPLE.replace("a.xhtml", "a&amp;b.xhtml");
    assert_eq!(
        decode(&package(&path, &[("OPS/pkg/a&b.xhtml", &encoded)])).unwrap(),
        "序\n3 < 5 é © & 📖"
    );
}
