"""Render the Rust benchmark's own PNG output into a portable comparison viewer.

Run after cargo run --release --example benchmark -- --save-images.
The generator uses the standard library only. --check adds an optional local
headless Edge check using the developer's Playwright installation.
"""

from __future__ import annotations

import argparse
import base64
import json
from pathlib import Path

PROJECT = Path(__file__).resolve().parents[1]
ROOT = PROJECT.parent
REPORT = PROJECT / "reports"
VIEWER = REPORT / "index.html"


def embed(path: Path) -> str:
    return "data:image/png;base64," + base64.b64encode(path.read_bytes()).decode("ascii")


def generate():
    results = json.loads((REPORT / "pixels.json").read_text(encoding="utf-8"))
    frames = []
    for i, case in enumerate(results["samples"]):
        generated = REPORT / "rendered" / str(i)
        frames.append(
            {
                "source": embed(ROOT / case["source"]),
                "proof": embed(generated / "proof.png"),
                "actual": embed(generated / "output.png") if case["target"] else None,
                "target": embed(ROOT / case["target"]) if case["target"] else None,
            }
        )
    payload = json.dumps(
        {"result": results, "frames": frames}, ensure_ascii=False, separators=(",", ":")
    )
    html = TEMPLATE.replace("/*PAYLOAD*/", payload.replace("</", "<\\/")).replace(
        "LOGO_PNG", embed(PROJECT / "chameleon.png")
    )
    VIEWER.write_text(html, encoding="utf-8")
    print(f"Wrote {VIEWER} ({VIEWER.stat().st_size:,} bytes).")


def check():
    from playwright.sync_api import sync_playwright

    failures = []
    with sync_playwright() as toolkit:
        browser = toolkit.chromium.launch(channel="msedge", headless=True)
        page = browser.new_page(viewport={"width": 1440, "height": 1050}, device_scale_factor=1)
        page.on("pageerror", lambda e: failures.append(str(e)))
        page.on(
            "request",
            lambda req: failures.append(req.url) if req.url.startswith(("http:", "https:")) else None,
        )
        page.goto(VIEWER.as_uri())
        page.locator("#rows tr").first.wait_for()
        page.screenshot(path=REPORT / "viewer.png")
        count = page.locator("#sample option").count()
        assert count == page.evaluate("report.cases")
        for i in range(count):
            page.select_option("#sample", str(i))
            page.wait_for_function("(i) => Number(document.body.dataset.ready) === i", arg=i)
            assert page.locator("#rows tr").count() == page.evaluate("report.samples[index].lines")
            for button in page.locator("#tabs button").all():
                if button.is_disabled():
                    continue
                button.click()
                page.wait_for_function("() => document.body.dataset.ready !== undefined")
                page.locator("#heat").click()
                page.wait_for_function("() => document.body.dataset.ready !== undefined")
                assert page.locator("#diff").is_visible()
                assert page.evaluate(
                    "Number(document.querySelector('#diff').dataset.pixels) === metric().different"
                )
                page.locator("#heat").click()
                page.wait_for_function("() => document.body.dataset.ready !== undefined")
                assert page.locator("#front").is_visible()
        page.select_option("#zoom", "5")
        assert page.evaluate(
            "document.querySelector('#frame').offsetWidth===document.querySelector('#back').naturalWidth*5"
        )
        page.locator("#slide").press("Home")
        assert page.locator("#slide").input_value() == "0"
        page.locator("#slide").press("End")
        assert page.locator("#slide").input_value() == "100"
        page.select_option("#zoom", "1")
        page.set_viewport_size({"width": 390, "height": 850})
        assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
        browser.close()
    assert not failures, failures
    print(
        f"Verified {count} sample groups, all comparison modes, RGB heatmap, zoom, slider and mobile overflow."
    )


TEMPLATE = r"""<!doctype html>
<html lang="zh-CN"><head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="color-scheme" content="light">
<title>变色龙 · 像素核验</title>
<link rel="icon" href="LOGO_PNG">
<style>
:root{--ink:#173332;--muted:#597272;--accent:#106f61;--edge:#d8e4e1;--bg:#f3f7f6;--soft:#e6f5ef;--red:#bf3243}
*{box-sizing:border-box}
body{margin:0;background:var(--bg);font:14px/1.6 "Segoe UI","Microsoft YaHei UI",sans-serif;color:var(--ink);font-variant-numeric:tabular-nums}
header{background:white;border-bottom:1px solid var(--edge)}
header>div,main{width:min(1216px,94vw);margin:auto}
header>div,.title,.row,.controls,.bar,.pills,.tabs,.facts,.browse{display:flex;align-items:center;gap:12px}
header>div{height:68px}
header img{width:34px;height:34px}
header b{font-size:23px;letter-spacing:-.8px}
.rust{font:600 11px/1.5 Consolas,monospace;color:#9a502d;background:#fff0e6;padding:3px 7px;border:1px solid #f9d8c0;border-radius:6px;letter-spacing:.6px}
header .muted{border-left:1px solid var(--edge);padding-left:16px;margin-left:4px}
#version{margin-left:auto;font-size:13px;color:var(--muted)}
main{padding:24px 0 36px}
h1,h2,p{margin:0}
h1{font-size:24px;line-height:1.45}
h2{font-size:16px}
.title,.row,.facts,.controls{justify-content:space-between;flex-wrap:wrap}
.muted,small{font-size:13px;color:var(--muted)}
.cards{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:14px;margin:15px 0}
.card,section{background:#fff;border:1px solid var(--edge);border-radius:13px;overflow:hidden}
.card{padding:14px 20px 13px}
.card strong{display:block;font-size:28px;line-height:1.4;letter-spacing:-.3px;color:var(--accent);font-weight:650}
.card .muted{display:block}
.flag{background:var(--soft);color:var(--accent);padding:4px 10px;border-radius:6px;font-weight:550;font-size:12px}
.warning{color:var(--red)!important;background:#fff1ef}
section{margin-bottom:15px}
.row,.controls{padding:15px 19px}
.controls{padding-top:11px;padding-bottom:11px;border-block:1px solid #e3ebe8}
select,button,input{font:inherit;color:inherit;cursor:pointer}
select,button{border-radius:7px;border:1px solid #d0deda;background:white;padding:6px 11px;min-height:34px}
select:hover,button:hover{border-color:#81b5a7}
button:focus-visible,input:focus-visible,select:focus-visible{outline:2px solid #3ea691;outline-offset:2px}
button:disabled{cursor:default;color:#9daead;opacity:.65}
.tabs{background:#eff4f3;padding:3px;border-radius:9px;gap:3px}
.tabs button{border:0;background:transparent;padding:4px 14px;min-height:31px;color:#506966}
.tabs button[aria-pressed=true]{background:white;box-shadow:0 1px 4px #15383220;color:var(--accent);font-weight:600}
.pills,.browse{gap:7px}
#sample{width:255px;font-weight:550}
.arrow{font-size:20px;line-height:1;padding:4px 11px}
#heat[aria-pressed=true]{color:#a32f3b;background:#fff3f3;border-color:#e5b4bd}
#heat:before{content:"";width:9px;height:9px;border-radius:50%;background:#dc4056;display:inline-block;margin-right:7px}
#imagebox{min-height:280px;max-height:524px;display:flex;overflow:auto;background:radial-gradient(#cfddda 1px,transparent 1px) 0 0/17px 17px,#eaf1ef;padding:22px 24px}
#frame{position:relative;flex:none;margin:auto;box-shadow:0 2px 14px #1a302f22;cursor:ew-resize;touch-action:none;user-select:none}
#frame img,#diff{display:block;image-rendering:pixelated;-webkit-user-drag:none}
#front,#split,#diff{position:absolute;left:0;top:0}
#split{height:100%;border-left:2px solid #06836e;pointer-events:none;box-shadow:0 0 0 1px #ffffff6e}
#split:after{content:"◀  ▶";text-align:center;font:11px/29px "Segoe UI Symbol";border:2px solid white;background:var(--accent);color:white;position:absolute;width:36px;top:50%;left:-21px;margin-top:-16px;border-radius:18px;box-shadow:0 1px 7px #043d3130}
#diff{display:none}
.bar{justify-content:center;gap:16px;padding:13px 20px;color:var(--muted);font-size:13px}
#slide{flex:1;min-width:40px;accent-color:var(--accent)}
.facts{background:#fbfdfc;border-top:1px solid #e6edeb;padding:12px 20px;gap:8px 24px;font-size:13px}
#metric{color:var(--accent);font-weight:550}
.table{max-height:360px;overflow:auto}
table{border-collapse:collapse;width:100%;white-space:nowrap;text-align:left;font-size:13px}
th,td{border-top:1px solid #e9efed;padding:10px 16px;font-weight:400}
th{background:#f7faf9;color:var(--muted);position:sticky;top:0}
td:nth-child(2),td:nth-child(3){max-width:240px;overflow:hidden;text-overflow:ellipsis}
td:nth-last-child(-n+2){color:var(--accent)}
tr:hover td{background:#f0faf6}
#legend{line-height:1.92;color:#546e6b;font-size:13px;margin:24px 3px 0}
#legend h2{color:var(--ink);margin-bottom:5px}
#legend p+p{margin-top:5px}
@media(max-width:880px){.cards{grid-template-columns:1fr 1fr}.card{padding:12px 14px}.card strong{font-size:24px}.row,.controls{padding:12px;gap:9px}.tabs button{padding:4px 10px}header .muted{display:none}.browse{max-width:100%;width:100%}#sample{min-width:80px;width:auto;flex:1}.bar{padding:9px 10px;gap:6px}.facts{padding:10px 12px}}
@media(max-width:540px){header>div{height:56px;gap:8px}.title{gap:6px}main{padding:16px 0}.cards{gap:8px}.card strong{font-size:21px}.muted,.card small{font-size:12px}.tabs{width:100%}.tabs button{font-size:13px;flex:1;padding:5px;white-space:nowrap}.bar{font-size:12px}.facts{display:block}#method,#metric{display:block}#imagebox{min-height:180px}#version{font-size:12px}}
</style>
</head>
<body>
<header><div><img src="LOGO_PNG" alt=""><b>变色龙</b><span class="rust">RUST</span><span class="muted">Windows 屏幕阅读器</span><span id="version"></span></div></header>
<main>
<div class="title"><h1>原位文字像素核验</h1><span class="muted" id="overview"></span></div>
<div class="cards" id="cards"></div>
<section>
 <div class="row">
  <div class="browse">
   <button class="arrow" id="prev" aria-label="上一个样本">‹</button>
   <select id="sample" aria-label="选择样本"></select>
   <button class="arrow" id="next" aria-label="下一个样本">›</button>
  </div>
  <div class="pills"><span id="number" class="muted"></span><span id="kind" class="flag"></span></div>
 </div>
 <div class="controls">
  <div class="tabs" id="tabs">
   <button data-tab="replace">原文与换文</button>
   <button data-tab="target">换文与目标</button>
   <button data-tab="proof">原文与重绘</button>
  </div>
  <div class="pills">
   <button id="heat" aria-pressed="false">差异像素</button>
   <select id="zoom" aria-label="显示比例">
    <option value="1">1× 原图</option><option value="2">2×</option>
    <option value="3">3×</option><option value="5">5×</option>
   </select>
  </div>
 </div>
 <div id="imagebox"><div id="frame"><img id="back" alt=""><img id="front" alt=""><div id="split"></div><canvas id="diff"></canvas></div></div>
 <div class="bar"><span id="left"></span><input id="slide" type="range" min="0" max="100" value="42" aria-label="左右对比滑块"><span id="right"></span></div>
 <div class="facts"><span id="method"></span><span id="metric" aria-live="polite"></span></div>
</section>
<section>
 <div class="row"><h2>逐行识别与排版</h2><span class="muted" id="lines"></span></div>
 <div class="table"><table><thead><tr><th>行</th><th>识别原文</th><th>实际换文</th><th>匹配字体</th><th>字号 px</th><th>字重</th><th>基线 y</th><th>字距 px</th><th>重绘匹配</th><th>换文匹配</th></tr></thead><tbody id="rows"></tbody></table></div>
</section>
<div id="legend">
 <h2>如何核对结果</h2>
 <p>拖动分隔条查看换文效果。「换文与目标」对照 Rust 程序输出和原应用直接排版的参考图。「原文与重绘」检查清除原字后重新绘制的结果。开启「差异像素」时，任一 RGB 通道不同的位置都会标红。没有差异时只显示淡灰底图。</p>
 <p id="scope"></p>
 <p>识别和拟合只读原截图，换文时通过阅读器的分页流程填入指定文字。渲染结束后再读参考图。匹配率统计两张图相对于空白背景的笔画像素并集，整帧逐像素比较。漏字、残影、错位及意外的背景改动均计入差异。时间仅包括识别与字体拟合。</p>
 <p>部分样本共用文字，且已用于开发调试。聊天气泡为模拟页面。每个结果只反映这里的截图和本机字体环境，无法推断任意窗口的识别或换文准确率。所有图片与脚本均嵌入本页，可离线查看。</p>
</div>
</main>
<script>
const {result:report,frames}=/*PAYLOAD*/;
const $=id=>document.getElementById(id), num=n=>n.toLocaleString("zh-CN");
const percent=n=>n===1?"100%":(n*100).toFixed(4)+"%";
const totals=report.totals, main=report.suites.main, extra=report.suites.independent, desktop=report.suites.desktop_sources;
$("version").textContent=report.engine;
$("overview").textContent="离线截图回归   ·   "+report.passed+" / "+report.cases+" 组通过   ·   "+(report.deep?"扩展匹配":"标准匹配");
$("scope").textContent="本页汇总 "+main.lines+" 行固定测试和 "+extra.lines+" 行补充测试。其中特别标注的 "+desktop.lines+" 行来自 Edge、Excel 和 Word 真实窗口的历史截图，使用 Rust 版离线重绘和排版。屏幕上的实时覆盖需另行检验。"+(report.lines-report.replacement_lines)+" 行混排文字只测试原文识别与重绘。";
const cards=[
 ["原文识别",report.ocr_correct+" / "+report.lines,"整行核对文字、标点和空格"],
 ["原文重绘",percent(totals.redraw.exact),num(totals.redraw.ink)+" 个笔画像素"],
 ["换文匹配",percent(totals.replacement.exact),report.replacement_lines+" 行 · "+num(totals.replacement.ink)+" 个笔画像素"],
 ["换文差异",num(totals.replacement.different)+" px","最大通道误差 "+totals.replacement.maximum+" / 255"]
];
function node(tag,text,cls=""){
 const el=document.createElement(tag);el.textContent=text;el.className=cls;return el
}
for(const [title,value,caption] of cards){
 const card=node("div","","card");card.append(node("span",title),node("strong",value),node("small",caption));$("cards").append(card)
}
let index=report.samples.findIndex(s=>s.name.includes("五行")),tab="replace",heat=false,request=0;
if(index<0)index=0;
for(const [i,s] of report.samples.entries())$("sample").add(new Option(s.name,i));
const tabs=[...document.querySelectorAll("#tabs button")];
function metric(){
 const sample=report.samples[index];
 return tab==="proof" ? sample.redraw : sample.replacement
}
function slider(){
 const n=Number($("slide").value);
 $("front").style.clipPath="inset(0 "+(100-n)+"% 0 0)";$("split").style.left=n+"%";
}
function scale(){
 const ratio=Number($("zoom").value),w=$("back").naturalWidth*ratio,h=$("back").naturalHeight*ratio;
 for(const id of ["frame","back","front","diff"]){$(id).style.width=w+"px";$(id).style.height=h+"px"}
}
function drawDiff(){
 const canvas=$("diff"),ctx=canvas.getContext("2d",{willReadFrequently:true});
 const w=canvas.width=$("back").naturalWidth,h=canvas.height=$("back").naturalHeight;
 ctx.drawImage($("back"),0,0);const b=ctx.getImageData(0,0,w,h).data;
 ctx.drawImage($("front"),0,0);const output=ctx.getImageData(0,0,w,h),a=output.data;
 let different=0;
 for(let i=0;i<a.length;i+=4){
  if(a[i]!==b[i]||a[i+1]!==b[i+1]||a[i+2]!==b[i+2]){
   a[i]=220;a[i+1]=40;a[i+2]=65;different++
  }else{
   const gray=(a[i]*.3+a[i+1]*.59+a[i+2]*.11)*.27+185;
   a[i]=a[i+1]=a[i+2]=gray
  }
 }
 ctx.putImageData(output,0,0);
 canvas.dataset.pixels=different;
}
function details(sample){
 $("rows").replaceChildren();
 for(const item of sample.details){
  const row=document.createElement("tr");
  const cells=[
   item.line,item.text,item.new_text??"—",item.family+(item.runs?" · "+item.runs.length+" 段":""),
   item.size,item.weight,item.baseline,Number(item.tracking.toFixed(4)),
   percent(item.redraw.exact),item.replacement?percent(item.replacement.exact):"—"
  ];
  for(const value of cells){const td=node("td",value);td.title=value;row.append(td)}
  if(item.runs)row.children[3].title=item.runs.map(r=>(r.start+1)+"–"+r.end+"  "+r.font+" / "+r.weight+" / "+r.color).join("\n");
  for(const [offset,score] of [[8,item.redraw],[9,item.replacement]]){
   if(score){
    row.children[offset].title=num(score.different)+" / "+num(score.ink)+" 像素不同";
    if(score.exact<.99)row.children[offset].className="warning";
   }
  }
  $("rows").append(row)
 }
 $("rows").parentElement.parentElement.scrollTop=0
}
async function show(){
 const id=++request,s=report.samples[index],f=frames[index];
 delete document.body.dataset.ready;
 if(!f.target)tab="proof";
 $("sample").value=index;
 $("number").textContent="第 "+(index+1)+" / "+report.cases+" 组";
 $("kind").textContent=s.desktop_source?"真实窗口截图 · 离线复测":s.independent?"补充样本 · 离线复测":"固定样本 · 离线复测";
 for(const btn of tabs){btn.disabled=!f.target&&btn.dataset.tab!=="proof";btn.setAttribute("aria-pressed",btn.dataset.tab===tab)}
 $("heat").setAttribute("aria-pressed",heat);
 const pairs={
  replace:[f.source,f.actual,"原始截图","Rust 换文"],
  target:[f.actual,f.target,"Rust 换文","独立目标图"],
  proof:[f.source,f.proof,"原始截图","Rust 重绘"]
 };
 const [front,back,left,right]=pairs[heat&&tab==="replace"?"target":tab];
 $("front").src=front;$("back").src=back;
 try{await Promise.all([$("front").decode(),$("back").decode()])}catch(e){if(id!==request)return;throw e}
 if(id!==request)return;
 $("front").alt=left;$("back").alt=right;
 $("left").textContent=heat?left+"与"+right:left;
 $("right").textContent=heat?"红色标出差异":right;
 $("diff").style.display=heat?"block":"none";
 $("split").style.display=heat?"none":"block";
 $("slide").disabled=heat;
 $("frame").style.cursor=heat?"default":"ew-resize";
 scale();slider();if(heat)drawDiff();
 const score=metric();
 $("method").textContent="原始尺寸  "+$("back").naturalWidth+" × "+$("back").naturalHeight+" px";
 $("metric").textContent=(tab==="proof"?"重绘对原图":"换文对目标")+"   ·   "+num(score.different)+" / "+num(score.ink)+" 像素不同   ·   "+percent(score.exact)+" 一致";
 $("metric").className=score.exact<.99?"warning":"";
 $("lines").textContent=s.ocr_correct+" / "+s.expected_lines+" 行识别正确   ·   用时 "+s.seconds.toFixed(2)+" 秒";
 details(s);
 $("imagebox").scrollTo(0,0);
 document.body.dataset.ready=index;
}
function select(i){index=(i+report.cases)%report.cases;show()}
$("sample").onchange=e=>select(Number(e.target.value));
$("prev").onclick=()=>select(index-1);$("next").onclick=()=>select(index+1);
$("zoom").onchange=scale;$("slide").oninput=slider;
$("heat").onclick=()=>{heat=!heat;if(heat&&tab==="replace")tab="target";show()};
for(const btn of tabs)btn.onclick=()=>{tab=btn.dataset.tab;heat=false;show()};
function drag(e){
 if(heat)return;
 const rect=$("frame").getBoundingClientRect();
 $("slide").value=(e.clientX-rect.left)/rect.width*100;slider()
}
$("frame").onpointerdown=e=>{if(!heat){$("frame").setPointerCapture(e.pointerId);drag(e)}};
$("frame").onpointermove=e=>{if($("frame").hasPointerCapture(e.pointerId))drag(e)};
show();
</script>
</body></html>
"""


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    generate()
    if args.check:
        check()
