"""Exercise the real Chameleon editor and its reader on a private Win32 desktop.

From the project root run .venv\\Scripts\\python.exe -X utf8 rust\\tools\\live_check.py
No desktop switching, global keyboard/mouse events or screen capture is used.
Each run starts with its own temporary profile and synthetic document.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import subprocess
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

PROJECT = Path(__file__).resolve().parents[1]
REPORT = PROJECT / "reports/live-check.json"
EXE = PROJECT / "target/release/examples/live_check.exe"


def build():
    subprocess.run(
        ["cargo", "build", "--release", "--locked", "--offline", "--example", "live_check"],
        cwd=PROJECT,
        check=True,
        creationflags=win32con.CREATE_NO_WINDOW,
    )


def prepare(name, root):
    profile = root / "Chameleon"
    profile.mkdir()
    (root / "session.txt").write_text(name, encoding="utf-8")
    # Never consume the defaults from a real desktop or rely on actual
    # keyboard presses. Only synthetic WM_HOTKEY messages are delivered.
    (profile / "profile.json").write_text(
        json.dumps(
            dict(
                shortcuts=[f"Ctrl+Alt+Shift+F{13 + i}" for i in range(12)] + ["",""],
                shortcuts_version=1,
                show_taskbar=True,
                reading=dict(auto=True, interval=1, tick_ms=100, characters_per_minute=1800),
                remember=True,
                toolbar=True,
                hover_only=False,
                auto_samples=False,
            )
        ),
        encoding="utf-8",
    )


def launch(name, root, *, reopen=False):
    profile = root / "Chameleon"
    startup = win32process.STARTUPINFO()
    startup.lpDesktop = "WinSta0\\" + name
    env = {
        **os.environ,
        "CHAMELEON_LIVE_DESKTOP": name,
        "LOCALAPPDATA": str(root),
        "APPDATA": str(root),
        "TEMP": str(root),
        "TMP": str(root),
    }
    started = time.perf_counter()
    process, thread, _, _ = win32process.CreateProcess(
        str(EXE),
        subprocess.list2cmdline([str(EXE)] + (["--reopen"] if reopen else [])),
        None,
        None,
        False,
        win32con.CREATE_NO_WINDOW,
        env,
        str(root),
        startup,
    )
    try:
        trace = root / "trace.txt"
        seen = len(trace.read_text(encoding="utf8").splitlines()) if reopen and trace.exists() else 0
        while win32event.WaitForSingleObject(process, 350) != win32event.WAIT_OBJECT_0:
            if trace.exists():
                messages = trace.read_text("utf-8", errors="replace").splitlines()
                for message in messages[seen:]:
                    print(message, flush=True)
                seen = len(messages)
            if time.perf_counter() - started > 100:
                # This handle belongs exclusively to the private test fixture.
                win32process.TerminateProcess(process, 124)
                win32event.WaitForSingleObject(process, 3000)
                raise TimeoutError("private editor timed out")
        status = win32process.GetExitCodeProcess(process)
        output = root / ("reopen.json" if reopen else "live.json")
        if status != 0 or not output.is_file():
            info = trace.read_text("utf-8", errors="replace") if trace.exists() else "no trace"
            raise RuntimeError(f"private editor exited with {status}\n{info}")
        data = json.loads(output.read_text("utf-8"))
        expected = 1 if reopen else 24
        if not data["ok"] or len(data["cases"]) != expected or not all(x["ok"] for x in data["cases"]):
            raise RuntimeError("missing private application test results")
        saved = json.loads((profile / "profile.json").read_text("utf8"))
        if (
            saved["bookmarks"]["builtin-journey"] != data["cases"][-1]["returned_offset"]
            or saved["bookmarks"]["builtin-journey"] <= 0
        ):
            raise RuntimeError("saved test bookmark differs from returned editor")
        if saved["shortcuts"][8] != "" or any(
            setting in saved["reading"]
            for setting in ("auto", "interval", "tick_ms", "characters_per_minute")
        ):
            raise RuntimeError("legacy automatic paging controls are still present")
        if (profile / "logs").is_dir() and any((profile / "logs").glob("*.zip")):
            raise RuntimeError("unexpected diagnostic capture")
        data.update(
            exit_code=status,
            profile_bookmark_verified=True,
            elapsed_ms=round((time.perf_counter() - started) * 1000),
        )
        return data
    finally:
        thread.Close()
        process.Close()


def run():
    name = "ChameleonLiveTest" + uuid.uuid4().hex
    with tempfile.TemporaryDirectory(prefix="chameleon-live-check-") as folder:
        desktop = win32service.CreateDesktop(name, 0, win32con.GENERIC_ALL, None)
        try:
            root = Path(folder)
            prepare(name, root)
            data = launch(name, root)
            again = launch(name, root, reopen=True)
            if data["cases"][-1]["returned_offset"] != again["cases"][0]["returned_offset"]:
                raise RuntimeError("nonzero progress not restored after process restart")
            data["reopen"] = again
            return data
        finally:
            for retry in range(30):
                try:
                    desktop.CloseDesktop()
                    break
                except win32service.error as error:
                    if error.winerror != 170 or retry == 29:
                        raise
                    time.sleep(0.08)


def summary(results):
    rows = [{case["case"]: case for case in session["cases"]} for session in results]
    return {
        "independent_profiles": len(results),
        "process_starts": 2 * len(results),
        "case_types": len(rows[0]) + 1,
        "placements": sorted({c["placement"] for c in rows[0].values()}),
        "input": "post messages only to verified own HWNDs on the private desktop",
        "shortcuts": "WM_HOTKEY slots from the real key map with temporary F13–F24 combinations",
        "first_window": "HWND visible, requested rectangle matched, next and previous validated. No display pixels read.",
        "rapid_cycles": sum(r["Rapid"]["open_close_cycles"] for r in rows),
        "gdi_deltas": [r["Rapid"]["gdi_delta"] for r in rows],
        "user_deltas": [r["Rapid"]["user_delta"] for r in rows],
        "wheel_offsets": {
            k: rows[0][k]["wheel_offsets"] for k in ["WheelPage", "WheelRow", "WheelSingle"]
        },
        "manual_offsets": [r["Manual"]["manual_offsets"] for r in rows],
        "legacy_idle_verified": all(r["Manual"]["legacy_idle_verified"] for r in rows),
        "idle_unchanged": all(r["Manual"]["idle_unchanged"] for r in rows),
        "reopened_offsets": [r["reopen"]["cases"][0]["progress"] for r in results],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--runs", type=int, choices=range(1, 11), default=1)
    parser.add_argument("--built", action="store_true", help="use an already-built private example")
    args = parser.parse_args()
    if not args.built:
        build()
    with EXE.open("rb") as exe:
        digest = hashlib.file_digest(exe, "sha256").hexdigest()
    version = tomllib.loads((PROJECT / "Cargo.toml").read_text("utf8"))["package"]["version"]
    results = []
    for _ in range(args.runs):
        observed = run()
        if observed["version"] != version:
            raise RuntimeError("example does not match Cargo.toml")
        with EXE.open("rb") as exe:
            if hashlib.file_digest(exe, "sha256").hexdigest() != digest:
                raise RuntimeError("test executable changed during the checks")
        results.append(observed)
    record = dict(
        ok=True,
        version=version,
        private_desktop=True,
        profile="temporary",
        capture=False,
        global_input=False,
        desktop_switched=False,
        observed_utc=datetime.now(timezone.utc).isoformat(timespec="seconds"),
        example_sha256=digest,
        summary=summary(results),
        passed_cases=sum(len(r["cases"]) + len(r["reopen"]["cases"]) for r in results),
        runs=results,
    )
    REPORT.parent.mkdir(exist_ok=True)
    REPORT.write_text(json.dumps(record, ensure_ascii=False, indent=2) + "\n", encoding="utf8")
    print(f"Passed {record['passed_cases']} application scenarios in {args.runs} sessions. {REPORT}")


if __name__ == "__main__":
    main()
