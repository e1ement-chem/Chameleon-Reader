"""Foreground integration check confined to our own authored Win32 window.

Run explicitly on a Windows input desktop. Does not move the user's mouse,
inject system input, read other applications' text or write captured pixels.
"""

import argparse
import ctypes as c
import json
import subprocess
import time
from pathlib import Path

import win32api
import win32con as w
import win32gui as g
from PIL import Image, ImageWin

ROOT = Path(__file__).resolve().parents[1]
CLASS = "Chameleon.ScrollProbe63"
W, H = 744, 480


def run(mode, redraw):
    artwork = Image.open(ROOT / "assets/example.png").convert("RGB")
    shifted = artwork.copy()
    if redraw:
        # Change ink intensity while keeping the source glyph positions.
        shifted = artwork.point(lambda n: int(0.88 * n + 0.12 * 255) if n < 205 else n)
    at = [115, 148]
    events = []

    def proc(hwnd, msg, wp, lp):
        if msg in (w.WM_MOUSEWHEEL, 0x020E) and 1 <= lp <= 10 and (msg == 0x020E) == (6 <= lp <= 8):
            sign = 1 if wp & 0x80000000 == 0 else -1
            axis = int(msg == w.WM_MOUSEWHEEL)
            delta = 54 if int(lp) in (3, 4) else 64
            if lp == 4:
                delta = 118
            if not axis:
                delta = (64, 139, 75)[lp - 6]
                sign = -sign
            at[axis] += sign * delta
            events.append([msg, at.copy()])
            g.InvalidateRect(hwnd, None, False)
            g.UpdateWindow(hwnd)
            return 0
        if msg == w.WM_PAINT:
            dc, paint = g.BeginPaint(hwnd)
            try:
                img = Image.new("RGB", (W, H), "#fafbfd")
                img.paste(shifted if events else artwork, tuple(at))
                img.paste("#d8e5ec", (0, 0, W, 16))
                ImageWin.Dib(img).draw(dc, (0, 0, W, H))
            finally:
                g.EndPaint(hwnd, paint)
            return 0
        return g.DefWindowProc(hwnd, msg, wp, lp)

    wc = g.WNDCLASS()
    wc.lpfnWndProc = proc
    wc.lpszClassName = CLASS
    wc.hInstance = win32api.GetModuleHandle(None)
    g.RegisterClass(wc)
    hwnd = g.CreateWindow(
        CLASS, "变色龙 · 页面滚动验证", w.WS_POPUP, 92, 92, W, H, 0, 0, wc.hInstance, None
    )
    try:
        g.ShowWindow(hwnd, w.SW_SHOW)
        if g.GetForegroundWindow() != hwnd:
            c.windll.user32.SetForegroundWindow(hwnd)
        if g.GetForegroundWindow() != hwnd:
            raise RuntimeError("Windows did not activate the test host")
        g.UpdateWindow(hwnd)
        c.windll.dwmapi.DwmFlush()
        time.sleep(0.12)
        cmd = [str(ROOT / "target/release/examples/window_scroll.exe"), str(hwnd), mode]
        with subprocess.Popen(
            cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, creationflags=w.CREATE_NO_WINDOW
        ) as child:
            deadline = time.monotonic() + 20
            while child.poll() is None:
                if time.monotonic() > deadline:
                    child.kill()
                    raise TimeoutError("scroll probe timeout")
                g.PumpWaitingMessages()
                time.sleep(0.003)
            output = child.stdout.read().decode("utf8")
            print(output, events)
            if child.returncode or len(events) != 10:
                raise RuntimeError("foreground scrolling failed")
            result = json.loads(output)
            result.update(wheel_events=events, redraw=redraw)
            (ROOT / "reports" / f"scroll-foreground-{mode}{'-ink' if redraw else ''}.json").write_text(
                json.dumps(result, indent=2), encoding="utf8"
            )
    finally:
        if g.IsWindow(hwnd):
            g.DestroyWindow(hwnd)
        g.UnregisterClass(CLASS, wc.hInstance)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--mode", choices=["protected", "plain"], default="protected")
    parser.add_argument("--redraw", action="store_true")
    args = parser.parse_args()
    c.windll.user32.SetProcessDpiAwarenessContext(-4)
    run(args.mode, args.redraw)
