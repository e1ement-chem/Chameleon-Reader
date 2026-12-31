"""Fresh synthetic content. Screenshot generation only, never engine input metadata."""
from pathlib import Path
from playwright.sync_api import sync_playwright
import json,subprocess,sys,time,shutil,html
from PIL import Image,ImageChops
from concurrent.futures import ThreadPoolExecutor

root=Path(__file__).resolve().parents[1]
sample_folder=root/"tests/validation"
output=root/"reports/validation"
pairs=[
 ("填写仓库出入记录","乌云压低了山脊"),
 ("合同付款进度查询","萤火落进了草丛"),
 ("春季开放日活动安排","田埂伸向了芦苇荡"),
 ("文印申请与设备维护","渡口停着一条老船"),
 ("供应商考核资料","晚霞落在窗边"),
 ("临时办公需求变更","山路旁立着路标"),
]
mixed=[
 ("1. 修改通知渠道","蓝色的小船"),
 ("2. 任务 ID 与数据校验","云散了山峰露出"),
 ("3. 会议已调整至 14:30","风铃在夜里响了"),
 ("4. 上月服务评分 97%","那封信藏在袖里"),
 ("5. 收集 12 份调查问卷","落日染红了远山"),
 ("6. 复核第 4 期报表","苍苔间落满松针")
]
styles=[
 ("浅色侧栏","Microsoft YaHei",14,400,1.0625,"#f8f9fb","#28384f","square",pairs),
 ("深色列表","Microsoft YaHei UI",15,400,1.25,"#20222b","#e4e8ef","dot",pairs),
 ("细线复选框","DengXian",16,400,1.25,"#fff","#19242c","check",pairs),
 ("带编号的中英条目","Arial, Microsoft YaHei",16,400,1,"#fff","#1a2429","",mixed),
 ("小字号正文","SimSun",13,400,1,"#ffffff","#21252d","",pairs),
 ("小数缩放","Microsoft YaHei",15,400,1.1,"#fcfbfe","#282a31","",pairs),
 ("带透明度的次要标签","Microsoft YaHei",14,400,1,"#fff","#232933","opacity",pairs),
 ("无独立粗体字重的楷体","KaiTi",18,700,1,"#fff","#28394a","",pairs)
]
def generate():
 sample_folder.mkdir(parents=True,exist_ok=True)
 with sync_playwright() as p:
  b=p.chromium.launch(channel="msedge",headless=True)
  for i,(name,font,px,weight,z,bg,fg,style,rows) in enumerate(styles):
   tab=b.new_page(viewport={'width':420,'height':204},device_scale_factor=z)
   for side in (0,1):
    data=''.join(f'<li><span>{html.escape(r[side])}</span></li>' for r in rows)
    markup=f'''<!doctype html><html lang="zh"><meta charset="utf-8"><style>
    body{{margin:0;background:{bg};color:{fg};font:{weight} {px}px/32px {font}}}
    ul{{margin:6px 0;list-style:none;padding:0 16px}}li{{height:32px;display:flex;align-items:center;gap:8px}}
    .square li:before{{content:"";width:13px;height:13px;border-radius:3px;background:#6480b7}}
    .dot li:before{{content:"";width:6px;height:6px;border-radius:50%;background:#b3bdd1}}
    .check li:before{{content:"";width:12px;height:12px;border:1px solid #647486;border-radius:2px}}
    .opacity span{{opacity:.74}}
    </style><body><ul class="{style}">{data}</ul></body></html>'''
    tab.set_content(markup)
    tab.screenshot(path=sample_folder/f"{i}_{side}.png")
   tab.add_style_tag(content='span{visibility:hidden}')
   tab.screenshot(path=sample_folder/f"{i}_bg.png")
   tab.close()
  print(b.version)
  b.close()

def measure(a,b,bg,h):
 total=0;different=0;rows=[]
 da=ImageChops.difference(a,bg); db=ImageChops.difference(b,bg)
 m=ImageChops.lighter(da,db)
 d=ImageChops.difference(a,b)
 def count(im,y0,y1):
  r,g,b=im.crop((0,y0,im.width,y1)).split()
  return (y1-y0)*im.width-ImageChops.lighter(r,ImageChops.lighter(g,b)).histogram()[0]
 edges=[0,*[round((6+32*i)*h) for i in range(1,6)],a.height]
 for y0,y1 in zip(edges,edges[1:]):
  n=count(m,y0,y1);err=count(d,y0,y1)
  rows.append(1-err/max(1,n))
  total+=n;different+=err
 return dict(ink=total,different=different,exact=1-different/total,rows=rows)

def run(case):
 i,(name,_,_,_,z,_,_,_,rows)=case
 src=output/f"{i}.png"
 shutil.copyfile(sample_folder/f"{i}_0.png",src)
 src.with_suffix(".txt").write_text('\n'.join(y for x,y in rows),encoding='utf8')
 exe=root/"target/release/examples/probe.exe"
 subprocess.run([str(exe),str(src)],stdout=subprocess.DEVNULL,check=True)
 meta=json.loads(src.with_suffix(".probe.json").read_text(encoding="utf8"))
 actual=[l["text"] for l in meta["lines"]]
 expected=[x for x,y in rows]
 def score(ext,side):
  return measure(Image.open(src.with_suffix(ext)).convert("RGB"),Image.open(sample_folder/f"{i}_{side}.png").convert("RGB"),Image.open(sample_folder/f"{i}_bg.png").convert("RGB"),z)
 return dict(case=name,expected=expected,actual=actual,redraw=score(".proof.png",0),replacement=score(".out.png",1))

if __name__=="__main__":
 if "--generate" in sys.argv:generate()
 output.mkdir(exist_ok=True,parents=True)
 with ThreadPoolExecutor(2) as pool:results=list(pool.map(run,enumerate(styles)))
 totals={}
 for r in results:
  print(r["case"],r['actual']==r['expected'],r["redraw"]["exact"],r["replacement"]["exact"])
 for k in ("redraw","replacement"):
  pixels=sum(r[k]['ink'] for r in results);diff=sum(r[k]['different'] for r in results)
  totals[k]=dict(ink=pixels,different=diff,exact=1-diff/pixels,above_99=sum(q>=.99 for r in results for q in r[k]['rows']))
 print(totals)
 (output/"metrics.json").write_text(json.dumps(dict(groups=results,totals=totals),ensure_ascii=False,indent=2),encoding="utf8")
