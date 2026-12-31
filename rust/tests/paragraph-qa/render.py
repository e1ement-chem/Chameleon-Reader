"""Regenerate synthetic pages with isolated, headless Edge. No external assets."""

import argparse
import hashlib
import json
import re
from html import escape
from io import BytesIO
from pathlib import Path

from PIL import Image
from playwright.sync_api import sync_playwright

HERE = Path(__file__).resolve().parent
FONTS = {
    "paper": ("'Microsoft YaHei'", 16, 1350, "#ffffff", "#222831", 1),
    "work": ("Arial,'Microsoft YaHei'", 15, 795, "#ffffff", "#262d39", 1),
    "muted": ("'Segoe UI','Microsoft YaHei'", 14, 715, "#ffffff", "#384457", 0.78),
    "night": ("'Microsoft YaHei'", 16, 858, "#202735", "#e2e8f1", 1),
}
ZOOMS = (1, 1.25, 1.5)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def parts(line):
    return [v for v in re.split(r"(\{[^}]*\}|\[[^\]]*\])", line) if v]


def plain(piece):
    return piece[1:-1] if piece.startswith(("{", "[")) else piece


def styles(name, row):
    if name == "night":
        return "font:400 16px/34px Consolas;color:#78c5f2", "font:700 15px/34px Arial;color:#f4c890"
    if name == "work" and row in (1, 3):
        return "font-family:Arial;font-weight:700;color:#165db2", ""
    return "", ""


def collect():
    groups = {}
    for line in (HERE / "paragraphs.txt").read_text(encoding="utf-8").splitlines():
        if line.startswith("["):
            group = line[1:-1]
            groups[group] = []
            continue
        left, right = map(parts, line.split("|"))
        source, target = ["".join(map(plain, tokens)) for tokens in (left, right)]
        assert len(source) == len(target), (source, target)
        if group != "muted":
            assert list(map(len, left)) == list(map(len, right))
        groups[group].append((source, target, left, right))
    for name in FONTS:
        assert len(groups[name]) == 15
    for index in (0, 1):
        assert len({line[index] for group in groups.values() for line in group}) == 60
    return groups


def capture(browser, group, rows, zoom):
    base, em, width, paper, ink, opacity = FONTS[group]
    page = browser.new_page(viewport={"width": width, "height": 198}, device_scale_factor=zoom)
    key = f"{group}-{round(zoom * 100)}"
    css = (
        "body{margin:0;padding:14px 23px;"
        f"font:400 {em}px/34px {base};color:{ink};background:{paper}"
        "}p{margin:0;white-space:pre;height:34px;"
        f"opacity:{opacity}"
        "}"
    )
    images = {}
    meta = dict(
        id=key,
        group=group,
        scale=zoom,
        paper=list(bytes.fromhex(paper[1:])),
        family=base,
        size=em,
        opacity=opacity,
        rows=[dict(source=r[0], target=r[1], letters=len(r[0])) for r in rows],
    )
    for index, ext in enumerate([".png", ".target.png"]):
        content = ""
        for j, row in enumerate(rows):
            a, b = styles(group, j)
            line = ""
            for p in row[2 + index]:
                fmt = a if p[0] == "{" else b if p[0] == "[" else ""
                s = escape(plain(p))
                line += f'<span style="{fmt}">{s}</span>' if fmt else s
            rule = "font-family:SimSun" if group == "paper" and j in (1, 4) else ""
            content += f'<p style="{rule}"><span>{line}</span></p>'
            meta["rows"][j].update(outer=rule, primary=a, secondary=b)
        html = (
            f'<!doctype html><html lang="zh-CN"><meta charset=utf-8><style>{css}</style>'
            f"<body>{content}</body></html>"
        )
        page.set_content(html)
        dom = page.eval_on_selector_all(
            "p",
            """els=>els.map(p=>[p.textContent,p.getBoundingClientRect().y,
               p.firstElementChild.getBoundingClientRect().right])""",
        )
        png = page.screenshot()
        images[key + ext] = png
        _, h = Image.open(BytesIO(png)).size
        edges = [0, *(int(y * zoom + 0.5) for _, y, _ in dom[1:]), h]
        assert meta.setdefault("bands", edges) == edges
        for j, (s, _, right) in enumerate(dom):
            assert s == rows[j][index]
            assert right <= width - 12, (key, right)
            meta["rows"][j]["target_right" if index else "source_right"] = round(right * zoom, 4)
    page.close()
    return meta, images


def render():
    groups = collect()
    cases, pictures = [], {}
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel="msedge", headless=True)
        for group, rows in groups.items():
            for i, zoom in enumerate(ZOOMS):
                meta, images = capture(browser, group, rows[i * 5 : i * 5 + 5], zoom)
                cases.append(meta)
                pictures.update(images)
        result = dict(edge=browser.version, cases=cases, sha256={k: sha(v) for k, v in pictures.items()})
        browser.close()
    return result, pictures


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--freeze", action="store_true", help="initial creation only")
    args = parser.parse_args()
    manifest = HERE / "cases.json"
    result, pictures = render()
    if args.freeze:
        if manifest.exists():
            raise FileExistsError("The first sample set is already frozen")
        for key, raw in pictures.items():
            (HERE / key).write_bytes(raw)
        manifest.write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    else:
        assert json.loads(manifest.read_text(encoding="utf-8")) == result
        for key, raw in pictures.items():
            assert (HERE / key).read_bytes() == raw
    print(len(pictures), "images", result["edge"], sha(manifest.read_bytes().replace(b"\r\n", b"\n")))
