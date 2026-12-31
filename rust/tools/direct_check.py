"""Run Chameleon's direct-editor tests in a separate noninteractive desktop.

Requires pywin32 and the locked native development toolchain. No desktop
switch, global key/mouse input, system hooks or screen captures are involved.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import time
import tomllib
import uuid
from datetime import datetime, timezone
from pathlib import Path

import win32con
import win32event
import win32process
import win32service

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "reports"
PREFIX = "desktop::reader_window::direct::native::checks::"
PREVIEWS = ["line", "span", "slot", "narrow", "kept", "count", "mixed", "english"]


def compile_tests():
    process = subprocess.run(
        [
            "cargo",
            "test",
            "--lib",
            "--locked",
            "--release",
            "--offline",
            "--no-run",
            "--message-format=json",
        ],
        cwd=ROOT,
        stdout=subprocess.PIPE,
        encoding="utf8",
        creationflags=subprocess.CREATE_NO_WINDOW,
    )
    binaries = []
    for row in process.stdout.splitlines():
        data = json.loads(row)
        if data["reason"] == "compiler-message":
            print(data["message"]["rendered"], file=sys.stderr)
        if data["reason"] == "compiler-artifact" and "lib" in data["target"]["kind"]:
            if data["profile"]["test"] and data["executable"]:
                binaries.append(Path(data["executable"]))
    process.check_returncode()
    (exe,) = binaries
    listing = subprocess.check_output(
        [exe, "--list", "--format=terse"],
        cwd=ROOT,
        encoding="utf8",
        creationflags=subprocess.CREATE_NO_WINDOW,
    )
    tests = [
        r.split(": test")[0]
        for r in listing.splitlines()
        if r.startswith(PREFIX) and r.endswith(": test")
    ]
    assert len(tests) >= 9 and PREFIX + "isolated_native_route" in tests
    assert PREFIX + "isolated_reader_loop" in tests
    return exe, tests


def check_one(binary, test, name, cwd):
    startup = win32process.STARTUPINFO()
    startup.lpDesktop = "WinSta0\\" + name
    args = subprocess.list2cmdline([str(binary), "--exact", "--include-ignored", test])
    started = time.perf_counter()
    process, thread, *_ = win32process.CreateProcess(
        None,
        args,
        None,
        None,
        False,
        win32con.CREATE_NO_WINDOW,
        {
            **os.environ,
            "LOCALAPPDATA": str(cwd),
            "CHAMELEON_DIRECT_DESKTOP": name,
            "CHAMELEON_SELECTOR_DESKTOP": name,
            "CHAMELEON_DIRECT_PREVIEWS": str(cwd),
        },
        str(cwd),
        startup,
    )
    try:
        if win32event.WaitForSingleObject(process, 45000) != 0:
            win32process.TerminateProcess(process, 124)
            win32event.WaitForSingleObject(process, 3000)
            raise TimeoutError(test)
        if win32process.GetExitCodeProcess(process) != 0:
            failure = cwd / "test-failure.log"
            details = failure.read_text(encoding="utf8") if failure.exists() else "no test log"
            raise RuntimeError(f"{test} failed. {details}")
        print(f"PASS   {test}")
        return dict(
            test=test.removeprefix(PREFIX),
            ok=True,
            elapsed_ms=round(1000 * (time.perf_counter() - started)),
        )
    finally:
        process.Close()
        thread.Close()


def execute():
    binary, tests = compile_tests()
    name = "ChameleonDirectTest" + uuid.uuid4().hex
    checks = []
    with tempfile.TemporaryDirectory(prefix="direct-check-") as folder:
        tmp = Path(folder)
        snap = tmp / "reports"
        snap.mkdir()
        desktop = win32service.CreateDesktop(name, 0, win32con.GENERIC_ALL, None)
        try:
            for test in tests:
                checks.append(check_one(binary, test, name, tmp))
            selector = []
            for line in subprocess.check_output(
                [binary, "--list", "--format=terse"],
                cwd=tmp,
                encoding="utf8",
                creationflags=subprocess.CREATE_NO_WINDOW,
            ).splitlines():
                if line.startswith("desktop::selector::") and line.endswith(": test"):
                    selector.append(check_one(binary, line.split(": test")[0], name, tmp))
            assert len(selector) >= 14
            selection = json.loads((snap / "snap-check.json").read_text("utf8"))
            assert selection["source_pixels_unchanged"] and not selection["live_desktop"]
            OUT.mkdir(exist_ok=True)
            (OUT / "snap-check.json").write_bytes((snap / "snap-check.json").read_bytes())
            for png in snap.glob("snap-*.png"):
                (OUT / png.name).write_bytes(png.read_bytes())
        finally:
            for n in range(30):
                try:
                    desktop.CloseDesktop()
                    break
                except win32service.error as ex:
                    if ex.winerror != 170 or n == 29:
                        raise
                    time.sleep(0.06)
        report = {
            "version": tomllib.loads((ROOT / "Cargo.toml").read_text("utf8"))["package"]["version"],
            "utc": datetime.now(timezone.utc).isoformat(timespec="seconds"),
            "desktop": "private test desktop",
            "global_input": False,
            "real_screen_capture": False,
            "native": json.loads((tmp / "native.json").read_text("utf8")),
            "reader_loop": json.loads((tmp / "loop.json").read_text("utf8")),
            "checks": checks,
            "selector_checks": selector,
            "scaling": {"dpi": [96, 102, 120, 144, 192, 240, 288], "layouts": 196},
            "previews": [f"direct-{n}.png" for n in PREVIEWS],
            "text_checks": {
                name: json.loads((tmp / f"direct-{name}.json").read_text("utf8")) for name in PREVIEWS
            },
        }
        OUT.mkdir(exist_ok=True)
        for file in report["previews"]:
            content = (tmp / file).read_bytes()
            assert content.startswith(b"\x89PNG\r\n\x1a\n") and len(content) > 1024
            (OUT / file).write_bytes(content)
        (OUT / "direct-check.json").write_text(
            json.dumps(report, indent=2, ensure_ascii=False), encoding="utf8"
        )
        print(
            f"Verified {len(tests)} isolated tests, {len(selector)} selector tests and {len(PREVIEWS)} synthetic previews."
        )


if __name__ == "__main__":
    execute()
