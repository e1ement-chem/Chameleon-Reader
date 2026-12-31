"""Replay a local 变色龙 diagnostic ZIP against the current Rust probe.

Build from rust/ with cargo build --release --locked --example probe, then
run python -X utf8 tools/replay.py <diagnostic.zip>. No package installation.
The output directory contains the supplied image and OCR text. Keep it private.
"""

from __future__ import annotations

import argparse
import json
import struct
import subprocess
import tempfile
import zipfile
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PROBE = ROOT / "target/release/examples/probe.exe"
OUTPUT = ROOT / "reports/replay"
MIB = 1 << 20


def require(ok, message):
    if not ok:
        raise ValueError(message)


def member(archive, name, limit):
    info = archive.getinfo(name)
    require(
        info.compress_type in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED) and not info.flag_bits & 1,
        f"{name} 压缩方式不支持或已加密",
    )
    require(0 < info.file_size <= limit, f"{name} 大小超限或内容为空")
    with archive.open(info) as stream:
        data = stream.read(limit + 1)
    require(len(data) == info.file_size, f"{name} 大小与目录不符")
    return data


def load_bundle(path):
    # Use only these two exact members. Never extract archive-provided filenames,
    # links, binaries, OCR sidecars or user metadata into the probe's directory.
    with path.open("rb") as file:
        require(file.seek(0, 2) <= 128 * MIB, "诊断包超过 128 MiB")
        with zipfile.ZipFile(file) as archive:
            names = set()
            require(len(archive.infolist()) <= 512, "诊断包成员太多")
            for entry in archive.infolist():
                key = entry.orig_filename.replace("\\", "/").casefold()
                require("\0" not in key and key not in names, "诊断包成员重名或名称无效")
                names.add(key)
            data = member(archive, "source.png", 48 * MIB)
            meta = json.loads(member(archive, "report.json", 8 * MIB).decode("utf-8-sig"))

    require(
        data.startswith(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")
        and len(data) >= 33
        and zlib.crc32(data[12:29]) == int.from_bytes(data[29:33], "big"),
        "PNG 头无效",
    )
    w, h = struct.unpack_from(">II", data, 16)
    require(
        0 < w <= 16384
        and 0 < h <= 16384
        and w * h <= 16_777_216
        and data[24] == 8
        and data[25] in (2, 6),
        "PNG 尺寸超限或格式不支持",
    )
    require(
        isinstance(meta, dict)
        and type(meta.get("schema")) is int
        and meta["schema"] == 1
        and meta.get("scope") in ("line", "selection")
        and type(meta.get("deep")) is bool,
        "诊断格式或版本不支持",
    )
    require(
        type(meta.get("width")) is int
        and type(meta.get("height")) is int
        and (w, h) == (meta["width"], meta["height"]),
        "报告与 PNG 尺寸不一致",
    )
    return data, meta


def rows(report, width, height, *, current=False):
    lines = report.get("lines")
    require(isinstance(lines, list) and len(lines) <= 2048, "行列表格式无效或超过 2048 行")
    result = []
    indices = set()
    for number, row in enumerate(lines, 1):
        require(isinstance(row, dict) and isinstance(row.get("ink"), dict), "行或文字框无效")
        index = number if current else row["index"]
        require(type(index) is int and 0 <= index < 1_000_000 and index not in indices, "行号无效或重复")
        indices.add(index)
        box = row["ink"]
        x, y, w, h = (box[k] for k in ("x", "y", "w", "h"))
        require(
            all(type(v) is int for v in (x, y, w, h))
            and 0 <= x < x + w <= width
            and 0 <= y < y + h <= height,
            f"行 {index} 的文字框超出截图范围",
        )
        score = row["exact"]
        require(
            score is None or (type(score) in (float, int) and 0 <= score <= 1),
            f"行 {index} 的匹配率无效",
        )
        require(isinstance(row.get("text"), str), f"行 {index} 的识别文字无效")
        if current and not row.get("positions"):
            score = None  # The fitter returns 0 when no glyph plan is available.
        result.append(dict(index=index, text=row["text"], exact=score, ink=box))
    return result


def overlap(a, b):
    """Return IoU for a plausible same-line intersection, or zero."""
    dy = min(a["y"] + a["h"], b["y"] + b["h"]) - max(a["y"], b["y"])
    if dy < 0.5 * min(a["h"], b["h"]):
        return 0
    dx = min(a["x"] + a["w"], b["x"] + b["w"]) - max(a["x"], b["x"])
    area_a, area_b = a["w"] * a["h"], b["w"] * b["h"]
    intersection = dx * dy
    if intersection < 0.5 * min(area_a, area_b):
        return 0
    return intersection / (area_a + area_b - intersection)


def compare(old, new):
    # Only compare unambiguous one-to-one overlaps. In particular, do not
    # award a split or merged line a score for a different set of pixels.
    count = [0] * len(new)
    candidates = []
    for before in old:
        best, n = (0, None), 0
        for j, after in enumerate(new):
            iou = overlap(before["ink"], after["ink"])
            if iou:
                count[j] += 1
                n += 1
                if iou > best[0]:
                    best = iou, j
        candidates.append((n, *best))
    used = set()
    for before, (n, iou, j) in zip(old, candidates):
        if n != 1 or iou < 0.45 or count[j] != 1:
            yield dict(status="missing", old=before, new=None, ambiguous=n > 0)
            continue
        used.add(j)
        after = new[j]
        a, b = before["exact"], after["exact"]
        yield dict(
            status="matched",
            old=before,
            new=after,
            iou=iou,
            text_changed=before["text"] != after["text"],
            delta_pp=None if a is None or b is None else round((b - a) * 100, 6),
        )
    for j, after in enumerate(new):
        if j not in used:
            yield dict(status="added", old=None, new=after, ambiguous=count[j] > 0)


def label(line):
    if line is None:
        return "—"
    score = "无拟合" if line["exact"] is None else f"{line['exact']:.3%}"
    return f"#{line['index']} {score}"


def replay(path):
    data, meta = load_bundle(path)
    w, h = meta["width"], meta["height"]
    old = rows(meta, w, h)
    require(PROBE.is_file(), "请先在 rust 目录执行 cargo build --release --locked --example probe")
    OUTPUT.mkdir(parents=True, exist_ok=True)
    out = Path(tempfile.mkdtemp(prefix="case-", dir=OUTPUT))
    print(f"本地复测目录 {out}")
    source = out / "source.png"
    source.write_bytes(data)
    args = [PROBE]
    if meta["deep"]:
        args.append("--deep")
    subprocess.run([*args, source], cwd=ROOT, check=True, stdout=subprocess.DEVNULL)
    probe = json.loads((out / "source.probe.json").read_text(encoding="utf-8"))
    new = rows(probe, w, h, current=True)
    comparisons = list(compare(old, new))
    result = dict(
        id=meta.get("id"),
        scope=meta["scope"],
        deep=meta["deep"],
        width=w,
        height=h,
        old_rows=len(old),
        new_rows=len(new),
        rows=comparisons,
    )
    (out / "comparison.json").write_text(
        json.dumps(result, ensure_ascii=False, indent=2, allow_nan=False), encoding="utf-8"
    )
    print(f"原记录 {len(old)} 行，复测 {len(new)} 行。按文字框对齐，分数为原文重绘匹配率。")
    if meta["scope"] == "line":
        print("单行截图缺少原选区的相邻行信息，复测可能受裁剪影响。")
    if len(comparisons) > 20:
        # Show discrepancies before unchanged rows, keeping the full order in JSON.
        comparisons.sort(
            key=lambda row: (
                row["status"] == "matched" and not row.get("text_changed"),
                row.get("delta_pp") == 0,
            )
        )
        print("优先显示有变化的行，完整对照请看 JSON。")
    for row in comparisons[:20]:
        status = {"matched": "对应", "missing": "漏检", "added": "新增"}[row["status"]]
        if row.get("ambiguous"):
            status = "待核对 · 可能拆行或合行"
        elif row.get("text_changed"):
            status += " · 文字有变化"
        print(f"{label(row['old'])} → {label(row['new'])}  {status}")
    print("查看 comparison.json、source.proof.png 和 source.diff.png。")
    return out


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="本地复测 变色龙 诊断包")
    parser.add_argument("bundle", type=Path, help="诊断 ZIP 文件")
    try:
        replay(parser.parse_args().bundle)
    except (
        OSError,
        ValueError,
        KeyError,
        RecursionError,
        zipfile.BadZipFile,
        zlib.error,
        subprocess.CalledProcessError,
    ) as exc:
        parser.exit(1, f"复测失败 · {exc}\n")
