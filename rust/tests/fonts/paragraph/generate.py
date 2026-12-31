"""Recreate the six paired local Edge fixtures without rewriting the originals.

Run from the repository root, passing a new temporary directory.
    python rust/tests/fonts/paragraph/generate.py work/paragraph-review
Requires local Edge and Python Playwright. The Rust benchmark uses the frozen
PNGs in this directory directly, without Python, a desktop, or a browser.
"""
import argparse
import html
import json
from pathlib import Path
from tempfile import TemporaryDirectory

from playwright.sync_api import sync_playwright

HOME = Path(__file__).resolve().parent
SOURCE = [
"几个年轻人提前到达会场，帮忙把桌子上的资料按照部门和日期重新整理了一遍。",
"他放下手中的铅笔，仔细看了看墙上的日历，转身向走廊尽头的办公室走去。",
"姐姐回到家时，山后的太阳已经落下，窗外那条石板路上还有三三两两的行人。",
"楼下的工作人员打来电话，说是下午寄出的文件已经送到对方手中了。",
"薄雾从河水上方渐渐散去，远处的小船顺着水流转了个弯，不见了踪影。",
"我把今天需要处理的几件事情一一记在纸上，随后打开电脑检查昨天的进度。",
]
REPLACEMENT = [
"清晨的第一缕阳光映在深蓝色的水面，湖边的风也慢慢停了下来。",
"雨丝落在窗沿上，远处传来了清脆的钟声。",
"他小心地关好房门，沿着那条熟悉的林间小路继续向前走去。",
"年轻的旅人手里握着一张已经泛黄的地图。",
"她把一本书放在长椅旁，抬头望着树梢上的小鸟。",
"天边的云彩散开了，山脚下那座小镇也渐渐亮起了灯。",
]

PROFILES = [
    ("yahei17", "Microsoft YaHei", 1, 17, ""),
    ("deng17", "DengXian", 1.0625, 16, ""),
    ("simsun18", "SimSun", 1.25, 15, ""),
    ("gray17", "Microsoft YaHei", 1.0625, 16, "opacity:.88"),
    ("web18", "NotoWeb", 1.25, 15, ""),
    ("spaced16", "Microsoft YaHei", 1, 16, "letter-spacing:.5px"),
]


def generate(output):
    output.mkdir(parents=True, exist_ok=False)
    noto = HOME.parents[2] / "assets/NotoSansSC.ttf"
    groups = []
    with sync_playwright() as p, TemporaryDirectory(dir=output) as scratch:
        browser = p.chromium.launch(channel="msedge", headless=True,
                                    args=["--disable-background-networking"])
        print("Edge", browser.version)
        for stem, family, scale, size, extra in PROFILES:
            page = browser.new_page(viewport={"width": 920, "height": 40 * len(SOURCE)},
                                    device_scale_factor=scale)
            page.context.set_offline(True)
            for strings, suffix in [(SOURCE, ""), (REPLACEMENT, ".target")]:
                lines = "".join("<div>" + html.escape(s) + "</div>" for s in strings)
                markup = (
                    f'<!doctype html><html lang="zh-CN"><meta charset=utf-8><style>'
                    f'@font-face{{font-family:NotoWeb;src:url("{noto.as_uri()}");font-weight:100 900;}}'
                    f'body{{margin:0;background:#fff;color:#192631}}'
                    f'div{{height:40px;line-height:40px;padding-left:20px;font-family:"{family}";'
                    f'font-weight:400;font-size:{size}px;white-space:nowrap;{extra}}}'
                    f'</style><body>{lines}</body></html>'
                )
                doc = Path(scratch) / "sample.html"
                doc.write_text(markup, "utf8")
                page.goto(doc.as_uri())
                page.evaluate("document.fonts.ready")
                name = f"{stem}{suffix}.png"
                page.screenshot(path=output / name)
                state = "identical" if (output / name).read_bytes() == (HOME / name).read_bytes() else "changed"
                print(name, state)
            page.close()
            rows = [dict(source=source, replacement=target, y=round(i*40*scale),
                         end=round((i+1)*40*scale), style=family)
                    for i, (source, target) in enumerate(zip(SOURCE, REPLACEMENT, strict=True))]
            groups.append(dict(stem=stem, rows=rows))
        browser.close()
    (output / "manifest.json").write_text(json.dumps(groups, ensure_ascii=False, indent=2), "utf8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    generate(parser.parse_args().directory.resolve())
