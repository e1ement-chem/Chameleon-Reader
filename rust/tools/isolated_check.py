"""Verify the Rust editor in an isolated desktop. No global input, no desktop switching."""

import json
import os
import shutil
import subprocess
import sys
import time
import uuid
from pathlib import Path

import win32con
import win32event
import win32process
import win32service

PROJECT = Path(__file__).resolve().parents[1]


def run(diagnostics=False, gallery=False):
    name = "AnytextPreview" + uuid.uuid4().hex
    desktop = win32service.CreateDesktop(name, 0, win32con.GENERIC_ALL, None)
    startup = win32process.STARTUPINFO()
    startup.lpDesktop = "WinSta0\\" + name
    exe = PROJECT / "target" / "release" / "examples" / "preview.exe"
    profile = (
        PROJECT
        / "target"
        / (("diagnostics-check" if diagnostics else "editor-check") + uuid.uuid4().hex)
    )
    profile.mkdir(parents=True, exist_ok=True)
    idle = "--idle" in sys.argv
    if idle:
        exe = Path(shutil.copy2(exe, profile / "preview_idle.exe"))
    config = profile / "Chameleon"
    config.mkdir()
    # Unique synthetic chords only, never press a real system-wide key.
    (config / "profile.json").write_text(
        json.dumps(
            {
                "shortcuts": [f"Ctrl+Alt+Shift+F{i + 13}" for i in range(12)] + ["",""]
                if not diagnostics and not idle
                else [""] * 14
            }
        ),
        encoding="utf8",
    )
    if diagnostics:
        from PIL import Image, ImageFilter

        with Image.open(PROJECT / "assets/example.png") as src:
            img = src.convert("RGB")
        rect = (0, 44, img.width, 76)
        img.paste(img.crop(rect).filter(ImageFilter.GaussianBlur(0.58)), rect)
        img.save(PROJECT / "target/diagnostic-sample.png")
    action = "--gallery" if gallery else "--diagnostics" if diagnostics else "--exercise"
    if "--welcome" in sys.argv:
        action = "--welcome"
    if "--row-tools" in sys.argv:
        action = "--row-tools"
    if "--plain" in sys.argv:
        action = "--plain"
    if "--free-preview" in sys.argv:
        action = "--free-preview"
    if "--regions-preview" in sys.argv:
        action = "--regions-preview"
    if idle:
        action = "--idle"
    cmd = subprocess.list2cmdline([str(exe), action]+[k for k in ("--hub","--scene-preview")if k in sys.argv])
    env = {**os.environ, "LOCALAPPDATA": str(profile)}
    if idle:
        env["CHAMELEON_IDLE_TEST"] = str(profile)
    try:
        process, thread, _, _ = win32process.CreateProcess(
            None,
            cmd,
            None,
            None,
            False,
            win32con.CREATE_NO_WINDOW,
            env,
            str(PROJECT),
            startup,
        )
        try:
            if idle:
                check_idle(process, profile)
            if win32event.WaitForSingleObject(process, 540000 if gallery else 90000) != 0:
                win32process.TerminateProcess(process, 123)
                raise TimeoutError("The isolated editor did not finish")
            status = win32process.GetExitCodeProcess(process)
            if diagnostics and status == 0:
                check_diagnostics(profile / "Chameleon/logs")
            return status
        finally:
            thread.Close()
            process.Close()
    finally:
        desktop.CloseDesktop()


def check_idle(process, profile):
    started = time.monotonic()
    ready = None
    metrics = []
    peak=0.0
    second_peak=0.0
    while win32event.WaitForSingleObject(process, 75) != 0:
        if time.monotonic() - started > 285:
            win32process.TerminateProcess(process, 124)
            raise TimeoutError("Recognition idle test stalled")
        m=win32process.GetProcessMemoryInfo(process)
        private=m.get("PrivateUsage",m["PagefileUsage"])/1048576
        if not (profile / "ready").exists():
            peak=max(peak,private)
            continue
        if ready is None:
            ready = time.monotonic()
        phase = "ready"
        if (profile / "reloaded.json").exists():
            phase = "reloaded"
        elif (profile / "reused").exists():
            phase = "reused"
        if phase=="reused":second_peak=max(second_peak,private)
        now = time.monotonic() - ready
        metrics.append(
            dict(
                seconds=round(now, 2),
                phase=phase,
                working_mib=round(m["WorkingSetSize"] / 1048576, 2),
                private_mib=round(m.get("PrivateUsage", m["PagefileUsage"]) / 1048576, 2),
            )
        )
    if win32process.GetExitCodeProcess(process) != 0:
        raise RuntimeError("Check target/editor-check.log")
    result = json.loads((profile / "reloaded.json").read_text("utf8"))
    limit = int((profile / "ready").read_text())
    from statistics import median

    before = round(peak,2)
    idle = median(x["private_mib"] for x in metrics if limit + 2 < x["seconds"] < limit + 6)
    cached = median(x["private_mib"] for x in metrics if x["phase"] == "reused" and x["seconds"] < limit+11.5)
    after = median(x["private_mib"] for x in metrics if x["phase"] == "reloaded")
    result.update(
        ok=idle < before and after < second_peak and result["reused_rows_after_idle"]==5,
        new_frame_peak_mib=round(second_peak,2),
        seconds=limit,
        private_mb_before=before,
        after_idle=idle,
        after_cache_hit=cached,
        after_new_frame=after,
        isolated_desktop=True,
    )
    print(result)
    result["samples"] = metrics
    (PROJECT / "reports/ocr-idle.json").write_text(json.dumps(result, indent=2), "utf8")
    assert result["ok"], "idle memory did not decrease"


def check_diagnostics(folder):
    import io
    import zipfile

    from PIL import Image, ImageChops

    log = (folder / "matches.jsonl").read_text("utf8")
    records = [json.loads(line) for line in log.splitlines()]
    assert len(records) == 2 and all(r["low_count"] == 1 and r["lowest_row"] == 2 for r in records)
    assert "本周" not in log and "text" not in records[-1]["lines"][1]
    assert len(list(folder.glob("*.zip"))) == 3
    with Image.open(PROJECT / "target/diagnostic-sample.png") as original:
        for scope in ("auto", "row", "selection"):
            (archive,) = folder.glob("Chameleon-" + scope + "-*.zip")
            with zipfile.ZipFile(archive) as z:
                assert z.testzip() is None
                expected={"report.json","summary.txt","source.png","proof.png","diff.png"}
                if scope=="selection":
                    expected.update({"refill.png","refill-diff.png"})
                    for name in ("refill.png","refill-diff.png"):
                        assert Image.open(io.BytesIO(z.read(name))).size==original.size
                assert len(z.namelist())==len(expected) and set(z.namelist())==expected
                body = z.read("report.json")
                report = json.loads(body)
                assert report["id"] == records[-1]["id"]
                assert b"TEST-TXT" not in body + z.read("summary.txt")
                if scope == "row":
                    assert "今天上午" not in body.decode() and len(report["lines"]) == 1
                rgb = Image.open(io.BytesIO(z.read("source.png"))).convert("RGB")
                x, y = report["origin_in_selection"]
                ref = original.crop((x, y, x + rgb.width, y + rgb.height))
                assert ImageChops.difference(ref, rgb).getbbox() is None
                print(scope, rgb.size, report["different_pixels"], archive)


def free_window(exe):
    """Exercise the shipped window on a private desktop, including its real shell flags."""
    import ctypes as ct
    import hashlib
    import tempfile
    from concurrent.futures import ThreadPoolExecutor

    import win32con as c
    import win32gui as gui

    def exercise(name, directory, hover, taskbar):
        settings = Path(directory) / "Chameleon"
        settings.mkdir()
        config = dict(hover_only=hover, shortcuts=["Shift+Alt+F18"] + [""]*9 +
                      ["Shift+Alt+F19", "Shift+Alt+F20", "", ""])
        if taskbar:
            config["show_taskbar"] = True
        if not hover:
            config["free"] = dict(toolbar_bottom=True, auto_hide_tools=False)  # 7.2 defaults
        (settings / "profile.json").write_text(json.dumps(config), "utf8")
        startup = win32process.STARTUPINFO()
        startup.lpDesktop = "WinSta0\\" + name
        process, thread, pid, _ = win32process.CreateProcess(
            str(exe), subprocess.list2cmdline([str(exe)]), None, None, False,
            c.CREATE_NO_WINDOW, dict(os.environ, LOCALAPPDATA=directory,
            APPDATA=directory), directory, startup,
        )
        thread.Close()

        def wait(what, condition, seconds=6):
            until = time.perf_counter() + seconds
            while time.perf_counter() < until:
                if win32event.WaitForSingleObject(process, 0) == 0:
                    raise RuntimeError(f"editor exited during {what}")
                value = condition()
                if value:
                    return value
                time.sleep(0.008)
            raise TimeoutError(what)

        def window(caption):
            h = gui.FindWindow(None, caption)
            if h and win32process.GetWindowThreadProcessId(h)[1] == pid:
                return h

        def post(h, message, w, l=0):
            assert win32process.GetWindowThreadProcessId(h)[1] == pid
            gui.PostMessage(h, message, w, l)

        def toggle():
            post(editor, c.WM_KEYDOWN, c.VK_F6, 0x400001)
            post(editor, c.WM_KEYUP, c.VK_F6, 0xc0400001)

        def opened():
            return gui.IsWindowVisible(editor) and not gui.IsIconic(editor)

        def check():
            # The old reader occasionally looked like a frozen taskbar button.
            # Check the message pump separately from alpha and geometry.
            gui.SendMessageTimeout(editor, c.WM_NULL, 0, 0, c.SMTO_ABORTIFHUNG, 1500)
            flags = gui.GetWindowLong(editor, c.GWL_EXSTYLE)
            assert bool(flags & c.WS_EX_TOOLWINDOW) == (not taskbar), hex(flags)
            assert bool(flags & c.WS_EX_APPWINDOW) == taskbar, hex(flags)
            return flags

        def alpha():
            key, value, attr = ct.c_uint(), ct.c_ubyte(), ct.c_uint()
            ok = ct.windll.user32.GetLayeredWindowAttributes(
                ct.c_void_p(editor), ct.byref(key), ct.byref(value), ct.byref(attr))
            return value.value if ok else 255

        def bounds():
            return gui.GetWindowRect(editor)

        def height():
            _, y, _, end = bounds()
            return end - y

        def rail():
            h = window("变色龙 · 自由窗工具栏")
            if h and gui.IsWindowVisible(h):
                assert gui.GetWindow(h, c.GW_OWNER) == editor
                assert gui.GetWindowLong(h, c.GWL_EXSTYLE) & c.WS_EX_NOACTIVATE
                return h

        def mouse(msg, x, y, held=0, target=None):
            target = target or editor
            packed = ((y & 65535) << 16) | (x & 65535)
            if msg in (c.WM_LBUTTONDOWN, c.WM_LBUTTONUP, c.WM_RBUTTONDOWN, c.WM_RBUTTONUP):
                # On an inactive desktop, TrackMouseEvent can synthesize a
                # leave immediately, so queue client coordinates with down/up.
                post(target, c.WM_MOUSEMOVE, held, packed)
            post(target, msg, held, packed)
            time.sleep(.045)

        def drag(x, y, dx, dy, target=None):
            mouse(c.WM_MOUSEMOVE, x-1, y, target=target)
            mouse(c.WM_LBUTTONDOWN, x, y, c.MK_LBUTTON, target)
            start = bounds()
            for step in (1, 2, 3, 4):
                left, top, _, _ = bounds()
                tx = start[0] + x + dx * step // 4 - left
                ty = start[1] + y + dy * step // 4 - top
                mouse(c.WM_MOUSEMOVE, tx, ty, c.MK_LBUTTON, target)
                assert opened() and alpha() > 1
                check()
            left, top, _, _ = bounds()
            x += dx + start[0] - left
            y += dy + start[1] - top
            mouse(c.WM_MOUSEMOVE, x-1, y, c.MK_LBUTTON, target)
            mouse(c.WM_LBUTTONUP, x, y, target=target)
            time.sleep(.09)

        def verify_drag():
            # Real HWND and client coordinates, delivered only to this process.
            before = bounds()
            l, t, r, b = before
            drag(r - l - 2, b - t - 2, 88, 48)
            target = (l, t, r + 88, b + 48)
            assert bounds() == target, ("resize", before, bounds(), target)
            scale = ct.windll.user32.GetDpiForWindow(ct.c_void_p(editor)) / 96
            drag(round(80 * scale), round(21 * scale), 23, -8, wait("chapter grip",rail))
            moved = tuple(v + d for v, d in zip(target, (23, -8, 23, -8)))
            assert max(abs(x - y) for x, y in zip(bounds(), moved)) <= 1, (
                "chapter drag",
                bounds(),
                moved,
            )
            moved = bounds()
            return dict(start=before, resized=target, moved=moved)

        def verify_toolbar():
            # Probe the *actual* hit areas. A pin click on a closed rail must
            # not change the profile, whereas the same click on an open one must.
            start = bounds()
            width = start[2] - start[0]
            scale = ct.windll.user32.GetDpiForWindow(ct.c_void_p(editor)) / 96

            def pin():
                try:
                    free = json.loads((settings / "profile.json").read_text("utf8")).get("free", {})
                    return bool(free.get("toolbar_pinned"))
                except (OSError, ValueError):
                    return None

            def tap(x, y, right=False):
                h = editor if right else wait("active toolbar",rail)
                d, u, flag = (
                    (c.WM_RBUTTONDOWN, c.WM_RBUTTONUP, c.MK_RBUTTON)
                    if right
                    else (c.WM_LBUTTONDOWN, c.WM_LBUTTONUP, c.MK_LBUTTON)
                )
                mouse(c.WM_MOUSEMOVE, x - 1, y, target=h)
                packed = (y << 16) | x
                post(h, c.WM_MOUSEMOVE, 0, packed)
                post(h, d, flag, packed)
                post(h, u, 0, packed)
                time.sleep(0.08)
                assert opened() and bounds() == start

            def edge():
                mouse(c.WM_MOUSEMOVE, width // 2, height() // 2)
                mouse(c.WM_MOUSEMOVE, width // 2, round(9 * scale))
                time.sleep(0.08)

            def button():
                tap(width - round(61 * scale), round(21 * scale))

            def attached():
                h = rail()
                if h:
                    x1, y1, x2, y2 = gui.GetWindowRect(h)
                    l, t, r, b = bounds()
                    return x1 == l and x2 == r and (y2 == t or y1 == b) and abs((y2-y1)-42*scale)<=1

            edge()
            assert pin() is False
            wait("toolbar outside body",attached)
            origin=gui.GetWindowRect(rail())
            point=((origin[0]+origin[2])//2,(origin[1]+origin[3])//2)
            assert gui.WindowFromPoint(point)==rail()
            previous=rail()
            tap(round(26*scale),round(18*scale))
            wait("manual collapse",lambda:not rail())
            assert pin() is False and gui.WindowFromPoint(point)!=previous
            tap(width//2,height()//2,True)
            wait("right click opens toolbar",attached)
            button()
            wait("pin on",lambda:pin() is True)
            time.sleep(2.20)
            assert attached()
            button()
            wait("unpin",lambda:pin() is False)
            # Layered-window repaints can generate identical WM_MOUSEMOVE
            # messages while the physical pointer stays still.
            parked=rail()
            pos=((round(21*scale)&65535)<<16) | (width-round(61*scale))
            for _ in range(23):
                if gui.IsWindowVisible(parked):
                    post(parked,c.WM_MOUSEMOVE,0,pos)
                time.sleep(.10)
            assert not rail() and bounds()==start
            edge()
            wait("top-band entry opens toolbar",attached)
            button()
            wait("pin for edge check",lambda:pin() is True)
            # Exercise the opposite edge without moving the actual pointer.
            from win32api import GetMonitorInfo,MonitorFromWindow
            work=GetMonitorInfo(MonitorFromWindow(editor,2))["Work"]
            gui.MoveWindow(editor,start[0],work[1],width,start[3]-start[1],True)
            wait("toolbar fits below reader at top edge",lambda:attached() and gui.GetWindowRect(rail())[1]==bounds()[3])
            gui.MoveWindow(editor,*start[:2],width,start[3]-start[1],True)
            wait("toolbar returns above reader",lambda:attached() and gui.GetWindowRect(rail())[3]==bounds()[1])
            button()
            wait("unpin toolbar",lambda:pin() is False)
            return dict(manual_collapse=True,right_click=True,pinned=True,idle=True,hover_reopen=True,
                        independent_hwnd=True,hidden_hit_transparent=True,body_stationary=True,
                        edge_fallback=True,open_rect=origin)

        def check_dismiss(kind):
            toggle()
            wait("enter for close test", lambda: opened() and height()<200*ct.windll.user32.GetDpiForWindow(ct.c_void_p(editor))/96 and alpha()==224)
            time.sleep(.12)
            if kind=="window":
                post(editor, c.WM_CLOSE, 0)
            elif kind=="escape":
                post(editor,c.WM_KEYDOWN,c.VK_ESCAPE,0x00010001)
                post(editor,c.WM_KEYUP,c.VK_ESCAPE,0xc0010001)
            else:
                scale = ct.windll.user32.GetDpiForWindow(ct.c_void_p(editor))/96
                l, _, r, _ = bounds()
                x, y = r-l-round(24*scale), round(21*scale)
                h=wait("toolbar for close",rail)
                mouse(c.WM_MOUSEMOVE,x-1,y,target=h)
                packed=(y<<16)|x
                post(h,c.WM_MOUSEMOVE,0,packed)
                post(h,c.WM_LBUTTONDOWN,c.MK_LBUTTON,packed)
                post(h,c.WM_LBUTTONUP,0,packed)
            wait("dismiss " + kind, lambda: not gui.IsWindowVisible(editor))
            for _ in range(24):
                time.sleep(.012)
                assert not gui.IsWindowVisible(editor) and not rail(), ("closing revealed a window",kind,bounds())
            check()
            post(host, c.WM_APP+301, 1, c.WM_LBUTTONUP)
            wait("return from tray", lambda: opened() and height()>=400)
            time.sleep(.16)
            assert not check() & (c.WS_EX_TOPMOST|c.WS_EX_LAYERED)

        cases = []
        drag_report = None
        toolbar_report = None
        closed = []
        try:
            editor = wait("editor", lambda: window("变色龙"), 20)
            host = wait("tray", lambda: window("变色龙 · 托盘"))
            wait("launch", opened)
            time.sleep(1.2)
            check()
            for case in ["normal", "maximized", "compact", "selector"]:
                if case == "maximized":
                    post(editor, c.WM_SYSCOMMAND, c.SC_MAXIMIZE)
                    wait("maximize", lambda: gui.GetWindowPlacement(editor)[1]==c.SW_SHOWMAXIMIZED)
                    time.sleep(.25)
                if case == "compact":
                    post(editor, c.WM_SYSCOMMAND, c.SC_RESTORE)
                    wait("restore", lambda: gui.GetWindowPlacement(editor)[1]!=c.SW_SHOWMAXIMIZED)
                    gui.MoveWindow(editor, 100, 120, 806, 479, True)
                    time.sleep(.5)
                before = bounds()
                h = height()
                start = time.perf_counter()
                toggle()
                wait("F6 entry", lambda: opened() and height() < h*.6 and 0 < alpha() < 255)
                ms = round((time.perf_counter() - start)*1000, 1)
                check()
                during = bounds()
                opacity = alpha()
                assert opacity==224, (case,opacity)
                if case=="normal" and not hover:
                    drag_report = verify_drag()
                    toolbar_report = verify_toolbar()
                if case=="normal" and hover:
                    wait("private standby expiry",lambda: alpha()==1)
                    check()
                    post(host, c.WM_APP+301, 1, c.WM_LBUTTONUP)
                elif case=="selector":
                    post(host, c.WM_HOTKEY, 0x4A70)
                    wait("selection started",lambda:not gui.IsWindowVisible(editor))
                    # Let the resize commands drain, before the selector's
                    # scheduled capture. The editor must stay hidden.
                    time.sleep(.017)
                    assert not gui.IsWindowVisible(editor)
                    post(host, c.WM_APP+301, 1, c.WM_LBUTTONUP)
                    wait("cancel selection",opened)
                else:
                    if case=="compact":
                        post(host,c.WM_HOTKEY,0x4A70+10)
                        wait("boss hide",lambda:not gui.IsWindowVisible(editor) and not rail())
                        post(host,c.WM_HOTKEY,0x4A70+10)
                        wait("boss restore",opened)
                        check()
                    toggle()
                wait("return from free mode",lambda:opened() and height()>=h*.9 and not rail())
                time.sleep(.22)
                assert not check() & (c.WS_EX_TOPMOST|c.WS_EX_LAYERED)
                restored = bounds()
                assert max(abs(a-b) for a,b in zip(before,restored)) <= 2, (before,restored)
                cases.append(dict(case=case,before=before,during=during,restored=restored,
                                  alpha=opacity,entry_ms=ms))
            if not hover:
                for method in ("button", "escape", "window"):
                    check_dismiss(method)
                    closed.append(method)
            post(host,c.WM_HOTKEY,0x4A70+11)
            assert win32event.WaitForSingleObject(process,7000)==0
            assert win32process.GetExitCodeProcess(process)==0
            return dict(hover=hover,show_taskbar=taskbar,cases=cases,drag=drag_report,toolbar=toolbar_report,closed=closed)
        finally:
            if win32event.WaitForSingleObject(process,0)!=0:
                win32process.TerminateProcess(process,123)
                win32event.WaitForSingleObject(process,3000)
            process.Close()

    report = dict(ok=False, isolated_desktop=True, global_input=False, runs=[])
    with exe.open("rb") as stream:
        report["exe_sha256"] = hashlib.file_digest(stream,"sha256").hexdigest()
    # Keep the thread attached to a single private desktop throughout.
    # Reopening the desktop between modes can reuse a handle still being
    # released by the previous Win32 thread.
    name = "FreeReaderTest" + uuid.uuid4().hex
    desktop=win32service.CreateDesktop(name,0,c.GENERIC_ALL,None)
    try:
        with ThreadPoolExecutor(1) as pool:
            pool.submit(desktop.SetThreadDesktop).result()
            for hover, taskbar in [(True,False),(False,False),(True,True)]:
                with tempfile.TemporaryDirectory(prefix="free-reader-") as directory:
                    run=pool.submit(exercise,name,directory,hover,taskbar).result()
                    print(hover, taskbar, [case["entry_ms"] for case in run["cases"]])
                    report["runs"].append(run)
    finally:
        for retry in range(30):
            try:
                desktop.CloseDesktop()
                break
            except win32service.error as exc:
                if exc.winerror != 170 or retry==29:
                    raise
                time.sleep(.08)
    report["ok"]=True
    (PROJECT/"reports/free-window.json").write_text(json.dumps(report,indent=2),"utf8")


if __name__ == "__main__":
    if "--free-window" in sys.argv:
        extra=sys.argv[sys.argv.index("--free-window")+1:]
        exe=Path(extra[0]) if extra else PROJECT/"target/release/chameleon.exe"
        free_window(exe.resolve(strict=True))
        sys.exit(0)
    sys.exit(run("--diagnostics" in sys.argv, "--gallery" in sys.argv))
