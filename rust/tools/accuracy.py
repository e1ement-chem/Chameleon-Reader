"""Create the offline Chameleon 5.1 accuracy report from local measurements.

Run from the repository root with python rust/tools/accuracy.py.
The generator needs only Python's standard library. Add --check to validate the
standalone viewer in local headless Edge with Playwright. No scores are changed.
"""

from __future__ import annotations

import argparse
import base64
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REPORT = ROOT / "reports"
NAMES = dict(
    bold="中文粗体",
    cjk="中文字体",
    labels="短标签",
    latin="拉丁字体",
    latinbold="拉丁粗体",
    mixed="中英混排",
    orders="序号",
    short="短文本",
    size="字号",
)


def read(name):
    return json.loads((REPORT / (name + ".json")).read_text(encoding="utf-8"))


def uri(path):
    return "data:image/png;base64," + base64.b64encode(path.read_bytes()).decode("ascii")


def pictures(lists):
    """Representative input and output files from the same measured cases."""
    selected = [
        "list_list_1.25",
        "files_list_1.0625",
        "todos_list_1.5",
        "check_list_1",
        "box_list_1",
        "dot_list_1.25",
        "nav_list_1.5",
        "circled_list_1.0625",
        "ul_list_1.25",
        "tightul_list_1",
        "table_row_1.5",
        "table_tight_1.25",
    ]
    index = {case["id"]: case for case in lists["cases"]}
    images = []
    for name in selected:
        if name not in index:
            continue
        src = ROOT / "tests" / "lists"
        out = REPORT / "list-rendered"
        paths = [
            src / f"{name}.png",
            out / f"{name}.proof.png",
            src / f"{name}.target.png",
            out / f"{name}.out.png",
        ]
        if not all(p.exists() for p in paths):
            continue
        case = index[name]
        images.append(
            dict(
                title=case["name"],
                frames=list(map(uri, paths)),
                before=case["previous"],
                now=case["current"],
            )
        )
    if not images:
        raise ValueError("Missing list preview images")
    return images


def multiface_data():
    report = read("multiface")
    meta = json.loads((ROOT / "tests/multiface/cases.json").read_text(encoding="utf-8"))
    settings = {c["id"]: c for c in meta["cases"]}
    for case in report["cases"]:
        style = settings[case["id"]]
        case["style"] = style
        group = meta["groups"][style["group"]]
        for row in case["rows"]:
            row["source"] = group["text"][row["row"] - 1]
            row["target"] = group["replace"][row["row"] - 1]
    return report


def ticket_data():
    root = ROOT / "tests/fresh"
    before, after = read("fresh-first"), read("fresh")
    initial = {c["id"]: c for c in before["cases"]}
    final = {c["id"]: c for c in after["cases"]}
    scenes = []
    for item in json.loads((root / "cases.json").read_text(encoding="utf-8"))["cases"]:
        key = item["id"]
        # Use precisely the saved, full-frame replacement results. The
        # control experiment excludes the icon strip and uses other inputs.
        images = [
            root / f"{key}.png",
            root / "first" / f"{key}.out.png",
            root / "current" / f"{key}.out.png",
            root / f"{key}.target.png",
        ]
        rows_a, rows_b = initial[key]["rows"], final[key]["rows"]
        for a, b, expected in zip(rows_a, rows_b, item["rows"], strict=True):
            if any(
                a[field] != b[field] or b[field] != expected[field]
                for field in ("source", "target", "kind")
            ):
                raise ValueError(f"Fresh comparison has inconsistent row data in {key}")
        scenes.append(
            dict(
                id=key,
                images=list(map(uri, images)),
                # Keep the boundary identical to tools/fresh.py.
                cut=item["icon_x"] - 4,
                zoom=item["zoom"],
                opacity=item["opacity"],
                font=item["style"].split("px ")[1].split(";")[0],
                before=rows_a,
                after=rows_b,
            )
        )
    return dict(
        scenes=scenes,
        before=before["current"],
        after=after["current"],
        control_before=before["text_only"],
        control_after=after["text_only"],
    )


def indexed_data(fonts):
    # Deliberately use only benchmark files. Never enumerate diagnostic
    # archives, private captures, installed fonts or the local data directory.
    measurements = read("font-index")
    snap = read("snap-check")
    if snap["live_desktop"] is not False:
        raise ValueError("Synthetic selector report required")
    chain = snap["hover_chain"]
    for small, big in zip(chain, chain[1:]):
        a, b = small["rect"], big["rect"]
        if not all(b[i] <= a[i] and a[i] + a[j] <= b[i] + b[j] for i, j in (("x", "w"), ("y", "h"))):
            raise ValueError("Non-nested selector coordinates")
        if a == b:
            raise ValueError("Duplicate selector level")
    index = measurements["index"]
    fitting = measurements["fitting_88"]
    group_names = {
        "short-1.0625": "中文短标签",
        "cjk-1": "中文正文",
        "labels-1": "英文短标签",
        "latin-1.25": "英文正文",
    }
    groups = []
    for key, initial_ms in fitting["v3"]["per_group_median_ms"].items():
        groups.append(
            dict(
                label=group_names[key],
                zoom=f"{float(key.split('-')[1]) * 100:g}%",
                count=len(fonts["groups"][key]),
                v3=initial_ms,
                v4=fitting["indexed"]["per_group_median_ms"][key],
            )
        )
    if sum(g["count"] for g in groups) != 88:
        raise ValueError("Expected 88 predetermined fitting rows")
    timings = [
        dict(
            family=family,
            before=s["v3"],
            indexed=s["indexed"],
            cached=s["indexed_with_recognition_cache"],
            minimum=s["lowest_ink_exact"],
        )
        for family, s in measurements["ocr_frames"]["samples"].items()
    ]
    return dict(
        index={
            k: index[k]
            for k in [
                "names_before",
                "names_with_width_and_slant",
                "installed_weight_style_combinations",
                "fixed_probes_per_style",
                "shape_grid",
                "cache_bytes",
                "build_missing_ms",
                "rebuild_forced_ms",
                "consecutive_reloads_ms",
                "unchanged_notification_ms",
                "change_verification",
                "revalidation",
            ]
        },
        fitting=[
            {
                k: fitting[label][k]
                for k in ["runs_ms", "median_ms", "redraw_rows_ge99_min", "replacement_rows_ge99_min"]
            }
            for label in ("v3", "indexed")
        ],
        fitting_groups=groups,
        ocr=timings,
        cjk={
            k: measurements["local_cjk"][k]
            for k in [
                "styles",
                "private_styles",
                "redraw_ge99_cold_warm",
                "replacement_ge99_cold_warm",
                "replacement_ge99_before_linear_rounding",
                "identical_family_weight_cold_warm",
            ]
        },
        edge=measurements["edge_588"]["summary"],
        selection=dict(
            chain=chain,
            adjusted=snap["adjusted_rect"],
            intact=snap["source_pixels_unchanged"],
            scaled=snap["scaled_layouts"],
            frames=[
                dict(label=label, image=uri(REPORT / f"snap-{key}.png"), level=level)
                for label, key, level in [
                    ("文字行", "line", 1),
                    ("段落", "group", 2),
                    ("卡片", "panel", 4),
                    ("窗口", "window", 6),
                    ("手动调整", "review", None),
                ]
            ],
        ),
    )


def pack():
    lists = read("lists")
    mixed = read("mixed")
    fonts = read("fonts")
    checks = read("pixels")
    first = read("validation/first")
    has_final = (REPORT / "validation/metrics.json").exists()
    later = read("validation/metrics") if has_final else first
    glyphs = []
    for key, rows in fonts["groups"].items():
        group, zoom = key.split("-", 1)
        for row in rows:
            glyphs.append(
                dict(
                    group=NAMES.get(group, group),
                    size=row["style"],
                    zoom=f"{float(zoom) * 100:g}%",
                    face=row["face"]["family"],
                    before=[row["before_redraw"], row["before_replacement"]],
                    now=[row["redraw"], row["new"]],
                )
            )
    glyphs.sort(key=lambda g: min(m["exact"] for m in g["now"]))
    font_summary = {NAMES.get(k, k): v for k, v in fonts["summary"].items()}
    list_info = {k: lists[k] for k in ("current", "previous", "subsets")}
    list_info["frames"] = [{k: r[k] for k in ("name", "previous", "current")} for r in lists["cases"]]
    proof = [line for group in checks["samples"] for line in group["details"]]
    checks_info = {
        k: checks[k] for k in ("lines", "cases", "passed", "ocr_correct", "replacement_lines", "totals")
    }
    checks_info["pass_rows"] = {
        metric: sum(r.get(metric, {}).get("exact", 0) >= 0.99 for r in proof)
        for metric in ("redraw", "replacement")
    }
    return dict(
        logo=uri(ROOT / "chameleon.png"),
        bench=indexed_data(fonts),
        multiface=multiface_data(),
        tickets=ticket_data(),
        lists=list_info,
        mixed={k: mixed[k] for k in ("baseline", "current")},
        pictures=pictures(lists),
        font_summary=font_summary,
        glyphs=glyphs,
        checks=checks_info,
        first=first,
        current=later,
        has_final=has_final,
        version=lists["version"],
    )


PAGE = r"""<!doctype html>
<html lang="zh-CN"><head><meta charset="UTF-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>变色龙 5.1 · 字体、吸附与换文实测</title>
<style>
:root{--blue:#2766e4;--ink:#15233b;--text:#24344f;--muted:#5a6980;--rule:#dce4ef;--tint:#f6f8fc;--sky:#edf3ff}
*{box-sizing:border-box}body{margin:0;background:#fff;color:var(--text);font:14px/1.68 "Segoe UI","Microsoft YaHei UI",sans-serif;font-variant-numeric:tabular-nums}
main,nav{width:min(1120px,93vw);margin:auto}header{border-bottom:1px solid var(--rule)}
nav,.flex,.tools,.links{display:flex;align-items:center;gap:10px;flex-wrap:wrap}
nav{height:60px}nav .logo{margin:0;width:31px;height:31px;image-rendering:auto}nav .brand{font-size:19px;color:var(--ink)}
nav .links{margin-left:20px;gap:21px}nav a{font-size:13px;text-decoration:none;color:var(--muted)}
nav a:hover,nav a:focus-visible{color:var(--blue);text-decoration:underline;text-underline-offset:5px}
.badge{padding:2px 7px;border-radius:4px;color:#1d54ba;background:var(--sky);font-size:12px;font-weight:600}
nav small{margin-left:auto}small,.muted,footer{color:var(--muted);font-size:13px}
h1,h2,h3{color:var(--ink);font-weight:650}h1{font-size:25px;margin:24px 0 0}h2{font-size:18px;margin:0}h3{font-size:15px;margin:19px 0 2px}p{margin:5px 0}
h2 .badge{margin-left:10px;vertical-align:middle}
section{border-top:1px solid var(--rule);padding:21px 0;scroll-margin-top:5px}
.flex{justify-content:space-between}.tools{gap:6px}#timingOptions,#snapTools{margin:12px 0 8px}
.cards{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:0;margin:17px 0 21px}
.card{padding:0 20px;border-left:1px solid var(--rule);font-size:13px}.card:first-child{padding-left:0;border:0}
.card strong{display:block;font-size:23px;line-height:1.5;color:var(--ink);font-weight:630;letter-spacing:-.3px}
.card small{display:block;font-size:12px}#metrics .card strong{font-size:26px;color:#205bd3}
.scroll{overflow:auto;margin:11px 0}table{border-collapse:collapse;width:100%;white-space:nowrap;text-align:right}
th,td{font-size:13px;padding:8px 12px;border-bottom:1px solid #e8edf5}
th{font-weight:500;color:#4c5e77;background:var(--tint);position:sticky;top:0}
td:first-child,th:first-child{text-align:left}tbody tr:hover td,.focus td{background:var(--sky)}
b{color:var(--ink)}.good{color:#1a55c4}.bad{color:#984119}.sep{color:#8796aa;padding:0 7px}
button,input,select{font:inherit;font-size:13px;color:var(--text);border:1px solid #cdd7e5;background:#fff;border-radius:5px;padding:5px 11px;min-width:0;max-width:100%}
button,select{cursor:pointer}button[aria-pressed="true"]{color:#fff;background:var(--blue);border-color:var(--blue)}
button:hover:not([aria-pressed=true]),select:hover{border-color:var(--blue);background:var(--sky)}
:focus-visible{outline:2px solid var(--blue);outline-offset:2px}
figure{margin:0;flex:1;min-width:0;text-align:center}figcaption{font-size:13px;color:#44536a;margin-bottom:6px}
img,canvas{max-width:100%;height:auto;display:block;margin:auto;image-rendering:pixelated}
#figures{display:flex;width:100%;gap:15px;align-items:flex-start}#details{max-height:355px}
summary{cursor:pointer;color:#225dcf;padding:7px 0 3px;font-size:13px;font-weight:500}
summary:hover{color:var(--ink)}details p{margin-top:7px}
#status{font-size:13px}footer{padding:19px 0 40px;border-top:1px solid var(--rule)}footer p{margin:8px 0}
.highlight{background:#f3f7ff;border-left:3px solid var(--blue);padding:10px 14px;margin:10px 0;font-size:13px}
#ticketTools{margin-top:8px}#ticketTools label{cursor:pointer;font-size:13px;display:flex;gap:3px;align-items:center}
#ticketTools input{accent-color:var(--blue)}
#ticketView,#view{overflow:auto;margin:12px 0;border:1px solid var(--rule);background:var(--tint);border-radius:5px;padding:15px}
#view{display:flex;align-items:center;gap:20px}
#ticketStrip{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:16px}
#ticketStrip figure{display:flex;flex-direction:column;align-items:center}
#ticketStrip canvas{margin:0}#ticketStrip figcaption{font-weight:600}
#ticketCounts{font-size:13px;gap:7px 12px}#ticketCounts span{white-space:nowrap}
#ticketImages{margin:2px 0 0}#multiGroup{max-width:100%}
.compact td,.compact th{padding:7px 11px;font-size:12.5px}
.copycol td:nth-child(2),.copycol th:nth-child(2),.copycol td:nth-child(3),.copycol th:nth-child(3){text-align:left}
div.chapter{margin:18px 0 0}div.chapter h2{font-size:22px}
.legend{display:inline-flex;align-items:center;gap:6px}.legend:before{content:"";width:10px;height:7px;display:inline-block;background:#aebed7}
.legend.blue:before{background:var(--blue)}.bars{min-width:145px;padding:1px 0}.bars i{display:block;height:5px;background:#aebed7;min-width:1px}.bars i+i{background:var(--blue);margin-top:4px}
#speedTable tr:last-child td{font-weight:600;background:#f9faff}
.capture{display:grid;grid-template-columns:minmax(0,1.72fr) minmax(310px,1fr);align-items:start;gap:23px;margin:14px 0 2px}
#openSnap{display:block;width:100%;cursor:zoom-in;padding:0;border:0;border-radius:4px;overflow:hidden}
#openSnap img{width:100%;image-rendering:auto}.snapShot small{display:block;margin-top:8px}
#hierarchy{overflow:auto}.snapData{min-width:0}.snapData td,.snapData th{font-size:12.5px;padding:6px 9px}
#snapRect{margin-top:11px}dialog{padding:13px;border-radius:7px;border:1px solid var(--rule);max-width:95vw;max-height:94vh}
dialog::backdrop{background:#111f3d88}.fullBody{margin-top:8px;overflow:auto;max-width:90vw;max-height:79vh}.fullBody img{max-width:none}
@media(max-width:980px){nav .links{display:none}.cards{grid-template-columns:1fr 1fr;row-gap:16px}.card:nth-child(odd){padding-left:0;border-left:0}.card{padding:0 14px}.card strong,#metrics .card strong{font-size:22px}}
@media(max-width:850px){#view{padding:12px}#figures{flex-direction:column;align-items:center}figure{width:100%}th,td{padding:7px 10px}h1{font-size:22px}.capture{grid-template-columns:minmax(0,1fr);gap:10px}}
@media(max-width:700px){#ticketStrip{grid-template-columns:1fr}#ticketView{padding:9px}#ticketTools .tools button{font-size:12px;padding:5px 7px}.tools{gap:5px}.flex{align-items:flex-start}.card{font-size:12.5px}.card strong,#metrics .card strong{font-size:20px}nav small{display:none}section{padding:16px 0}}
@media(max-width:365px){.card strong,#metrics .card strong{font-size:18px}.card{padding:0 9px}}
</style></head><body>
<header><nav><img class="logo" id="logo" alt=""><b class="brand">变色龙</b><span class="badge" id="version"></span>
<div class="links"><a href="#speed">耗时</a><a href="#indexTest">字体索引</a><a href="#snapping">截图吸附</a><a href="#regression">换文</a><a href="#existing">回归</a><a href="#fontChecks">字体明细</a><a href="#independent">独立验证</a></div><small>Windows x64　·　离线报告</small></nav></header>
<main>
<h1>字体匹配与截图吸附实测</h1>
<p class="muted">Windows x64 · Release 构建 · 本机固定样本。测试页面只含受控样本和汇总计数，不读取个人截图或诊断日志。</p>
<div class="cards" id="metrics"></div>
<p class="muted">固定图片、列表和混排测试使用版本 5.1。字体专项提供已校正原文，只计字形拟合和换文。</p>
<section id="speed">
<div class="flex"><h2>历史基准 · 3.0 与 4.0 字体拟合耗时</h2><small>88 行 · 已校对原文 · 三个批次的中位数</small></div>
<p id="speedText"></p>
<p class="muted">每批独立启动进程。4.0 在索引就绪后计时，逐行拟合，不使用邻行提示。计时排除读图、OCR、最终绘制和像素比较。</p>
<div class="scroll compact" id="speedTable"></div>
<details><summary>查看各批次耗时和像素达标数</summary>
<div class="scroll compact" id="speedRuns"></div>
<p class="muted">整体中位数由每批的总时间计算。各组中位数相加可能与整体不同。达标行数取三个批次的最低值，按行检查 RGB 一致率是否达到 99%。</p>
</details>
<h3>六行截图的识别耗时</h3>
<p class="muted">合成中文灰度正文，430 × 168 px，17 px 字号，渲染模式 113。每项均为三轮中位数，单位为毫秒。含分割、OCR 与拟合，不含加载、生成样本及比较。</p>
<div class="flex" id="timingOptions"><div class="tools" role="group" aria-label="选择计时场景">
<button data-times="0">首次分析</button><button data-times="1">同图再次分析</button></div><small id="timerNote"></small></div>
<div class="scroll compact" id="ocrTimes"></div>
<p class="muted">同图缓存命中时直接复用已有结果。该列耗时仅适用于相同画面，不能用来估计新页面的识别速度。</p>
</section>
<section id="indexTest"><p class="highlight">这一节使用 4.0 的历史索引数据。5.1 新内置字体和当前速度请看「测试总览」。</p>
<div class="flex"><h2>字体索引与字形校验</h2><small>DirectWrite · 本机系统字体及隔离测试目录</small></div>
<p id="indexFacts"></p>
<div class="scroll compact" id="indexTimes"></div>
<p class="muted" id="indexNote"></p>
<details><summary>查看字体变动与缓存复核方法</summary><p id="verification"></p><p class="muted" id="validationMethod"></p></details>
<h3>中文样式与同形别名</h3>
<p id="cjkMethod"></p>
<div class="scroll compact" id="cjkTable"></div>
<p class="muted" id="aliasNote"></p>
<details><summary>查看独立字形测试的条件</summary>
<p class="muted">白底灰度文字，前景色 RGB 三通道均为 35，字号 17 px，模式 113。原文为“文字研究中心”，替换文本为“新型城市交通”。输入与换文参考图均由同一 DirectWrite 渲染器生成。测试提供原文，不含 OCR。</p>
<p class="muted" id="edgeSummary"></p></details>
</section>
<section id="snapping">
<div class="flex"><h2>截图吸附与调整</h2><small>合成窗口 · 内存位图 · 无真实桌面操作</small></div>
<p id="snapFinding"></p>
<div id="snapTools" class="tools" role="group" aria-label="查看选区图像"></div>
<div class="capture">
<div class="snapShot"><button id="openSnap" aria-label="放大当前截图" title="点击查看原始像素"><img alt="" id="snapImage"></button><small id="snapCaption"></small></div>
<div class="snapData"><div id="hierarchy"></div><p class="muted" id="snapRect"></p><p class="muted">滚轮向上扩展，向下退回。单击后可移动或调边，双击或 Enter 确认。</p></div>
</div>
<details><summary>查看五档屏幕缩放测试</summary><div class="scroll compact" id="snapScales"></div>
<p class="muted">缩放组逐点核对控件、卡片、面板、窗口和屏幕。七级示例另用一幅带正文的合成截图。复杂壁纸、遮挡或弱边界可能使候选层级减少，按住 Ctrl 或 Alt 可暂停吸附。</p></details>
</section>
<dialog id="fullSnap"><div class="flex"><b id="fullTitle"></b><button id="closeSnap">关闭</button></div><div class="fullBody"><img id="fullImage" alt=""></div></dialog>
<div class="chapter" id="regression"><h2>文字引擎回归</h2><p class="muted" id="groupVersion"></p></div>
<div class="highlight"><b>测试与实际覆盖</b>　回归测试让引擎处理每一行指定文本，避开界面的自动正文筛选，单独衡量文字识别、拟合和排版。实际使用时，缺少可靠字形、原字还原度不足、疑似图标或识别存疑的行会默认保留原文。引擎达标数不代表自动覆盖行数。</div>
<p class="muted">按行检查 99% 门槛。RGB 三通道完全相同才计为相同像素，括号中列出差异像素数和参与比较的像素数。</p>
<div class="cards" id="primary"></div>
<section id="ticket">
<div class="flex"><h2>带图标的工单 <span class="badge" id="ticketSize"></span></h2><select id="ticketScene" aria-label="工单场景"></select></div>
<p class="muted" id="finding"></p>
<div class="flex" id="ticketTools">
<div class="tools" id="ticketImages">
<button data-pair="0">首测与复测</button><button data-pair="1">原图与换文</button><button data-pair="2">换文与参考</button><button data-pair="3">四图总览</button><button data-pair="4">差异标记</button>
</div>
<div class="tools"><label><input type="checkbox" id="iconsOnly">只看图标列</label>
<select id="ticketZoom" aria-label="工单显示倍率"><option value="1">适应窗口</option><option value="2">2 倍</option><option value="4">4 倍</option></select></div>
</div>
<div id="ticketView"><div id="ticketStrip"></div></div>
<div class="flex" id="ticketCounts" aria-live="polite"></div>
<details><summary>查看所选图中每一行的换文结果</summary><div id="ticketRows" class="scroll compact copycol"></div></details>
<h3>3.0 首测与当前复测</h3>
<p class="muted">3.0 首测时采用新文案。当前复测使用同一批图片，不另计独立样本。图标列从图标左边界前 4 px 开始，包含右侧空白。</p>
<div id="rounds" class="scroll compact"></div>
<div id="ticketOverview" class="scroll compact"></div>
<p class="muted">正文得分来自保留图标的整图输入。整图得分还计入图标列。红色差异显示换文与参考图的不同，仅看图标列时与原图对照。裁去右列后重新识别的控制实验单列，未计入整图。</p>
<h3>改变替换文字长度</h3>
<div id="kinds" class="scroll compact"></div>
<p class="muted">每种换法使用四条文案，均能在图标前排完。这里验证了有限的长短变化，无法推断任意长度、跨行折返或遮挡时的结果。</p>
</section>
<section id="multi">
<div class="flex"><h2>同行多字体 <span class="badge" id="multiSize"></span></h2><small>2.1.2 与当前复测对照</small></div>
<p class="muted">在中英文或纯英文行中切换字体、字号、字重和颜色。8 种配置复用 16 对文案，所有行均运行 OCR、重绘和换文。</p>
<div class="highlight">本组换文保留每段字符数、空格和中英文边界。新词的像素宽度可以变化。变长和缩短文本的结果见上方工单组。</div>
<div id="multiOverview" class="scroll compact"></div>
<details><summary>按排版配置和文字逐行核对</summary>
<div id="multiGroups" class="scroll compact"></div>
<div class="flex" style="margin-top:16px"><select id="multiGroup" aria-label="多字体排版配置"></select><small>每行均与独立绘制的参考图比较</small></div>
<div id="multiLines" class="scroll compact copycol"></div></details>
</section>
<div id="existing" class="chapter"><h2>既有回归与验证</h2><p class="muted">以下各组采用原有评分方法，测试范围和基准版本不同，分别报告。</p></div>
<div class="cards" id="cards"></div>
<section><h2>各项测试结果</h2><p class="muted">箭头左侧为 2.0，右侧为当前复测。括号中的数字是不同像素数与笔画像素总数。</p>
<div id="overview" class="scroll"></div>
<p class="muted">列表共 80 张图，整表、单行和紧裁图之间有重叠。混排中 112 行做了换文，另外 77 行只核对原文重绘。原有回归组复用既有截图，12 行仅重绘。各组分别计分。</p>
</section>
<section><div class="flex"><h2>逐像素检查列表</h2><select aria-label="选取列表样本" id="sample"></select></div>
<div class="flex"><div id="buttons" class="tools"><button data-mode="0">原图与重绘</button><button data-mode="1">换文与目标</button><button data-mode="2">原图与换文</button><button data-mode="3">差异标记</button></div>
<select aria-label="显示倍率" id="zoom"><option value="1">原始大小</option><option value="2">2 倍</option><option value="4">4 倍</option></select></div>
<div id="view"><div id="figures"><figure><figcaption id="lc"></figcaption><img id="left" alt=""><canvas id="ld"></canvas></figure><figure><figcaption id="rc"></figcaption><img id="right" alt=""><canvas id="rd"></canvas></figure></div></div>
<div class="flex" id="status"></div><p class="muted">图片直接来自测试输入、Rust 输出和独立绘制的目标图。差异图用红色标记任一 RGB 通道不同的像素。放大后可横向滚动。</p>
<details><summary>查看全部列表与单行裁图</summary><div class="scroll" style="max-height:360px" id="allList"></div></details>
</section>
<section><h2>逐行达标情况</h2><p class="muted">各行先独立计算，达到 99% 才计入达标数。图级达标与行级达标分开统计。</p>
<div class="scroll" id="rows"></div>
<p class="muted">列表评分记录原文逐行达标数，换文只提供图级统计。整图一致时每一行也一致。列表图标和边框的破坏仍计入差异。</p>
</section>
<section id="fontChecks"><h2>字体专项 · 已给定正确原文</h2>
<p class="muted">每行单独拟合，使用校正过的原文，不依赖 OCR 或邻行提示。2.0 逐行一致率仅保留四位小数，不能据此推算旧版总像素一致率。</p>
<div class="scroll" id="fonts"></div>
<div class="flex" style="margin-top:16px"><div class="tools"><input id="find" type="search" placeholder="筛选字体或样式" aria-label="筛选字体或样式"><select id="filter" aria-label="选择条件"><option value="all">全部字体行</option><option value="different">存在差异像素</option><option value="low">未达 99%</option></select></div><small id="count"></small></div>
<div id="details" class="scroll"></div>
</section>
<section id="independent"><h2>独立验证 · 首次结果单列</h2>
<p class="muted">2.1 首次测试保留了 8 个场景、48 行的原始记录。此后同图复测不再计为新样本。</p>
<div class="scroll" id="validation"></div><details><summary>展开各场景首次测量</summary><div id="validcases" class="scroll"></div></details></section>
<footer><h2>如何理解分数</h2>
<p>OCR 正确数按整行文字、空格与标点核对。重绘先清除原字，再用自动拟合的字体、字位、色阶绘制相同文字。换文则绘制新的字符串，与另行渲染的目标截图对照。</p>
<p>严格一致率等于 1 减去不同像素数除以参与比较的像素数。同行多字体与工单组采用两幅图的非白像素并集，既有回归采用相对无字背景的笔画像素并集。任一通道差 1 也会计入，背景变化、残笔与新增笔画均会影响结果。图标保护按右侧区域与原图是否完全相同逐行统计。旧版和新版因输出不同，像素分母可以不同。页面显示的百分比经过舍入，像素分子和分母按原值展示。</p>
<p>这些测试包含重复的内容、字体及缩放组合，部分样本参与了算法调试。缺失字体、渲染器差异、复杂背景或缩放变化均可能降低匹配率，无法保证所有页面都达到 99%。正文保护也可能保留原本可用的文本，需结合实际画面核对。</p>
</footer></main>
<script>
const d=/*DATA*/;
const $=id=>document.getElementById(id), num=n=>Number(n).toLocaleString("zh-CN"), pct=n=>n===1?"100%":(n*100).toFixed(5)+"%";
const good=(v,s=pct(v))=>'<b class="'+(v>=.99?'good':'bad')+'">'+s+'</b>',cmp=(x,y)=>x+'<span class="sep">→</span>'+y;
const passed=(x,n)=>good(x/n,x+" / "+n), stat=x=>good(x.exact)+" <small>("+num(x.different)+" / "+num(x.ink)+")</small>";
const safe=s=>String(s).replaceAll("&","&amp;").replaceAll("<","&lt;").replaceAll(">","&gt;");
function table(id,heads,rows){$(id).innerHTML="<table><thead><tr>"+heads.map(t=>"<th>"+t+"</th>").join("")+"</tr></thead><tbody>"+rows.map(r=>"<tr>"+r.map(t=>"<td>"+t+"</td>").join("")+"</tr>").join("")+"</tbody></table>"}
$("logo").src=d.logo;
const L=d.lists,M=d.mixed,F=d.font_summary.overall,P=d.checks,V=d.first.totals;
const px=(r,k)=>({ink:r[k+"_ink"],different:r[k+"_different"],exact:1-r[k+"_different"]/r[k+"_ink"]});
const lines=(n,total)=>n+" / "+total;
$("version").textContent="v"+d.version;
const X=d.bench,S=X.selection,C=X.cjk,I=X.index;
const [older,now]=X.fitting;
const sec=n=>(n/1000).toFixed(3)+" s",elapsed=x=>num(x)+" ms";
const sequence=arr=>arr.map(num).join(" / ");
const total=S.scaled.reduce((sum,row)=>sum+row.locations,0);
const compact=(id,values)=>$(id).innerHTML=values.map(([label,value,note])=>'<div class="card">'+label+'<strong>'+value+'</strong><small>'+note+'</small></div>').join("");
compact("metrics",[
 ["固定图组",lines(P.passed,P.cases),"历史桌面截图与合成样本"],
 ["中英混排",lines(M.current.ocr_correct,M.current.rows),"逐行核对含空格、标点"],
 ["字体专项换文",lines(F.new_rows_ge99,F.rows),"逐行核验 RGB ≥99%"],
 ["吸附测试位置",num(total)+" 个",S.scaled.length+" 档屏幕缩放 · 合成测试"]
]);
$("speedText").textContent="在相同的 88 行样本上，累计拟合耗时从 "+sec(older.median_ms)+" 降至 "+sec(now.median_ms)+"。3.0 的用时是 4.0 的 "+(older.median_ms/now.median_ms).toFixed(2)+" 倍。";
const timingRows=X.fitting_groups.map(r=>[r.label+" · "+r.zoom,r.count,r.v3,r.v4]);
timingRows.push(["整体中位数",88,older.median_ms,now.median_ms]);
const maxTime=Math.max(...timingRows.flatMap(r=>r.slice(2)));
table("speedTable",["样式与缩放","行数","耗时对比",'<span class="legend">3.0</span>','<span class="legend blue">4.0 索引就绪</span>',"用时变化"],timingRows.map(([name,n,prev,next])=>{
 const bars='<div class="bars" aria-hidden="true">'+[prev,next].map(t=>'<i style="width:'+(t/maxTime*100)+'%"></i>').join("")+'</div>';
 return [name,n,bars,elapsed(prev),elapsed(next),((next/prev-1)*100).toFixed(1)+"%"];
}));
table("speedRuns",["版本","三次累计耗时 · ms","重绘达标行","换文达标行"],X.fitting.map((r,i)=>[
 ["3.0","4.0"][i],sequence(r.runs_ms),passed(r.redraw_rows_ge99_min,88),passed(r.replacement_rows_ge99_min,88)
]));
function switchTimings(i){
 document.querySelectorAll("[data-times]").forEach(b=>b.setAttribute("aria-pressed",String(i===+b.dataset.times)));
 $("timerNote").textContent=i===0?"新画面需要完整识别和拟合":"开启识别缓存的时间列显示同图命中耗时";
 table("ocrTimes",["字体","3.0","4.0 · 字体索引","4.0 · 索引与识别缓存","最低像素一致率"],
 X.ocr.map(o=>[safe(o.family),elapsed(o.before[i]),elapsed(o.indexed[i]),elapsed(o.cached[i]),good(o.minimum)]));
}
document.querySelectorAll("[data-times]").forEach(b=>b.onclick=()=>switchTimings(+b.dataset.times));
switchTimings(0);
$("indexFacts").textContent="将宽度和倾斜变体计入后，字体名称从 "+I.names_before+" 个增至 "+I.names_with_width_and_slant+" 个，共 "+I.installed_weight_style_combinations+" 种字重与样式组合。每种样式使用 "+I.fixed_probes_per_style+" 个固定探测字符和 "+I.shape_grid.join(" × ")+" 形状网格。";
table("indexTimes",["首次建库","强制重建","连续重载 · ms","无变化通知 · ms","磁盘缓存"],[[elapsed(I.build_missing_ms),elapsed(I.rebuild_forced_ms),sequence(I.consecutive_reloads_ms),sequence(I.unchanged_notification_ms),num(I.cache_bytes)+" 字节"]]);
$("indexNote").textContent="索引建立和重载单独计时。实际耗时取决于字体数量、磁盘和处理器。";
$("verification").textContent=I.change_verification;
$("validationMethod").textContent=I.revalidation;
$("cjkMethod").textContent="选取同时支持原文和换文字符的 "+C.styles+" 种本地样式，对比不提供索引与提供索引的结果。两组均使用已知原文。";
table("cjkTable",["检索条件","原文重绘 ≥99%","换文 ≥99%","字体族与字重相同"],["无索引","有索引"].map((name,j)=>[name,passed(C.redraw_ge99_cold_warm[j],C.styles),passed(C.replacement_ge99_cold_warm[j],C.styles),lines(C.identical_family_weight_cold_warm[j],C.styles)]));
$("aliasNote").textContent="开启索引后有 "+C.identical_family_weight_cold_warm[1]+" 种样式找回了相同的字体族与字重。界面字体、地区或宽度别名可能绘出相同笔画，像素一致不一定能唯一确定字体名称。";
$("edgeSummary").textContent="修正新字的色阶取整前，两组换文分别有 "+C.replacement_ge99_before_linear_rounding.join("、")+" 种样式达标。另对 "+X.edge.rows+" 行 Edge 已知原文独立核对，重绘 "+X.edge.proof_rows_ge99+" 行、换文 "+X.edge.new_rows_ge99+" 行达到 99%。此处复用下方字体专项样本，不另计新样本。";
const dims=r=>r.w+" × "+r.h,origin=r=>r.x+", "+r.y;
$("snapFinding").textContent="示例从文字行到屏幕有 "+S.chain.length+" 个严格嵌套的层级。另在 "+S.scaled.length+" 档缩放下核对了 "+total+" 个位置，每处均找到 "+S.scaled[0].required_ancestors+" 个指定层级。";
table("hierarchy",["层级","左上角 · px","宽 × 高 · px"],S.chain.map(item=>[item.order+"　"+safe(item.label),origin(item.rect),dims(item.rect)]));
table("snapScales",["屏幕缩放","DPI","指针位置","每处核对层级"],S.scaled.map(r=>[+(r.dpi/96*100).toFixed(2)+"%",r.dpi,r.locations,r.required_ancestors]));
$("snapRect").textContent="调边后选框为 "+dims(S.adjusted)+" px。"+(S.intact?"原始帧逐像素核对无变化。":"原始帧检测到变化。");
function switchScene(i){
 const example=S.frames[i];
 document.querySelectorAll("[data-snap]").forEach(b=>b.setAttribute("aria-pressed",String(+b.dataset.snap===i)));
 document.querySelectorAll("#hierarchy tbody tr").forEach((tr,j)=>tr.classList.toggle("focus",j+1===example.level));
 const title=example.level?"第 "+example.level+" 层 · "+example.label+" · "+dims(S.chain[example.level-1].rect)+" px":"手动调边后 · "+dims(S.adjusted)+" px";
 $("snapImage").src=example.image;
 $("snapImage").alt=title;
 $("fullTitle").textContent=title;
 $("snapCaption").textContent=title+"　点击图片看原始像素";
}
S.frames.forEach((example,i)=>{
 const button=document.createElement("button");
 button.dataset.snap=i;
 button.textContent=example.label;
 button.onclick=()=>switchScene(i);
 $("snapTools").append(button);
});
switchScene(2);
$("openSnap").onclick=()=>{
 $("fullImage").src=$("snapImage").src;
 $("fullImage").alt=$("fullTitle").textContent;
 $("fullSnap").showModal();
};
$("closeSnap").onclick=()=>$("fullSnap").close();
$("groupVersion").textContent="下列复测按 "+d.version+" 版测试记录展示，历史参考包含 2.0、2.1.2 和 3.0 的首次测量。各组单独计分。";
const cards=[["列表换文",pct(L.current.replacement.exact),"旧版 "+pct(L.previous.replacement.exact)],
 ["中英混排换文",pct(M.current.replacement.exact),"旧版 "+pct(M.baseline.replacement.exact)],
 ["字体换文达标行",lines(F.new_rows_ge99,F.rows),"旧版达标 "+F.baseline_new_rows_ge99+" 行"],
 ["独立验证首次换文",pct(V.replacement.exact),num(V.replacement.different)+" 个像素不同"]];
$("cards").innerHTML=cards.map(([a,b,c])=>'<div class="card">'+a+'<strong>'+b+'</strong><small>'+c+'</small></div>').join("");
const compareStats=(a,b)=>cmp(pct(a.exact),stat(b));
const A=d.tickets.before,B=d.tickets.after,U=d.multiface.current,W=d.multiface.baseline;
const strongPct=n=>n===1?"100%":(n*100).toFixed(3)+"%";
const threshold=s=>passed(s.above_or_equal_99,s.rows);
const dots=(x,y)=>cmp(num(x),num(y));
const front=[
 ["同行多字体 · 重绘",strongPct(U.redraw.exact),"2.1.2 版 "+strongPct(W.redraw.exact)],
 ["同行多字体 · 固定字位换文",strongPct(U.replacement.exact),lines(U.replacement.above_or_equal_99,U.replacement.rows)+" 行达标"],
 ["工单 · 正文换文",strongPct(B.replacement.exact),"首测 "+strongPct(A.replacement.exact)],
 ["工单 · 换文保留图标",lines(B.icons_replacement.unchanged,B.rows),"首测 "+lines(A.icons_replacement.unchanged,A.rows)+" 行"]
];
$("primary").innerHTML=front.map(([a,b,c])=>'<div class="card">'+a+'<strong>'+b+'</strong><small>'+c+'</small></div>').join("");
$("ticketSize").textContent=d.tickets.scenes.length+" 张截图 · "+B.rows+" 行";
$("multiSize").textContent=d.multiface.cases.length+" 种配置 · "+U.rows+" 行";
$("finding").textContent="3.0 首测有 "+A.ocr_correct+" 行标题识别正确，但额外识别了 "+A.icon_detections+" 个图标，导致换文顺序错位。当前复测误检 "+B.icon_detections+" 个图标，"+B.indices_correct+" 行顺序正确。";
const phase=(title,t)=>[title,lines(t.ocr_correct,t.rows),num(t.total_detections),num(t.icon_detections)+" / "+num(t.enabled_icons),lines(t.indices_correct,t.rows),lines(t.icons_redraw.unchanged,t.rows),lines(t.icons_replacement.unchanged,t.rows)];
table("rounds",["带图标输入","标题 OCR","检测总数","误检图标 / 启用","行序正确","重绘保留图标","换文保留图标"],[phase("3.0 首测",A),phase(d.version+" 复测",B)]);
const measure=(title,p,q)=>[title,cmp(pct(p.exact),stat(q)),cmp(p.above_or_equal_99,threshold(q)),cmp(pct(p.minimum),good(q.minimum))];
table("ticketOverview",["评分区域","3.0 首测 → 当前复测","达标行","最低行一致率"],[
 measure("正文重绘",A.redraw,B.redraw),measure("正文换文",A.replacement,B.replacement),
 measure("整图重绘",A.full_frame.redraw,B.full_frame.redraw),measure("整图换文",A.full_frame.replacement,B.full_frame.replacement),
 measure("控制实验 · 裁去图标后换文",d.tickets.control_before.replacement,d.tickets.control_after.replacement)
]);
const kindNames={shorter_han:"更短的中文",longer_han:"更长的中文",changed_suffix:"保留英文，调整后缀长度",equal_slots:"各段字数不变"};
table("kinds",["换文类型","正文换文一致率 · 3.0 首测 → 当前复测","达标行","最低行一致率"],Object.keys(B.by_kind).map(k=>measure(kindNames[k],A.by_kind[k],B.by_kind[k])));
const faceRow=(title,p)=>[title,lines(p.ocr_correct,p.rows),stat(p.redraw),threshold(p.redraw),good(p.redraw.minimum),stat(p.replacement),threshold(p.replacement),good(p.replacement.minimum)];
table("multiOverview",["版本","整行 OCR","重绘一致率","重绘达标","重绘最低分","换文一致率","换文达标","换文最低分"],[faceRow("2.1.2",W),faceRow(d.version,U)]);
const stats=(arr,k)=>{
 const items=arr.map(r=>r[k]);
 const ink=items.reduce((a,m)=>a+m.ink,0),different=items.reduce((a,m)=>a+m.different,0);
 const values=items.map(m=>1-m.different/m.ink);
 return {ink,different,exact:1-different/ink,rows:arr.length,minimum:Math.min(...values),above_or_equal_99:values.filter(q=>q>=.99).length};
};
const single=r=>stat({...r,exact:1-r.different/r.ink});
const desc=style=>(style.group==="latin"?"纯英文":"中英文")+" · "+style.family.split(",")[0]+" "+style.size+" px · "+style.scale*100+"%"+(style.opacity<1?" · 透明度 "+style.opacity:"");
const multi=d.multiface.cases;
table("multiGroups",["文字类型与主体样式","整行 OCR","重绘一致率","换文一致率","重绘最低分","换文最低分"],multi.map((c,i)=>{
 const label=desc(c.style);
 $("multiGroup").add(new Option(label,i));
 const r=stats(c.rows,"redraw"),n=stats(c.rows,"replacement");
 return [safe(label),lines(c.rows.filter(row=>row.correct).length,c.rows.length),stat(r),stat(n),good(r.minimum),good(n.minimum)];
}));
function fontLines(){
 const c=multi[+$("multiGroup").value];
 table("multiLines",["行号","原文","目标换文","OCR","重绘一致率","换文一致率"],
 c.rows.map(r=>[r.row,safe(r.source),safe(r.target),r.correct?"正确":safe(r.ocr),single(r.redraw),single(r.replacement)]));
}
$("multiGroup").onchange=fontLines;
fontLines();

const sceneNames={tickets:"工单队列",mail:"团队邮件",station:"服务站",studio:"工作室"};
const scenes=d.tickets.scenes;
scenes.forEach((p,i)=>$("ticketScene").add(new Option(sceneNames[p.id]+" · "+p.font+" · "+100*p.zoom+"%"+(p.opacity<1?" · 透明度 "+p.opacity:""),i)));
let comparing=0,requestId=0;
async function inspect(){
 const current=++requestId,s=scenes[+$("ticketScene").value],z=+$("ticketZoom").value,crop=$("iconsOnly").checked;
 $("ticketStrip").dataset.ready="false";
 document.querySelectorAll("[data-pair]").forEach(b=>b.setAttribute("aria-pressed",String(comparing===+b.dataset.pair)));
 const images=s.images.map(url=>{const img=new Image();img.src=url;return img});
 await Promise.all(images.map(img=>img.decode()));
 if(current!==requestId)return;
 const labels=["原始截图","3.0 首测换文","当前复测换文","独立参考图"];
 const flags=[[1,2],[0,2],[2,3],[0,3,1,2],[1,2]][comparing];
 const left=crop?s.cut:0,width=images[0].naturalWidth-left,height=images[0].naturalHeight;
 const strip=$("ticketStrip");
 strip.replaceChildren();
 for(const k of flags){
  const figure=document.createElement("figure"),cap=document.createElement("figcaption"),c=document.createElement("canvas");
  const diff=comparing===4;
  cap.textContent=labels[k]+(diff?" · 差异":"");
  c.width=width;c.height=height;c.style.width=width*z+"px";
  c.setAttribute("role","img");c.setAttribute("aria-label",cap.textContent);
  let src=images[k];
  if(diff){
   src=document.createElement("canvas");
   heat(src,crop?images[0]:images[3],images[k]);
  }
  c.getContext("2d").drawImage(src,left,0,width,height,0,0,width,height);
  figure.append(cap,c);strip.append(figure);
 }
 const columns=matchMedia("(max-width:700px)").matches?1:2;
 strip.style.minWidth=z>1?columns*Math.max(140,width*z)+(columns-1)*18+"px":"0";
 $("ticketView").scrollLeft=0;
 const m=rows=>stats(rows,"full_replacement");
 const ic=rows=>rows.reduce((a,r)=>a+r.icon_replacement.different,0);
 $("ticketCounts").innerHTML="<span>所选整图换文　"+compareStats(m(s.before),m(s.after))+"</span><span>图标列不同像素　"+dots(ic(s.before),ic(s.after))+"</span>";
 table("ticketRows",["类型","原标题","参考换文","整图换文 · 首测 → 复测","图标列不同像素"],s.after.map((r,i)=>{
  const a=s.before[i];return [kindNames[r.kind],safe(r.source),safe(r.target),cmp(pct(1-a.full_replacement.different/a.full_replacement.ink),single(r.full_replacement)),dots(a.icon_replacement.different,r.icon_replacement.different)];
 }));
 strip.dataset.ready="true";
}
$("ticketScene").onchange=inspect;$("ticketZoom").onchange=inspect;$("iconsOnly").onchange=inspect;
document.querySelectorAll("[data-pair]").forEach(b=>b.onclick=()=>{comparing=+b.dataset.pair;inspect()});
matchMedia("(max-width:700px)").addEventListener("change",inspect);
inspect();
table("overview",["测试集","整行 OCR","重绘一致率","换文一致率"],[
 ["列表与裁图",cmp(lines(L.previous.ocr_correct,L.previous.lines),lines(L.current.ocr_correct,L.current.lines)),compareStats(L.previous.redraw,L.current.redraw),compareStats(L.previous.replacement,L.current.replacement)],
 ["中英混排",cmp(lines(M.baseline.ocr_correct,M.baseline.rows),lines(M.current.ocr_correct,M.current.rows)),compareStats(M.baseline.redraw,M.current.redraw),compareStats(M.baseline.replacement,M.current.replacement)],
 ["字体专项","给定原文",stat(px(F,"proof")),stat(px(F,"new"))],
 ["既有回归 · "+P.cases+" 组",lines(P.ocr_correct,P.lines),stat(P.totals.redraw),stat(P.totals.replacement)]]);
const listRows=({previous:a,current:b})=>[cmp(a.lines-a.lines_below_99,passed(b.lines-b.lines_below_99,b.lines)),cmp(lines(a.passed,a.cases),lines(b.passed,b.cases)),cmp(num(a.outside_ink_damage),num(b.outside_ink_damage))];
table("allList",["列表样本","OCR","重绘 ≥99%","重绘一致率","换文一致率"],L.frames.map(f=>[safe(f.name),lines(f.current.ocr_correct,f.current.lines),listRows(f)[0],compareStats(f.previous.redraw,f.current.redraw),compareStats(f.previous.replacement,f.current.replacement)]));
const listRow=(name,p)=>[name,listRows(p)[0],p.current.replacement.different===0?"全部 "+p.current.lines+" 行":"未单列",listRows(p)[1],listRows(p)[2]];
table("rows",["测试集","重绘达标行","换文达标行","通过的图组","文字外受损像素"],[
 listRow("列表合计",L),...Object.entries(L.subsets).map(([id,p])=>listRow("　"+({list:"完整列表",row:"单行",tight:"紧裁"}[id]||id),p)),
 ["中英混排",...["redraw","replacement"].map(k=>cmp(M.baseline[k].above_or_equal_99,passed(M.current[k].above_or_equal_99,M.current[k].rows))),"—","—"],
 ["字体专项",cmp(F.baseline_proof_rows_ge99,passed(F.proof_rows_ge99,F.rows)),cmp(F.baseline_new_rows_ge99,passed(F.new_rows_ge99,F.rows)),"—","—"],
 ["既有回归",passed(P.pass_rows.redraw,P.lines),passed(P.pass_rows.replacement,P.replacement_lines),lines(P.passed,P.cases),"—"]
]);
const fr=(name,r)=>[name,cmp(r.baseline_proof_rows_ge99,passed(r.proof_rows_ge99,r.rows)),cmp(r.baseline_new_rows_ge99,passed(r.new_rows_ge99,r.rows)),stat(px(r,'proof')),stat(px(r,'new'))];
table('fonts',["类别","重绘达标行","换文达标行","重绘一致率","换文一致率"],[fr("合计",F),...Object.entries(d.font_summary).filter(([k])=>k!=="overall").map(([k,v])=>fr(k,v))]);
function filter(){
 const q=$("find").value.trim().toLowerCase(),cond=$("filter").value;
 const rows=d.glyphs.filter(g=>(g.group+g.size+g.face).toLowerCase().includes(q)&&(cond=="all"||g.now.some(m=>cond=="low"?m.exact<.99:m.different>0)));
 $("count").textContent=rows.length+" 行 · 最低分在前";
 table("details",["原始样式","缩放","实际匹配字体","重绘一致率","换文一致率"],rows.map(g=>[safe(g.size),g.zoom,safe(g.face),...g.now.map((s,i)=>cmp(pct(g.before[i]),stat(s)))]));
}
$("find").oninput=filter;$("filter").onchange=filter;filter();
function vr(name,test){
 const rows=test.groups.flatMap(g=>g.expected.map((v,i)=>v===g.actual[i]));
 return [name,lines(rows.filter(Boolean).length,rows.length),...["redraw","replacement"].flatMap(k=>[passed(test.totals[k].above_99,rows.length),stat(test.totals[k]),good(Math.min(...test.groups.flatMap(g=>g[k].rows)))])];
}
table("validation",["轮次","整行 OCR","重绘达标","重绘一致率","最低行","换文达标","换文一致率","最低行"],[vr("2.1 首测",d.first),...(d.has_final?[vr(d.version+" 复测",d.current)]:[])]);
table("validcases",["场景","重绘一致率","最低行","换文一致率","最低行"],d.first.groups.map(g=>[safe(g.case),...["redraw","replacement"].flatMap(k=>[stat(g[k]),good(Math.min(...g[k].rows))])]));
let ticket=0,mode=0;
d.pictures.forEach((p,i)=>$("sample").add(new Option(p.title,i)));
function heat(c,a,b){
 c.width=a.naturalWidth;c.height=a.naturalHeight;
 const ctx=c.getContext("2d",{willReadFrequently:true});
 ctx.drawImage(a,0,0);const old=ctx.getImageData(0,0,c.width,c.height).data;
 ctx.drawImage(b,0,0);const fresh=ctx.getImageData(0,0,c.width,c.height),v=fresh.data;
 for(let i=0;i<v.length;i+=4){const diff=old[i]!=v[i]||old[i+1]!=v[i+1]||old[i+2]!=v[i+2];for(let j=0;j<3;j++)v[i+j]=diff?[219,35,53][j]:192+v[i+j]*.24}
 ctx.putImageData(fresh,0,0);
}
async function show(){
 $("view").dataset.ready="false";
 const current=++ticket,p=d.pictures[+$("sample").value],z=+$("zoom").value;
 document.querySelectorAll("button[data-mode]").forEach(b=>b.setAttribute("aria-pressed",String(+b.dataset.mode===mode)));
 const imgs=p.frames.map(s=>{const im=new Image();im.src=s;return im});
 await Promise.all(imgs.map(im=>im.decode()));if(current!==ticket)return;
 const [l,r]=[[0,1],[3,2],[0,3],[0,3]][mode];$("left").src=imgs[l].src;$("right").src=imgs[r].src;
 const names=["原始截图","Rust 重绘原文","独立目标图","Rust 换文结果"];
 $("lc").textContent=mode===3?"重绘差异":names[l];$("rc").textContent=mode===3?"换文差异":names[r];
 const width=imgs[0].naturalWidth*z;
 for(const k of ["left","right","ld","rd"]){const el=$(k),isCanvas=el.tagName==="CANVAS";el.style.display=(mode===3)===isCanvas?"block":"none";el.style.width=width+"px"}
 if(mode===3){heat($("ld"),imgs[0],imgs[1]);heat($("rd"),imgs[2],imgs[3]);}
 $("figures").style.minWidth=z>1?(2*width+16)+"px":"0";
 $("status").innerHTML="<span>重绘　"+compareStats(p.before.redraw,p.now.redraw)+"</span><span>换文　"+compareStats(p.before.replacement,p.now.replacement)+"</span>";
 $("view").scrollLeft=0; $("view").dataset.ready="true";
}
$("sample").onchange=show;$("zoom").onchange=show;document.querySelectorAll("button[data-mode]").forEach(b=>b.onclick=()=>{mode=+b.dataset.mode;show()});show();
</script></body></html>"""


def check(path, data):
    """Exercise local interactions and compare the embedded PNGs to recorded RGB differences."""
    from playwright.sync_api import sync_playwright

    failures = []
    with sync_playwright() as toolkit:
        browser = toolkit.chromium.launch(channel="msedge", headless=True)
        page = browser.new_page(viewport={"width": 1440, "height": 1000}, offline=True)
        page.set_default_timeout(6000)
        page.on("pageerror", lambda exc: failures.append(str(exc)))
        page.on(
            "request",
            lambda req: failures.append(req.url) if req.url.startswith(("http:", "https:")) else None,
        )
        page.goto(path.as_uri())

        def ready():
            page.wait_for_selector('#ticketStrip[data-ready="true"]')

        ready()
        assert page.locator("#logo").evaluate("e => e.naturalWidth") == 256
        bench = data["bench"]
        assert page.locator("#speedTable tbody tr").count() == len(bench["fitting_groups"]) + 1
        assert page.locator("#hierarchy tbody tr").count() == len(bench["selection"]["chain"])
        for i in (1, 0):
            page.locator(f"[data-times='{i}']").click()
            for j, row in enumerate(bench["ocr"]):
                displayed = page.locator("#ocrTimes tbody tr").nth(j).locator("td").all_text_contents()
                assert displayed[0] == row["family"]
                for col, key in enumerate(("before", "indexed", "cached"), 1):
                    ms = float(displayed[col].removesuffix(" ms").replace(",", ""))
                    assert abs(ms - row[key][i]) < 0.00051, (key, i, displayed)
        for i, frame in enumerate(bench["selection"]["frames"]):
            page.locator(f"[data-snap='{i}']").click()
            page.locator("#openSnap").click()
            page.wait_for_selector("#fullSnap[open]")
            page.locator("#fullImage").evaluate("e=>e.decode()")
            assert page.locator("#fullImage").get_attribute("src") == frame["image"]
            assert frame["label"] in page.locator("#snapCaption").inner_text() or frame["level"] is None
            assert page.locator("#hierarchy tr.focus").count() == int(frame["level"] is not None)
            page.locator("#closeSnap").click()
        assert page.locator("#ticketScene option").count() == len(data["tickets"]["scenes"])
        for i, scene in enumerate(data["tickets"]["scenes"]):
            page.select_option("#ticketScene", str(i))
            page.select_option("#ticketZoom", "1")
            page.locator("#iconsOnly").uncheck()
            for mode in (0, 1, 2, 3):
                page.locator(f"[data-pair='{mode}']").click()
                ready()
                assert page.locator("#ticketStrip canvas").count() == (4 if mode == 3 else 2)
            # Compare decoded canvas pixels, including any pixels outside
            # the detected text boxes. The before/after PNGs must not drift
            # from the measurements embedded next to them.
            actual = page.evaluate(
                """cut=>{
              const cvs=[...document.querySelectorAll("#ticketStrip canvas")];
              const {width:w,height:h}=cvs[0];
              const [source,reference,first,current]=cvs.map(c=>c.getContext("2d").getImageData(0,0,w,h).data);
              const changed=(img,ref,x0)=>{
                let count=0;
                for(let y=0;y<h;y++)for(let x=x0;x<w;x++){
                  const j=(y*w+x)*4;
                  if(img[j]!==ref[j]||img[j+1]!==ref[j+1]||img[j+2]!==ref[j+2])count++;
                }
                return count;
              };
              return [first,current].map(img=>[changed(img,reference,0),changed(img,source,cut)]);
            }""",
                scene["cut"],
            )
            expected = [
                [
                    sum(r[k]["different"] for r in scene[stage])
                    for k in ("full_replacement", "icon_replacement")
                ]
                for stage in ("before", "after")
            ]
            assert actual == expected, (scene["id"], actual, expected)
            page.locator("#iconsOnly").check()
            page.select_option("#ticketZoom", "4")
            page.locator('[data-pair="4"]').click()
            ready()
            changed = page.locator("#ticketStrip canvas").evaluate_all("""items=>items.map(c=>{
              let count=0;
              const d=c.getContext("2d").getImageData(0,0,c.width,c.height).data;
              for(let j=0;j<d.length;j+=4)if(d[j]===219 && d[j+1]===35 && d[j+2]===53)count++;
              return count;
            })""")
            assert changed == [x[1] for x in expected], scene["id"]
        page.locator("#multi summary").click()
        for i, group in enumerate(data["multiface"]["cases"]):
            page.select_option("#multiGroup", str(i))
            assert page.locator("#multiLines tbody tr").count() == len(group["rows"])
        for i, _ in enumerate(data["pictures"]):
            page.select_option("#sample", str(i))
            for mode in range(4):
                page.locator(f"[data-mode='{mode}']").click()
                page.wait_for_function("()=>document.querySelector('#view').dataset.ready==='true'")
                assert page.locator("#view canvas:visible").count() == (2 if mode == 3 else 0)
        for mode in ("low", "different", "all"):
            page.select_option("#filter", mode)
            rows = sum(
                mode == "all"
                or any(m["exact"] < 0.99 if mode == "low" else m["different"] > 0 for m in row["now"])
                for row in data["glyphs"]
            )
            assert page.locator("#details tbody tr").count() == rows
        page.fill("#find", "Segoe")
        assert 0 < page.locator("#details tbody tr").count() < len(data["glyphs"])
        page.fill("#find", "")
        page.evaluate("document.querySelectorAll('details').forEach(e=>e.open=true)")
        for width in (1280, 820, 375, 320):
            page.set_viewport_size({"width": width, "height": 940})
            page.wait_for_timeout(80)
            ready()
            assert page.evaluate("document.body.scrollWidth<=innerWidth"), width
        assert all(token not in page.locator("body").inner_text() for token in ("undefined", "NaN"))
        browser.close()
    if failures:
        raise ValueError(f"Offline viewer errors: {failures}")
    print("Edge offline check passed. Timings, selector images, ticket RGB counts and filters verified.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="Verify the offline report in Edge")
    args = parser.parse_args()
    data = pack()
    encoded = json.dumps(data, separators=(",", ":"), ensure_ascii=False).replace("</", "<\\/")
    path = REPORT / "accuracy.html"
    path.write_text(PAGE.replace("/*DATA*/", encoded), encoding="utf-8")
    print(
        f"{path}: {len(data['pictures'])} comparisons, {len(data['glyphs'])} font rows, {path.stat().st_size} bytes"
    )
    if args.check:
        check(path, data)
