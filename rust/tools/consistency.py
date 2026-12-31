"""Compare actual replacement previews with frozen 5.3 results on public synthetic data."""
import argparse
import base64
import json
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
DATA = ROOT / "tests/consistency"
STAGE = ROOT / "target/consistency-after"
REPORTS = ROOT / "reports"
TITLES = {"notes": "六行记录", "long": "连续段落", "report": "大字号报告", "tight": "压缩标点"}

def pic(path):
    return "data:image/png;base64," + base64.b64encode(path.read_bytes()).decode()

def generate():
    prev=DATA / "5.3"
    left=json.loads((prev / "measure.json").read_text("utf8"))
    right=json.loads((STAGE / "measure.json").read_text("utf8"))
    assert (left["version"],right["version"])==("5.3.0","5.4.0")
    result=[]
    images={}
    for a,b in zip(left["cases"],right["cases"],strict=True):
        name=a["name"]
        assert name==b["name"] and a["ok"] and b["ok"] and b["enabled"]==a["enabled"]
        assert b["proof_unchanged"] and b["observed"]["missing"]==0
        def metrics(row):
            value=row["observed"]
            return dict(crowded=value["crowded"],stress=row["stress"]["crowded"],
                        residue=value["blank_residue"],spread=value["spread"])
        old,new=metrics(a),metrics(b)
        assert new["spread"]<.01 and not any(new[k] for k in ("crowded","stress","residue")),new
        result.append(dict(name=name,caption=TITLES[name],rows=b["enabled"],before=old,after=new))
        images[name]={"original":pic(DATA/(name+".png"))}
        for kind in ["story","ink","stress"]:
            images[name][kind]=[pic(d/f"{name}-{kind}.png")for d in [prev,STAGE]]
    assert len(result)==len(TITLES)
    overlay=json.loads((REPORTS/"overlay-check.json").read_text("utf8"))
    assert overlay["ok"]
    total=[overlay["synthetic_totals"],overlay["detected_totals"],overlay["unchanged_glyphs"]]
    count=sum(v["offset_count"] for v in total)
    assert all(v["after_mismatches"]==0 for v in total)
    out=dict(version=right["version"],ok=True,offsets=count,
        native=overlay["native"],rows=sum(v["rows"]for v in result),
        before={k:sum(v["before"][k]for v in result)for k in ["crowded","stress","residue"]},
        after={k:sum(v["after"][k]for v in result)for k in ["crowded","stress","residue"]},
        cases=result)
    (REPORTS/"consistency.json").write_text(json.dumps(out,ensure_ascii=False,indent=2),encoding="utf8")
    data=json.dumps(dict(report=out,images=images),separators=(",",":"),ensure_ascii=False)
    page=PAGE.replace("@@records@@",data.replace("<",r"\u003c")).replace("@@overlay@@",pic(REPORTS/"overlay-check.png"))
    (REPORTS/"consistency.html").write_text(page,encoding="utf8")
    print(out["rows"],out["before"],out["after"],count)

PAGE="""<!doctype html><html lang="zh-CN"><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>变色龙 5.4 · 字距与叠字对照</title>
<style>
*{box-sizing:border-box}body{font:15px/1.7 "Segoe UI","Microsoft YaHei",sans-serif;color:#243336;background:#f3f6f6;margin:0}
main{max-width:1100px;margin:auto;padding:28px 24px}header{color:#00745d;font-weight:600}h1{font-size:26px;margin:14px 0}h2{font-size:18px;margin:20px 0 10px}
small,p{color:#4e6067}section{background:white;border:1px solid #dde6e5;border-radius:12px;padding:16px 22px;margin:16px 0}
nav{display:flex;flex-wrap:wrap;gap:9px;align-items:center}button,select{font:inherit;background:white;border:1px solid #cbd8d6;border-radius:7px;padding:4px 11px;color:#223638;cursor:pointer}
button[aria-pressed=true]{color:white;background:#087c67;border-color:#087c67}label{color:#617171}
#view,details div,.scroll{overflow:auto}figure{margin:9px 0 18px}figcaption{font-size:13px;color:#576e6f;margin:7px 0}
img{display:block;border:1px solid #e1e9e8}#view img,#orig{box-sizing:content-box;image-rendering:pixelated;max-width:none}#layer{max-width:100%}summary{cursor:pointer;color:#136e62}
strong{color:#08624f}table{border-collapse:collapse;white-space:nowrap;width:100%}th,td{text-align:left;padding:8px;border-bottom:1px solid #e3e9e9;font-variant-numeric:tabular-nums}
@media(max-width:660px){main{padding:16px 8px}section{padding:12px}h1{font-size:22px}}
</style><main>
<header>变色龙　/　5.4　/　离线测试</header>
<h1>同段粗细、相邻字距与原字残留</h1>
<p>在两次发布的 Rust 源码上编译相同的测试程序，读取同一批自制 Edge 样本。文字、背景和位置均为合成，不能代表所有用户画面。</p>
<section><nav id="tabs"></nav>
<p><label>内容　<select id="kind"><option value="story">连续换文</option><option value="ink">同字重复测量</option><option value="stress">负字距压力测试</option></select></label>
<label>　倍率　<select id="zoom"><option>1</option><option>2</option><option>3</option></select></label></p>
<details><summary>查看待替换画面</summary><div><img id="orig" alt="合成输入"></div></details>
<div id="view"><figure><figcaption>5.3</figcaption><img id="old" alt="5.3 的像素输出"></figure><figure><figcaption>5.4</figcaption><img id="new" alt="5.4 的像素输出"></figure></div>
<small>1 倍显示原始像素。两幅图共享水平滚动条。调整字距后每行可容纳的字数可能发生变化，未排入的字下行接续。</small></section>
<section><h2>字距和墨量</h2><div class="scroll"><table><thead><tr><th>样本</th><th>行数</th><th>正文墨量波动</th><th>过窄字位</th><th>强制负字距</th><th>残留像素</th></tr></thead><tbody id="rows"></tbody></table></div>
<p>各列顺序均为 5.3 → 5.4。用连续的「国」字核对排版。按绿色通道相对底色的深度求和，再除以该行字数。墨量波动为最大最小值之差除以中位数。大字号报告首行本来加粗，墨量统计与过窄字位测量排除该行。</p>
<p>相邻全角汉字起笔间距小于字号的 88% 记为过窄，用于提示相压风险。负字距测试另将每行的附加字距设为 −3.5 像素。仅擦除原字后，比底色深超过 17.6 个绿色通道色阶的像素记为残留。测试还逐字核对所有排入内容，并检查原文重绘保持不变。</p></section>
<section><h2>叠加后检查原字是否露出</h2><img id="layer" src="@@overlay@@" alt="向下偏移一个像素时的系统合成对比">
<p>在隔离桌面用 GDI 实际合成测试图。保持覆盖层不透明度 100%，原字横纵各移动 −2 至 2 个物理像素。已知原字、实际识别文字和同色文字共 <strong id="offsets"></strong> 组。5.4 在这些测试中均与预期画面一致。保留图标、手动留空、分隔符和网格独立检查。</p>
<small>这个测试只衡量轻微位移时的像素遮罩。滚动后的大幅移位、动态背景、降低不透明度或不同的桌面合成条件仍会改变结果。</small></section>
</main>
<script>
const {report,images}=@@records@@;
const el=k=>document.getElementById(k);
let active="notes";
function redraw(){
 const pair=images[active][el("kind").value];
 el("orig").src=images[active].original;
 for(const [i,k]of ["old","new"].entries()){const p=el(k);p.onload=()=>p.width=p.naturalWidth*Number(el("zoom").value);p.src=pair[i]}
 for(const b of el("tabs").children)b.setAttribute("aria-pressed",b.id===active);
 el("view").scrollLeft=0
}
for(const row of report.cases){
 const b=document.createElement("button");b.id=row.name;b.textContent=row.caption;
 b.onclick=()=>{active=row.name;redraw()};el("tabs").append(b);
 const tr=el("rows").insertRow();tr.insertCell().textContent=row.caption;tr.insertCell().textContent=row.rows;
 for(const k of ["spread","crowded","stress","residue"]){
  const value=side=>k==="spread"?(row[side][k]*100).toFixed(3)+"%":row[side][k];
  tr.insertCell().textContent=value("before")+" → "+value("after")
 }
}
el("kind").onchange=el("zoom").onchange=redraw;el("offsets").textContent=report.offsets;redraw()
</script></html>"""

if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reuse",action="store_true")
    args=parser.parse_args()
    if not args.reuse:
        with tempfile.TemporaryDirectory(prefix="consistency-",dir=ROOT/"target") as profile:
            subprocess.run(["cargo","run","--release","--locked","--offline","--example","consistency","--",str(DATA),str(STAGE)],cwd=ROOT,env={**os.environ,"LOCALAPPDATA":profile},check=True)
    generate()
