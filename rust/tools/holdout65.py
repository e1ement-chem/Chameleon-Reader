"""Independent Edge reference for mixed-script replacement.

Run as tools/holdout65.py from the Rust project, optionally with the same
probe previously built against 6.4. Only the original PNG and new novel
string are passed to Rust. DOM data and the independent target stay here.
"""

import argparse
import hashlib
import json
import os
import subprocess
import tempfile
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFont
from playwright.sync_api import sync_playwright


def fixture(DIR):
    A = [
        "项目经理要求在本周完成 Project 的测试和文档整理，请及时更新。",
        "每日 Morning 例会的通知已经发给同事，参加人员请准时到场。",
        "在用户评论列表中，浏览器 Browser 会自动加载相关的简短内容。",
        "请核对所有订单、物流状态和 Office 中的收货清单，然后再归档。",
        "我们已经收到客户在 Review 页面写下的反馈意见，请仔细核对。",
        "这个季度的预算和计划将通过 Excel 文件发送给每一位项目成员。",
        "研发团队在周末之前需要更新版本Version信息并整理历史记录。",
        "团队新建的文档需要在发出前将标题、说明和Release版本统一。",
    ]
    B = [
        "清早，Orange 的招牌旁站着几个旅客。",
        "傍晚的雨停了，街道尽头出现了 River 的灯光。",
        "推开 Blue 的木门，她看到一张旧地图。",
        "她把篆刻的小印章交给 Flora 收藏。",
        "他沿着山脚的小溪一路前行，终于看到了 Lake 小镇。",
        "书架上 Diary 的封面已经有些褪色了。",
        "我在Travel笔记里画了一条通往海岸的路。",
        "街口的咖啡馆明天将会重新开业，店名叫Spring。",
    ]
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel="msedge", headless=True)
        page = browser.new_page(
            offline=True, viewport={"width": 740, "height": 344}, device_scale_factor=1
        )
        data = {
            "source_text": A,
            "target_text": B,
            "engine": browser.version,
            "scale": 1,
            "han": "Microsoft YaHei",
            "latin": "Arial",
            "han_size": 16,
            "latin_size": 18,
            "color": "#252a30",
        }
        for name, lines in [("source", A), ("target", B)]:
            page.set_content(
                """<!doctype html><meta charset="utf8"><style>*{margin:0;padding:0}body{background:white;color:#252a30;padding:12px 22px;font:400 16px/40px "Microsoft YaHei";white-space:pre}span{font:400 18px/40px Arial} p{height:40px}</style><div id="root"></div>"""
            )
            data[name + "_geometry"] = page.evaluate(
                r"""async lines=>{
       const elements=lines.map(text=>{
         const p=document.createElement("p");
         p.innerHTML=text.replace(/([A-Za-z]+)/g,"<span>$1</span>");
         root.append(p);
         return p;
       });
       await document.fonts.ready;
       return elements.map(p=>{
        const span=p.querySelector("span"),r=span.getBoundingClientRect();
        const runs=[];
        for (const node of p.childNodes) {
         const str=node.textContent;
         const part=(node.nodeType===Node.ELEMENT_NODE ? node.firstChild:node);
         for(let i=0;i<str.length;i++){
           const range=document.createRange();range.setStart(part,i);range.setEnd(part,i+1);
           const bounds=range.getBoundingClientRect();
           runs.push([str[i],bounds.left,bounds.right]);
         }
        }
        return {english:span.textContent,x:r.left,right:r.right,y:r.top,bottom:r.bottom,characters:runs,top:p.getBoundingClientRect().top};
       });
      }""",
                lines,
            )
            page.screenshot(path=str(DIR / (name + ".png")))
        browser.close()
    (DIR / "replacement.txt").write_text("\n".join(B), encoding="utf8")
    (DIR / "expected.json").write_text(json.dumps(data, ensure_ascii=False, indent=2), encoding="utf8")
    print(
        data["engine"],
        [(r["x"], s["x"]) for r, s in zip(data["source_geometry"], data["target_geometry"])],
    )


def load_rgb(path):
    return np.asarray(Image.open(path).convert("RGB"), dtype=np.int16)


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def score(a, b):
    if a.shape != b.shape:
        raise ValueError("Viewport dimensions differ")
    delta = np.abs(a - b)
    changed = delta.max(axis=2)
    ink = int(((a != 255) | (b != 255)).any(axis=2).sum())
    count = int((changed > 0).sum())
    return dict(
        changed=count,
        ink=ink,
        difference=count / max(ink, 1),
        exact=1 - count / max(ink, 1),
        frame_fraction=count / changed.size,
        mean_ink_channel_error=round(float(delta.sum()) / max(ink * 3, 1), 6),
        changed_gt_32=int((changed > 32).sum()),
    )


def distinct(chars):
    return sorted(
        {f"{c['face']['family']} {c['face']['size']:g}px / {c['face']['weight']}" for c in chars}
    )


def summary(root, name, truth):
    folder = root / name
    report = json.loads((folder / "report.json").read_text(encoding="utf8"))
    src = load_rgb(root / "source.png")
    goal = load_rgb(root / "target.png")
    proof = load_rgb(folder / "proof.png")
    refill = load_rgb(folder / "refill.png")
    out = load_rgb(folder / "actual.png")
    stats = score(goal, out)
    mask = (goal != out).any(axis=2)
    difference = np.full_like(goal, 255, dtype=np.uint8)
    difference[mask] = [205, 59, 48]
    Image.fromarray(difference).save(folder / "difference.png")
    rows = []
    latin_starts = []
    latin_errors = []
    trailing_offsets = []
    for index, (source, target, geometry, observed) in enumerate(
        zip(truth["source_text"], truth["target_text"], truth["target_geometry"], report, strict=True)
    ):
        first = target.index(geometry["english"])
        final = first + len(geometry["english"])
        letter = next(j for j, c in enumerate(target[final:], final) if not c.isspace())
        line_chars = observed["drawn"]
        if observed["result"] != target or observed["keep"] or observed["clipped"]:
            raise ValueError(f"Row {index + 1} was truncated or skipped, see {folder / 'report.json'}")
        if target != "".join(q[0] for q in geometry["characters"]):
            raise ValueError("Broken DOM measurement")
        dx = [round(g["x"] - v[1], 6) for g, v in zip(line_chars, geometry["characters"], strict=True)]
        latin_starts.append(abs(dx[first]))
        latin_errors.extend(abs(x) for x in dx[first:final])
        trailing_offsets.append(abs(dx[letter]))
        sy = round(geometry["top"])
        han = [c for c in line_chars if "\u4e00" <= c["char"] <= "\u9fff"]
        latin = line_chars[first:final]
        before = observed["source"]
        rows.append(
            dict(
                row=index + 1,
                ocr=observed["ocr"],
                ocr_correct=observed["ocr"] == source,
                text=target,
                source_word=truth["source_geometry"][index]["english"],
                word=geometry["english"],
                source_han=distinct(c for c in before if "\u4e00" <= c["char"] <= "\u9fff"),
                source_latin=distinct(c for c in before if c["char"].isalpha() and c["char"].isascii()),
                han=distinct(han),
                latin=distinct(latin),
                source_spans=observed["source_spans"],
                drawn_spans=observed["drawn_spans"],
                han_correct=all(
                    c["face"]["family"] == truth["han"]
                    and c["face"]["size"] == truth["han_size"]
                    and c["face"]["weight"] == 400
                    for c in han
                ),
                latin_correct=all(
                    c["face"]["family"] == truth["latin"]
                    and c["face"]["size"] == truth["latin_size"]
                    and c["face"]["weight"] == 400
                    for c in latin
                ),
                source_word_x=truth["source_geometry"][index]["x"],
                expected_word_x=geometry["x"],
                actual_word_x=line_chars[first]["x"],
                word_dx=dx[first],
                word_pen_errors=dx[first:final],
                next_character=target[letter],
                next_target_x=geometry["characters"][letter][1],
                next_dx=dx[letter],
                replacement=score(goal[sy : sy + 40], out[sy : sy + 40]),
            )
        )
    if stats["changed"] != sum(r["replacement"]["changed"] for r in rows):
        raise ValueError("Pixels changed outside rows")

    def errors(points):
        return dict(mean=round(sum(points) / len(points), 6), maximum=max(points))

    result = dict(
        ocr_correct=sum(r["ocr_correct"] for r in rows),
        han_correct=sum(r["han_correct"] for r in rows),
        latin_correct=sum(r["latin_correct"] for r in rows),
        source_spans=sum(r["source_spans"] for r in rows),
        drawn_spans=sum(r["drawn_spans"] for r in rows),
        word_start_error_px=errors(latin_starts),
        all_latin_pen_error_px=errors(latin_errors),
        following_pen_error_px=errors(trailing_offsets),
        proof=score(src, proof),
        refill=score(src, refill),
        replacement=stats,
        lines=rows,
    )
    metadata = folder / "probe.sha256"
    if metadata.exists():
        result["probe_sha256"] = metadata.read_text(encoding="ascii").strip()
    elif (folder / "rlib.sha256").exists():
        result["rlib_sha256"] = (folder / "rlib.sha256").read_text(encoding="utf8").strip().lower()
    return result


def draw_comparison(root, results):
    def font(size, bold=False):
        path = Path(os.environ["WINDIR"]) / "Fonts" / ("msyhbd.ttc" if bold else "msyh.ttc")
        if not path.is_file():
            path = Path(__file__).resolve().parents[1] / "assets/NotoSansSC.ttf"
        return ImageFont.truetype(str(path), size)

    cols = [("Edge 目标图", root / "target.png", None)]
    if "v64" in results:
        cols.append(("6.4 换文", root / "v64/actual.png", results["v64"]))
    cols.append(("6.5 换文", root / "v65/actual.png", results["v65"]))
    cell = 435
    width = cell * len(cols) + 48
    canvas = Image.new("RGB", (width, 847), "white")
    draw = ImageDraw.Draw(canvas)
    draw.text((24, 18), "中英文换文对照", font=font(23, True), fill="#203932")
    draw.text(
        (width - 24, 34),
        "微软雅黑 16 px   /   Arial 18 px   ·   Edge 100%",
        anchor="rm",
        font=font(15),
        fill="#4c6662",
    )
    draw.rounded_rectangle((23, 69, width - 24, 111), radius=6, fill="#ebf4f1")
    for i, (label, path, version) in enumerate(cols):
        x = 24 + i * cell
        draw.text((x + 14, 89), label, anchor="lm", font=font(17, True), fill="#174a41")
        if version:
            frac = version["replacement"]["difference"]
            draw.text(
                (x + cell - 22, 89), f"差异 {frac:.2%}", anchor="rm", font=font(15), fill="#526560"
            )
        tile = Image.open(path).convert("RGB").crop((8, 10, 8 + cell, 334))
        canvas.paste(tile, (x, 114))
    draw.line((24, 464, width - 24, 464), fill="#dce8e4")
    draw.text((24, 485), "英文后首个非空字符的横向偏差", font=font(17, True), fill="#203932")
    draw.text(
        (width - 24, 496), "与 Edge 比较，负值表示偏左", anchor="rm", font=font(14), fill="#526560"
    )
    for i, (label, _, version) in enumerate(cols):
        x = 24 + i * cell
        title = (
            label.split()[0]
            + "   ·   平均偏差 {:.3f} px".format(version["following_pen_error_px"]["mean"])
            if version
            else "原词与替换词"
        )
        draw.text((x + 12, 541), title, font=font(15, True), anchor="lm", fill="#20443c")
        for j, r in enumerate(results["v65"]["lines"]):
            y = 575 + j * 31
            if version:
                rec = version["lines"][j]
                left = rec["next_character"]
                right = f"{rec['next_dx']:+.3f} px" if rec["next_dx"] else "0.000 px"
                dev = abs(rec["next_dx"])
                scale = min(255.0, dev * 51)
                draw.rounded_rectangle((x + 46, y - 3, x + 301, y + 3), radius=3, fill="#edf3f2")
                if scale > 0:
                    draw.rounded_rectangle(
                        (x + 46, y - 3, x + 46 + max(1, scale), y + 3),
                        radius=2,
                        fill="#ad7461" if dev >= 1 else "#27836e",
                    )
            else:
                left = f"{r['source_word']}  →  {r['word']}"
                right = f"{r['source_word_x']:.1f} → {r['expected_word_x']:.1f} px"
            draw.text((x + 12, y), left, font=font(14), anchor="lm", fill="#2b4140")
            draw.text((x + cell - 22, y), right, font=font(14), anchor="rm", fill="#47625f")
    canvas.save(root / "comparison.png")


def execute(exe, root, version):
    if not exe.is_file():
        raise FileNotFoundError(exe)
    folder = root / version
    folder.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory() as home:
        subprocess.run(
            [str(exe), str(root / "source.png"), str(root / "replacement.txt"), str(folder)],
            env={**os.environ, "LOCALAPPDATA": home},
            check=True,
            creationflags=subprocess.CREATE_NO_WINDOW,
        )
    (folder / "probe.sha256").write_text(digest(exe) + "\n", encoding="ascii")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=Path("target/holdout65"))
    parser.add_argument("--exe", type=Path, help="Current holdout65 probe executable")
    parser.add_argument(
        "--previous", type=Path, help="Same probe compiled against an older release with its resources"
    )
    parser.add_argument(
        "--reuse-images", action="store_true", help="Leave the original source and target PNGs intact"
    )
    parser.add_argument(
        "--summary-only",
        action="store_true",
        help="Read existing images and probe results, do not change any input",
    )
    args = parser.parse_args()
    root = args.out.resolve()
    root.mkdir(exist_ok=True, parents=True)
    if not args.summary_only:
        if not args.reuse_images:
            fixture(root)
        if not args.exe:
            subprocess.run(
                ["cargo", "build", "--locked", "--release", "--offline", "--example", "holdout65"],
                check=True,
            )
        execute((args.exe or Path("target/release/examples/holdout65.exe")).resolve(), root, "v65")
        if args.previous:
            execute(args.previous.resolve(), root, "v64")
    truth = json.loads((root / "expected.json").read_text(encoding="utf8"))
    if (root / "replacement.txt").read_text(encoding="utf8").splitlines() != truth["target_text"]:
        raise ValueError("The independent reference does not match the supplied replacement text")
    versions = ["v65"]
    if args.previous or (args.summary_only and (root / "v64/report.json").is_file()):
        versions.insert(0, "v64")
    stats = dict(
        engine=truth["engine"],
        rows=len(truth["source_text"]),
        scale=truth["scale"],
        text_color=truth["color"],
        han="Microsoft YaHei 16px",
        latin="Arial 18px",
        source_sha256=digest(root / "source.png"),
        target_sha256=digest(root / "target.png"),
        measurement="Each authored row is reflowed using layout_adaptive and rendered with Mode::Replace, Quality::Match. The independent target is not passed to the renderer. Difference = changed RGB pixels divided by nonwhite pixel union. Geometry is measured by Edge DOM ranges. Word starts are pen positions, not leftmost ink. All texts and the 100% scale are synthetic fixtures, not general accuracy claims.",
    )
    for name in versions:
        stats[name] = summary(root, name, truth)
        print(name, {k: v for k, v in stats[name].items() if k not in ("lines", "proof", "refill")})
    (root / "summary.json").write_text(json.dumps(stats, ensure_ascii=False, indent=2), encoding="utf8")
    draw_comparison(root, stats)


if __name__ == "__main__":
    main()
