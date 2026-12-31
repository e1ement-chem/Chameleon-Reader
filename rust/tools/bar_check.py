"""Build and exercise the native reading bar on a private Windows desktop.

Run with the repository's Python 3.11+ interpreter and pywin32.
The test supplies its own pointer coordinates and local window messages. It
never switches desktops, sends global input, or copies pixels from the screen.
"""

from __future__ import annotations

import hashlib
import json
import os
import struct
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
REPORTS = ROOT / "reports"
PREFIX = "desktop::reader_window::toolbar::checks::"
TESTS = (
    "edges_negative_origins_and_fractional_dpi",
    "hover_priority_and_gutter",
    "reading_menus_keep_their_anchor_and_actions",
    "composed_controls_are_premultiplied",
    "isolated_toolbar_session",
    "quick_options_share_geometry_and_keep_legacy_sample_target",
    "isolated_toolbar_discovery_pin_and_quick_options",
    "idle_requires_reentry_or_a_new_secondary_press",
    "menu_restarts_idle_only_after_the_verified_view_returns",
    "moving_the_crop_under_a_stationary_pointer_cannot_wake_tools",
)


def build_test_binary():
    # Ask Cargo for the exact current artifact so a different feature set, an
    # old binary or a changed crate name cannot silently select another build.
    proc = subprocess.run(
        [
            "cargo",
            "test",
            "--release",
            "--locked",
            "--offline",
            "--lib",
            "--no-run",
            "--message-format=json",
        ],
        cwd=ROOT,
        stdout=subprocess.PIPE,
        encoding="utf-8",
        creationflags=subprocess.CREATE_NO_WINDOW,
    )
    executables = []
    for line in proc.stdout.splitlines():
        msg = json.loads(line)
        if msg["reason"] == "compiler-message":
            print(msg["message"]["rendered"], file=sys.stderr)
        if (
            msg["reason"] == "compiler-artifact"
            and "lib" in msg["target"]["kind"]
            and msg["profile"]["test"]
            and msg["executable"]
        ):
            executables.append(Path(msg["executable"]))
    proc.check_returncode()
    if len(executables) != 1:
        raise RuntimeError("Expected a single Rust library test executable")
    exe = executables[0]
    # A misspelled --exact filter succeeds with zero tests in libtest.
    listing = subprocess.check_output(
        [exe, "--list", "--format=terse"],
        cwd=ROOT,
        encoding="utf-8",
        creationflags=subprocess.CREATE_NO_WINDOW,
    ).splitlines()
    for test in TESTS:
        if PREFIX + test + ": test" not in listing:
            raise RuntimeError(f"Missing test {test}")
    return exe


def run_case(exe, name, cwd, test):
    startup = win32process.STARTUPINFO()
    startup.lpDesktop = "WinSta0\\" + name
    env = {
        **os.environ,
        "LOCALAPPDATA": str(cwd),
        "CHAMELEON_BAR_DESKTOP": name,
        "CHAMELEON_PREVIEW_BAR": "1",
    }
    args = [str(exe), "--exact", "--include-ignored", PREFIX + test]
    started = time.perf_counter()
    proc, thread, _, _ = win32process.CreateProcess(
        str(exe),
        subprocess.list2cmdline(args),
        None,
        None,
        False,
        win32con.CREATE_NO_WINDOW,
        env,
        str(cwd),
        startup,
    )
    try:
        if win32event.WaitForSingleObject(proc, 30_000) != win32event.WAIT_OBJECT_0:
            win32process.TerminateProcess(proc, 124)
            win32event.WaitForSingleObject(proc, 3000)
            raise TimeoutError(f"{test} timed out")
        code = win32process.GetExitCodeProcess(proc)
        if code:
            raise RuntimeError(f"{test} failed, exit code {code}")
        return {"test": test, "ok": True, "elapsed_ms": round((time.perf_counter() - started) * 1000)}
    finally:
        thread.Close()
        proc.Close()


def release_desktop(desktop):
    # Win32 may need a short interval to detach an exiting GUI thread.
    for retry in range(20):
        try:
            desktop.CloseDesktop()
            return
        except win32service.error as err:
            if err.winerror != 170 or retry == 19:  # ERROR_BUSY
                raise
            time.sleep(0.08)


def check(result):
    exe = build_test_binary()
    name = "ChameleonBarTest" + uuid.uuid4().hex
    with tempfile.TemporaryDirectory(prefix="chameleon-bar-") as tmp:
        root = Path(tmp)
        (root / "target").mkdir()
        desktop = win32service.CreateDesktop(name, 0, win32con.GENERIC_ALL, None)
        try:
            for test in TESTS:
                result["tests"].append(run_case(exe, name, root, test))
                print(f"PASS {test}")
        finally:
            release_desktop(desktop)
        # The native drawing function writes its synthetic DIB into a fresh
        # working directory. No prior run's PNG can satisfy this check.
        png = (root / "target/floatbar.png").read_bytes()
        if not png.startswith(b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR"):
            raise RuntimeError("Preview did not contain a PNG")
        width, height = struct.unpack_from(">II", png, 16)
        if width == 0 or height == 0:
            raise RuntimeError("Empty preview")
        (REPORTS / "floatbar.png").write_bytes(png)
        result["preview"] = {
            "path": "floatbar.png",
            "width": width,
            "height": height,
            "dpi": [96, 102, 120, 144, 192],
            "sha256": hashlib.sha256(png).hexdigest(),
        }
        result["ok"] = True


def main():
    REPORTS.mkdir(parents=True, exist_ok=True)
    output = REPORTS / "bar-check.json"
    result = {
        "version": tomllib.loads((ROOT / "Cargo.toml").read_text("utf-8"))["package"]["version"],
        "timestamp_utc": datetime.now(timezone.utc).isoformat(timespec="seconds"),
        "ok": False,
        "isolated_desktop": True,
        "simulated_pointer": True,
        "global_input": False,
        "real_desktop_capture": False,
        "tests": [],
    }
    try:
        check(result)
    except Exception as exc:
        result["error"] = str(exc)
        raise
    finally:
        output.write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(f"Verified {len(result['tests'])} tests. See {output} and floatbar.png.")


if __name__ == "__main__":
    main()
