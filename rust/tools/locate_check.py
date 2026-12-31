"""Move, resize, change or duplicate a panel in synthetic window images.
No screen or process capture. The Rust matcher does not get the answer keys.
"""

from __future__ import annotations

import json
import subprocess
import tempfile
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "reports"
DIMS = (1450, 760)
BASE = ROOT / "assets/example.png"
TITLE = "研发工作区"
FONT = "C:/Windows/Fonts/msyh.ttc"


def screen():
    im = Image.new("RGB", DIMS, "#f5f7f9")
    d = ImageDraw.Draw(im)
    d.rectangle((0, 0, 1449, 55), fill="#fff")
    d.text((22, 13), TITLE, font=ImageFont.truetype(FONT, 19), fill="#073633")
    d.rounded_rectangle((1220, 9, 1428, 44), radius=8, fill="#ecf3fa")
    d.text((1236, 15), "查找文件", font=ImageFont.truetype(FONT, 14), fill="#8291a0")
    d.rounded_rectangle((34, 591, 705, 736), radius=8, fill="#fff")
    for i, name in enumerate(["团队日历", "最近文档", "上周计划", "近期完成的项目与进展"]):
        d.text((60, 609 + i * 27), name, font=ImageFont.truetype(FONT, 14), fill="#728498")
    return im


def transform(im, x, y, what, scale, rows=5):
    w, h = round(what.width * scale), round(what.height * scale)
    d = ImageDraw.Draw(im)
    d.rounded_rectangle((x - 5, y - 5, x + w + 5, y + h + 5), 10, fill="white")
    picture = what.resize((w, h), Image.Resampling.LANCZOS)
    if rows < 5:
        cut = round((15 + 30 * rows) * scale)
        picture.paste("white", (0, cut, w, h))
    im.paste(picture, (x, y))
    return [x, y, w, h]


def score(a, b):
    x, y, w, h = a
    r, s, u, v = b
    inter = max(0, min(x + w, r + u) - max(x, r)) * max(0, min(y + h, s + v) - max(y, s))
    return inter / (w * h + u * v - inter) if inter else 0.0


def run():
    subprocess.run(
        ["cargo", "build", "--locked", "--offline", "--release", "--example", "locate"],
        cwd=ROOT,
        check=True,
    )
    source = Image.open(BASE).convert("RGB")
    other = Image.open(ROOT / "assets/example_target.png").convert("RGB")
    fixtures = []
    with tempfile.TemporaryDirectory(prefix="chameleon-locate-") as folder:
        folder = Path(folder)

        def add(name, im, box, expected):
            path = folder / f"{len(fixtures)}.png"
            im.save(path)
            fixtures.append((name, path, box, expected))

        for i, scale in enumerate([1.0, 1.0, 1.0625, 1.1, 1.25, 1.5, 0.875, 0.75, 1.375, 1.65]):
            win = screen()
            x, y = [
                (426, 104),
                (806, 273),
                (256, 364),
                (604, 234),
                (152, 240),
                (485, 131),
                (742, 229),
                (927, 287),
                (41, 272),
                (276, 210),
            ][i]
            box = transform(win, x, y, source, scale)
            add(f"move-{i}", win, box, "automatic")
        for i, scale in enumerate([1.0, 1.25, 1.5, 0.9]):
            win = screen()
            box = transform(win, 279 + i * 56, 113 + i * 37, other, scale)
            add(f"changed-{i}", win, box, "automatic")
        for i in range(3):
            win = screen()
            box = transform(win, 60, 130, source, 1.0)
            transform(win, 788, 126 + i * 96, source, 1.0)
            add(f"duplicates-{i}", win, box, "confirm")
        for n in (1, 2):
            win = screen()
            box = transform(win, 351, 130, source, 1.0, n)
            add(f"partial-{n}", win, box, "confirm")
        add("absent", screen(), [0, 0, 0, 0], "confirm")
        add("blank", Image.new("RGB", DIMS, "white"), [0, 0, 0, 0], "confirm")
        command = [
            ROOT / "target/release/examples/locate.exe",
            BASE,
            *[path for _, path, _, _ in fixtures],
        ]
        rows = json.loads(subprocess.check_output(command, cwd=ROOT))
        for metric, (name, path, truth, expected) in zip(rows, fixtures, strict=True):
            pred = metric["proposed"]
            area = pred["area"]
            rect = [area[k] for k in ("x", "y", "w", "h")]
            iou = score(rect, truth)
            ok = (
                (pred["confident"] and iou >= 0.92) if expected == "automatic" else not pred["confident"]
            )
            metric.update(case=name, expected=expected, correct=ok, truth=truth, iou=iou)
            print(
                f"{name:17} {pred['confident']!s:5} {pred['score']:.3f} {pred['matched']} {iou:.3f}  {rect} {'OK' if ok else 'FAIL'}"
            )
            if name == "changed-2":
                demo = Image.open(path).convert("RGB")
                d = ImageDraw.Draw(demo)
                x, y, w, h = rect
                d.rounded_rectangle((x - 2, y - 2, x + w + 2, y + h + 2), 6, outline="#05755e", width=3)
                d.rounded_rectangle((x, y - 37, x + 231, y - 4), 7, fill="#05755e")
                d.text(
                    (x + 10, y - 33),
                    "根据行框和间距重新定位",
                    font=ImageFont.truetype(FONT, 16),
                    fill="white",
                )
                d.rectangle((24, 40, 24 + source.width, 40 + source.height), outline="#a65f15", width=2)
                d.text((36, 59), "原坐标", font=ImageFont.truetype(FONT, 16), fill="#a65f15")
                demo.save(OUT / "locate.png")
        result = dict(
            synthetic=True,
            uses_screen=False,
            correct=sum(r["correct"] for r in rows),
            total=len(rows),
            median_search_ms=sorted(m["search_ms"] for m in rows)[len(rows) // 2],
            correct_auto=sum(r["correct"] and r["expected"] == "automatic" for r in rows),
            safe_confirmation=sum(r["correct"] and r["expected"] == "confirm" for r in rows),
            rows=rows,
        )
        (OUT / "locate.json").write_text(
            json.dumps(result, ensure_ascii=False, indent=2), encoding="utf8"
        )
        return result["correct"] == result["total"]


if __name__ == "__main__":
    raise SystemExit(0 if run() else 1)
