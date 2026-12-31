"""Exercise the live reader in an isolated Windows desktop. No global input."""

from __future__ import annotations

import argparse
import ctypes as ct
import hashlib
import json
import os
import shutil
import subprocess
import tempfile
import time
import uuid
from ctypes import wintypes as wt
from datetime import datetime, timezone
from pathlib import Path

import win32con as c
import win32event as events
import win32process as process
import win32service as desktop

ROOT = Path(__file__).resolve().parents[1]
TEST = "app::endurance::native_reading_cycles"


def build():
    res = subprocess.run(
        [
            "cargo",
            "test",
            "--offline",
            "--release",
            "--locked",
            "--bin",
            "chameleon",
            "--no-run",
            "--message-format=json",
        ],
        cwd=ROOT,
        check=True,
        capture_output=True,
        encoding="utf8",
        creationflags=subprocess.CREATE_NO_WINDOW,
    )
    lines = [json.loads(line) for line in res.stdout.splitlines()]
    targets = [
        Path(d["executable"])
        for d in lines
        if d["reason"] == "compiler-artifact" and d.get("executable") and d["profile"]["test"]
    ]
    (exe,) = targets
    listing = subprocess.check_output([str(exe), "--list", "--format", "terse"], encoding="utf8")
    assert TEST + ": test" in listing
    return exe


def now():
    return datetime.now(timezone.utc).isoformat(timespec="seconds")


def report(path, data):
    temp = path.with_suffix(".next")
    temp.write_text(json.dumps(data, ensure_ascii=False, indent=2), encoding="utf8")
    for _ in range(10):
        try:
            temp.replace(path)
            return
        except PermissionError:
            time.sleep(0.15)
    raise RuntimeError("Could not store progress")


def run(seconds, path, long_book=False):
    exe = build()
    name = "ChameleonEndurance" + uuid.uuid4().hex
    gui = ct.WinDLL("user32", use_last_error=True)
    gui.GetGuiResources.argtypes = (wt.HANDLE, wt.DWORD)
    gui.GetGuiResources.restype = wt.DWORD
    kernel = ct.WinDLL("kernel32", use_last_error=True)
    kernel.GetProcessHandleCount.argtypes = (wt.HANDLE, ct.POINTER(wt.DWORD))
    kernel.GetProcessHandleCount.restype = wt.BOOL
    with tempfile.TemporaryDirectory(prefix="reading-test-", dir=ROOT / "target") as folder:
        # A separate copy leaves Cargo free to relink the next development build.
        app = Path(shutil.copy2(exe, folder))
        digest = hashlib.sha256(app.read_bytes()).hexdigest()
        data = dict(
            started=now(),
            isolated_desktop=True,
            build_sha256=digest,
            seconds=seconds,
            samples=[],
            completed=False,
            ok=False,
        )
        desk = desktop.CreateDesktop(name, 0, c.GENERIC_ALL, None)
        startup = process.STARTUPINFO()
        startup.lpDesktop = "WinSta0\\" + name
        assert desktop.GetUserObjectInformation(desk, desktop.UOI_NAME) == name
        active = desktop.OpenInputDesktop(0, False, c.DESKTOP_READOBJECTS)
        try:
            assert desktop.GetUserObjectInformation(active, desktop.UOI_NAME) != name
        finally:
            active.CloseDesktop()
        env = {
            **os.environ,
            "LOCALAPPDATA": folder,
            "CHAMELEON_SOAK_SECONDS": str(seconds),
            "CHAMELEON_SOAK_ISOLATED": name,
            "CHAMELEON_LONG_BOOK": str(int(long_book)),
        }
        args = [str(app), "--ignored", "--exact", TEST, "--test-threads=1"]
        log = Path(folder) / "Chameleon" / "test.json"
        proc, thread, _, _ = process.CreateProcess(
            str(app),
            subprocess.list2cmdline(args),
            None,
            None,
            False,
            c.CREATE_NO_WINDOW,
            env,
            str(folder),
            startup,
        )
        deadline = time.monotonic() + seconds + 180
        report(path, data)
        last_progress = time.monotonic()
        previous = 0
        last_sample = 0.0
        try:
            while True:
                done = events.WaitForSingleObject(proc, 1800) == events.WAIT_OBJECT_0
                if log.exists():
                    try:
                        metrics = json.loads(log.read_text(encoding="utf8"))
                    except PermissionError:
                        continue
                    data["reading"] = metrics
                    if metrics["cycles"] > previous:
                        last_progress = time.monotonic()
                        previous = metrics["cycles"]
                        if previous <= 5 or last_progress - last_sample > 25:
                            handles = wt.DWORD()
                            if not done and kernel.GetProcessHandleCount(int(proc), ct.byref(handles)):
                                memory = process.GetProcessMemoryInfo(proc)
                                data["samples"].append(
                                    dict(
                                        at=round(metrics["elapsed_seconds"], 1),
                                        handles=handles.value,
                                        gdi=gui.GetGuiResources(int(proc), 0),
                                        user=gui.GetGuiResources(int(proc), 1),
                                        working_set=memory["WorkingSetSize"],
                                    )
                                )
                            last_sample = last_progress
                        report(path, data)
                if done:
                    code = process.GetExitCodeProcess(proc)
                    data.update(exited=now(), exit_code=code, completed=True)
                    reading = data.get("reading", {})
                    cycles = reading.get("cycles", 0)
                    data["ok"] = (
                        code == 0
                        and reading.get("finished", False)
                        and cycles > 0
                        and reading["idle_checks"] == cycles
                        and reading["manual_steps"] == 2 * cycles
                        and reading["suspended_intervals"] == 3 * cycles
                    )
                    report(path, data)
                    if not data["ok"]:
                        raise RuntimeError(f"Reader test exited {code}")
                    print(json.dumps(data["reading"], indent=2))
                    break
                if time.monotonic() > deadline or time.monotonic() - last_progress > 130:
                    raise TimeoutError("Reader made no progress")
        finally:
            if events.WaitForSingleObject(proc, 0) != events.WAIT_OBJECT_0:
                process.TerminateProcess(proc, 112)
                events.WaitForSingleObject(proc, 5000)
            thread.Close()
            proc.Close()
            for i in range(20):
                try:
                    desk.CloseDesktop()
                    break
                except desktop.error as e:
                    if e.winerror != 170 or i == 19:
                        raise
                    time.sleep(0.15)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--seconds", type=int, default=60)
    parser.add_argument("--report", default="soak")
    parser.add_argument(
        "--long-book",
        action="store_true",
        help="10 MiB text, arbitrary starting offsets, rollback checks",
    )
    args = parser.parse_args()
    if not args.report.isidentifier() or not 1 <= args.seconds <= 21600:
        raise ValueError("Pass a valid name and duration")
    run(args.seconds, ROOT / "reports" / (args.report + ".json"), args.long_book)
