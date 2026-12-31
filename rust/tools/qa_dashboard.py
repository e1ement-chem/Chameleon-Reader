"""Generate a self-contained acceptance summary from synthetic Windows checks."""
import argparse
import base64
import json
import re
from html import escape
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DIR = ROOT / "reports"


def load(key):
    return json.loads((DIR / (key + ".json")).read_text(encoding="utf-8"))


def summarize(test_log):
    suites = re.findall(r"test result: ok\. (\d+) passed; 0 failed; (\d+) ignored", test_log)
    assert len(suites) >= 10 and "test result: FAILED" not in test_log
    sn=load("sonovel-check")
    assert all(sn[k] for k in ("ok","review_before_merge","manual_repair","blank_merge","custom_directory","restart_pending","previous_reading_intact","direct_download"))
    bench=load("pipeline10")["current"]
    assert bench["chapters_verified"]==1500 and bench["worker_sha256"]==sn["worker_sha256"]
    auto=load("native-flow")
    assert auto["ok"] and all(s["extra_scans"]==0 and s["same_reader_handles"] for s in auto["runs"])
    attach=load("reattach-check")
    assert attach["ok"] and attach["isolated_desktop"]
    free=load("free-window")
    assert free["ok"]
    return {
        "tests":sum(int(x[0]) for x in suites),
        "skipped":sum(int(x[1]) for x in suites),
        "run":bench,
        "switches":sum(r["switches"] for r in auto["runs"]),
        "relocations":attach["matched"],
        "updated":attach["changed_layouts"],
        "flow":sn
    }


def result(d):
    def figure(name,alt):
        b64=base64.b64encode((DIR/(name+".png")).read_bytes()).decode("ascii")
        return f'<img src="data:image/png;base64,{b64}" alt="{escape(alt)}">'
    bench=d["run"]
    return f"""<!doctype html><html lang="zh-CN"><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>变色龙 1.0 · Windows 验收记录</title>
<style>
*{{box-sizing:border-box}}body{{color:#232a38;background:#f6f7fa;font:16px/1.8 system-ui,'Microsoft YaHei',sans-serif;margin:0}}
main{{margin:0 auto;max-width:880px;padding:38px clamp(14px,4vw,48px) 64px;background:white}}
h1,h2{{line-height:1.35;letter-spacing:-.02em}}h2{{font-size:21px;margin:34px 0 10px}}p{{margin:9px 0 14px}}img{{display:block;max-width:100%;height:auto;border-radius:9px;margin:18px auto;background:white;box-shadow:0 0 0 1px #dfe4ef}}
small{{color:#526278}}b{{color:#1d53c4}}table{{width:100%;border-collapse:collapse;text-align:right}}td:first-child,th:first-child{{text-align:left}}td,th{{border-bottom:1px solid #dfe3e9;padding:9px 4px}}code{{overflow-wrap:anywhere}}@media(max-width:480px){{body{{font-size:14px}}h1{{font-size:25px}}table{{font-size:12px}}}}
</style><main>
<small>变色龙 1.0.1　 /　 Windows x64</small><h1>阅读与下载验收记录</h1>
<h2>工作台和重吸附</h2>
<p>使用隔离 Windows 桌面及合成选区，分别启用和隐藏任务栏按钮。{d["switches"]} 次焦点变化，原阅读层与输入区域保持有效，没有额外触发 OCR。工作台调用重吸附时使用原选区，恢复最小化宿主后重新定位并显示正文。测试覆盖 {d["relocations"]} 次定位和 {d["updated"]} 次变更后重新排版。遮挡或位置不确定时保留待定位状态。</p>
{figure("reader-light","工作台")}
<p>阅读中按 Ctrl + ↑ 向下翻页，Ctrl + ↓ 向上翻页。正常阅读时隐藏手动重吸附命令。用户在工作台编辑或主动重新框选后刷新当前阅读。</p>
<h2>下载与入架</h2>
<p>内置 So Novel 在本机模拟书源上下载 1,500 章共 {bench["mib"]:.2f} MiB 的自制样书，耗时 {bench["elapsed_ms"]/1000:.1f} 秒。逐字节核对全部章节、标题与顺序。模拟的普通章节延迟为 140 毫秒，上限 100 路，首章延迟 1.2 秒。外站的请求上限和响应时间会影响实际结果。</p>
<h2>最新章节与下载位置</h2>
<p>完整书名、最新章节、章节总数和大小分别核对。使用窄窗及长标题检查省略、悬停显示和下载按钮。选择新目录后重读保存的配置，确认新目录生效。</p>
{figure("so-results","搜索结果和下载位置")}
<h2>下载不完整时</h2>
<p>在合成页面模拟第 2 章缺失、空章、下载取消和拒绝访问。检查任务恢复、失败章节清单、手动选择替代正文与留空合并。未确认前没有不完整的书进入书架。</p>
{figure("so-review","待合并清单")}
<p>手动补入正确章节后，合并结果与完整测试书逐字节相同。跳过时，缺章保留原题，正文留空。两份同名不同内容的文件均保留，书架切换前的阅读位置不变。</p>
{figure("so-patch","替代版本的目录与章节预览")}
<h2>验证范围</h2>
<p>Rust 常规测试 <b>{d['tests']} 项通过</b>，0 项失败。另有 {d['skipped']} 项标记为按需执行。单独完成的界面、下载组件和性能测试不计入前述通过数。</p>
<small>所有整书下载均使用自制内容和隔离的本机回环服务。未测试对每一个第三方站点下载整本小说。</small>
</main></html>"""


def check(path):
    from playwright.sync_api import sync_playwright
    with sync_playwright() as p:
        browser=p.chromium.launch(channel="msedge", headless=True)
        page=browser.new_page()
        page.context.set_offline(True)
        page.goto(path.as_uri())
        for width in (320, 768, 1366):
            page.set_viewport_size({"width":width,"height":750})
            assert page.evaluate("document.documentElement.scrollWidth <= innerWidth && [...document.images].every(i=>i.naturalWidth>0)")
        browser.close()


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check",action="store_true")
    parser.add_argument("--test-log",type=Path,help="Refresh with a full Rust test run saved as UTF-16")
    options=parser.parse_args()
    if options.test_log:
        data=summarize(options.test_log.read_text(encoding="utf-16"))
        (DIR/"qa10.json").write_text(json.dumps(data,indent=2)+"\n",encoding="utf-8")
    target=DIR/"qa.html"
    target.write_text(result(load("qa10")),encoding="utf-8")
    if options.check:
        check(target)
    print(target)
