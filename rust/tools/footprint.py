"""Measure a fresh home window on an isolated desktop. No input or user profile."""

import argparse
import hashlib
import json
import os
import statistics
import subprocess
import tempfile
import time
import uuid
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import win32api
import win32con as c
import win32event
import win32gui
import win32process
import win32service

ROOT = Path(__file__).resolve().parents[1]


def run(exe, desk, name, folder, seconds, fixture=False):
    desk.SetThreadDesktop()
    current = win32service.GetThreadDesktop(win32api.GetCurrentThreadId())
    assert win32service.GetUserObjectInformation(current, win32service.UOI_NAME) == name
    config = folder / "Chameleon"
    config.mkdir()
    (config / "profile.json").write_text(json.dumps({"shortcuts": [""] * 14}), encoding="utf8")
    startup = win32process.STARTUPINFO()
    startup.lpDesktop = "WinSta0\\" + name
    start = time.monotonic()
    p, t, pid, _ = win32process.CreateProcess(
        str(exe),
        subprocess.list2cmdline([str(exe)]+([str(ROOT / "assets/example.png")] if fixture else [])),
        None,
        None,
        False,
        c.CREATE_NO_WINDOW,
        {**os.environ, "LOCALAPPDATA": str(folder)},
        str(folder),
        startup,
    )
    t.Close()
    samples = []
    first = None
    scanned = None
    try:
        while True:
            assert win32event.WaitForSingleObject(p, 0) != 0
            now = time.monotonic() - start
            hwnd = win32gui.FindWindow(None, "变色龙")
            if (
                hwnd
                and win32process.GetWindowThreadProcessId(hwnd)[1] == pid
                and win32gui.IsWindowVisible(hwnd)
            ):
                if first is None:
                    first = now
            info = win32process.GetProcessMemoryInfo(p)
            samples.append(
                dict(
                    at=round(now, 2),
                    private_mib=round(info["PagefileUsage"] / 1048576, 2),
                    working_mib=round(info["WorkingSetSize"] / 1048576, 2),
                    peak_commit_mib=round(info["PeakPagefileUsage"] / 1048576, 2),
                )
            )
            if fixture and scanned is None:
                report=config / "logs" / "matches.jsonl"
                if report.exists():
                    try:
                        row=json.loads(report.read_text("utf8").splitlines()[-1])
                        if row["line_count"]==5:
                            scanned=now
                    except (OSError,IndexError,ValueError):
                        pass
            since=scanned if fixture else first
            if since is not None and now - since >= seconds:
                break
            if now >= seconds + 50:
                raise TimeoutError("home window")
            time.sleep(0.25)
        assert hwnd and win32process.GetWindowThreadProcessId(hwnd)[1] == pid
        win32gui.PostMessage(hwnd, c.WM_CLOSE, 0, 0)
        assert win32event.WaitForSingleObject(p, 15000) == 0 and win32process.GetExitCodeProcess(p) == 0
    finally:
        if win32event.WaitForSingleObject(p, 0) != 0:
            win32process.TerminateProcess(p, 121)
            win32event.WaitForSingleObject(p, 5000)
        p.Close()
    steady = [s for s in samples if s["at"] >= since + seconds / 2]
    return dict(
        ok=True,
        isolated_desktop=True,
        fixture="five_rows" if fixture else "home",
        exe_sha256=hashlib.sha256(exe.read_bytes()).hexdigest(),
        first_window_seconds=round(first, 3),
        recognized_seconds=round(scanned,3) if scanned is not None else None,
        steady_private_mib=round(statistics.median(s["private_mib"] for s in steady), 2),
        steady_working_mib=round(statistics.median(s["working_mib"] for s in steady), 2),
        peak_commit_mib=max(s["peak_commit_mib"] for s in samples),
        measurements=samples,
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("--report", required=True)
    parser.add_argument("--seconds", type=int, default=10)
    parser.add_argument("--fixture",action="store_true")
    args = parser.parse_args()
    assert args.seconds >= 4 and args.report.isidentifier()
    name = "ChameleonFootprint" + uuid.uuid4().hex
    desk = win32service.CreateDesktop(name, 0, c.GENERIC_ALL, None)
    try:
        with tempfile.TemporaryDirectory(dir=ROOT / "target") as folder, ThreadPoolExecutor(1) as pool:
            data = pool.submit(
                run, args.exe.resolve(strict=True), desk, name, Path(folder), args.seconds,args.fixture
            ).result()
    finally:
        desk.CloseDesktop()
    (ROOT / "reports" / (args.report + ".json")).write_text(json.dumps(data, indent=2), encoding="utf8")
    print({k: v for k, v in data.items() if k != "measurements"})
