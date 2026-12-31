"""Local, synthetic paragraph fixtures. No text or pixels from a user's desktop."""
from pathlib import Path
from playwright.sync_api import sync_playwright
BASE=Path(__file__).resolve().parent
ROWS=[
    '四月底的工作安排已经确认，负责整理会议记录的同事会在下班前把全部附件和发言内容上传到共享目录。',
    '以后所有新增的材料都需要先保存至 Work 区域，然后再根据日期和任务的名称整理为不同的文件夹。',
    '周三下午三点之前需要更新进度，打开 Project 页面进入设置，检查所有成员的权限是否已经正确。',
    '部分段落增加了提示文字，<b>这些重要的内容</b>需要在下次汇报之前再次确认，同步完成以后记得留存一份。',
    '文档已经更新至最新版本，请打开浏览器查看详细说明，遇到问题可以随时在评论中留下具体的建议。',
    '临时资料可以直接导入，提交前记得核对编号、名称和日期，之后再通过邮件把材料发送给相关同事。',
    '这里是第二段的开头。重新组织正文之后，有些句子明显变短了，也有一些词语被合并放在同一行里。',
    '业务同事希望周四之前能把工作计划表放到公共目录里。没有填完的项目，可以保留到下周再做修改。',
    '项目文件已经过审核，相关内容还在等待进一步的确认，收到回复以后就能开始布置下个阶段的工作。',
    '访问权限的调整已经完成，下载最新的模板进行核对。过期的草稿需要删除，归档的文件要做好备份。',
    '如果需要临时暂停服务，请事先与团队沟通，避免影响其他人的正常使用，操作完成后记得检查日志。',
    '下午还有一场讨论，主要内容包括新增的流程和其他需要注意的事项，讨论结果将在次日向全组公布。',
]
def scene(mode):
    n=6 if mode=="notes" else len(ROWS)
    size=20 if mode=="report" else 17
    ratio=1.0625 if mode in ('notes','long','tight') else 1
    bg,fg=('#faf9f9','#1f1f1f') if size==20 else ('#fff','#1f2329')
    pitch=28 if size==20 else 27.6
    tracking=-.25 if size==20 else .297
    h=round(n*pitch)+(12 if n>6 else 0)
    width=883 if n==6 else 888
    parts=[]
    for i,s in enumerate(ROWS[:n]):
        y=round(i*pitch)+(9 if i>=6 else 0)
        x=43 if i in (0,6) else 9
        # Distinct compositor paths acting on the same nominal font.
        if mode=='report':
            x=54 if i in (0,6) else 9
        if mode=='tight':
            s=s.replace("。","").replace("，",'<em>，</em>').replace("、","，")
        s=s[:42] if size==20 and '<' not in s else s
        y0=(y+(0.5 if i in [0,3,5,8] else 0))/ratio
        style="text-shadow:0 0 .56px rgba(31,35,41,.44)" if i in (0,3,5,8,11) and mode!="tight" else ""
        if mode=='report' and i==0:style='font-weight:700'
        parts.append(f'<div style="left:{x/ratio}px;top:{y0}px;max-width:{(width-x-9)/ratio}px;{style}">{s}</div>')
    css=f"""body{{margin:0;background:{bg};color:{fg}}}
    div{{position:absolute;white-space:nowrap;overflow:hidden;text-overflow:clip;
         font:400 {size/ratio}px/{(size+5)/ratio}px "Microsoft YaHei";letter-spacing:{tracking/ratio}px}}
    em{{font-style:normal;letter-spacing:-6px}}"""
    return f'<!DOCTYPE html><meta charset=utf-8><style>{css}</style>'+''.join(parts),width,h,ratio
if __name__=="__main__":
    with sync_playwright() as pw:
        browser=pw.chromium.launch(channel="msedge",headless=True)
        for mode in ("notes","long","report","tight"):
            html,w,h,dpr=scene(mode)
            page=browser.new_page(viewport={"width":round(w/dpr),"height":round(h/dpr)},device_scale_factor=dpr,offline=True)
            page.set_content(html)
            page.evaluate("""()=>{for (const l of document.querySelectorAll("div")){
              while(l.scrollWidth>l.clientWidth && l.lastChild){
                  let c=l.lastChild;
                  if(c.textContent.length<2)c.remove();else c.textContent=c.textContent.slice(0,-1);
              }}}""")
            page.evaluate("document.fonts.ready")
            page.screenshot(path=BASE/f"{mode}.png")
            page.close()
        browser.close()
