"""Paired, offline evaluation of continuous reading with and without script-aware layout.

From rust/: python tools/adaptive.py --out target/adaptive-check --report
The app sees only source.png during analysis. The held-out reference is never
copied to that directory. An explicit --rescore reuses saved synthetic images.
"""

import argparse
import base64
import io
import json
import math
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
DATA = ROOT / "tests/adaptive"


def read(path):
    return json.loads(path.read_text(encoding="utf8"))


def digest(path):
    return sha256(path.read_bytes()).hexdigest()


def run(exe, case, folder):
    folder.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory(prefix="chameleon-adaptive-") as td:
        temp = Path(td)
        shutil.copyfile(DATA / (case["id"] + ".png"), temp / "source.png")
        with subprocess.Popen(
            [exe],
            cwd=temp,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            env={**os.environ, "APPDATA": td, "LOCALAPPDATA": td},
        ) as child:
            if child.stdout.readline().strip() != b"READY":
                child.kill()
                raise RuntimeError("OCR did not complete")
            sealed = {n: digest(temp / n) for n in ("source.json", "proof.png")}
            content = "\n".join(r.get("book", r["target"]) for r in case["rows"])
            try:
                child.communicate(content.encode("utf8"), timeout=120)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait()
                raise
            if child.returncode or not all(digest(temp / n) == value for n, value in sealed.items()):
                raise RuntimeError("Replacement failed or altered recognition evidence")
        for name in (
            "source.png",
            "source.json",
            "proof.png",
            "before.png",
            "after.png",
            "manual.png",
            "output.json",
        ):
            shutil.copyfile(temp / name, folder / name)


def rgb(path):
    with Image.open(path) as im:
        return np.asarray(im.convert("RGB"))


def compare(actual, reference, bg, allowed):
    changed = np.any(actual != reference, axis=-1) & allowed
    ink = np.any((actual != bg) | (reference != bg), axis=-1) & allowed
    count = int(changed.sum())
    total = int(ink.sum())
    if not total:
        raise ValueError("Blank reference row")
    return dict(different=count, ink=total, exact=1 - count / total)


def mask_region(box, scale):
    x, y, w, h = box
    return np.s_[
        math.floor(y * scale) : math.ceil((y + h) * scale),
        math.floor(x * scale) : math.ceil((x + w) * scale),
    ]


def evaluate(case, folder):
    key = case["id"]
    scale = case["scale"]
    source = rgb(DATA / (key + ".png"))
    reference = rgb(DATA / (key + ".target.png"))
    if not np.array_equal(source, rgb(folder / "source.png")):
        raise ValueError("Fixture changed after the run")
    recognition = read(folder / "source.json")["rows"]
    data = read(folder / "output.json")
    layers = {s: rgb(folder / (s + ".png")) for s in ("proof", "before", "after")}
    background = list(bytes.fromhex(case["paper"][1:]))
    rows = []
    for i, spec in enumerate(case["rows"]):
        y0 = 0 if i == 0 else round(spec["top"] * scale)
        y1 = source.shape[0] if i + 1 == len(case["rows"]) else round((spec["top"] + 40) * scale)
        ids = [j for j, r in enumerate(recognition) if y0 <= r["ink"]["y"] + r["ink"]["h"] / 2 < y1]
        actual = "".join(recognition[j]["text"] for j in ids)
        result = data["after"]["rows"][ids[0]] if len(ids) == 1 else {}
        text = spec.get("book", spec["target"])
        static = []
        if spec.get("icon"):
            static.append(spec["icon"])
        if spec.get("symbol"):
            static.append([spec["symbol"][s] for s in ("x", "y", "width", "height")])
        mask = np.ones(source.shape[:2], dtype=bool)
        protected = True
        for rect in static:
            region = mask_region(rect, scale)
            protected &= np.array_equal(layers["after"][region], source[region])
            mask[region] = False
        markers = result.get("separators") or []
        delim = spec.get("delimiter")
        expected_at = spec["target"].index(delim) - 1 if delim else None
        dividers = [s[0] for s in markers] == ([expected_at] if delim else [])
        full = np.ones_like(mask[y0:y1])
        metrics = {}
        for mode, layer in layers.items():
            target = source if mode == "proof" else reference
            metrics[mode] = compare(layer[y0:y1], target[y0:y1], background, full)
            if mode == "after":
                metrics["text"] = compare(layer[y0:y1], target[y0:y1], background, mask[y0:y1])
        rows.append(
            dict(
                index=i + 1,
                original=spec["source"],
                recognized=actual,
                correct=actual == spec["source"] and len(ids) == 1,
                book=text,
                target=spec["target"],
                complete=result.get("text") == text
                and not result.get("keep")
                and not result.get("clipped"),
                role=spec["role"],
                protected=protected,
                protected_count=len(static),
                divider=delim,
                anchors=markers,
                divider_correct=dividers,
                active=result.get("adaptive", False),
                baseline=result.get("baseline"),
                spans=result.get("spans", []),
                before_spans=data["before"]["rows"][ids[0]]["spans"] if len(ids) == 1 else [],
                top=y0,
                bottom=y1,
                metrics=metrics,
            )
        )
    controls = {
        **data["controls"],
        "same_source": data["same_source"],
        "same_proof": data["proof_unchanged"],
        "consumed": data["after"]["end"] == data["after"]["total"],
    }
    result = dict(
        id=key,
        scale=scale,
        width=source.shape[1],
        height=source.shape[0],
        rows=rows,
        controls=controls,
        source_sha256=digest(DATA / (key + ".png")),
        target_sha256=digest(DATA / (key + ".target.png")),
    )
    print(
        key,
        "≥99%",
        sum(r["metrics"]["before"]["exact"] >= 0.99 for r in rows),
        "->",
        sum(r["metrics"]["after"]["exact"] >= 0.99 for r in rows),
        "/",
        len(rows),
        flush=True,
    )
    return result


def summarize(cases):
    rows = [row for c in cases for row in c["rows"]]

    def totals(mode):
        metrics = [r["metrics"][mode] for r in rows]
        different = sum(m["different"] for m in metrics)
        ink = sum(m["ink"] for m in metrics)
        return dict(
            passed=sum(m["exact"] >= 0.99 for m in metrics),
            perfect=sum(m["different"] == 0 for m in metrics),
            different=different,
            ink=ink,
            minimum=min(m["exact"] for m in metrics),
            exact=1 - different / ink,
        )

    extra = [r for r in rows if r["divider"]]
    return dict(
        lines=len(rows),
        ocr=sum(r["correct"] for r in rows),
        complete=sum(r["complete"] for r in rows),
        adaptive=sum(r["active"] for r in rows),
        checked=sum(all(c["controls"].values()) for c in cases),
        positive=len(extra),
        protected=sum(r["protected_count"] for r in rows),
        protected_ok=sum(r["protected_count"] for r in rows if r["protected"]),
        recognized=sum(r["divider_correct"] for r in extra),
        false_positives=sum(not r["divider_correct"] for r in rows if not r["divider"]),
        **{mode: totals(mode) for mode in ("proof", "before", "after", "text")},
    )


def embed(path):
    stream = io.BytesIO()
    with Image.open(path) as im:
        im.convert("RGB").save(stream, format="PNG", optimize=True)
    return "data:image/png;base64," + base64.b64encode(stream.getvalue()).decode("ascii")


def publish(data, folder):
    out = ROOT / "reports"
    out.mkdir(exist_ok=True)
    pics = {}
    for case in data["cases"]:
        key = case["id"]
        pics[key] = {
            tag: embed(folder / key / (tag + ".png"))
            for tag in ("source", "before", "after", "manual", "proof")
        }
        pics[key]["target"] = embed(DATA / (key + ".target.png"))
    html = Path(__file__).with_name("adaptive_template.html").read_text(encoding="utf8")
    script = json.dumps(dict(data=data, pics=pics), ensure_ascii=False, separators=(",", ":")).replace(
        "<", r"\u003c"
    )
    (out / "adaptive.html").write_text(html.replace("/*PAYLOAD*/", script), encoding="utf8")
    (out / "adaptive.json").write_text(json.dumps(data, ensure_ascii=False, indent=2), encoding="utf8")


def main(args):
    out = args.out.resolve()
    if out == DATA or DATA in out.parents:
        raise ValueError("Output directory cannot contain frozen inputs")
    models = read(DATA / "cases.json")
    if not args.rescore:
        exe = args.example
        if not exe:
            subprocess.run(
                ["cargo", "build", "--release", "--offline", "--locked", "--example", "adaptive_qa"],
                cwd=ROOT,
                check=True,
            )
            exe = ROOT / "target/release/examples/adaptive_qa.exe"
        # Keep Cargo's example replaceable while OCR runs in other processes.
        with tempfile.TemporaryDirectory(dir=ROOT / "target", prefix="adaptive-run-") as td:
            probe = Path(shutil.copyfile(exe.resolve(), Path(td) / "qa.exe"))
            with ThreadPoolExecutor(args.jobs) as pool:
                list(pool.map(lambda c: run(probe, c, out / c["id"]), models))
    cases = [evaluate(c, out / c["id"]) for c in models]
    stats = summarize(cases)
    groups = {
        name: summarize([c for c in cases if c["id"].split("-")[0] == name])
        for name in sorted({c["id"].split("-")[0] for c in cases})
    }
    ok = (
        stats["complete"] == stats["lines"] == stats["after"]["passed"] == stats["text"]["passed"]
        and stats["ocr"] == stats["lines"]
        and stats["checked"] == len(cases)
        and stats["positive"] == stats["recognized"]
        and not stats["false_positives"]
        and stats["protected"] == stats["protected_ok"]
    )
    result = dict(ok=ok, summary=stats, groups=groups, cases=cases)
    (out / "summary.json").write_text(json.dumps(result, ensure_ascii=False, indent=2), encoding="utf8")
    if args.report:
        publish(result, out)
    print(stats)
    return 0 if ok else 1


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=ROOT / "target/adaptive-check")
    parser.add_argument("--jobs", type=int, choices=range(1, 5), default=2)
    parser.add_argument("--example", type=Path)
    parser.add_argument("--rescore", action="store_true")
    parser.add_argument("--report", action="store_true")
    raise SystemExit(main(parser.parse_args()))
