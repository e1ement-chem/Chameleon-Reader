"""Capture synthetic source and independently typeset novel on local headless Edge."""

import json
from pathlib import Path

from playwright.sync_api import sync_playwright

OUT = Path(__file__).resolve().parents[2] / "target" / "adaptive-edge"
OUT.mkdir(parents=True, exist_ok=True)
SVG = (
    '<svg width="16" height="16" viewBox="0 0 16 16">'
    '<circle cx="8" cy="8" r="7" fill="#18826c"/>'
    '<path d="M4 8L7 11L12 5" fill="none" stroke="white" stroke-width="1.6"/></svg>'
)

SHEETS = {
    "desk": [
        ("title", "产品手册 <b>Release notes</b>", "第一章 渡口"),
        ("body", "我们会在周三举行本月例会，请提前准备相关资料。", "渡船离岸，雨还在下。"),
        (
            "body",
            "<b>Please update your status before Friday afternoon.</b>",
            "他把旧伞靠在船舷，转身去看远山。",
        ),
        ("body", "本次 <strong>Project</strong> 计划已提交，安排见会议记录。", "河对岸有人点亮了灯。"),
        ("body", "导入 <i>CSV</i> 文件后，可通过 <b>API</b> 检查更新。", "他说：“再等一会儿。”"),
        ("body", "各团队请在今天下午三点之前更新共享文档。", "她回头，笑了笑。"),
        (
            "body",
            "<strong>Version 3.2</strong> 已发布，支持 <code>Windows</code>。",
            "檐下挂着几串风铃。",
        ),
        (
            "body",
            "提交记录" + SVG + "显示所有 <b>PDF</b> 文件已归档。",
            "隔着水面" + SVG + "传来一阵笑声。",
        ),
        ("note", "打印时间 <b>08:30</b>，详情请查看底部附录。", "那是很久以前的事了。"),
    ],
    "latin": [
        ("title", "<b>Document history</b>", "白云深处"),
        ("body", "<b>Please confirm the next meeting time.</b>", "他看着《山海经》，没有说话。"),
        ("body", "<code>Local document index and cache cleanup</code>", "“你去哪里？”她问。"),
        ("body", "<b>Read all notes before sending a reply.</b>", "远处的钟声——又响了一次。"),
        ("body", "<b>Account permissions and access history</b>", "他写道：「今天（周三）到达。」"),
        ("body", "<b>All documents are available offline.</b>", "她轻声说：“走吧……”"),
        ("note", "<b>Last updated yesterday at noon.</b>", "南方依然温暖。"),
    ],
    "dividers": [
        ("body", "用户 ｜ 状态以及后续工作安排", "风吹 ｜ 落叶飘向远方"),
        ("body", "A / B 两种方案均在评审阶段", "山 / 河交汇处"),
        ("body", "项目 · 内容已经更新至最新版本", "春天 · 是她最爱的季节"),
        ("body", "正文 → 链接已同步到共享资料", "长路 → 没有尽头"),
        ("body", "日期 2026 / 12 / 28 为截止时间", "水和星光一同流淌。"),
        ("body", "平均耗时 3.14 秒，结果正常。", "渡口已经空了。"),
        ("body", "连接词 and / or 的含义不同。", "微风吹过树梢。"),
        ("body", "姓名爱丽丝·布朗已经登记。", "他把书放在窗前。"),
        ("body", "通知，提醒：次日请准时到场。", "又一个安静的夜晚。"),
    ],
    "night": [
        ("title", "进度安排 <b>Overview</b>", "第二章 落日"),
        ("body", "数据已同步至项目管理平台，更新后即可查看。", "青灰色的天空下，有人在唱歌。"),
        ("body", "打开 <b>Settings</b> 页面，选择 <i>Auto</i> 模式。", "石阶还湿着，月光落在水上。"),
        ("body", "<code>Current task list and delivery schedule</code>", "他把手里的信折了起来。"),
        ("body", "操作步骤中 <strong>OK</strong> 表示配置已经生效。", "“别急，”她说，“还早。”"),
        ("body", "如需调整权限，请先联系所在部门负责人。", "那条路绕过黑色的山。"),
        ("body", "<b>Review</b> 已完成，<code>Build 42</code> 等待确认。", "远处的木桥吱呀一声。"),
        ("body", "模板编号 <i>AB</i> 与项目代号 <strong>RX</strong> 已更新。", "她等了三天……也许更久。"),
        ("note", "更多信息可查看 <b>README</b> 中的说明。", "潮水漫过旧日的脚印。"),
    ],
}


def record(browser, name, rows, scale):
    dark = name == "night"
    color = "#dae5e9" if dark else "#263344"
    paper = "#25313c" if dark else "#ffffff"
    note = "#afbfcc" if dark else "#586979"
    base = 17 if dark else 16
    font = "Microsoft YaHei UI" if dark else "Microsoft YaHei"
    css = f'''
    body{{margin:0;background:{paper};color:{color};padding:16px 24px;
           font:400 {base}px/40px "{font}", sans-serif}}
    p{{margin:0;height:40px;white-space:pre}}
    .title{{font-size:22px;font-weight:700}}
    .note{{font-size:13px;color:{note}}}
    b{{font:inherit;font-family:Arial}}
    strong{{font:700 19px/40px "Segoe UI";color:{"#8ec5fa" if dark else "#2163ae"}}}
    i{{font:700 13px/40px "Arial"}}
    code{{font:400 {base}px/40px Consolas}}
    svg{{vertical-align:-3px;margin:0 8px}}
    '''
    key = name + "-" + str(round(scale * 100))
    page = browser.new_page(
        viewport=dict(width=628, height=32 + 40 * len(rows)), device_scale_factor=scale
    )
    data = []
    for variant in (1, 2):
        content = "".join(f'<p class="{r[0]}">{r[variant]}</p>' for r in rows)
        page.set_content(
            '<!doctype html><html lang="zh-CN"><meta charset="utf-8"><style>'
            + css
            + "</style>"
            + content
            + "</html>"
        )
        if name == "dividers" and variant == 1:
            # The independent reference uses fixed separator positions.
            geometry = page.eval_on_selector_all(
                "p",
                """items=>items.slice(0,4).map(el=>{
              const word=el.firstChild, s=word.textContent.indexOf(" "), r=document.createRange();
              r.setStart(word,0);r.setEnd(word,s);
              const prefix=r.getBoundingClientRect().width;
              r.setStart(word,s+1);r.setEnd(word,s+2);
              const {x,y,width,height}=r.getBoundingClientRect();return {prefix,x,y,width,height};
            })""",
            )
        if name == "dividers" and variant == 2:
            page.eval_on_selector_all(
                "p",
                """(items,original)=>items.slice(0,4).forEach((el,i)=>{
              const body=el.textContent, idx=body.indexOf(' ');
              const lead=document.createElement("span");lead.style.display="inline-block";
              lead.style.width=original[i].prefix+"px";lead.textContent=body.slice(0,idx);
              el.replaceChildren(lead,document.createTextNode(body.slice(idx)));
            })""",
                geometry,
            )
        parsed = page.eval_on_selector_all(
            "p",
            """items=>items.map(p=>{
           let s=getComputedStyle(p), q=p.getBoundingClientRect(), c=document.createElement("canvas");
           let t=c.getContext("2d"); t.fillStyle=s.color; const ink=t.fillStyle;
           let drawing=p.querySelector("svg"), b=drawing&&drawing.getBoundingClientRect();
           return {source:p.textContent, role:p.className, font:s.fontFamily.split(",")[0].replaceAll('"',''),size:parseFloat(s.fontSize), weight:parseInt(s.fontWeight),ink,top:q.y, icon:b&&[b.x,b.y,b.width,b.height]};
        })""",
        )
        if variant == 1:
            data = parsed
        else:
            for a, b in zip(data, parsed, strict=True):
                a["target"] = b["source"]
                assert a["icon"] == b["icon"]
        page.screenshot(path=OUT / (key + (".target" if variant == 2 else "") + ".png"))
    page.close()
    if name == "dividers":
        for i, item in enumerate(data):
            item["delimiter"] = ("｜", "/", "·", "→")[i] if i < 4 else None
            item["book"] = (
                item["target"].replace(" " + item["delimiter"] + " ", "") if i < 4 else item["target"]
            )
            if i < 4:
                item["symbol"] = geometry[i]
    return dict(id=key, scale=scale, paper=paper, rows=data)


if __name__ == "__main__":
    with sync_playwright() as play:
        browser = play.chromium.launch(channel="msedge", headless=True)
        cases = [
            record(browser, name, rows, scale) for name, rows in SHEETS.items() for scale in (1, 1.25)
        ]
        (OUT / "cases.json").write_text(json.dumps(cases, ensure_ascii=False, indent=2), encoding="utf8")
        browser.close()
