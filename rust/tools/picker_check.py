"""Check hide and restore with our own Win32 modal file dialogs.
Use only an isolated temporary desktop and an empty synthetic directory.
Never approve a picker, read its contents, inject input or take screenshots.
"""
from concurrent.futures import ThreadPoolExecutor
import argparse
import ctypes
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time
import uuid

import win32con as c
import win32event as evt
import win32gui as gui
import win32process as proc
import win32service as desks
from quick_flow import ROOT, use_desktop


def check(exe, name, root, protect):
    (root / "test-documents").mkdir()
    (root / "only-this-desktop.txt").write_text(name, encoding="utf-8")
    profile = root / "Chameleon"
    profile.mkdir()
    keys = [""] * 14
    keys[10], keys[11] = "Ctrl+Alt+Shift+F21", "Ctrl+Alt+Shift+F22"
    cfg = dict(shortcuts=keys, direct_after_selection=False, remember=False, protect_capture=protect)
    (profile / "profile.json").write_text(json.dumps(cfg), "utf8")
    startup = proc.STARTUPINFO()
    startup.lpDesktop = "WinSta0\\" + name
    env = dict(os.environ, LOCALAPPDATA=str(root), APPDATA=str(root), CHAMELEON_QUICK_TEST=name)
    process, thread, pid, _ = proc.CreateProcess(
        str(exe), subprocess.list2cmdline([str(exe)]), None, None, False,
        c.CREATE_NO_WINDOW, env, str(root), startup)
    thread.Close()

    def owned(h):
        return h and gui.IsWindow(h) and proc.GetWindowThreadProcessId(h)[1] == pid

    def locate(title):
        h = gui.FindWindow(None, title)
        return h if owned(h) else None

    def visible(h):
        return owned(h) and gui.IsWindowVisible(h) and not gui.IsIconic(h)

    def affinity(h):
        value=ctypes.c_uint32()
        assert owned(h)
        ok=ctypes.windll.user32.GetWindowDisplayAffinity(ctypes.c_void_p(h),ctypes.byref(value))
        return value.value if ok else None

    def wait(label, probe, seconds=15):
        start = time.monotonic()
        while time.monotonic() - start < seconds:
            if evt.WaitForSingleObject(process, 0) == 0:
                raise RuntimeError("probe exited during " + label)
            value = probe()
            if value:
                return value
            time.sleep(.01)
        raise TimeoutError(label)

    results = []
    try:
        main = wait("main", lambda: locate("Chameleon · Quick probe"), 25)
        tray = wait("hotkey", lambda: locate("变色龙 · 托盘"))
        wait("first visible frame", lambda: visible(main))
        for i, kind in enumerate(["single", "multiple", "export"]):
            assert owned(main) and owned(tray)
            (root / ("request-" + str(i))).write_text("test", encoding="utf8")
            gui.PostMessage(main, c.WM_PAINT, 0, 0)
            popup = wait(kind, lambda: locate("Chameleon private picker " + str(i)), 25)
            wait("modal opened", lambda: visible(popup))
            parent = gui.GetWindow(popup, c.GW_OWNER)
            assert parent == main and owned(parent)
            print(kind, "owner confirmed", flush=True)
            time.sleep(.15)
            mode=17 if protect else 0
            wait("picker and editor affinity",lambda: affinity(popup)==affinity(main)==mode,3)
            if not protect:
                time.sleep(.15)
                assert affinity(popup)==affinity(main)==0
            print("affinity", mode, "main", affinity(main), flush=True)
            now = time.monotonic()
            gui.PostMessage(tray, c.WM_HOTKEY, 0x4a70 + 10, 0)
            wait("main concealed", lambda: not gui.IsWindowVisible(main), 3)
            wait("picker concealed", lambda: not visible(popup), 3)
            latency = int((time.monotonic() - now) * 1000)
            time.sleep(.35)
            assert not visible(popup) and not visible(main)
            # A hidden owned window may have its DWM state released.
            # Preserve the observed value, require retesting on restore.
            hidden_mode=affinity(popup)
            assert not gui.IsWindowVisible(popup)
            assert owned(tray)
            gui.PostMessage(tray, c.WM_HOTKEY, 0x4a70 + 10, 0)
            wait("editor restored", lambda: visible(main), 4)
            wait("picker restored", lambda: visible(popup), 4)
            wait("restored capture preference",lambda: affinity(popup)==mode,2)
            restored_mode=affinity(popup)
            assert restored_mode==mode and owned(popup) and gui.GetWindow(popup, c.GW_OWNER) == main
            gui.PostMessage(popup, c.WM_CLOSE, 0, 0)
            wait("closed", lambda: (root / ("closed-" + str(i))).is_file())
            assert visible(main) and not visible(popup)
            results.append(dict(kind=kind, enabled=protect, affinity=mode, hidden_affinity=hidden_mode,
                                elapsed_ms=latency, hidden=True, restored=True, restored_affinity=restored_mode))
            print(kind, "hidden and restored", latency, flush=True)
        assert owned(tray)
        gui.PostMessage(tray, c.WM_HOTKEY, 0x4a70 + 11, 0)
        assert evt.WaitForSingleObject(process, 12000) == 0 and proc.GetExitCodeProcess(process) == 0
        return results
    finally:
        if evt.WaitForSingleObject(process, 0) != 0:
            proc.TerminateProcess(process, 124)
            evt.WaitForSingleObject(process, 5000)
        process.Close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path)
    args = parser.parse_args()
    if args.exe is None:
        subprocess.run(["cargo", "build", "--offline", "--release", "--locked", "--example", "quick_flow"],
                       cwd=ROOT, check=True)
    exe = (args.exe or ROOT / "target/release/examples/quick_flow.exe").resolve(strict=True)
    name = "ChameleonQuickTest" + uuid.uuid4().hex
    desktop = desks.CreateDesktop(name, 0, c.GENERIC_ALL, None)
    try:
        rows=[]
        with ThreadPoolExecutor(1) as pool:
            pool.submit(use_desktop, desktop, name).result()
            for flag in [True,False]:
                with tempfile.TemporaryDirectory(dir=ROOT/"target", prefix="pick-") as temp:
                    rows.extend(pool.submit(check,exe,name,Path(temp),flag).result())
    finally:
        for attempt in range(30):
            try:
                desktop.CloseDesktop()
                break
            except desks.error as err:
                if err.winerror != 170 or attempt == 29:
                    raise
                time.sleep(.08)
    info = dict(ok=True, private_desktop=True, screenshots=False, user_input=False, files_accepted=0,
                sha256=hashlib.sha256(exe.read_bytes()).hexdigest(), tests=rows)
    (ROOT / "reports/picker-check.json").write_text(json.dumps(info, indent=2), "utf8")


if __name__ == "__main__":
    main()
