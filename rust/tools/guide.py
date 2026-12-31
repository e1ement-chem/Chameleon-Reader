"""Generate the offline manual from release UI captures. No external assets."""

import argparse
import base64
import re
from html import escape
from io import BytesIO
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "reports"
VERSION = re.search(r'^version\s*=\s*"([^"]+)"', (ROOT / "Cargo.toml").read_text("utf8"), re.M)[1]


def artwork(path, bound=(1320, 960), top=None, crop=None):
    from PIL import Image
    with Image.open(path) as image:
        if top is not None:
            image = image.crop((0, 0, image.width, round(image.height * top)))
        if crop is not None:
            x, y, right, bottom = crop
            image = image.crop((round(x*image.width), round(y*image.height),
                                round(right*image.width), round(bottom*image.height)))
        image.thumbnail(bound, Image.Resampling.LANCZOS)
        # Toolbars, clear text and solid backgrounds often compress better losslessly.
        encoded = BytesIO()
        image.save(encoded, "WEBP", method=4, quality=91)
        raw = BytesIO()
        image.save(raw, "WEBP", method=4, lossless=True)
        content = min((raw.getvalue(), encoded.getvalue()), key=len)
        url = "data:image/webp;base64," + base64.b64encode(content).decode("ascii")
        return image.width, image.height, url


# Outline icons share a single stroke width across the reader and menu.
PATHS = {
    "rail": "M3 5h18v14H3zM9 5v14",
    "start": "M12 6C8 4 5 4 2 5v14c4-1 7-1 10 1 3-2 6-2 10-1V5c-3-1-6-1-10 1Zm0 0v14",
    "books": "M3 4h4v16H3zM10 4h3v16h-3zM15 5l3-1 4 15-3 1z",
    "capture": "M3 8V4h5m8 0h5v4m0 8v4h-5m-8 0H3v-4m3-4h12m-10 4h8",
    "free": "M3 5h18v14H3zM3 9h18m-15-2h.2m2 0h.2",
    "settings": "M3 7h4m4 0h10M3 17h10m4 0h4M7 7a2 2 0 1 0 4 0 2 2 0 1 0-4 0M13 17a2 2 0 1 0 4 0 2 2 0 1 0-4 0",
    "search": "M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0ZM15 15l6 6",
    "toc": "M3 6h18M3 12h14M3 18h10",
    "menu": "M3 5h18M3 12h18M3 19h18",
    "prev": "M15 5l-7 7 7 7",
    "next": "M9 5l7 7-7 7",
    "down": "M6 9l6 6 6-6",
    "up": "M6 15l6-6 6 6",
    "expand": "M9 4H4v5m0-5 6 6m5 10h5v-5m0 5-6-6",
    "close": "M5 5l14 14M19 5 5 19",
    "light": "M17 12a5 5 0 1 1-10 0 5 5 0 1 1 10 0ZM12 2v2m0 16v2M2 12h2m16 0h2M5 5l1 1m12 12 1 1M5 19l1-1M18 6l1-1",
    "dark": "M20 15a9 9 0 0 1-11-11 9 9 0 1 0 11 11z",
    "auto": "M2 4h20v13H2zM12 17v3m-4 0h8",
    "check": "M4 12l5 5L20 6",
    "hint": "M5 10a7 7 0 1 1 14 0c0 3-3 4-3 7H8c0-3-3-4-3-7ZM9 21h6",
}


def icon(name):
    return f'<svg viewBox="0 0 24 24" aria-hidden="true"><path d="{PATHS[name]}"/></svg>'


def fmt(text):
    """Compact local markup for keyboard shortcuts and article links."""
    def sub(m):
        if m[1]:
            keys = m[1].split("+")
            return '<span class="chord">' + '<span class="plus">+</span>'.join(
                f"<kbd>{key}</kbd>" for key in keys) + "</span>"
        return f'<a href="#{m[3]}">{m[2]}</a>'
    return re.sub(r"\{([^}]+)\}|\[([^]]+)\]\(([a-z-]+)\)", sub, escape(text))


def p(text):
    return f"<p>{fmt(text)}</p>"


def tip(text):
    return f'<div class="tip">{icon("hint")}<div>{fmt(text)}</div></div>'


def table(left, right, pairs):
    return f'<table><thead><tr><th>{left}</th><th>{right}</th></tr></thead><tbody>' + "".join(
        f'<tr><td>{fmt(k)}</td><td>{fmt(v)}</td></tr>' for k, v in pairs
    ) + "</tbody></table>"


def shot(name, alt, points=(), *, top=None, crop=None):
    """The numbers on a diagram are accessible controls, not baked into its image."""
    w, h, url = artwork(OUT / f"{name}.png", top=top, crop=crop)
    labels, items = [], []
    for n, (title, x, y, width, height, text) in enumerate(points, 1):
        labels.append(
            f'<button class="pin" aria-label="{n} {escape(title)}" aria-pressed="{str(n==1).lower()}" '
            f'style="left:{x}%;top:{y}%;width:{width}%;height:{height}%">'
            f'<span>{n}</span></button>'
        )
        items.append(f'<div{" hidden" if n>1 else ""}><b>{title}</b>　{fmt(text)}</div>')
    description = ""
    if labels:
        description = f"""<figcaption>
            <div class="switch">{''.join(items)}</div>
            <div class="flip"><button title="上一个标记" aria-label="上一个标记">{icon("prev")}</button>
            <span aria-live="polite">1 / {len(labels)}</span>
            <button title="下一个标记" aria-label="下一个标记">{icon("next")}</button></div>
        </figcaption>"""
    return f"""<figure>
        <div class="mat">
            <div class="plate" style="max-width:{w}px">
                <button class="zoom" aria-label="放大{alt}" title="放大查看原图">
                    <img class="shot" loading="lazy" width="{w}" height="{h}" src="{url}" alt="{alt}">
                    <span>{icon("expand")}</span>
                </button>{''.join(labels)}
            </div>
        </div>{description}
    </figure>"""


def demo():
    return """
    <figure class="demo">
        <div class="demo-tabs" role="group" aria-label="选择演示阶段">
            <button aria-pressed="true">1　框选</button>
            <button aria-pressed="false">2　识别</button>
            <button aria-pressed="false">3　阅读</button>
        </div>
        <div class="desk" data-phase="0">
            <div class="paper">
                <div class="paper-top">项目记录</div>
                <div class="records">
                    <div><b>1.</b><span>今天上午的例会改在十点。</span><span>灯火沿着石板路次第亮起。</span></div>
                    <div><b>2.</b><span>月度报告已发到项目群里。</span><span>拐角的书店还开着一扇窗。</span></div>
                    <div><b>3.</b><span>周五下午确认下周的计划。</span><span>风铃响了，有人推门进来。</span></div>
                    <div class="meter"><i></i></div>
                </div>
                <div class="ghost"></div>
            </div>
        </div>
        <figcaption aria-live="polite">
            <div>拖出选区，保留每行开头的列表编号。</div>
            <div hidden>在原位置查看进度。这里仅演示操作，不会截取屏幕。</div>
            <div hidden>正文换成书中文字，框外的内容和原文件都保持原样。</div>
        </figcaption>
    </figure>
    """


def imitation():
    """Keep the poster still until the reader asks to play the in-app demonstration."""
    from PIL import Image
    animation = OUT / "imitation71.webp"
    url = "data:image/webp;base64," + base64.b64encode(animation.read_bytes()).decode("ascii")
    with Image.open(animation) as movie:
        w, h = movie.size
        duration = 0
        for index in range(movie.n_frames):
            movie.seek(index)
            movie.load()
            duration += movie.info["duration"]
        movie.seek(movie.n_frames * 9 // 20)
        encoded = BytesIO()
        movie.save(encoded, "WEBP", lossless=True)
        cover = "data:image/webp;base64," + base64.b64encode(encoded.getvalue()).decode("ascii")
    return f"""<figure class="lesson">
        <div class="mat">
            <img width="{w}" height="{h}" src="{cover}" alt="选取上方蓝字，自由窗会沿用它的颜色和粗细">
        </div>
        <figcaption>采样后拖动自由窗 · {duration/1000:g} 秒
            <button id="playLesson" data-src="{url}" data-time="{duration}">播放演示</button>
        </figcaption>
    </figure>"""


def manual():
    # A stable fragment identifies each article, and each heading can be linked separately.
    articles = []

    def add(group, key, title, summary, *sections):
        articles.append((group, key, title, summary, sections))

    add("start", "start", "快速上手", "首次启动进入主页。按 {Ctrl+Alt+S} 框选原位阅读，或在主窗口按 {F6} 打开自由窗。",
        ("pick", "选书与模式", shot("home-light", "两个阅读入口和当前书籍", [
            ("当前阅读", 15.8, 85.2, 81.6, 11.8, "进入[书架](books)，双击正文中的字从那里读起。"),
            ("变色龙模式", 17.1, 68.4, 37.6, 6.5, "拖选已有文字，[框选阅读](capture)会在原位替换显示。"),
            ("自由模仿模式", 58.7, 68.4, 37.6, 6.5, "拖动自由窗，或[采样别处的字体](sample)。"),
        ])),
        ("back", "关闭与唤回", p("阅读窗的 × 结束阅读。主窗口的 × 默认[收进托盘](tray)。原位阅读时点托盘图标或还原任务栏窗口，默认回到[工作台](workbench)。手动切换过页面时，会保留你的选择。") +
         p("{Alt+Z} 隐藏或恢复，{Ctrl+O} 直接回主页。") +
         tip("{Ctrl+O} 是全局按键，会占用其他应用的「打开文件」。在[快捷键](keys)里可更改或停用。")),
        ("install", "安装、更新与卸载", table("Windows x64", "使用方法", [
            ("安装版", "运行文件名以 Setup.exe 结尾的安装包。从开始菜单打开变色龙阅读器，也可以在安装时创建桌面快捷方式。"),
            ("便携版", "完整解压 ZIP，运行目录里的「变色龙.exe」。移动时保留整个文件夹。"),
        ]) + p("更新前先从托盘右键菜单退出旧版。安装版重新运行安装包，便携版解压到新目录。两版共用同一 Windows 账户的[书架与进度](data)。") +
         p("在 Windows「设置 → 应用」中卸载安装版。便携版退出后可删除程序文件夹。请另外保管自己导入或下载的书。")))

    add("books", "books", "选字起读与书签", "内置《西游记》。按 {Ctrl+Shift+O} 导入 TXT、MD、TEXT 或文字版 EPUB，也能在主页或书架按 {Ctrl+V} 粘贴正文。",
        ("browse", "从某个字开始", shot("shelf-light", "书架正文与起点", [
            ("筛选书架", 11, 14, 28, 7, "按书名、作者或格式查找。"),
            ("选起点", 45, 36, 51, 7.5, "点一个字，用左右方向键微调。只滚动试读不会改变进度。"),
            ("从这里读", 85, 91, 12, 7, "按 {Enter} 确认，或直接双击正文。"),
        ])),
        ("marks", "目录、搜索与书签", table("想找的位置", "操作", [
            ("章节", "{Ctrl+T} 打开目录，双击章节从章首读起。"),
            ("一句话", "{Ctrl+F} 搜正文，{F3} 往后找，{Shift+F3} 往前找。"),
            ("书签", "选中字位后按 {Ctrl+M} 添加或移除。"),
        ])),
        ("save", "进度与文件", p("两种模式共用阅读进度。文件移动后需重新导入。清除进度会同时清除书签。") +
         p("单个文件上限 128 MiB。EPUB 需未加密，提取正文上限 32 MiB。")))

    add("books", "sources", "书源搜索与下载", "在「书源」输入书名或作者，按 {Enter} 搜索。可直接下载，也可先试读。",
        ("provider", "内置 So Novel", shot("cpu-sources", "书名和作者搜索框", crop=(.23, .32, .90, .59))),
        ("preview", "挑选版本", shot("so-results", "书源并发上限、最新章节、总章数、大小和下载入口", [
            ("并发上限", 14.9, 74, 18.6, 11, "书名下的「5 路上限」表示该书源最多允许 5 个请求同时进行。实际并发数可能更低。"),
            ("最新章节", 39.7, 65, 17, 20, "对照最后一章的名字挑选版本。窗口较窄时，最新章节显示在作者下方。"),
            ("章节与大小", 70.4, 65, 9.7, 22, "显示总章数和大小。有些站点只标字数，缺失项显示「未提供」。"),
            ("试读与下载", 82.4, 67, 15, 16, "点「下载」直接下载整本，或点书名先试读。"),
        ], top=.365)),
        ("download", "试读与下载", p("下载时可以切走继续读书。下载完整后在结果中点「打开」，或到[书架](books)找书。部分章节失败时，先[核对缺章](missing)。") +
         shot("so-preview", "试读章节与下载入口", [
             ("切换章节", 89.8, 87.5, 8.6, 5.2, "用「上一章」「下一章」连续试读。"),
             ("加入书架", 85.6, 6.25, 12.6, 5.2, "试读时也可点「下载并加入书架」。"),
         ])),
        ("missing", "核对缺章", p("待合并清单列出下载失败的章节。重启后回到「书源」即可继续处理，已补的正文会保留。") +
         shot("so-review", "待合并清单和缺章处理", [
             ("补齐一章", 87, 17.5, 10.5, 5.2, "在缺章旁点「查找其他版本」，搜索同一本书。在另一版本旁点「选章节」。"),
             ("保留空章", 84.8, 87.7, 13.6, 5.6, "找不到合适的版本，可点「缺章留空并合并」。未补的章节仍保留原章名，正文留空。"),
             ("保存位置", 14.3, 94.4, 11.8, 4.6, "点左侧路径打开文件夹，或在右侧[更改下载目录](location)。"),
         ])),
        ("patch", "从其他版本补入正文", p("不同版本的章节编号可能不一致。推荐章节只供预览，核对正文并手动确认后才会补入。") +
         shot("so-patch", "选择另一版本的章节，预览并补入", [
             ("选择章节", 14.3, 16.3, 27.6, 16, "在左侧目录输入章名或序号，点选章节，在右侧试读。"),
             ("确认补入", 84.8, 87.7, 13.6, 5.6, "点「补入缺章」只替换正文，保留原书章名和顺序。补错时可点「更换版本」重新选择。"),
         ]) + p("全部补齐后，在待合并清单点「完成合并」，新书就会加入书架。")),
        ("location", "下载目录", p("点「书源」页底部的路径打开文件夹。点「更改目录」选择保存位置，点「恢复默认」切回原目录。") +
         r'<p>TXT 默认保存在 <code class="file-path">%LOCALAPPDATA%\<wbr>Chameleon\<wbr>books\<wbr>downloads</code>。</p>'))

    add("capture", "capture", "框选阅读", "按 {Ctrl+Alt+S} 拖选文字。松手识别后原位阅读，原文件不变。",
        ("capture-how", "选哪一段", demo()),
        ("snap", "扩大或缩小选区", p("滚轮切换吸附范围。手动拖选时按住 {Shift} 再松开鼠标，可以微调边界。") +
         shot("snap-group", "用滚轮调整候选范围")),
        ("progress", "识别与取消", shot("scan-progress", "选区内的识别进度") +
         p("按 {Esc} 取消识别。想每次先看效果，可在「设置 → 常用」开启「框选后先调整」。") +
         tip("无文字用[自由窗](free)，漏字用[手动分区](regions)。")))

    add("capture", "reader", "工具栏与翻页", "移入阅读区顶部约 10% 的位置，或在框内点右键呼出工具栏。图钉可固定。",
        ("buttons", "原位操作", shot("toolbar-read", "变色龙阅读工具栏", [
            ("翻页与目录", 0, 1, 24, 98, "点书本可以换章、查找正文。"),
            ("隐藏与调字", 25, 1, 16, 98, "眼睛控制移开隐藏，铅笔进入[框内调字](edit)。"),
            ("选择翻页方式", 42, 1, 24, 98, "切换整页、逐行、单行。鼠标图标控制滚轮翻页。"),
            ("固定与设置", 67, 1, 15, 98, "图钉固定工具栏，齿轮打开设置。"),
            ("工作台与关闭", 83, 1, 16, 98, "倒数第二个按钮打开[工作台](workbench)。最后的 × 结束阅读。"),
        ])),
        ("paging", "整页、逐行、单行", p("{Ctrl+↑} 翻到下一页，{Ctrl+↓} 翻回上一页。也可以[更改翻页按键](change)。") +
         p("整页一次换满选区。逐行会把同一行的多个字段一起上移，首行格式循环到末行。单行只用最上方可读行。") +
         shot("row-scroll70", "逐行翻动时整行一起上移")),
        ("wheel", "滚动书还是网页", p("默认框内翻书，框外滚网页。关闭「滚轮翻页」可在框内滚网页。页面移动时，阅读区会[自动跟随](follow)。按 {Alt+Z} 后可点击原页面。")))

    add("capture", "edit", "框内调字", "按 {Ctrl+Alt+D} 开始或完成调整。右键点某一行可保留原文。",
        ("line", "整行调整", shot("direct-line", "原位调整一行", [
            ("字数", 44.6, 13, 16.2, 8.6, "滚轮调字数，点数字恢复自动。"),
            ("位置与宽度", 18, 45.5, 43.8, 6, "拖左边圆点移动整行，拉两端手柄改变宽度。"),
            ("完成", 63.3, 22.3, 7.7, 8.7, "{Esc} 放弃本轮修改，点「完成」保留。"),
        ])),
        ("part", "只改几个字", p("拖选片段后滚轮改字宽。{Ctrl+B} 切换粗体，{Ctrl+U} 切换下划线，{Ctrl+J} 单独分段。") +
         shot("direct-span", "拖选片段后独立调整")))

    add("capture", "workbench", "工作台与格式刷", "原位阅读时点托盘图标或从任务栏还原窗口，默认显示工作台。若之前选过其他页面，点左栏「工作台」或阅读工具栏中 × 左侧的按钮即可进入。",
        ("proof", "检查覆盖效果", p("只查看工作台时，原位阅读继续。点「返回阅读」或按 {Esc} 回到原窗口。调整选区或逐行设置后，点「开始阅读」应用改动。") +
         shot("reader-light", "工作台与逐行管理", [
            ("三种画面", 9.2, 12.6, 21.4, 6.5, "{1} 看原图，{2} 看重绘原文，{3} 看覆盖后效果。"),
            ("逐行管理", 67.3, 18, 31.7, 18, "取消勾选即可显示原文。点击段数可展开。"),
            ("开始阅读", 20.4, 1.8, 11, 8.2, "按 {Ctrl+Enter} 把调整后的文字覆盖到原位置。"),
            ("重新框选", 31.7, 1.8, 10.9, 8.2, "想换一块地方阅读，按 {Ctrl+Alt+S} 重新选区。"),
            ("重吸附", 42.9, 1.8, 10.9, 8.2, "原页面移位后，用[重吸附](reattach)找回已有选区。找到后直接续读。"),
        ]) + p("点「重绘差异率」标出变化的像素。匹配度只反映原文重绘效果。")),
        ("paint", "批量统一样式", p("按住 {Ctrl} 多选或 {Shift} 连选，再点来源行的刷子。也可先点刷子，再逐行应用。{Esc} 收起格式刷，{Ctrl+Z} 撤销。") +
         shot("row-brush", "工作台格式刷", top=.76)))

    add("capture", "regions", "手动分区与原图保护", "在工作台为表格、多栏文字或漏掉的段落指定阅读顺序。",
        ("draw", "手动分区（更准确）", p("点「手动分区（更准确）」，拖出互不重叠的框。每个框可含多行。拖动右侧列表排序，按 {Enter} 重新识别。") +
         shot("regions-edit", "手动选择两块正文", top=.76)),
        ("keep", "选择保留原图区域", p("点「选择保留原图区域」，框出图标、按钮等需要保留的部分。右键移除保护，{Delete} 删除所选分区，{Esc} 取消本轮分区。")))

    add("capture", "scenes", "场景与重吸附", "场景用来保存常读的位置。阅读中页面移动时自动跟随，对不准时再手动定位。",
        ("scene-save", "下次接着读", p("在工作台或托盘右键菜单中保存场景。点缩略图可对照原图与覆盖效果。绑定窗口、选够三行后可开启自动恢复。") +
         shot("scenes-expanded", "通过进程与缩略图区分场景", top=.80)),
        ("resume", "恢复已保存的场景", p("没有阅读框时，切到原应用，按 {Ctrl+Alt+R} 恢复最近的场景。开启自动恢复后，将主窗口最小化，再切回原应用。本次运行中识别过、画面未变的选区会直接恢复。")),
        ("follow", "自动跟随窗口与滚动", p("在「设置 → 常用」开启「跟随窗口，切走时隐藏」和「跟随页面滚动」。开始阅读或恢复场景后，滚动原页面时阅读区会自动跟随。切走时保留进度，切回继续读。")),
        ("reattach", "找回移位的选区", p("正常阅读时自动跟随，工具栏不显示「重吸附」，也不占用 {Ctrl+Alt+R}。") +
         p("在[工作台](workbench)编辑已有选区时，点「重吸附」会查找原页面上的同一块文字，找到后直接覆盖并续读。若已在等待定位，让原来的文字重新露出，再按 {Ctrl+Alt+R} 或点工作台顶部的「重吸附」重试。") +
         tip("还没有选区，或原页面已经重排、缩放时，点「重新框选」选取新范围。")))

    add("free", "free", "自由模仿模式", "主窗口按 {F6} 打开自由窗。拖动正文移动窗口，拖边缘调整大小。工具栏单独显示，收起后正文位置不变。",
        ("float", "工具栏与阅读设置", shot("free-mode", "自由窗、收起按钮与阅读工具", [
            ("收起工具栏", .7, 1, 8, 25, "点左侧向下箭头只收起工具栏，正文保持原位。"),
            ("章节与进度", 11, 1, 37.5, 25, "点章名打开目录与书签，点百分比拖动跳转。"),
            ("样式与采样", 56, 1, 14, 25, "点 T 调整字体，点取景框[采样其他窗口的样式](sample)。"),
            ("不透明度与隐藏", 70.6, 1, 13.5, 25, "在半圆图标上滚动调整不透明度。眼睛控制移开隐藏。"),
            ("固定与关闭", 84.5, 1, 15, 25, "图钉可固定工具栏。× 关闭自由窗，{F6} 返回主窗口。"),
        ])),
        ("show-tools", "自动收起与唤回", p("鼠标静止 2 秒后自动收起。移入阅读区顶部 10%，或在正文上右键唤回。手动收起后需重新移入。")),
        ("float-turn", "选择翻页方式", p("点工具栏的 T，选择整页、逐行或单行。用滚轮或[阅读快捷键](arrows)翻动，{Ctrl+PageUp} 和 {Ctrl+PageDown} 换章。")))

    add("free", "sample", "采样、字体与背景", "点自由窗工具栏的取景框，在另一窗口拖选一两行样式相同的文字。",
        ("sample-how", "模仿一段文字", imitation() +
         p("取样后短暂显示匹配度。取消或采样失败会保留原样式。手动调字后，变灰的分数代表上次采样。")),
        ("type", "阅读样式", shot("free-settings", "自由窗的阅读样式与翻页选项", [
            ("采样", 63, 2, 19, 8.6, "换一个样本，保留当前位置和阅读进度。"),
            ("字形与间距", 3, 23, 94, 27.5, "行距控制上下两行间隔，边距控制文字离窗口边缘的距离。"),
            ("字色偏移", 3, 52, 94, 9, "自动取背景色后，向右拖动「字色偏移」可增强对比。"),
            ("翻页与置顶", 3, 62.5, 94, 8.5, "切换翻页方式。「窗口置顶」控制自由窗是否显示在其他窗口上方。"),
        ])),
        ("tint", "文字不清楚", p("先在半圆图标上滚动调高不透明度，再调整「字色偏移」。渐变或图片背景可换到颜色较均匀的位置。") +
         shot("free-tint68", "不同底色下的字色偏移示意")))

    add("settings", "keys", "快捷键", "下表列出默认按键。已有的自定义按键优先。",
        ("arrows", "阅读时翻页", table("默认按键", "操作", [
            ("{Ctrl+↑}", "向下滚动，下一页或下一行"),
            ("{Ctrl+↓}", "向上滚动，上一页或上一行"),
        ]) + p("这两组默认按键只在变色龙模式和自由模仿模式阅读时启用。翻动的距离取决于[翻页方式](paging)。")),
        ("global", "全局按键", table("按键", "操作", [
            ("{Ctrl+O}", "唤回主页"),
            ("{Alt+Z}", "隐藏全部窗口，再按恢复"),
            ("{Ctrl+Alt+S}", "框选阅读"),
            ("{Ctrl+Alt+R}", "恢复场景，或在[等待定位](reattach)时重试。正常阅读时不占用。"),
            ("{Ctrl+Alt+D}", "开始或结束框内调整"),
        ])),
        ("change", "更改或停用按键", p("在「设置 → 快捷键」点一项，按下新组合。要调换翻页方向，先按 {Backspace} 清空「向上滚动」和「向下滚动」，再分别录入。{Esc} 取消录入。") +
         tip("若其他应用的「打开文件」失效，请更改或清空「唤回主页」的 {Ctrl+O}。")),
        ("local", "常用窗口按键", table("按键", "操作", [
            ("{Ctrl+Shift+O}", "导入书籍"),
            ("{Ctrl+Shift+B}", "打开书架"),
            ("{F6}", "切换自由窗与主窗口"),
            ("{Ctrl+F}", "搜索正文"),
            ("{Ctrl+Enter}", "从工作台开始阅读"),
        ])))

    add("settings", "privacy", "窗口与本机数据", "原位阅读中还原主窗口，会保留阅读位置。要回到选择阅读模式的主页，按 {Ctrl+O}。",
        ("tray", "最小化到托盘或退出程序", p("主窗口的 × 默认收进托盘。想直接退出，在「设置 → 常用 → 点击关闭按钮」选「退出程序」。图标都隐藏时，再次运行「变色龙.exe」也能唤回。") +
         shot("settings-general", "任务栏、托盘与主窗口关闭设置", crop=(.247,.067,.964,.357))),
        ("hover", "移开时隐藏正文", p("在「设置 → 常用」开启「移开鼠标隐藏正文」。移回原阅读区即可继续读。")),
        ("share", "截图与共享", p("「从截图和录屏中排除」取决于系统和采集工具。共享前请隐藏窗口并核对接收端画面。")),
        ("data", "本机数据", p("设置、书架路径、进度和场景保存在 %LOCALAPPDATA%\\Chameleon。场景菜单可以移除预览与窗口标题。")))

    add("settings", "faq", "常见问题", "阅读位置对不上时，先回到原窗口。仍然错位，可在工作台[重吸附](reattach)。",
        ("return", "怎样直接回到主页", p("已有阅读区时默认打开工作台。手动切到书架、设置等页面后，唤回时会保留所选页面。按 {Ctrl+O} 直接回主页。")),
        ("blank", "框选后没看到正文", p("检查原窗口是否被遮挡。回到工作台确认右侧有勾选的正文行。若原位置没有文字，请用[自由窗](free)。")),
        ("wheel-faq", "滚轮滚动了网页", p("开启变色龙工具栏中的「滚轮翻页」，指针放在正文内并松开 {Ctrl}。保留原图的区域仍由原应用处理。")),
        ("feedback", "反馈识别问题", p("工作台按 {Ctrl+Shift+D} 导出诊断包。普通日志不含截图或正文，诊断包可能包含原图和识别内容，分享前请检查。")))
    return articles


GROUPS = {
    "start": "开始",
    "books": "书架",
    "capture": "变色龙模式",
    "free": "自由模仿模式",
    "settings": "设置与帮助",
}


def build():
    pages = manual()
    nav = []
    labels = {"free": "使用自由窗"}
    for group, name in GROUPS.items():
        links = "".join(f'<a href="#{key}">{labels.get(key, title)}</a>' for g, key, title, *_ in pages if g == group)
        nav.append(f"""<details open><summary>{icon(group)}{name}{icon("down")}</summary>
            <div>{links}</div></details>""")
    content = []
    for i, (group, key, title, brief, sections) in enumerate(pages):
        parts = "".join(
            f'<section id="{part}"><h2><a href="#{part}">{caption}</a></h2>{body}</section>'
            for part, caption, body in sections
        )
        turns = ""
        for off, label, arrow in [(-1, "上一篇", "prev"), (1, "下一篇", "next")]:
            if not 0 <= i + off < len(pages):
                continue
            _, target, dest, *_ = pages[i + off]
            turns += f'<a class="{arrow}" href="#{target}"><span>{label}</span>{icon(arrow)}{dest}</a>'
        category = f'<div class="category">{GROUPS[group]}</div>' if GROUPS[group] != title else ""
        content.append(f"""<article id="{key}" data-group="{GROUPS[group]}">
            {category}
            <h1 tabindex="-1">{title}</h1><p class="lead">{fmt(brief)}</p>{parts}
            <nav class="turns" aria-label="相邻文章">{turns}</nav>
            </article>""")

    themes = "".join(f'<button data-theme="{value}" title="{title}" aria-label="{title}" aria-pressed="{str(value=="auto").lower()}">{icon(value)}</button>'
                     for value, title in [("light", "浅色"), ("dark", "深色"), ("auto", "跟随系统")])
    logo = artwork(ROOT / "chameleon.png", (96, 96))[2]
    return f"""<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="color-scheme" content="light dark">
<title>使用文档 · 变色龙</title>
<link rel="icon" type="image/webp" href="{logo}">
<style>{CSS}</style>
</head>
<body>
<a href="#content" class="skip">跳到正文</a>
<div class="layout">
    <aside id="sidebar">
        <div id="sidebarBody">
            <div class="brand">
                <a href="#start"><img width="31" height="31" alt="" src="{logo}">变色龙</a>
                <button class="icon desktop" id="collapse" title="收起侧栏" aria-label="收起侧栏">{icon("rail")}</button>
                <button class="icon mobile dismiss" title="关闭目录" aria-label="关闭目录">{icon("close")}</button>
            </div>
            <button class="openSearch" data-search>{icon("search")}搜索文档<kbd>Ctrl</kbd><kbd>K</kbd></button>
            <nav class="tree" aria-label="使用文档目录">{''.join(nav)}</nav>
            <footer><small>{VERSION}</small><div role="group" aria-label="外观">{themes}</div></footer>
        </div>
    </aside>
    <div class="canvas">
        <header>
            <button class="icon" id="toggle" aria-label="展开目录" title="展开目录">{icon("menu")}</button>
            <a href="#start" class="brandMini">变色龙　使用文档</a>
            <button class="icon" data-search title="搜索文档" aria-label="搜索文档">{icon("search")}</button>
            <button class="icon small-toc" id="outlineOpen" title="本页目录" aria-label="本页目录">{icon("toc")}</button>
        </header>
        <div class="columns">
            <main id="content" tabindex="-1">{''.join(content)}</main>
            <aside id="outline">
                <nav id="outlineBody" aria-label="本页目录">
                    <div>{icon("toc")} 本页目录 <button class="icon dismiss" aria-label="关闭本页目录">{icon("close")}</button></div>
                    <div id="onPage"></div>
                </nav>
            </aside>
        </div>
    </div>
</div>
<dialog id="drawer" aria-label="文档目录"></dialog>
<dialog id="finder" aria-label="搜索使用文档">
    <div class="field">
        {icon("search")}
        <input id="query" type="search" enterkeyhint="search" role="combobox" aria-controls="results"
            aria-expanded="true" aria-autocomplete="list" autocomplete="off" placeholder="搜索功能、快捷键或问题" aria-label="输入搜索内容">
        <button class="icon dismiss" title="关闭搜索" aria-label="关闭搜索">{icon("close")}</button>
    </div>
    <div id="count" role="status"></div>
    <div id="results" role="listbox" aria-label="搜索结果"></div>
    <div class="hints"><span><kbd>↑</kbd><kbd>↓</kbd> 选择</span><span><kbd>Enter</kbd> 打开</span><span><kbd>Esc</kbd> 关闭</span></div>
</dialog>
<dialog id="viewer" aria-labelledby="imageTitle">
    <div><strong id="imageTitle"></strong><button class="icon dismiss" title="关闭图片" aria-label="关闭图片">{icon("close")}</button></div>
    <div class="fullImage"><img alt="" role="button" tabindex="0" aria-pressed="false"></div>
</dialog>
<script>{JS}</script>
</body>
</html>"""

CSS = """
:root {
  color-scheme:light;
  --bg:#f5f6f8; --paper:#fff; --text:#191c22; --muted:#5c6676; --weak:#647084; --border:#e2e5ea;
  --accent:#1a5ad9; --active:#e5eeff; --hover:#edf0f4; --chip:#f6f8fb; --art:#eef2f7; --paper-demo:#fff;
  --tip:#eff5ff; --tip-text:#2a4870; --key-shadow:#d6dae2;
  --bar:16.25rem; --gap:clamp(1.75rem,3vw,3rem); --pad:clamp(1.5rem,3vw,3rem);
  --header:0px;
  font:100%/1.72 "Segoe UI","Microsoft YaHei UI","Microsoft YaHei","PingFang SC",sans-serif;
}
:root[data-mode=dark] {
  color-scheme:dark;
  --bg:#15181d; --paper:#1b1f25; --text:#edf1f6; --muted:#b4bece; --weak:#a2aebf; --border:#323943;
  --hover:#272e38; --accent:#92baff; --active:#233c62; --chip:#2b313b; --art:#242c35; --paper-demo:#191d22;
  --tip:#1e3047; --tip-text:#d6e5fa; --key-shadow:#454e5d;
}
*,*::before,*::after{box-sizing:border-box}
[hidden]{display:none!important}
body,button,input,dialog{margin:0;color:var(--text);font:inherit}
html{scrollbar-gutter:stable;scroll-padding-block-start:calc(var(--header) + 1.5rem)}
body{background:var(--bg);overflow-wrap:anywhere}
button,input,dialog{background:none;border:0;padding:0}
button,summary{cursor:pointer;touch-action:manipulation}
button,summary,a{transition:color .15s,background-color .15s,border-color .15s}
button{border-radius:.5rem}button:active{filter:brightness(.93)}
button,a,summary{-webkit-tap-highlight-color:transparent}
:focus-visible{outline:2px solid var(--accent);outline-offset:3px}
:where(.tree,.flip,.demo-tabs,.hints,footer) :focus-visible{outline-offset:-2px}
a{text-decoration:none;color:inherit}svg{width:1.14rem;height:1.14rem;fill:none;stroke:currentColor;stroke-width:1.65;stroke-linejoin:round;stroke-linecap:round;vertical-align:middle;flex:none}
main:focus,h1:focus{outline:0}
strong,b,h1,h2{font-weight:650}h1,h2{line-height:1.42;letter-spacing:.002em}
h1{font-size:clamp(1.7rem,2vw,2.03rem);margin:.6rem 0 .5rem}
h2{font-size:1.34rem;margin:2.25rem 0 .85rem}
h2 a{position:relative}h2 a:hover,h2 a:focus-visible{color:var(--accent)}
h2 a::before{position:absolute;right:100%;padding-right:.28em;content:"#";opacity:0;color:var(--accent)}
h2 a:hover::before,h2 a:focus-visible::before{opacity:1}
p{margin:.62rem 0 1.1rem}ol{margin:.72rem 0 1.15rem;padding-inline-start:1.6rem}
li{padding-left:.2rem;margin:.35rem 0}
li::marker{color:var(--muted);font-variant-numeric:tabular-nums}
main :is(p,li,td,figcaption,.tip) a{color:var(--accent);text-decoration:underline;text-decoration-color:color-mix(in srgb,var(--accent),transparent 64%);text-underline-offset:.24em}
main :is(p,li,td,figcaption,.tip) a:hover{text-decoration-color:var(--accent)}
.file-path{font:500 .9rem/1.6 "Cascadia Mono",Consolas,monospace;user-select:all;overflow-wrap:anywhere}
.chord{display:inline-flex;align-items:center;gap:.2rem;flex-wrap:wrap;vertical-align:.04em;max-width:100%;padding:0 .06rem}
kbd{font:500 .81rem/1.4 "Cascadia Mono",Consolas,monospace;padding:.06rem .34rem;border:1px solid var(--border);
  border-radius:.3rem;box-shadow:0 1px var(--key-shadow);background:var(--chip);color:var(--muted);white-space:nowrap}
.plus{font-size:.85rem;color:var(--weak)}
.icon{width:2.25rem;height:2.25rem;display:inline-grid;place-items:center;color:var(--muted);flex:none}
.icon:hover{background:var(--hover);color:var(--text)}
.skip{position:fixed;left:1rem;top:1rem;transform:translateY(-200%);padding:.5rem 1rem;color:var(--accent);
  z-index:20;border-radius:.5rem;background:var(--paper)}
.skip:focus{transform:none}
.layout{display:grid;grid-template-columns:var(--bar) minmax(0,1fr);max-width:110rem;margin-inline:auto}
#sidebar{position:sticky;top:0;height:100dvh}
#sidebarBody{display:flex;flex-direction:column;height:100%;min-height:0;gap:.95rem;padding:1rem .9rem .72rem}
.brand,.brand a,.openSearch,footer,footer div,header,.field,.hints,#outlineBody>div:first-child{display:flex;align-items:center}
.brand{justify-content:space-between}
.brand a{font-size:1.15rem;line-height:1.3;font-weight:650;gap:.65rem;padding-left:.22rem}
.brand img{border-radius:.48rem;width:2rem;height:2rem}
.mobile,#sidebar .dismiss,#outline .dismiss,header{display:none}
.openSearch{font-size:.86rem;color:var(--muted);border:1px solid var(--border);padding:.45rem .5rem .45rem .64rem;gap:.25rem}
.openSearch svg{width:1rem;margin-right:.16rem}.openSearch kbd:first-of-type{margin-left:auto}
.openSearch kbd{font-size:.73rem;background:var(--paper);box-shadow:none;padding:.05rem .3rem}
.openSearch:hover{background:var(--paper);color:var(--text)}
.tree{flex:1;min-height:0;overflow:auto;overscroll-behavior:contain;scrollbar-width:thin;padding-bottom:.6rem}
.tree details+details{margin-top:.24rem}
.tree summary,.tree a{display:flex;align-items:center;line-height:1.52;color:var(--muted);min-height:2.2rem;border-radius:.5rem}
.tree summary{gap:.6rem;list-style:none;font-size:.91rem;padding:.48rem .6rem;color:var(--text);font-weight:550}
.tree summary::-webkit-details-marker{display:none}
.tree summary svg{width:1.08rem;height:1.08rem;color:var(--muted)}
.tree summary svg:last-child{margin-left:auto;width:.89rem;transform:rotate(-90deg)}
.tree details[open] summary svg:last-child{transform:none}
.tree details>div{position:relative;isolation:isolate}
.tree details>div::before{content:"";position:absolute;left:1.13rem;top:.3rem;bottom:.3rem;border-left:1px solid var(--border);z-index:-1}
.tree a{font-size:.89rem;padding:.38rem .4rem .38rem 2.27rem}
.tree summary:hover,.tree a:hover{background:var(--hover);color:var(--text)}
.tree a[aria-current=page]{background:var(--active);color:var(--accent);font-weight:550}
footer{justify-content:space-between;color:var(--muted);font-size:.95rem;padding-inline:.3rem}
footer div{background:var(--hover);border-radius:.55rem;padding:.15rem}
footer button{width:2rem;height:1.9rem;color:var(--muted)}
footer button svg{width:1rem;height:1rem}
footer button[aria-pressed=true]{color:var(--text);background:var(--paper);box-shadow:0 1px 3px #12182114}
.canvas{background:var(--paper);min-width:0;margin:.55rem .6rem .55rem 0;border:1px solid var(--border);
  border-radius:.72rem;min-height:calc(100dvh - 1.1rem)}
.columns{display:grid;grid-template-columns:minmax(0,48rem) minmax(10rem,12rem);gap:clamp(2.25rem,4.8vw,5.25rem);
  justify-content:center;max-width:71rem;margin:auto;padding:2.55rem var(--pad) 4rem}
.category{color:var(--accent);font-size:.88rem;font-weight:500}
.lead{color:var(--muted);line-height:1.85;font-size:1.03rem;margin:.68rem 0 1.65rem}
#outlineBody>div:first-child{gap:.44rem;color:var(--muted);font-size:.9rem}
#outlineBody>div:first-child svg{width:1rem}
#outlineBody{position:sticky;top:calc(var(--header) + 1.35rem);padding-top:.5rem;font-size:.88rem;
    max-height:calc(100dvh - var(--header) - 3rem);overflow:auto;scrollbar-width:thin}
#onPage{margin:.72rem 0 0 .54rem;border-left:1px solid var(--border)}
#onPage a{display:block;font-size:.86rem;color:var(--muted);padding:.4rem .25rem .4rem .86rem;position:relative;line-height:1.57}
#onPage a:hover,#onPage a[aria-current=location]{color:var(--accent)}
#onPage a[aria-current=location]::before{position:absolute;content:"";width:2px;left:-1px;top:.45rem;bottom:.45rem;background:var(--accent)}
#onPage a:focus-visible{outline-offset:-2px}
header{position:sticky;top:0;z-index:4;padding:.52rem var(--pad);gap:.5rem;background:var(--paper);border-bottom:1px solid var(--border)}
.brandMini{margin-right:auto;font-weight:620;font-size:.92rem;white-space:nowrap}
.small-toc{display:none}
.layout.collapsed{grid-template-columns:minmax(0,1fr)}
.collapsed #sidebar{display:none}
.collapsed .canvas{margin-left:.55rem}
.collapsed header{display:flex;border-radius:.72rem .72rem 0 0}
table{width:100%;border-collapse:separate;border-spacing:0;font-size:.95rem;margin:1.25rem 0 1.65rem;border:1px solid var(--border);
  overflow:hidden;border-radius:.6rem;text-align:left}
th,td{padding:.68rem 1rem;vertical-align:top;line-height:1.75}
th{background:var(--chip);font-weight:600}th:first-child{width:34%}td{border-top:1px solid var(--border)}
td:first-child{font-weight:550}td+td{color:var(--muted)}
.tip{background:var(--tip);border-radius:.72rem;color:var(--tip-text);display:flex;align-items:flex-start;gap:.72rem;
  padding:.96rem 1.1rem;font-size:.94rem;margin:1.38rem 0}
.tip svg{margin-top:.17rem;color:var(--accent)}
.turns{margin-top:2.6rem;display:flex;border-top:1px solid var(--border);padding-top:1.15rem;gap:1rem}
.turns a{display:grid;align-items:center;color:var(--accent);column-gap:.2rem;max-width:50%;font-size:.96rem}
.turns span{font-size:.81rem;color:var(--muted);grid-column:1/-1}
.turns svg{height:.9rem}
.turns a.prev{grid-template-columns:auto 1fr}
.turns a.next{grid-template-columns:1fr auto;text-align:right;margin-left:auto}
.turns a.next svg{order:2}
.turns a:hover{color:var(--text)}
figure{margin:1.38rem 0 1.7rem}
.mat,.desk{border:1px solid var(--border);border-radius:.75rem;background:linear-gradient(130deg,var(--art),color-mix(in srgb,var(--art),#a08cb9 7%));
  padding:clamp(1rem,3vw,2rem)}
.plate{position:relative;margin:auto;isolation:isolate}
.zoom,.zoom img,.fullImage img{display:block;width:100%;height:auto}
.zoom{background:#fff;box-shadow:0 7px 17px #19284317,0 1px 4px #19284310;overflow:hidden;cursor:zoom-in;position:relative}
.zoom span{position:absolute;right:.45rem;bottom:.45rem;display:grid;place-items:center;width:2rem;height:2rem;border-radius:.42rem;
  color:white;background:#151e31ce;opacity:0;transition:opacity .12s}
.zoom:hover span,.zoom:focus-visible span{opacity:1}
.pin{position:absolute;background:transparent;border:2px solid transparent;border-radius:.42rem;min-height:1.1rem}
.pin span{display:grid;place-items:center;width:1.58rem;aspect-ratio:1;position:absolute;left:0;top:0;transform:translate(-60%,-62%);
    font:700 .84rem/1 "Segoe UI",sans-serif;color:white;background:#24324a;
    border-radius:50%;border:2px solid white;box-shadow:0 1px 5px #26395226}
.pin:hover,.pin[aria-pressed=true],.pin:focus-visible{border-color:#2664e9;background:#2664e910}
.pin:hover span,.pin[aria-pressed=true] span,.pin:focus-visible span{background:#255cdf}
.pin[aria-pressed=true]{box-shadow:0 0 0 2px #fff8}
figcaption{font-size:.92rem;display:flex;align-items:center;gap:.65rem;justify-content:space-between;color:var(--muted);line-height:1.68;padding:.82rem .1rem 0}
figcaption b{color:var(--text)}
.switch{display:grid;align-items:center}
.switch>div{grid-area:1/1}.switch>div[hidden]{display:block!important;visibility:hidden}
.flip{display:flex;align-items:center;gap:.28rem;flex:none;font:500 .82rem "Segoe UI",sans-serif;font-variant-numeric:tabular-nums}
.flip button{width:2.15rem;height:2.15rem;display:grid;place-items:center;color:var(--muted)}
.flip button:hover{background:var(--hover);color:var(--text)}
.flip svg{width:.88rem}
.lesson img{display:block;max-width:100%;height:auto;margin:auto;border-radius:.5rem}
#playLesson{font-size:.9rem;padding:.5rem .94rem;color:var(--accent);background:var(--active);font-weight:600}
#playLesson:hover{box-shadow:inset 0 0 0 1px var(--accent)}
.demo-tabs{display:flex;flex-wrap:wrap;gap:.28rem;margin:0 0 .6rem}
.demo-tabs button{font-size:.9rem;color:var(--muted);padding:.43rem .92rem}
.demo-tabs button:hover{background:var(--hover)}
.demo-tabs button[aria-pressed=true]{background:var(--active);color:var(--accent)}
.desk{padding:1.65rem 1.2rem}
.paper{max-width:26rem;margin:auto;background:var(--paper-demo);padding:1.25rem 1.7rem;border-radius:.7rem;box-shadow:0 6px 19px #19284316}
.paper-top{font-size:1.09rem;font-weight:650;margin-bottom:.7rem}
.records{position:relative;font-size:1.01rem;line-height:2;padding:.4rem}
.records>div{display:flex;gap:.77rem}
.records>div>span~span,.desk[data-phase="2"] .records>div>span:first-of-type{display:none}
.desk[data-phase="2"] .records>div>span~span{display:block}
.records b{color:var(--muted);font-weight:600}
.desk[data-phase="0"] .records{outline:2px solid var(--accent);background:color-mix(in srgb,var(--accent),transparent 93%)}
.ghost{width:80%;height:5px;background:var(--border);border-radius:3px;margin:.9rem 0 0}
.records .meter{display:none;position:absolute;width:42%;height:1.1rem;left:29%;bottom:.15rem;background:#252931d9;border-radius:.9rem;
  padding:.4rem .54rem}
.desk[data-phase="1"] .meter{display:block}
.meter i{display:block;background:#93c2ff;height:100%;width:76%;border-radius:4px;animation:progress 1.8s ease infinite}
@keyframes progress{0%{width:0%}90%,100%{width:100%}}
html:has(dialog[open]){overflow:hidden}
dialog{border:1px solid var(--border);border-radius:1rem;overflow:hidden;background:var(--paper);
  margin:auto;padding:0;max-height:90dvh;box-shadow:0 12px 64px #11172229}
dialog[open]{animation:arrive .16s ease-out}
@keyframes arrive{from{opacity:0;transform:translateY(-6px)}}
dialog::backdrop{background:rgb(19 28 44 / .36)}
#drawer{margin:0 auto 0 0;width:min(88vw,20rem);height:100dvh;max-height:100dvh;border-radius:0;border:none;background:var(--bg)}
#drawer #outlineBody{padding:1rem 1.3rem;max-height:100dvh}
#drawer .dismiss{margin-left:auto}
#finder{margin:10svh auto auto;width:min(92vw,40rem)}
.field{border-bottom:1px solid var(--border);padding:.75rem 1rem;gap:.75rem}
.field>svg{color:var(--muted)}
.field input{flex:1;min-width:0;outline:none;padding:.3rem 0}
.field:focus-within{box-shadow:inset 0 -2px var(--accent)}
#count{font-size:.83rem;color:var(--weak);padding:.78rem 1.22rem .45rem}
#results{max-height:min(55svh,27rem);overflow-y:auto;overscroll-behavior:contain;padding:0 .55rem .55rem;scrollbar-width:thin}
#results>button{display:block;text-align:left;width:100%;padding:.62rem .72rem}
#results>button[aria-selected=true]{background:var(--active)}
#results strong{display:block;font-size:.97rem}
#results small{display:block;font-size:.84rem;color:var(--muted);overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
mark{background:none;color:var(--accent);font-weight:650}
.hints{gap:1rem;color:var(--muted);padding:.72rem 1.25rem;font-size:.8rem;border-top:1px solid var(--border);flex-wrap:wrap}
.hints kbd{font-size:.74rem;margin-right:.1rem}
#viewer{max-width:min(96vw,96rem);max-height:96dvh}
#viewer>div:first-child{display:flex;align-items:center;justify-content:space-between;gap:.8rem;padding:.42rem .85rem;font-size:.95rem}
.fullImage{overflow:auto;max-height:calc(96dvh - 3.4rem);background:var(--art)}
.fullImage img{width:auto;max-width:100%;cursor:zoom-in}
.fullImage img.big{max-width:none;cursor:zoom-out}
.fullImage img:focus-visible{outline-offset:-2px}
@media(max-width:71.875em){
  .layout{--bar:14.7rem}
  .columns{grid-template-columns:minmax(0,48rem);padding-top:2rem}
  #outline{display:none}
  header{display:flex}
  #toggle{display:none}
  .collapsed #toggle,.small-toc{display:inline-grid}
  .brandMini{font-size:.88rem;color:var(--muted)}
}
@media(max-width:53.75em){
  .layout{display:block}
  #sidebar,.desktop{display:none}.mobile,#toggle{display:inline-grid}
  .canvas,.collapsed .canvas{margin:0;border:none;border-radius:0;min-height:100svh}
  header{padding-inline:.9rem}
  .columns{padding-top:1.45rem}
  .tree summary,.tree a{min-height:2.7rem}
  .icon,.flip button{width:2.65rem;height:2.65rem}
  .tree summary,.tree a{font-size:.95rem}
}
@media(max-width:38.75em){
  :root{--pad:1.08rem}
  h1{font-size:1.75rem}h2{font-size:1.23rem}h2 a::before{display:none}
  .lead{font-size:1rem}
  th,td{padding:.5rem .62rem;font-size:.9rem}
  .plus{font-size:.7rem}
  .chord{gap:.21rem}
  figcaption{flex-wrap:wrap;gap:.1rem}
  .flip{margin-left:auto}
  .mat{padding:1.13rem .94rem}
  .pin span{width:1.32rem;font-size:.72rem}
  .demo-tabs button{padding:.5rem .58rem;font-size:.87rem}
  .paper{padding:1rem .78rem}
  .desk{padding:.8rem .6rem}
  .records{font-size:.9rem}
  .records>div{gap:.46rem}
  .field{padding:.42rem .75rem}
  .hints{display:none}
  #finder{margin:5svh auto auto}
}
@media(max-width:31em){
  #free .pin:nth-of-type(2){min-width:1.45rem}
  #keys :is(table,tbody,tr,td){display:block}
  #keys thead{position:absolute;width:1px;height:1px;overflow:hidden;clip-path:inset(50%)}
  #keys tr+tr{border-top:1px solid var(--border)}
  #keys td{padding:.8rem .9rem .2rem;border-top:0}
  #keys td+td{padding:.1rem .9rem .7rem}
}
@media(max-width:19.85em){
  .brandMini{overflow:hidden;text-overflow:ellipsis}
}
@media(max-height:490px){#finder{margin:1.2svh auto auto}.hints{display:none}#results{max-height:49svh}}
@media(prefers-reduced-motion:reduce){*,*::before,*::after{animation:none!important;transition:none!important}}
@media print{
  html,body{background:white;color:black;color-scheme:light}
  #sidebar,#outline,header,dialog,button.pin,.flip,.turns,button.zoom span{display:none!important}
  .layout,.canvas,.columns,article[hidden],.switch>div[hidden]{display:block!important;border:0;visibility:visible}
  article{break-before:page}
  .switch{display:block}
  .switch>div{padding:.3rem 0}
  figure,table{break-inside:avoid}
}
"""

JS = r"""
(() => {
    const $ = (q, root=document) => root.querySelector(q);
    const all = (q, root=document) => Array.from(root.querySelectorAll(q));
    const id = key => document.getElementById(key);
    const layout = $('.layout'), sidebar = id('sidebarBody'), outline = id('outlineBody');
    const drawer = id('drawer'), finder=id('finder'), viewer=id('viewer');
    const pages = all('article'), tree = $('.tree'), locationList=id('onPage');
    const play=id('playLesson'), scene=$('.lesson img'), poster=scene.src;
    let lessonTimer;
    function endLesson(){
        if(!lessonTimer)return;
        clearTimeout(lessonTimer);
        lessonTimer=undefined;
        scene.src=poster;
        play.textContent='重新播放';
    }
    play.onclick=()=>{
        if(lessonTimer){endLesson();return}
        scene.src=play.dataset.src;
        play.textContent='停止演示';
        lessonTimer=setTimeout(endLesson,+play.dataset.time);
    };
    document.addEventListener('visibilitychange',()=>{if(document.hidden)endLesson()});
    const phone = matchMedia('(max-width:53.75em)');
    const night = matchMedia('(prefers-color-scheme: dark)');
    const articleTitle = page => $('h1',page).textContent;
    const selected = (button,on) => button.setAttribute('aria-pressed',String(on));
    let page, sections=[], tocLinks=[], keyword='', highlighted=0;
    let theme='auto', scrollScheduled=false;
    function setTheme(choice){
        theme=choice;
        document.documentElement.dataset.mode=choice==='auto'?(night.matches?'dark':'light'):choice;
        for(const item of all('[data-theme]')) selected(item,item.dataset.theme===choice);
    }
    setTheme(theme);
    night.addEventListener('change',()=>setTheme(theme));
    for (const item of all('[data-theme]')) item.onclick=()=>setTheme(item.dataset.theme);
    function alignHeader(){
        document.documentElement.style.setProperty('--header',$('header').offsetHeight+'px');
    }
    new ResizeObserver(alignHeader).observe($('header'));
    alignHeader();
    function visibleWithin(node,parent){
        const a=node.getBoundingClientRect(),b=parent.getBoundingClientRect();
        if(a.top<b.top+4)parent.scrollTop+=a.top-b.top-4;
        if(a.bottom>b.bottom-4)parent.scrollTop+=a.bottom-b.bottom+4;
    }
    function markToc(){
        const header=$('header').offsetHeight+54;
        let current=0;
        for (let i=0;i<sections.length;i++){
            if(sections[i].getBoundingClientRect().top <= header) current=i;
        }
        if (scrollY>6 && document.documentElement.scrollHeight-innerHeight-scrollY<3) current=sections.length-1;
        tocLinks.forEach((node,n)=>{
            if(n===current)node.setAttribute('aria-current','location');
            else node.removeAttribute('aria-current');
        });
        if(tocLinks[current]) visibleWithin(tocLinks[current],outline);
        scrollScheduled=false;
    }
    addEventListener('scroll',()=>{if(!scrollScheduled){scrollScheduled=true;requestAnimationFrame(markToc)}},{passive:true});
    function acceptHash(hash){
        const raw = hash.replace(/^#/,'');
        const el = id(raw);
        return el?.matches('article,section') ? el : id('start');
    }
    function locationView(focus=false){
        endLesson();
        const dest=acceptHash(location.hash);
        page=dest.closest('article');
        for(const p of pages) p.hidden=p!==page;
        document.title=articleTitle(page)+' · 使用文档 · 变色龙';
        for(const link of all('a',tree)){
            if(link.hash==='#'+page.id) {
                link.setAttribute('aria-current','page');
                link.closest('details').open=true;
                visibleWithin(link,tree);
            }else link.removeAttribute('aria-current');
        }
        sections=all('section',page);
        tocLinks=sections.map(section=>{
            const anchor=document.createElement('a');
            anchor.href='#'+section.id;
            anchor.textContent=$('h2',section).textContent;
            return anchor;
        });
        locationList.replaceChildren(...tocLinks);
        if(focus) $(dest===page?'h1':'h2 a',dest).focus({preventScroll:true});
        alignHeader();
        if(dest===page) scrollTo(0,0);
        else dest.scrollIntoView({block:'start'});
        markToc();
    }
    function openArticle(hash){
        closeDrawer();
        if(location.hash!==hash) history.pushState(null,'',hash);
        locationView(true);
    }
    history.scrollRestoration='manual';
    document.addEventListener('click',e=>{
        const a=e.target.closest('a[href^="#"]');
        if(!a||e.ctrlKey||e.shiftKey||e.metaKey||e.altKey||e.button!==0||a.hash==='#content')return;
        e.preventDefault();
        openArticle(a.hash);
    });
    addEventListener('hashchange',()=>locationView(true));
    // The drawers reuse the desktop navigation, including its expanded state.
    function closeDrawer(){
        if(!drawer.open)return;
        drawer.close();
        restoreNav();
    }
    function restoreNav(){
        if(drawer.contains(sidebar)) id('sidebar').append(sidebar);
        if(drawer.contains(outline)) id('outline').append(outline);
    }
    function openDrawer(content){
        drawer.append(content);
        drawer.showModal();
        $('.dismiss',content).focus();
        if(content===sidebar)visibleWithin($('[aria-current=page]',tree),tree);
    }
    drawer.addEventListener('close',()=>{if(!drawer.open)restoreNav()});
    function toggleRail(hide){
        layout.classList.toggle('collapsed',hide);
        alignHeader();
        id(hide?'toggle':'collapse').focus({preventScroll:true});
    }
    id('collapse').onclick=()=>toggleRail(true);
    id('toggle').onclick=()=>phone.matches ? openDrawer(sidebar) : toggleRail(false);
    id('outlineOpen').onclick=()=>openDrawer(outline);
    addEventListener('resize',()=>{
        if(drawer.open && ((drawer.contains(sidebar)&&!phone.matches)||
            (drawer.contains(outline)&&!matchMedia('(max-width:71.875em)').matches)))closeDrawer();
        alignHeader();
        requestAnimationFrame(markToc);
    });
    for(const dialog of [drawer,finder,viewer]){
        dialog.addEventListener('click',e=>{
            const box=dialog.getBoundingClientRect();
            if(e.target.closest('.dismiss')||e.target===dialog &&
                (e.clientX<box.left||e.clientX>box.right||e.clientY<box.top||e.clientY>box.bottom))dialog.close();
        });
    }
    for(const plate of all('.plate')){
        const pins=all('.pin',plate), figure=plate.closest('figure');
        $('.zoom',plate).onclick=()=>{
            const src=$('.shot',plate),img=$('img',viewer);
            img.classList.remove('big');selected(img,false);
            img.src=src.src;img.alt=src.alt;
            id('imageTitle').textContent=src.alt;
            viewer.showModal();
            $('.dismiss',viewer).focus();
            $('.fullImage',viewer).scrollTo(0,0);
        };
        if(!pins.length) continue;
        const buttons=all('.flip button',figure);
        const descriptions=all('.switch>div',figure);
        const number=$('.flip span',figure);
        let choice=0;
        function show(index,focus=false){
            choice=(index+pins.length)%pins.length;
            pins.forEach((pin,i)=>{
                descriptions[i].hidden=i!==choice;
                selected(pin,i===choice);
                pin.tabIndex=i===choice?0:-1;
            });
            number.textContent=(choice+1)+' / '+pins.length;
            number.setAttribute('aria-label',descriptions[choice].textContent);
            if(focus)pins[choice].focus();
        }
        pins.forEach((pin,i)=>{
            pin.onclick=()=>show(i);
            pin.onkeydown=e=>{
                if(e.key==='ArrowRight'||e.key==='ArrowLeft'){
                    e.preventDefault();show(i+(e.key==='ArrowRight'?1:-1),true);
                }
            };
        });
        buttons[0].onclick=()=>show(choice-1);
        buttons[1].onclick=()=>show(choice+1);
        show(0);
    }
    const fullImage=$('.fullImage img');
    fullImage.onclick=()=>selected(fullImage,fullImage.classList.toggle('big'));
    fullImage.onkeydown=e=>{
        if(e.key==='Enter'||e.key===' '){e.preventDefault();fullImage.click()}
    };
    for(const control of all('.demo-tabs button')){
        control.onclick=()=>{
            const demo=control.closest('.demo');
            all('.demo-tabs button',demo).forEach((b,i)=>{
                selected(b,b===control);
                if(b===control) $('.desk',demo).dataset.phase=i;
                all('figcaption>div',demo)[i].hidden=b!==control;
            });
        };
    }
    // A small, local index. Substring matches work for Chinese and punctuation
    // independent shortcut queries (e.g. "Ctrl Shift O" and "ctrl+shift+o").
    const query=id('query'),results=id('results'),count=id('count');
    const norm=s=>s.toLowerCase().replace(/[\s+⇧「」·，。；、!?：]+/gu,'');
    const aliases={
        start:'如何用 开始 使用说明', install:'下载 运行 安装包 安装版 安装目录 便携包 便携版 Setup EXE ZIP 迁移 版本 更新 升级 卸载', back:'退出 还原 主页 唤回 关闭 隐藏',
        books:'书籍 小说 电子书 文件 导入 书签 目录 起点',capture:'截图 原位 覆盖 换文 替换 识别',
        sources:'书源 网上搜书 搜索小说 作者 目录 检索 So Novel sonovel', preview:'试读 预览 直接下载 不试读 章节数 章节总数 总章数 字数 大小 体积 小说大小 书籍大小 未提供 最新章节 最后一章 并发上限 下载速度 路上限', download:'下载小说 加入书架 上一章 下一章 取消下载',
        missing:'待合并清单 章节失败 漏章 缺章留空 空白章节 继续合并 重启恢复',patch:'查找其他版本 换源 补入缺章 补章 补齐章节 重新选择 替换正文 完成合并',location:'保存位置 下载目录 下载路径 更改位置 更改下载目录 打开文件夹 文件路径 TXT',
        reader:'鼠标 书本 图钉 工具按钮', free:'迷你阅读 隐身模式 自由模式 小窗 透明窗 模仿字体 独立工具栏 工具栏占用 正文空白',
        sample:'吸色 字型 模仿颜色 格式 模拟字体',tint:'透明度 半透明 字色偏移 取色',scenes:'吸附 滚动跟随',
        follow:'自动吸附 自动重吸附 页面滚动 切屏 跟随窗口', reattach:'重吸附 手动重吸附 定位失败 重定位 位置变化 续读 Ctrl+Alt+R',
        edit:'微调 调试 拖字', workbench:'识别 排版 列表 默认工作台 唤回窗口',regions:'补行 跳过图标 保护',
        draw:'手动分区 手动区域 更准确 漏字',keep:'选择保留原图区域 保留原图 不覆盖 保留图标 保留按钮',
        arrows:'Ctrl+↑ Ctrl+↓ Ctrl+上 Ctrl+下 Ctrl+Up Ctrl+Down Ctrl+ArrowUp Ctrl+ArrowDown Ctrl+上键 Ctrl+下键 上一页 下一页 向下滚动 向上滚动 翻页快捷键',change:'改键 换键 自定义 录入 停用 翻页方向',
        keys:'热键 按键 按键冲突',global:'隐藏 恢复 老板键 隐身', 'show-tools':'隐藏工具栏 自动隐藏 手动折叠工具栏 收缩工具栏 找回 顶部 右键 图钉 固定',privacy:'数据 日志 隐私',
        tray:'托盘 点击关闭按钮 点关闭按钮 关闭窗口 右上角 关闭主界面 关闭软件 最小化 直接关闭 退出程序 任务栏 找不到窗口 无法唤回', share:'投屏 录制 视频会议', blank:'空白 没显示 看不到 抓取',feedback:'日志 错误 bug 反馈'
    };
    const index=[];
    function plan(target,page,title,text){
        index.push({target,title,group:target===page.id?page.dataset.group:articleTitle(page),
            ranked:norm(title),body:norm(text),words:norm(aliases[target]||''),text:text.trim().replace(/\s+/g,' ')});
    }
    for(const p of pages) {
        plan(p.id,p,articleTitle(p),$('.lead',p).textContent);
        for(const section of all('section',p)){
            const text=all('p,li,.tip,td,figcaption',section).map(n=>n.textContent).join(' ');
            plan(section.id,p,$('h2',section).textContent,text);
        }
    }
    function selectResult(i){
        const list=all('.result',results);
        if(!list.length){query.removeAttribute('aria-activedescendant');return}
        highlighted=(i+list.length)%list.length;
        list.forEach((opt,n)=>opt.setAttribute('aria-selected',String(n===highlighted)));
        query.setAttribute('aria-activedescendant',list[highlighted].id);
        visibleWithin(list[highlighted],results);
    }
    function find(){
        keyword=query.value.trim().slice(0,120);
        const terms=keyword.split(/\s+/).map(norm).filter(Boolean);
        const score=item=>{
            let sum=0;
            for (const term of terms){
                if(item.ranked===term)sum+=50;
                else if(item.ranked.includes(term))sum+=12;
                else if(item.words.includes(term))sum+=6;
                else if(item.body.includes(term))sum+=2;
                else return 0;
            }
            return sum;
        };
        const matches=terms.length ? index.map(item=>({item,points:score(item)}))
            .filter(m=>m.points>0).sort((a,b)=>b.points-a.points).map(m=>m.item)
            : ['start','books','sources','capture','free','sample','keys','faq'].map(t=>index.find(m=>m.target===t));
        count.textContent=!terms.length?'常用主题':matches.length?'找到 '+matches.length+' 个结果':'没找到结果。试试「采样」「托盘」或「快捷键」。';
        const options=matches.map((m,i)=>{
            const b=document.createElement('button');
            b.id='hit-'+i;b.className='result';b.tabIndex=-1;b.dataset.target=m.target;b.setAttribute('role','option');
            const head=document.createElement('strong'),small=document.createElement('small');
            const title=m.group+' · '+m.title;
            const at=keyword?title.toLowerCase().indexOf(keyword.toLowerCase()):-1;
            if(at<0)head.textContent=title;
            else{
                const mark=document.createElement('mark');
                mark.textContent=title.slice(at,at+keyword.length);
                head.append(title.slice(0,at),mark,title.slice(at+keyword.length));
            }
            const offset=Math.max(0,m.text.toLowerCase().indexOf(keyword.toLowerCase())-8);
            small.textContent=(offset?'…':'')+m.text.slice(offset);
            b.append(head,small);
            b.onpointermove=()=>{if(highlighted!==i)selectResult(i)};
            b.onmousedown=e=>e.preventDefault();
            b.onclick=()=>{finder.close();openArticle('#'+m.target)};
            return b;
        });
        results.replaceChildren(...options);
        results.scrollTop=0;selectResult(0);
    }
    function openSearch(){
        if(viewer.open)return;
        closeDrawer();
        if(!finder.open){
            query.value='';
            finder.showModal();
            find();
        }
        query.focus();query.select();
    }
    query.oninput=find;
    query.onkeydown=e=>{
        if(e.isComposing)return;
        if(e.key==='Escape'){e.preventDefault();finder.close();return;}
        if(e.key==='ArrowDown'||e.key==='ArrowUp'){
            e.preventDefault();
            selectResult(highlighted+(e.key==='ArrowDown'?1:-1));
        }else if(e.key==='Enter'){
            e.preventDefault();$('.result[aria-selected=true]',results)?.click();
        }
    };
    for(const opener of all('[data-search]'))opener.onclick=openSearch;
    document.addEventListener('keydown',e=>{
        if(!e.isComposing&&(e.metaKey||e.ctrlKey)&&!e.altKey&&e.key.toLowerCase()==='k'){
            e.preventDefault();openSearch();
        }
    });
    if(innerHeight<870){
        for(const group of all('details',tree)){
            if(group.querySelector('a').hash==='#capture') group.open=false;
        }
    }
    locationView();
})();
"""


def make():
    html = build()
    assert not re.search(r'(?i)(src|href)=["\'](?:https?:|file:|//)', html)
    assert "隐身模式" not in html.split("<script>")[0]
    assert not any(term in html for term in ("框选后直接阅读", "打开自由模式", "三种模式", "新手引导", "Ctrl+Alt+Home"))
    assert not any(term in html for term in ("六点拖动","停靠边","Open Library","127.0.0.1:7765","本机 So Novel","工具栏默认常显"))
    assert not any(term in html for term in ("有权保存", "有权限", "正文会填满整个窗口", "只能试读"))
    for required in ("点击关闭按钮", "最小化到托盘", "退出程序", "直接下载", "未提供", "西游记", "正文位置不变",
                     "安装版", "便携版", "手动分区（更准确）", "选择保留原图区域", "找到后直接覆盖并续读"):
        assert required in html, required
    OUT.mkdir(exist_ok=True)
    out = OUT / "guide.html"
    out.write_text(html, encoding="utf8")
    return out


def check(out):
    from playwright.sync_api import sync_playwright

    base = out.resolve().as_uri()
    failures = []
    network = []

    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel="msedge", headless=True)
        page = browser.new_page(viewport={"width":1394,"height":940}, offline=True, reduced_motion="reduce")
        page.on("pageerror", lambda error: failures.append(str(error)))
        page.on("request", lambda r: network.append(r.url) if r.url.startswith(("http:", "https:")) else None)
        page.goto(base)
        page.set_default_timeout(10000)
        page.wait_for_selector("#start:visible")
        page.evaluate("""async()=>{
            const images = [...document.images].filter(im=>im.hasAttribute('src'));
            for (const image of images) image.loading = 'eager';
            await Promise.all(images.map(im=>im.decode()));
        }""")
        assert page.evaluate("new Set([...document.querySelectorAll('[id]')].map(n=>n.id)).size === document.querySelectorAll('[id]').length")
        assert page.evaluate("[...document.links].every(a=>a.hash&&document.getElementById(a.hash.slice(1)))")
        assert page.evaluate("new Set([...document.querySelectorAll('[id]')].map(el=>el.id)).size === document.querySelectorAll('[id]').length")
        chapters = page.locator("article").evaluate_all("list=>list.map(el=>el.id)")
        assert len(chapters) >= 12 and page.locator("article:visible").count() == 1
        assert page.locator(".tree a").count() == len(chapters)
        assert page.locator("footer small").inner_text() == VERSION
        page.screenshot(path=str(OUT/"guide-preview.png"))
        page.locator('#start .pin').last.click()
        page.locator('#start .switch a[href="#sample"]').click()
        page.wait_for_selector('#sample:visible')
        # A packaged standalone guide can deep-link via a file: URI.
        page.goto(base + "#free")
        page.wait_for_selector("#free:visible")
        assert page.locator("article:visible h1").inner_text() == "自由模仿模式"
        page.locator("#free .pin").first.focus()
        page.keyboard.press("ArrowRight")
        assert page.locator("#free .pin:nth-of-type(3)").get_attribute("aria-pressed") == "true"
        page.locator("#free .flip button").last.click()
        assert "采样" in page.locator("#free .switch > div:visible").inner_text()
        page.locator("#free button.zoom").focus()
        page.keyboard.press("Enter")
        page.wait_for_selector("#viewer[open] img")
        page.keyboard.press("Tab")
        page.keyboard.press("Enter")
        assert page.locator("#viewer img").get_attribute("aria-pressed") == "true"
        page.keyboard.press("Escape")
        assert page.locator("#viewer[open]").count() == 0
        assert page.locator("#free button.zoom").evaluate("e=>e===document.activeElement")
        page.keyboard.press("Control+k")
        page.wait_for_selector("#finder[open] #query")
        page.keyboard.press("ArrowDown")
        assert page.locator("#query").get_attribute("aria-activedescendant") == "hit-1"
        page.fill("#query","<invalid>/-")
        assert page.locator("#results").inner_text() == ""
        page.fill("#query","采样")
        assert page.locator("#results > button").count() >= 2
        page.keyboard.press("Enter")
        assert page.locator("#sample").is_visible()
        page.locator("#playLesson").click()
        assert page.locator("#playLesson").inner_text() == "停止演示"
        page.locator(".lesson img").evaluate("img=>img.decode()")
        page.locator("#playLesson").click()
        assert page.locator("#playLesson").inner_text() == "重新播放"
        page.keyboard.press("Control+k")
        for query in ["ctrl o", "ctrl shift o", "书源", "so novel", "向上滚动", "收缩工具栏", "右键", "试读", "下载小说", "下载目录", "关闭", "自动隐藏", "重吸附", "采样", "书签", "诊断", "直接下载", "未提供", "章节数", "任务栏", "点击关闭按钮", "最小化到托盘", "西游记", "小说大小", "章节总数", "独立工具栏", "无法唤回",
                      "最新章节", "最后一章", "补入缺章", "缺章留空", "更改下载目录", "保存位置", "重启恢复", "换源", "查找其他版本", "并发上限", "下载速度"]:
            page.fill("#query",query)
            assert page.locator("#results > button").count() > 0, query
        for target, searches in {
            "install": ["Setup", "便携版", "卸载"],
            "keep": ["选择保留原图区域", "不覆盖"],
            "draw": ["手动分区（更准确）", "漏字"],
            "reattach": ["等待定位", "Ctrl+Alt+R"],
            "follow": ["自动重吸附", "切屏"],
            "workbench": ["默认工作台"],
            "arrows": ["Ctrl+Up", "Ctrl+下键", "Ctrl+↑", "Ctrl+↓"],
        }.items():
            for query in searches:
                page.fill("#query", query)
                first = page.locator("#results > button").first
                assert first.get_attribute("data-target") == target, (query, first.inner_text())
        page.keyboard.press("Enter")
        page.wait_for_selector("#arrows:visible")
        assert page.url.endswith("#arrows")
        directions = page.locator("#arrows tbody tr").all_text_contents()
        assert "Ctrl+↑" in directions[0] and "下一页" in directions[0]
        assert "Ctrl+↓" in directions[1] and "上一页" in directions[1]
        page.locator('#arrows a[href="#paging"]').click()
        assert page.url.endswith("#paging")
        page.goto(base+"#buttons")
        assert "重吸附" not in page.locator("#buttons").text_content()
        page.goto(base+"#proof")
        page.locator('#proof .pin[aria-label$="重吸附"]').click()
        page.locator('#proof .switch a[href="#reattach"]').click()
        assert page.url.endswith("#reattach")
        page.locator('#reattach a[href="#workbench"]').click()
        assert page.url.endswith("#workbench")
        page.locator("#collapse").click()
        assert not page.locator("#sidebar").is_visible()
        page.locator("#toggle").click()
        assert page.locator("#sidebar").is_visible()
        page.locator('[data-theme="dark"]').click()
        assert page.locator("html").get_attribute("data-mode") == "dark"
        page.locator('[data-theme="auto"]').click()
        page.emulate_media(color_scheme="dark")
        page.wait_for_function("document.documentElement.dataset.mode==='dark'")
        page.emulate_media(color_scheme="light")
        page.wait_for_function("document.documentElement.dataset.mode==='light'")
        page.goto(base+"#tray")
        assert page.locator("#tray .shot").count()==1
        assert "点击关闭按钮" in page.locator("#tray").inner_text()
        page.goto(base+"#sources")
        assert page.locator("#sources .shot").count() == 5
        assert page.locator("#sources .pin").count() == 11
        assert "实际并发数" in page.locator("#preview .switch > div:visible").inner_text()
        page.locator("#preview .pin").last.click()
        assert "直接" in page.locator("#preview .switch > div:visible").inner_text()
        page.locator("#download .pin").last.click()
        assert "下载并加入书架" in page.locator("#download .switch > div:visible").inner_text()
        page.locator('#onPage a[href="#download"]').click()
        assert page.url.endswith("#download")
        page.locator('#download a[href="#missing"]').click()
        assert page.url.endswith("#missing")
        page.locator("#missing .pin").nth(1).click()
        assert "缺章留空并合并" in page.locator("#missing .switch > div:visible").inner_text()
        page.locator("#missing .pin").last.click()
        page.locator('#missing .switch a[href="#location"]').click()
        assert page.url.endswith("#location")
        page.locator('#onPage a[href="#patch"]').click()
        page.locator("#patch .pin").last.click()
        assert "补入缺章" in page.locator("#patch .switch > div:visible").inner_text()
        page.locator('#onPage a[href="#location"]').click()
        assert page.locator("#location .file-path").text_content() == r"%LOCALAPPDATA%\Chameleon\books\downloads"
        page.goto(base+"#capture")
        page.locator(".demo-tabs button").last.click()
        assert page.locator(".desk").get_attribute("data-phase") == "2"
        page.locator("#onPage a").last.click()
        assert page.url.endswith("#progress")
        page.go_back()
        assert page.url.endswith("#capture")
        for width in [1536, 1151, 1024, 861, 820, 560, 390, 320]:
            page.set_viewport_size({"width":width,"height":794})
            for key in chapters:
                page.goto(base+"#"+key)
                page.wait_for_selector("#"+key+":visible")
                assert page.evaluate("document.documentElement.scrollWidth<=innerWidth"), (key,width)
                assert page.locator("article:visible").count() == 1
                assert page.locator("#onPage a").count() == page.locator("article:visible h2").count()
                assert page.locator("#"+key+" img.shot").evaluate_all(
                    "list=>list.every(im=>im.naturalWidth && im.getBoundingClientRect().width>0)")
                assert page.locator("article:visible .plate").evaluate_all("""plates => plates.every(plate => {
                    const pins = [...plate.querySelectorAll(".pin span")].map(el => el.getBoundingClientRect());
                    return pins.every((a, i) => pins.slice(0, i).every(b =>
                        a.left >= b.right || a.right <= b.left || a.top >= b.bottom || a.bottom <= b.top));
                })"""), (key, width, "overlapping diagram markers")
        page.locator("#toggle").click()
        assert page.locator("#drawer[open] .tree").is_visible()
        page.locator('#drawer a[href="#books"]').click()
        page.wait_for_selector("#books:visible")
        assert page.locator("#drawer[open]").count() == 0
        page.locator("#outlineOpen").click()
        page.locator("#drawer #onPage a").last.click()
        assert page.url.endswith("#save")
        page.keyboard.press("Control+k")
        page.keyboard.press("Tab")
        assert page.evaluate("document.activeElement.closest('#finder')!==null")
        page.keyboard.press("Escape")
        assert not failures and not network, (failures,network)
        browser.close()
    print(f"Offline guide checks passed for {len(chapters)} topics at 8 widths")


if __name__ == "__main__":
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("--check", action="store_true")
    opts = args.parse_args()
    result = make()
    if opts.check:
        check(result)
    print(result, result.stat().st_size)
