"""Regenerate independent local Edge fixtures in a new directory.

From the project root run python rust/tests/spacing/generate.py work/edge-spacing.
Requires Playwright and local Microsoft Edge. No desktop input or network I/O.
"""

import argparse
import json
from html import escape
from pathlib import Path

from playwright.sync_api import sync_playwright

PAIRS = {
    "body": (
        "傍晚的风穿过了街角那座绿色的钟楼吹到岸边的长椅上",
        "屋檐上的积雪在午后阳光下慢慢消融了远处传来几声清脆的鸟鸣",
    ),
    "short": ("请确认会议日程已更新", "我走向湖边那座小小的石桥听见远方的火车驶过树林"),
    "punctuation": (
        "《工作周报》里提到，明天将增加两项新任务。",
        "《岛上的风》写道，来年要再去看一次潮汐。",
    ),
    "quotes": ("“这份资料很重要，”他说，“记得留下原件。”", "“天色渐渐暗了，”我说，“我们回家吧。”"),
    "digits": (
        "2026年春季办公用品已入库，详情见附表。",
        "春日里的桃花开了，窗台上一盆兰花也发出了新芽。",
    ),
    "mixed": ("第18期工作简报计划于周五发送给全体同事", "第76章安静的小巷尽头新开了一家面包店"),
    "space": ("下午会议开始前　记得提前确认参加人员", "远处的湖面上　还有一些小船顺流而下"),
}
# Scenario, family, CSS em, CSS letter-spacing, left padding, text indent.
ROWS = [
    ("body", "Microsoft YaHei", 16, 0.3, 9, 0),
    ("body", "Microsoft YaHei", 16, 0.3, 9, 32),
    ("short", "Microsoft YaHei", 16, 0.3, 13, 0),
    ("quotes", "Microsoft YaHei", 16, 0.3, 7, 32),
    ("digits", "Microsoft YaHei", 16, 0.3, 21, 0),
    ("mixed", "Microsoft YaHei", 16, 0.3, 17, 8),
    ("punctuation", "Microsoft YaHei", 20, -0.25, 9, 40),
    ("body", "Microsoft YaHei", 17, 0.25, 12, 0),
    ("body", "DengXian", 15, 0.125, 18, 15),
    ("body", "Microsoft YaHei", 16, 0, 11, 0),
    ("body", "Microsoft YaHei", 15.5, 0.4, 10.5, 0),
    ("body", "Microsoft YaHei", 18, -0.15, 18.25, 0),
    ("space", "Microsoft YaHei", 16, 0.3, 13, 0),
]
SCALES = [1, 1.0625, 1.25, 1.5, 2]
WIDTH = 764
HEIGHT = 48
EXTRA_SCALES = [0.9, 1.1, 1.125, 1.375, 1.75, 2.25]
EXTRA_PAIRS = {
    "body": (
        "清早的晨光照进办公室卷帘外面一片树叶轻轻飘落下来",
        "中午院子里的雨水终于干了刚刚来访的顾客拿起背包走上台阶",
    ),
    "short": ("班次临时调整详情见通知", "他转过身朝着站台看去和自行车擦肩而过的人正挥手招呼"),
    "punctuation": (
        "（第一阶段）资料整理完毕，预计周三送达。",
        "那一夜风忽然安静下来，屋子里只有炉火的声音。",
    ),
    "quotes": (
        "「关于发布计划的补充意见」今天已经传给各组",
        "天气转凉以后，街边的晚桂反而开得更加热闹。",
    ),
    "digits": ("计划11月中旬召开第二次例行交流会", "陌生少年从书架前转过身来，朝窗外望了一眼。"),
    "numbered": ("（12）文案准备工作将于本月底开始", "脚下的小河穿过树林，奔向远方看不见的大海。"),
    "time": ("14:15开始交流发言及小组讨论", "我在公园里的小木椅旁停下脚步，望向对岸。"),
    "space": ("上午例行检查结束后　小组分头进场", "他过去常常在星期四的傍晚　步行穿过小山谷"),
}
EXTRA_ROWS = [
    ("body", "Microsoft YaHei", 14, 0.2, 11, 28),
    ("body", "Microsoft YaHei", 18, -0.2, 14.5, 0),
    ("short", "Microsoft YaHei", 16, 0.3, 15, 0),
    ("punctuation", "Microsoft YaHei", 20, -0.3, 13, 40),
    ("quotes", "Microsoft YaHei UI", 17.25, 0.35, 12, 0),
    ("digits", "Microsoft YaHei", 16, 0.3, 12, 32),
    ("numbered", "DengXian", 15, 0.125, 19, 0),
    ("time", "Microsoft YaHei", 16, 0.3, 15, 0),
    ("body", "SimSun", 15, 0, 5, 30),
    ("body", "Microsoft YaHei", 19.5, 0.375, 17.5, 19.5),
    ("body", "Microsoft YaHei", 16, 0.297, 9, 34),
    ("space", "KaiTi", 18, 0.625, 18, 0),
]

PEN_JS = """() => Array.from(document.querySelectorAll('div'), e=>{
 const range = document.createRange(), t=e.firstChild;
 const box=e.getBoundingClientRect(), result=[];
 for(let i=0; i<t.length; i++){
  range.setStart(t,i);
  range.setEnd(t,i+1);
  const r=range.getBoundingClientRect();
  result.push(Math.round((r.left-box.left)*devicePixelRatio*65536)/65536);
 }
 return {pens:result, top:Math.round(box.top*devicePixelRatio),
         end:Math.round(box.bottom*devicePixelRatio)};
})"""


def generate(directory, scales, patterns, pairs):
    directory.mkdir(parents=True, exist_ok=False)
    frames = []
    with sync_playwright() as pw:
        browser = pw.chromium.launch(
            channel="msedge", headless=True, args=["--disable-background-networking"]
        )
        for zoom in scales:
            stem = f"edge-{zoom}"
            page = browser.new_page(
                viewport={"width": WIDTH, "height": len(patterns) * HEIGHT},
                device_scale_factor=zoom,
                offline=True,
            )
            rows = []
            for version, side in enumerate(["source", "target"]):
                html = (
                    "<!doctype html><html lang=zh-CN><meta charset=utf-8>"
                    "<style>body{margin:0;background:#fff;color:#1f2329}"
                    "div{box-sizing:border-box;white-space:pre;overflow:hidden;"
                    f"width:{WIDTH}px;height:{HEIGHT}px}}</style>"
                )
                for i, (kind, family, size, spacing, pad, indent) in enumerate(patterns):
                    text = pairs[kind][version]
                    html += (
                        f"<div style=\"font:400 {size}px/{HEIGHT}px '{family}';"
                        f"letter-spacing:{spacing}px;padding-left:{pad}px;"
                        f'text-indent:{indent}px">{escape(text)}</div>'
                    )
                    if not version:
                        rows.append(
                            dict(
                                kind=kind,
                                css_em=size,
                                css_spacing=spacing,
                                css_padding=pad,
                                css_indent=indent,
                                family=family,
                            )
                        )
                    rows[i][side] = text
                page.set_content(html)
                page.evaluate("document.fonts.ready")
                if not page.evaluate(
                    "Array.from(document.querySelectorAll('div')).every(e=>e.scrollWidth<=e.clientWidth)"
                ):
                    raise ValueError(f"clipped row at {zoom}")
                for row, metric in zip(rows, page.evaluate(PEN_JS), strict=True):
                    row[side + "_pens"] = metric["pens"]
                    row.update(top=metric["top"], end=metric["end"])
                page.screenshot(path=directory / f"{stem}.{side}.png")
            print(stem, len(rows), "rows")
            frames.append(dict(stem=stem, scale=zoom, rows=rows))
            page.close()
        version = browser.version
        browser.close()
    (directory / "manifest.json").write_text(
        json.dumps(dict(browser=version, frames=frames), ensure_ascii=False, indent=2) + "\n",
        encoding="utf8",
    )


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("directory", type=Path)
    output = p.parse_args().directory.resolve()
    generate(output, SCALES, ROWS, PAIRS)
    generate(output / "holdout", EXTRA_SCALES, EXTRA_ROWS, EXTRA_PAIRS)
