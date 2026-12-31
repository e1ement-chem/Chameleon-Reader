import argparse
import hashlib
import json
import os
import subprocess
import sys
import tempfile
import time
import uuid
import zipfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import win32con as c
import win32event
import win32gui as gui
import win32process as proc
import win32service


def digest(f):
    with f.open("rb") as s:
        return hashlib.file_digest(s, "sha256").hexdigest()


os.chdir(Path(__file__).resolve().parents[1])
parser = argparse.ArgumentParser(
    description="Verify an extracted 1.0 portable package on a private desktop."
)
parser.add_argument("--dist", type=Path, default=Path("../dist"))
parser.add_argument("--report", default="archive-check")
options = parser.parse_args()
folder_name = "Chameleon-1.0"
dist = options.dist.resolve()
z = dist / (folder_name + "-Windows-x64.zip")
h = digest(z)
assert h == z.with_suffix(".sha256").read_text().split()[0]
with tempfile.TemporaryDirectory(prefix="变色龙 便携复测 ", dir=(dist.parent/"work").resolve()) as d:
    root = Path(d).resolve()
    with zipfile.ZipFile(z) as archive:
        items = archive.infolist()
        for i in items:
            assert (root / i.filename).resolve().is_relative_to(root) and i.filename.startswith(
                folder_name + "/"
            )
            p = Path(archive.extract(i, root))
            assert digest(p) == digest(dist / i.filename)
    exe = root / folder_name / "变色龙.exe"
    assert digest(exe) == digest(Path("target/release/chameleon.exe"))

    subprocess.run(
        [
            sys.executable,
            "-B",
            "-X",
            "utf8",
            "tools/fonts_pack.py",
            "--check",
            "--package",
            str(exe.parent),
        ],
        check=True,
    )
    for name in [
        "LICENSE","使用文档.html", "SoNovel/app.jar", "SoNovel/runtime/bin/java.exe", "SoNovel/LICENSE",
        "SoNovel/bridge/classes/Bridge.class", "SoNovel/SoNovel-1.12.1-source.zip", "SoNovel/rules/main.json",
    ]:
        assert (exe.parent / name).is_file(), name
    result = root / "自检.json"
    env = {
        k: v
        for k, v in os.environ.items()
        if not k.upper().startswith(("PYTHON", "VIRTUAL_ENV", "RUST", "ORT_", "CARGO"))
    }
    env["LOCALAPPDATA"] = d
    env["PATH"] = str(Path(os.environ["SystemRoot"]) / "System32")
    test = subprocess.run(
        [str(exe), "--self-test", str(result)],
        cwd=root,
        env=env,
        timeout=90,
        creationflags=subprocess.CREATE_NO_WINDOW,
        check=True,
    )
    report = json.loads(result.read_text("utf8"))
    assert report["ok"] and report["version"] == "1.0.1" and len(report["additional_checks"]) == 2

    assert [b["chapters"] for b in report["classics"]] == [100]
    assert report["epub_text"] and report["default_selected"] == 5 and report["auto_exact"] >= 0.99
    assert (report["bundled_families"], report["bundled_font_files"]) == (103, 204)

    def check(auto, desktop, name):
        startup = proc.STARTUPINFO()
        startup.lpDesktop = "WinSta0\\" + name
        profile = root / ("auto" if auto else "default")
        config = profile / "Chameleon"
        config.mkdir(parents=True)
        (config / "profile.json").write_text(
            json.dumps({"auto_samples": auto, "shortcuts": [""] * 7}), encoding="utf8"
        )
        logs = config / "logs"
        image = Path("target/diagnostic-sample.png").resolve()
        process, thread, pid, _ = proc.CreateProcess(
            None,
            subprocess.list2cmdline([str(exe), str(image)]),
            None,
            None,
            False,
            c.CREATE_NO_WINDOW,
            {**env, "LOCALAPPDATA": str(profile)},
            d,
            startup,
        )
        thread.Close()
        try:
            for i in range(200):
                if (logs / "matches.jsonl").exists() and (not auto or any(logs.glob("*.zip"))):
                    break
                time.sleep(0.1)
            time.sleep(0.4)
            window = gui.FindWindow(None, "变色龙")
            assert window and proc.GetWindowThreadProcessId(window)[1] == pid
            gui.PostMessage(window, c.WM_CLOSE, 0, 0)
            assert (
                win32event.WaitForSingleObject(process, 7000) == 0
                and proc.GetExitCodeProcess(process) == 0
            )
            data = json.loads((logs / "matches.jsonl").read_text("utf8"))
            assert "layout" in data["lines"][0] and all("text" not in r for r in data["lines"])
            assert data["low_count"] == 1 and data["lowest_row"] == 2 and data["version"] == "1.0.1"
            assert all("text" not in i for i in data["lines"])
            assert data["lines"][1]["enabled"] is True
            assert data["lines"][1]["preserve_reason"] is None and data["lines"][1]["approximate"]
            assert len(list(logs.glob("*.zip"))) == int(auto)
            if auto:
                (sample,) = logs.glob("*.zip")
                with zipfile.ZipFile(sample) as a:
                    assert a.testzip() is None
                    detail = json.loads(a.read("report.json"))
                    assert data["id"] == detail["id"]
                subprocess.run(
                    [sys.executable, "-X", "utf8", "tools/replay.py", str(sample)],
                    check=True,
                    timeout=60,
                )
            return dict(
                automatic=auto, zip_files=int(auto), lowest_row=2, match=data["lines"][1]["exact"]
            )
        finally:
            if win32event.WaitForSingleObject(process, 0) != 0:
                proc.TerminateProcess(process, 123)
                win32event.WaitForSingleObject(process, 3000)
            process.Close()

    def library(desktop, name, epub=False):
        startup = proc.STARTUPINFO()
        startup.lpDesktop = "WinSta0\\" + name
        profile = root / ("epub" if epub else "book")
        legacy = profile / "Anytext"
        legacy.mkdir(parents=True)
        (legacy / "rust.json").write_text(
            json.dumps({"auto_samples": True, "shortcuts": ["", "", "", "Ctrl+Alt+Shift+F24", "", ""]}),
            encoding="utf8",
        )
        config = profile / "Chameleon"
        novel = profile / "清晨的港湾.txt"
        novel.write_text(
            "第一章 试读\n" + ("只属于这本书的字符串，海边的风把窗户吹开了。" * 200), encoding="utf8"
        )
        if epub:
            novel = profile / "三章与空格 测试.EPUB"
            novel.write_bytes(Path("tests/reading/fixture.epub").read_bytes())
        pos = 0
        for first in [True, False]:
            command = [str(exe), str(novel)] if first else [str(exe)]
            process, thread, pid, _ = proc.CreateProcess(
                None,
                subprocess.list2cmdline(command),
                None,
                None,
                False,
                c.CREATE_NO_WINDOW,
                {**env, "LOCALAPPDATA": str(profile)},
                d,
                startup,
            )
            thread.Close()
            try:
                for _ in range(100):
                    window = gui.FindWindow(None, "变色龙")
                    host = gui.FindWindow(None, "变色龙 · 托盘")
                    if window and host and (config / "progress.json").exists():
                        break
                    time.sleep(0.1)
                assert (
                    window
                    and host
                    and all(proc.GetWindowThreadProcessId(h)[1] == pid for h in (window, host))
                )
                time.sleep(2)
                assert json.loads((config / "progress.json").read_text("utf8"))["offset"] == pos
                if first:
                    gui.PostMessage(host, c.WM_HOTKEY, 0x4A70 + 3, 0)
                    for _ in range(80):
                        time.sleep(0.1)
                        pos = json.loads((config / "progress.json").read_text("utf8"))["offset"]
                        if pos > 0:
                            break
                    assert pos > 0
                gui.PostMessage(window, c.WM_CLOSE, 0, 0)
                assert (
                    win32event.WaitForSingleObject(process, 7000) == 0
                    and proc.GetExitCodeProcess(process) == 0
                )
                raw = (config / "profile.json").read_text("utf8")
                prefs = json.loads(raw)
                assert (
                    prefs["last_book"] == prefs["shelf"][0]["key"]
                    and prefs["bookmarks"][prefs["last_book"]] == pos
                )
                assert "只属于这本书" not in raw and not prefs["auto_samples"]
                if epub:
                    assert prefs["shelf"][0]["len"] == len(
                        Path("tests/reading/fixture.txt").read_text("utf8")
                    )
                    assert prefs["shelf"][0]["title"] == novel.name
                assert len(prefs["shortcuts"]) == 14 and prefs["shortcuts"][3] == "Ctrl+Alt+Shift+F24"
            finally:
                if win32event.WaitForSingleObject(process, 0) != 0:
                    proc.TerminateProcess(process, 123)
                    win32event.WaitForSingleObject(process, 3000)
                process.Close()
        return dict(offset_after_restart=pos, auto_samples_opt_in=True, legacy_shortcuts_migrated=True)

    def reopen_builtin(name):
        profile = root / "builtin-book"
        config = profile / "Chameleon"
        config.mkdir(parents=True)
        key = "builtin-journey"
        location = 702305
        settings = {
            "shortcuts": [""] * 14,
            "last_book": key,
            "bookmarks": {key: location},
            "marks": {key: [135, location]},
        }
        (config / "profile.json").write_text(json.dumps(settings), encoding="utf8")
        startup = proc.STARTUPINFO()
        startup.lpDesktop = "WinSta0\\" + name
        process, thread, pid, _ = proc.CreateProcess(
            None,
            subprocess.list2cmdline([str(exe)]),
            None,
            None,
            False,
            c.CREATE_NO_WINDOW,
            {**env, "LOCALAPPDATA": str(profile)},
            d,
            startup,
        )
        thread.Close()
        try:
            for _ in range(140):
                window = gui.FindWindow(None, "变色龙")
                try:
                    progress = json.loads((config / "progress.json").read_text("utf8"))
                except (OSError, ValueError):
                    progress = {}
                if window and progress.get("key") == key and progress.get("offset") == location:
                    break
                time.sleep(0.1)
            assert window and proc.GetWindowThreadProcessId(window)[1] == pid
            assert progress["key"] == key and progress["offset"] == location
            gui.PostMessage(window, c.WM_CLOSE, 0, 0)
            assert (
                win32event.WaitForSingleObject(process, 9000) == 0
                and proc.GetExitCodeProcess(process) == 0
            )
            stored = json.loads((config / "profile.json").read_text("utf8"))
            assert stored["marks"][key] == [135, location] and stored["bookmarks"][key] == location
            return dict(restored_offset=location, bookmarks=2)
        finally:
            if win32event.WaitForSingleObject(process, 0) != 0:
                proc.TerminateProcess(process, 123)
                win32event.WaitForSingleObject(process, 3000)
            process.Close()

    name = "Chameleon-Diag-" + uuid.uuid4().hex
    desktop = win32service.CreateDesktop(name, 0, c.GENERIC_ALL, None)
    try:
        with ThreadPoolExecutor(1) as pool:
            pool.submit(desktop.SetThreadDesktop).result()
            builtin = pool.submit(reopen_builtin, name).result()
            shelf = pool.submit(library, desktop, name).result()
            epub = pool.submit(library, desktop, name, True).result()
            checks = [pool.submit(check, auto, desktop, name).result() for auto in [False, True]]
    finally:
        time.sleep(0.3)
        desktop.CloseDesktop()
    record = dict(
        archive=z.name,
        sha256=h,
        verified_files=len(items),
        exit_code=test.returncode,
        selftest=report,
        window_check=json.loads(Path("reports/window-check.json").read_text("utf8")),
        diagnostics=checks,
        library=shelf,
        builtin=builtin,
        epub=epub,
    )
    (Path("reports") / (options.report + ".json")).write_text(
        json.dumps(record, indent=2), encoding="utf8"
    )
    print(record)
