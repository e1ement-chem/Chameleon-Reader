"""Reproduce 1–2 pixel source drift with synthetic images and GDI on a private Win32 desktop."""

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
from PIL import Image, ImageDraw, ImageFont
from reattach_check import binary

PROJECT = Path(__file__).resolve().parents[1]


def execute(exe, root, name, verbose=True):
    args = [
        str(exe),
        "--include-ignored",
        "--test-threads=1",
        "desktop::guard::checks::",
    ]
    environment = {**os.environ, "CHAMELEON_OVERLAY_DESKTOP": name}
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
                raise TimeoutError("overlay checks")
            status = win32process.GetExitCodeProcess(child)
        finally:
            child.Close()
    text = transcript.read_text("utf8", errors="replace")
    if status or verbose:
        print(text)
    if status:
        raise RuntimeError(f"overlay test exit {status}")
    tests = re.findall(r"(?m)^test [\w:]+::(\w+) \.\.\. ok\s*$", text)
    if (
        "isolated_overlay_sequence" not in tests
        or "protect_only_local_ink_and_its_clean_background" not in tests
    ):
        raise RuntimeError("missing overlay tests")
    return dict(tests=tests, **json.loads((root / "overlay.json").read_text("utf8")))


def illustration(folder, stats):
    fonts = Path(os.environ["WINDIR"]) / "Fonts"

    def face(n, bold=False):
        return ImageFont.truetype(str(fonts / ("msyhbd.ttc" if bold else "msyh.ttc")), n)

    image = Image.new("RGB", (982, 964), "white")
    draw = ImageDraw.Draw(image)
    ink, muted, green = "#1f2531", "#5b6a76", "#05755e"

    def label(x, y, t, size=18, color=ink, bold=False):
        draw.text((x, y), t, font=face(size, bold), fill=color, anchor="lm")

    label(32, 42, "底层原字下移 1 像素", 31, ink, True)
    label(32, 83, "同一份换文图像 · 原始列表裁片放大 4 倍", 17, muted)
    label(687, 44, "102 DPI  /  100% 不透明", 19, green, True)
    draw.line((32, 110, 950, 110), fill="#dfe7e4", width=2)
    for i, (key, title, subtitle, amount, color) in enumerate(
        [
            ("legacy", "5.3", "仅覆盖变色像素", stats["before"], "#aa501b"),
            ("guarded", "5.4", "补齐原字笔画周边", stats["after"], green),
            ("reference", "参考图", "独立绘制的换文", None, muted),
        ]
    ):
        y = 124 + i * 260
        label(32, y + 57, title, 27, color, True)
        label(32, y + 101, subtitle, 17, muted)
        if amount is not None:
            label(32, y + 156, f"{amount:,} 个差异像素", 20, color, True)
        else:
            label(32, y + 156, "用作逐像素对照", 17, muted)
        with Image.open(folder / f"{key}.png") as frame:
            crop = frame.crop((6, 9, 186, 69)).resize((720, 240), Image.Resampling.NEAREST)
            image.paste(crop, (230, y))
    label(32, 933, "差异统计覆盖完整列表。底层位移由合成样本模拟，未截取用户桌面。", 17, muted)
    image.save(PROJECT / "reports/overlay-check.png", optimize=True)


def main():
    exe = binary()
    digest = hashlib.sha256(exe.read_bytes()).hexdigest()
    name = "ChameleonOverlayTest" + uuid.uuid4().hex
    desktop = win32service.CreateDesktop(name, 0, win32con.GENERIC_ALL, None)
    try:
        # The normal development loader resolves the bundled model and
        # runtime only for binaries located under rust/target.
        (PROJECT / "target").mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(prefix="private-overlay-", dir=PROJECT / "target") as tmp:
            folder = Path(tmp)
            copy = folder / "overlay-test.exe"
            copy.write_bytes(exe.read_bytes())
            if hashlib.sha256(copy.read_bytes()).hexdigest() != digest:
                raise RuntimeError("binary changed while staging")
            result = execute(copy, folder, name)
            sample = next(s for s in result["fixtures"] if s["label"] == "list-102")
            stats = next(e for e in sample["examples"] if e["dx"] == 0 and e["dy"] == 1)
            illustration(folder, stats)
    finally:
        for i in range(30):
            try:
                desktop.CloseDesktop()
                break
            except win32service.error as e:
                if i == 29 or e.winerror != 170:
                    raise
                time.sleep(0.08)

    def totals(group):
        return {
            key: sum(row[key] for row in group)
            for key in (
                "offset_count",
                "before_mismatches",
                "after_mismatches",
                "after_strong",
                "aligned_wrong",
            )
        }

    metrics = totals(result["fixtures"])
    detected = totals([result["real_pipeline"], *result["detected_lists"]])
    result.update(
        ok=not metrics["after_mismatches"]
        and not detected["after_mismatches"]
        and not result["unchanged_glyphs"]["after_mismatches"]
        and not any(
            row["background_minus_three"]["strong"]
            for row in [
                *result["fixtures"],
                *result["detected_lists"],
                result["real_pipeline"],
                result["unchanged_glyphs"],
            ]
        ),
        utc=datetime.now(timezone.utc).isoformat(timespec="seconds"),
        test_executable_sha256=digest,
        private_desktop=True,
        desktop_switched=False,
        global_input=False,
        user_screen_capture=False,
        synthetic_totals=metrics,
        detected_totals=detected,
        method="Nine controlled image pairs use original ink from independent text-free backgrounds. "
        "All integer translations from -2 to +2 pixels on both axes. The detected set runs OCR, "
        "actual erasure and auto rendering with all test rows enabled. The comparison target for "
        "each of these is the exact image sent by the reader before desktop composition. "
        "This isolates positioning and masking from OCR and font accuracy. Strong mismatch exceeds "
        "16 levels in any channel. Primary scores use full opacity. The 80% and changed-paper "
        "checks describe deliberate blending and background changes, not exact-match targets. "
        "Native upload checks inspect only the program's own BGRA before compositing. No system "
        "desktop screenshots, commercial application windows or user text.",
    )
    (PROJECT / "reports/overlay-check.json").write_text(
        json.dumps(result, indent=2, ensure_ascii=False) + "\n", encoding="utf8"
    )
    print(
        json.dumps(
            {k: result[k] for k in ["ok", "synthetic_totals", "detected_totals", "native"]}, indent=2
        )
    )
    if not result["ok"]:
        raise SystemExit("overlay residuals require review")


if __name__ == "__main__":
    main()
