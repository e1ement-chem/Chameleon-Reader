"""Measure same-copy rendering and hold-out replacement at three real display scales.

Use only the checked-in synthetic fixtures. No screen capture or user profile.
"""

import json
import os
import re
import subprocess
import tempfile
from pathlib import Path

import numpy as np
from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
EXE = ROOT / "target/release/examples/refill_study.exe"
SAMPLES = ROOT / "tests/wordflow"
REPORT = ROOT / "reports/refill65.json"
EXTRA = [
    "multiface/board.png",
    "multiface/office.png",
    "multiface/gray.png",
    "adaptive/desk-100.png",
    "adaptive/night-100.png",
    "mixed/0_0.png",
    "mixed/1_0.png",
    "fresh/station.png",
]


def rgb(path):
    with Image.open(path) as im:
        return np.asarray(im.convert("RGB"))


def score(actual, ref):
    assert actual.shape == ref.shape
    delta = np.any(actual != ref, axis=2)
    ink = np.any((actual != 255) | (ref != 255), axis=2)
    return dict(changed=int(delta.sum()), ink=int(ink.sum()))


def run():
    subprocess.run(
        ["cargo", "build", "--release", "--locked", "--offline", "--example", "refill_study"],
        cwd=ROOT,
        check=True,
    )
    out = ROOT / "target/refill65"
    out.mkdir(exist_ok=True, parents=True)
    test = json.loads((SAMPLES / "test.json").read_text("utf8"))

    def plain(key):
        return [re.sub("</?span>", "", s) for s in test[key]]

    book = out / "replacement.txt"
    book.write_text("\n".join(plain("target")), encoding="utf8")
    scales = [100, 125, 150]
    with tempfile.TemporaryDirectory(dir=ROOT / "target") as appdata:

        def probe(name, inputs):
            subprocess.run(
                [EXE, out / name, *inputs],
                cwd=ROOT,
                env={**os.environ, "LOCALAPPDATA": appdata},
                creationflags=subprocess.CREATE_NO_WINDOW,
                check=True,
            )
            return json.loads((out / name / "results.json").read_text("utf8"))

        normal = probe("current", [ROOT / "tests" / name for name in EXTRA])
        sets = probe("wordflow", ["--text", book] + [SAMPLES / f"source{scale}.png" for scale in scales])
    rows = []
    for i, (scale, result) in enumerate(zip(scales, sets, strict=True)):
        source = rgb(SAMPLES / f"source{scale}.png")
        target = rgb(SAMPLES / f"target{scale}.png")
        inputs = out / "wordflow" / str(i)
        raw = rgb(inputs / "refilled.png")
        assert [r["text"] for r in result["lines"]] == plain("inputs")
        assert [r["refilled"] for r in result["lines"]] == plain("inputs")
        assert (inputs / "novel.txt").read_text("utf8").splitlines() == plain("target")
        assert all(
            not r["kept"] and not r["clipped"] and r["source_spans"] == 1 for r in result["lines"]
        )
        assert all(r["latin"] is not None for r in result["lines"])
        refill = score(raw, source)
        assert result["all"]["changed"] == refill["changed"]
        assert result["shifted"]["changed"] > refill["changed"]
        novel = score(rgb(inputs / "novel.png"), target)
        assert novel["changed"] * 100 < novel["ink"]
        rows.append(
            dict(
                scale=scale,
                refill=refill,
                replacement=novel,
                control=result["shifted"],
                details=result["lines"],
            )
        )
    extra = {
        key: sum(r["all"][key] for r in normal)
        for key in ("rows", "ink", "changed", "skipped", "clipped")
    }
    record = dict(ok=True, browser=test["browser"], study=rows, extra_summary=extra, extra=normal)
    REPORT.parent.mkdir(exist_ok=True)
    REPORT.write_text(json.dumps(record, ensure_ascii=False, indent=2), encoding="utf8")
    print("independent renders", [{k: r[k] for k in ("scale", "refill", "replacement")} for r in rows])


if __name__ == "__main__":
    run()
