"""Build the offline repeated-glyph comparison from synthetic layout records.

From rust: python tools/body_report.py --out target/body-report
No screenshot, book or user profile is loaded.
"""

import argparse
import base64
import json
import os
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

HTML = """<!doctype html><html lang="zh-CN"><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data:; script-src 'unsafe-inline'; style-src 'unsafe-inline'">
<title>变色龙 5.4 · 正文笔画与字位</title>
<style>
*{box-sizing:border-box}body{margin:0;background:#f3f7f6;color:#1c3036;font:14px/1.7 "Segoe UI","Microsoft YaHei",sans-serif;font-variant-numeric:tabular-nums}
main{max-width:1350px;margin:auto;padding:30px 32px}small,.muted{color:#52696d;font-size:13px}
h1,h2,p{margin:4px 0}h1{font-size:clamp(24px,3vw,33px)}h2{font-size:17px}
section,figure{border:1px solid #d6e3df;border-radius:14px;background:white;margin:15px 0;overflow:hidden}
section{padding:16px 20px}figure{margin:10px 0}figcaption,.bar{display:flex;justify-content:space-between;align-items:center;gap:12px;flex-wrap:wrap}
figcaption{padding:9px 17px;font-weight:600;background:#f8fbfa;border-bottom:1px solid #dfebe7}
table{width:100%;border-collapse:collapse;text-align:right;white-space:nowrap;font-size:13px}
th,td{padding:10px;border-bottom:1px solid #e3ecea}th{font-weight:500;color:#536a70;background:#f7faf9}
td:first-child,th:first-child{text-align:left}tbody tr{cursor:pointer}tr.chosen{background:#e4f4ee;color:#085b4e}
button,select{font:inherit;border:1px solid #cadbd7;border-radius:8px;color:#193d39;padding:6px 12px;background:white;cursor:pointer}
button.on{background:#087c67;color:white;border-color:#087c67}.flag{font-weight:600;color:#087c67;letter-spacing:.12em}
.pan{overflow:auto}img{display:block;margin:auto;max-width:100%}.zoom img{max-width:none;image-rendering:pixelated;margin:0}
li{margin:4px}code{font-size:13px;word-break:break-word}.pair{display:flex;gap:7px;flex-wrap:wrap}.note{margin:10px 0 14px}
@media(max-width:720px){main{padding:14px}section{padding:13px}figure img{max-width:none;margin:0}}
</style>
<main><div class="flag">变色龙 5.4　/　离线排版试验</div>
<h1>同一个字，整段看起来是否一样粗？</h1>
<p class="muted">用重复的“田”比较同一字形在不同字位的像素变化，再查看连续文字。全部示例由程序合成，未使用实际用户截图或正文。</p>
<section><h2>四组测量</h2>
<p class="muted">同一版软件，左值关闭自适应，右值开启自适应。点击表格中的一行切换图片。</p>
<div class="pan"><table><thead><tr><th>合成场景</th><th>行数</th><th>字位</th><th>不同像素样式数</th><th>墨量变异系数</th><th>最小笔位间距</th></tr></thead><tbody id="rows"></tbody></table></div>
</section>
<div class="bar"><h2 id="title"></h2><div class="pair"><button id="glyph">重复同字</button><button id="story">连续正文</button><select id="zoom" aria-label="显示尺寸"><option value="0">适应窗口</option><option value="1">原始像素</option><option value="2">放大 2 倍</option><option value="4">放大 4 倍</option></select></div></div>
<p id="note" class="muted note"></p>
<figure><figcaption>关闭自适应<small id="info0"></small></figcaption><div class="pan" id="left"><img id="off" alt="关闭自适应的合成画面"></div></figure>
<figure><figcaption>开启自适应<small id="info1"></small></figcaption><div class="pan" id="right"><img id="on" alt="开启自适应的合成画面"></div></figure>
<section><h2>测量方法与边界</h2><ul>
<li>试验程序直接构造字号、行距、颜色、字重、分段及不同拟合分数。首组特意让两个原始笔位重合，用来测试修正能力。它不能证明真实重叠的原因，也不能代表 OCR 准确率。</li>
<li>每格对齐同一个“田”的起点，比较内部 RGB 矩阵。忽略最外缘各一列，减少相邻字的影响。以每格的亮度对比平方和表示墨量，变异系数为标准差除以平均值。它用于比较同一字形的稳定性，不衡量不同汉字的天然笔画差异。</li>
<li>最小间距以像素为单位，取相邻两个字形起点之间的最小水平距离。它可发现坐标重合，不能替代对所有字形边缘的碰撞检查。</li>
<li>17 像素样本使用约 17.25 像素的字距。逐字累积再对齐字形，允许间距在 17、18 像素间变化。20 像素样本的原始字距比字号小，保留分数位置以避免进一步挤压。</li>
<li>普通正文和重复同字的字体设置一致。统计只使用上方重复同字的输出。设置、标题、脚注、背景、图标、下划线与标点由独立测试验证。</li>
</ul><p>在 Windows 源码目录 rust 内运行 <code>python tools/body_report.py --out target/body-report</code> 重新生成本报告，需使用项目字体和 Rust 环境。</p></section>
</main>
<script>
const payload=/*DATA*/;
const $=s=>document.getElementById(s);
const notes={
 Mixed:["17 px · 局部粗体与重复笔位","不确定行含多个字重和基线混合的短段。原始测量中故意加入一次笔位重合。"],
 Plain:["17 px · 长段落","20 行纯中文，原行分数和小数间距不同，没有额外的强调样式。"],
 Drift:["20 px · 字重与颜色变化","交替使用两种字体名称、字重、颜色和渲染方式。固定字距为 19.75 像素。"],
 Low:["17 px · 全段低置信","所有行的模拟拟合分数都偏低，检查有无稳定的整段后备绘制方式。"]
};
const percent=x=>(x*100).toFixed(3)+"%";
const px=x=>Number(x.toFixed(3))+" px";
let current=0,body=false;
$("rows").innerHTML=payload.checks.map(({fixture,rows,before:b,after:a})=>"<tr tabindex='0'><td>"+notes[fixture][0]+"</td><td>"+rows+"</td><td>"+a.characters+"</td><td>"+b.templates+" → "+a.templates+"</td><td>"+percent(b.ink_energy_cv)+" → "+percent(a.ink_energy_cv)+"</td><td>"+px(b.minimum_step)+" → "+px(a.minimum_step)+"</td></tr>").join("");
function resize(){
 const zoom=Number($("zoom").value);
 for(const id of ["on","off"]){
  const image=$(id);image.parentNode.classList.toggle("zoom",zoom!==0);
  image.style.width=zoom?image.naturalWidth*zoom+"px":"";
 }
}
function render(){
 const s=payload.checks[current],key=s.fixture;
 $("title").textContent=notes[key][0];
 $("note").textContent=notes[key][1];
 document.querySelectorAll("#rows tr").forEach((tr,i)=>tr.classList.toggle("chosen",i===current));
 $("glyph").classList.toggle("on",!body);$("story").classList.toggle("on",body);
 ["off","on"].forEach((id,i)=>{
   const m=i?s.after:s.before;
   $(id).onload=resize;
   $(id).src=payload.pictures[key+(body?"-story-":"-")+id];
   $("info"+i).textContent=body?"连续正文示例":m.templates+" 种像素样式　·　墨量变异 "+percent(m.ink_energy_cv);
 });
}
$("zoom").onchange=resize;
$("glyph").onclick=()=>{body=false;render()};
$("story").onclick=()=>{body=true;render()};
document.querySelectorAll("#rows tr").forEach((tr,i)=>{tr.onclick=()=>{current=i;render()};tr.onkeydown=e=>{if(e.key==="Enter")tr.click()}});
for(const id of ["left","right"])$(id).onscroll=()=>{$(id==="left"?"right":"left").scrollLeft=$(id).scrollLeft};
render();
</script></html>"""


def generate(folder):
    data = json.loads((folder / "summary.json").read_text(encoding="utf8"))
    images = {}
    for row in data["checks"]:
        for suffix in ("on", "off", "story-on", "story-off"):
            key = row["fixture"] + "-" + suffix
            images[key] = "data:image/png;base64," + base64.b64encode(
                (folder / (key + ".png")).read_bytes()
            ).decode("ascii")
    out = ROOT / "reports"
    out.mkdir(exist_ok=True)
    (out / "body-54.json").write_text(json.dumps(data, ensure_ascii=False, indent=2), encoding="utf8")
    payload = json.dumps(
        dict(**data, pictures=images), ensure_ascii=False, separators=(",", ":")
    ).replace("<", r"\u003c")
    (out / "body-54.html").write_text(HTML.replace("/*DATA*/", payload), encoding="utf8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=ROOT / "target/body-report")
    parser.add_argument(
        "--reuse", action="store_true", help="Use existing synthetic PNGs and summary.json"
    )
    args = parser.parse_args()
    folder = args.out.resolve()
    if not args.reuse:
        subprocess.run(
            ["cargo", "test", "--release", "--locked", "--offline", "--test", "body_consistency"],
            check=True,
            cwd=ROOT,
            env={**os.environ, "CHAMELEON_BODY_REPORT": str(folder)},
        )
    generate(folder)
