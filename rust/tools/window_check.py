"""Verify the real EXE without switching desks, touching the pointer or sending input globally."""

import json
import os
import subprocess
import sys
import tempfile
import time
import uuid
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import win32con as c
import win32event
import win32gui as gui
import win32process as proc
import win32service

PROJECT = Path(__file__).resolve().parents[1]


def wait_for(fn, label, timeout=6):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = fn()
        if value:
            return value
        time.sleep(0.04)
    raise TimeoutError(label)


def check(exe, desktop, name, profile):
    desktop.SetThreadDesktop()
    import ctypes
    ctypes.windll.user32.SetThreadDpiAwarenessContext(ctypes.c_void_p(-4))
    startup = proc.STARTUPINFO()
    startup.lpDesktop = "WinSta0\\" + name
    children = []
    config = Path(profile) / "Chameleon"
    config.mkdir()

    def launch(local=profile):
        process, thread, pid, _ = proc.CreateProcess(
            None,
            subprocess.list2cmdline([str(exe)]),
            None,
            None,
            False,
            c.CREATE_NO_WINDOW,
            dict(os.environ, LOCALAPPDATA=str(local)),
            str(local),
            startup,
        )
        thread.Close()
        children.append(process)
        return process, pid

    def window(title):
        h = gui.FindWindow(None, title)
        return h if h and proc.GetWindowThreadProcessId(h)[1] == pid else None

    def opened():
        return gui.IsWindowVisible(editor) and not gui.IsIconic(editor)

    def bounds():
        left, top, right, bottom = gui.GetWindowRect(editor)
        return right - left, bottom - top

    def local_key(key, scan):
        # Only enqueue messages for the process under test on this desktop.
        assert proc.GetWindowThreadProcessId(editor)[1] == pid
        gui.PostMessage(editor, c.WM_KEYDOWN, key, (scan << 16) | 1)
        gui.PostMessage(editor, c.WM_KEYUP, key, (scan << 16) | 0xC0000001)

    def caption_close():
        import ctypes
        dpi=ctypes.windll.user32.GetDpiForWindow(ctypes.c_void_p(editor))
        w=gui.GetClientRect(editor)[2]
        point=round(20*dpi/96)<<16 | (w-round(25*dpi/96))
        gui.PostMessage(editor,c.WM_MOUSEMOVE,0,point-1)
        time.sleep(.06)
        gui.PostMessage(editor,c.WM_MOUSEMOVE,0,point)
        gui.PostMessage(editor,c.WM_LBUTTONDOWN,c.MK_LBUTTON,point)
        gui.PostMessage(editor,c.WM_LBUTTONUP,0,point)
        time.sleep(.08)

    def free_toggle():
        local_key(c.VK_F6, 0x40)

    try:
        fresh = Path(profile) / "first-run"
        fresh.mkdir()
        settings = fresh / "Chameleon" / "profile.json"
        free_sizes = []
        for first in (True, False):
            assert settings.is_file() == (not first)
            if not first:
                cfg=json.loads(settings.read_text("utf8"))
                assert cfg["close_to_tray"]
                cfg["close_to_tray"]=False
                settings.write_text(json.dumps(cfg),"utf8")
            process, pid = launch(fresh)
            editor = wait_for(lambda: window("变色龙"), "home window", 15)
            host = wait_for(lambda: window("变色龙 · 托盘"), "controller")
            wait_for(opened, "home first paint")
            time.sleep(0.8)
            full = bounds()
            free_toggle()
            wait_for(lambda: opened() and bounds()[1] < full[1] * 0.6, "F6 on home")
            time.sleep(0.25)
            free_sizes.append(bounds())
            if first:
                local_key(c.VK_ESCAPE,0x01)
            else:
                gui.PostMessage(editor,c.WM_CLOSE,0,0)
            wait_for(lambda: not gui.IsWindowVisible(editor), "silent reader close")
            for _ in range(12):
                time.sleep(.05)
                assert gui.IsWindow(editor) and not gui.IsWindowVisible(editor)
            wait_for(settings.is_file, "settings saved")
            assert json.loads(settings.read_text(encoding="utf8"))["shortcuts"][13]=="Ctrl+O"
            gui.PostMessage(host,c.WM_APP+301,1,c.WM_LBUTTONUP)
            wait_for(lambda: opened() and bounds() == full, "tray return without taking another app’s keys")
            time.sleep(.5)
            caption_close()
            if first:
                wait_for(lambda:not gui.IsWindowVisible(editor),"caption close hides to tray")
                assert gui.IsWindow(editor) and win32event.WaitForSingleObject(process,200)!=0
                gui.PostMessage(host,c.WM_APP+301,1,c.WM_LBUTTONUP)
                wait_for(opened,"restore after caption close")
                gui.PostMessage(editor, c.WM_CLOSE, 0, 0)
            assert win32event.WaitForSingleObject(process, 7000) == 0
            assert proc.GetExitCodeProcess(process) == 0

        (config / "profile.json").write_text(
            json.dumps({"shortcuts": ["Ctrl+Alt+Shift+F24"] + [""] * 9 + ["Ctrl+Alt+Shift+F23","Ctrl+Alt+Shift+F22","","Ctrl+Alt+Shift+F21"]}), encoding="utf8"
        )
        process, pid = launch()
        editor = wait_for(lambda: window("变色龙"), "main window", 15)
        host = wait_for(lambda: window("变色龙 · 托盘"), "tray controller")

        wait_for(opened, "first paint")
        time.sleep(2)
        # winit keeps caption style bits for native layout and overrides
        # WM_NCCALCSIZE. Check the actual client boundary in window pixels.
        before=gui.GetWindowPlacement(editor)[1]
        if before==c.SW_SHOWMAXIMIZED:
            gui.PostMessage(editor,c.WM_SYSCOMMAND,c.SC_RESTORE,0)
            wait_for(lambda:gui.GetWindowPlacement(editor)[1]==c.SW_SHOWNORMAL,"restore for inset")
        outer=gui.GetWindowRect(editor)
        top=gui.ClientToScreen(editor,(0,0))[1]-outer[1]
        assert 0<=top<=1, ("unexpected caption inset",top)
        gui.PostMessage(editor,c.WM_SYSCOMMAND,c.SC_MAXIMIZE,0)
        wait_for(lambda:gui.GetWindowPlacement(editor)[1]==c.SW_SHOWMAXIMIZED,"maximize")
        if before!=c.SW_SHOWMAXIMIZED:
            gui.PostMessage(editor,c.WM_SYSCOMMAND,c.SC_RESTORE,0)
            wait_for(lambda:gui.GetWindowPlacement(editor)[1]==c.SW_SHOWNORMAL,"restore bounds")
        results = []
        for action in ("tray-send", "tray-post", "tray-double", "taskbar", "relaunch", "tray-keyboard"):
            gui.PostMessage(editor, c.WM_SYSCOMMAND, c.SC_MINIMIZE, 0)
            wait_for(lambda: not gui.IsWindowVisible(editor), "minimize before " + action)
            assert not gui.IsWindowVisible(editor)
            if action == "relaunch":
                child, _ = launch()
                assert win32event.WaitForSingleObject(child, 5000) == 0
                assert proc.GetExitCodeProcess(child) == 0
            elif action == "taskbar":
                gui.PostMessage(editor, c.WM_SYSCOMMAND, c.SC_RESTORE, 0)
            elif action == "tray-send":
                gui.SendMessageTimeout(host, c.WM_APP + 301, 1, c.WM_LBUTTONUP, c.SMTO_ABORTIFHUNG, 2000)
            else:
                code = {
                    "tray-post": c.WM_LBUTTONUP,
                    "tray-double": c.WM_LBUTTONDBLCLK,
                    "tray-keyboard": 0x401,
                }[action]
                gui.PostMessage(host, c.WM_APP + 301, 1, code)
            wait_for(opened, action)
            time.sleep(0.25)
            assert window("变色龙") == editor and opened()
            results.append(action)
        # An emergency gesture must not expose a manually minimized workbench.
        gui.PostMessage(editor,c.WM_SYSCOMMAND,c.SC_MINIMIZE,0)
        wait_for(lambda:not gui.IsWindowVisible(editor),"initially minimized")
        for _ in range(2):
            gui.PostMessage(host,c.WM_HOTKEY,0x4A70+10,0)
            for _ in range(20):
                time.sleep(.016)
                assert not opened(),"hide toggled a previously minimized window into view"
        gui.PostMessage(host,c.WM_APP+301,1,c.WM_LBUTTONUP)
        wait_for(opened,"explicit launcher return after minimization")
        # Abort the pending region selection via the tray during the hide delay.
        gui.PostMessage(host, c.WM_HOTKEY, 0x4A70, 0)
        wait_for(lambda: not gui.IsWindowVisible(editor), "selector start")
        gui.PostMessage(host, c.WM_APP + 301, 1, c.WM_LBUTTONUP)
        wait_for(opened, "selection cancellation")
        time.sleep(0.4)
        assert not window("变色龙 · 框选文字") and opened()
        cycles = 24
        for cycle in range(cycles):
            gui.PostMessage(host,c.WM_HOTKEY,0x4A70+10,0)
            wait_for(lambda:not gui.IsWindowVisible(editor),f"boss hide {cycle}")
            gui.PostMessage(host,c.WM_HOTKEY,0x4A70+10,0)
            wait_for(opened,f"boss return {cycle}")
        gui.PostMessage(host,c.WM_HOTKEY,0x4A70+10,0)
        wait_for(lambda:not gui.IsWindowVisible(editor),"boss hide before taskbar recovery")
        assert not gui.IsWindowVisible(editor)
        gui.PostMessage(host,c.WM_HOTKEY,0x4A70+13,0)
        wait_for(opened,"explicit Home shortcut after boss")
        time.sleep(.3)
        full=bounds()
        free_toggle()
        wait_for(lambda:opened() and bounds()[1]<full[1]*.6, "open free window")
        time.sleep(.4)
        small=bounds()
        for _ in range(2):
            gui.PostMessage(host,c.WM_HOTKEY,0x4A70+10,0)
            wait_for(lambda:not gui.IsWindowVisible(editor),"free boss hide")
            time.sleep(.15)
            assert not opened()
            gui.PostMessage(host,c.WM_HOTKEY,0x4A70+10,0)
            wait_for(opened,"free boss return")
            time.sleep(.2)
            assert bounds()==small, (bounds(),small)
        gui.PostMessage(host,c.WM_HOTKEY,0x4A70+10,0)
        wait_for(lambda:not gui.IsWindowVisible(editor),"boss from free")
        gui.PostMessage(host,c.WM_HOTKEY,0x4A70+13,0)
        wait_for(lambda: opened() and bounds()[1]>=full[1]*.9, "Home shortcut returns from hidden free window")
        assert gui.GetWindowLong(editor,c.GWL_EXSTYLE) & (c.WS_EX_LAYERED|c.WS_EX_TOPMOST)==0
        gui.PostMessage(host,c.WM_HOTKEY,0x4A70+11,0)
        assert win32event.WaitForSingleObject(process, 7000) == 0
        assert proc.GetExitCodeProcess(process) == 0
        # Reopening the real EXE must be sufficient even with no visible
        # launcher, all global hotkeys disabled and no usable taskbar button.
        (config / "profile.json").write_text(json.dumps(dict(
            show_tray=False,show_taskbar=False,shortcuts=[""]*14)),encoding="utf8")
        process,pid=launch()
        editor=wait_for(lambda:window("变色龙"),"both icons disabled",15)
        wait_for(opened,"reopened with both icons disabled")
        time.sleep(.4)
        exstyle=gui.GetWindowLong(editor,c.GWL_EXSTYLE)
        assert exstyle & c.WS_EX_TOOLWINDOW and not exstyle & c.WS_EX_APPWINDOW
        gui.PostMessage(editor,c.WM_SYSCOMMAND,c.SC_MINIMIZE,0)
        wait_for(lambda:not gui.IsWindowVisible(editor),"hidden shortcuts disabled")
        again,_=launch()
        assert win32event.WaitForSingleObject(again,5000)==0 and proc.GetExitCodeProcess(again)==0
        wait_for(opened,"relaunch after disabling both icons")
        assert window("变色龙")==editor
        gui.PostMessage(editor,c.WM_CLOSE,0,0)
        assert win32event.WaitForSingleObject(process,7000)==0 and proc.GetExitCodeProcess(process)==0
        return {
            "immediate_home": True,
            "caption_close":["tray", "exit"],
            "free_close_to_background": ["Escape", "WM_CLOSE"],
            "first_launch_free_sizes":free_sizes,
            "home_key":"Ctrl+O",
            "both_icons_disabled_relaunch": True,
            "hidden_not_iconic":True,
            "home_shortcut_from_boss_and_free":True,
            "exe": exe.name,
            "isolated_desktop": True,
            "same_editor_restored": results,
            "frameless":True,
            "top_inset_pixels":top,
            "maximize_restored":True,
            "selection_cancelled": True,
            "boss_hide_and_return":True,
            "main_boss_roundtrips":cycles,
            "boss_preserved_prior_minimization":True,
            "free_boss_roundtrips":2,
            "free_restored_size":small,
            "shortcut_exit":True,
            "clean_exit": True,
        }
    finally:
        for child in children:
            if win32event.WaitForSingleObject(child, 0) != 0:
                proc.TerminateProcess(child, 123)
                win32event.WaitForSingleObject(child, 3000)
            child.Close()


def run(exe):
    name = "AnytextWindowTest" + uuid.uuid4().hex
    desktop = win32service.CreateDesktop(name, 0, c.GENERIC_ALL, None)
    try:
        with (
            tempfile.TemporaryDirectory(prefix="Anytext-check-") as profile,
            ThreadPoolExecutor(1) as pool,
        ):
            result = pool.submit(check, exe, desktop, name, profile).result()
            data = json.dumps(result, indent=2)
            print(data)
            (PROJECT / "reports/window-check.json").write_text(data, encoding="utf-8")
    finally:
        desktop.CloseDesktop()


if __name__ == "__main__":
    run(Path(sys.argv[1]).resolve(strict=True))
