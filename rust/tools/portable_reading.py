"""Check a portable EXE on an isolated desktop with a private 10 MiB book.

No desktop switch, real input, document files, screen recording or network.
All test messages are sent to the verified controller on this desktop only.
"""

import argparse
import hashlib
import json
import math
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
import win32event as evt
import win32gui as gui
import win32process as proc
import win32service as desks

PROJECT = Path(__file__).resolve().parents[1]
SLOT = 0x4A70


def wait_for(fn, limit=12):
    until = time.monotonic() + limit
    while time.monotonic() < until:
        value = fn()
        if value:
            return value
        time.sleep(0.035)
    raise TimeoutError("The test window did not acknowledge an operation")


def check(exe, desktop, name, folder, seconds, contention=False):
    desktop.SetThreadDesktop()

    def on_own_desktop():
        assert (
            desks.GetUserObjectInformation(
                desks.GetThreadDesktop(win32api.GetCurrentThreadId()), desks.UOI_NAME
            )
            == name
        )

    on_own_desktop()
    startup = proc.STARTUPINFO()
    startup.lpDesktop = "WinSta0\\" + name
    profile = folder / "Chameleon"
    profile.mkdir()
    settings = profile / "profile.json"
    keys = [""] * 14
    keys[2:4] = ["Ctrl+Alt+Shift+F19", "Ctrl+Alt+Shift+F20"]
    settings.write_text(json.dumps(dict(shortcuts=keys, auto_samples=False)), encoding="utf8")
    book = folder / "长文 空格和中文路径.txt"
    unit = (PROJECT / "tests/reading/fixture.txt").read_bytes()
    book.write_bytes(unit * math.ceil((10 << 20) / len(unit)))
    progress = profile / "progress.json"

    def read_offset():
        try:
            data = json.loads(progress.read_text("utf8"))
            if data["key"].startswith("builtin-"):
                return None
            return data["offset"]
        except (OSError, ValueError, KeyError):
            return None

    def launch(open_path):
        args = [str(exe)] + ([str(book)] if open_path else [])
        process, thread, pid, _ = proc.CreateProcess(
            None,
            subprocess.list2cmdline(args),
            None,
            None,
            False,
            c.CREATE_NO_WINDOW,
            {**os.environ, "LOCALAPPDATA": str(folder)},
            str(folder),
            startup,
        )
        thread.Close()
        return process, pid

    def verify(hwnd, pid):
        assert hwnd and gui.IsWindow(hwnd)
        tid, actual = proc.GetWindowThreadProcessId(hwnd)
        assert (
            actual == pid
            and desks.GetUserObjectInformation(desks.GetThreadDesktop(tid), desks.UOI_NAME) == name
        )

    def close(process, window, pid):
        verify(window, pid)
        gui.PostMessage(window, c.WM_CLOSE, 0, 0)
        assert evt.WaitForSingleObject(process, 15000) == 0 and proc.GetExitCodeProcess(process) == 0

    def cleanup(process):
        if evt.WaitForSingleObject(process, 0) != 0:
            proc.TerminateProcess(process, 123)
            evt.WaitForSingleObject(process, 3000)
        process.Close()

    def controls(pid):
        def own(title):
            hwnd = gui.FindWindow(None, title)
            return hwnd if hwnd and proc.GetWindowThreadProcessId(hwnd)[1] == pid else None

        main = wait_for(lambda: own("变色龙"))
        tray = wait_for(lambda: own("变色龙 · 托盘"))
        verify(main, pid)
        verify(tray, pid)
        return main, tray

    process, pid = launch(True)
    history = []
    timings = []
    samples = []
    forward = 0
    back = 0
    try:
        window, host = controls(pid)
        wait_for(lambda: read_offset() == 0)
        time.sleep(3)
        pos = 0
        key = json.loads(progress.read_text("utf8"))["key"]
        assert json.loads(settings.read_text("utf8"))["shelf"][0]["key"] == key
        start = time.monotonic()
        while time.monotonic() - start < seconds or len(timings) < 10:
            elapsed = time.monotonic() - start
            if not samples or elapsed - samples[-1]["at"] >= 5:
                info = proc.GetProcessMemoryInfo(process)
                samples.append(
                    dict(
                        at=round(elapsed, 2),
                        working_mib=round(info["WorkingSetSize"] / 1048576, 2),
                        peak_commit_mib=round(info["PeakPagefileUsage"] / 1048576, 2),
                        private_mib=round(info.get("PrivateUsage", info["PagefileUsage"]) / 1048576, 2),
                    )
                )
            previous = pos
            reverse = len(timings) % 7 in (3, 5) and bool(history)
            on_own_desktop()
            verify(host, pid)
            moment = time.monotonic()
            if contention and not timings:
                # Simulate a local reader that briefly denies file replacement.
                with progress.open("rb"):
                    gui.PostMessage(host, c.WM_HOTKEY, SLOT + 3, 0)
                    until = time.monotonic() + 1
                    staging = profile / f"progress.{pid}.tmp"
                    while not staging.exists() and time.monotonic() < until:
                        time.sleep(0.0005)
                    assert staging.exists()
                    time.sleep(0.004)
            else:
                gui.PostMessage(host, c.WM_HOTKEY, SLOT + (2 if reverse else 3), 0)
            wait_for(lambda: read_offset() not in (None, previous), 8)
            pos = read_offset()
            assert pos is not None
            timings.append(round((time.monotonic() - moment) * 1000, 2))
            if reverse:
                assert pos == history.pop()
                back += 1
            else:
                assert previous < pos <= previous + 500
                history.append(previous)
                forward += 1
            if len(timings) % 100 == 0:
                print(f"{len(timings)} commands, {elapsed:.1f} seconds", flush=True)
            time.sleep(0.88 if seconds >= 60 else 0.085)
        duration = round(time.monotonic() - start, 2)
        close(process, window, pid)
        assert json.loads(settings.read_text("utf8"))["bookmarks"][key] == pos
    finally:
        cleanup(process)
    progress.unlink()
    process, pid = launch(False)
    try:
        window, _ = controls(pid)
        wait_for(lambda: read_offset() == pos)
        assert json.loads(progress.read_text("utf8"))["key"] == key
        assert not (profile / "logs/matches.jsonl").exists()
        close(process, window, pid)
    finally:
        cleanup(process)
    return dict(
        ok=True,
        isolated_desktop=True,
        real_screen_capture=False,
        global_input=False,
        private_fixture=True,
        book_bytes=book.stat().st_size,
        app_starts=2,
        requested_seconds=seconds,
        progress_read_contention=contention,
        observed_seconds=duration,
        forward=forward,
        back=back,
        verified_offsets=len(timings),
        restored_offset=pos,
        maximum_ack_ms=max(timings),
        median_ack_ms=statistics.median(timings),
        measurements=samples,
        exe_sha256=hashlib.sha256(exe.read_bytes()).hexdigest(),
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("--seconds", type=int, default=300)
    parser.add_argument("--report", default="portable_reading")
    parser.add_argument("--hold-progress", action="store_true", help="Briefly hold progress.json open during the first turn")
    opts = parser.parse_args()
    assert 1 <= opts.seconds <= 7200 and opts.report.isidentifier()
    exe = opts.exe.resolve(strict=True)
    name = "ChameleonReading" + uuid.uuid4().hex
    desk = desks.CreateDesktop(name, 0, c.GENERIC_ALL, None)
    try:
        active = desks.OpenInputDesktop(0, False, c.DESKTOP_READOBJECTS)
        try:
            assert desks.GetUserObjectInformation(active, desks.UOI_NAME) != name
        finally:
            active.CloseDesktop()
        with tempfile.TemporaryDirectory(prefix="阅读自检 ", dir=PROJECT / "target") as folder:
            with ThreadPoolExecutor(1) as pool:
                report = pool.submit(
                    check, exe, desk, name, Path(folder).resolve(), opts.seconds, opts.hold_progress
                ).result()
    finally:
        time.sleep(0.2)
        desk.CloseDesktop()
    (PROJECT / "reports").mkdir(exist_ok=True)
    (PROJECT / "reports" / (opts.report + ".json")).write_text(json.dumps(report, indent=2), "utf8")
    print({k: v for k, v in report.items() if k != "measurements"})


if __name__ == "__main__":
    main()
