"""Offline, synthetic-only cross-process style memory regression.

From rust/ run "python tools/style_memory_check.py --full". All files used for
runtime state live inside a dedicated temporary LOCALAPPDATA. Use --out to
save aggregates, never raw screenshots, OCR text, names or comparison hashes.
"""
import argparse
import json
import os
from pathlib import Path
import statistics
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
BUILD = "cargo build --offline --release --example style_memory_check"
EXPECTED = {"new": 30, "latin_new": 20, "ocr_new": 6, "wrong": 1,
            "suite88": 88, "suite": 588}


def check(condition, message):
    if not condition:
        raise RuntimeError(message)


def aggregate(pairs):
    off, on = pairs[0]
    base = off["rows"]
    after = on["rows"]
    ids = [r["id"] for r in base]
    count = EXPECTED[on["group"]]
    check(len(ids) == count, "unexpected fixture count")
    for pair in pairs:
        for trial in pair:
            check([r["id"] for r in trial["rows"]] == ids, "fixture order mismatch")
    result = {"items": count, "process_pairs": len(pairs), "loaded": on["loaded"],
              "entries_after": on["entries"], "bytes_after": on["bytes"],
              "trials": [b["attempts"] for _, b in pairs],
              "verified_hits": [b["hits"] for _, b in pairs]}
    for side, key in enumerate(["off", "on"]):
        values = [pair[side]["ms"] for pair in pairs]
        result[key + "_ms"] = [round(v, 2) for v in values]
        result[key + "_median_ms"] = round(statistics.median(values), 2)
    result["speedup"] = round(result["off_median_ms"] / result["on_median_ms"], 3)
    if "detected" in base[0]:
        result["expected_lines"] = 30
        for key in ["detected", "correct"]:
            result[key + "_lines_off_on"] = [sum(r[key] for r in batch) for batch in (base, after)]
            check(result[key + "_lines_off_on"][0] <= result[key + "_lines_off_on"][1],
                  f"fewer OCR {key} rows")
    for key in ("proof", "replacement"):
        if key not in base[0]:
            continue
        equal, better, worse, low = 0, 0, [], []
        for a, b in zip(base, after):
            if a[key][0] == b[key][0]:
                equal += 1
            if b[key][1] < a[key][1]:
                worse.append(b["id"])
            if b[key][1] > a[key][1]:
                better += 1
            if b[key][1] < 0.99:
                low.append([b["id"], round(a[key][1], 6), round(b[key][1], 6)])
        result[key] = {
            "ink_ge99_off_on": [sum(r[key][1] >= .99 for r in batch) for batch in (base, after)],
            "identical_outputs": equal,
            "improved": better,
            "worse": worse,
            "below_99_id_off_on": low,
        }
        for a, b in pairs:
            regressions = [x["id"] for x, y in zip(a["rows"], b["rows"])
                           if y[key][1] + 1e-10 < x[key][1]]
            check(not regressions, f"{key}: ink regression in {regressions}")
    return result


def run(exe, profile, repeats, full):
    (profile / "isolated-test-profile").touch()
    memory = profile / "Chameleon" / "font-memory-v1.bin"
    env = dict(os.environ, LOCALAPPDATA=str(profile), TEMP=str(profile), TMP=str(profile))

    def launch(group, enabled=True):
        raw = subprocess.check_output([exe, group, "on" if enabled else "off"], cwd=ROOT, env=env)
        result = json.loads(raw)
        check(result["enabled"] == enabled, "setting ignored")
        if not enabled:
            check(not any(result[k] for k in ["loaded", "attempts", "hits", "entries"]),
                  "disabled process used style memory")
        return result

    def prepare(seed):
        launch("clear", False)
        check(not memory.exists(), "clear failed while disabled")
        if seed is None:
            return b""
        learning = launch(seed)
        data = memory.read_bytes()
        check(learning["loaded"] == 0 and len(data) == 24 + 15 * learning["entries"] <= 984,
              f"unexpected memory size for {seed}")
        return data

    report = {
        "reproduce": f"python tools/style_memory_check.py {'--full ' if full else ''}--repeats {repeats}",
        "method": [
            "每次使用新进程，仅共享临时测试配置，不复用上一帧图像或 OCR 文本。关闭和开启依次记为 off、on。",
            "计时从字形索引就绪、OCR 模型载入、PNG 解码与取样完成后开始，包含样式查询、完整验证、回退与保存，排除验收用的最终绘图。并发负载及本机字体可能影响结果。",
            "new 组从六段合成 Edge 截图中各取第一行学习。更换进程后，向每个其余行独立提供正确文字，共 30 行，禁用相邻行先验。",
            "ocr_new 组用 OCR 学习六段首行，再将余下 30 行作为六张新图识别，计入检测与正常的相邻行复用。逐行核对文字，按图核对重绘。",
            "latin_new 组先用 latin-1.25 学习 20 行，再反向使用配对图测试不同内容的原文与换文。两轮均提供正确文字。",
            "wrong 组只学习 17 px 微软雅黑，再识别另一条 17 px 等线正文，检查验证失败后能否按常规检索得到相同结果。",
            "suite88 组和 suite 组为给定文字的 88 行子集与 588 行完整压力测试，从空记忆开始连续学习和淘汰。",
            "每组报告单进程总耗时。质量统计取第一对，每一对均检查墨迹区严格 RGB 一致率有无下降。测试仅在内存中比较渲染结果摘要。",
        ],
        "retention": {"entries_max": 64, "bytes_max": 984, "expires_days": 30},
        "checks": {},
    }
    data = prepare("wrong_seed")
    check(launch("status")["entries"] == 1, "fresh process did not load the learned face")
    for key, bad in {"corrupt": data[:-1] + bytes([data[-1] ^ 1]),
                     "catalog_changed": data[:8] + bytes([data[8] ^ 1]) + data[9:],
                     "oversize": bytes(985)}.items():
        memory.write_bytes(bad)
        check(launch("status")["entries"] == 0 and not memory.exists(), f"accepted {key}")
    report["invalid_files_rejected"] = ["corrupt", "catalog_changed", "oversize"]
    groups = [("wrong_seed", "wrong", repeats), ("seed", "new", repeats),
              ("ocr_seed", "ocr_new", repeats), ("latin_seed", "latin_new", repeats),
              (None, "suite88", repeats)]
    if full:
        groups.append((None, "suite", 1))
    for seed, group, n in groups:
        data = prepare(seed)
        pairs = []
        for trial in range(n):
            if data:
                memory.write_bytes(data)
            elif trial > 0:
                launch("clear", False)
            for enabled in (False, True) if trial % 2 == 0 else (True, False):
                if enabled:
                    b = launch(group)
                    if seed:
                        check(b["loaded"] > 0, "expected persisted styles")
                else:
                    before = memory.read_bytes() if memory.exists() else None
                    a = launch(group, False)
                    after = memory.read_bytes() if memory.exists() else None
                    check(before == after, "disabled process modified style file")
            if group == "wrong":
                check(b["attempts"] == 1 and b["hits"] == 0
                      and a["rows"][0]["face"] == b["rows"][0]["face"],
                      "wrong candidate escaped full-line validation")
            pairs.append((a, b))
        result = aggregate(pairs)
        report["checks"][group] = result
        print(group, result["off_median_ms"], result["on_median_ms"], result["speedup"],
              result["verified_hits"], flush=True)
    launch("clear")
    check(not memory.exists(), "clear failed while enabled")
    report["clear_on_off_and_disabled_no_writes"] = True
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--full", action="store_true", help="include 588 supplied-text pairs")
    parser.add_argument("--repeats", type=int, choices=range(1, 11), default=3)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="chameleon-style-") as where:
        profile = Path(where).resolve()
        exe = args.exe
        if not exe:
            subprocess.run(BUILD.split(), cwd=ROOT, check=True, env=dict(os.environ, LOCALAPPDATA=where))
            exe = ROOT / "target/release/examples/style_memory_check.exe"
        report = run(exe.resolve(), profile, args.repeats, args.full)
    contents = json.dumps(report, ensure_ascii=False, indent=2)
    if args.out:
        args.out.write_text(contents + "\n", encoding="utf8")
    else:
        print(contents)


if __name__ == "__main__":
    main()
