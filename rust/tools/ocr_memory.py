"""Compare isolated detector / recognizer stages using only bundled artwork."""

import argparse
import hashlib
import json
import shutil
import statistics
import subprocess
import tempfile
from pathlib import Path

import win32process

ROOT = Path(__file__).resolve().parents[1]
EXE = ROOT / "target/release/examples/ocr_memory.exe"
MODELS = ROOT.parent / "anytext/models69"
MIB = 1024**2


def run(exe, models):
    stages, cases = {}, []
    with subprocess.Popen(
        [exe, models],
        stdout=subprocess.PIPE,
        encoding="utf8",
        creationflags=subprocess.CREATE_NO_WINDOW,
    ) as process:
        for raw in process.stdout:
            row = json.loads(raw)
            if "stage" not in row:
                cases.append(row)
                continue
            m = win32process.GetProcessMemoryInfo(process._handle)
            stages[row["stage"]] = dict(
                ms=row["ms"],
                private_mib=m.get("PrivateUsage", m["PagefileUsage"]) / MIB,
                working_mib=m["WorkingSetSize"] / MIB,
                peak_commit_mib=m["PeakPagefileUsage"] / MIB,
            )
    if process.returncode or len(stages) != 8 or len(cases) != 3:
        raise RuntimeError("Probe did not complete")
    return stages, cases


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path)
    parser.add_argument("--models", type=Path, default=MODELS)
    parser.add_argument("--medium-only", action="store_true")
    parser.add_argument("--runs", type=int, choices=range(1, 11), default=3)
    parser.add_argument("--report", type=Path, default=ROOT / "reports/ocr-memory.json")
    args = parser.parse_args()
    if args.exe is None:
        subprocess.run(
            ["cargo", "build", "--release", "--locked", "--offline", "--example", "ocr_memory"],
            cwd=ROOT,
            check=True,
        )
    exe = (args.exe or EXE).resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="reader-models-") as d:
        models = args.models.resolve(strict=True)
        if args.medium_only:
            for k in ("rec", "det"):
                shutil.copy(models / f"PP-OCRv6_{k}_medium.onnx", d)
            models = Path(d)
        files = sorted(path.name for path in models.glob("*.onnx"))
        runs = [run(exe, models) for _ in range(args.runs)]
    sample = runs[0][1]
    if any(other != sample for _, other in runs):
        raise RuntimeError("Inconsistent OCR results")
    median = {
        k: {col: round(statistics.median(s[k][col] for s, _ in runs), 2) for col in fields}
        for k, fields in runs[0][0].items()
    }
    record = dict(
        ok=True,
        models_available=files,
        medium_only=args.medium_only,
        exe_sha256=hashlib.sha256(exe.read_bytes()).hexdigest(),
        scope="Independent Windows process, local five-row fixture, 3 by 5 repeated fixture, original again. Five decoded rows per stage. Excludes UI and font fitting.",
        median=median,
        observations=[s for s, _ in runs],
        cases=sample,
    )
    args.report.parent.mkdir(parents=True, exist_ok=True)
    args.report.write_text(json.dumps(record, ensure_ascii=False, indent=2), encoding="utf8")
    print(json.dumps(median))


if __name__ == "__main__":
    main()
