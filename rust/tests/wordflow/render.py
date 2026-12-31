import json
from pathlib import Path

from playwright.sync_api import sync_playwright

root = Path("target/wordflow").resolve()
root.mkdir(exist_ok=True, parents=True)
input_ = [
    "今天请查收 <span>Windows</span> 版本的更新说明。",
    "门口有一家 <span>Coffee</span> 店，旁边就是公园。",
    "先用 <span>Word</span> 编写，再用 <span>Excel</span> 整理表格。",
    "系统 <span>Release</span> 发布后，请重启 <span>Office</span>。",
    "在 <span>Visual Studio Code</span> 里打开项目文件。",
    "使用 <span>Rust</span> 编写 <span>Windows</span> 原生客户端。",
]
target = [
    "远处的 <span>Station</span> 门前停着班车。",
    "我看见 <span>River</span> 边的长椅。",
    "从 <span>West</span> 到 <span>East</span> 穿过小镇。",
    "一辆 <span>Bus</span> 路过 <span>Lake</span>。",
    "我们在 <span>North</span> 的街角碰面。",
    "这本 <span>Book</span> 叫 <span>Morning</span>。",
]
with sync_playwright() as pw:
    b = pw.chromium.launch(channel="msedge", headless=True, args=["--disable-lcd-text=false"])
    (root / "test.json").write_text(
        json.dumps(
            {"inputs": input_, "target": target, "browser": b.version}, ensure_ascii=False, indent=2
        ),
        "utf8",
    )
    for scale in (1, 1.25, 1.5):
        for f, content in [("source", input_), ("target", target)]:
            p = b.new_page(
                offline=True, viewport={"width": 520, "height": 266}, device_scale_factor=scale
            )
            body = "<div>" + "</div><div>".join(content) + "</div>"
            h = (
                '<!doctype html><html lang="zh-CN"><meta charset=utf-8><style>body{margin:15px 0 0 24px;font:16px/38px "Microsoft YaHei";color:rgb(34,34,34)}span{font:18px/38px Arial}</style>'
                + body
            )
            p.set_content(h)
            p.screenshot(path=str(root / (f + str(int(scale * 100)) + ".png")))
            p.close()
    b.close()
print(root)
