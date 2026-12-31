"""Blind mixed-script check, with icons and an independent text-only control."""
from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import shutil
import subprocess
import tempfile

from PIL import Image, ImageChops

from compare_mixed import mask, sha256, summary

RUST = Path(__file__).resolve().parents[1]
FIXTURES = RUST / "tests" / "fresh"


def read(path):
    return json.loads(path.read_text(encoding="utf-8"))


def save(path, data):
    path.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")


def score(a, b, region):
    actual, reference = a.crop(region), b.crop(region)
    ink = mask(ImageChops.invert(ImageChops.darker(actual, reference)))
    diff = mask(ImageChops.difference(actual, reference))
    pixels = actual.width * actual.height
    return {"ink": pixels - ink.histogram()[0], "different": pixels - diff.histogram()[0]}


def measure(folder, case, crop):
    name = case["id"]
    key = name + ("_text" if crop else "")
    raw = read(folder / f"{key}.probe.json")
    source = Image.open(FIXTURES / f"{name}.png").convert("RGB")
    target = Image.open(FIXTURES / f"{name}.target.png").convert("RGB")
    proof = Image.open(folder / f"{key}.proof.png").convert("RGB")
    output = Image.open(folder / f"{key}.out.png").convert("RGB")
    cut = case["icon_x"] - 4
    width = cut if crop else source.width
    if output.size != (width, source.height) or proof.size != output.size:
        raise ValueError(f"frame size mismatch in {key}")
    bands = [0, *(round((8 + 40 * i) * case["zoom"]) for i in range(1, len(case["rows"]))), source.height]
    rows = []
    body_count = 0
    for i, row in enumerate(case["rows"]):
        top, bottom = bands[i:i + 2]
        text, icons = [], []
        for j, line in enumerate(raw["lines"]):
            box = line["ink"]
            if top <= box["y"] + box["h"] / 2 < bottom:
                group = icons if box["x"] >= cut else text
                group.append({"index": j, "text": line["text"], "enabled": line["enabled"]})
        body_count += len(text)
        ocr = "".join(line["text"] for line in text)
        body = (0, top, cut, bottom)
        strip = (cut, top, width, bottom)
        whole = (0, top, width, bottom)
        result = dict(
            row=i + 1, kind=row["kind"], source=row["source"], target=row["target"],
            ocr=ocr, correct=(ocr == row["source"] and len(text) == 1),
            text_detections=text, icon_detections=icons,
            indices_correct=(len(text) == 1 and text[0]["index"] == i),
            redraw=score(proof, source, body), replacement=score(output, target, body),
            full_redraw=score(proof, source, whole), full_replacement=score(output, target, whole),
            icon_redraw=score(proof, source, strip) if not crop else None,
            icon_replacement=score(output, source, strip) if not crop else None,
        )
        rows.append(result)
    if sum(r["full_redraw"]["different"] for r in rows) != raw["different"]:
        raise ValueError(f"row bands do not cover the source image in {key}")
    return dict(id=name, detected=body_count, total_detections=len(raw["lines"]), rows=rows)


def aggregate(cases):
    rows = [r for c in cases for r in c["rows"]]
    values = summary(cases)
    values["total_detections"] = sum(c["total_detections"] for c in cases)
    values["indices_correct"] = sum(r["indices_correct"] for r in rows)
    icons = [icon for r in rows for icon in r["icon_detections"]]
    values["icon_detections"] = len(icons)
    values["enabled_icons"] = sum(icon["enabled"] for icon in icons)
    values["full_frame"] = summary([dict(detected=0, rows=[
        dict(correct=True, redraw=r["full_redraw"], replacement=r["full_replacement"])
        for r in rows])])
    for key in ["detected", "ocr_correct"]:
        del values["full_frame"][key]
    for stage in ("redraw", "replacement"):
        parts = [r[f"icon_{stage}"] for r in rows if r[f"icon_{stage}"]]
        if parts:
            values[f"icons_{stage}"] = dict(
                unchanged=sum(p["different"] == 0 for p in parts),
                different=sum(p["different"] for p in parts),
            )
    values["by_kind"] = {}
    for kind in dict.fromkeys(r["kind"] for r in rows):
        subset = [r for r in rows if r["kind"] == kind]
        values["by_kind"][kind] = summary([dict(detected=len(subset), rows=subset)])["replacement"]
    return values


def report(folder, cases):
    main = [measure(folder, c, False) for c in cases]
    control = [measure(folder, c, True) for c in cases]
    values = aggregate(main)
    ok = (
        values["rows"] == values["ocr_correct"] == values["indices_correct"] == values["total_detections"]
        and values["icons_replacement"]["different"] == 0
        and min(values[key]["minimum"] for key in ("redraw", "replacement")) >= 0.99
    )
    return dict(ok=ok, current=values, text_only=aggregate(control), cases=main, control_cases=control)


def compare(executable, jobs, images):
    cases = read(FIXTURES / "cases.json")["cases"]
    with tempfile.TemporaryDirectory(prefix="anytext-fresh-") as tmp:
        folder = Path(tmp)
        paths = []
        for case in cases:
            name = case["id"]
            for filename, digest in case["checksums"].items():
                if sha256(FIXTURES / filename) != digest:
                    raise ValueError(f"fixture changed: {filename}")
            source = folder / f"{name}.png"
            shutil.copyfile(FIXTURES / source.name, source)
            text = folder / f"{name}_text.png"
            with Image.open(source) as image:
                image.crop((0, 0, case["icon_x"] - 4, image.height)).save(text)
            for path in (source, text):
                path.with_suffix(".txt").write_text(
                    "\n".join(r["target"] for r in case["rows"]), encoding="utf-8"
                )
                paths.append(path)

        def run(path):
            subprocess.run([executable, path], check=True, cwd=folder, stdout=subprocess.DEVNULL)

        with ThreadPoolExecutor(jobs) as pool:
            list(pool.map(run, paths))
        results = report(folder, cases)
        if images:
            images.mkdir(parents=True, exist_ok=True)
            for case in cases:
                output = f"{case['id']}.out.png"
                shutil.copyfile(folder / output, images / output)
        return results


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--probe", type=Path)
    parser.add_argument("--jobs", type=int, choices=range(1, 5), default=2)
    parser.add_argument("--images", type=Path, help="optional folder for complete replacement screenshots")
    args = parser.parse_args()
    if args.probe:
        probe = args.probe.resolve(strict=True)
    else:
        subprocess.run(
            ["cargo", "build", "--offline", "--locked", "--release", "--example", "probe"],
            cwd=RUST, check=True,
        )
        probe = RUST / "target/release/examples/probe.exe"
    results = compare(probe, args.jobs, args.images)
    save(RUST / "reports/fresh.json", results)
    print(json.dumps(dict(ok=results["ok"], current=results["current"], text_only=results["text_only"]), indent=2))
    raise SystemExit(0 if results["ok"] else 1)
