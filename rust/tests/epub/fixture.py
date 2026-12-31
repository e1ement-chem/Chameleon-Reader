"""Regenerate the tiny, self-authored reader fixture. No external resources."""
from html import escape
from pathlib import Path
from urllib.parse import quote
from zipfile import ZIP_DEFLATED, ZIP_STORED, ZipFile, ZipInfo

ROOT = Path(__file__).resolve().parents[1] / "reading"
PARTS = (ROOT / "fixture.txt").read_text(encoding="utf-8").strip().split("\n\n")
PATHS = ["Text/one.xhtml", "Text/old station.xhtml", "Text/三.xhtml"]
TITLES = [part.splitlines()[0] for part in PARTS]
URLS = [quote(name) for name in PATHS]


def page(title, content):
    return (
        '<?xml version="1.0" encoding="UTF-8"?>\n<!DOCTYPE html>\n'
        '<html xmlns="http://www.w3.org/1999/xhtml" '
        'xmlns:epub="http://www.idpf.org/2007/ops" xml:lang="zh-Hans">'
        f"<head><title>{escape(title)}</title></head><body>{content}</body></html>"
    )


def chapter(index):
    title, *lines = PARTS[index].splitlines()
    if not index:
        lines[2:4] = ["<br/>".join(lines[2:4])]
    body = f"<h1>{escape(title)}</h1>" + "".join(f"<p>{line}</p>" for line in lines)
    return page(title, body)


CONTAINER = """<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="EPUB/content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"""
ITEMS = "".join(
    f'<item id="c{i}" href="{URLS[i]}" media-type="application/xhtml+xml"/>'
    for i in (2, 0, 1)
)
SPINE = "".join(f'<itemref idref="c{i}"/>' for i in range(3))
OPF = f"""<?xml version="1.0" encoding="UTF-8"?>
<package version="3.0" unique-identifier="uid" xmlns="http://www.idpf.org/2007/opf">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:identifier id="uid">urn:uuid:9c6d43fa-485f-4805-a443-2826bb307e6f</dc:identifier>
<dc:title>灯塔邮局</dc:title><dc:language>zh-Hans</dc:language>
<meta property="dcterms:modified">2026-12-26T00:00:00Z</meta></metadata>
<manifest><item id="toc" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>{ITEMS}</manifest>
<spine><itemref idref="toc" linear="no"/>{SPINE}</spine></package>"""
LINKS = "".join(
    f'<li><a href="{url}">{escape(title)}</a></li>'
    for url, title in zip(URLS, TITLES, strict=True)
)
NAV = page("目录", f'<nav epub:type="toc"><h1>目录</h1><ol>{LINKS}</ol></nav>')


def write(archive, path, text, compression=ZIP_DEFLATED):
    member = ZipInfo(path, date_time=(2026, 12, 26, 0, 0, 0))
    member.create_system = 0
    member.compress_type = compression
    archive.writestr(member, text.encode("utf-8"))


if __name__ == "__main__":
    with ZipFile(ROOT / "fixture.epub", "w") as book:
        write(book, "mimetype", "application/epub+zip", ZIP_STORED)
        write(book, "META-INF/container.xml", CONTAINER)
        write(book, "EPUB/content.opf", OPF)
        write(book, "EPUB/nav.xhtml", NAV)
        for i in (1, 2, 0):
            write(book, f"EPUB/{PATHS[i]}", chapter(i))
