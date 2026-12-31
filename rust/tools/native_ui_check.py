"""Synthetic offscreen Win32 controls. Never starts the app or simulates input.

From rust/ on Windows with Pillow:
    python tools/native_ui_check.py --output target/native-ui-review

With no --output, print the metrics without changing any report. The frozen
5.2 reference panels are embedded in reports/native-ui.html. Use --reference
for another comparison report or a directory of individual reference PNGs.
"""
import argparse
import base64
from collections import Counter
import io
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
DPIS = [96, 102, 120, 144, 192, 240, 288]
SURFACES = ["toolbar-read", "toolbar-books", "toolbar-hint",
            "direct", "select"]


def load_pngs(directory, kinds=SURFACES):
    return {f"{kind}-{dpi}": (directory / f"{kind}-{dpi}.png").read_bytes()
            for dpi in DPIS for kind in kinds}


def reference(path):
    if path.is_dir():
        return load_pngs(path)
    blob = path.read_text(encoding="utf-8").split('<script id="reference" type="application/json">')[1]
    return {k: base64.b64decode(v) for k, v in json.loads(blob.split("</script>")[0]).items()}


def run(exe, tmp):
    frames = tmp / "frames"
    env = dict(os.environ, LOCALAPPDATA=str(tmp / "profile"), TEMP=str(tmp), TMP=str(tmp),
               CHAMELEON_NATIVE_UI=str(frames))
    for key in ("CHAMELEON_PREVIEW_BAR", "CHAMELEON_DIRECT_OUT", "CHAMELEON_SELECTOR_OUT"):
        env.pop(key, None)
    if not exe:
        cmd = ["cargo", "test", "--offline", "--release", "--lib", "--no-run",
               "--message-format=json"]
        records = subprocess.check_output(cmd, cwd=ROOT, env=env)
        exe = next(item["executable"] for line in records.splitlines()
                   if (item := json.loads(line)).get("executable") and item["profile"]["test"])
    test = tmp / "native-ui-test.exe"
    shutil.copyfile(exe, test)

    def check(*args):
        result = subprocess.run([test, *args, "--test-threads=1"], env=env, cwd=tmp,
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        output = result.stdout.decode("utf-8", "replace")
        count = re.search(r"test result: ok\. (\d+) passed", output)
        if result.returncode or not count or not int(count.group(1)):
            raise RuntimeError(output)
        return int(count.group(1))

    passed = check("desktop::labels::checks", "desktop::reader_window::toolbar::checks",
                   "desktop::reader_window::direct::native::checks", "desktop::selector::tests")
    previews = check("native_ui_preview", "--ignored")
    controls = load_pngs(frames, [*SURFACES, "toolbar-opacity","toolbar-fonts"])
    targets = int((frames / "verified-targets.txt").read_text(encoding="ascii"))
    assert targets == len(DPIS) * 2 * (15 + 6 + 7 + 11 + 6)
    return controls, passed, previews, targets


def pixels(im):
    return im.get_flattened_data() if hasattr(im, "get_flattened_data") else im.getdata()


def measure(images, dpi):
    def image(kind):
        return Image.open(io.BytesIO(images[f"{kind}-{dpi}"])).convert("RGB")
    hint = image("toolbar-hint")
    margin = round(5 * dpi / 96)
    sample = hint.crop((margin, margin, hint.width - margin, hint.height - margin))
    levels = len({c[0] for c in pixels(sample) if c[0] < 255})

    # The centre of the reset button has a uniform navy background. Estimate
    # glyph coverage in each channel relative to that actual background.
    reset = image("select").crop(tuple(round(v * dpi / 96) for v in (127, 8, 171, 34)))
    colors = Counter(pixels(reset))
    bg = colors.most_common(1)[0][0]
    ink = (244, 249, 252)
    contrast = [a - b for a, b in zip(ink, bg)]
    marked = fringes = 0
    for color, count in colors.items():
        if color == bg:
            continue
        marked += count
        alpha = [(v - b) / d for v, b, d in zip(color, bg, contrast)]
        if max(alpha) - min(alpha) > 2 / 255:
            fringes += count
    if not marked or levels < 2:
        raise RuntimeError(f"Missing control at {dpi} DPI")
    return dict(hint_red_levels=levels, reset_ink_pixels=marked, reset_fringe_pixels=fringes)


def payload(images):
    return json.dumps({k: base64.b64encode(v).decode("ascii") for k, v in images.items()},
                      separators=(",", ":"))


def html(report, before, after):
    return PAGE.replace("%%reference%%", payload(before)).replace("%%current%%", payload(after)).replace(
        "%%metrics%%", json.dumps(report["samples"], ensure_ascii=False))


PAGE = r"""<!doctype html>
<html lang="zh-CN"><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>变色龙 · 原生控件缩放对照</title>
<style>
:root{font:15px/1.65 "Segoe UI","Microsoft YaHei UI",sans-serif;color:#172d37;background:#f6f9fa}
*{box-sizing:border-box}body{margin:0}main{max-width:1560px;margin:auto;padding:30px clamp(14px,4vw,72px) 60px}
header{display:flex;gap:24px;justify-content:space-between;align-items:end;flex-wrap:wrap}
h1{font-size:clamp(25px,3vw,36px);font-weight:650;letter-spacing:.02em;line-height:1.3;margin:5px 0 8px}
p{margin:6px 0;color:#50636c}small{font-weight:650;letter-spacing:.12em;color:#006851}
nav{display:flex;gap:8px;align-items:center;flex-wrap:wrap;margin:24px 0 16px}
button,select{font:inherit;background:white;color:#28454b;border:1px solid #c9d7db;padding:6px 13px;border-radius:9px;cursor:pointer}
button:hover{border-color:#08795d}button[aria-pressed=true]{background:#006951;border-color:#006951;color:white}
nav span{margin-left:auto}#measures{display:flex;gap:24px;flex-wrap:wrap;font-variant-numeric:tabular-nums;margin:5px 0 18px}
#measures b{color:#006951;font-size:18px;margin-left:8px}
#scroller{overflow:auto;border:1px solid #d0dee0;border-radius:14px;background:white}
#grid{display:grid;grid-template-columns:minmax(max-content,1fr) minmax(max-content,1fr);gap:1px;background:#d6e1e4;min-width:max-content}
h2{margin:0;font-size:15px;font-weight:650;text-align:center;background:white;padding:11px 10px;position:sticky;top:0}
figure{margin:0;padding:9px 25px 18px;display:flex;align-items:center;flex-direction:column;justify-content:center;gap:9px;background:#eaf0f2}
figcaption{font-size:12px;color:#4b616b;text-align:center}
img{display:block;image-rendering:pixelated;max-width:none}details{margin:20px 0;color:#415863}summary{cursor:pointer;font-weight:600}
code{word-break:break-all}footer{color:#5a7079;font-size:13px}table{border-collapse:collapse;width:100%;max-width:860px}
th,td{padding:6px 10px;border-bottom:1px solid #d2dfe1;text-align:right;font-variant-numeric:tabular-nums}
@media(max-width:820px){main{padding:15px}figure{padding:10px}nav span{margin-left:0}}
@media(prefers-color-scheme:dark){
:root{color-scheme:dark;background:#181b1e;color:#e8efec}
p,footer,figcaption{color:#b6c5c5}#measures b,small{color:#80cfb7}
#scroller,button,select,th,td,h2,figure{background:#202628;color:#dde6e6;border-color:#354447}
button[aria-pressed=true]{background:#235344;border-color:#41997f}}
</style>
<main>
<header><div><small>变色龙 1.0　/　WIN32</small><h1>原生控件缩放对照</h1>
<p>切换显示比例查看同一组控件。放大查看笔画时，图像保留原像素边界。</p></div>
<label>查看倍率　<select id="zoom"><option value="1">原始像素</option><option value="2">放大 2 倍</option><option value="4">放大 4 倍</option></select></label></header>
<nav id="scale" aria-label="模拟显示缩放"></nav>
<div id="measures" aria-live="polite"></div>
<section id="scroller"><div id="grid"></div></section>
<details open><summary>七档缩放实测</summary><table>
<thead><tr><th>显示比例</th><th>DPI</th><th>提示文字色阶 · 旧 → 新</th><th>重选按钮彩边像素 · 旧 → 新</th></tr></thead>
<tbody id="rows"></tbody></table></details>
<details><summary>测量范围和复验方法</summary>
<p>5.2 和 1.0 均在内存位图上按指定的物理 DPI 绘制。图片来自合成控件，无真实桌面内容。新版可直接固定工具栏、切换翻页方式和调节不透明度。</p>
<p>提示框使用 1200 字/分的工具提示，新旧版文案和宽度略有不同，去掉边界与白色背景后统计红通道不同取值。“重选”区域用实测背景色和设计前景色计算三个通道的墨迹覆盖率，最大与最小相差超过 2/255 记为彩边像素。</p>
<p>两项指标描述本机的抗锯齿过渡和色边。字体可用性、控件字号及操作系统会影响结果。识别正文、OCR 与换文字形准确率另行验证。</p>
<p>在源码 rust 目录执行 <code>python tools/native_ui_check.py --output target/native-ui-review</code>。依赖本机 Windows、Rust 与 Python Pillow。</p>
</details><footer>对照图按物理像素生成。浏览器缩放也会改变页面上的显示尺寸。</footer>
</main>
<script id="reference" type="application/json">%%reference%%</script>
<script id="current" type="application/json">%%current%%</script>
<script>
const samples=%%metrics%%, data=['reference','current'].map(k=>JSON.parse(document.getElementById(k).textContent));
const el=id=>document.getElementById(id), controls=[['toolbar-read','阅读工具栏'],['toolbar-books','章节与搜索'],['toolbar-hint','悬停提示'],['direct','框内编辑'],['select','选区确认']];
const pair=(s,k)=>s.before[k]+' → '+s.after[k];
let active=samples[0];
function select(s){
 active=s;
 [...el('scale').children].forEach((b,i)=>b.setAttribute('aria-pressed',samples[i]===s));
 el('measures').innerHTML='<div>物理 DPI<b>'+s.dpi+'</b></div><div>提示文字色阶<b>'+pair(s,'hint_red_levels')+'</b></div><div>重选按钮彩边像素<b>'+pair(s,'reset_fringe_pixels')+'</b></div>';
 const grid=el('grid');grid.innerHTML='<h2>5.2　原有绘制</h2><h2>1.0　当前绘制</h2>';
 for(const [id,title] of controls){
   data.forEach((d,i)=>{
    const node=document.createElement('figure'),label=document.createElement('figcaption'),img=new Image();
    img.alt=(i?'1.0 ':'5.2 ')+title;
    img.onload=()=>{img.width=img.naturalWidth*Number(el('zoom').value);img.height=img.naturalHeight*Number(el('zoom').value)};
    img.src='data:image/png;base64,'+d[id+'-'+s.dpi];
    label.textContent=title;node.append(label,img);grid.append(node);
   });
 }
 const extra=document.createElement('figure'), title=document.createElement('figcaption'), img=new Image();
 extra.style.gridColumn='1 / -1';
 title.textContent='1.0　不透明度';
 img.alt='1.0 不透明度';
 img.onload=()=>{img.width=img.naturalWidth*Number(el('zoom').value);img.height=img.naturalHeight*Number(el('zoom').value)};
 img.src='data:image/png;base64,'+data[1]['toolbar-opacity-'+s.dpi];
 extra.append(title,img);grid.append(extra);
 el('scroller').scrollLeft=0;
}
samples.forEach(s=>{
 const b=document.createElement('button');b.textContent=s.scale;b.onclick=()=>select(s);el('scale').append(b);
 el('rows').insertAdjacentHTML('beforeend','<tr><td>'+s.scale+'</td><td>'+s.dpi+'</td><td>'+pair(s,'hint_red_levels')+'</td><td>'+pair(s,'reset_fringe_pixels')+'</td></tr>');
});
el('zoom').onchange=()=>select(active);select(active);
</script></html>
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", type=Path, default=ROOT / "reports/native-ui.html")
    parser.add_argument("--exe", type=Path, help="existing Rust library test executable")
    parser.add_argument("--output", type=Path, help="output stem for HTML and JSON")
    args = parser.parse_args()
    previous = reference(args.reference)
    with tempfile.TemporaryDirectory(prefix="chameleon-ui-") as where:
        current, passed, previews, targets = run(args.exe, Path(where).resolve())
    samples = []
    for dpi in DPIS:
        before = measure(previous, dpi)
        after = measure(current, dpi)
        if after["reset_fringe_pixels"]:
            raise RuntimeError(f"unexpected colour fringes at {dpi} DPI")
        samples.append(dict(dpi=dpi, scale=f"{dpi / 96 * 100:g}%", before=before, after=after))
    report = {
        "reproduce": "python tools/native_ui_check.py --output target/native-ui-review",
        "surface_pairs": len(DPIS) * len(SURFACES),
        "tests_passed": passed,
        "preview_tests_passed": previews,
        "toolbar_targets": targets,
        "opacity_previews": len(DPIS),
        "method": [
            "5.2 基线与 1.0 均用合成控件及离屏内存位图，七档物理 DPI。横、竖工具栏按变色龙和隐身模式的阅读、章节及调字布局逐按钮检查九个内部点及右、下半开边界。",
            "hint_red_levels 为工具提示文字在去除边界和白底后的红通道不同取值数。",
            "reset_fringe_pixels 为重选按钮上各通道推算出的覆盖率之差超过 2/255 的像素数。",
            "观察值受系统、字号、字体可用性影响，仅反映控件绘制，不衡量 OCR、正文拟合或换文准确率。",
        ],
        "samples": samples,
    }
    contents = json.dumps(report, ensure_ascii=False, indent=2)
    if args.output:
        args.output.parent.mkdir(exist_ok=True, parents=True)
        for kind in ["toolbar-read","toolbar-opacity","toolbar-fonts"]:
            (args.output.parent / (kind+".png")).write_bytes(current[kind+"-120"])
        args.output.with_suffix(".json").write_text(contents + "\n", encoding="utf-8")
        args.output.with_suffix(".html").write_text(html(report, previous, current), encoding="utf-8")
    print(contents)


if __name__ == "__main__":
    main()
