"""Real Win32 feedback, hover and late-result cases on a private test desktop.

The last case takes 65 seconds by design. No live user input or desktop capture.
"""

import argparse
import ctypes
import json
import os
import shutil
import time
from pathlib import Path

import reattach_check as attach
import scene_check as private
import win32api
import win32con as c
import win32gui as gui
from PIL import Image, ImageDraw, ImageFont, ImageWin

TEST = "desktop::reader_window::tracking_native::feedback::isolated_feedback"
OCR_TEST = "desktop::reader_window::tracking_native::feedback::isolated_ocr"
SIZE = (885, 863)


def manual():
    # Physical dimensions are fixed. Synthetic glyph spacing can be finer
    # than the four-way supersampling grid via accumulated fractional advances.
    scale = 4
    font = ImageFont.truetype(str(Path(os.environ["WINDIR"]) / "Fonts" / "msyh.ttc"), 17 * scale)
    page = Image.new("RGB", tuple(v * scale for v in SIZE), "white")
    d = ImageDraw.Draw(page)
    phrases = [
        "今早的第一班电车准时到站。我们沿着林荫路继续向前，路旁几家小店刚刚开门。",
        "新的观测记录已经整理完毕，观察员打算下午绕到湖的另一侧，再核实一次数据。",
        "周五的例会提前到上午九点，请大家带好各自的周报。会后一起讨论下周的排期。",
        "展览安排在第二层的北厅，沿右侧楼梯上去就能看到入口，入口处放有纸质地图。",
        "晨雨刚停，操场上已有几位慢跑的人。远处的长桥边停着一辆装满鲜花的小货车。",
    ]

    def line(x, y, text, spacing):
        for ch in text:
            d.text((round(x * scale), y * scale), ch, font=font, fill="#1f2329")
            x += font.getlength(ch) / scale + spacing

    for i in range(31):
        line(18, 10 + i * 27, f"{i + 1:02}  " + phrases[i % len(phrases)], (0.25, 0.3125)[i % 2])
    for n, i in enumerate([2, 11, 25]):
        line(785, 10 + i * 27, f"第{n + 1}节", 0.25)
    return page.resize(SIZE, Image.Resampling.LANCZOS)


def run(name, folder, exe, slow, ocr=False, motion=False):
    private.ensure_private(name)
    module = win32api.GetModuleHandle(None)
    scene = gui.WNDCLASS()
    scene.lpszClassName = "ChameleonPrivatePanel"
    scene.hInstance = module
    picture = None

    def event(h, m, w, l):
        if m == c.WM_PAINT and picture is not None:
            dc, ps = gui.BeginPaint(h)
            try:
                ImageWin.Dib(picture).draw(dc, gui.GetClientRect(h))
            finally:
                gui.EndPaint(h, ps)
            return 0
        return gui.DefWindowProc(h, m, w, l)

    base = manual()
    noise = base.point(lambda p: max(0, p - 2))
    caret = base.copy()
    ImageDraw.Draw(caret).rectangle((859, 202, 860, 220), fill="#18191b")
    changed = base.copy()
    changed.paste(base.crop((56, 280, 390, 306)), (56, 64))
    steps = [
        ("workbench", base),
        ("toolbar", base),
        ("quantization", noise),
        ("caret", caret),
        ("layout", changed),
    ]
    if slow:
        steps += [("timeout", base), ("recover", base)]
    if ocr:
        # Mirror a portable installation in this private fixture only.
        models = folder / "models"
        models.mkdir()
        for filename in (
            "ch_PP-OCRv5_rec_server.onnx",
            "PP-OCRv6_det_medium.onnx",
            "PP-OCRv6_rec_medium.onnx",
        ):
            shutil.copyfile(attach.ROOT.parent / "anytext" / "models69" / filename, models / filename)
        for filename in ("onnxruntime.dll", "onnxruntime_providers_shared.dll", "libSkiaSharp.dll"):
            shutil.copyfile(attach.ROOT / "runtime" / filename, folder / filename)
        steps = [("original", base), ("changed", changed)]
    if motion:
        def scroll(dx,dy):
            out=Image.new("RGB",SIZE,(222,234,242))
            out.paste(base,(dx,dy))
            return out
        displacements={f"pan{n}":delta for n,delta in enumerate([
            (-2,0),(5,0),(-310,0),(410,0),(0,2),(0,354),(0,-443),
            (-321,-297),(202,-114),(-171,228),(311,412),
        ])}
        highlighted=base.copy()
        ImageDraw.Draw(highlighted).rectangle((25,224,554,250),fill="#68a0dc")
        steps=[("pointer_hold",base),("away",base),("enter",base),("caret",caret),("tint",noise),
               ("static",base),("verify",base),("boss",base),("resume",base),
               ("typing",changed),("clear_row",base),("selection",highlighted),
               ("clear_row",base),("blur",base),("focus",base),
               ("cover",base),("uncover",base)]
        pane = base.copy()
        ImageDraw.Draw(pane).rectangle((738,254,871,355),fill="#4282b3")
        steps.extend([("pane_updates",pane),("static",base)])
        for tag, dx, dy, phase in [("pan_phase_y",0,-4,.25), ("pan_phase_x",16,0,.375),
                                   ("pan_phase_pane",0,18,.25)]:
            moving = pane if tag.endswith("pane") else base
            neighbour = moving.copy()
            neighbour.paste(moving, (-1, 0) if dx else (0, -1))
            sample = Image.blend(moving, neighbour, phase)
            if tag=="pan_phase_y":
                steps.extend([("fractional_repaint",sample),("static",base)])
            shifted = Image.new("RGB", SIZE, (222,234,242))
            shifted.paste(sample, (dx,dy))
            steps.extend([(tag, shifted),("restore",base)])
            displacements[tag]=(dx,dy)
        for dy in (3,27,91):
            steps.extend([("scroll",scroll(0,-dy)),("restore",base)])
        for tag, (dx,dy) in displacements.items():
            if tag.startswith("pan_phase"):continue
            steps.extend([(tag,scroll(dx,dy)),("restore",base)])
        steps.extend([("move",base),("shift",base),("resize",base),("resize_back",base),
                      ("other_content",Image.new("RGB",SIZE,"#ffffff")),("restore",base)])
        if win32api.GetSystemMetrics(c.SM_CXSCREEN)>=1536:
            steps.extend([("centered",base),("center_back",base),("trailing",base),("trailing_back",base)])
        if win32api.GetSystemMetrics(c.SM_CXSCREEN)>=2070:
            steps.extend([("duplicate",base),("restore",base)])
        steps.extend([("pan_glide",base),("restore",base)])
        if win32api.GetSystemMetrics(c.SM_CXSCREEN)>1810 and win32api.GetSystemMetrics(c.SM_CYSCREEN)>1240:
            steps.extend([("expand_for_pan",base),("jump",base),("jump_back",base),("shrink_after_pan",base)])
        steps.extend([("off_start",base),("off_resize",base),("off_return",base),("orphan",base)])
    scene.lpfnWndProc = event
    width, height = 1100, 948
    private.require(
        win32api.GetSystemMetrics(c.SM_CXSCREEN) > width + 16
        and win32api.GetSystemMetrics(c.SM_CYSCREEN) > height + 16,
        "Test desktop needs 1117 x 965 pixels",
    )
    gui.RegisterClass(scene)
    h = gui.CreateWindowEx(
        0, scene.lpszClassName, name + " hover", c.WS_POPUP, 8, 8, width, height, 0, 0, module, None
    )

    # An unrelated native popup overlapping only one strip of the reader.
    other = None
    if motion:
        other = gui.CreateWindowEx(c.WS_EX_NOACTIVATE, "STATIC", name+" other", c.WS_POPUP,
                                  170,100,256,58,0,0,module,None)

    def render(sample, x, y, *, at=(8,8), extent=None, duplicate=None):
        nonlocal picture
        private.ensure_private(name)
        size=extent or (width,height)
        picture = Image.new("RGB", size, (222, 234, 242))
        picture.paste(sample, (x, y))
        if duplicate:
            picture.paste(sample, duplicate)
        gui.SetWindowPos(h, c.HWND_TOP, *at, *size, c.SWP_SHOWWINDOW | c.SWP_NOACTIVATE)
        gui.InvalidateRect(h, None, True)
        gui.UpdateWindow(h)
        return attach.rect(x + at[0], y + at[1], *SIZE)

    try:
        original = render(base, 19, 21)
        plan = dict(
            hosts=[dict(hwnd=h, client=h, pid=os.getpid(), edge=False)],
            origin=original,
            steps=len(steps),
        )
        test=TEST.rsplit("::",1)[0]+"::isolated_motion" if motion else (OCR_TEST if ocr else TEST)
        with attach.controller(name, folder, exe, test, plan) as step:
            for i, (kind, sample) in enumerate(steps):
                if motion:
                    if kind == "pointer_hold":
                        def move_reader():
                            # The 626 x 103 capture keeps a changing badge
                            # transparent. Move only this test-owned HWND.
                            for color in ("#377adc", "#318f50", "#d65c42"):
                                during = base.copy()
                                ImageDraw.Draw(during).rectangle((480, 12, 605, 90), fill=color)
                                render(during, 19, 21)
                                time.sleep(.15)
                            render(base, 19, 21)
                            # Move more frequently than the reader timer.
                            # The HWND may move during a visibility check.
                            for tick in range(1, 181):
                                offset = 21 - abs(tick % 42 - 21)
                                gui.SetWindowPos(h, c.HWND_TOP, 8+offset*3, 8+offset*2,
                                                 width, height, c.SWP_NOACTIVATE)
                                time.sleep(.004)
                            gui.SetWindowPos(h, c.HWND_TOP, 8, 8, width, height, c.SWP_NOACTIVATE)
                        step(i, kind=kind, change=move_reader, timeout=12)
                        continue
                    if kind=="pan_glide":
                        def glide():
                            for tick in range(1,19):
                                render(scroll(15*tick,-12*tick),19,21)
                                time.sleep(.024)
                        r=attach.rect(27+15*18,29-12*18,*SIZE)
                        step(i,kind=kind,expected=r,change=glide,timeout=10)
                        continue
                    if kind in ("expand_for_pan","jump","jump_back"):
                        x,y=(585,330) if kind=="jump" else (19,21)
                        r=render(sample,x,y,extent=(1790,1220))
                    elif kind.startswith("pan") and kind in displacements:
                        x,y=displacements[kind]
                        r=render(sample,19,21)
                        r["x"]+=x
                        r["y"]+=y
                    elif kind=="scroll":
                        delta=[3,27,91][sum(k=="scroll" for k,_ in steps[:i])]
                        r=render(sample,19,21)
                        r["y"]-=delta
                    elif kind=="cover":
                        gui.SetWindowPos(other,c.HWND_TOPMOST,170,100,256,58,c.SWP_SHOWWINDOW | c.SWP_NOACTIVATE)
                        r=original
                    elif kind=="uncover":
                        gui.ShowWindow(other,c.SW_HIDE)
                        r=original
                    elif kind=="centered":
                        r=render(sample,219,21,extent=(1500,948))
                    elif kind=="trailing":
                        r=render(sample,419,21,extent=(1500,948))
                    elif kind=="duplicate":
                        r=render(sample,19,21,extent=(2050,948),duplicate=(969,21))
                    elif kind=="move":
                        r=render(sample,19,21,at=(16,15))
                    elif kind=="shift":
                        r=render(sample,87,52,at=(16,15))
                    elif kind in ("resize","off_resize"):
                        r=render(sample,65,33,at=(16,15),extent=(1040,920))
                    else:
                        r=render(sample,19,21)
                else:
                    r=original if kind=="original" else render(sample,46+i*19,61-5*i)
                step(i, kind=kind, expected=r, timeout=145 if ocr else (78 if kind == "timeout" else 10))
        return dict(
            **({"glide_frames":18} if motion else {}),
            fixture_size=SIZE,
            synthetic_rows=31,
            separate_labels=3,
            font="Microsoft YaHei",
            font_physical_px=17,
            tracking_px=[0.25, 0.3125],
            line_height_px=27,
            target_dpi=102,
            system_dpi_for_test=ctypes.windll.user32.GetDpiForWindow(h),
            fixture_description="In-memory self-authored physical pixel fixture. No system DPI change.",
            timeout_exercised=slow and not ocr,
            client_backend="Controlled Win32 client via SRCCOPY",
        )
    finally:
        if other:
            gui.DestroyWindow(other)
        gui.DestroyWindow(h)
        gui.UnregisterClass(scene.lpszClassName, module)


def describe_ocr_timings():
    # The common harness labels times for the simulated-layout suite.
    # This optional case measures the real OCR and presentation separately.
    path = attach.ROOT / "reports" / "reattach-ocr.json"
    report = json.loads(path.read_text(encoding="utf8"))
    report["search_time_scope"] = (
        "search_ms covers the manual search through the location proposal. "
        "layout_and_present_ms includes real changed_ocr_ms, adaptive layout, "
        "pixel assertions, mask checks and native upload. The extra candidate "
        "geometry check runs after the timed handoff."
    )
    path.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--motion",action="store_true",help="Check background motion and hover suspension")
    group.add_argument("--quick", action="store_true", help="Skip the real 65 second layout deadline")
    group.add_argument(
        "--ocr",
        action="store_true",
        help="Move and rewrite the private fixture, then rerun real offline OCR and adaptive layout",
    )
    args = parser.parse_args()
    attach.launch(
        lambda name, folder, exe: run(name,folder,exe,not args.quick and not args.motion,args.ocr,args.motion),
        "motion.json" if args.motion else "reattach-ocr.json"
        if args.ocr
        else ("reattach-feedback-quick.json" if args.quick else "reattach-feedback.json"),
    )
    if args.ocr:
        describe_ocr_timings()
