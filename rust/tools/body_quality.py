"""Compare repeated-line RGB output. Synthetic inputs, offline Windows only.

Run in rust/ with python tools/body_quality.py --output target/body-review
The 5.3 reference pixels and raw metrics are embedded in the shipped HTML.
Both versions use the identical examples/body_quality.rs measurement driver.
"""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
from statistics import mean
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "tests/consistency"
SCREENS = {"notes": "简短记录", "long": "连续段落", "report": "长行报告", "tight": "紧凑标点"}


def load(path):
    if path.is_file():
        text = path.read_text(encoding="utf8")
        marker = '<script id="baseline" type="application/json">'
        return json.loads(text.split(marker, 1)[1].split("</script>", 1)[0])
    data = json.loads((path / "details.json").read_bytes())
    for group in data:
        raw = (path / (group["id"] + ".png")).read_bytes()
        group["png"] = base64.b64encode(raw).decode("ascii")
    return data


def capture(exe):
    with tempfile.TemporaryDirectory(prefix="chameleon-body-") as temp:
        d = Path(temp).resolve()
        (d / "body-qa-profile").touch()
        env = dict(os.environ, LOCALAPPDATA=str(d), TEMP=str(d), TMP=str(d))
        if exe is None:
            subprocess.run(["cargo", "build", "--offline", "--release", "--example", "body_quality"],
                           cwd=ROOT, env=env, check=True)
            exe = ROOT / "target/release/examples/body_quality.exe"
        subprocess.run([exe.resolve(), d, FIXTURES], cwd=ROOT, env=env, check=True)
        return load(d)


def describe(group, mode="auto"):
    rows = [row[mode] for row in group["rows"]]
    mass = [r["mass"] for r in rows]
    if not mass or min(mass) <= 0:
        raise RuntimeError("Missing ink in " + group["id"])
    return {
        "mass_min": min(mass),
        "mass_max": max(mass),
        "variation_pct": round(100 * (max(mass) / min(mass) - 1), 4),
        "gradient_mean": round(mean(r["gradient"] for r in rows), 5),
        "energy_mean": round(mean(r["energy"] for r in rows), 5),
        "core_pixels_mean": round(mean(r["core"] for r in rows), 2),
        "chroma_pixels_range": [min(r["chroma"] for r in rows), max(r["chroma"] for r in rows)],
    }


def title(case):
    if case in SCREENS:
        return SCREENS[case]
    group, em, tracking = case.split("-", 2)
    names = {"mixed": "交替可信度", "weak": "全段低分", "trusted": "全段高分"}
    return f"{names[group]}　{em}px　{tracking}"


def metrics(previous, current):
    cases = []
    for old, new in zip(previous, current, strict=True):
        case = old["id"]
        if case != new["id"] or len(old["rows"]) != len(new["rows"]):
            raise RuntimeError(f"Group mismatch for {case}")
        before, after = describe(old), describe(new)
        item = {
            "id": case,
            "label": title(case),
            "kind": "ocr" if case in SCREENS else "metadata",
            "lines": len(new["rows"]),
            "variants_before_after": [old["distinct"], new["distinct"]],
            "before": before,
            "after": after,
            "clear": describe(new, "clear"),
            "match": describe(new, "match"),
            "projected_lines": sum(r["projected"] for r in new["rows"]),
            "same_png": old["png"] == new["png"],
        }
        cases.append(item)
    screens = [c for c in cases if c["kind"] == "ocr"]
    controls = [c for c in cases if c["kind"] == "metadata"]
    return {
        "reproduce": "python tools/body_quality.py --output target/body-review",
        "reference": "5.3.0",
        "fixture_sha256": {name: hashlib.sha256((FIXTURES / f"{name}.png").read_bytes()).hexdigest()
                           for name in SCREENS},
        "screenshot_rows": sum(c["lines"] for c in screens),
        "supplied_rows": sum(c["lines"] for c in controls),
        "groups_with_identical_output_rows": sum(c["variants_before_after"][1] == 1 for c in cases),
        "groups_with_lower_gradient_mean": [c["id"] for c in cases
                                             if c["after"]["gradient_mean"] < c["before"]["gradient_mean"]],
        "method": [
            "使用同一测量程序读取 5.3.0 发布源码构建的库与新版库，选择自动质量并逐行换入相同的含引号及标点的新句。每一行须容纳整句。",
            "四组本地 Edge 合成图经过完整 OCR、定位、拟合与自适应换文。另九组直接构造文字和字体参数，检查 17 px 及 20 px 微软雅黑的高分、弱分与混合情况。",
            "仅平移整像素，将每行的首字笔位和基线对齐后逐字节比较 440 × 30 的 RGB 裁片。保留亚像素差异。不缩放、不重采样。",
            "每个像素按三个通道相对背景和已知墨色归一后取均值。墨量为全行覆盖率之和，行间波动为最大墨量除以最小墨量再减一。边缘梯度为水平和垂直相邻覆盖率差的平方和除以总墨量。",
            "梯度是边缘对比度的辅助指标。相同句子、相同版式下才能直接比较。行间一致性不等于 OCR 正确率或对任意原始字体的还原度。",
        ],
        "cases": cases,
    }


PAGE = r"""<!doctype html><html lang="zh-CN">
<meta charset="UTF-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>变色龙 · 中文正文笔画一致性</title>
<style>
:root{font:15px/1.6 'Segoe UI','Microsoft YaHei UI',sans-serif;color:#1d3642;background:#f3f7f7}
*{box-sizing:border-box}body{margin:0}main{max-width:1300px;margin:auto;padding:34px clamp(14px,4vw,62px)}
h1{font-weight:650;font-size:clamp(24px,3vw,36px);margin:4px 0}h2{font-size:17px;margin:30px 0 9px}
small{color:#046b5c;letter-spacing:.1em;font-weight:650}p{margin:6px 0;color:#49636e}
nav,header,#stats{display:flex;flex-wrap:wrap;gap:12px;align-items:center;justify-content:space-between}nav{margin:26px 0 12px}
select,button{font:inherit;border:1px solid #c9d8dc;background:white;color:inherit;border-radius:8px;padding:7px 10px;cursor:pointer}
button{background:none;border:none;text-align:left;color:#006754;padding:0}
#stats{font-size:14px;justify-content:flex-start;gap:14px 30px;margin:6px 0 15px}
b{color:#006754;font-size:17px;letter-spacing:.01em}
#view,.table{overflow:auto;border:1px solid #ccdadd;border-radius:14px;background:white}
#pair{display:grid;grid-template-columns:minmax(max-content,1fr) minmax(max-content,1fr);min-width:max-content;gap:1px;background:#ccdadd}
figure{margin:0;display:flex;flex-direction:column;align-items:center;background:white}
figcaption{font-weight:650;padding:11px;text-align:center;background:#e7efef;width:100%}img{margin:15px;display:block;image-rendering:pixelated}
table{border-collapse:collapse;white-space:nowrap;width:100%;font-variant-numeric:tabular-nums}
td,th{padding:8px 15px;border-bottom:1px solid #dfebeb;text-align:right}
td:first-child,th:first-child{text-align:left}tr:last-child td{border-bottom:none}th{font-size:14px;background:#e7efef}
tr[aria-current=true]{background:#ddf6eb}summary{cursor:pointer;font-weight:650}details{padding:18px 0}code{word-break:break-all}
@media(max-width:770px){main{padding:16px}button,select{max-width:100%}}
</style>
<main>
<header><small>变色龙 5.4　/　中文正文测试</small><span id="count"></span></header>
<h1>相同一句话，各行的笔画是否一致？</h1>
<p>将同一句新文字排入每一行。左侧是 5.3，右侧是新版。图中保留每行实际输出像素，仅对齐首字和基线。</p>
<nav><label>测试组　<select id="case"></select></label>
<label>查看倍率　<select id="zoom"><option value="1">原始像素</option><option value="2">放大 2 倍</option><option value="4">放大 4 倍</option></select></label></nav>
<div id="stats" aria-live="polite"></div>
<div id="view"><div id="pair"><figure><figcaption>5.3　自动</figcaption><img id="old" alt="5.3 换文裁片"></figure>
<figure><figcaption>5.4　自动</figcaption><img id="new" alt="5.4 换文裁片"></figure></div></div>
<h2>四张合成截图经过完整识别</h2>
<p>输入包含中英文、局部加粗、阴影、负字距和紧凑标点。长行报告的首行原本加粗，此处检查自动整理成统一正文后的表现。</p>
<div id="ocr"></div>
<h2>九组指定字体参数的对照</h2>
<p>每组六行。交替组的行分数为 0.73–0.80 或 0.999，部分行含 12 个局部样式。全段低分组检验中性灰度合成，全段高分组检验已有可靠样式。</p>
<div id="metadata"></div>
<details open><summary>指标与复验</summary><div id="explain"></div><p>在源码 rust 目录运行 <code>python tools/body_quality.py --output target/body-review</code>。</p></details>
</main>
<script id="baseline" type="application/json">%%OLD%%</script>
<script id="current" type="application/json">%%NEW%%</script>
<script>
const report=%%REPORT%%, all=report.cases, by=id=>document.getElementById(id);
const data=['baseline','current'].map(id=>JSON.parse(by(id).textContent));
const pct=v=>v.toFixed(3).replace(/\.?0+$/,'')+'%';
const pair=(g,k,f)=>[f(g.before[k]),f(g.after[k])].join(' → ');
by('count').textContent=report.screenshot_rows+' 行完整识别　·　'+report.supplied_rows+' 行指定参数';
by('explain').innerHTML=report.method.map(m=>'<p>'+m+'</p>').join('');
function show(i){
 by('case').value=i;
 const c=all[i];
 by('stats').innerHTML='不同位图数 <b>'+c.variants_before_after.join(' → ')+'</b>　墨量波动 <b>'+pair(c,'variation_pct',pct)+'</b>　平均边缘梯度 <b>'+pair(c,'gradient_mean',n=>n.toFixed(3))+'</b>';
 ['old','new'].forEach((id,k)=>{
  const pic=by(id);
  pic.src='data:image/png;base64,'+data[k][i].png;
  pic.width=440*Number(by('zoom').value);pic.height=30*c.lines*Number(by('zoom').value);
 });
 document.querySelectorAll('tr[data-index]').forEach(r=>r.setAttribute('aria-current',Number(r.dataset.index)===i));
 by('view').scrollLeft=0;
}
for(const kind of ['ocr','metadata']){
 const table=document.createElement('table');
 table.innerHTML='<thead><tr><th>选择测试组</th><th>行数</th><th>位图数</th><th>墨量波动</th><th>平均边缘梯度</th></tr></thead>';
 const rows=document.createElement('tbody');
 all.forEach((c,i)=>{
  if(c.kind!==kind)return;
  by('case').add(new Option(c.label,i));
  const tr=document.createElement('tr');tr.dataset.index=i;
  tr.innerHTML='<td><button>'+c.label+'</button></td><td>'+c.lines+'</td><td>'+c.variants_before_after.join(' → ')+'</td><td>'+pair(c,'variation_pct',pct)+'</td><td>'+pair(c,'gradient_mean',n=>n.toFixed(3))+'</td>';
  tr.querySelector('button').onclick=()=>{show(i);by('case').scrollIntoView({block:'center'})};
  rows.append(tr);
 });
 table.append(rows);by(kind).append(table);by(kind).className='table';
}
by('case').onchange=by('zoom').onchange=()=>show(Number(by('case').value));
show(0);
</script></html>"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, help="existing body_quality example")
    parser.add_argument("--reference", type=Path, default=ROOT / "reports/body-quality.html")
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    previous = load(args.reference)
    current = capture(args.exe)
    summary = metrics(previous, current)
    if args.output:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        compact = lambda x: json.dumps(x, separators=(",", ":"), ensure_ascii=False)
        html = PAGE.replace("%%OLD%%", compact(previous)).replace("%%NEW%%", compact(current))
        html = html.replace("%%REPORT%%", compact(summary))
        args.output.with_suffix(".html").write_text(html, encoding="utf8")
        args.output.with_suffix(".json").write_text(json.dumps(summary, ensure_ascii=False, indent=2) + "\n", encoding="utf8")
    for c in summary["cases"]:
        print(c["id"], c["variants_before_after"], c["before"]["variation_pct"],
              c["after"]["variation_pct"], c["before"]["gradient_mean"], c["after"]["gradient_mean"])


if __name__ == "__main__":
    main()
