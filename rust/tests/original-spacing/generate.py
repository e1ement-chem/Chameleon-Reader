"""Render new synthetic originals with Edge in an offline, headless context."""

import argparse
import json
from html import escape
from pathlib import Path

from playwright.sync_api import sync_playwright

ROWS = [
    ("Microsoft YaHei", 16, 0.3, 36, "早晨的第一班列车已经到站，乘客正在有序下车。"),
    ("Microsoft YaHei", 20, -0.25, 8, "下午四点以后，值班人员将逐一检查各个房间。"),
    ("Microsoft YaHei UI", 17, 0.6, 12, "第27条  需要复核的项目将在周四发往南区。"),
    ("DengXian", 18, -0.4, 25, "09:35　通知：会议室临时改为三楼的多功能厅"),
    ("Microsoft YaHei", 15, 1.25, 5, "小山村口，一排排白杨树在傍晚的风中轻轻摇动"),
    ("Microsoft YaHei", 16, 0.32, 37, "「春天的故事」将于2027年四月送到城市图书馆"),
    ("SimSun", 18, 0.5, 8, "山下一片一片的稻田已经变成了金黄色。"),
    ("Microsoft YaHei", 19, -0.6, 11, "高高低低的屋檐下，几只小燕子正在低声呢喃。"),
]


def generate(out):
    out.mkdir(parents=True, exist_ok=False)
    frames = []
    with sync_playwright() as p:
        browser = p.chromium.launch(
            channel="msedge", headless=True, args=["--disable-background-networking"]
        )
        for scale in (1, 1.0625, 1.25, 1.5):
            page = browser.new_page(
                viewport={"width": 540, "height": 48 * len(ROWS)},
                offline=True,
                device_scale_factor=scale,
            )
            html = '<!doctype html><meta charset="utf-8"><style>body{margin:0;background:white;color:#1f2329}div{height:48px;white-space:pre}</style>'
            rows = []
            for i, (family, size, track, indent, text) in enumerate(ROWS):
                html += f"<div style=\"font:400 {size}px/48px '{family}';padding-left:{indent}px;letter-spacing:{track}px\">{escape(text)}</div>"
                rows.append(
                    dict(
                        source=text,
                        css_em=size,
                        css_spacing=track,
                        family=family,
                        top=round(i * 48 * scale),
                        end=round((i + 1) * 48 * scale),
                    )
                )
            page.set_content(html)
            page.evaluate("document.fonts.ready")
            assert page.evaluate("document.documentElement.scrollWidth<=540")
            stem = f"line-{scale}"
            page.screenshot(path=out / f"{stem}.source.png")
            frames.append(dict(stem=stem, scale=scale, rows=rows))
            page.close()
        version = browser.version
        browser.close()
    (out / "manifest.json").write_text(
        json.dumps(dict(browser=version, frames=frames), indent=2, ensure_ascii=False) + "\n", "utf8"
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    generate(parser.parse_args().output.resolve())
