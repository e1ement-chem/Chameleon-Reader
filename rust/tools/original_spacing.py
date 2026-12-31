"""Measure physical pitch independently of replacement rendering.

From rust/ on Windows: python tools/original_spacing.py --output target/original-spacing.json
The Rust probe receives only synthetic images, crop bounds and, for the
corrected-text control, a transcription. CSS and scale stay in this scorer.
"""

import argparse
import json
import os
import subprocess
import tempfile
from pathlib import Path
from statistics import mean, median

ROOT = Path(__file__).resolve().parents[1]
SAMPLES = ("spacing", "spacing/holdout", "original-spacing")


def capture(exe):
    with tempfile.TemporaryDirectory(prefix="chameleon-source-pitch-") as tmp:
        profile = Path(tmp).resolve()
        (profile / "spacing-estimate-test").touch()
        env = dict(os.environ, LOCALAPPDATA=str(profile), TEMP=tmp, TMP=tmp)
        if not exe:
            subprocess.run(
                ["cargo", "build", "--release", "--offline", "--example", "original_spacing"],
                check=True,
                env=env,
                cwd=ROOT,
            )
            exe = ROOT / "target/release/examples/original_spacing.exe"
        details = profile / "measurement.json"
        subprocess.run([exe.resolve(), details, ROOT / "tests"], check=True, env=env, cwd=ROOT)
        return json.loads(details.read_bytes())


def analyze(data):
    latin = [r for r in data if r["group"] == "fonts"]
    data = [r for r in data if r["group"] != "fonts"]
    if len(latin) != 60:
        raise ValueError("expected three 20-row Latin groups")
    measured = [r["supplied"] for r in latin if r["supplied"] is not None]
    reference = {}
    for group in SAMPLES:
        spec = json.loads((ROOT / "tests" / group / "manifest.json").read_bytes())
        for frame in spec["frames"]:
            for index, row in enumerate(frame["rows"]):
                reference[group, frame["stem"], index] = (row["css_em"] + row["css_spacing"]) * frame[
                    "scale"
                ]
    if {(r["group"], r["stem"], r["row"]) for r in data} != set(reference) or len(data) != len(
        reference
    ):
        raise ValueError("unexpected test rows")

    def expected(r):
        return reference[r["group"], r["stem"], r["row"]]

    def summary(rows, field):
        estimates = [row[field] for row in rows if row[field] is not None]
        errors = [abs(row[field]["pitch"] - expected(row)) for row in rows if row[field] is not None]
        if not estimates:
            raise ValueError(f"No recoverable measurements in {field}")
        return dict(
            total=len(rows),
            estimated=len(estimates),
            reliable=sum(m["reliable"] for m in estimates),
            mask_support=sum(m["mask"] for m in estimates),
            mae_px=round(mean(errors), 6),
            max_error_px=round(max(errors), 6),
            within_005_px=sum(e <= 0.05 for e in errors),
            within_010_px=sum(e <= 0.1 for e in errors),
            median_us=median(m["us"] for m in estimates),
        )

    existing = [r for r in data if r["group"] != "original-spacing"]
    new = [r for r in data if r["group"] == "original-spacing"]
    totals = dict(
        existing_supplied=summary(existing, "supplied"),
        new_supplied=summary(new, "supplied"),
        new_ocr=summary(new, "ocr"),
        new_without_pens=summary(new, "no_pens"),
        ocr_transcript_identical=sum(r["ocr_correct"] for r in new),
        latin_supplied=dict(
            total=len(latin),
            estimated=len(measured),
            abstained=len(latin) - len(measured),
            mask_support=sum(v["mask"] for v in measured),
            within_001_px_of_zero=sum(abs(v["tracking"]) <= 0.01 for v in measured),
            maximum_abs_tracking_px=max((abs(v["tracking"]) for v in measured), default=None),
            unverified_rows=[
                f"{row['stem']}/{row['row'] + 1}" for row in latin if row["supplied"] is None
            ],
        ),
    )
    details = []
    for row in new:
        detail = dict(
            id=f"{row['stem']}/{row['row'] + 1}",
            expected_pitch_px=round(expected(row), 6),
            ocr_transcript_identical=row["ocr_correct"],
        )
        for key in ("supplied", "ocr", "no_pens"):
            item = row[key]
            detail[key] = (
                None
                if item is None
                else {
                    k: round(v, 6) if isinstance(v, float) else v for k, v in item.items() if k != "us"
                }
            )
        details.append(detail)
    return dict(
        reproduce="python tools/original_spacing.py --output target/original-spacing.json",
        method=[
            "使用旧版 137 行和本次新增 32 行本地合成 Edge 截图，均按实际画布裁出整行。字号、字距、浏览器缩放仅用于事后评分。",
            "目标步距为 CSS 字号与 letter-spacing 之和乘以设备缩放。评分单位为物理像素。相同的可见位图可能对应不同字号和字距组合。",
            "附加字距为实测全角笔位步距减去所匹配字体的常规前进宽度，可能包含栅格字号的取整补偿，不能直接当作 CSS 值。",
            "笔画间隙用擦除遮罩中的字面横向投影测量。高可信轮廓仅保留有原图支持的笔芯，轮廓不可靠时改用遮罩边界。标点、数字不参与汉字步距配对。",
            "supplied 提供真实转写。ocr 只提供行图并执行逐行识别，不测试自动分行。no_pens 移除笔位、局部样式和原 tracking，保留转写、估计字体尺寸和原图遮罩，检验无笔位回退。",
            "另测 tests/fonts 现有 latin-1、labels-1.0625、latin-1.25 三组西文截图，给定正确转写，检查额外字距与零的偏差。按字体的字偶距与逻辑字号修正自然宽度，只统计有共同字距证据的行。西文平均宽度仅用于显示，不用作汉字步距。",
            "可靠度衡量证据强度，并非正确概率。计时仅包含估算函数，排除 OCR 和字体初配。样本参与调试，不外推为任意页面的准确率。",
        ],
        summary=totals,
        additional_rows=details,
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--exe", type=Path)
    args = parser.parse_args()
    report = analyze(capture(args.exe))
    print(json.dumps(report["summary"], indent=2))
    if args.output:
        args.output.parent.mkdir(exist_ok=True, parents=True)
        args.output.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n", "utf8")


if __name__ == "__main__":
    main()
