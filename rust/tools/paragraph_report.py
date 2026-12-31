"""Publish the frozen first pass and the later recheck as one offline report."""

import argparse
import base64
import io
import json
from pathlib import Path

import numpy as np
import paragraph_qa as qa
from PIL import Image


def assets(meta, first, final):
    images = []
    seen = {}

    def picture(path):
        with Image.open(path) as raw:
            rgb = raw.convert("RGB")
        key = rgb.size, qa.digest(rgb.tobytes())
        if key not in seen:
            buf = io.BytesIO()
            rgb.save(buf, format="PNG", optimize=True)
            seen[key] = len(images)
            images.append("data:image/png;base64," + base64.b64encode(buf.getvalue()).decode("ascii"))
        return seen[key]

    pages = []
    for case in meta["cases"]:
        key = case["id"]
        page = dict(case)
        page["pictures"] = {
            "source": picture(qa.DATA / f"{key}.png"),
            "target": picture(qa.DATA / f"{key}.target.png"),
        }
        for run, folder in (("first", first), ("final", final)):
            rows = qa.read(folder / key / "analysis.json")
            outputs = qa.read(folder / key / "outputs.json")
            if run == "final":
                assert rows["source_limits"] == [
                    len(row["text"]) if row["enabled"] else 0 for row in rows["lines"]
                ]
                page["limits"] = rows["source_limits"]
                page["layouts"] = {
                    name: [line["text"] for line in outputs[name]["lines"]]
                    for name in ("flow", "paragraphs", "source_limits")
                }
            for stage in qa.STAGES:
                if stage == "source_limits" and run == "first":
                    continue
                page["pictures"][f"{run}_{stage}"] = picture(folder / key / f"{stage}.png")
        pages.append(page)
    return pages, images


def compare(folder, meta):
    result = qa.summarize(folder, meta)
    if qa.read(folder / "summary.json") != result:
        raise ValueError(f"stored metrics do not match local frames in {folder}")
    return result


def report(first, final, output):
    meta = qa.manifest()
    before = compare(first, meta)
    now = compare(final, meta)
    pages, images = assets(meta, first, final)
    # No additional reading pass is needed when the two bitmaps are identical.
    equal = sum(
        np.array_equal(
            qa.rgb(final / c["id"] / "source_limits.png"), qa.rgb(final / c["id"] / "auto.png")
        )
        for c in meta["cases"]
    )
    body = dict(before=before, now=now, pages=pages, images=images, same_output=equal)
    template = (qa.DATA / "report.html").read_text(encoding="utf-8")
    data = json.dumps(body, ensure_ascii=False, separators=(",", ":")).replace("<", "\\u003c")
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(template.replace("__PAYLOAD__", data), encoding="utf-8")
    print(
        f"{output}  {len(images)} unique bitmaps, {equal}/{len(pages)} identical fixed and source-limited TXT outputs"
    )


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--first", type=Path, default=qa.REPORT / "first")
    p.add_argument("--final", type=Path, default=qa.REPORT / "final")
    p.add_argument("--output", type=Path, default=qa.REPORT / "index.html")
    args = p.parse_args()
    report(args.first, args.final, args.output)
