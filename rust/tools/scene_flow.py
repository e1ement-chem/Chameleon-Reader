"""Run 1.0 scene integration on a separate, inactive Win32 desktop.

Every native host, crop, confirmation and profile belongs to this test. The
synthetic host and the fallback image provider use the identical RGB frames.
No switch to the input desktop, global input, or personal screen images.
"""

from __future__ import annotations

import hashlib
import json
import os
import subprocess
import sys
import tempfile
import time
import uuid
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone
from pathlib import Path

import scene_check as private
import win32api
import win32con as c
import win32event
import win32gui as gui
import win32process as proc
import win32service as desks
from PIL import Image, ImageWin

PROJECT = Path(__file__).resolve().parents[1]
REPORT = PROJECT / "reports/scene-flow.json"
EXE = PROJECT / "target/release/examples/scene_flow.exe"
BASE = (640, 288)
SLOT = (58, 46, 514, 186)
HOST = (24, 34, *BASE)
CLASS = "Chameleon.SceneFlow."
# The known target is for scoring and for scripted *manual* corrections only.
# "locate" receives the result of LayoutMemory::locate, never the ground truth.
WARM = [
    ("setup", HOST, SLOT, "save"),
    ("translate", (137, 92, *BASE), SLOT, "locate"),
    ("resize_125", (48, 74, 800, 360), (73, 58, 643, 233), "locate"),
    ("reflow", (34, 64, 844, 409), (288, 174, 514, 186), "locate"),
    ("changed_text", (34, 64, 844, 409), (201, 136, 514, 186), "locate"),
    ("duplicated_block", (40, 36, 704, 487), (58, 37, 514, 186), "cancel"),
    ("choose_second_block", (40, 36, 704, 487), (58, 264, 514, 186), "manual"),
    ("one_line_only", HOST, SLOT, "cancel"),
    ("panel_missing", HOST, SLOT, "cancel"),
    ("corner_occlusion", HOST, SLOT, "cancel"),
    ("thin_occlusion", HOST, SLOT, "cancel"),
    ("confirmed_thin_occlusion", HOST, SLOT, "manual"),
    ("clear_after_obstacle", HOST, SLOT, "locate"),
    ("one_pixel_occlusion", HOST, SLOT, "cancel"),
    ("target_region_gap", HOST, SLOT, "cancel"),
    ("layered_occlusion", HOST, SLOT, "cancel"),
    ("fully_transparent", HOST, SLOT, "locate"),
    ("region_opening", HOST, SLOT, "locate"),
    ("touching_boundary", HOST, SLOT, "locate"),
    ("second_same_app", HOST, SLOT, "locate"),
    ("prior_minimized", (135, 343, *BASE), SLOT, "reject"),
    ("minimized_only", HOST, SLOT, "reject"),
    ("changed_class", HOST, SLOT, "reject"),
    ("wrong_window_confirmation", HOST, SLOT, "other"),
    ("confirmed_blank", HOST, SLOT, "manual"),
    ("after_cancellation", (60, 95, *BASE), SLOT, "locate"),
]
COLD = [
    ("second_after_restart", HOST, SLOT, "reject"),
    ("restart_one_window", (60, 95, *BASE), SLOT, "locate"),
    ("rebind", (60, 95, 806, 374), (248, 102, 514, 186), "rebind"),
    ("after_rebind", (64, 113, 806, 374), (248, 102, 514, 186), "locate"),
    ("cancel_rebind", HOST, SLOT, "rebind_cancel"),
    ("after_rebind_cancel", (52, 81, 806, 374), (248, 102, 514, 186), "locate"),
]

# Use the identical private fixtures and saved profile, but have the example
# grant the host foreground status to exercise the unmodified Job::Locate
# queue. In automatic cases the picker always returns cancellation, so no
# externally computed answer can reach the restore decision.
WORKER = [
    (key, host, area, "automatic" if mode == "locate" else mode)
    for key, host, area, mode in WARM[1:]
    if key
    not in {
        "prior_minimized",
        "changed_class",
        "minimized_only",
        "second_same_app",
        "wrong_window_confirmation",
        "after_cancellation",
    }
]
WORKER += [
    ("moved_after_read", HOST, SLOT, "cancel"),
    ("moved_after_crop", HOST, SLOT, "late_block"),
    ("after_cancellation", (60, 95, *BASE), SLOT, "automatic"),
]

REBOUND = (248, 102, 514, 186)
LEGACY = [
    ("legacy_unobstructed", (38, 55, 806, 374), REBOUND, "legacy"),
    ("legacy_occlusion", (38, 55, 806, 374), REBOUND, "legacy_block"),
    ("legacy_scaled", (60, 64, 1008, 468), (310, 128, 643, 233), "legacy"),
    ("legacy_small", (37, 57, 322, 150), (99, 41, 205, 74), "reject"),
]


def record(path, data):
    stage = path.with_suffix(".writing")
    stage.write_text(json.dumps(data, ensure_ascii=False), encoding="utf-8")
    stage.replace(path)


def box(values):
    return dict(zip(("x", "y", "w", "h"), values, strict=True))


def draw(case):
    kind, (_, _, w, h), (x, y, a, b), _ = case
    image = Image.new("RGB", (w, h), (231, 239, 242))
    sample = "example_target.png" if kind == "changed_text" else "example.png"
    with Image.open(PROJECT / "assets" / sample) as src:
        body = src.convert("RGB")
    if kind in {"duplicated_block", "choose_second_block"}:
        image.paste(body, (58, 37))
        image.paste(body, (58, 264))
    elif kind in {"panel_missing", "confirmed_blank"}:
        image.paste((255, 255, 255), (x, y, x + a, y + b))
    elif kind == "one_line_only":
        image.paste(body.crop((0, 0, a, 44)), (x, y))
    else:
        image.paste(body.resize((a, b), Image.Resampling.NEAREST), (x, y))
    return image


class Window:
    def __init__(self, name):
        self.name = name
        self.image = Image.new("RGB", BASE, "white")
        self.instance = win32api.GetModuleHandle(None)
        self.paint_count = 0
        self.cls = gui.WNDCLASS()
        self.cls.hInstance = self.instance
        self.cls.lpszClassName = name
        self.cls.lpfnWndProc = self.event
        gui.RegisterClass(self.cls)
        self.items = set()

    def event(self, hwnd, msg, wp, lp):
        if msg == c.WM_ERASEBKGND:
            return 1
        if msg == c.WM_PAINT:
            dc, ps = gui.BeginPaint(hwnd)
            try:
                ImageWin.Dib(self.image).draw(dc, gui.GetClientRect(hwnd))
                self.paint_count += 1
            finally:
                gui.EndPaint(hwnd, ps)
            return 0
        return gui.DefWindowProc(hwnd, msg, wp, lp)

    def create(self, additional=0):
        hwnd = gui.CreateWindowEx(
            c.WS_EX_TOOLWINDOW | c.WS_EX_NOACTIVATE | c.WS_EX_TOPMOST | additional,
            self.name,
            "SYNTHETIC-TITLE-DO-NOT-STORE",
            c.WS_POPUP,
            0,
            0,
            *BASE,
            0,
            0,
            self.instance,
            None,
        )
        self.items.add(hwnd)
        return hwnd

    def place(self, hwnd, geometry, pixels):
        assert hwnd in self.items
        x, y, w, h = geometry
        assert pixels.size == (w, h)
        self.image = pixels
        before = self.paint_count
        if gui.IsIconic(hwnd):
            gui.ShowWindow(hwnd, c.SW_SHOWNOACTIVATE)
        gui.SetWindowPos(hwnd, c.HWND_TOPMOST, x, y, w, h, c.SWP_NOACTIVATE | c.SWP_SHOWWINDOW)
        gui.InvalidateRect(hwnd, None, True)
        gui.UpdateWindow(hwnd)
        private.wait_for(lambda: self.paint_count > before, "host did not receive WM_PAINT")
        assert gui.GetWindowRect(hwnd) == (x, y, x + w, y + h)
        assert gui.IsWindowVisible(hwnd) and not gui.IsIconic(hwnd)

    def cleanup(self):
        for hwnd in self.items:
            gui.DestroyWindow(hwnd)
        gui.UnregisterClass(self.name, self.instance)


def cut_out(hwnd, width, height, opening=None):
    import ctypes as ct

    create = ct.windll.gdi32.CreateRectRgn
    create.argtypes = [ct.c_int] * 4
    create.restype = ct.c_void_p
    combine = ct.windll.gdi32.CombineRgn
    combine.argtypes = [ct.c_void_p, ct.c_void_p, ct.c_void_p, ct.c_int]
    apply = ct.windll.user32.SetWindowRgn
    apply.argtypes = [ct.c_void_p, ct.c_void_p, ct.c_int]
    delete = ct.windll.gdi32.DeleteObject
    delete.argtypes = [ct.c_void_p]
    outer = create(0, 0, width, height)
    hole = create(*(opening if opening else (10, 10, width - 10, height - 10)))
    try:
        assert outer and hole and combine(outer, outer, hole, c.RGN_DIFF)
        assert apply(hwnd, outer, 1)
        outer = None
    finally:
        if outer:
            delete(outer)
        if hole:
            delete(hole)


def prepare_case(active, case, name, probe):
    private.ensure_private(name)
    main, other, a, b, block, layered, shaped = active
    kind, window, area, mode = case
    x, y, w, h = window
    left, top, aw, ah = area
    for hwnd in (b, block, layered, shaped):
        gui.ShowWindow(hwnd, c.SW_HIDE)
    gui.SetWindowRgn(a, 0, True)
    data = draw(case)
    if kind == "prior_minimized":
        main.place(a, HOST, draw(WARM[0]))
    else:
        main.place(a, window, data)
    if kind in {"second_same_app", "second_after_restart", "prior_minimized"}:
        main.place(b, (135, 343, *BASE), draw(WARM[0]))
    if kind in {"prior_minimized", "minimized_only"}:
        gui.ShowWindow(a, c.SW_SHOWMINNOACTIVE)
        private.wait_for(lambda: gui.IsIconic(a), "synthetic minimize failed")
    if kind == "changed_class":
        gui.ShowWindow(a, c.SW_HIDE)
        other.place(block, HOST, data)
    if kind == "wrong_window_confirmation":
        other.place(block, (135, 343, *BASE), draw(WARM[0]))
    if kind == "target_region_gap":
        gap = (left + 124, top + 40, left + 138, top + 61)
        cut_out(a, w, h, gap)
        data.paste((155, 165, 182), gap)
    if kind in {
        "corner_occlusion",
        "thin_occlusion",
        "confirmed_thin_occlusion",
        "one_pixel_occlusion",
        "legacy_occlusion",
    }:
        box_ = (left, top, 42, 20) if kind == "corner_occlusion" else (left + 10, top + 50, 330, 28)
        if kind == "one_pixel_occlusion":
            box_ = (left + 130, top + 53, 1, 12)
        bx, by, bw, bh = box_
        cover = Image.new("RGB", (bw, bh), (163, 171, 184))
        other.place(block, (x + bx, y + by, bw, bh), cover)
        data.paste(cover, (bx, by))
        assert gui.WindowFromPoint((x + bx + min(5, bw - 1), y + by + 5)) == block
    if kind == "touching_boundary":
        other.place(block, (x + left + aw, y + top, 21, ah), Image.new("RGB", (21, ah), "black"))
    if kind in {"layered_occlusion", "fully_transparent"}:
        alpha = 180 if kind == "layered_occlusion" else 0
        gui.SetLayeredWindowAttributes(layered, 0, alpha, c.LWA_ALPHA)
        cover = Image.new("RGB", (90, 21), "black")
        other.place(layered, (x + left + 80, y + top + 25, 90, 21), cover)
        if alpha:
            data.paste(cover, (left + 80, top + 25), Image.new("L", cover.size, alpha))
    if kind == "region_opening":
        w2, h2 = aw + 26, ah + 26
        other.place(shaped, (x + left - 13, y + top - 13, w2, h2), Image.new("RGB", (w2, h2), "black"))
        cut_out(shaped, w2, h2)
    expected = b if kind == "prior_minimized" else a
    center = x + left + aw // 2, y + top + ah // 2
    if mode != "reject":
        assert gui.WindowFromPoint(center) == expected, (kind, "target center")
    if kind == "setup":
        probe["bitblt_error"] = private.gdi_probe(a, center, name)
        assert probe["bitblt_error"] in (0, 5)
        probe["display_bounds"] = [
            win32api.GetSystemMetrics(c.SM_CXSCREEN),
            win32api.GetSystemMetrics(c.SM_CYSCREEN),
        ]
    meta = dict(
        id=kind,
        mode=mode,
        window=box(window),
        target=box(area),
        host_pid=os.getpid(),
        hwnd=expected,
        probe_error=probe["bitblt_error"],
        primary_hwnd=a,
    )
    if mode == "other":
        meta.update(other_hwnd=block, other_area=box((135 + 58, 343 + 46, 514, 186)))
    return data, meta


def run_stage(root, name, active, stage, plan, probe):
    batch = root / stage
    batch.mkdir()
    record(batch / "plan.json", dict(total=len(plan)))

    def publish(i):
        frame, meta = prepare_case(active, plan[i], name, probe)
        meta["worker"] = stage in ("worker","instant")
        frame.save(batch / f"{i}.png")
        record(batch / f"{i}.json", meta)

    publish(0)
    startup = proc.STARTUPINFO()
    startup.lpDesktop = "WinSta0\\" + name
    options = {
        **os.environ,
        "LOCALAPPDATA": str(root),
        "APPDATA": str(root),
        "TEMP": str(root),
        "TMP": str(root),
        "CHAMELEON_FLOW_DESKTOP": name,
    }
    child, thread, _, _ = proc.CreateProcess(
        str(EXE),
        subprocess.list2cmdline([str(EXE), stage]),
        None,
        None,
        False,
        c.CREATE_NO_WINDOW,
        options,
        str(root),
        startup,
    )
    thread.Close()
    outcomes = []
    try:
        for i, case in enumerate(plan):
            if i:
                publish(i)
            started = time.monotonic()
            while not (batch / f"{i}.done").is_file():
                if (
                    case[0].startswith("moved_after_")
                    and (root / f"{case[0]}.pending").exists()
                    and not (root / f"{case[0]}.done").exists()
                ):
                    private.ensure_private(name)
                    x, y, w, h = case[1]
                    active[0].place(active[2], (x + 20, y + 9, w, h), draw(case))
                    (root / f"{case[0]}.done").touch()
                if proc.GetExitCodeProcess(child) != 259:
                    raise RuntimeError(f"stopped during {case[0]}")
                if time.monotonic() - started > 40:
                    raise TimeoutError(f"window scenario {case[0]}")
                private.pump()
            entry = json.loads((batch / f"{i}.done").read_text("utf8"))
            outcomes.append(entry)
            print(
                case[0],
                "uses",
                entry.get("uses"),
                "decision",
                entry.get("decision"),
                "detected",
                entry.get("rows"),
                "score",
                entry.get("locator", {}).get("score") if entry.get("locator") else None,
                flush=True,
            )
        private.wait_for(lambda: win32event.WaitForSingleObject(child, 0) == 0, "window test exit", 8)
        assert proc.GetExitCodeProcess(child) == 0
    except Exception as error:
        detail = (root / "trace.txt").read_text("utf8") if (root / "trace.txt").exists() else ""
        raise RuntimeError(f"{error}\n{detail}") from error
    finally:
        if proc.GetExitCodeProcess(child) == 259:
            proc.TerminateProcess(child, 124)
            private.wait_for(lambda: win32event.WaitForSingleObject(child, 0) == 0, "child exit", 4)
        child.Close()
    return outcomes


def controller(desktop, name, instant=False):
    import ctypes

    desktop.SetThreadDesktop()
    private.ensure_private(name)
    ctx = ctypes.windll.user32.SetThreadDpiAwarenessContext
    ctx.argtypes = [ctypes.c_void_p]
    ctx.restype = ctypes.c_void_p
    assert ctx(-4)
    main = Window(CLASS + name)
    other = Window(CLASS + "Other." + name)
    active = (
        main,
        other,
        main.create(),
        main.create(),
        other.create(),
        other.create(c.WS_EX_LAYERED | c.WS_EX_TRANSPARENT),
        other.create(),
    )
    probe = {}
    try:
        with tempfile.TemporaryDirectory(prefix="chameleon-scene-flow-") as tmp:
            root = Path(tmp)
            (root / "session.txt").write_text(name, encoding="utf8")
            profile = root / "Chameleon"
            profile.mkdir()
            record(
                profile / "profile.json",
                dict(
                    remember=False,
                    auto_samples=False,
                    restore_direct=False,
                    shortcuts=["", "", "", "", "", "", "Ctrl+Shift+Alt+F22", "", "", ""],
                ),
            )
            if instant:
                cases=[WARM[0],
                    ("translate",(130,118,*BASE),SLOT,"instant"),
                    ("moved",(85,160,*BASE),SLOT,"mount"),
                    ("changed_text",(151,93,*BASE),SLOT,"skip"),
                    ("panel_missing",HOST,SLOT,"skip"),
                    ("one_line_only",HOST,SLOT,"skip"),
                    ("thin_occlusion",HOST,SLOT,"skip"),
                    ("restored",(182,124,*BASE),SLOT,"mount"),
                    ("multi_restore",(165,143,*BASE),SLOT,"mount")]
                data=run_stage(root,name,active,"instant",cases,probe)
                assert len(data)==len(cases) and data[0]["rename_verified"]
                assert data[-1]["decision"]=="reading" and len(data[-1]["bounded_requests"])==1
                passive=[row for row in data if row.get("auto")]
                assert len(passive)==len(cases)-2 and all(row["prior_scan_preserved"] for row in passive)
                assert all(len(row["bounded_requests"])<=1 for row in passive)
                return dict(ok=True,steps=data,probe=probe,clipped_auto_capture=True)
            warm = run_stage(root, name, active, "warm", WARM, probe)
            worker = run_stage(root, name, active, "worker", WORKER, probe)
            cold = run_stage(root, name, active, "cold", COLD, probe)
            # Restore the old persisted format in a fresh process. No
            # structural signature and no automatic-row flags were available.
            profile_file = profile / "profile.json"
            old = json.loads(profile_file.read_text("utf8"))
            (scene,) = old["scenes"]
            assert scene["place"]["area"] == box(REBOUND)
            scene.pop("structure")
            scene.pop("automatic_rows", None)
            record(profile_file, old)
            legacy = run_stage(root, name, active, "legacy", LEGACY, probe)
            assert not list(profile.rglob("*.zip"))
            time.sleep(0.25)
            return dict(warm=warm, worker=worker, cold=cold, legacy=legacy, probe=probe)
    finally:
        main.cleanup()
        other.cleanup()


def validate(results):
    """Score observed effects against the independent fixture plan."""
    issues = []
    counts = Counter()
    uses = 0
    saved = box(SLOT)
    total = passed = 0
    stages = {"warm": WARM, "worker": WORKER, "cold": COLD, "legacy": LEGACY}
    for stage, plan in stages.items():
        for case, entry in zip(plan, results[stage], strict=True):
            kind, (_, _, width, height), target, mode = case
            here = []
            total += 1
            outcome = entry.get("outcome", {})
            locator = entry.get("locator", {})
            captures = outcome.get("app_capture_requests", [])
            full = box((0, 0, width, height))

            def check(success, message):
                if not success:
                    here.append(message)

            if mode == "save":
                want = "saved"
            elif mode in {"locate", "rebind"} or kind == "choose_second_block":
                want = "confirmed"
            elif mode in {"automatic", "legacy"}:
                want = "restored"
            elif mode in {"cancel", "rebind_cancel"}:
                want = "cancelled"
            else:
                want = "rejected"
            check(entry["decision"] == want, f"expected {want}, observed {entry['decision']}")
            check(entry["id"] == kind, "wrong scenario")
            check(entry["saved_relative_rect"] == saved, "previous template changed")
            if mode == "save":
                check(entry["rows"] == entry["template_marks"] == 5, "incomplete template")
                check(entry["literal_dropped"] and entry["title_and_ocr_absent"], "template privacy")
                check(entry["scene_file_checked"], "profile was not inspected")
            else:
                here.extend(outcome["warnings"])
                check(outcome["previous_uses"] == uses, "prior usage not persisted")
                check(outcome["editor_restored"], "missing editor")
                if mode == "rebind":
                    saved = box(REBOUND)
                check(outcome["saved_relative_after"] == saved, "unexpected binding update")
                if want in {"confirmed", "restored"}:
                    uses += 1
                    check(entry["rows"] == 5, "missing detected rows")
                    check(outcome["current_policy_matched"], "incomplete restored policy")
                    check(outcome["same_owner_after_confirmation"], "different target window")
                    check(outcome["scene_active"], "template not active")
                    check(outcome["confirmed_relative_rect"] == box(target), "incorrect crop")
                    if len(outcome["line_policy"]) == 5:
                        t = outcome["line_policy"][1]
                        scaled = kind in {"resize_125", "legacy_scaled"}
                        check(
                            (t["limit"], t["dx"], t["dy"], t["width"])
                            == ((9, 5, 3, 360) if scaled else (9, 4, 2, 288)),
                            "line tuning",
                        )
                        mask = (534, 51, 45, 11) if scaled else (427, 41, 36, 9)
                        check(outcome["holes"] == [box(mask)], "mask transformation")
                else:
                    check(outcome["cancel_preserved_previous"], "document changed after cancellation")
                if stage == "worker":
                    direct = mode in {"automatic", "late_block"}
                    expected = [full] + ([box(target)] if direct else [])
                    check(captures == expected, "unexpected worker read sequence")
                    check(
                        outcome["app_requested_selector"] == (not direct),
                        "incorrect confirmation decision",
                    )
                    check(
                        outcome["window_moved_after_read"] == kind.startswith("moved_after_"),
                        "missing host motion after read",
                    )
                else:
                    check(outcome["simulated_foreground_grants"] == 0, "test grant outside worker batch")
                    if stage == "legacy":
                        expected = [box(target)] if mode == "legacy" else []
                        check(captures == expected, "unexpected legacy window read")
                    if not entry.get("foreground_client_available") and mode == "locate":
                        check(
                            outcome["app_requested_selector"] and not captures,
                            "missing foreground confirmation",
                        )
                if mode in {"automatic", "locate"}:
                    check(entry.get("exact_slot"), "locator did not return exact fixture bounds")
                    check(
                        entry.get("eligible_with_foreground"),
                        "fixture not eligible for automatic restore",
                    )
                if kind in {"duplicated_block", "choose_second_block"}:
                    check(locator["ambiguous"] and not locator["confident"], "ambiguous layout accepted")
                if kind in {
                    "thin_occlusion",
                    "one_pixel_occlusion",
                    "layered_occlusion",
                    "target_region_gap",
                }:
                    check(
                        entry["five_point_clear"] and not entry["candidate_clear"],
                        "occlusion not isolated from original five-point check",
                    )
                if kind in {"fully_transparent", "region_opening", "touching_boundary"}:
                    check(entry["candidate_clear"], "clear host falsely rejected")
            check(entry["uses"] == uses, "usage counter drift")
            counts[entry["decision"]] += 1
            entry["checks_passed"] = not here
            if here:
                issues.append(dict(stage=stage, id=kind, failures=here))
            else:
                passed += 1
    results.update(
        ok=not issues,
        issues=issues,
        summary=dict(
            total=total,
            passed=passed,
            cases_per_process={stage: len(plan) for stage, plan in stages.items()},
            decisions=dict(counts),
            worker_automatic=sum(x["decision"] == "restored" for x in results["worker"]),
            worker_asked_for_confirmation=sum(
                x["outcome"]["app_requested_selector"] for x in results["worker"]
            ),
            warm_cold_native_fallback=sum(
                x.get("outcome", {}).get("app_requested_selector", False)
                and x["mode"] not in {"rebind", "rebind_cancel"}
                for x in results["warm"] + results["cold"]
            ),
            successful_uses=uses,
        ),
    )


def main():
    if not __debug__:
        raise RuntimeError("Run with normal Python assertions enabled")
    subprocess.run(
        ["cargo", "build", "--release", "--locked", "--offline", "--example", "scene_flow"],
        check=True,
        cwd=PROJECT,
        creationflags=c.CREATE_NO_WINDOW,
    )
    name = "ChameleonSceneFlowTest" + uuid.uuid4().hex
    desktop = desks.CreateDesktop(name, 0, c.GENERIC_ALL, None)
    try:
        with ThreadPoolExecutor(max_workers=1) as pool:
            result = pool.submit(controller, desktop, name,"--instant" in sys.argv).result()
    finally:
        for n in range(30):
            try:
                desktop.CloseDesktop()
                break
            except desks.error as ex:
                if ex.winerror != 170 or n == 29:
                    raise
                time.sleep(0.08)
    with EXE.open("rb") as fp:
        digest = hashlib.file_digest(fp, "sha256").hexdigest()
    if "--instant" in sys.argv:
        result.update(example_sha256=digest,isolated_desktop=True,global_input=False,desktop_switched=False,
            real_desktop_capture=False,foreground_simulated=True,
            scope="Real editor and native reader; automatic activation event and foreground eligibility simulated. All test pixels originate from private fixtures.")
        REPORT.with_name("scene-instant.json").write_text(json.dumps(result,indent=2,ensure_ascii=False),"utf8")
        print("Silent restore passed")
        return
    result.update(
        utc=datetime.now(timezone.utc).isoformat(timespec="seconds"),
        example_sha256=digest,
        isolated_desktop=True,
        global_input=False,
        desktop_switched=False,
        real_desktop_capture=False,
        host="Real Win32 windows on a non-input desktop, painted from in-memory fixtures.",
        scope="Real editor startup, target binding, hotkey, projection, row policy and persistence. "
        "Synthetic client RGB replaces pixels when BitBlt is unavailable. "
        "Selector decisions are scripted, with no system mouse or keyboard events.",
        methods=dict(
            warm="Save with real HWND. Native foreground gate. For locate cases the scripted "
            "picker accepts the independent layout match only if confident and unobscured.",
            worker="Fresh process. The example alone grants foreground status to the verified "
            "private host for the real app's Locate worker queue. Automatic cases decline "
            "all picker requests. The expected fixture crop is never supplied to the worker.",
            cold="Fresh process. Native foreground gate, duplicate handling and manual rebind.",
            legacy="Fresh process. Remove layout signature and per-row flags to test old profiles. "
            "Real projection and full occlusion check without layout search.",
        ),
    )
    validate(result)
    REPORT.write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print("Scene report", REPORT)
    print(result["summary"])
    if result["issues"]:
        raise SystemExit(json.dumps(result["issues"], indent=2))


if __name__ == "__main__":
    main()
