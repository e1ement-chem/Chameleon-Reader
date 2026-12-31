"""Compare native replacement rasterization on controlled, non-private strings.

The four renders share pen coordinates. The independent Edge reference is
a high resolution *coverage* measurement. It is not an OCR or image-copy
score. No desktop capture or user application data is needed.
"""

import argparse
import base64
import hashlib
import io
import json
import subprocess
import tempfile
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFont

RUST = Path(__file__).resolve().parents[1]
FIXTURES = RUST / "tests" / "clarity"
METHODS = {"v4": "4.0 对照", "match": "原样匹配", "auto": "自动", "clear": "清晰去彩边"}
GROUPS = {
    "match": "原样对照",
    "scale": "字宽调整",
    "size": "字号与字体调整",
    "uncertain": "低分与缺失字体",
}


def read(path):
    return json.loads(path.read_text(encoding="utf-8"))


def digest(raw):
    return hashlib.sha256(raw).hexdigest()


def distance(a, b):
    costs = list(range(len(b) + 1))
    for i, char in enumerate(a):
        new = [i + 1]
        for j, other in enumerate(b):
            new.append(min(new[-1] + 1, costs[j + 1] + 1, costs[j] + int(char != other)))
        costs = new
    return costs[-1]


def score(rgb, coverage, paper, ink):
    delta = rgb.astype(np.int32) - np.array(paper, np.int32)
    vector = np.subtract(ink, paper, dtype=np.int32)
    norm = int(np.dot(vector, vector))
    dot = np.sum(delta * vector, axis=2)
    opacity = dot / norm
    # Compare the integer numerator at the eight-level boundary, so the
    # report's highlighted pixels exactly agree with the Python totals.
    residue = np.max(np.abs(delta * norm - dot[:, :, None] * vector), axis=2)
    u = (np.clip(opacity, 0, 1) * 255).round().astype(np.int32)
    actual = np.any(delta != 0, axis=2)
    ref = coverage.astype(np.int32)
    around = np.zeros(ref.shape, dtype=np.uint8)
    support = np.zeros(ref.shape, dtype=bool)
    # Count ink pixels outside a one-pixel neighbourhood of the independent
    # outline, and weak singletons with no other non-paper neighbours.
    a = np.pad(actual, 1)
    b = np.pad(ref > 0, 1)
    for y in range(3):
        for x in range(3):
            win = np.s_[y : y + ref.shape[0], x : x + ref.shape[1]]
            if (y, x) != (1, 1):
                around += a[win]
            support |= b[win]
    halo = int(np.count_nonzero((u > 4) & ~support))
    isolated = int(np.count_nonzero(actual & (u <= 8) & (around == 0)))
    return dict(
        ink=int(actual.sum()),
        reference_coverage=int(ref.sum()),
        rendered_coverage=int(u.sum()),
        absolute_error=int(np.abs(ref - u).sum()),
        square_sum=int((u.astype(np.int64) ** 2).sum()),
        fringe_pixels=int((residue > 8 * norm).sum()),
        max_fringe=float(residue.max() / norm),
        outside_pixels=halo,
        isolated_weak_pixels=isolated,
    )


def aggregate(stats):
    result = {
        key: sum(row[key] for row in stats)
        for key in stats[0]
        if key not in ("max_fringe", "weight_ratio", "saturation", "coverage_error", "fringe_ratio")
    }
    result["max_fringe"] = max(row["max_fringe"] for row in stats)
    result["fringe_ratio"] = result["fringe_pixels"] / max(result["ink"], 1)
    result["coverage_error"] = result["absolute_error"] / max(result["reference_coverage"], 1)
    result["weight_ratio"] = result["rendered_coverage"] / max(result["reference_coverage"], 1)
    result["saturation"] = result["square_sum"] / max(255 * result["rendered_coverage"], 1)
    return result


def analyze(cases, layout, images, oracle):
    h = layout["height"]
    rows = []
    for i, (case, record) in enumerate(zip(cases, layout["rows"], strict=True)):
        key = case["id"]
        if key != record["id"]:
            raise ValueError(f"renderer changed the sample order at {key}")
        b = (0, i * h, layout["width"], (i + 1) * h)
        coverage = np.array(oracle.crop(b))
        tiles = {name: np.array(image.crop(b)) for name, image in images.items()}
        results = {}
        for name, tile in tiles.items():
            metrics = score(tile, coverage, case["paper"], case["ink"])
            metrics["changed_from_v4"] = int((tiles["v4"] != tile).any(axis=2).sum())
            metrics["ocr_edits"] = distance(case["text"], record["ocr"][name])
            metrics["ocr_exact"] = int(metrics["ocr_edits"] == 0)
            metrics["characters"] = len(case["text"])
            results[name] = aggregate([metrics])
        rows.append(dict(id=key, group=case["group"], source_fit=record["proof"], results=results))

    def summarize(subset):
        return {k: aggregate([r["results"][k] for r in subset]) for k in METHODS}

    all_rows = summarize(rows)
    groups = {g: summarize([r for r in rows if r["group"] == g]) for g in GROUPS}
    checks = dict(
        diagnostics_unchanged=layout["diagnostics_unchanged"],
        trusted_auto_identical_to_v4=groups["match"]["auto"]["changed_from_v4"] == 0,
        unscaled_match_identical_to_v4=all(
            r["results"]["match"]["changed_from_v4"] == 0 for r in rows if r["group"] != "scale"
        ),
        neutral_edges=all_rows["clear"]["fringe_pixels"] == 0,
        scaled_error_reduced=groups["scale"]["auto"]["coverage_error"]
        < groups["scale"]["v4"]["coverage_error"],
        no_new_weak_singletons=all_rows["clear"]["isolated_weak_pixels"]
        <= all_rows["v4"]["isolated_weak_pixels"],
        ocr_not_worse=all_rows["auto"]["ocr_edits"] <= all_rows["v4"]["ocr_edits"],
    )
    return dict(
        ok=all(checks.values()),
        checks=checks,
        samples=len(rows),
        summary=all_rows,
        groups=groups,
        cases=rows,
        scope="Synthetic replacement strings, known fonts and pen positions. The OCR test reads the rendered output.",
        metric_notes={
            "coverage_error": "Sum of absolute 8-bit coverage errors / sum of Edge 8x reference coverage. Lower is better.",
            "fringe_pixels": "Pixels farther than 8 RGB levels in any channel from the paper-to-ink colour line.",
            "outside_pixels": "Coverage above 4/255 beyond a 1-pixel neighbourhood of the vector reference.",
            "isolated_weak_pixels": "Non-paper pixels at most 8/255 opaque with eight paper neighbours.",
            "ocr_exact": "Whole lines reproduced literally by offline OCR from the actual replacement bitmap.",
        },
    )


def poster(dest, cases, layout, result, images):
    """Native crops plus nearest-neighbour details, without resizing a row."""
    from os import environ

    win = Path(environ.get("WINDIR", "C:/Windows")) / "Fonts"
    fonts = {}
    fg, soft, green = "#14243b", "#546981", "#007966"
    width, height = 1550, 1190
    image = Image.new("RGB", (width, height), "#f1f5f9")
    pen = ImageDraw.Draw(image)

    def text(x, y, message, size=21, color=fg, bold=False):
        if (size, bold) not in fonts:
            fonts[size, bold] = ImageFont.truetype(
                str(win / ("msyhbd.ttc" if bold else "msyh.ttc")), size
            )
        pen.text((x, y), str(message), color, fonts[size, bold])

    pen.rectangle((0, 0, width, 146), fill="#102039")
    text(36, 19, "变色龙   /   换文清晰度对照", 36, "#f9fcff", True)
    text(38, 86, "同一位置、文字与字色。每格上方是原始像素，下方是同一局部的 4 倍放大。", 21, "#cddceb")
    info = result["summary"]
    text(1014, 21, "自动模式回读整行", 19, "#bbcfdf")
    text(1014, 57, f"{info['auto']['ocr_exact']} / {len(cases)}", 34, "#6ee5ce", True)
    text(1270, 21, "清晰模式彩边像素", 19, "#bbcfdf")
    text(1270, 57, f"{info['clear']['fringe_pixels']:,}", 34, "#6ee5ce", True)
    x0, stride = 208, 329
    for col, (key, label) in enumerate(METHODS.items()):
        text(x0 + col * stride + 14, 166, label, 22, green if key in ("clear", "auto") else fg, True)

    picks = [
        ("match-04", "原样对照", "15 px"),
        ("scale-04", "压缩字宽", "75%"),
        ("scale-11", "拉宽字形", "160%"),
        ("size-04", "微调字号", "16.125 px"),
        ("uncertain-03", "低分拟合", "估计字族有误"),
        ("scale-23", "彩色文字", "137%"),
    ]
    for pos, (code, title, remark) in enumerate(picks):
        i = next(j for j, c in enumerate(cases) if c["id"] == code)
        c, row = cases[i], layout["rows"][i]
        top = 212 + pos * 148
        text(34, top + 35, title, 22, fg, True)
        text(34, top + 74, remark, 19, soft)
        pitch = row["size"] * c["percent"] / 100
        pens = list(row["pens"]) + [row["pens"][-1] + pitch]
        baseline = i * layout["height"] + row["baseline"]
        for col, key in enumerate(METHODS):
            x = x0 + col * stride
            pen.rounded_rectangle(
                (x, top, x + 318, top + 137), radius=10, fill="#ffffff", outline="#dfe7ee"
            )
            for scale, upper, lower, y in [(1, 20, 6, 11), (4, 17, 4, 43)]:
                left = int(pens[0]) - 2
                right = int(max(p for p in pens if (p - left + 1) * scale <= 296) + 0.5)
                snippet = images[key].crop((left, baseline - upper, right, baseline + lower))
                if scale > 1:
                    snippet = snippet.resize(
                        (snippet.width * scale, snippet.height * scale), Image.Resampling.NEAREST
                    )
                image.paste(snippet, (x + 11, top + y))
    text(35, 1113, "本图节选自 64 个合成排版。回读使用独立 OCR，空格与标点也计入整行结果。", 19, soft)
    text(
        35,
        1146,
        "原样对照保留屏幕原有的子像素颜色。清晰模式保留字色，每个像素的三个通道使用相同的覆盖度。",
        19,
        soft,
    )
    image.save(dest / "clarity.png", optimize=True)


def browser_report(dest, cases, layout, result, inputs, oracle):
    def embed(data):
        return "data:image/png;base64," + base64.b64encode(data).decode("ascii")

    oracle_png = io.BytesIO()
    oracle.save(oracle_png, format="PNG", optimize=True)
    data = {k: embed(p.read_bytes()) for k, p in inputs.items()}
    data["edge"] = embed(oracle_png.getvalue())
    body = dict(
        cases=cases,
        results=result,
        names=METHODS,
        groups=GROUPS,
        width=layout["width"],
        height=layout["height"],
        atlases=data,
    )
    template = (FIXTURES / "report.html").read_text(encoding="utf-8")
    encoded = json.dumps(body, ensure_ascii=False, separators=(",", ":")).replace("<", "\\u003c")
    (dest / "clarity.html").write_text(template.replace("__DATA__", encoded), encoding="utf-8")


def run(exe, dest, verify_edge):
    cases = read(FIXTURES / "cases.json")
    meta = read(FIXTURES / "baseline.json")
    for name, checksum in meta["checksums"].items():
        data = (FIXTURES / name).read_bytes()
        if name.endswith(".json"):
            data = data.replace(b"\r\n", b"\n")
        if digest(data) != checksum:
            raise ValueError(f"fixed input has changed: {name}")
    with tempfile.TemporaryDirectory(prefix="chameleon-clarity-") as folder:
        tmp = Path(folder)
        subprocess.run([exe, FIXTURES / "cases.json", tmp, FIXTURES / "v4.png"], cwd=tmp, check=True)
        layout = read(tmp / "layout.json")
        geom = [(r["id"], r["pens"], r["scales"], r["baseline"], r["size"]) for r in layout["rows"]]
        if digest(json.dumps(geom, separators=(",", ":")).encode()) != meta["pens_sha256"]:
            raise ValueError("layout coordinates differ from the independent coverage reference")
        inputs = {
            "v4": FIXTURES / "v4.png",
            **{name: tmp / f"{name}.png" for name in ("match", "auto", "clear")},
        }
        images = {k: Image.open(p).convert("RGB") for k, p in inputs.items()}
        oracle = Image.open(FIXTURES / "coverage.png").convert("L")
        if any(im.size != oracle.size for im in images.values()):
            raise ValueError("frame dimensions changed")
        if verify_edge:
            import sys

            sys.path.insert(0, str(FIXTURES))
            from reference import reference

            regenerated, version = reference(cases, layout)
            if regenerated.tobytes() != oracle.tobytes():
                raise ValueError(f"local Edge {version} differs from the saved browser reference")
            print(f"Reproduced the coverage reference with Edge {version}.")
        result = analyze(cases, layout, images, oracle)
        result["reference"] = meta
        dest.mkdir(parents=True, exist_ok=True)
        (dest / "clarity.json").write_text(
            json.dumps(result, indent=2, ensure_ascii=False) + "\n", encoding="utf-8"
        )
        poster(dest, cases, layout, result, images)
        browser_report(dest, cases, layout, result, inputs, oracle)
        return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--example", type=Path, help="prebuilt clarity.exe")
    parser.add_argument("--out", type=Path, default=RUST / "reports")
    parser.add_argument(
        "--verify-edge",
        action="store_true",
        help="optional headless reference verification via Playwright",
    )
    args = parser.parse_args()
    if args.example:
        binary = args.example.resolve(strict=True)
    else:
        subprocess.run(
            ["cargo", "build", "--offline", "--locked", "--release", "--example", "clarity"],
            cwd=RUST,
            check=True,
        )
        binary = RUST / "target" / "release" / "examples" / "clarity.exe"
    report = run(binary, args.out, args.verify_edge)
    print(json.dumps({k: report[k] for k in ("ok", "checks", "samples", "summary")}, indent=2))
    raise SystemExit(0 if report["ok"] else 1)
