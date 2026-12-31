"""Offline manual-reattachment tests using private Win32 windows, no system input."""

import ctypes
import hashlib
import json
import msvcrt
import os
import subprocess
import tempfile
import time
import uuid
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from datetime import datetime, timezone
from pathlib import Path

import scene_check as private
import win32api
import win32con as c
import win32event as ev
import win32gui as gui
import win32process as proc
import win32service as desks
from PIL import Image, ImageEnhance, ImageFilter, ImageWin

ROOT = Path(__file__).resolve().parents[1]
TEST = "desktop::reader_window::tracking_native::isolated_reattach"


def binary():
    result = subprocess.run(
        [
            "cargo",
            "test",
            "--release",
            "--offline",
            "--locked",
            "--lib",
            "--no-run",
            "--message-format=json",
        ],
        cwd=ROOT,
        stdout=subprocess.PIPE,
        encoding="utf8",
        creationflags=c.CREATE_NO_WINDOW,
    )
    candidates = []
    for line in result.stdout.splitlines():
        value = json.loads(line)
        if value["reason"] == "compiler-message":
            print(value["message"]["rendered"])
        if value["reason"] == "compiler-artifact" and value["profile"]["test"] and value["executable"]:
            candidates.append(Path(value["executable"]))
    result.check_returncode()
    (exe,) = candidates
    return exe


def publish(path, obj):
    tmp = path.with_suffix(".pending")
    tmp.write_text(json.dumps(obj, ensure_ascii=False), encoding="utf8")
    tmp.replace(path)


def environment(folder, name):
    env = {**os.environ, "CHAMELEON_ATTACH_TEST": name}
    for key in ("APPDATA", "LOCALAPPDATA", "HOME", "USERPROFILE", "TEMP", "TMP"):
        env[key] = str(folder)
    return env


@contextmanager
def controller(name, folder, exe, test, plan):
    private.ensure_private(name)
    publish(folder / "plan.json", plan)
    start = proc.STARTUPINFO()
    start.lpDesktop = "WinSta0\\" + name
    transcript = folder / "test.txt"
    with transcript.open("wb") as output, open(os.devnull, "rb") as empty:
        stdin, stdout = [msvcrt.get_osfhandle(f.fileno()) for f in (empty, output)]
        for handle in (stdin, stdout):
            os.set_handle_inheritable(handle, True)
        start.dwFlags |= c.STARTF_USESTDHANDLES
        start.hStdInput = stdin
        start.hStdOutput = start.hStdError = stdout
        args = subprocess.list2cmdline([str(exe), "--exact", "--include-ignored", test])
        child, thread, *_ = proc.CreateProcess(
            str(exe),
            args,
            None,
            None,
            True,
            c.CREATE_NO_WINDOW,
            environment(folder, name),
            str(folder),
            start,
        )
        thread.Close()

        def wait(filename, timeout=9):
            def ready():
                if (folder / filename).exists():
                    return True
                private.require(proc.GetExitCodeProcess(child) == 259, "reader test stopped")
                return False

            private.wait_for(ready, filename, timeout)

        def step(
            index,
            *,
            kind,
            case=None,
            expected=None,
            host=0,
            idle=None,
            motion=None,
            change=None,
            timeout=9,
        ):
            private.ensure_private(name)
            publish(
                folder / f"{index}.json",
                dict(kind=kind, case=case, expected=expected, host=host, idle=idle),
            )
            if motion:
                wait("moving.ready")
                motion()
                (folder / "moving.done").touch()
            if change:
                wait(f"{index}.waiting")
                change()
                publish(folder / f"{index}.changed.json", dict(kind="resumed", host=host))
            wait(f"{index}.ok", timeout)

        try:
            wait("ready")
            yield step
            private.wait_for(lambda: ev.WaitForSingleObject(child, 0) == 0, "reader exit", 8)
            private.require(
                proc.GetExitCodeProcess(child) == 0 and (folder / "result.json").exists(), "test failed"
            )
        except Exception:
            print(transcript.read_text("utf8", errors="replace"))
            raise
        finally:
            if proc.GetExitCodeProcess(child) == 259:
                proc.TerminateProcess(child, 123)
                ev.WaitForSingleObject(child, 3000)
            child.Close()


def rect(x, y, w=514, h=186):
    return dict(x=x, y=y, w=w, h=h)


@contextmanager
def private_folder():
    # Edge child processes can hold the last handle to a temporary file
    # briefly after the browser's job is closed. Retry our own unique
    # directory only, and surface persistent cleanup failures.
    directory = tempfile.TemporaryDirectory(prefix="chameleon-attach-")
    try:
        yield Path(directory.name)
    finally:
        for attempt in range(60):
            try:
                directory.cleanup()
                break
            except PermissionError:
                if attempt == 59:
                    raise
                time.sleep(0.1)


def launch(callback, report_name):
    exe = binary()
    token = "ChameleonAttachTest" + uuid.uuid4().hex
    desktop = desks.CreateDesktop(token, 0, c.GENERIC_ALL, None)

    def worker(folder, copy):
        desktop.SetThreadDesktop()
        private.ensure_private(token)
        dpi = ctypes.windll.user32.SetThreadDpiAwarenessContext
        dpi.argtypes = [ctypes.c_void_p]
        dpi.restype = ctypes.c_void_p
        private.require(dpi(-4), "DPI context unavailable")
        extra = callback(token, folder, copy)
        return {**json.loads((folder / "result.json").read_text("utf8")), **extra}

    try:
        with (
            private_folder() as folder,
            ThreadPoolExecutor(max_workers=1) as pool,
        ):
            (folder / "session.txt").write_text(token, encoding="utf8")
            copy = folder / "attach-test.exe"
            copy.write_bytes(exe.read_bytes())
            digest = hashlib.sha256(copy.read_bytes()).hexdigest()
            result = pool.submit(worker, folder, copy).result()
            time.sleep(0.25)
    finally:
        for i in range(40):
            try:
                desktop.CloseDesktop()
                break
            except desks.error as ex:
                if ex.winerror != 170 or i == 39:
                    raise
                time.sleep(0.07)
    result.update(
        utc=datetime.now(timezone.utc).isoformat(timespec="seconds"),
        test_executable_sha256=digest,
        isolated_desktop=True,
        user_screen_capture=False,
        desktop_switched=False,
        global_input=False,
        foreground_precondition_simulated=True,
        search_time_scope="elapsed_us covers command dispatch through location proposal. "
        "It excludes the simulated replacement layout and subsequent recheck.",
        limits="Same-size translation on the visible client only. Repeated candidates, "
        "large reflows, scaling, heavily changed or occluded regions may require reselection.",
        scope="The test composes the private desktop from test-owned ordinary visible client images. "
        "The real virtual display and visibility mask, reader thread, matcher, second check, "
        "window activation decision and command feedback are exercised. Foreground eligibility "
        "is simulated on the inactive desktop. No live user desktop was accessed.",
    )
    (ROOT / "reports" / report_name).write_text(
        json.dumps(result, indent=2, ensure_ascii=False) + "\n", encoding="utf8"
    )
    print(json.dumps(result, indent=2, ensure_ascii=False))


def gdi(name, folder, exe):
    module = win32api.GetModuleHandle(None)
    cls = gui.WNDCLASS()
    cls.lpszClassName = "ChameleonPrivatePanel"
    cls.hInstance = module
    pictures = {}

    def event(h, m, w, l):
        if m == c.WM_PAINT and h in pictures:
            dc, ps = gui.BeginPaint(h)
            try:
                ImageWin.Dib(pictures[h]).draw(dc, gui.GetClientRect(h))
            finally:
                gui.EndPaint(h, ps)
            return 0
        return gui.DefWindowProc(h, m, w, l)

    cls.lpfnWndProc = event
    gui.RegisterClass(cls)

    def create(i):
        return gui.CreateWindowEx(
            0, cls.lpszClassName, name + " " + str(i), c.WS_POPUP, 10, 10, 650, 425, 0, 0, module, None
        )

    a, b = create(1), create(2)
    cover = gui.CreateWindowEx(
        c.WS_EX_TOOLWINDOW | c.WS_EX_NOACTIVATE,
        "STATIC",
        name + " curtain",
        c.WS_POPUP,
        0,
        0,
        3,
        100,
        0,
        0,
        module,
        None,
    )
    offsets = {a: (70, 105), b: (845, 130)}
    if win32api.GetSystemMetrics(c.SM_CXSCREEN) < 1510:
        offsets[b] = (win32api.GetSystemMetrics(c.SM_CXSCREEN) - 650, 130)
        offsets[a] = (4, 105)
    with Image.open(ROOT / "assets/example.png") as img:
        data = img.convert("RGB")
    with Image.open(ROOT / "assets/example_target.png") as img:
        other = img.convert("RGB")
    rewrite = data.copy()
    rewrite.paste(other.crop((0, 17, 514, 49)), (0, 17))
    inserted = data.copy()
    inserted.paste(data.crop((114, 49, 390, 80)), (130, 49))
    inserted.paste(other.crop((114, 49, 130, 80)), (114, 49))
    deleted = data.copy()
    deleted.paste(data.crop((142, 80, 490, 111)), (96, 80))
    bumped = data.copy()
    bumped.paste(data.crop((0, 110, 390, 141)), (2, 113))
    darker = ImageEnhance.Brightness(data).enhance(0.92)
    softer = data.filter(ImageFilter.GaussianBlur(0.48))

    def draw(hwnd, pos=None, source=data):
        private.ensure_private(name)
        picture = Image.new("RGB", (650, 425), (226, 234, 239))
        if pos:
            picture.paste(source, pos)
        pictures[hwnd] = picture
        x, y = offsets[hwnd]
        gui.SetWindowPos(hwnd, c.HWND_TOP, x, y, 650, 425, c.SWP_SHOWWINDOW | c.SWP_NOACTIVATE)
        gui.InvalidateRect(hwnd, None, True)
        gui.UpdateWindow(hwnd)
        if pos:
            return rect(x + pos[0], y + pos[1])
        return None

    try:
        x0, y0 = offsets[a]
        private.require(offsets[b][0] >= x0 + 650, "At least 1304 horizontal pixels required")
        first = draw(a, (49, 144))
        draw(b)
        hosts = [dict(hwnd=h, client=h, pid=os.getpid(), edge=False) for h in (a, b)]
        with controller(name, folder, exe, TEST, dict(origin=first, hosts=hosts, steps=34)) as step:
            step(0, kind="match", expected=first, idle=first)
            shifted = draw(a, (111, 25))

            def scroll():
                for tick in range(120):
                    # Redraw the page beneath the reader without moving the
                    # actual host. A content-driven timer would chase it.
                    draw(a, (111, 25 + abs(60 - tick) * 3))
                    private.pump()
                draw(a, (111, 25))

            step(1, kind="match", expected=shifted, idle=first, motion=scroll)
            offsets[a] = (x0, y0 + 58)
            moved = draw(a, (111, 25))
            step(2, kind="match", expected=moved, idle=moved)
            draw(a)
            on_b = draw(b, (62, 112))
            step(3, kind="match", expected=on_b, host=1, idle=moved)
            draw(a, (68, 17))
            step(4, kind="duplicate", idle=on_b)
            draw(a)
            draw(b)
            step(5, kind="missing", idle=on_b)
            draw(a, (201, 270))
            step(6, kind="partial", idle=on_b)
            final = draw(a, (82, 185))
            gui.SetWindowPos(
                cover,
                c.HWND_TOPMOST,
                final["x"] + 108,
                final["y"] + 34,
                3,
                104,
                c.SWP_SHOWWINDOW | c.SWP_NOACTIVATE,
            )
            step(7, kind="obscured", idle=on_b)
            gui.ShowWindow(cover, c.SW_HIDE)
            step(8, kind="cancel", idle=on_b)
            step(9, kind="match", expected=final, idle=on_b)
            draw(b, (24, 31), rewrite)
            step(10, kind="duplicate", case="original_and_rewrite", idle=final)
            draw(b)
            draw(a, (87, 25), other)
            step(11, kind="unrelated", case="different_text_same_layout", idle=final)
            target = draw(a, (74, 85), rewrite)
            step(12, kind="cancel_pending", expected=target, idle=final)
            step(13, kind="boss_pending", expected=target)
            step(14, kind="change_again", expected=target, change=lambda: draw(a, (74, 85), other))
            draw(a, (74, 85), rewrite)

            def obscure():
                gui.SetWindowPos(
                    cover,
                    c.HWND_TOPMOST,
                    target["x"] + 101,
                    target["y"] + 13,
                    3,
                    128,
                    c.SWP_SHOWWINDOW | c.SWP_NOACTIVATE,
                )

            step(15, kind="occlude_late", expected=target, change=obscure)
            gui.ShowWindow(cover, c.SW_HIDE)
            step(16, kind="changed", case="rewrite_one_line", expected=target)
            step(17, kind="match", case="updated_image_becomes_reference", expected=target, idle=target)
            previous = target
            for i, (case, sample) in enumerate(
                [
                    ("restore_original", data),
                    ("insert", inserted),
                    ("undo_insert", data),
                    ("delete", deleted),
                    ("undo_delete", data),
                    ("nudge_2x3", bumped),
                    ("undo_nudge", data),
                    ("darken_8_percent", darker),
                    ("restore_brightness", data),
                    ("antialias_change", softer),
                    ("restore_sharpness", data),
                ],
                start=18,
            ):
                current = draw(a, (49 + i, 80 + i * 3), sample)
                step(i, kind="changed", case=case, expected=current, idle=previous)
                previous = current
            draw(a)
            last = draw(b, (88, 17), rewrite)
            step(
                29, kind="changed", case="cross_window_and_rewrite", expected=last, idle=previous, host=1
            )
            changed_back = draw(b, (113, 69), data)
            step(30, kind="bad_frame", expected=changed_back, host=1, idle=last)
            step(31, kind="changed", case="recover_after_bad_frame", expected=changed_back, host=1)
            shifted = data.transform(
                data.size,
                Image.Transform.AFFINE,
                (1, 0, -1 / 3, 0, 1, -1 / 3),
                resample=Image.Resampling.BILINEAR,
                fillcolor="white",
            )
            fractional = draw(b, (31, 117), shifted)
            step(
                32,
                kind="changed",
                case="subpixel_translation",
                expected=fractional,
                host=1,
                idle=changed_back,
            )
            plain = draw(b, (96, 109), data)
            step(
                33,
                kind="changed",
                case="restore_integer_pixels",
                expected=plain,
                host=1,
                idle=fractional,
            )
        return dict(
            owner_initially_unbound=True,
            idle_underlying_redraws=120,
            cross_window=True,
            window_translation=True,
            duplicate_refused=True,
            partial_refused=True,
            obstruction_refused=True,
            previous_binding_preserved=True,
            client_backend="private GDI windows via SRCCOPY",
        )
    finally:
        for h in (cover, b, a):
            gui.DestroyWindow(h)
        gui.UnregisterClass(cls.lpszClassName, module)


if __name__ == "__main__":
    launch(gdi, "reattach-check.json")
