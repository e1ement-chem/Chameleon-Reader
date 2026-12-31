"""Check manual reattachment or automatic following on a local Edge page.

Use Python 3.11+ with pywin32. All windows run on a private, inactive Win32
desktop. No browser automation server, global input or desktop screenshot.
The Rust test supplies the foreground precondition for this dedicated host.
"""

import argparse
import json
import os
import subprocess
from pathlib import Path

import reattach_check as attach
import scene_check as private
import win32api
import win32con as c
import win32event as ev
import win32gui as gui
import win32job
import win32process as proc
import win32service as desks

ROOT = Path(__file__).resolve().parents[1]
TEST = "desktop::reader_window::edge_follow::isolated_edge_reattach"
AUTO_TEST = "desktop::reader_window::edge_follow::isolated_edge_autofollow"
GLIDE_FRAMES = 12
# Scrolling happens inside a fixed DOM pane. Edge's HWND stays still throughout.
AUTO_STEPS = [
    ("initial", 0, 0),
    ("vertical", 0, 64),
    ("up", 0, 19),
    ("horizontal", 96, 19),
    ("diagonal", 12, 99),
    ("top_clip", 12, 218),
    ("top_left_clip", 208, 187),
    ("left_clip", 241, 111),
    ("full", 31, 58),
    ("offscreen", 31, 412),
    ("return", 20, 88),
    ("origin", 0, 0),
]
STEPS = [0, 45, 116, 180, 245, 600, 400, 213, 117, 0, 112, 64, 128, 76, 55, 10, 20, 140, 0]
EDIT_CASES = {
    10: "date_edit",
    11: "insert_in_second_line",
    12: "delete_in_second_line",
    13: "nudge_component",
    14: "change_text_and_paper_colours",
    15: "add_word_and_shift_component",
    16: "restore_initial_version",
}


def page(token):
    return f"""<!DOCTYPE html><html lang="zh-CN"><meta charset="UTF-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none';style-src 'unsafe-inline';script-src 'unsafe-inline'">
<title>{token} waiting</title>
<style>
html,body{{margin:0;overflow-anchor:none;background:#e4edf1}}
main{{padding:160px 0 1550px 130px;width:700px}}
article{{width:500px;background:#fff;border-top:8px solid #fa00ca;border-bottom:8px solid #00da7e;
padding:12px 0 12px 20px;color:#1f232a;font:17px/32px "Microsoft YaHei"}}
span{{font:bold 17px/32px Arial}}
</style><main><article>
请检查本周的项目安排和更新记录。<br><label id="activity">当前</label> <span>Release</span> 已发布，预计周五归档。<br>
文件请放入 <span>Folder 24</span>，待项目小组确认。<br>
<label id="note" style="display:inline-block">周末天气预报已更新，建议提前查看。</label><br>
接下来请完成调研问卷。 <span id="date">2026-11-17</span>
</article></main>
<script>
const seq={json.dumps(STEPS)};
const article=document.querySelector("article");
const version=article.innerHTML;
function advance(i){{
 article.innerHTML=version;
 article.style.color=(i===14||i===15)?"#303942":"";
 article.style.background=(i===14||i===15)?"#eef4f7":"";
 if(i>=10 && i<=15)document.getElementById("date").textContent="2026-12-01";
 if(i===11 || i===15)document.getElementById("activity").textContent="当前版本";
 if(i===13 || i===14)document.getElementById("note").style.transform="translate(2px,2px)";
 if(i===17)article.innerHTML="海边的云像展开的画卷。<br>雨后的清晨，海面上泛着淡淡的雾。<br>几艘小船顺着潮水回到港湾。<br>远处的汽笛声渐渐清晰。<br>树梢上的小鸟也醒了。";
 scrollTo(0,seq[i]);
 setTimeout(()=>{{
   const r=document.querySelector("article").getBoundingClientRect();
   document.title="{token} "+[i,scrollY,r.x,r.y,r.width,r.height,innerWidth,innerHeight,devicePixelRatio].join(",");
   if(i+1<seq.length)setTimeout(()=>advance(i+1),i===0?2400:1100);
 }},200);
}}
setTimeout(()=>advance(0),800);
</script></html>"""


def auto_page(token):
    return f"""<!doctype html><html lang="zh-CN"><meta charset="UTF-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none';style-src 'unsafe-inline';script-src 'unsafe-inline'">
<title>{token} waiting</title>
<style>
body{{margin:0;background:#36434c;overflow:hidden}}
section{{margin:100px 125px;width:780px;height:480px;overflow:auto;background:#c2d0dc;overflow-anchor:none}}
main{{padding:160px 0 950px 150px;width:1600px}}
article{{background:#fff;width:490px;padding:14px 18px;color:#161c26;font:17px/32px "Microsoft YaHei"}}
strong{{font:bold 17px/32px Arial;color:#25504d}}
</style>
<section><main><article>
星期六的城市观鸟小组仍在河边集合。<br>
日期 <strong>2026-04-11</strong>，出发时间 08:30。<br>
集合点由东门改为旧码头，请提前五分钟到达。<br>
记得带上望远镜和一本空白手册。<br>
今天整理的照片已放入 <strong>Album 27</strong>，感谢大家！
</article></main></section>
<script>
const sequence={json.dumps(AUTO_STEPS)};
const panel=document.querySelector("section");
function move(i) {{
  const [kind,x,y]=sequence[i];
  const frames=kind==="diagonal"?{GLIDE_FRAMES}:1;
  const sx=panel.scrollLeft,sy=panel.scrollTop;
  function scroll(frame) {{
    panel.scrollTo(Math.round(sx+(x-sx)*frame/frames),Math.round(sy+(y-sy)*frame/frames));
    if(frame<frames) requestAnimationFrame(()=>scroll(frame+1));
    else publish(i,frame);
  }}
  scroll(1);
}}
function publish(i,frame) {{
  requestAnimationFrame(()=>requestAnimationFrame(()=>{{
    const a=document.querySelector("article").getBoundingClientRect();
    const p=panel.getBoundingClientRect();
    document.title="{token} "+[i,panel.scrollLeft,panel.scrollTop,a.x,a.y,a.width,a.height,
       p.x,p.y,panel.clientWidth,panel.clientHeight,innerWidth,innerHeight,devicePixelRatio,frame].join(",");
    if(i+1<sequence.length)setTimeout(()=>move(i+1),i===0?3200:2150);
  }}));
}}
setTimeout(()=>move(0),700);
</script></html>"""


def follow(name, root, exe, hwnd, pid):
    def measurement(i):
        check(hwnd, name, pid)
        title = gui.GetWindowText(hwnd)
        private.require(title.startswith(name + " "), "Wrong local page")
        fields = title.split(" ")[1]
        if fields == "waiting":
            return None
        values = list(map(int, fields.split(",")))
        index, dx, dy, x, y, w, h, px, py, pw, ph, vw, vh, scale, frames = values
        if index != i:
            return None
        private.require(scale == 1 and (dx, dy) == AUTO_STEPS[i][1:], "Wrong Edge offset")
        planned = GLIDE_FRAMES if AUTO_STEPS[i][0] == "diagonal" else 1
        private.require(frames == planned, "Incomplete Edge scroll")
        pane, (left, top) = view(hwnd, name, pid, (vw, vh))
        visible = None
        sx, sy = max(x, px), max(y, py)
        sw, sh = min(x + w, px + pw) - sx, min(y + h, py + ph) - sy
        if sw > 0 and sh > 0:
            visible = attach.rect(left + sx, top + sy, sw, sh)
        return attach.rect(left + x, top + y, w, h), visible, (pane, left, top, vw, vh)

    def sample(i):
        return private.wait_for(lambda: measurement(i), f"Edge scroll step {i}", 6)

    first, seen, viewport = sample(0)
    private.require(first == seen, "Initial article is clipped")
    # The automatic matcher uses the entire approved window client for its
    # search. The fixture renderer must supply that client, not only the DOM.
    hosts = [dict(hwnd=hwnd, client=hwnd, pid=pid, edge=True)]
    plan = dict(hosts=hosts, origin=first, steps=len(AUTO_STEPS))
    with attach.controller(name, root, exe, AUTO_TEST, plan) as step:
        for i, (case, dx, dy) in enumerate(AUTO_STEPS):
            area, visible, now = sample(i)
            private.require(
                now == viewport and (area["x"] + dx, area["y"] + dy) == (first["x"], first["y"]),
                "Browser window moved",
            )
            step(i, kind=case, expected=area, idle=visible)
    return dict(
        scroll_offsets=AUTO_STEPS,
        diagonal_scroll_frames=GLIDE_FRAMES,
        client_backend="Self-scrolling local Edge DOM in a stationary private host. "
        "Only the verified test client is sampled by the isolated fixture (GDI or PrintWindow).",
        latency_notes="Wait after the browser reports the new DOM rectangle. Detection starts before "
        "the notification. This is a correctness check, not a measurement of input latency.",
        layout_scope="Synthetic replacement colours over the real Edge text. No OCR, physical wheel "
        "input or live desktop capture. The detector receives no DOM coordinates after startup.",
    )


def check(hwnd, desktop, pid):
    private.ensure_private(desktop)
    thread, owner = proc.GetWindowThreadProcessId(hwnd)
    private.require(owner == pid and gui.IsWindowVisible(hwnd), "Private host changed")
    private.require(private.desktop_name(desks.GetThreadDesktop(thread)) == desktop, "Wrong desktop")


def host(desktop, pid):
    windows = []

    def visit(hwnd, _):
        if (
            proc.GetWindowThreadProcessId(hwnd)[1] == pid
            and gui.IsWindowVisible(hwnd)
            and gui.GetClassName(hwnd) == "Chrome_WidgetWin_1"
        ):
            check(hwnd, desktop, pid)
            if gui.GetWindowText(hwnd).startswith(desktop + " "):
                windows.append(hwnd)
        return True

    gui.EnumWindows(visit, None)
    return windows[0] if len(windows) == 1 else None


def view(host, desktop, pid, dimensions):
    matches = []

    def visit(hwnd, _):
        if (
            proc.GetWindowThreadProcessId(hwnd)[1] == pid
            and gui.IsWindowVisible(hwnd)
            and gui.GetClassName(hwnd) == "Chrome_RenderWidgetHostHWND"
        ):
            check(hwnd, desktop, pid)
            if gui.GetClientRect(hwnd)[2:] == dimensions:
                matches.append((hwnd, gui.ClientToScreen(hwnd, (0, 0))))
        return True

    gui.EnumChildWindows(host, visit, None)
    private.require(len(matches) == 1, "Missing unique private renderer")
    return matches[0]


def measure(hwnd, name, pid, index):
    check(hwnd, name, pid)
    title = gui.GetWindowText(hwnd)
    private.require(title.startswith(name + " "), "Test document changed")
    value = title.split(" ")[1]
    if value == "waiting":
        return None
    state = [float(v) for v in value.split(",")]
    private.require(
        len(state) == 9 and state[-1] == 1 and all(x.is_integer() for x in state),
        "Unexpected test scale",
    )
    if int(state[0]) != index:
        return None
    private.require(int(state[1]) == STEPS[index], "Wrong page offset")
    x, y, w, h, vw, vh = map(int, state[2:8])
    pane, (left, top) = view(hwnd, name, pid, (vw, vh))
    return dict(x=left + x, y=top + y, w=w, h=h), (pane, top, vh)


def edge_args(binary, root, software):
    return [
        str(binary),
        f"--user-data-dir={root / 'browser'}",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-sync",
        "--disable-background-networking",
        "--force-device-scale-factor=1",
        "--window-position=70,80",
        "--window-size=1060,820",
        "--disable-features=CalculateNativeWinOcclusion,msEdgeShoppingAssistant,msEdgeSidebarV2",
        "--disable-component-update",
        "--disable-default-apps",
        "--disable-extensions",
        "--disable-renderer-backgrounding",
        "--disable-background-timer-throttling",
        "--disable-backgrounding-occluded-windows",
        "--host-resolver-rules=MAP * ~NOTFOUND",
        *(["--disable-gpu"] if software else []),
        "--app=" + (root / "page.html").as_uri(),
    ]


def runner(name, root, binary, exe, software, automatic=False):
    private.ensure_private(name)
    (root / "page.html").write_text(auto_page(name) if automatic else page(name), encoding="utf8")
    env = attach.environment(root, name)
    job = win32job.CreateJobObject(None, name + "-owned")
    config = win32job.QueryInformationJobObject(job, win32job.JobObjectExtendedLimitInformation)
    config["BasicLimitInformation"]["LimitFlags"] |= win32job.JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
    win32job.SetInformationJobObject(job, win32job.JobObjectExtendedLimitInformation, config)
    startup = proc.STARTUPINFO()
    startup.lpDesktop = "WinSta0\\" + name
    browser, thread, pid, _ = proc.CreateProcess(
        str(binary),
        subprocess.list2cmdline(edge_args(binary, root, software)),
        None,
        None,
        False,
        c.CREATE_NO_WINDOW | c.CREATE_SUSPENDED,
        env,
        str(root),
        startup,
    )
    hwnd = None
    try:
        try:
            win32job.AssignProcessToJobObject(job, browser)
        except Exception:
            proc.TerminateProcess(browser, 125)
            raise
        proc.ResumeThread(thread)
        hwnd = private.wait_for(lambda: host(name, pid), "Private Edge test window", 20)
        if automatic:
            return follow(name, root, exe, hwnd, pid)
        first, viewport = private.wait_for(lambda: measure(hwnd, name, pid, 0), "First local frame")
        pane, y, height = viewport
        hosts = [dict(hwnd=hwnd, client=pane, pid=pid, edge=True)]
        previous = first
        complete = partial = gone = unrelated = 0
        with attach.controller(
            name, root, exe, TEST, dict(hosts=hosts, origin=first, steps=len(STEPS))
        ) as step:
            for i in range(len(STEPS)):
                area, now = private.wait_for(lambda: measure(hwnd, name, pid, i), "DOM state", 5)
                private.require(viewport == now, "Browser window moved")
                top = area["y"]
                bottom = top + area["h"]
                if y <= top and bottom <= y + height:
                    if i == 17:
                        step(i, kind="unrelated", case="new_article_same_borders", idle=previous)
                        unrelated += 1
                        continue
                    step(
                        i,
                        kind="changed" if i in EDIT_CASES else "match",
                        case=EDIT_CASES.get(i),
                        expected=area,
                        idle=previous,
                    )
                    complete += 1
                    previous = area
                elif bottom <= y or top >= y + height:
                    step(i, kind="missing", idle=previous)
                    gone += 1
                else:
                    step(i, kind="partial", idle=previous)
                    partial += 1
        private.require(complete >= 4 and gone >= 1 and partial >= 1, "Incomplete sample series")
        return dict(
            scroll_offsets=STEPS,
            complete=complete,
            partial=partial,
            offscreen=gone,
            unrelated=unrelated,
            client_backend="Only the tested Edge page is used. If client GDI is unavailable the private "
            "fixture obtains the synthetic page through PrintWindow on its verified, fully unobstructed "
            "ordinary client. The production reader does not send PrintWindow.",
        )
    finally:
        if hwnd and gui.IsWindow(hwnd) and proc.GetWindowThreadProcessId(hwnd)[1] == pid:
            gui.PostMessage(hwnd, c.WM_CLOSE, 0, 0)
            ev.WaitForSingleObject(browser, 2500)
        job.Close()
        ev.WaitForSingleObject(browser, 3000)
        thread.Close()
        browser.Close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--automatic", action="store_true", help="test automatic in-page scrolling")
    parser.add_argument(
        "--software", action="store_true", help="add --disable-gpu to the isolated browser"
    )
    args = parser.parse_args()
    binary = next(
        Path(os.environ[k]) / "Microsoft/Edge/Application/msedge.exe"
        for k in ("ProgramFiles(x86)", "ProgramFiles")
        if (Path(os.environ[k]) / "Microsoft/Edge/Application/msedge.exe").is_file()
    )
    version = win32api.GetFileVersionInfo(str(binary), "\\")
    high, low = version["FileVersionMS"], version["FileVersionLS"]

    def callback(name, folder, exe):
        return dict(
            **runner(name, folder, binary, exe, args.software, args.automatic),
            edge=f"{high >> 16}.{high & 65535}.{low >> 16}.{low & 65535}",
            software=args.software,
        )

    target = "edge-auto" if args.automatic else "reattach-edge"
    attach.launch(callback, target + ("-software" if args.software else "") + ".json")


if __name__ == "__main__":
    main()
