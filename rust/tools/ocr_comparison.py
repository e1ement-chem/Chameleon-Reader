"""Check the complete release on a fixed annotated screenshot suite.

The probe gets only PNGs. No labels, CSS, OCR answers or target images
are copied to the worker folders. All files it writes are temporary.
"""

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TESTS = ROOT / "tests"
TARGET = ROOT / "target"
OUT = ROOT / "reports" / "ocr-comparison71.json"


def digest(file):
    with file.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def fixtures():
    def load(path):
        return json.loads((TESTS / path).read_text(encoding="utf8"))

    labels = {}
    for row in load("fonts/manifest.json"):
        labels["fonts/" + row["stem"]] = [line["source"] for line in row["rows"]]
    for group in ["mixed", "multiface"]:
        manifest = load(group + "/cases.json")
        for row in manifest["cases"]:
            labels[group + "/" + row["id"]] = manifest["groups"][row["group"]]["text"]
    for group in ["fresh", "paragraph-qa"]:
        for row in load(group + "/cases.json")["cases"]:
            labels[group + "/" + row["id"]] = [line["source"] for line in row["rows"]]
    return labels


def probe(exe, models, images, folder):
    folder.mkdir()
    tool = folder / "probe.exe"
    shutil.copyfile(exe, tool)
    (folder / "models").mkdir()
    for model in models:
        shutil.copyfile(model, folder / "models" / model.name)
    env = {**os.environ, "LOCALAPPDATA": str(folder / "profile")}
    result = {}
    # Bound the model process lifetime on large input sets.
    for start in range(0, len(images), 4):
        names = images[start : start + 4]
        paths = [folder / f"{start + i}.png" for i in range(len(names))]
        for key, out in zip(names, paths):
            shutil.copyfile(TESTS / (key + ".png"), out)
        subprocess.run(
            [tool, *paths],
            cwd=folder,
            env=env,
            stdout=subprocess.DEVNULL,
            check=True,
            creationflags=subprocess.CREATE_NO_WINDOW,
            timeout=360,
        )
        for name, path in zip(names, paths):
            data = json.loads(path.with_suffix(".probe.json").read_text(encoding="utf8"))
            result[name] = [line["text"] for line in data["lines"]]
        print(folder.name, len(result), "/", len(images), flush=True)
    return result


def exact_rows(expected, observed):
    # Ordered longest common subsequence. A split or lost line must fail,
    # without shifting the comparison for every later line in the image.
    score = [0] * (len(observed) + 1)
    for text in expected:
        row = [0]
        for j, found in enumerate(observed):
            row.append(score[j] + 1 if text == found else max(score[j + 1], row[-1]))
        score = row
    return score[-1]


def edits(a, b):
    if a == b:
        return 0
    dp = list(range(len(b) + 1))
    for i, left in enumerate(a, 1):
        current = [i]
        for j, right in enumerate(b, 1):
            current.append(min(current[-1] + 1, dp[j] + 1, dp[j - 1] + int(left != right)))
        dp = current
    return dp[-1]


def metrics(expected, found):
    def compact(rows):
        return ["".join(line.split()) for line in rows]

    return dict(
        expected=len(expected),
        detected=len(found),
        exact=exact_rows(expected, found),
        whitespace_insensitive=exact_rows(compact(expected), compact(found)),
        at_index=sum(a == b for a, b in zip(expected, found)),
        characters=len("\n".join(expected)),
        edits=edits("\n".join(expected), "\n".join(found)),
        frame_exact=int(expected == found),
    )


def stats(records, mode):
    items = [record[mode]["metrics"] for record in records]
    totals = {k: sum(r[k] for r in items) for k in items[0]}
    totals["images"] = len(items)
    totals["exact_rate"] = totals["exact"] / totals["expected"]
    totals["precision"] = totals["exact"] / max(1, totals["detected"])
    totals["character_error_rate"] = totals["edits"] / totals["characters"]
    return totals


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--full", type=Path, default=ROOT.parent / "anytext/models69")
    parser.add_argument("--exe", type=Path)
    parser.add_argument("--output", type=Path, default=OUT)
    args = parser.parse_args()
    if args.exe is None:
        subprocess.run(
            ["cargo", "build", "--release", "--locked", "--offline", "--example", "probe"],
            cwd=ROOT,
            check=True,
        )
    exe = (args.exe or TARGET / "release/examples/probe.exe").resolve(strict=True)
    labels = fixtures()
    models = {
        "full": [args.full / f"PP-OCRv6_{part}_medium.onnx" for part in ("det", "rec")]
        + [args.full / "ch_PP-OCRv5_rec_server.onnx"],
    }
    hashes = {mode: {m.name: digest(m) for m in files} for mode, files in models.items()}
    images = list(labels)
    inputs = {name: digest(TESTS / (name + ".png")) for name in images}
    with tempfile.TemporaryDirectory(dir=TARGET, prefix="comparison65-") as d:
        root = Path(d)
        binary = root / "probe.exe"
        shutil.copyfile(exe, binary)
        checksum = digest(binary)
        data = {"full": probe(binary, models["full"], images, root / "full")}
    records = []
    for name, expected in labels.items():
        item = {"id": name, "sha256": inputs[name], "expected": expected}
        for mode, values in data.items():
            item[mode] = {"actual": values[name], "metrics": metrics(expected, values[name])}
        records.append(item)
    summary = {m: stats(records, m) for m in models}
    groups = {
        group: {
            mode: stats([row for row in records if row["id"].startswith(group + "/")], mode)
            for mode in models
        }
        for group in sorted({key.split("/")[0] for key in labels})
    }
    output = dict(
        ok=True,
        probe_sha256=checksum,
        models=hashes,
        summary=summary,
        groups=groups,
        metric="Exact Unicode lines in order, including spaces and punctuation. Count maximum ordered one-to-one matches per image, divided by labeled lines. Extra detections lower precision. Character edit distance includes line breaks.",
        fonts="System and full font pack",
        scope="Existing annotated fonts, mixed, multiface, fresh and paragraph-qa suites. Raw PNG input only. Final recognition after the same Rust font fitting, normal mode. Multiple sizes repeat content. No claim for arbitrary pages.",
        unique_texts=len({line for expected in labels.values() for line in expected}),
        cases=records,
    )
    args.output.parent.mkdir(exist_ok=True, parents=True)
    args.output.write_text(json.dumps(output, indent=2, ensure_ascii=False), encoding="utf8")
    print(json.dumps(summary))


if __name__ == "__main__":
    main()
