"""Verify immutable Edge samples, using held-out screenshots for scoring only.

Run from rust with python tools/inline_detail.py --out target/detail --report.
All paths used by the recognizer, including user settings, are sandboxed here.
"""

import argparse
import base64
import io
import json
import os
import shutil
import subprocess
import tempfile
from concurrent.futures import ThreadPoolExecutor
from hashlib import sha256
from pathlib import Path

import numpy as np
from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
DATA = ROOT / "tests/inline-detail"

STYLE = {
    "": ("Microsoft YaHei", 16, 400, "263344"),
    "bold": ("Microsoft YaHei", 16, 700, "263344"),
    "title": ("Microsoft YaHei", 20, 700, "263344"),
    "success": ("Microsoft YaHei", 16, 700, "0e805d"),
    "notice": ("Microsoft YaHei", 16, 400, "b15b19"),
    "small": ("Microsoft YaHei", 13, 400, "647389"),
    "big": ("Microsoft YaHei", 21, 700, "1464be"),
    "serif": ("SimSun", 18, 400, "7836a1"),
    "latin": ("Arial", 16, 700, "285c99"),
    "mono": ("Consolas", 17, 400, "20765a"),
    "link": ("Microsoft YaHei", 16, 400, "1466c5"),
    "under": ("Microsoft YaHei", 16, 400, "263344"),
    "double": ("Microsoft YaHei", 16, 400, "263344"),
    "web": ("Arial", 16, 400, "135abc"),
}
RULES = {"link", "under", "double", "web"}


def check_style(r, scale, body):
    spans = body["spans"]
    score = total = 0
    for el in r["elements"]:
        if el["icon"]:
            continue
        family, px, weight, hex_color = STYLE[el["role"]]
        color = list(bytes.fromhex(hex_color))
        for i in range(el["start"], el["end"]):
            if r["source"][i].isspace():
                continue
            total += 1
            span = next((s for s in spans if s[0] <= i < s[1]), None)
            if span is None:
                continue
            font = span[3]
            score += int(
                font["family"] == family
                and abs(font["size"] - scale * px) <= 0.501
                and font["weight"] == weight
                and span[4] == color
                and span[5] == (el["role"] in RULES)
            )
    return score, total


def compare(actual, reference, mask=None):
    changed = np.any(actual != reference, axis=2)
    ink = np.any((actual != 255) | (reference != 255), axis=2)
    if mask is not None:
        changed &= mask
        ink &= mask
    return dict(
        different=int(changed.sum()),
        ink=int(ink.sum()),
        exact=float(1 - changed.sum() / max(1, ink.sum())),
    )


def score(out, case, fixtures):
    key = case["id"]
    png = out / f"{key}.png"
    result = json.loads(png.with_suffix(".json").read_text(encoding="utf-8"))
    source = np.asarray(Image.open(png).convert("RGB"))
    target = np.asarray(Image.open(fixtures / f"{key}.target.png").convert("RGB"))
    layers = {
        name: np.asarray(Image.open(out / f"{key}.{name}.png").convert("RGB"))
        for name in ["proof", "auto", "match", "same", "edited"]
    }
    rows = []
    hits = []
    edit = result["editing"]
    scale = case["scale"]
    for i, r in enumerate(case["rows"]):
        y0 = 0 if i == 0 else round((12 + i * 36) * scale)
        y1 = len(source) if i == len(case["rows"]) - 1 else round((48 + i * 36) * scale)
        indices = [
            j
            for j, line in enumerate(result["lines"])
            if y0 <= line["ink"]["y"] + line["ink"]["h"] / 2 < y1
        ]
        bodies = [result["lines"][j] for j in indices]
        body = bodies[0] if len(bodies) == 1 else None
        actual = "".join(b["text"] for b in bodies)
        row = dict(
            expected=r["source"],
            target=r["target"],
            ocr=actual,
            detected=len(bodies),
            correct=actual == r["source"] and body is not None,
        )
        row["replacement_complete"] = (
            body is not None
            and body["enabled"]
            and not body["clipped"]
            and body["replaced"] == r["target"]
        )
        row["spans"] = [s for b in bodies for s in b["spans"]]
        row["marks"] = [s for b in bodies for s in b["underlines"]]
        row["art"] = [s for b in bodies for s in b["icons"]]
        row["expected_icons"] = [e["start"] for e in r["elements"] if e["icon"]]
        row["expected_links"] = [[e["start"], e["end"]] for e in r["elements"] if e["role"] in RULES]
        row["icons_correct"] = sorted(x[0] for x in row["art"]) == row["expected_icons"]
        row["links_correct"] = [m[:2] for m in row["marks"]] == row["expected_links"]
        row["style_count"], row["style_total"] = check_style(r, scale, body or {"spans": []})
        text_only = np.ones(source.shape[:2], dtype=bool)
        row["icons_preserved"] = []
        for el in r["elements"]:
            if not el["icon"]:
                continue
            x, y, w, h = el["rect"]
            area = np.s_[y : y + h, x : x + w]
            text_only[area] = False
            row["icons_preserved"].append(
                all(np.array_equal(source[area], image[area]) for image in layers.values())
            )
        values = {}
        for name in ("proof", "auto", "match", "same"):
            desired = source if name in ("proof", "same") else target
            values[name] = compare(layers[name][y0:y1], desired[y0:y1])
            if name in ("proof", "auto"):
                values[name + "_text"] = compare(layers[name][y0:y1], desired[y0:y1], text_only[y0:y1])
        row["metrics"] = values
        if row["art"] and row["art"][-1][0] == len(r["source"]):
            rect = row["art"][-1][1]
            x = rect["x"]
            right = x + rect["w"]
            target_x = np.nonzero(np.any(target[y0:y1] != 255, axis=(0, 2)))[0]
            row["tail"] = dict(
                shift=int(target_x[-1] + 1 - right) if len(target_x) else 0,
                prefix_difference=int(
                    np.any(target[y0:y1, :x] != layers["auto"][y0:y1, :x], axis=2).sum()
                ),
                icon_damage=int(
                    np.any(source[y0:y1, x:right] != layers["auto"][y0:y1, x:right], axis=2).sum()
                ),
            )
        row["same_text"] = (
            body is not None
            and edit["positions"][indices[0]]
            and np.array_equal(layers["proof"][y0:y1], layers["same"][y0:y1])
        )
        if body is not None:
            op = edit["operations"][indices[0]]
            changed = np.any(layers["same"][y0:y1] != layers["edited"][y0:y1], axis=2)
            if op["add"]:
                red = np.all(layers["edited"][y0:y1] == [190, 60, 30], axis=2)
                # At least one continuous red underline, and a second red
                # region on a separate scanline containing the letter bodies.
                visible = red.sum(axis=1).max() >= 10 and np.count_nonzero(red.any(axis=1)) >= 3
            else:
                rect = row["marks"][0][2]
                left, top = rect["x"], rect["y"] - y0
                visible = (
                    changed[top : top + rect["h"], left : left + rect["w"]].sum() >= rect["w"] * 0.5
                )
            row["edit"] = dict(**op, different=int(changed.sum()), visible=bool(visible))
        else:
            row["edit"] = dict(applied=False, visible=False, different=0)
        row["top"], row["bottom"] = y0, y1
        rows.append(row)
        hits.append((round(values["proof"]["exact"] * 100, 2), round(values["auto"]["exact"] * 100, 2)))
    print(key, len(result["lines"]), sum(r["correct"] for r in rows), hits, flush=True)
    return dict(
        id=key,
        scale=scale,
        width=source.shape[1],
        height=source.shape[0],
        rows=rows,
        seconds=result["seconds"],
        cuts_unchanged=edit["cut_preserves_pixels"],
        proof_unchanged=edit["proof_unchanged"],
        restore_unchanged=edit["restore_preserves_pixels"],
    )


def evaluate(exe, out, case, reuse, fixtures):
    png = out / (case["id"] + ".png")
    if not reuse:
        shutil.copyfile(fixtures / png.name, png)
        png.with_suffix(".txt").write_text(
            "\n".join(r["target"] for r in case["rows"]), encoding="utf-8"
        )
        with tempfile.TemporaryDirectory(prefix="detail-qa-") as td:
            subprocess.run(
                [exe, png], cwd=out, check=True, env={**os.environ, "APPDATA": td, "LOCALAPPDATA": td}
            )
    if png.read_bytes() != (fixtures / png.name).read_bytes():
        raise ValueError(f"Unexpected source for {png}")
    return score(out, case, fixtures)


def totals(cases):
    rows = [r for c in cases for r in c["rows"]]
    return dict(
        lines=len(rows),
        ocr=sum(r["correct"] for r in rows),
        seconds=sum(c["seconds"] for c in cases),
        **{
            mode: dict(
                passed=sum(r["metrics"][mode]["exact"] >= 0.99 for r in rows),
                minimum=min(r["metrics"][mode]["exact"] for r in rows),
                different=sum(r["metrics"][mode]["different"] for r in rows),
                ink=sum(r["metrics"][mode]["ink"] for r in rows),
            )
            for mode in rows[0]["metrics"]
        },
    )


def summarize(first, current):
    baseline = [next(b for b in first["cases"] if b["id"] == c["id"]) for c in current]
    initial = totals(baseline)
    now = totals(current)
    rows = [r for c in current for r in c["rows"]]
    for case, old in zip(current, baseline, strict=True):
        for row, prior in zip(case["rows"], old["rows"], strict=True):
            row["initial"] = prior
    tests = {
        "icons": sum(len(r["expected_icons"]) for r in rows),
        "icons_preserved": sum(sum(r["icons_preserved"]) for r in rows),
        "links": sum(len(r["expected_links"]) for r in rows),
        "icon_anchor_rows": sum(r["icons_correct"] for r in rows),
        "underline_rows": sum(r["links_correct"] for r in rows),
        "styled": sum(r["style_count"] for r in rows),
        "style_total": sum(r["style_total"] for r in rows),
        "same": sum(r["same_text"] for r in rows),
        "replaced": sum(r["replacement_complete"] for r in rows),
        "edited": sum(r["edit"]["visible"] and r["edit"]["applied"] for r in rows),
        **{
            key: sum(c[key] for c in current)
            for key in ("cuts_unchanged", "proof_unchanged", "restore_unchanged")
        },
    }
    ok = (
        all(now[m]["passed"] == len(rows) for m in rows[0]["metrics"])
        and now["ocr"] == len(rows)
        and all(
            tests[k] == len(rows)
            for k in ("icon_anchor_rows", "underline_rows", "same", "replaced", "edited")
        )
        and tests["styled"] == tests["style_total"]
        and tests["icons"] == tests["icons_preserved"]
        and all(
            tests[k] == len(current) for k in ("cuts_unchanged", "proof_unchanged", "restore_unchanged")
        )
    )
    return dict(ok=ok, first=initial, current=now, checks=tests, cases=current, sha256=first["sha256"])


def image_url(path):
    image = Image.open(path).convert("RGB")
    stream = io.BytesIO()
    image.save(stream, "PNG", optimize=True)
    return "data:image/png;base64," + base64.b64encode(stream.getvalue()).decode("ascii")


def generate(report, out):
    target = ROOT / "reports"
    target.mkdir(parents=True, exist_ok=True)
    (target / "detail.json").write_text(
        json.dumps(report, ensure_ascii=False, indent=2), encoding="utf8"
    )
    pictures = {}
    for case in report["cases"]:
        key = case["id"]
        pictures[key] = {
            "source": image_url(DATA / f"{key}.png"),
            "target": image_url(DATA / f"{key}.target.png"),
            **{
                mode: image_url(out / f"{key}.{mode}.png")
                for mode in ("proof", "auto", "same", "edited", "match")
            },
        }
    for case in report["extra"]["cases"]:
        key = case["id"]
        pictures[key] = dict(
            target=image_url(DATA / "extra" / f"{key}.target.png"),
            auto=image_url(out / "extra" / f"{key}.auto.png"),
        )
    template = Path(__file__).with_name("detail_template.html").read_text(encoding="utf8")
    data = json.dumps(report, ensure_ascii=False, separators=(",", ":")).replace("<", r"\u003c")
    html = template.replace("/*DATA*/", data).replace("/*IMAGES*/", json.dumps(pictures))
    (target / "detail.html").write_text(html, encoding="utf8")


def run(example, out, jobs, keys, reuse, fixtures):
    first = json.loads((fixtures / "first.json").read_text(encoding="utf8"))
    for name, expected in first["sha256"].items():
        if sha256((fixtures / name).read_bytes()).hexdigest() != expected:
            raise ValueError(f"Fixture changed since baseline: {name}")
    cases = json.loads((fixtures / "cases.json").read_text(encoding="utf8"))
    selected = [c for c in cases if not keys or c["id"] in keys]
    if not selected or set(keys) - {c["id"] for c in selected}:
        raise ValueError("Unknown fixture")
    out.mkdir(parents=True, exist_ok=True)
    if out.resolve() == fixtures.resolve():
        raise ValueError("Use a separate output folder")
    with ThreadPoolExecutor(jobs) as pool:
        results = list(pool.map(lambda c: evaluate(example, out, c, reuse, fixtures), selected))
    report = summarize(first, results)
    (out / "results.json").write_text(json.dumps(report, ensure_ascii=False, indent=2), encoding="utf8")
    print(report["ok"], report["checks"])
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--example", type=Path)
    parser.add_argument("--jobs", type=int, default=2)
    parser.add_argument("--report", action="store_true")
    parser.add_argument(
        "--extra",
        action="store_true",
        help="Measure the independent 14-row challenge including known limitations",
    )
    parser.add_argument(
        "--rescore", action="store_true", help="Only regenerate scores from existing outputs"
    )
    parser.add_argument("keys", nargs="*")
    args = parser.parse_args()
    if args.example:
        exe = args.example.resolve()
    else:
        if not args.rescore:
            subprocess.run(
                ["cargo", "build", "--release", "--offline", "--locked", "--example", "detail_qa"],
                cwd=ROOT,
                check=True,
            )
        exe = ROOT / "target/release/examples/detail_qa.exe"
    out = args.out.resolve()
    if args.report and (args.extra or args.keys):
        parser.error("--report measures both complete groups")
    summary = run(exe, out, args.jobs, args.keys, args.rescore, DATA / "extra" if args.extra else DATA)
    if args.report:
        summary["extra"] = run(exe, out / "extra", args.jobs, [], args.rescore, DATA / "extra")
        generate(summary, out)
    if not summary["ok"] and not args.extra:
        raise SystemExit(1)
