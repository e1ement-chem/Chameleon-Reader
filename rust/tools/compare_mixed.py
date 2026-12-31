"""Run the native Rust probe on generated mixed-script fixtures and compare RGB.

The default baseline uses frozen v2.0 per-row measurements, never the old EXE.
Only the inputs and replacement strings are placed in the temporary probe folder.
A separate viewer or reference image cannot leak into fitting or page layout.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import shutil
import subprocess
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from PIL import Image, ImageChops

RUST = Path(__file__).resolve().parents[1]
SAMPLES = RUST / "tests" / "mixed"


def sha256(path: Path) -> str:
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def mask(image):
    r, g, b = image.split()
    return ImageChops.lighter(ImageChops.lighter(r, g), b)


def counts(actual, reference, n, step):
    """Count exact RGB mismatches on the union of non-white pixels.

    The horizontal bands come from the page CSS and cover the full frame.
    Errors outside the detector rectangles and out-of-line pixels still count.
    """
    with Image.open(actual) as a, Image.open(reference) as b:
        if a.size != b.size:
            raise ValueError(f"frame dimensions differ: {actual}")
        a, b = a.convert("RGB"), b.convert("RGB")
    ink = mask(ImageChops.invert(ImageChops.darker(a, b)))
    delta = mask(ImageChops.difference(a, b))
    edges = [0, *(round((8 + i * 38) * step) for i in range(1, n)), a.height]
    values = []
    for y, y1 in zip(edges, edges[1:]):
        region = (0, y, a.width, y1)
        total = a.width * (y1 - y)
        values.append(
            {
                "ink": total - ink.crop(region).histogram()[0],
                "different": total - delta.crop(region).histogram()[0],
            }
        )
    return values


def measure(folder, case, manifest):
    key = case["id"]
    expected = manifest["groups"][case["group"]]["text"]
    data = json.loads((folder / f"{key}.probe.json").read_text(encoding="utf-8"))
    lines = data["lines"]
    n = len(expected)
    proof = counts(folder / f"{key}.proof.png", SAMPLES / f"{key}.png", n, case["scale"])
    if sum(r["different"] for r in proof) != data["different"]:
        raise ValueError(f"full-frame difference disagrees with Rust probe: {key}")
    desired = manifest["groups"][case["group"]].get("replace")
    replacement = (
        counts(folder / f"{key}.out.png", SAMPLES / f"{key}.target.png", n, case["scale"])
        if desired
        else None
    )
    rows = []
    for i, text in enumerate(expected):
        line = lines[i] if i < len(lines) else {}
        item = {
            "row": i + 1,
            "ocr": line.get("text", ""),
            "correct": text == line.get("text"),
            "redraw": proof[i],
        }
        if replacement:
            item["replacement"] = replacement[i]
        rows.append(item)
    return dict(id=key, detected=len(lines), rows=rows)


def summary(cases):
    rows = [row for case in cases for row in case["rows"]]
    result = {
        "rows": len(rows),
        "detected": sum(c["detected"] for c in cases),
        "ocr_correct": sum(row["correct"] for row in rows),
    }
    for key in ("redraw", "replacement"):
        stats = [row[key] for row in rows if key in row]
        total = sum(item["ink"] for item in stats)
        diff = sum(item["different"] for item in stats)
        scores = [1 - item["different"] / max(1, item["ink"]) for item in stats]
        result[key] = dict(
            ink=total,
            different=diff,
            exact=1 - diff / max(1, total),
            rows=len(scores),
            mean=sum(scores) / len(scores),
            minimum=min(scores),
            above_or_equal_99=sum(v >= 0.99 for v in scores),
        )
    return result


def compare(probe, jobs):
    meta = json.loads((SAMPLES / "cases.json").read_text(encoding="utf-8"))
    old = json.loads((SAMPLES / "baseline.json").read_text(encoding="utf-8"))
    # Text checkouts may use either CRLF or LF.
    manifest_bytes = (SAMPLES / "cases.json").read_bytes().replace(b"\r\n", b"\n")
    if old["manifest_sha256"] != hashlib.sha256(manifest_bytes).hexdigest():
        raise ValueError("fixture manifest and frozen baseline differ")
    for name, digest in meta["checksums"].items():
        if sha256(SAMPLES / name) != digest:
            raise ValueError(f"fixture changed: {name}")
    cases = meta["cases"]
    with tempfile.TemporaryDirectory(prefix="anytext-mixed-") as directory:
        folder = Path(directory)
        inputs = []
        for case in cases:
            key = case["id"]
            source = folder / f"{key}.png"
            shutil.copyfile(SAMPLES / source.name, source)
            if lines := meta["groups"][case["group"]].get("replace"):
                source.with_suffix(".txt").write_text("\n".join(lines), encoding="utf-8")
            inputs.append(source)

        def run(batch):
            process = subprocess.run([str(probe), *batch], cwd=folder, stdout=subprocess.DEVNULL)
            process.check_returncode()

        with ThreadPoolExecutor(max_workers=jobs) as pool:
            batches = [inputs[j::jobs] for j in range(jobs)]
            list(pool.map(run, batches))
        measured = [measure(folder, case, meta) for case in cases]
    current = summary(measured)
    baseline = summary(old["cases"])
    ok = current["rows"] == current["detected"] == current["ocr_correct"] and all(
        current[k]["minimum"] >= 0.99 for k in ("redraw", "replacement")
    )
    return dict(ok=ok, baseline=baseline, current=current, cases=measured)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--probe", type=Path, help="existing probe.exe; default builds from locked Cargo sources"
    )
    parser.add_argument("--jobs", type=int, choices=range(1, 5), default=1)
    args = parser.parse_args()
    if args.probe:
        binary = args.probe.resolve(strict=True)
    else:
        subprocess.run(
            ["cargo", "build", "--locked", "--release", "--example", "probe"], cwd=RUST, check=True
        )
        binary = RUST / "target" / "release" / "examples" / "probe.exe"
    report = compare(binary, args.jobs)
    dst = RUST / "reports" / "mixed.json"
    dst.parent.mkdir(exist_ok=True)
    dst.write_text(json.dumps(report, indent=2, ensure_ascii=False), encoding="utf-8")
    print(json.dumps({k: v for k, v in report.items() if k != "cases"}, indent=2))
    raise SystemExit(0 if report["ok"] else 1)
