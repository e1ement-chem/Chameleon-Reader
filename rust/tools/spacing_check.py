"""Offline spacing regression, independent of OCR transcription quality.

From rust/ run python tools/spacing_check.py --output target/spacing-review.
Requires Windows, Rust and Python Pillow. The self-contained report includes
the original 5.4 reference numbers and selected 5.4 renderings.
"""

import argparse
import base64
import io
import json
import os
import subprocess
import tempfile
from pathlib import Path
from statistics import mean

from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
DATA = ROOT / "tests/spacing"
SCORES = ("proof", "standard", "adaptive")


def inputs():
    index = {}
    for directory in (DATA, DATA / "holdout"):
        manifest = json.loads((directory / "manifest.json").read_bytes())
        for group in manifest["frames"]:
            for n, row in enumerate(group["rows"]):
                index[f"{group['stem']}-{n}"] = dict(
                    row, directory=directory, scale=group["scale"], browser=manifest["browser"]
                )
    return index


def picture(path, bounds=None):
    with Image.open(path) as im:
        rgb = im.convert("RGB")
        if bounds:
            rgb = rgb.crop((0, bounds[0], im.width, bounds[1]))
        data = io.BytesIO()
        rgb.save(data, "PNG", optimize=True)
        return base64.b64encode(data.getvalue()).decode("ascii")


def load(path, samples):
    if path.is_file():
        marker = '<script id="baseline" type="application/json">'
        return json.loads(path.read_text(encoding="utf8").split(marker, 1)[1].split("</script>", 1)[0])
    result = json.loads((path / "rows.json").read_bytes())
    for item in result:
        # The full 106.25% series and two fixed rows from every other scale.
        if samples[item["id"]]["scale"] == 1.0625 or item["row"] in (2, 3):
            item["image"] = picture(path / (item["id"] + ".png"))
    return result


def capture(exe, samples):
    with tempfile.TemporaryDirectory(prefix="chameleon-spacing-") as where:
        target = Path(where).resolve()
        (target / "spacing-test-profile").touch()
        env = dict(os.environ, LOCALAPPDATA=str(target), TEMP=where, TMP=where)
        if exe is None:
            subprocess.run(
                ["cargo", "build", "--offline", "--release", "--example", "spacing_check"],
                env=env,
                cwd=ROOT,
                check=True,
            )
            exe = ROOT / "target/release/examples/spacing_check.exe"
        subprocess.run([exe.resolve(), target, DATA], env=env, cwd=ROOT, check=True)
        return load(target, samples)


def summary(rows, samples):
    stats = {"rows": len(rows)}
    for key in (*SCORES,"measured"):
        if key=="measured" and "measured" not in rows[0]:
            continue
        diff = sum(r[key]["different"] for r in rows)
        ink = sum(r[key]["ink"] for r in rows)
        stats[key] = dict(
            perfect=sum(r[key]["different"] == 0 for r in rows),
            above_99=sum(r[key]["exact"] >= 0.99 for r in rows),
            different=diff,
            ink=ink,
            exact=1 - diff / ink,
            minimum=min(r[key]["exact"] for r in rows),
        )
    errors = [abs(r["origin"] - samples[r["id"]]["source_pens"][0]) for r in rows]
    stats["origin_error_px"] = dict(mean=round(mean(errors), 6), maximum=round(max(errors), 6))
    stats["same_outer_margins"] = sum(r["replacement_margins"] == r["target_margins"] for r in rows)
    stats["pairs"] = sum(r["geometry"]["pairs"] for r in rows)
    stats["core_overlaps"] = sum(r["geometry"]["overlaps"] for r in rows)
    return stats


def compare(old, new, samples):
    if list(samples) != [r["id"] for r in old] or list(samples) != [r["id"] for r in new]:
        raise RuntimeError("Reference and fixture lists differ")
    groups = {}
    for k, base in zip(("initial", "additional"), (DATA, DATA / "holdout"), strict=True):
        groups[k] = {
            tag: summary([r for r in rows if samples[r["id"]]["directory"] == base], samples)
            for tag, rows in (("before", old), ("after", new))
        }
    scales = []
    for z in sorted(set(row["scale"] for row in samples.values())):
        sides = {}
        for tag, batch in (("before", old), ("after", new)):
            subset = [r for r in batch if samples[r["id"]]["scale"] == z]
            sides[tag] = summary(subset, samples)
        scales.append(dict(scale=z, **sides))
    reductions = [
        a["id"]
        for a, b in zip(old, new, strict=True)
        if any(a[s]["exact"] > b[s]["exact"] for s in SCORES)
    ]
    return dict(
        reference="5.4.0",
        current="6.0.0",
        reproduce="python tools/spacing_check.py --output target/spacing-review",
        browser=next(iter(samples.values()))["browser"],
        method=[
            "两版使用同一测量程序。独立 Edge 截图按整行裁出，仅提供准确转写。容器左边距、首行缩进、字体、DOM 落笔位置和换文参考图均不进入拟合。",
            "首组 65 行，追加 72 行，均参与过调试。用于回归已知场景，不代表未见网页或 OCR 的正确率。",
            "重绘、常规换文、自动自适应换文均按两幅图非白像素并集计分，RGB 三通道须同时相等。逐项另加 113 × 37 像素的宽高余量，验证补白不改变分数或分母。",
            "左右容器余白是画布到首末可见墨迹的距离。首末字面留白从字形笔位和前进宽度计算，抗锯齿越界可产生负值。DOM 首字坐标仅用于事后核对，不是浏览器内部未量化的绝对真值。",
            "相邻字的笔芯间隙按横向投影测量，负数可能只表示共用某列。重叠统计要求同一像素在两个字形中按 1:2:1 加权的覆盖均至少为 128/255。",
        ],
        before=summary(old, samples),
        after=summary(new, samples),
        groups=groups,
        scales=scales,
        decreased=reductions,
    )


def page(stats, old, new, samples):
    gallery = []
    for r in new:
        if "image" not in r:
            continue
        row = samples[r["id"]]
        directory = row["directory"]
        item = dict(
            scale=row["scale"],
            css_em=row["css_em"],
            css_spacing=row["css_spacing"],
            css_indent=row["css_indent"],
            pad=row["css_padding"],
            label=f"{row['scale'] * 100:g}%　{row['family']}　{row['css_em']} px　"
            f"{row['css_spacing']:+}　·　第 {r['row'] + 1} 行",
            **r,
        )
        for side in ("source", "target"):
            item[side] = picture(directory / (r["stem"] + "." + side + ".png"), (row["top"], row["end"]))
        gallery.append(item)

    def encode(value):
        return json.dumps(value, ensure_ascii=False, separators=(",", ":")).replace("<", r"\u003c")

    return (
        PAGE.replace("%%BASE%%", encode(old))
        .replace("%%GALLERY%%", encode(gallery))
        .replace("%%METRICS%%", encode(stats))
    )


PAGE = r"""<!doctype html><html lang="zh-CN"><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>变色龙 · 字间距与边距</title>
<style>
:root{font:15px/1.6 "Segoe UI","Microsoft YaHei UI",sans-serif;color:#1d3641;background:#f4f8f8}
*{box-sizing:border-box}body{margin:0}main{max-width:1420px;margin:auto;padding:28px clamp(14px,4vw,52px)}
small{font-weight:650;color:#04705d;letter-spacing:.14em}
h1{font-size:clamp(24px,3vw,36px);margin:0 0 6px}h2{margin:28px 0 10px;font-size:18px}
p{color:#4f6571;margin:4px 0 10px}strong,b{color:#006c55}
#stats{display:grid;grid-template-columns:repeat(auto-fit,minmax(210px,1fr));gap:12px;margin:22px 0}
article{background:white;border-radius:14px;border:1px solid #d2e0e2;padding:14px 19px}
article b{display:block;font-size:24px}article span{font-size:13px;color:#405762}
nav,#numbers{display:flex;align-items:center;flex-wrap:wrap;gap:10px 22px;margin:16px 0}
select{padding:7px 11px;border:1px solid #b6cccc;border-radius:8px;background:white;color:inherit;font:inherit;max-width:100%;cursor:pointer}
#numbers{font-size:14px;font-variant-numeric:tabular-nums}#images,.table{overflow:auto;background:white;border:1px solid #d1dfe0;border-radius:12px}
figure{margin:0;min-width:max-content}figcaption{background:#e6efef;font-size:14px;padding:7px 16px;font-weight:600;position:sticky;left:0;width:100%}
.panel{position:relative;width:max-content}img{display:block;image-rendering:pixelated}canvas{position:absolute;left:0;top:0;pointer-events:none}
table{width:100%;border-collapse:collapse;white-space:nowrap;text-align:right;font-variant-numeric:tabular-nums}
td,th{border-bottom:1px solid #e0e9ea;padding:8px 16px}th{background:#e6efef;text-align:right}td:first-child,th:first-child{text-align:left}
tr:last-child td{border-bottom:none}tr[aria-current=true]{background:#e3f7ee}
button{border:none;background:none;color:#006c55;font:inherit;cursor:pointer;padding:0}details{padding:20px 0}summary{font-weight:650;cursor:pointer}
code{word-break:break-all}label{max-width:100%}
</style><main>
<small>变色龙 6.0　/　EDGE 排版验证</small><h1>字间距与容器留白</h1>
<p>给定每行的正确文字后，比较重绘与换文是否符合独立的浏览器截图。两组都参与过调试，结果只适用于这批回归样本。</p>
<section id="stats"></section><h2>观察首字、字间空隙与末尾落点</h2>
<nav><select id="case" aria-label="截图选择"></select><label>倍率　<select id="zoom"><option value="1">原始像素</option>
<option value="2">放大 2 倍</option><option value="4">放大 4 倍</option></select></label>
<label><input id="marks" type="checkbox" checked> 标注原文落笔点</label></nav>
<div id="numbers"></div><section id="images"></section>
<p>原文下方短线表示实际落笔点。每档展示第 3、4 行，106.25% 可查看全部 13 行。图片按物理像素呈现，超出宽度可横向滚动。</p>
<h2>各档缩放的逐像素结果</h2>
<p>箭头左侧为 5.4，右侧为 6.0。原字距模式另行测试，<b id="measured"></b> 行换文逐像素一致。点击缩放比例可跳转到对应样图。</p>
<div class="table"><table><thead><tr><th>缩放</th><th>行数</th><th>重绘全对</th><th>常规换文全对</th><th>自适应换文全对</th><th>两侧余白相同</th></tr></thead><tbody id="rows"></tbody></table></div>
<details open><summary>测量方法和限制</summary><div id="method"></div>
<p>在源码 rust 目录运行 <code>python tools/spacing_check.py --output target/spacing-review</code>。测试依赖 Windows、Rust 和 Python Pillow。</p></details>
</main>
<script id="baseline" type="application/json">%%BASE%%</script>
<script>
const data=%%METRICS%%,rows=%%GALLERY%%,old=JSON.parse(document.getElementById('baseline').textContent);
document.getElementById('measured').textContent=data.after.measured.perfect+' / '+data.after.rows;
const get=id=>document.getElementById(id),pct=v=>(v*100).toFixed(2)+'%';
const cards=[['校对全对',d=>d.proof.perfect],['常规换文全对',d=>d.standard.perfect],['自适应换文全对',d=>d.adaptive.perfect],['两侧余白相同',d=>d.same_outer_margins]];
for(const [title,n] of cards){get('stats').insertAdjacentHTML('beforeend','<article>'+title+'<b>'+n(data.before)+' → '+n(data.after)+'</b><span>共 '+data.after.rows+' 行</span></article>')}
function show(){
 const item=rows[Number(get('case').value)],previous=old.find(x=>x.id===item.id),z=Number(get('zoom').value);
 const sample=get('images');sample.replaceChildren();
 get('numbers').innerHTML='<span>容器内边距 <b>'+item.pad+' CSS px</b></span><span>首行缩进 <b>'+item.css_indent+' CSS px</b></span><span>拟合起笔 <b>'+item.origin+' px</b></span><span>全宽步距 <b>'+item.pitch+' px</b></span><span>首末字面留白 <b>'+item.first_bearing+' / '+item.last_bearing+' px</b></span><span>换文笔芯投影间隙 <b>'+item.geometry.min_projected_gap+' 至 '+item.geometry.max_projected_gap+' px</b></span>';
 for(const [title,src,ticks] of [['原文截图 · 左右余白 '+item.source_margins.join(' / ')+' px',item.source,item.pens],['浏览器换文参考 · 左右余白 '+item.target_margins.join(' / ')+' px',item.target],['5.4 自动换文 · '+pct(previous.adaptive.exact),previous.image],['6.0 自动换文 · '+pct(item.adaptive.exact),item.image]]){
  const fig=document.createElement('figure'),cap=document.createElement('figcaption'),box=document.createElement('div'),img=new Image();
  box.className='panel';cap.textContent=title;img.alt=title;
  img.onload=()=>{img.width=img.naturalWidth*z;img.height=img.naturalHeight*z;
   if(ticks&&get('marks').checked){
    const cv=document.createElement('canvas');cv.width=img.width;cv.height=img.height;box.append(cv);
    const ctx=cv.getContext('2d');ctx.fillStyle='#008766';
    for(const x of ticks)ctx.fillRect(Math.round(x*z),cv.height-7*z,Math.min(z,2),6*z)
   }
  };
  img.src='data:image/png;base64,'+src;box.append(img);fig.append(cap,box);sample.append(fig);
 }
 sample.scrollLeft=0;
 document.querySelectorAll('tr[data-z]').forEach(tr=>tr.setAttribute('aria-current',Number(tr.dataset.z)===item.scale))
}
rows.forEach((r,i)=>get('case').add(new Option(r.label,i)));
get('case').value=String(rows.findIndex(r=>r.scale===1.0625&&r.row===4));
get('case').onchange=get('zoom').onchange=get('marks').onchange=show;
for(const s of data.scales){
 const tr=document.createElement('tr');tr.dataset.z=s.scale;
 tr.innerHTML='<td><button>'+(s.scale*100).toFixed(3).replace(/\.?0+$/,'')+'%</button></td><td>'+s.after.rows+'</td>'+cards.map(([_,n])=>'<td>'+n(s.before)+' → '+n(s.after)+'</td>').join('');
 tr.querySelector('button').onclick=()=>{get('case').value=rows.findIndex(r=>r.scale===s.scale);show();get('case').scrollIntoView({block:'center'})};get('rows').append(tr)
}
get('method').innerHTML=data.method.map(t=>'<p>'+t+'</p>').join('');show();
</script></html>"""


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--exe", type=Path, help="compiled spacing_check example")
    cli.add_argument("--reference", type=Path, default=ROOT / "reports/spacing.html")
    cli.add_argument("--output", type=Path)
    args = cli.parse_args()
    samples = inputs()
    old = load(args.reference, samples)
    new = capture(args.exe, samples)
    report = compare(old, new, samples)
    if args.output:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.with_suffix(".json").write_text(
            json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf8"
        )
        args.output.with_suffix(".html").write_text(page(report, old, new, samples), encoding="utf8")
    for label in ("before", "after"):
        print(label, report[label])
    if report["decreased"]:
        raise RuntimeError(f"Strict RGB scores decreased on {report['decreased']}")


if __name__ == "__main__":
    main()
