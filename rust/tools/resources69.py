"""Compare two extracted Windows packages, their archives and private sessions.

Run three fresh sessions of each workload with tools/footprint.py (regular and
--fixture) and tools/portable_reading.py on a private desktop. The final
summarizer requires the recorded executable hashes to match the two releases.
"""
from pathlib import Path
import argparse
import csv
import ctypes as C
from ctypes import wintypes as W
import hashlib
import html
import json
import statistics
import zipfile

APP = Path(__file__).resolve().parents[1]
OUT = APP / "reports"
DIST = APP.parent / "dist"
M = 1048576
esc = html.escape


class Standard(C.Structure):
    _fields_ = [("allocated", C.c_longlong),("end", C.c_longlong),
                ("links", W.DWORD), ("pending", W.BYTE), ("dir", W.BYTE)]


kernel = C.WinDLL("kernel32", use_last_error=True)
create = kernel.CreateFileW
create.argtypes = [W.LPCWSTR,W.DWORD,W.DWORD,C.c_void_p,W.DWORD,W.DWORD,W.HANDLE]
create.restype = W.HANDLE
getinfo = kernel.GetFileInformationByHandleEx
getinfo.argtypes = [W.HANDLE,C.c_int,C.c_void_p,W.DWORD]
getinfo.restype = W.BOOL
kernel.CloseHandle.argtypes = [W.HANDLE]


def allocated(path):
    h = create(str(path),0x80,7,None,3,0,None)
    if h == W.HANDLE(-1).value:
        raise C.WinError(C.get_last_error())
    try:
        result = Standard()
        if not getinfo(h,1,C.byref(result),C.sizeof(result)):
            raise C.WinError(C.get_last_error())
        assert result.end == path.stat().st_size
        return result.allocated
    finally:
        kernel.CloseHandle(h)


def sha(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f,"sha256").hexdigest()


def read(name):
    return json.loads((OUT/(name+".json")).read_text("utf8"))


def group(name):
    if name.startswith("fonts/"):
        return "字体与许可"
    if name.startswith("models/"):
        return "OCR 与许可"
    if name.startswith("实测/"):
        return "开发实测"
    if name.startswith("notices/"):
        return "版权声明"
    if name.endswith(".dll"):
        return "运行库"
    if name.endswith(".exe"):
        return "程序"
    return "使用说明"


def inventory(directory):
    archive = directory.parent/(directory.name+"-Windows-x64.zip")
    with zipfile.ZipFile(archive) as z:
        zipped = {e.filename.removeprefix(directory.name+"/"):e for e in z.infolist() if not e.is_dir()}
    files = {}
    for p in directory.rglob("*"):
        if not p.is_file():
            continue
        key = p.relative_to(directory).as_posix()
        item = zipped[key]
        assert item.file_size == p.stat().st_size, key
        files[key] = dict(logical=item.file_size,physical=allocated(p),packed=item.compress_size)
    assert files.keys()==zipped.keys()
    meta = dict(logical=sum(x["logical"] for x in files.values()),
                physical=sum(x["physical"] for x in files.values()),packed=archive.stat().st_size,
                count=len(files),exe=sha(directory/"变色龙.exe"),archive=sha(archive))
    return files, meta


def memory(prefix, exe):
    runs = {}
    for scene in ("home","reading","ocr"):
        records = [read(f"{prefix}_{scene}{i}") for i in (1,2,3)]
        assert all(r["ok"] and r["isolated_desktop"] and r["exe_sha256"]==exe for r in records)
        rows=[]
        for r in records:
            if scene=="reading":
                assert r["restored_offset"]>0 and r["book_bytes"]>=10*M and r["observed_seconds"]>=25
                samples=r["measurements"]
                rows.append(dict(private=statistics.median(v["private_mib"] for v in samples),
                                 working=statistics.median(v["working_mib"] for v in samples),
                                 ack_ms=r["median_ack_ms"],steps=r["verified_offsets"],offset=r["restored_offset"]))
            else:
                if scene=="ocr":
                    assert r["recognized_seconds"]>0 and r["fixture"]=="five_rows"
                rows.append(dict(private=r["steady_private_mib"],working=r["steady_working_mib"],
                                 peak=r["peak_commit_mib"],first=r["first_window_seconds"]))
        runs[scene]=dict(median={k:statistics.median(row[k] for row in rows) for k in rows[0]},runs=rows)
    return runs


def pct(a,b):
    return (1-b/a)*100 if a else 0


def row(name,before,after,unit="MiB",bar=False):
    ratio=pct(before,after)
    value=max(before,after,1e-6)
    def number(n,color):
        background=f'<i class="{color}" style="width:{n/value*100:.1f}%"></i>' if bar else ""
        return f'<td>{n:,.2f} {unit}{background}</td>'
    saving=f'{ratio:+.1f}%' if before else "新增"
    return f'<tr><th>{esc(name)}</th>{number(before,"old")}{number(after,"new")}<td>{saving}</td></tr>'


def summary(title,rows):
    return f'<section><h2>{title}</h2><div class="slide"><table><thead><tr><th>项目</th><th>6.8</th><th>6.9</th><th>节省</th></tr></thead><tbody>{rows}</tbody></table></div></section>'


def render(data):
    a,b=data["before"],data["after"]
    mem1,mem2=data["memory"]
    text="""<!doctype html><html lang="zh-CN"><meta charset="UTF-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>变色龙 6.9 · 体积与内存</title>
<style>
:root{font:15px/1.7 'Segoe UI','Microsoft YaHei',sans-serif;color:#1b2430;--ink:#576675;--line:#e1e6eb;--bg:#fff;--fill:#f2f6fa;--accent:#17664d}
*{box-sizing:border-box}body{margin:auto;max-width:960px;padding:38px 4% 80px;background:var(--bg)}
h1{font-size:31px;letter-spacing:.02em}h2{font-size:19px;margin:26px 0 8px}p{color:var(--ink);margin:10px 0 18px}
small{color:var(--ink)}.slide{overflow:auto}table{width:100%;border-collapse:collapse;text-align:right;font-variant-numeric:tabular-nums;white-space:nowrap}
th,td{padding:9px 12px;border-bottom:1px solid var(--line)}th:first-child{text-align:left}
td:last-child{font-weight:600;color:var(--accent)}
i{display:block;height:4px;border-radius:3px;margin:4px 0 0 auto}.old{background:#9daab8}.new{background:#29a77b}
thead{background:var(--fill)}.files{max-height:550px;border:1px solid var(--line);border-radius:9px}
.files thead{position:sticky;top:0}.files th,.files td{font-size:13px}.files th:first-child{white-space:normal;overflow-wrap:anywhere;min-width:240px}
input,select,button{background:var(--bg);color:inherit;border-radius:7px;border:1px solid var(--line);font:inherit;padding:6px 10px;max-width:100%}
button{cursor:pointer}button:hover,button:focus-visible{background:var(--fill)}input{flex:1;min-width:150px}
form{display:flex;flex-wrap:wrap;gap:8px;align-items:center;margin-bottom:10px}
@media(prefers-color-scheme:dark){:root{--ink:#b5bfce;--line:#39414b;--fill:#252c34;--bg:#171b20;--accent:#70d8b2;color:#edf2f5;color-scheme:dark}}
</style><main><small>变色龙 · Windows x64</small><h1>体积与内存对比</h1>"""
    text+=f'<p>两个完整的便携目录逐文件核对。6.9 包含 {b["count"]} 个文件，可直接离线运行。容量按 1 MiB = 1,048,576 字节计算。</p>'
    text+=summary("发行包",''.join(row(label,a[k]/M,b[k]/M,bar=True) for label,k in [
        ("解压后文件总大小","logical"),("文件分配空间","physical"),("ZIP 下载体积","packed")]))
    text+=summary("各类文件",''.join(row(g,v[0]/M,v[1]/M) for g,v in data["groups"].items()))
    text+='<p>文件分配空间取自 Windows 文件信息，不计目录元数据、开发缓存和个人书籍。6.9 将开发实测移到源码资料中，便携包保留图文指南。运行时文件本身的变化可单独查看。</p>'
    for title,key in [("进程私有内存","private"),("进程工作集","working")]:
        text+=summary(title,''.join(row(name,mem1[k]["median"][key],mem2[k]["median"][key],bar=True) for k,name in
            [("home","首页空闲"),("reading","10 MiB TXT 翻页"),("ocr","五行识别后空闲")]))
    text+=summary("峰值",row("五行识别进程私有提交",mem1["ocr"]["median"]["peak"],mem2["ocr"]["median"]["peak"])+
                  row("独立大图检测",*data["detector_peak"]))
    text+='<p>同一台 Windows 电脑，每种场景使用独立桌面与临时配置，分别启动三次。首页与识别完成后各观测 10 秒，取后半段中位数。长文每次翻页至少 25 秒并验证重启位置。表内数值为三轮中位数。私有提交包含可能尚未驻留的内存，工作集包含共享页。显卡驱动和系统环境会影响结果。</p>'
    text+='<p>五行场景用相同的内置示例图片打开正式程序，确认日志记录五行。独立检测仅比较三份模型，使用相同测试程序和运行库，取三次进程峰值中位数。6.9 在磁盘保存半精度权重，运行时使用单精度，检测分片计算。</p>'
    text+='<details><summary>查看三次私有内存原始数据（MiB）</summary>'
    for k,name in [("home","首页"),("reading","长文"),("ocr","识别后")]:
        for i,mem in enumerate((mem1,mem2)):
            text+=f'<p>{name} 6.{8+i}　'+"　".join(f'{r["private"]:.2f}' for r in mem[k]["runs"])+'</p>'
    text+='</details><h2>逐文件占用</h2><p>文件名按便携目录的相对路径匹配。正数表示节省的字节，负数表示新增。CSV 另列每个文件的分配空间与压缩后大小。</p>'
    text+='<form onsubmit="return false"><input id="search" type="search" aria-label="按文件名筛选" placeholder="筛选文件或目录"><select id="kind" aria-label="按分类筛选"><option value="">全部分类</option>'+''.join(f'<option>{esc(k)}</option>' for k in data["groups"])+'</select><button id="sort" type="button">按节省量排序</button><output id="count"></output></form>'
    text+='<div class="files slide"><table><thead><tr><th>路径</th><th>6.8 字节</th><th>6.9 字节</th><th>节省字节</th></tr></thead><tbody id="rows">'
    for r in data["files"]:
        text+=f'<tr data-kind="{esc(r["group"])}" data-new="{r["logical_new"]}" data-delta="{r["delta"]}"><th>{esc(r["name"])}</th><td>{r["logical_old"]:,}</td><td>{r["logical_new"]:,}</td><td>{r["delta"]:+,}</td></tr>'
    return text+"""</tbody></table></div></main><script>
const el=id=>document.getElementById(id),rows=el('rows'),list=[...rows.children];let byReduction=false;
function refresh(){let n=0;const q=el('search').value.trim().toLowerCase(),k=el('kind').value;
for(const item of list){item.hidden=(k&&k!==item.dataset.kind)||!item.firstChild.textContent.toLowerCase().includes(q);if(!item.hidden)n++}
el('count').textContent=n+' 个文件'}
el('sort').onclick=()=>{byReduction=!byReduction;const key=byReduction?'delta':'new';list.sort((a,b)=>Number(b.dataset[key])-Number(a.dataset[key]));rows.replaceChildren(...list);el('sort').textContent=byReduction?'按新版大小排序':'按节省量排序'};
el('kind').onchange=el('search').oninput=refresh;refresh()
</script></html>"""


def main():
    args=argparse.ArgumentParser()
    args.add_argument("--old",type=Path,default=DIST/"Chameleon-6.8")
    args.add_argument("--new",type=Path,default=DIST/"Chameleon-6.9")
    opt=args.parse_args()
    a,old=inventory(opt.old.resolve())
    b,new=inventory(opt.new.resolve())
    groups={}
    rows=[]
    for k in sorted(set(a)|set(b)):
        record=dict(name=k,group=group(k))
        for metric in ("logical","physical","packed"):
            record[metric+"_old"]=a.get(k,{}).get(metric,0)
            record[metric+"_new"]=b.get(k,{}).get(metric,0)
        record["delta"]=record["logical_old"]-record["logical_new"]
        totals=groups.setdefault(group(k),[0,0])
        totals[0]+=record["logical_old"]
        totals[1]+=record["logical_new"]
        rows.append(record)
    rows.sort(key=lambda r:-r["logical_new"])
    assert sum(r["delta"] for r in rows)==old["logical"]-new["logical"]
    packs=read("ocr-pack69")["packs"]
    data=dict(before=old,after=new,groups=dict(sorted(groups.items(),key=lambda p:-p[1][0])),
        memory=[memory("baseline69",old["exe"]),memory("release69",new["exe"])],
        detector_peak=[packs[k]["median"]["large.locate"]["peak_commit_mib"] for k in ("original","fp16_tiled")],
        files=rows)
    (OUT/"resources69.json").write_text(json.dumps(data,ensure_ascii=False,indent=2),"utf8")
    (OUT/"resources69.html").write_text(render(data),"utf8")
    with (OUT/"resources69.csv").open("w",newline="",encoding="utf-8-sig") as f:
        writer=csv.writer(f)
        writer.writerow(["相对路径","分类","6.8 文件字节","6.9 文件字节","6.8 分配字节","6.9 分配字节","6.8 ZIP 载荷字节","6.9 ZIP 载荷字节","节省文件字节"])
        writer.writerows(r.values()for r in rows)
    for key in ("logical","physical","packed"):
        print(key,old[key],new[key],round(pct(old[key],new[key]),1))
    for k in ("home","reading","ocr"):
        print(k, [m[k]["median"] for m in data["memory"]])

if __name__=="__main__":
    main()
