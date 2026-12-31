"""Run offline controller tests. All source text and image data are synthetic."""

import json
import subprocess
from pathlib import Path

HERE = Path(__file__).resolve().parent
RUST = HERE.parents[1]


def run():
    result = subprocess.run(
        [
            "cargo",
            "test",
            "--offline",
            "--locked",
            "--release",
            "--test",
            "reading_flow",
            "--",
            "--include-ignored",
            "--nocapture",
            "--test-threads=1",
        ],
        cwd=RUST,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        encoding="utf-8",
        errors="replace",
    )
    if result.returncode:
        print(result.stdout)
        result.check_returncode()
    data = {}
    for line in result.stdout.splitlines():
        if "FLOW_" in line:
            key, payload = line.split("FLOW_", 1)[1].split(" ", 1)
            data[key] = json.loads(payload)
    assert len(data["LONG"]) == 12
    assert all(item["restore_misses"] == 0 for item in data["LONG"])
    assert all(item.get("reopened_visible", 1) > 0 for item in data["EDGES"])
    failed = next(row for row in data["EDGES"] if row["scenario"] == "presentation_failed")
    assert failed == dict(scenario="presentation_failed", error=True, saved=[], offset=0)
    data["verified"] = True
    data["method"] = (
        "Reading controller with in-memory presentation and bookmark storage. "
        "Timings exclude rendering, OCR and disk IO. Next is the upper median of 24 turns; "
        "reverse is the median of 5 turns after clearing history at the current position."
    )
    (HERE / "flow.json").write_text(
        json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
    )
    for row in data["LONG"]:
        print(
            f"{'Latin' if row['latin'] else 'Mixed'} {row['mib']:2} MiB {row['step']:<6}"
            f" next {row['next_median_us']:5} us   reopened previous {row['prev_after_reopen_median_us']:6} us"
        )


if __name__ == "__main__":
    run()
