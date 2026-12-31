"""Generate offline synthetic reading selections for examples/first_frame.

No user webpages, settings, fonts, clipboard, or desktop pixels are read.
Each panel uses a separate, non-persistent browser context.
"""
import argparse
from html import escape
from pathlib import Path
from zipfile import ZipFile
from playwright.sync_api import sync_playwright

RUST = Path(__file__).resolve().parents[1]
OUT = RUST / "target" / "entry-set"


def prose():
    text = (RUST / "assets/night.txt").read_text("utf8").splitlines()
    text += (RUST / "assets/sample.txt").read_text("utf8").splitlines()
    return "".join(s for s in text if len(s) >= 14)


def numbered(body, width, lines):
    position = 0
    out = []
    for i in range(lines):
        length = width - (i * 7) % 4
        text = body[position:position + length]
        assert len(text) == length
        out.append(f"<div>{i + 1:02}.　{escape(text)}</div>")
        position += length
    return "".join(out)


def inbox():
    rows = [
        ("归档中心", "昨晚的导出已完成，完整记录可以按年月查看"),
        ("客户支持", "华南区三家合作方已经确认周四下午的到达时间"),
        ("项目消息", "请在中午之前给出首轮标注结果，负责人收到后会单独确认"),
        ("行程变动", "明天的会议改在五楼西侧，线上接入方式保持不变"),
        ("公共服务", "周末临时停电，楼下设备将在早上八点前完成重启"),
        ("阅读清单", "第一批校样已送到，封面与正文需要分开检查"),
        ("设计评审", "按钮文案更新了两个版本，本次主要讨论留白和操作反馈"),
        ("问题反馈", "夜间色彩偏亮的问题已修正，请在不同显示设备上再试一次"),
        ("数据更新", "记录按地区分组并补齐了页码，稍后可以重新导出"),
        ("打印服务", "一楼大幅面设备已恢复，彩色样张请单独领取"),
        ("下周安排", "上午的实地走访改到周二，记得带上访谈提纲"),
        ("应用管理", "桌面端同步完成，移动端将在下个版本更新"),
        ("版本计划", "本周处理文档和界面，下周继续优化大型页面的加载时间"),
        ("信息整理", "附件补充了上月汇总和原始记录，便于交叉核对"),
    ]
    return "".join(f"<div><i></i><b>{name}</b>　{text}</div>" for name, text in rows)


def extra_panels():
    with ZipFile(RUST / "assets/books/classics.zip") as books:
        new = "".join(books.read("journey.txt").decode("utf-8-sig").split())[10900:15000]
    notes = [
        "现场访谈将从北侧入口开始，预计十点前收工。",
        "下班前请把两份样品送到检验室，并补填登记表。",
        "Web 端增加了导出按钮，桌面端继续使用 Excel 模板。",
        "周三下午开会，重点核对华中地区的门店数量。",
        "“稍后再看”中的内容可从历史记录里重新打开。",
        "文档里已列出本次发布涉及的接口及其负责人。",
        "支持部门正在整理新版的常见问题，欢迎补充。",
        "明天有两场培训，资料已经放进共享文件夹。",
        "仓库 B 区正在清点货物，下午三点以后恢复收货。",
        "近期请假情况会按周汇总，个别记录需要另行核实。",
        "工单里保留了客户最初的描述，另附两次回访结果。",
        "值班交接时别忘记更新当天的应急联系人。",
    ]
    english = [
        "Current workspace holds the latest review draft.",
        "Press Enter to open a local document.",
        "The search result contains three examples.",
        "This change preserves the original line breaks.",
        "Compare both windows at the same scale.",
        "The next page begins with the last paragraph.",
        "Weekend support starts at nine in the morning.",
        "Keep a copy of your notes before closing the file.",
        "No new records were created this month.",
        "Click the title to jump to the opening section.",
        "The third sample uses a larger font size.",
        "Use the sidebar to find an earlier chapter.",
    ]
    return [
        ("fresh-column", 1.5, 680, "#f6f3ea", "#353430", '16px/25.5px "SimSun"',
         "".join(f"<div>{escape(new[i*36:i*36+36])}</div>" for i in range(12)), ""),
        ("fresh-list", 1, 720, "#f4f7f9", "#132235", '16px/32px "Microsoft YaHei"',
         "".join(f"<div>{i+1:02}.　{escape(t)}</div>" for i,t in enumerate(notes)), ""),
        ("fresh-code", 1.25, 635, "#23272e", "#e2e5eb", '15px/26px "Consolas"',
         "".join(f"<div>{escape(t)}</div>" for t in english), ""),
        ("fresh-news", 1, 690, "#20262b", "#dfe7e7", '17px/31px "Microsoft YaHei"',
         "".join(f"<div><i></i>{escape(t)}</div>" for t in reversed(notes)), "letter-spacing:.25px"),
    ]


def main():
    OUT.mkdir(exist_ok=True, parents=True)
    long = prose()
    panels = [
        ("essay", 1, 782, "white", '#202124', '18px/31px "Microsoft YaHei"',
         "".join(f"<div>{escape(long[i*40:i*40+40])}</div>" for i in range(28)), ""),
        ("dark", 1.25, 706, "#22272b", "#e0e7e9", '16px/27.2px "Microsoft YaHei"',
         numbered(long[350:], 35, 22), "letter-spacing:.25px"),
        ("inbox", 1, 732, "#f7f9fb", "#343c43", '15px/36px "Microsoft YaHei"',
         inbox(), ""),
        ("weekly", 1, 742, "#ffffff", "#20232a", '16px/27px "Microsoft YaHei"',
         numbered(long, 37, 31), "letter-spacing:.2px"),
    ]
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--fresh",action="store_true",help="Render only supplemental cases")
    panels = extra_panels() if parser.parse_args().fresh else panels + extra_panels()
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel="msedge", headless=True)
        for name, scale, width, bg, fg, font, content, extra in panels:
            ctx = browser.new_context(device_scale_factor=scale, offline=True,
                                     viewport={"width": width, "height": 1200})
            page = ctx.new_page()
            page.set_content(f"""<!doctype html><html lang="zh-CN"><meta charset="utf-8">
            <style>*{{box-sizing:border-box}}body{{margin:0;background:{bg}}}
            main{{padding:12px 17px;font:{font};color:{fg};white-space:nowrap;{extra}}}
            b{{font-weight:700;color:#17576c}}i{{width:9px;height:9px;margin:0 12px 0 2px;
            display:inline-block;border-radius:50%;background:#63a39c}}div:nth-child(3n) i{{background:#cca768}}
            </style><main>{content}</main></html>""")
            page.evaluate("document.fonts.ready")
            main_element = page.locator("main")
            assert main_element.evaluate("el=>el.scrollWidth<=el.clientWidth")
            sequence = main_element.inner_text().splitlines()
            assert len(sequence) == len(set(sequence))
            main_element.screenshot(path=str(OUT / f"{name}.png"), animations="disabled")
            (OUT / f"{name}.txt").write_text("\n".join(sequence), encoding="utf8")
            print(name, len(sequence), sum(map(len, sequence)), "characters")
            ctx.close()
        browser.close()


if __name__ == "__main__":
    main()
