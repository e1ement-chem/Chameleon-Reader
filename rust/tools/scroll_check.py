"""Check target tracking on synthetic frames and native clips on a private Win32 desktop."""

import argparse
import json
import msvcrt
import os
import re
import subprocess

import reattach_check as attach
import reattach_feedback
import win32con
import win32event
import win32process

# Also used by the optional browser fixture.
binary = attach.binary


def execute(exe, root, name, verbose=True):
    args = [
        str(exe),
        "--test-threads=1",
        "desktop::tracking::",
        "desktop::reader_window::motion::tests::",
        "desktop::reader_window::foreground_poll_is_due",
    ]
    environment = os.environ.copy()
    for key in ("APPDATA", "LOCALAPPDATA", "USERPROFILE", "HOME", "TEMP", "TMP"):
        environment[key] = str(root)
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
                raise TimeoutError("scroll checks")
            status = win32process.GetExitCodeProcess(child)
        finally:
            child.Close()
    text = transcript.read_text("utf8", errors="replace")
    if status or verbose:
        print(text)
    if status:
        raise RuntimeError(f"scroll test exit {status}")
    tests = re.findall(r"(?m)^test [\w:]+::(\w+) \.\.\. ok\s*$", text)
    if "foreground_poll_is_due_even_with_queued_messages" not in tests or len(tests) < 18:
        raise RuntimeError("missing tracking tests")
    return tests


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repeat", type=int, default=1, help="independent private desktop runs")
    args = parser.parse_args()
    if not 1 <= args.repeat <= 100:
        parser.error("--repeat must be between 1 and 100")
    report = attach.ROOT / "reports/scroll-check.json"
    report.parent.mkdir(exist_ok=True)
    rounds = []

    def test(name, folder, exe):
        checks = execute(exe, folder, name, not rounds)
        # Ignored native tests need a real host, controlled input and a
        # corresponding plan. Run the same fixture used by --motion.
        extra = reattach_feedback.run(name, folder, exe, False, motion=True)
        return {**extra, "tests": checks}

    for _ in range(args.repeat):
        attach.launch(test, report.name)
        result = json.loads(report.read_text("utf8"))
        assert result["ok"] and result["wheel_clip_verified"] and result["focus_resumed"]
        assert result["separate_pane_hides"] == result["fractional_repaint_hides"] == 0
        assert result["fractional_scrolls"] == 3
        focus = result["focus_cycles"]
        assert focus["same_hwnds"] and focus["native_repaired"] and focus["no_input"]
        rounds.append({
            "hide_ms": focus["hide_ms"],
            "show_ms": focus["show_ms"],
            "partial_matches": len(result["partial_matches"]),
            "ordinary_pointer_hides": result["ordinary_pointer_hides"],
            "test_executable_sha256": result["test_executable_sha256"],
        })
        print(f"Passed {len(rounds)}/{args.repeat}", flush=True)
    result["runs"] = rounds
    report.write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n", encoding="utf8")


if __name__ == "__main__":
    main()
