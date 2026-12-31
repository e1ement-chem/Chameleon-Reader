"""Isolated quick-read acceptance test. Only posts to the test application's own windows."""

import argparse
import ctypes
import hashlib
import json
import os
import shutil
import subprocess
import tempfile
import time
import uuid
import zipfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import win32con as c
import win32event as evt
import win32gui as gui
import win32process as proc
import win32service as desks

ROOT = Path(__file__).resolve().parents[1]


def use_desktop(desk, name):
    desk.SetThreadDesktop()
    assert ctypes.windll.user32.SetThreadDpiAwarenessContext(ctypes.c_void_p(-4))
    other = desks.OpenInputDesktop(0, False, c.DESKTOP_READOBJECTS)
    try:
        assert desks.GetUserObjectInformation(other, desks.UOI_NAME) != name
    finally:
        other.CloseDesktop()


def run(exe, name, root, protect, hover, large, cold, long_book, mode, conflict=False, diagnostic=None):
    # A private observer reserves one temporary F-key chord while the test
    # editor registers its own keys. Always release it, even on startup error.
    blocked = False
    user = ctypes.WinDLL("user32", use_last_error=True)

    def release():
        nonlocal blocked
        if blocked:
            assert user.UnregisterHotKey(None, 0x5462)
            blocked = False

    if conflict:
        assert user.RegisterHotKey(None, 0x5462, 0x4003, c.VK_F13)
        blocked = True
    try:
        return observe(
            exe,
            name,
            root,
            protect,
            hover,
            large,
            cold,
            long_book,
            mode,
            release if conflict else None,
            diagnostic,
        )
    finally:
        release()


def observe(exe, name, root, protect, hover, large, cold, long_book, mode, release, diagnostic):
    profile = root / "Chameleon"
    profile.mkdir()
    (root / "only-this-desktop.txt").write_text(name, encoding="utf8")
    # Match the production slots. Avoid consuming real user chords.
    if large:
        import reattach_feedback

        reattach_feedback.manual().save(root / "panel.png")
    review = mode == "review"
    resample = mode == "free"
    times = {}
    cfg = dict(
        shortcuts=[f"Ctrl+Shift+F{13 + i}" if i in (0, 2, 3, 6, 7, 10, 11) else "" for i in range(14)],
        last_book="builtin-journey",
        protect_capture=protect,
        track=False,
        reading=dict(wheel=False, reveal_tools_on_hover=False),
    )
    # Omit both review_first and hover_only for the normal first selection.
    cfg["shortcuts"][13] = "Ctrl+Shift+F12"
    if mode == "native":
        (root / "native-flow").touch()
        cfg["show_taskbar"] = hover
        cfg["track"] = True
        hover = False
    if hover:
        cfg["hover_only"] = True
    if resample:
        (root / "resample-test").touch()
        cfg["free"] = dict(opacity=65, auto_paper=False)
        cfg["bookmarks"] = {"builtin-journey": 5678}
    if review:
        cfg["review_first"] = True
        cfg["reading"].pop("reveal_tools_on_hover")
        cfg["reading"]["toolbar_on_hover"] = False
        (root / "review-test").touch()
    if diagnostic is not None:
        cfg["auto_samples"] = diagnostic
    if release is not None:
        cfg["shortcuts"][0] = "Ctrl+Alt+F13"
    if long_book:
        story = root / "长文导入测试.txt"
        block = ("雨后打开窗户，远处的山坡上泛起一片金黄。" * 20 + "\n").encode("utf-8")
        story.write_bytes(block * ((40 << 20) // len(block)))
        cfg.update(
            last_book="test-local-long",
            shelf=[{"title": "长文导入测试", "path": str(story), "key": "test-local-long", "len": 1}],
        )
    (profile / "profile.json").write_text(json.dumps(cfg), "utf8")
    startup = proc.STARTUPINFO()
    startup.lpDesktop = "WinSta0\\" + name
    env = dict(os.environ, LOCALAPPDATA=str(root), APPDATA=str(root), CHAMELEON_QUICK_TEST=name)
    launched = time.perf_counter()
    process, thread, pid, _ = proc.CreateProcess(
        str(exe),
        subprocess.list2cmdline([str(exe)]),
        None,
        None,
        False,
        c.CREATE_NO_WINDOW,
        env,
        str(root),
        startup,
    )
    thread.Close()
    count = 0
    private = True
    results = []
    editor = None

    def owned(title):
        h = gui.FindWindow(None, title)
        if h and proc.GetWindowThreadProcessId(h)[1] == pid:
            return h
        return None

    def visible(title):
        h = owned(title)
        return h if h and gui.IsWindowVisible(h) and not gui.IsIconic(h) else None

    def profile_data():
        # The app atomically replaces the file. Allow DELETE sharing while
        # reading and reopen if the old name is already being detached.
        import win32file as file

        for attempt in range(20):
            try:
                h = file.CreateFile(
                    str(profile / "profile.json"),
                    c.GENERIC_READ,
                    c.FILE_SHARE_READ | c.FILE_SHARE_WRITE | c.FILE_SHARE_DELETE,
                    None,
                    c.OPEN_EXISTING,
                    c.FILE_ATTRIBUTE_NORMAL,
                    None,
                )
                try:
                    return json.loads(file.ReadFile(h, file.GetFileSize(h))[1])
                finally:
                    h.Close()
            except file.error as exc:
                if exc.winerror not in (2, 5, 32) or attempt == 19:
                    raise
                time.sleep(0.01)

    def reading_input():
        h = gui.FindWindow("Chameleon.ReadingInput", None)
        if h and proc.GetWindowThreadProcessId(h)[1] == pid and gui.IsWindowVisible(h):
            return h

    title = "Chameleon · Quick probe"
    overlay = "变色龙 · 原位覆盖"
    progress = "变色龙 · 识别进度"
    free_limit = None

    def wait(label, fn, seconds=15):
        nonlocal count
        start = time.perf_counter()
        while time.perf_counter() - start < seconds:
            if evt.WaitForSingleObject(process, 0) == 0:
                raise RuntimeError(f"early exit at {label}")
            if private and editor:
                count += 1
                if gui.IsWindowVisible(editor) and not gui.IsIconic(editor):
                    raise RuntimeError(f"editor raised without request during {label}")
            if free_limit:
                assert not visible(overlay) and not visible(progress) and not reading_input()
                if visible(title):
                    left, top, right, bottom = gui.GetWindowRect(editor)
                    assert right - left <= free_limit[0] and bottom - top <= free_limit[1], (
                        label,
                        right - left,
                        bottom - top,
                        free_limit,
                    )
            result = fn()
            if result:
                results.append(label)
                return result
            time.sleep(0.008)
        if (profile / "logs/reattach.jsonl").exists():
            print((profile / "logs/reattach.jsonl").read_text("utf8")[-700:])
        status = [x.name for x in root.iterdir()]
        raise TimeoutError(
            f"{label} timeout, state {status}, editor={bool(visible(title))}, overlay={bool(visible(overlay))}"
        )

    def stable(label, duration=0.35):
        stop = time.monotonic() + duration
        wait(label, lambda: time.monotonic() > stop)

    def bar_rect(index):
        h = visible(progress)
        if not h:
            return
        style = gui.GetWindowLong(h, c.GWL_EXSTYLE)
        required = c.WS_EX_TRANSPARENT | c.WS_EX_TOOLWINDOW | c.WS_EX_LAYERED | c.WS_EX_NOACTIVATE
        assert style & required == required
        x, y, w, height = map(int, (root / f"capture-{index}").read_text("ascii").split())
        l, t, r, b = gui.GetWindowRect(h)
        assert x <= l < r <= x + w and y <= t < b <= y + height, (l, t, r, b, x, y, w, height)
        assert r - l < w and b - t < height
        return l, t, r, b

    def scan_done(index):
        try:
            return json.loads((root / f"finished-{index}").read_text("utf8"))
        except (FileNotFoundError, ValueError):
            return None

    def affinity(h):
        mode = ctypes.c_uint32()
        assert proc.GetWindowThreadProcessId(h)[1] == pid
        ok = ctypes.windll.user32.GetWindowDisplayAffinity(ctypes.c_void_p(h), ctypes.byref(mode))
        return mode.value if ok else None

    try:
        private = False
        editor = wait("initial_window", lambda: visible(title), 30)
        host = wait("initial_tray", lambda: owned("变色龙 · 托盘"), 30)
        if not cold:
            time.sleep(0.65)

        def key(n):
            assert proc.GetWindowThreadProcessId(host)[1] == pid
            gui.PostMessage(host, c.WM_HOTKEY, 0x4A70 + n, 0)

        def next_capture():
            return root / ("capture-" + str(len(list(root.glob("capture-*")))))

        if release is not None:
            key(0)
            stable("occupied_key_ignored", 0.45)
            assert visible(title) and not (root / "capture-0").exists()
            release()
            stable("unoccupied_key_retry", 7.4)
            assert visible(title) and not (root / "capture-0").exists()
        if review:

            def check_conceal(page):
                key(10)
                wait(page + "_invisible", lambda: not gui.IsWindowVisible(editor) and not visible(overlay))
                time.sleep(0.12)
                assert not gui.IsWindowVisible(editor) and not reading_input()
                key(10)
                wait(page + "_visible", lambda: visible(title))

            started = time.perf_counter()
            key(0)
            wait("selection", lambda: (root / "capture-0").exists())
            wait("selection_hides_editor", lambda: not visible(title))
            private = True
            rect = wait("progress_frame", lambda: bar_rect(0))
            progress_ms = round(1000 * (time.perf_counter() - started))
            assert not visible(overlay) and not visible(title)
            # The probe also asserts editor invisibility on every scan frame.
            private = False

            def reviewed():
                assert not visible(overlay)
                assert not (visible(title) and visible(progress))
                return visible(title)

            wait("workbench_after_full_scan", reviewed, 120)
            opened_ms = round(1000 * (time.perf_counter() - started))
            result = wait("first_scan_finished", lambda: scan_done(0))
            assert result["rows"] == 34 and not result["reader"] and result["editor"]
            wait("review_frame", lambda: (root / "review.png").exists(), 90)
            elapsed = round(1000 * (time.perf_counter() - started))
            assert int((root / "rows").read_text("ascii")) == 34
            measured = [
                tuple(map(int, line.split()))
                for line in (root / "progress.txt").read_text("ascii").splitlines()
            ]
            values = [a for a, n in measured if n == 34]
            assert values and values == sorted(values) and any(0 < a < 34 for a in values)
            assert not visible(overlay) and visible(title)
            check_conceal("workbench")
            (root / "accept").touch()
            wait("ctrl_enter_starts_reading", lambda: visible(overlay) and not visible(title))

            def read_profile():
                return profile_data()["reading"]

            def command(action):
                assert proc.GetWindowThreadProcessId(host)[1] == pid
                gui.PostMessage(host, c.WM_APP + 305, action, 0)

            wait("legacy_hover_restored", lambda: visible("变色龙 · 阅读工具栏"))
            command(25)  # A stale opacity command cannot fade a replacement layer.
            for cmd, k, value in [
                (23, "toolbar_pinned", True),
                (24, "step", "Row"),
                (24, "step", "Single"),
                (24, "step", "Page"),
            ]:
                command(cmd)
                wait("saved_" + k + "_" + str(value), lambda: read_profile().get(k) == value)
                assert visible(overlay) and not visible(title)
            assert read_profile()["opacity"] == 100
            results.append("no_opacity_in_replacement")
            assert read_profile()["reveal_tools_on_hover"]
            for action, page, quit_op in [(5, "prefs", "abort"), (16, "shelf", "abort")]:
                assert proc.GetWindowThreadProcessId(host)[1] == pid
                gui.PostMessage(host, c.WM_APP + 305, action, 0)
                wait(page + "_opened", lambda: visible(title) and (root / page).is_file())
                check_conceal(page)
                (root / quit_op).touch()
                wait(page + "_resumes", lambda: visible(overlay) and not visible(title))
            assert read_profile()["toolbar_pinned"]
            command(23)
            wait("saved_unpin", lambda: read_profile()["toolbar_pinned"] is False)
            key(10)
            wait(
                "reader_fully_hidden",
                lambda: not visible(overlay) and not gui.IsWindowVisible(editor) and not reading_input(),
            )
            key(13)
            wait(
                "return_to_home",
                lambda: visible(title) and visible(overlay) and (root / "at-home").exists(),
            )
            assert (root / "at-home").read_text("ascii") == "reading"
            key(0)
            wait("second_selection", lambda: (root / "capture-1").exists())
            wait("second_scan_hidden", lambda: not visible(title))
            private = True
            wait("second_progress", lambda: bar_rect(1))
            (root / "cancel-scan").touch()
            cancelled = wait("cancel_scan", lambda: scan_done(1), 45)
            assert cancelled["cancelled"] and cancelled["rows"] == 34 and not cancelled["editor"]
            assert not visible(overlay) and not visible(progress)
            stable("cancel_stays_hidden", 0.25)
            private = False
            key(13)
            wait("return_after_cancel", lambda: visible(title))
            key(11)
            assert evt.WaitForSingleObject(process, 15000) == 0 and proc.GetExitCodeProcess(process) == 0
            shutil.copyfile(root / "review.png", ROOT / "reports/capture-review.png")
            return dict(
                ok=True,
                events=results,
                progress=values,
                rows=34,
                selector_to_workbench_ms=opened_ms,
                progress_ms=progress_ms,
                progress_rect=rect,
                inline_only=True,
                cancel_hidden=True,
                full_ms=elapsed,
                previous_rows_after_cancel=cancelled["rows"],
                auto_started=False,
            )
        if resample:

            def pointer(x, y, wheel=False):
                if y == 21:
                    rail = wait("detached_toolbar", lambda: visible("变色龙 · 自由窗工具栏"))
                    assert gui.GetWindow(rail, c.GW_OWNER) == editor
                    left, top, right, bottom = gui.GetWindowRect(rail)
                    assert bottom == before[1] or top == before[3]
                    u = round(x * (right - left) / 489)
                    v = (bottom - top) // 2
                    packed = (v << 16) | u
                    gui.PostMessage(rail, c.WM_MOUSEMOVE, 0, packed)
                    time.sleep(.055)
                    if wheel:
                        gui.PostMessage(rail, c.WM_MOUSEWHEEL, 0xff880000, (((top+v)&65535)<<16) | ((left+u)&65535))
                    else:
                        gui.PostMessage(rail, c.WM_LBUTTONDOWN, c.MK_LBUTTON, packed)
                        gui.PostMessage(rail, c.WM_LBUTTONUP, 0, packed)
                    return
                # The style sheet remains in the private reading viewport.
                pending = root / "pointer-pending"
                pending.write_text(f"{x} {y}" + (" wheel" if wheel else ""), "ascii")
                pending.rename(root / "pointer")
                wait(
                    "wheel_dispatched" if wheel else "click_dispatched", lambda: not (root / "pointer").exists()
                )

            def current():
                return profile_data()["free"]

            wait("book_loaded", lambda: (root / "ready").exists())
            initial = json.loads((root / "ready").read_text("utf8"))
            (root / "free").touch()
            wait("f6_free_mode", lambda: (root / "free-opened").exists() and visible(title))
            stable("free_window_settled", 0.25)
            before = gui.GetWindowRect(editor)
            width = before[2] - before[0]
            height = before[3] - before[1]
            assert 4.35 < width / height < 4.62
            # Same 489-point width in both views. The style sheet now includes
            # a dedicated row for paging and toolbar visibility.
            style_height = round(width * 436 / 489)
            free_limit = (width + 4, style_height + 4)
            assert next_capture().name == "capture-0"
            (root / "delay").touch()
            pointer(326, 21)
            wait("resample_started", lambda: (root / "capture-0").is_file() and not visible(title))
            (root / "delay").unlink()
            wait("sampled", lambda: (root / "applied").exists() and visible(title), 60)
            score, sample = json.loads((root / "applied").read_text("utf8"))
            assert current()["style"] == sample and sample != initial["style"]
            assert current()["opacity"] == 65 and gui.GetWindowRect(editor) == before
            wait("score_expired", lambda: (root / "expired").exists())
            seconds = float((root / "expired").read_text("ascii"))
            assert 0.75 <= seconds <= 1.45, seconds
            pointer(294, 21)
            wait(
                "style_opened",
                lambda: abs(gui.GetWindowRect(editor)[3] - gui.GetWindowRect(editor)[1] - style_height) <= 4,
            )
            for x, y, field in [
                (215, 120, "size"),
                (456, 120, "weight"),
                (215, 162, "tracking"),
                (456, 162, "line_gap"),
            ]:

                def value():
                    style = current()["style"]
                    return style.get(field, style["face"].get(field))

                old = value()
                pointer(x, y)
                wait("change_" + field, lambda: value() > old)
            (root / "abort").touch()
            wait("style_closed", lambda: gui.GetWindowRect(editor) == before)
            pointer(360, 21, wheel=True)
            wait("opacity_to_60", lambda: current()["opacity"] == 60)
            (root / "abort").touch()
            wait("opacity_done", lambda: not (root / "abort").exists())
            saved = current()
            (root / "cancel-once").touch()
            pointer(326, 21)
            wait("cancel_requested", lambda: (root / "capture-1").exists())
            wait(
                "cancel_resumes",
                lambda: (
                    (root / "sample-cancelled").exists()
                    and visible(title)
                    and gui.GetWindowRect(editor) == before
                ),
            )
            restored, offset = json.loads((root / "sample-cancelled").read_text("utf8"))
            assert (
                current() == saved == restored
                and int((root / "free-opened").read_text("ascii")) == offset == 5678
            )
            key(10)
            wait("boss_hides_score", lambda: not gui.IsWindowVisible(editor))
            key(10)
            wait("boss_reopens_sampled_reader", lambda: visible(title) and gui.GetWindowRect(editor) == before)
            assert current() == saved
            key(11)
            assert evt.WaitForSingleObject(process, 12000) == 0 and proc.GetExitCodeProcess(process) == 0
            return dict(
                ok=True,
                events=results,
                mode="free",
                same_rect=True,
                window_rect=before,
                style_applied=True,
                sample_score=score,
                score_visible_seconds=round(seconds, 3),
                editor_not_raised=True,
                opacity=60,
                bookmark_after_cancel=offset,
                cancel_preserves_style=True,
            )
        start = time.perf_counter()
        ready_ms = round(1000 * (start - launched))
        key(7 if hover else 0)
        wait("selection_hides_editor", lambda: not visible(title))
        private = True
        wait("first_region", lambda: (root / "capture-0").exists())
        rect = wait("progress_frame", lambda: bar_rect(0))
        progress_ms = round(1000 * (time.perf_counter() - start))
        logs = profile / "logs"

        def first_page():
            h = owned(overlay) if hover else visible(overlay)
            if h:
                assert not visible(progress)
                if large:
                    # As soon as any text is shown, the entire crop must
                    # already have been recognized and recorded exactly once.
                    events = (logs / "matches.jsonl").read_text("utf8").splitlines()
                    assert len(events) == 1 and json.loads(events[0])["line_count"] == 34
                    assert not (logs / "opening.jsonl").exists()
            return h

        view = wait("automatic_reading", first_page, 120)
        elapsed = round(1000 * (time.perf_counter() - start))
        if mode == "native":
            # No messages are delivered to the hidden editor after selection.
            # A complete frame and its input surface must appear on their own.
            pad = wait("ready_without_click", reading_input)
            stable("first_stays_visible", 0.45)
            assert visible(overlay) and not visible(progress)
            initial_log = (logs / "matches.jsonl").read_bytes()
            assert len(initial_log.splitlines()) == 1
            # Simulate activation notifications only for this private window.
            # Neither them nor a taskbar shell restore imply an edit command.
            for i in range(4):
                gui.PostMessage(editor, c.WM_ACTIVATEAPP, 0, 0)
                gui.PostMessage(editor, c.WM_ACTIVATEAPP, 1, 0)
                if cfg["show_taskbar"]:
                    private=False
                    gui.PostMessage(editor,c.WM_SYSCOMMAND,c.SC_RESTORE,0)
                    wait("taskbar_home_visible",lambda:visible(title))
                    for _ in range(12):
                        time.sleep(.035)
                        assert visible(title), "restored home minimized again"
                    gui.PostMessage(editor,c.WM_SYSCOMMAND,c.SC_MINIMIZE,0)
                    wait("intentional_minimize",lambda:not visible(title))
                    private=True
                stable(f"switch_{i}_preserves_reader", 0.13)
                assert visible(overlay) == view and reading_input() == pad
                assert not visible(progress) and not visible(title)
            assert (logs / "matches.jsonl").read_bytes() == initial_log
            assert not (root / "capture-1").exists()
            gui.PostMessage(host, c.WM_APP + 305, 39, 0)
            wait("close_keeps_owner_hidden",lambda:not visible(overlay) and not reading_input())
            stable("closed_stays_in_background",0.55)
            assert not visible(title)
            private=False
            key(13)
            wait("request_home",lambda:visible(title))
            key(11)
            assert evt.WaitForSingleObject(process, 15000) == 0 and proc.GetExitCodeProcess(process) == 0
            return dict(native=True,events=results,taskbar=cfg["show_taskbar"],first_frame_ms=elapsed,progress_ms=progress_ms,
                        switches=4, same_reader_handles=True, extra_captures=0, extra_scans=0)
        finished = wait("all_rows_ready", lambda: scan_done(0))
        # open_reader transfers the document out of Editor, so the committed
        # diagnostic record is the source of the live reader's row count.
        row = json.loads((logs / "matches.jsonl").read_text("utf8").splitlines()[-1])
        assert finished["reader"] and not finished["editor"] and row["line_count"] > 0, finished
        assert not finished["cancelled"] and not finished["empty"], finished
        state = affinity(view)
        assert state is None or state == (17 if protect else 0), state
        assert gui.GetWindowLong(view, c.GWL_EXSTYLE) & c.WS_EX_TRANSPARENT
        if hover:
            wait("edit_first_after_selection", lambda: visible("变色龙 · 原位编辑"))
            key(7)
            wait("edit_first_done", lambda: not visible("变色龙 · 原位编辑"))
        stable("no_approval")
        assert not visible("变色龙 · 阅读工具栏")
        if not hover:
            pad = wait("reading_input", reading_input)
            assert gui.GetWindowLong(pad, c.GWL_EXSTYLE) & c.WS_EX_NOACTIVATE
            key(10)
            wait("boss_hide", lambda: not visible(overlay) and not reading_input())
            key(10)
            wait("boss_return", lambda: visible(overlay) and reading_input())
            key(7)
            wait("direct_edit", lambda: visible("变色龙 · 原位编辑") and not reading_input())
            outline = wait("edit_outline", lambda: visible("变色龙 · 选行标记"))
            tools = wait("edit_tools", lambda: visible("变色龙 · 行内工具"))
            for layer in (outline, tools):
                assert affinity(layer) == state
            key(7)
            wait("edit_done", lambda: not visible("变色龙 · 原位编辑") and reading_input())
            if large:
                assert row["line_count"] == 34
                assert all("text" not in r for r in row["lines"])
                times = dict(
                    id=row["id"],
                    rows=row["line_count"],
                    completed_ms=row["elapsed_ms"],
                    first_ready_ms=elapsed,
                    complete_at_first_frame=True,
                )
                if diagnostic is not None:
                    if diagnostic:
                        wait("archive_ready", lambda: len(list(logs.glob("Chameleon-auto-*.zip"))) == 1)
                    stable("no_partial_archives", 0.5)
                    archives = list(logs.glob("*.zip"))
                    assert len(archives) == int(diagnostic) and row["low_count"] > 0
                    if archives:
                        with zipfile.ZipFile(archives[0]) as z:
                            assert z.testzip() is None
                            info = json.loads(z.read("report.json"))
                            assert info["id"] == row["id"] and info["automatic"] and info["line_count"] == 34
                            from io import BytesIO

                            from PIL import Image

                            src = Image.open(BytesIO(z.read("source.png"))).convert("RGB")
                            assert src.tobytes() == Image.open(root / "panel.png").convert("RGB").tobytes()
                    times.update(archive_count=len(archives), auto_enabled=diagnostic, verified_rows=34)
                    assert visible(overlay)

                def offset():
                    try:
                        return json.loads((profile / "progress.json").read_text("utf8"))["offset"]
                    except (OSError, KeyError, ValueError):
                        return None

                key(3)
                first = wait("complete_turn", offset)
                key(2)
                wait("earlier_page_still_restores", lambda: offset() == 0)
                key(3)
                wait("same_page_end", lambda: offset() == first)
                times.update(full_page_end=first)
            cancelled = next_capture()
            (root / "cancel-once").write_text("cancel", "utf8")
            key(0)
            wait("cancel_preview", cancelled.exists)
            wait("restore_after_cancel", lambda: visible(overlay))
            (root / "cancel-once").unlink()
            # A normal reader follows its host. A scene chord must not
            # force a second scan or take down its verified input surface.
            restored = visible(overlay)
            prior_searches = (logs / "reattach.jsonl").exists()
            for _ in range(2):
                key(6)
                stable("scene_key_preserves_reader", 0.25)
                assert visible(overlay) == restored and not visible(title)
                assert not visible(progress)
            assert (logs / "reattach.jsonl").exists() == prior_searches
            marker = next_capture()
            key(0)
            wait("reselect", marker.exists)
            wait("resume_from_new_region", lambda: visible(overlay))
            # Deliver the same command as the close glyph, without interacting
            # with any window outside the isolated desktop.
            gui.PostMessage(host, c.WM_APP + 305, 39, 0)
            wait("reader_only_closed", lambda: not visible(overlay) and not reading_input())
            stable("closed_stays_in_background", 0.6)
            assert not visible(overlay) and not visible(title)
        else:
            assert not visible(overlay)
        private = False
        if hover:
            gui.PostMessage(host,c.WM_APP+305,7,0)
        else:
            gui.PostMessage(host,c.WM_APP+301,1,c.WM_LBUTTONUP)
        wait("explicit_return", lambda: visible(title) and not visible(overlay))
        marker = next_capture()
        (root / "delay").write_bytes(b"1")
        key(0)
        wait("new_capture_hidden", lambda: not visible(title))
        private = True
        wait("capture_in_progress", marker.exists)
        key(10)
        stable("boss_cancels_capture", 0.7)
        assert not visible(overlay)
        private = False
        key(10)
        wait("explicit_boss_resume", lambda: visible(title))
        (root / "delay").unlink()
        # Cancel after selection too. No delayed OCR result may relaunch
        # a hidden overlay after the boss key has returned control.
        if not hover:
            index = int(next_capture().name.split("-")[-1])
            (root / "other-scale").touch()
            key(0)
            wait("rescan_hidden", lambda: not visible(title))
            private = True
            wait("rescan_bar", lambda: bar_rect(index))
            key(10)
            wait("boss_hides_progress", lambda: not visible(progress), 2)
            stopped = wait("boss_cancels_recognition", lambda: scan_done(index), 45)
            assert stopped["cancelled"] and not stopped["editor"] and not stopped["reader"]
            assert not visible(overlay) and not reading_input()
            private = False
            key(10)
            wait("boss_restores_home", lambda: visible(title))
            (root / "other-scale").unlink()
        (root / "blank").touch()
        blank = int(next_capture().name.split("-")[-1])
        key(0)
        wait("empty_region_started", lambda: not visible(title))
        private = True
        wait("empty_region_bar", lambda: bar_rect(blank))
        miss = wait("empty_region_no_reader", lambda: scan_done(blank), 60)
        shown = time.perf_counter()
        assert miss["empty"] and not miss["editor"] and not miss["reader"]
        assert visible(progress) and not visible(overlay)
        wait("empty_tip_expired", lambda: not visible(progress))
        seconds = time.perf_counter() - shown
        assert 1.12 <= seconds <= 1.75, seconds
        assert not visible(overlay) and not reading_input()
        key(11)
        assert evt.WaitForSingleObject(process, 15000) == 0 and proc.GetExitCodeProcess(process) == 0
        if long_book:
            saved = profile_data()
            assert (
                saved["last_book"] not in ("builtin-journey", "test-local-long")
                and saved["shelf"][0]["len"] > 10_000_000
            )
        return dict(
            large=times,
            startup_ms=ready_ms,
            launch_to_first_ms=ready_ms + elapsed,
            first_frame_ms=elapsed,
            capture_preference=protect,
            affinity=state,
            hover=hover,
            events=results,
            hidden_observations=count,
            ok=True,
            inline_only=True,
            progress_ms=progress_ms,
            progress_rect=rect,
            rows=row["line_count"],
            blank_tip_seconds=round(seconds, 3),
        )
    except Exception:
        if (root / "panic.txt").exists():
            print((root / "panic.txt").read_text("utf8"))
        raise
    finally:
        if evt.WaitForSingleObject(process, 0) != 0:
            proc.TerminateProcess(process, 124)
            evt.WaitForSingleObject(process, 5000)
        process.Close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path)
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--native", action="store_true", help="Use the production winit app with synthetic crops")
    modes.add_argument(
        "--workbench",
        action="store_true",
        help="Review only after recognition, explicit start and in-place cancellation",
    )
    parser.add_argument("--runs", type=int, default=2)
    parser.add_argument("--large-runs", type=int, default=1)
    modes.add_argument(
        "--resample",
        action="store_true",
        help="F6, sample text into a free window, customize, cancel and restore",
    )
    parser.add_argument("--large", action="store_true")
    modes.add_argument(
        "--diagnostics",
        action="store_true",
        help="Compare opt-in and default archive policy on a 34-row selection",
    )
    parser.add_argument(
        "--append", action="store_true", help="Add measurements only for an identical executable and test mode"
    )
    parser.add_argument(
        "--conflict", action="store_true", help="Verify an unavailable shortcut and automatic retry"
    )
    parser.add_argument("--long-book", action="store_true", help="Resume a 40 MiB synthetic TXT during startup")
    parser.add_argument("--cold", action="store_true", help="Submit as soon as both application windows exist")
    parser.add_argument(
        "--prepare-sample",
        action="store_true",
        help="Write the synthetic page used by the first_frame bench and exit",
    )
    args = parser.parse_args()
    if args.prepare_sample:
        import reattach_feedback

        path = ROOT / "target/first-panel.png"
        path.parent.mkdir(exist_ok=True)
        reattach_feedback.manual().save(path)
        print(path)
        return
    mode = "review" if args.workbench else "free" if args.resample else "direct"
    if args.native:
        mode="native"
        args.runs=2
    if args.resample:
        if args.long_book or args.large or args.conflict:
            parser.error("--resample uses the built-in book and one ordinary selection")
        args.runs = 1
    if args.workbench:
        args.runs = args.large_runs = 1
        args.large = True
    if args.diagnostics:
        assert not (args.conflict or args.long_book or args.cold)
        args.runs = args.large_runs = 2
        args.large = True
    if args.conflict:
        assert not (args.long_book or args.large or args.cold)
        args.runs = 1
    exe = args.exe
    if not exe:
        subprocess.run(
            ["cargo", "build", "--offline", "--release", "--locked", "--example", "quick_flow"],
            cwd=ROOT,
            check=True,
        )
        exe = ROOT / "target/release/examples/quick_flow.exe"
    exe = exe.resolve(strict=True)
    runs = []
    assert 1 <= args.runs <= 40 and 1 <= args.large_runs <= 10
    # A single observer thread owns the private desktop for the whole suite.
    # Each iteration still has a fresh profile and reader process. Releasing and
    # immediately reopening desktop handles raced Win32 worker teardown.
    name = "ChameleonQuickTest" + uuid.uuid4().hex
    desk = desks.CreateDesktop(name, 0, c.GENERIC_ALL, None)
    try:
        with ThreadPoolExecutor(1) as pool:
            pool.submit(use_desktop, desk, name).result()
            for i in range(args.runs):
                with tempfile.TemporaryDirectory(prefix="quick-", dir=ROOT / "target") as tmp:
                    large = args.large and i < args.large_runs
                    result = pool.submit(
                        run,
                        exe,
                        name,
                        Path(tmp),
                        large or i % 2 == 0,
                        not large and i % 3 == 1,
                        large,
                        args.cold,
                        args.long_book,
                        mode,
                        args.conflict,
                        (i == 1) if args.diagnostics else None,
                    ).result()
                    print(result, flush=True)
                    runs.append(result)
    finally:
        for retry in range(30):
            try:
                desk.CloseDesktop()
                break
            except desks.error as error:
                if error.winerror != 170 or retry == 29:
                    raise
                time.sleep(0.08)
    info = dict(
        ok=bool(runs),
        mode=mode,
        private_desktop=True,
        foreground_changed_globally=False,
        capture="Synthetic crop via test selector. No interactive screen capture or injected global input.",
        scope=(
            "Synthetic egui input in a free window, real OCR, sample score in painted frames, saved style and bookmark."
            if args.resample
            else "Real hotkey dispatch, editor and OCR with native inline progress. Scan Esc is simulated via its cancellation token."
        ),
        sha256=hashlib.sha256(exe.read_bytes()).hexdigest(),
        runs=runs,
    )
    info["immediate_startup"] = args.cold
    info["long_book"] = args.long_book
    target = (
        "native-flow.json" if args.native else "resample-flow.json"
        if args.resample
        else "capture-flow.json"
        if args.workbench
        else "quick-diagnostic.json"
        if args.diagnostics
        else "quick-conflict.json"
        if args.conflict
        else "quick-long.json"
        if args.long_book
        else "quick-cold.json"
        if args.cold
        else "quick-flow.json"
    )
    path = ROOT / "reports" / target
    if args.append:
        previous = json.loads(path.read_text("utf8"))
        assert previous["ok"] and all(
            previous.get(key) == info[key] for key in ["sha256", "immediate_startup", "long_book", "mode"]
        )
        info["runs"] = previous["runs"] + info["runs"]
    path.write_text(json.dumps(info, indent=2), "utf8")


if __name__ == "__main__":
    main()
