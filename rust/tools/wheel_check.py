"""Verify native wheel delivery, focus and gestures on a private Win32 desktop."""

import argparse
import hashlib
import json
import msvcrt
import os
import re
import subprocess
import tempfile
import time
import uuid
from datetime import datetime, timezone
from pathlib import Path

import win32con
import win32event
import win32process
import win32service
from reattach_check import binary

PROJECT = Path(__file__).resolve().parents[1]


def execute(exe, root, name, verbose=True):
    args = [
        str(exe),
        "--include-ignored",
        "--test-threads=1",
        "desktop::reader_window::wheel::",
    ]
    environment = {**os.environ, "CHAMELEON_WHEEL_DESKTOP": name}
    for key in ("APPDATA", "LOCALAPPDATA", "USERPROFILE", "HOME", "TEMP", "TMP"):
        environment[key] = str(root)
    (root / "session.txt").write_text(name, encoding="utf8")
    startup = win32process.STARTUPINFO()
    startup.lpDesktop = "WinSta0\\" + name
    startup.dwFlags |= win32con.STARTF_USESTDHANDLES
    transcript = root / "results.txt"
    with transcript.open("wb") as out, open(os.devnull, "rb") as empty:
        stdin, stdout = [msvcrt.get_osfhandle(f.fileno()) for f in (empty, out)]
        for h in (stdin, stdout):
            os.set_handle_inheritable(h, True)
        startup.hStdInput = stdin
        startup.hStdOutput = startup.hStdError = stdout
        child, thread, *_ = win32process.CreateProcess(
            str(exe),
            subprocess.list2cmdline(args),
            None,
            None,
            True,
            win32con.CREATE_NO_WINDOW,
            environment,
            str(root),
            startup,
        )
        thread.Close()
        try:
            if win32event.WaitForSingleObject(child, 90000) != 0:
                win32process.TerminateProcess(child, 124)
                win32event.WaitForSingleObject(child, 4000)
                raise TimeoutError("wheel checks")
            status = win32process.GetExitCodeProcess(child)
        finally:
            child.Close()
    text = transcript.read_text("utf8", errors="replace")
    if status or verbose:
        print(text)
    if status:
        raise RuntimeError(f"wheel test exit {status}")
    tests = re.findall(r"(?m)^test [\w:]+::(\w+) \.\.\. ok\s*$", text)
    if "isolated_wheel_delivery" not in tests or len(tests) < 5:
        raise RuntimeError("missing wheel tests")
    data = json.loads((root / "wheel.json").read_text("utf8"))
    if not all(data[k] for k in ("ok", "pointer_captured", "cutout_passthrough",
                                 "secondary_reveal", "unchanged_focus", "inactive_after_boss")):
        raise RuntimeError("Win32 delivery failed")
    return dict(tests=tests, **data)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--repeat", type=int, default=1, help="independent process launches on one private desktop"
    )
    args = parser.parse_args()
    if not 1 <= args.repeat <= 100:
        parser.error("--repeat must be between 1 and 100")
    exe = binary()
    digest = hashlib.sha256(exe.read_bytes()).hexdigest()
    name = "ChameleonWheelTest" + uuid.uuid4().hex
    desktop = win32service.CreateDesktop(name, 0, win32con.GENERIC_ALL, None)
    results = []
    try:
        with tempfile.TemporaryDirectory(prefix="chameleon-wheel-") as tmp:
            # Keep the same test binary across concurrent project rebuilds.
            copy = Path(tmp) / "wheel-test.exe"
            copy.write_bytes(exe.read_bytes())
            if hashlib.sha256(copy.read_bytes()).hexdigest() != digest:
                raise RuntimeError("test binary changed during staging")
            for iteration in range(args.repeat):
                folder = Path(tmp) / str(iteration)
                folder.mkdir()
                results.append(execute(copy, folder, name, iteration == 0))
                if args.repeat > 1:
                    print(f"Passed {iteration + 1}/{args.repeat}", flush=True)
    finally:
        for i in range(30):
            try:
                desktop.CloseDesktop()
                break
            except win32service.error as e:
                if i == 29 or e.winerror != 170:
                    raise
                time.sleep(0.08)
    result = results[0]
    result.update(
        utc=datetime.now(timezone.utc).isoformat(timespec="seconds"),
        test_executable_sha256=digest,
        private_desktop=True,
        global_input=False,
        desktop_switched=False,
        screen_capture=False,
        process_runs=len(results),
        checks_passed=sum(len(x["tests"]) for x in results),
        scope="Real hook registration and removal on a private desktop; native host/input hit testing, "
              "capture, release, clipping, protected holes, right-click reveal, focus and Alt gating. "
              "The button messages and deltas are synthetic. No global "
              "input injection or interactive desktop capture. Hardware delivery remains device-specific.",
    )
    (PROJECT / "reports/wheel-check.json").write_text(
        json.dumps(result, indent=2, ensure_ascii=False) + "\n", encoding="utf8"
    )
    print("Passed", result["checks_passed"], "checks across", len(results), "processes")


if __name__ == "__main__":
    main()
