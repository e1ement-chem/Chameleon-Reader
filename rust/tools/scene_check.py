"""Check scene restoration against a controlled window on an inactive Win32 desktop.

Run with Python 3.11+, Pillow and pywin32. The optional argument is a built
Windows executable. The default is rust/target/release/chameleon.exe.
Only the private desktop receives window messages. No switching desktops,
global input, pointer changes, screenshot exports or persistent user profile.
"""

from __future__ import annotations

import argparse
import ctypes
import hashlib
import json
import math
import os
import shutil
import subprocess
import tempfile
import time
import uuid
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone
from pathlib import Path

import win32api
import win32con as c
import win32event
import win32gui as gui
import win32process as proc
import win32service as desks
from PIL import Image, ImageWin

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "assets/example.png"
REPORT = ROOT / "reports/scene-check.json"
HOTKEY_SCENE = 0x4A70 + 6
ORIGINAL = (640, 288)
AREA = (60, 40, 520, 192)
SCENE_NAME = "Synthetic scene"


def require(condition, explanation):
    if not condition:
        raise RuntimeError(explanation)


def desktop_name(handle):
    return desks.GetUserObjectInformation(handle, desks.UOI_NAME)


def ensure_private(name):
    current = desks.GetThreadDesktop(win32api.GetCurrentThreadId())
    require(desktop_name(current) == name, "Controller thread is not on the test desktop")
    active = desks.OpenInputDesktop(0, False, c.DESKTOP_READOBJECTS)
    try:
        require(desktop_name(active) != name, "Test desktop must be inactive")
    finally:
        active.CloseDesktop()


def pump():
    if gui.PumpWaitingMessages():
        raise RuntimeError("Test desktop received an unexpected WM_QUIT")
    time.sleep(0.016)


def wait_for(condition, label, timeout=12):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        pump()
        value = condition()
        if value:
            return value
    raise TimeoutError(label)


def projected(width, height):
    sx, sy = width / ORIGINAL[0], height / ORIGINAL[1]
    # Rust round() rounds positive half-pixel values away from zero.
    return tuple(math.floor(v * scale + 0.5) for v, scale in zip(AREA, (sx, sy, sx, sy)))


def rect(x, y, w, h):
    return dict(x=x, y=y, w=w, h=h)


def profile(class_name):
    return {
        "auto_samples": False,
        "remember": False,
        # The default Ctrl+Alt+R can already be registered on a different
        # desktop. Keep the scene's WM_HOTKEY id, change only the test chord.
        "restore_direct": False,
        "shortcuts": ["", "", "", "", "", "", "Ctrl+Alt+Shift+F22"],
        "scenes": [
            {
                "name": SCENE_NAME,
                "place": {
                    "app": Path(win32api.GetModuleFileName(0)).name,
                    "class": class_name,
                    "area": rect(*AREA),
                    "original": rect(0, 0, *ORIGINAL),
                },
                "rows": [
                    [rect(24, 29, 311, 15), {"enabled": False, "limit": 7}],
                    [rect(24, 59, 311, 15), {"enabled": True, "limit": 9}],
                ],
                "uses": 0,
            }
        ],
    }


class Host:
    """A private, borderless test surface. No foreground activation needed."""

    def __init__(self, name):
        self.class_name = "Chameleon.TestHost." + name
        self.background = gui.CreateSolidBrush(win32api.RGB(42, 109, 101))
        self.registered = gui.WNDCLASS()
        self.registered.hInstance = win32api.GetModuleHandle(None)
        self.registered.lpszClassName = self.class_name
        self.registered.lpfnWndProc = self.window_proc
        self.windows = []
        self.paints = 0
        self.image = Image.new("RGB", AREA[2:], "white")
        with Image.open(FIXTURE) as sample:
            self.image.paste(sample.convert("RGB"), (3, 3))
        gui.RegisterClass(self.registered)

    def window_proc(self, hwnd, message, wp, lp):
        if message == c.WM_ERASEBKGND:
            return 1
        if message == c.WM_PAINT:
            dc, info = gui.BeginPaint(hwnd)
            try:
                area = gui.GetClientRect(hwnd)
                gui.FillRect(dc, area, self.background)
                x, y, w, h = projected(area[2], area[3])
                pixels = self.image.resize((w, h), Image.Resampling.NEAREST)
                ImageWin.Dib(pixels).draw(dc, (x, y, x + w, y + h))
                self.paints += 1
            finally:
                gui.EndPaint(hwnd, info)
            return 0
        return gui.DefWindowProc(hwnd, message, wp, lp)

    def create(self, x, y):
        hwnd = gui.CreateWindowEx(
            c.WS_EX_TOOLWINDOW | c.WS_EX_NOACTIVATE | c.WS_EX_TOPMOST,
            self.class_name,
            "Synthetic host",
            c.WS_POPUP,
            x,
            y,
            *ORIGINAL,
            0,
            0,
            self.registered.hInstance,
            None,
        )
        self.windows.append(hwnd)
        self.place(hwnd, x, y, *ORIGINAL)
        return hwnd

    def place(self, hwnd, x, y, w, h):
        before = self.paints
        gui.SetWindowPos(hwnd, c.HWND_TOPMOST, x, y, w, h, c.SWP_SHOWWINDOW | c.SWP_NOACTIVATE)
        gui.InvalidateRect(hwnd, None, True)
        gui.UpdateWindow(hwnd)
        wait_for(lambda: self.paints > before, "Host WM_PAINT was not delivered")
        require(gui.GetWindowRect(hwnd) == (x, y, x + w, y + h), "Host geometry differed")
        require(gui.IsWindowVisible(hwnd) and not gui.IsIconic(hwnd), "Host is unavailable")

    def close(self):
        for hwnd in reversed(self.windows):
            if gui.IsWindow(hwnd):
                gui.DestroyWindow(hwnd)
        gui.UnregisterClass(self.class_name, self.registered.hInstance)
        gui.DeleteObject(self.background)


def window(pid, title, desktop):
    hwnd = gui.FindWindow(None, title)
    if not hwnd:
        return None
    tid, actual_pid = proc.GetWindowThreadProcessId(hwnd)
    if actual_pid != pid or desktop_name(desks.GetThreadDesktop(tid)) != desktop:
        return None
    return hwnd


def records(log, origin):
    if not log.exists():
        return []
    try:
        entries = [json.loads(s) for s in log.read_text("utf-8").splitlines() if s.strip()]
    except (OSError, json.JSONDecodeError):
        return []
    return [r for r in entries if r.get("origin") == origin]


def gdi_probe(hwnd, midpoint, name):
    """Check the same BitBlt operation against one private, known host pixel."""
    ensure_private(name)
    require(gui.WindowFromPoint(midpoint) == hwnd, "Probe surface is obstructed")
    gdi = ctypes.WinDLL("gdi32", use_last_error=True)
    gdi.BitBlt.argtypes = [
        ctypes.c_void_p,
        ctypes.c_int,
        ctypes.c_int,
        ctypes.c_int,
        ctypes.c_int,
        ctypes.c_void_p,
        ctypes.c_int,
        ctypes.c_int,
        ctypes.c_uint,
    ]
    screen = gui.GetDC(0)
    try:
        dest = gui.CreateCompatibleDC(screen)
        try:
            bitmap = gui.CreateCompatibleBitmap(screen, 1, 1)
            original = gui.SelectObject(dest, bitmap)
            try:
                ctypes.set_last_error(0)
                ok = gdi.BitBlt(dest, 0, 0, 1, 1, screen, *midpoint, c.SRCCOPY | 0x40000000)
                return 0 if ok else ctypes.get_last_error() or -1
            finally:
                gui.SelectObject(dest, original)
                gui.DeleteObject(bitmap)
        finally:
            gui.DeleteDC(dest)
    finally:
        gui.ReleaseDC(0, screen)


def exercise(exe, name, host, directory, result):
    config = directory / "Chameleon/profile.json"
    config.parent.mkdir(parents=True)
    config.write_text(json.dumps(profile(host.class_name)), "utf-8")
    log = config.parent / "logs/matches.jsonl"
    projection = log.with_name("scene-projection.json")
    main_host = host.create(16, 20)
    startup = proc.STARTUPINFO()
    startup.lpDesktop = "WinSta0\\" + name
    command = subprocess.list2cmdline([str(exe), str(FIXTURE)])
    env = {**os.environ, "LOCALAPPDATA": str(directory)}
    process, thread, pid, _ = proc.CreateProcess(
        str(exe), command, None, None, False, c.CREATE_NO_WINDOW, env, str(directory), startup
    )
    thread.Close()
    try:
        editor = wait_for(lambda: window(pid, "变色龙", name), "Editor missing", 25)
        listener = wait_for(lambda: window(pid, "变色龙 · 托盘", name), "Controller missing")
        initial = wait_for(lambda: records(log, "image"), "Initial image did not finish", 70)
        result["fixture_input_lines"] = initial[-1]["line_count"]
        require(result["fixture_input_lines"] == 5, "Unexpected direct-image recognition")
        time.sleep(0.12)

        def recall():
            ensure_private(name)
            require(window(pid, "变色龙 · 托盘", name) == listener, "Controller changed")
            gui.PostMessage(listener, c.WM_HOTKEY, HOTKEY_SCENE, 0)

        def uses():
            try:
                scenes = json.loads(config.read_text("utf-8"))["scenes"]
                return next(s["uses"] for s in scenes if s["name"] == SCENE_NAME)
            except (OSError, json.JSONDecodeError):
                return None

        for case, left, top, width, height in [
            ("translated", 96, 88, 640, 288),
            ("scaled_125", 66, 48, 800, 360),
        ]:
            host.place(main_host, left, top, width, height)
            x, y, w, h = projected(width, height)
            midpoint = (left + x + w // 2, top + y + h // 2)
            require(gui.WindowFromPoint(midpoint) == main_host, "Test host is obstructed")
            previous = len(records(log, "screen"))
            previous_revision = projection.stat().st_mtime_ns if projection.exists() else None
            error = gdi_probe(main_host, midpoint, name)
            recall()
            wait_for(lambda: not gui.IsWindowVisible(editor), f"{case} never began capture")
            require(gui.WindowFromPoint(midpoint) == main_host, "Test host moved during capture")
            wait_for(lambda: gui.IsWindowVisible(editor), "Editor did not restore")
            wait_for(
                lambda: projection.exists() and projection.stat().st_mtime_ns != previous_revision,
                f"{case} projection did not update",
                3,
            )
            actual = json.loads(projection.read_text("utf-8"))
            actual_rect = tuple(actual[k] for k in ("x", "y", "w", "h"))
            require(actual_rect == (x, y, w, h), f"Unexpected scene projection {actual_rect}")
            require(actual["target_dpi"] > 0, "Missing target window DPI")
            if error == 0:
                wait_for(lambda: len(records(log, "screen")) > previous, f"{case} log is missing", 60)
            else:
                # The private window DC may be usable even while the OS denies
                # BitBlt from the non-input desktop. Never fall back to the
                # interactive desktop to obtain screenshots.
                deadline = time.monotonic() + 0.4
                while time.monotonic() < deadline:
                    pump()
            entries = records(log, "screen")
            require(len(entries) in (previous, previous + 1), "Unexpected number of captures")
            entry = entries[-1] if len(entries) > previous else None
            rows = entry["lines"] if entry else []
            got = (entry["width"], entry["height"]) if entry else None
            if entry:
                require(got == (w, h), f"Incorrect captured size {got}")
            else:
                require(error == 5, f"Unexpected BitBlt failure {error}")
            require(uses() == len(entries), "Unexpected scene usage count")

            sample = {
                "case": case,
                "window": [left, top, width, height],
                "expected_capture": [left + x, top + y, w, h],
                "expected_relative_rect": [x, y, w, h],
                "observed_relative_rect": list(actual_rect),
                "target_dpi": actual["target_dpi"],
                "bitblt_probe_error": error,
                "observed_capture_dimensions": list(got) if got else None,
                "window_at_projected_center": True,
                "usage_count": len(entries),
                "detected_rows": len(rows) if entry else None,
                "row_settings_verified": False,
            }
            result["cases"].append(sample)
            if rows:
                sample["row_settings_verified"] = (
                    len(rows) == 5 and not rows[0]["enabled"] and rows[1]["enabled"]
                )
                require(sample["row_settings_verified"], "Expected row policy was not restored")
            pump()

        # Both hosts are visible, neither is the foreground application. This
        # distinguishes ambiguous selection from the intentional foreground rule.
        expected = len(records(log, "screen"))
        revision = projection.stat().st_mtime_ns
        # Both capture centers must be unobstructed. Falling back to an
        # obscured target and failing the occlusion check is not sufficient.
        second = host.create(32, 252)
        require(gui.WindowFromPoint(midpoint) == main_host, "First host center is obscured")
        require(gui.WindowFromPoint((352, 388)) == second, "Second host center is obscured")
        gui.PostMessage(editor, c.WM_SYSCOMMAND, c.SC_MINIMIZE, 0)
        wait_for(lambda: not gui.IsWindowVisible(editor) or gui.IsIconic(editor), "Could not minimize editor for rejection test")
        require(gui.GetForegroundWindow() not in (main_host, second), "A test host has focus")
        recall()
        wait_for(lambda: gui.IsWindowVisible(editor) and not gui.IsIconic(editor), "Ambiguous request did not wake editor")
        deadline = time.monotonic() + 1.2
        while time.monotonic() < deadline:
            require(gui.IsWindowVisible(editor), "Ambiguity started an unexpected capture")
            pump()
        require(
            projection.stat().st_mtime_ns == revision
            and len(records(log, "screen")) == expected
            and uses() == expected,
            "Ambiguity did not fail safely",
        )
        result["ambiguous_rejected"] = True
        gui.PostMessage(editor, c.WM_CLOSE, 0, 0)
        wait_for(lambda: win32event.WaitForSingleObject(process, 0) == 0, "Application did not close")
        require(proc.GetExitCodeProcess(process) == 0, "Application exited abnormally")
        require(
            projection.stat().st_mtime_ns == revision
            and len(records(log, "screen")) == expected
            and uses() == expected,
            "Unexpected capture at exit",
        )
        result["clean_exit"] = True
    finally:
        if win32event.WaitForSingleObject(process, 0) != 0:
            proc.TerminateProcess(process, 124)
            win32event.WaitForSingleObject(process, 3000)
        process.Close()


def controller(exe, desktop, name, result):
    desktop.SetThreadDesktop()
    ensure_private(name)
    user = ctypes.WinDLL("user32", use_last_error=True)
    user.SetThreadDpiAwarenessContext.argtypes = [ctypes.c_void_p]
    user.SetThreadDpiAwarenessContext.restype = ctypes.c_void_p
    require(user.SetThreadDpiAwarenessContext(-4), "Physical coordinates unavailable")
    host = Host(name)
    try:
        dev = exe.parent == ROOT / "target/release"
        base = ROOT / "target" if dev else None
        with tempfile.TemporaryDirectory(prefix="chameleon-scene-test-", dir=base) as tmp:
            # Do not keep a development build locked between compilations.
            if dev:
                exe = Path(shutil.copy2(exe, tmp))
            with exe.open("rb") as f:
                result["tested_sha256"] = hashlib.file_digest(f, "sha256").hexdigest()
            exercise(exe, name, host, Path(tmp), result)
    finally:
        host.close()


def check(exe, result):
    name = "ChameleonSceneTest" + uuid.uuid4().hex
    desktop = desks.CreateDesktop(name, 0, c.GENERIC_ALL, None)
    try:
        with ThreadPoolExecutor(1) as pool:
            pool.submit(controller, exe, desktop, name, result).result()
    finally:
        for i in range(25):
            try:
                desktop.CloseDesktop()
                break
            except desks.error as err:
                if err.winerror != 170 or i == 24:
                    raise
                time.sleep(0.08)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", nargs="?", type=Path, default=ROOT / "target/release/chameleon.exe")
    exe = parser.parse_args().exe.resolve(strict=True)
    result = {
        "executable": exe.name,
        "timestamp_utc": datetime.now(timezone.utc).isoformat(timespec="seconds"),
        "isolated_desktop": True,
        "global_input": False,
        "scene_hotkey_id": HOTKEY_SCENE,
        "temporary_shortcut": "Ctrl+Alt+Shift+F22",
        "shortcut_delivery": "WM_HOTKEY posted to the test controller",
        "captured_user_desktop": False,
        "cases": [],
        "ok": False,
    }
    try:
        check(exe, result)
        require(len(result["cases"]) == 2, "Missing scene tests")
        result["relative_placement_verified"] = True
        result["ocr_and_row_settings_verified"] = all(
            s["row_settings_verified"] for s in result["cases"]
        )
        result["coverage"] = "full" if result["ocr_and_row_settings_verified"] else "geometry_only"
        if any(s["observed_capture_dimensions"] is None for s in result["cases"]):
            result["limitation"] = (
                "Windows denied BitBlt on the inactive desktop (ERROR_ACCESS_DENIED 5). "
                "The application recorded its projected rectangle before capture. "
                "No screen OCR, image-size check or row restoration was possible for that case."
            )
        elif not result["ocr_and_row_settings_verified"]:
            result["limitation"] = (
                "No text was detected in at least one inactive-desktop frame. "
                "Only the captured dimensions and scene state are verified for that frame."
            )
        result["ok"] = True
    except Exception as error:
        result["error"] = str(error)
        raise
    finally:
        REPORT.parent.mkdir(exist_ok=True)
        body = json.dumps(result, ensure_ascii=False, indent=2)
        REPORT.write_text(body + "\n", "utf-8")
        print(body)


if __name__ == "__main__":
    main()
