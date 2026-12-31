"""Generate a self-contained comparison of column layout on synthetic lines.

From rust: python tools/column_report.py --out target/column-report
The runner reads only the project and its generated fixtures.
"""

import argparse
import base64
import json
import os
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

HTML = """<!doctype html>
<html lang="zh-CN">
<meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none';img-src data:;style-src 'unsafe-inline';script-src 'unsafe-inline'">
<title>变色龙 6.0 · 分栏、行距与字边距</title>
<style>
*{box-sizing:border-box}body{background:#f4f7f6;margin:0;color:#192f35;font:14px/1.7 "Segoe UI","Microsoft YaHei",sans-serif;font-variant-numeric:tabular-nums}
main{max-width:1490px;margin:auto;padding:30px 32px}h1,h2,p{margin:5px 0}h1{font-size:clamp(24px,2.35vw,33px)}h2{font-size:18px}
small,.muted{font-size:13px;color:#50696d}.brand{font-weight:650;color:#087c67;font-size:13px;letter-spacing:.13em}
.row,.bar,.legend{display:flex;align-items:center;gap:10px;flex-wrap:wrap}.bar,figcaption{justify-content:space-between}
.grid,.pictures{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:14px;margin:18px 0}.pictures{grid-template-columns:repeat(2,minmax(0,1fr));margin:12px 0}
section,figure,.stat{border-radius:15px;background:#fff;border:1px solid #d9e5e2;overflow:hidden;margin:0}
section,.stat{padding:16px 18px}.stat b{display:block;font-size:26px;color:#066753;margin:2px 0}
figcaption{display:flex;align-items:center;gap:8px;padding:11px 16px;border-bottom:1px solid #dce6e3;background:#f9fbfa;font-weight:600}
figure small{font-weight:400}.pan{overflow:auto}img{display:block;width:100%;user-select:none}
.picture{position:relative;margin:auto;max-width:100%}.picture svg{position:absolute;inset:0;width:100%;height:100%;pointer-events:none}
.legend{font-size:13px;color:#4c6767;gap:18px;margin:9px 0 16px}.legend i{display:inline-block;width:20px;height:2px;vertical-align:middle;margin:0 5px 2px 0}
button,select{font:inherit;border:1px solid #c8d9d4;cursor:pointer;color:inherit;padding:7px 12px;background:#fff;border-radius:8px}
button.active{color:#fff;background:#087c67;border-color:#087c67}.bar{margin:10px 0}
table{white-space:nowrap;width:100%;text-align:right;border-collapse:collapse;font-size:13px}td,th{padding:9px 11px;border-bottom:1px solid #e9efee}
td:first-child,th:first-child{text-align:left}th{font-weight:500;background:#f5f9f7;color:#566c6d}tbody tr{cursor:pointer}tbody tr:hover,tbody tr.active{background:#e6f5ee;color:#075845}
#detail{background:#f5f9f7;padding:12px 15px;border-radius:10px;word-break:break-word;font-size:13px;margin-top:13px}#detail b{color:#0e6558}
details{margin:15px 0}summary{cursor:pointer;font-weight:600;margin-bottom:7px}li{margin:5px 0}code{font-size:13px;word-break:break-all}
@media(max-width:1000px){.grid{grid-template-columns:repeat(2,minmax(0,1fr))}.pictures{grid-template-columns:1fr}main{padding:17px}}
@media(max-width:580px){main{padding:10px}section,.stat{padding:11px}.stat b{font-size:20px}.grid{gap:8px}button,select{padding:5px 8px}}
</style>
<main>
<div class="brand">变色龙 6.0　/　合成排版验证</div>
<h1>同栏文字如何排齐</h1>
<p class="muted">比较对齐前后的文字起点、行距和实际笔画。三张图均由本机合成，覆盖两种首行缩进、独立分栏和自然收尾的短行。</p>
<div id="stats" class="grid"></div>
<div class="bar">
<div id="modes" class="row"></div>
<div class="row">
<select id="content" aria-label="查看内容"><option value="">测量用汉字</option><option value="-story">含标点正文</option><option value="-source">合成原图与换文</option></select>
<label><input id="rulers" type="checkbox"> 显示参照线</label>
<label><input id="zoom" type="checkbox"> 原始像素</label>
</div></div>
<div class="pictures">
<figure><figcaption><span id="before">关闭自适应</span><small id="info"></small></figcaption><div class="pan" id="pane0"><div class="picture"><img id="img0" alt="未调整的排版"><svg id="guide0"></svg></div></div></figure>
<figure><figcaption>开启自适应<small id="range"></small></figcaption><div class="pan" id="pane1"><div class="picture"><img id="img1" alt="同栏对齐后的排版"><svg id="guide1"></svg></div></div></figure>
</div>
<div class="legend"><span><i style="background:#087c67"></i>首尾字位</span><span><i style="background:#ca7929"></i>基线</span><span id="note"></span></div>
<section>
<h2>分段数据</h2>
<p class="muted">左值为关闭，右值为开启，单位均为像素。跨度是本组最大值减最小值。选中行可核对原始测量。</p>
<div class="pan"><table><thead><tr><th>测量区域</th><th>首字起点跨度</th><th>末字起点跨度</th><th>行距跨度</th><th>每行平均步进跨度</th><th>左侧墨迹跨度</th><th>右侧墨迹跨度</th></tr></thead><tbody id="table"></tbody></table></div>
<div id="detail"></div>
</section>
<details open><summary>读图与复验</summary>
<section><ul>
<li>这是同一版本的开关对照。程序用本地字体生成文字及测量记录，并模拟起点和基线偏差、不同拟合分数、字号和字距。未读取用户截图，模拟分数不能当作真实 OCR 结果。</li>
<li>每栏两段，每段 8 行。第一段缩进两字，第二段缩进一字，并保留段落之间的空隙。正文起点统计排除首行，末字统计排除明显短于其余行的最后一行。</li>
<li>每行平均步进等于末字和首字的起点之差除以间隔数量。行距按相邻基线之差测量。分数像素排版时，行距可在两个相邻整数间自然变化，避免累计漂移。</li>
<li>在实际输出的白底图中，按红、绿、蓝 1∶2∶1 加权亮度低于 155 的像素确定可见笔画。字形两侧自带留白，即便首字起点完全相同，不同文字的可见笔画仍可能相差一两个像素。</li>
<li>数值仅针对“测量用汉字”。它使用连续汉字来区分字距变化与标点宽度。另附的含标点正文用于查看真实阅读时的自然换行。字号、字宽和位置等手调项、独立标题和列表另有控制测试。</li>
</ul>
<p>在 Windows 源码包的 rust 目录执行 <code>python tools/column_report.py --out target/column-report</code>。程序将运行 <code>tests/column_rhythm.rs</code> 并导出离线图文与数字记录。</p>
</section></details></main>
<script>
const {cases,images}=/*DATA*/;
const $=id=>document.getElementById(id);
const fmt=n=>Number(n.toFixed(3));
const pages={Exact:["全高分行","各行均设为高置信，只有起点和行距的测量存在偏差。"],Noisy:["字号与间距波动","同一段中加入轻微字号差别、字距漂移和分数波动。"],Columns:["左右双栏","左右两栏使用不同尺寸和行距，独立估计各自的排版。"]};
let current=1,selected=0;
function cards(groups){
 const item=(title,key)=>'<div class="stat">'+title+'<b>'+fmt(Math.max(...groups.map(g=>g.off[key])))+' → '+fmt(Math.max(...groups.map(g=>g.on[key])))+' px</b><small>当前图片各段中最大的跨度</small></div>';
 $("stats").innerHTML=item("首字起点","first_spread")+item("末字起点","last_spread")+item("相邻基线间距","y_spread")+item("首字可见笔画","first_ink_spread");
}
function inspect(){
 const g=cases[current].groups[selected];
 document.querySelectorAll("#table tr").forEach((tr,j)=>tr.classList.toggle("active",j===selected));
 const list=a=>a.map(fmt).join("　");
 $("detail").innerHTML="<b>基线坐标</b><br>关闭　"+list(g.off.baselines)+"<br>开启　"+list(g.on.baselines)+
  "<p><b>开启后的首字起点</b>　"+list(g.on.positions)+"</p><p><b>首字笔画左缘</b>　"+list(g.on.first_ink)+
  "</p><p><b>首行缩进</b>　"+fmt(g.on.indent)+" px　　<b>各行字数</b>　"+list(g.on.letters)+"</p>";
}
function overlay(j){
 const c=cases[current],im=$("img"+j),svg=$("guide"+j);
 if(!im.naturalWidth)return;
 im.parentNode.style.width=im.naturalWidth+"px";im.parentNode.style.maxWidth=$("zoom").checked?"none":"100%";
 svg.setAttribute("viewBox","0 0 "+im.naturalWidth+" "+im.naturalHeight);
 if(!$("rulers").checked||$("content").value!==""){svg.innerHTML="";return;}
 let lines="";
 for(const g of c.groups){
  const data=j?g.on:g.off;
  for(let i=0;i<data.baselines.length;i++){
   const y=data.baselines[i],x=data.positions[i],end=data.last_origins[i];
   lines+='<path d="M'+x+' '+(y+2)+'H'+end+'" stroke="#ca7929" opacity=".65" stroke-dasharray="3 3"/><path d="M'+x+' '+(y-16)+'v21 M'+end+' '+(y-16)+'v21" stroke="#087c67" stroke-width="1.4"/>';
  }
 }
 svg.innerHTML=lines;
}
function draw(){
 const c=cases[current],name=c.fixture,display=$("content").value;
 cards(c.groups);
 document.querySelectorAll("#modes button").forEach((b,i)=>b.classList.toggle("active",i===current));
 $("before").textContent=display==="-source"?"合成原图":"关闭自适应";
 $("info").textContent=pages[name][0];
 $("note").textContent=pages[name][1];
 $("range").textContent=c.groups.length+" 段　·　"+8*c.groups.length+" 行";
 $("rulers").disabled=display!=="";
 for(const j of [0,1]){
  const image=$("img"+j);image.onload=()=>overlay(j);
  const key=display==="-source"?(j?"-story-on":"-source"):display+(j?"-on":"-off");
  if(image.src===images[name+key])overlay(j);else image.src=images[name+key];
 }
 $("table").innerHTML=c.groups.map(g=>{
   const title=(name==="Columns"?(g.column?"右栏":"左栏"):"单栏")+" · 第 "+(g.section+1)+" 段";
   return '<tr tabindex="0"><td>'+title+"</td>"+["first_spread","last_spread","y_spread","x_step_spread","first_ink_spread","last_ink_spread"].map(k=>"<td>"+fmt(g.off[k])+" → "+fmt(g.on[k])+"</td>").join("")+"</tr>";
 }).join("");
 document.querySelectorAll("#table tr").forEach((tr,j)=>{tr.onclick=()=>{selected=j;inspect()};tr.onkeydown=e=>{if(e.key==="Enter")tr.click()}});
 inspect();
}
cases.forEach((c,i)=>{const b=document.createElement("button");b.textContent=pages[c.fixture][0];b.onclick=()=>{current=i;selected=0;draw()};$("modes").append(b)});
for(const id of ["content","rulers","zoom"])$(id).onchange=draw;
for(const [a,b] of [["pane0","pane1"],["pane1","pane0"]])$(a).onscroll=()=>{$(b).scrollLeft=$(a).scrollLeft};
draw();
</script></html>"""


def publish(folder):
    cases = json.loads((folder / "columns.json").read_text(encoding="utf8"))
    images = {}
    for case in cases:
        for suffix in ("-source", "-off", "-on", "-story-off", "-story-on"):
            key = case["fixture"] + suffix
            images[key] = "data:image/png;base64," + base64.b64encode(
                (folder / (key + ".png")).read_bytes()
            ).decode("ascii")
    out = ROOT / "reports"
    out.mkdir(exist_ok=True)
    data = dict(
        kind="Synthetic column layout comparison with measured first and last glyph cores", cases=cases
    )
    (out / "columns-60.json").write_text(json.dumps(data, indent=2, ensure_ascii=False), encoding="utf8")
    body = json.dumps(dict(**data, images=images), ensure_ascii=False, separators=(",", ":")).replace(
        "<", r"\u003c"
    )
    (out / "columns-60.html").write_text(HTML.replace("/*DATA*/", body), encoding="utf8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=ROOT / "target/column-report")
    parser.add_argument("--reuse", action="store_true")
    args = parser.parse_args()
    folder = args.out.resolve()
    if not args.reuse:
        subprocess.run(
            ["cargo", "test", "--offline", "--locked", "--release", "--test", "column_rhythm"],
            cwd=ROOT,
            env={**os.environ, "CHAMELEON_COLUMNS": str(folder)},
            check=True,
        )
    publish(folder)
