"""Frozen, paired, synthetic paragraph quality audit.

Every Rust process gets only input.png. It must finish its OCR, font fit,
review routing and source proof before Python sends the replacement strings
on stdin. All reference pictures stay outside the working directory.
"""

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np
from PIL import Image

RUST = Path(__file__).resolve().parents[1]
DATA = RUST / "tests/paragraph-qa"
REPORT = RUST / "reports/paragraph-qa"
LOCK = "12b51946b3fa6abab083006eee0b1481cddbc10e613bd1a77b8b3763e026d217"
STAGES = ("proof", "auto", "match", "flow", "paragraphs", "forced", "source_limits")


def digest(data):
    return hashlib.sha256(data).hexdigest()


def read(path):
    return json.loads(path.read_text(encoding="utf-8"))


def write(path, data):
    path.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


def manifest():
    path = DATA / "cases.json"
    if digest(path.read_bytes().replace(b"\r\n", b"\n")) != LOCK:
        raise ValueError("manifest changed")
    meta = read(path)
    for name, checksum in meta["sha256"].items():
        if digest((DATA / name).read_bytes()) != checksum:
            raise ValueError(f"fixture changed: {name}")
    return meta


def probe(executable, case, destination):
    key = case["id"]
    with tempfile.TemporaryDirectory(prefix="chameleon-paragraph-") as folder:
        tmp = Path(folder)
        shutil.copyfile(DATA / f"{key}.png", tmp / "input.png")
        env = dict(os.environ, LOCALAPPDATA=folder, APPDATA=folder)
        with subprocess.Popen(
            [executable], cwd=tmp, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE
        ) as child:
            ready = child.stdout.readline().strip()
            if ready != b"FITTED" or not (tmp / "analysis.json").is_file():
                child.kill()
                raise RuntimeError(f"recognition failed before replacement: {key}")
            stamp = digest((tmp / "analysis.json").read_bytes())
            proof = digest((tmp / "proof.png").read_bytes())
            frozen = read(tmp / "analysis.json")
            if frozen.get("source_limits") != [
                len(line["text"]) if line["enabled"] else 0 for line in frozen["lines"]
            ]:
                child.kill()
                raise RuntimeError("line limits were not derived from source recognition")
            request = json.dumps([item["target"] for item in case["rows"]], ensure_ascii=False)
            try:
                child.communicate((request + "\n").encode("utf-8"), timeout=180)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait()
                raise
            if child.returncode:
                raise RuntimeError(f"replacement failed: {key}")
            if (
                digest((tmp / "analysis.json").read_bytes()) != stamp
                or digest((tmp / "proof.png").read_bytes()) != proof
            ):
                raise RuntimeError("recognition evidence changed after receiving text")
        out = destination / key
        out.mkdir()
        for name in ["analysis.json", "outputs.json", *[f"{stage}.png" for stage in STAGES]]:
            shutil.copyfile(tmp / name, out / name)
        analysis = read(out / "analysis.json")
        print(f"{key} {len(analysis['lines'])} detections {analysis['elapsed_s']:.2f}s", flush=True)


def run(exe, meta, folder, jobs):
    if folder.exists() and any(folder.iterdir()):
        raise ValueError(f"use an empty output directory: {folder}")
    folder.mkdir(parents=True, exist_ok=True)
    write(
        folder / "run.json", dict(manifest_sha256=LOCK, probe_sha256=digest(exe.read_bytes()), jobs=jobs)
    )
    # Interleave styles so a single slow renderer does not dominate the queue.
    cases = sorted(meta["cases"], key=lambda case: case["scale"])
    with ThreadPoolExecutor(jobs) as pool:
        list(pool.map(lambda case: probe(exe, case, folder), cases))


def dist(a, b):
    prev = list(range(len(b) + 1))
    for i, x in enumerate(a, 1):
        row = [i]
        for j, y in enumerate(b, 1):
            row.append(min(prev[j] + 1, row[-1] + 1, prev[j - 1] + (x != y)))
        prev = row
    return prev[-1]


def stats(rows):
    def pixels(name):
        parts = [r["pixels"][name] for r in rows]
        err = sum(m["different"] for m in parts)
        n = sum(m["ink"] for m in parts)
        scores = [1 - m["different"] / max(1, m["ink"]) for m in parts]
        changed = sum(m["changed"] for m in parts)
        return dict(
            different=err,
            ink=n,
            exact=1 - err / max(n, 1),
            minimum=min(scores),
            mean=sum(scores) / len(scores),
            above_or_equal_99=sum(s >= 0.99 for s in scores),
            source_changes=changed,
            correct_changes=sum(m["correct_changes"] for m in parts),
            normalized_abs_error=sum(m["sum_error"] for m in parts) / max(1, 3 * n),
        )

    return dict(
        rows=len(rows),
        detected=sum(r["detections"] for r in rows),
        characters=sum(len(r["source"]) for r in rows),
        ocr_exact=sum(r["correct"] for r in rows),
        ocr_edits=sum(r["edits"] for r in rows),
        enabled=sum(r["enabled"] for r in rows),
        readback_exact=sum(r["readback"] == r["target"] for r in rows),
        readback_without_spaces=sum(
            "".join(r["readback"].split()) == "".join(r["target"].split()) for r in rows
        ),
        assigned={k: sum(r["assigned"][k] for r in rows) for k in rows[0]["assigned"]},
        **{name: pixels(name) for name in rows[0]["pixels"]},
    )


def rgb(path):
    with Image.open(path) as raw:
        return np.asarray(raw.convert("RGB"))


def measure(case, folder):
    key = case["id"]
    where = folder / key
    recognition = read(where / "analysis.json")
    output = read(where / "outputs.json")
    source = rgb(DATA / f"{key}.png")
    expected = rgb(DATA / f"{key}.target.png")
    draws = {
        stage: rgb(where / f"{stage}.png")
        for stage in STAGES
        if stage != "source_limits" or stage in output
    }
    if source.shape != expected.shape or any(image.shape != source.shape for image in draws.values()):
        raise ValueError(f"frame size changed: {key}")
    rows = []
    for j, row in enumerate(case["rows"]):
        y0, y1 = case["bands"][j : j + 2]
        sl = slice(y0, y1)
        changed = np.any(source[sl] != expected[sl], axis=2)
        pix = {}
        for name, image in draws.items():
            target = source if name == "proof" else expected
            error = np.abs(image[sl].astype(np.int16) - target[sl])
            bad = np.any(error != 0, axis=2)
            ink = np.any((target[sl] != case["paper"]) | (image[sl] != case["paper"]), axis=2)
            pix[name] = dict(
                ink=int(ink.sum()),
                different=int(bad.sum()),
                sum_error=int(error.sum()),
                max_error=int(error.max()),
                changed=int(changed.sum()) if name != "proof" else 0,
                correct_changes=int((changed & ~bad).sum()) if name != "proof" else 0,
            )
        ids = [
            i for i, v in enumerate(recognition["lines"]) if y0 <= v["ink"]["y"] + v["ink"]["h"] / 2 < y1
        ]
        detected = [recognition["lines"][i] for i in ids]
        seen = "".join(v["text"] for v in detected)
        assigned = {
            name: len(ids) == 1
            and all(
                not output[name]["lines"][i]["kept"]
                and output[name]["lines"][i]["text"] == row["target"]
                for i in ids
            )
            for name in ("auto", "flow", "paragraphs", "source_limits")
            if name in output
        }
        rows.append(
            dict(
                row=j + 1,
                source=row["source"],
                target=row["target"],
                detections=len(ids),
                ocr=seen,
                correct=len(ids) == 1 and seen == row["source"],
                edits=dist(row["source"], seen),
                enabled=len(ids) == 1 and detected[0]["enabled"],
                assigned=assigned,
                readback="".join(output["auto_readback"][i] for i in ids),
                pixels=pix,
            )
        )
    if sum(r["pixels"]["proof"]["different"] for r in rows) != recognition["different"]:
        raise ValueError("physical row bands failed to cover the entire frame")
    return dict(id=key, scale=case["scale"], group=case["group"], rows=rows)


def summarize(folder, meta):
    run_info = read(folder / "run.json")
    if run_info["manifest_sha256"] != LOCK:
        raise ValueError("run and input hashes differ")
    cases = [measure(case, folder) for case in meta["cases"]]
    rows = [r for case in cases for r in case["rows"]]
    output = dict(**run_info, edge=meta["edge"], summary=stats(rows), cases=cases)
    for grouping in ("group", "scale"):
        keys = dict.fromkeys(case[grouping] for case in cases)
        output[f"by_{grouping}"] = {
            str(k): stats([r for c in cases if c[grouping] == k for r in c["rows"]]) for k in keys
        }
    return output


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--example", type=Path)
    parser.add_argument("--out", type=Path, default=REPORT / "current")
    parser.add_argument("--jobs", type=int, choices=range(1, 5), default=2)
    parser.add_argument("--score-only", action="store_true")
    args = parser.parse_args()
    folder = args.out.resolve()
    meta = manifest()
    if not args.score_only:
        if args.example:
            exe = args.example.resolve(strict=True)
        else:
            subprocess.run(
                ["cargo", "build", "--offline", "--locked", "--release", "--example", "paragraph_qa"],
                cwd=RUST,
                check=True,
            )
            exe = RUST / "target/release/examples/paragraph_qa.exe"
        run(exe, meta, folder, args.jobs)
    summary = summarize(folder, meta)
    dest = folder / "summary.json"
    if dest.exists():
        if read(dest) != summary:
            raise ValueError("measurement changed; use a separate output directory")
    else:
        write(dest, summary)
    print(json.dumps(summary["summary"], ensure_ascii=False, indent=2))
