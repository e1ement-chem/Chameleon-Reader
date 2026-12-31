"""Time first and repeated scaled text rendering on a controlled Chinese page.

A test-only switch disables scaled glyph prewarming on the same thread.
The test compares each frame byte-for-byte. No user files or desktop
windows are opened. Timing samples are observations, not acceptance gates.
"""

import json
import statistics
import subprocess
from pathlib import Path

RUST = Path(__file__).resolve().parents[2]
TEST = "reader::quality::sampling::performance::scaled_pages"


def run():
    task = subprocess.run(
        [
            "cargo",
            "test",
            "--lib",
            "--offline",
            "--release",
            "--locked",
            TEST,
            "--",
            "--ignored",
            "--exact",
            "--nocapture",
        ],
        cwd=RUST,
        check=True,
        stdout=subprocess.PIPE,
        encoding="utf-8",
    )
    summary = next(line for line in task.stdout.splitlines() if line.startswith("CLARITY_TIMES "))
    report = json.loads(summary.partition(" ")[2])
    report["scope"] = (
        "Synthetic Microsoft YaHei body text, Auto, 1792 x 416 pixels. "
        "Layout, OCR, desktop presentation and image equality checks are outside the timed section. "
        "Cold resets only the high-resolution glyph cache. Serial disables the new scaled prewarm. "
        "Each case alternates method order over five measured pairs after one unmeasured pair."
    )
    report["frames_equal"] = True
    for row in report["cases"]:
        for k in ("serial", "prewarm"):
            for stage in ("cold", "warm"):
                row[k][stage + "_median_ms"] = statistics.median(row[k][stage + "_us"]) / 1000
        row["cold_speedup"] = row["serial"]["cold_median_ms"] / max(
            0.001, row["prewarm"]["cold_median_ms"]
        )
        print(
            f"{row['percent']:3d}% {'partial' if row['partial'] else 'full':7s}"
            f" {row['unique']:4d} unique"
            f" {row['serial']['cold_median_ms']:8.3f} -> {row['prewarm']['cold_median_ms']:8.3f} ms"
            f" repeat {row['prewarm']['warm_median_ms']:7.3f} ms"
        )
    target = RUST / "reports" / "clarity-performance.json"
    target.parent.mkdir(exist_ok=True)
    target.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(f"{report['pixel_comparisons']} identical RGB comparisons")


if __name__ == "__main__":
    run()
