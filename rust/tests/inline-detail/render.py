"""Generate local, synthetic inline UI captions in a headless Edge process."""

import json
import re
from html import escape
from pathlib import Path

from playwright.sync_api import sync_playwright

# The release regression fixtures and first.json are immutable. Recording
# another Edge build writes a separate set for manual inspection.
HERE = Path(__file__).resolve().parents[2] / "target" / "detail-rebuilt"
ICONS = {
    "check": '<circle fill="#0e9873" cx="10" cy="10" r="9"/><path d="M5.8 10l3 3 5.6-6" stroke="#fff" stroke-width="1.8" fill="none" stroke-linecap="round"/>',
    "flag": '<path fill="#e79821" d="M10 1l2.7 5.9L19 7.7l-4.6 4.4 1.2 6.5-5.6-3.1-5.7 3.1 1.2-6.5L1 7.7l6.3-.8Z"/>',
    "more": '<g fill="#6a7488"><circle cx="3" cy="10" r="2"/><circle cx="10" cy="10" r="2"/><circle cx="17" cy="10" r="2"/></g>',
    "next": '<path fill="none" stroke="#657489" stroke-linecap="round" stroke-width="2" d="M7 4l6 6-6 6"/>',
    "folder": '<path fill="#2980dc" d="M1 4h7l2 2h9v11H1Z"/><path fill="#86c2fd" d="M1 7h18v2H1Z"/>',
    "box": '<rect x="2" y="2" width="16" height="16" rx="3" stroke="#4582b9" stroke-width="2" fill="none"/><path fill="none" stroke="#4582b9" stroke-width="2" d="M6 9l3 4 5-6"/>',
    "dot": '<circle cx="10" cy="10" r="7" stroke="#1d8773" fill="none" stroke-width="3"/>',
}
CSS = {
    "": "",
    "bold": "font-weight:700",
    "title": "font-size:20px;font-weight:700",
    "success": "color:#0e805d;font-weight:700",
    "notice": "color:#b15b19",
    "small": "font-size:13px;color:#647389",
    "big": "font-size:21px;font-weight:700;color:#1464be",
    "serif": "font-family:SimSun;font-size:18px;color:#7836a1",
    "latin": "font-family:Arial;font-weight:700;color:#285c99",
    "mono": "font:400 17px/36px Consolas;color:#20765a",
    "link": "color:#1466c5;text-decoration:underline;text-underline-offset:3px;text-decoration-thickness:1px;text-decoration-skip-ink:none",
    "under": "text-decoration:underline",
    "double": "text-decoration:underline 2px solid #e49723;text-underline-offset:4px",
    "web": "font-family:Arial;color:#135abc;text-decoration:underline",
}
SAMPLES = {
    "workbench": [
        [
            ("项目周报", "团队月报", "title"),
            ("　当前计划已同步，详情请查看", "　相关资料已整理，完整内容见", ""),
            ("共享文档", "项目档案", "link"),
        ],
        [
            ("更新说明", "工作安排", "bold"),
            ("　桌面客户端已完成", "　今日会议记录已经", ""),
            ("版本升级", "归档备份", "success"),
            ("，请及时保存资料。", "，请尽快确认结果。", ""),
        ],
        [
            ("工作空间", "资源中心", ""),
            "folder",
            ("设计方案", "测试计划", "bold"),
            ("与交付清单已整理完毕。", "及开发文档已同步完成。", ""),
        ],
        [
            "check",
            ("审批通过", "任务完成", "success"),
            ("　材料齐全，可以开始下一步流程。", "　数据完整，可以进入下一轮测试。", ""),
            "next",
        ],
        [
            ("文件导出 ", "报告生成 ", ""),
            ("Export", "Report", "latin"),
            (" 已完成，请到", " 已提交，请在", ""),
            ("下载中心", "消息中心", "link"),
            ("查看记录。", "查阅结果。", ""),
        ],
        [
            ("截止时间", "会议日期", ""),
            ("　周五下午", "　周二上午", "big"),
            ("　如有调整将另行通知。", "　具体安排请查阅邮件。", "small"),
        ],
        [
            ("提醒设置", "通知管理", ""),
            "flag",
            ("重要消息", "更新记录", "notice"),
            ("将优先显示在列表顶部。", "会自动展示在页面上方。", ""),
            "more",
        ],
    ],
    "links": [
        [
            ("打开", "查看", ""),
            ("共享资料", "详细清单", "link"),
            ("了解后续安排。", "核对本期记录。", ""),
        ],
        [("用户手册", "项目指引", "under"), ("已同步至工作台。", "可在首页中查阅。", "")],
        [
            ("关注", "查看", ""),
            ("资产管理", "服务中心", "double"),
            ("下的更新说明。", "里的项目计划。", ""),
        ],
        [
            ("请查阅 ", "请打开 ", ""),
            ("Project guide", "Product notes", "web"),
            (" 中的注意事项。", " 里的更新记录。", ""),
        ],
        [
            ("工作计划", "项目清单", "link"),
            ("与", "和", ""),
            ("进度回顾", "会议纪要", "link"),
            ("已经发布。", "已可查阅。", ""),
        ],
        [("确认资料后，请点击", "完成核对后，请查看", ""), ("继续操作", "服务记录", "under")],
        [("普通文字没有下划线，也应保持原来的背景。", "背景装饰保持在原位，文字部分作局部替换。", "")],
    ],
    "icons": [
        [("项目状态", "任务进度", ""), "check", ("流程已经提交", "数据已经更新", "")],
        [
            ("重要提醒", "特别通知", ""),
            "flag",
            ("请明天上午准时参加会议。", "请今天下班之前提交报表。", ""),
        ],
        [
            ("共享资料", "工作空间", ""),
            "folder",
            ("市场分析", "资源管理", ""),
            "next",
            ("季度报告", "产品清单", ""),
        ],
        ["box", ("同意服务协议并确认提交。", "阅读相关资料并进行操作。", "")],
        [("项目管理与团队安排", "任务清单和会议纪要", ""), "more"],
        [("账号设置", "信息管理", ""), "next", ("查看历史版本", "更新设备状态", "")],
        [("服务状态", "计划调整", ""), "dot", ("系统运行正常。", "本次修改完成。", "")],
    ],
    "sizes": [
        [
            ("今天完成", "昨日新增", ""),
            ("十二项", "三十份", "big"),
            ("资料整理任务。", "项目交接记录。", ""),
        ],
        [("客户中心", "订单管理", "title"), ("　查看最近的服务记录", "　更新本周的采购清单", "small")],
        [
            ("操作指南", "培训安排", ""),
            ("参考资料", "考核内容", "serif"),
            ("和附件已发送。", "与通知已归档。", ""),
        ],
        [("说明", "提示", "small"), ("　文件已经更新至最新版本。", "　消息已经发布到团队空间。", "")],
        [
            ("报告截至", "计划定于", ""),
            ("周三上午", "今日下午", "bold"),
            ("，详细信息可在", "，具体内容请在", ""),
            ("工作台", "资料库", "notice"),
            ("查看。", "核对。", ""),
        ],
        [("预设名称 ", "任务编号 ", ""), ("Canvas", "Module", "mono"), (" 已保存。", " 已生成。", "")],
        [
            ("今日发布", "本次更新", "bold"),
            ("　新增功能", "　优化内容", "big"),
            (" 和操作说明可随时查阅。", " 及相关材料可直接下载。", ""),
        ],
    ],
}


def make(browser, name, rows, scale):
    key = name + ("" if scale == 1 else f"-{round(100 * scale)}")
    page = browser.new_page(
        viewport={"width": 568, "height": 36 * len(rows) + 24}, device_scale_factor=scale
    )
    css = (
        "body{margin:0;background:#fff;color:#263344;padding:12px 22px;"
        "font:400 16px/36px 'Microsoft YaHei'}"
        "p{margin:0;height:36px;white-space:pre}"
        "svg{width:20px;height:20px;margin:0 7px;vertical-align:-4px}"
    )
    records = []
    for variant in (0, 1):
        markup = ""
        for row in rows:
            markup += "<p>"
            for part in row:
                if isinstance(part, str):
                    markup += f'<svg width="20" height="20" viewBox="0 0 20 20">{ICONS[part]}</svg>'
                else:
                    text = part[variant]
                    assert len(part[0]) == len(part[1]), part
                    markup += f'<span style="{CSS[part[2]]}">{escape(text)}</span>'
            markup += "</p>"
        page.set_content(
            '<!doctype html><html lang="zh-CN"><meta charset=utf-8><style>'
            + css
            + "</style>"
            + markup
            + "</html>"
        )
        surface = page.eval_on_selector_all(
            "p",
            """rows=>rows.map(p=>Array.from(p.children).map(el=>{
            const rect=el.getBoundingClientRect();return {svg:el.localName==='svg',text:el.textContent,x:rect.x,y:rect.y,width:rect.width,height:rect.height}
        }))""",
        )
        page.screenshot(path=HERE / (key + (".target" if variant else "") + ".png"))
        for i, segments in enumerate(surface):
            pos = 0
            elements = []
            for el, part in zip(segments, rows[i], strict=True):
                role = part if isinstance(part, str) else part[2]
                bounds = [round(el[k] * scale) for k in ("x", "y", "width", "height")]
                assert bounds[0] + bounds[2] < (568 - 8) * scale
                elements.append(
                    dict(role=role, icon=el["svg"], rect=bounds, start=pos, end=pos + len(el["text"]))
                )
                pos += len(el["text"])
            text = "".join(el["text"] for el in segments)
            if variant == 0:
                records.append(dict(source=text, elements=elements))
            else:
                records[i]["target"] = text
    page.close()
    return dict(id=key, scale=scale, rows=records)


EXTRA = [
    [
        ("待办事项", "工作任务", "bold"),
        "flag",
        ("预算确认", "报表复核", "link"),
        ("优先处理。", "正在进行。", ""),
    ],
    [
        "box",
        ("周会纪要", "培训讲义", ""),
        ("已经发布", "可以查阅", "success"),
        ("，点击", "，通过", ""),
        ("查看详情", "阅读原文", "under"),
        "next",
    ],
    [
        ("归档目录", "项目档案", "notice"),
        "folder",
        ("人员名单", "系统清单", "serif"),
        ("与", "和", ""),
        ("采购表格", "最新报表", "link"),
    ],
    [
        ("审批状态", "提交进度", ""),
        "check",
        ("已确认", "已结束", "success"),
        ("　更新于上午八点", "　会议在午后两点", "small"),
    ],
    [
        ("系统主题", "界面外观", "title"),
        ("　备用样式", "　全局方案", "small"),
        "next",
        ("还原设置", "启用配置", "link"),
    ],
    [
        ("请核对 ", "请打开 ", ""),
        ("Main file", "Team work", "web"),
        (" 的配置。", " 的资料。", ""),
        "more",
    ],
    [
        ("站点入口", "系统主页", "under"),
        "next",
        ("基础服务", "通知管理", "bold"),
        "next",
        ("访问记录", "消息中心", "notice"),
    ],
]

if __name__ == "__main__":
    HERE.mkdir(parents=True, exist_ok=True)
    with sync_playwright() as p:
        browser = p.chromium.launch(channel="msedge", headless=True)
        meta = [
            make(browser, name, rows, scale) for name, rows in SAMPLES.items() for scale in [1, 1.25]
        ]
        (HERE / "cases.json").write_text(json.dumps(meta, ensure_ascii=False, indent=2), encoding="utf8")
        # Additional challenge for the Rust integration test only, kept
        # separate from the frozen 56 measurements in the browser report.
        ICONS = {name: re.sub(r"#[\da-f]{6}", "#263344", svg) for name, svg in ICONS.items()}
        make(browser, "mono", SAMPLES["icons"], 1)
        HERE = HERE / "extra"
        HERE.mkdir(exist_ok=True)
        meta = [make(browser, "holdout", EXTRA, s) for s in (1, 1.25)]
        (HERE / "cases.json").write_text(json.dumps(meta, ensure_ascii=False, indent=2), encoding="utf8")
        browser.close()
