"""Controlled Han-capable Latin spans that previously changed the Chinese text."""
from pathlib import Path
from playwright.sync_api import sync_playwright

HTML="""<!doctype html><html lang=zh-CN><meta charset=utf-8><style>
body{background:#fafbfc;color:#232e3c;margin:0;padding:10px 22px;font:16px/41px "Microsoft YaHei"}
div{height:41px;white-space:nowrap} .title{font-size:23px;font-weight:bold}
u{font-size:14px;text-decoration:none} i{font-size:19px;font-style:normal}
small{font-size:13px} em{font-weight:bold;font-style:normal;font-size:20px}
</style>
<div class=title>工作安排 Office</div>
<div>请核对项目文档，确认后提交最终版本。</div>
<div>工程师需更新 <b>Web</b> 管理端和 <u>App</u> 模块。</div>
<div>支持 <em>PDF</em> 导出和 <i>HTML</i> 预览，含首页目录。</div>
<div>演示视频已上传，未观看的同事请尽早查看。</div>
<div>新版 <b>API</b> 接口已经开放，详见技术文档。</div>
<div>测试数据分为<b>两</b>种，线上线下各一份。</div>
<div>后续工作请参考 <small>Design</small> 文档更新。</div>
<div>状态正常，所有资料提交完毕。</div>
<div><small>创建于 2026 年，请妥善保存。</small></div>"""
if __name__=="__main__":
    dest=Path(__file__).parent
    with sync_playwright() as pw:
        engine=pw.chromium.launch(channel="msedge",headless=True)
        for scale in [1,1.25]:
            pg=engine.new_page(viewport={"width":540,"height":430},device_scale_factor=scale,offline=True)
            pg.set_content(HTML)
            pg.evaluate("document.fonts.ready")
            pg.screenshot(path=dest/f"han-{int(scale*100)}.png")
            pg.close()
        engine.close()
