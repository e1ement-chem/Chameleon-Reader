"""Verify the bundled fonts offline, or rebuild the pinned files from upstream.

Offline checks need only Python 3.10 or newer. Fonts remain byte-identical to the pinned sources.
    python rust/tools/fonts_pack.py --check
    python rust/tools/fonts_pack.py --check --package <unpacked-directory>
    python rust/tools/fonts_pack.py --build
    python rust/tools/fonts_pack.py --build --package <new-staging-directory>
    python rust/tools/fonts_pack.py --samples <temporary-directory>
    python rust/tools/fonts_pack.py --code-samples <temporary-directory>
    python rust/tools/fonts_pack.py --samples <temporary-directory> --families googlesans monasans

Only --build downloads files. The optional --samples probe needs Playwright
and local Edge. This tool never installs or registers fonts.
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import html
import io
import json
import os
import re
import sys
import tarfile
import tempfile
import time
import zipfile
from pathlib import Path, PurePosixPath
from urllib.request import Request, urlopen

PROJECT = Path(__file__).resolve().parents[1]
LOCK = PROJECT / "assets/fonts/manifest.json"
NOTICE = "notices/FontPack-NOTICE.txt"
MANIFEST = "fonts/manifest.json"
MAX_FILE = 64 * 1024 * 1024
MAX_ARCHIVE = 240 * 1024 * 1024
LICENSE_EXCEPTIONS = {
    "misans": "MiSans",
    "caladea": "Apache-2.0",
    "harmonyossans": "HarmonyOS-Sans",
    "harmonyossanssc": "HarmonyOS-Sans",
    "hack": "MIT AND Bitstream-Vera",
    "ubuntumono": "UFL-1.0",
    "ubuntusansmono": "UFL-1.0",
}
OPENHARMONY = "https://gitee.com/openharmony/global_system_resources/raw/6b8decf6f1096706940242fd6784248b9c503c99/"
PINNED_TREES = {
    "douyinsans": "bytedance/fonts/327565b61501d7a6d4902ed6ce417a7bd2ae54e6/DouyinSans/",
    "monasansmono": "github/mona-sans/4bc6ba8b354c36b4fb66d32cd67b4c1f2beb0a06/",
    "monaspaceneon": "githubnext/monaspace/f31794b6e9e65698a062262e2f826f679dcb7070/",
    "monaspacekrypton": "githubnext/monaspace/f31794b6e9e65698a062262e2f826f679dcb7070/",
    "intelonemono": "intel/intel-one-mono/40cd758a4a4f0178ef22d1f98837734325c4ab07/",
    "ibmplexsanssc": "IBM/plex/2e90fe366fdc27c12682db13e5aa20ded3d90908/packages/plex-sans-sc/",
    "hack": "source-foundry/Hack/b47d21f808fbf4784565feccde2213ef2af924b3/",
    "iosevka": "be5invis/Iosevka/81f991a8e4bae8c973f070dc3c4e593df0b195ea/",
}
PINNED_RELEASES = {
    "misans": {
        "https://hyperos.mi.com/font-download/MiSans%E5%AD%97%E4%BD%93%E7%9F%A5%E8%AF%86%E4%BA%A7%E6%9D%83%E8%AE%B8%E5%8F%AF%E5%8D%8F%E8%AE%AE.pdf",
    },
    "glowsanssc": {
        "https://raw.githubusercontent.com/welai/glow-sans/81d8993ef84a1a475cc7e971d8bd2d9dd81d351c/OFL.txt",
    },
    "hei975sc": {
        "https://github.com/lxgw/975Hei/releases/download/26.06.20/LXGW975HeiSC-400W.ttf",
        "https://raw.githubusercontent.com/lxgw/975Hei/6e0e1cb9387699381099d7a8ae79591b2f6c4ad7/OFL.txt",
    },
    "harmonyossans": {
        OPENHARMONY + "LICENSE_Fonts",
        OPENHARMONY + "fonts/HarmonyOS_Sans.ttf",
        OPENHARMONY + "fonts/HarmonyOS_Sans_Italic.ttf",
    },
    "harmonyossanssc": {
        OPENHARMONY + "LICENSE_Fonts",
        OPENHARMONY + "fonts/HarmonyOS_Sans_SC.ttf",
    },
    "lxgwwenkai": {
        "https://github.com/lxgw/LxgwWenKai/releases/download/v1.530/LXGWWenKai-Regular.ttf",
        "https://raw.githubusercontent.com/lxgw/LxgwWenKai/4becfb4d5cf0c92cfdb60a6e9b504bda43315325/OFL.txt",
    },
    "smileysans": {
        "https://raw.githubusercontent.com/atelier-anchor/smiley-sans/67e3821f4b06cbd7155fa6fa69daff4b6f311b76/LICENSE",
    },
}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def verified(data, item):
    return len(data) == item["bytes"] and sha(data) == item["sha256"]


def check_digest(item, limit=MAX_FILE):
    require(0 < item["bytes"] <= limit, "Unexpected file size in manifest")
    require(re.fullmatch("[a-f0-9]{64}", item["sha256"]), "Expected a SHA-256 digest")


def entries(lock):
    """Paths in release directories are POSIX-relative."""
    require(
        lock["format"] == 1 and set(lock["licenses"]) == {"OFL-1.1", *LICENSE_EXCEPTIONS.values()},
        "Unsupported font pack",
    )
    revision = lock["google_fonts_commit"]
    require(re.fullmatch("[0-9a-f]{40}", revision), "Expected an immutable repository commit")
    for archive in lock["archives"].values():
        check_digest(archive, MAX_ARCHIVE)
        require(
            archive["url"].startswith(
                (
                    "https://github.com/liberationfonts/liberation-fonts/files/",
                    "https://github.com/welai/glow-sans/releases/download/v0.93/GlowSansSC-Normal-v0.93.zip",
                    "https://hyperos.mi.com/font-download/MiSans.zip",
                    "https://github.com/atelier-anchor/smiley-sans/releases/download/v2.0.1/",
                    "https://commondatastorage.googleapis.com/chromeos-localmirror/distfiles/",
                    "https://github.com/subframe7536/maple-font/releases/download/v7.9/",
                    "https://github.com/be5invis/Iosevka/releases/download/v34.9.2/",
                )
            ),
            "Unexpected archive host or release",
        )
    seen = set()
    names = set()
    for group in lock["families"]:
        key = group["key"]
        require(re.fullmatch("[a-z0-9]+", key), "Invalid family identifier")
        expected = LICENSE_EXCEPTIONS.get(key, "OFL-1.1")
        require(group["license"] == expected, f"{key} needs separate licence review")
        require(group["family"] not in names and group["files"], f"Duplicate or empty family {key}")
        names.add(group["family"])
        resources = [group["license_file"], *group["files"]]
        if "fontlog" in group:
            resources.append(group["fontlog"])
        resources.extend(group.get("extra_notices", []))
        for item in resources:
            check_digest(item)
            path = PurePosixPath(item["path"])
            require(
                not path.is_absolute() and ".." not in path.parts and "\\" not in str(path),
                f"Unsafe package path {path}",
            )
            require(
                path.as_posix() == item["path"] and str(path).casefold() not in seen,
                f"Duplicate or noncanonical path {path}",
            )
            seen.add(str(path).casefold())
            if key == "notosanssc":
                require(
                    str(path) in {"fonts/NotoSansSC.ttf", "notices/NotoSansSC-LICENSE.txt"},
                    f"Unexpected legacy resource {path}",
                )
            else:
                require(str(path.parent) == f"fonts/{key}", f"Wrong directory for {path}")
            if item in group["files"]:
                require(path.suffix in {".ttf", ".otf"}, f"Unexpected font format {path}")
                require("subset" not in item, f"Only complete upstream files are accepted: {path}")
            elif key == "misans":
                require(path.name == "LICENSE.pdf", "Expect Xiaomi's unmodified PDF agreement")
            else:
                require(path.suffix == ".txt", f"Unexpected notice format {path}")
            if key == "caladea" and item == group["license_file"]:
                require(
                    item["url"] == "https://www.apache.org/licenses/LICENSE-2.0.txt",
                    "Missing original Apache License",
                )
            elif "archive" in item:
                require(item["archive"] in lock["archives"], "Missing archive record")
            elif key in PINNED_RELEASES:
                require(item["url"] in PINNED_RELEASES[key], f"Unexpected release resource {path}")
            else:
                folder = "ufl" if group["license"] == "UFL-1.0" else "ofl"
                tree = PINNED_TREES.get(key, f"google/fonts/{revision}/{folder}/{key}/")
                prefix = f"https://raw.githubusercontent.com/{tree}"
                require(item["url"].startswith(prefix), f"Unpinned source {path}")
            yield item


def notice(lock):
    lines = [
        "变色龙随包字体 / Bundled fonts",
        "",
        "本软件使用 HarmonyOS Sans 和 HarmonyOS Sans SC 字体。",
        "版权所有 © 2021–2024 Huawei Device Co., Ltd.，遵循 HarmonyOS Sans Fonts License Agreement。",
        "本软件使用 MiSans 字体，随软件分发小米原始文件，协议见 fonts/misans/LICENSE.pdf。",
        "所有随包字体保留上游原始文件，未裁剪字形或排版特性。",
        "Caladea 1.002 使用 Apache License 2.0。Ubuntu Mono 与 Ubuntu Sans Mono 使用 Ubuntu Font Licence 1.0。",
        "Hack 的原始许可包含 MIT 与 Bitstream Vera 条款。其余字体遵循 SIL Open Font License 1.1。",
        "每个字体家族的原始授权、版权和保留名称以所列许可文件与字体内嵌声明为准。",
        "OFL 字体不得单独出售。重新分发时请保留相应版权声明和授权文本。",
        "本清单仅涉及随包文件，用户自行添加和系统安装的字体由其各自许可约束。",
        "",
        "This software uses HarmonyOS Sans and HarmonyOS Sans SC Fonts.",
        "Copyright 2021-2024 Huawei Device Co., Ltd. All Rights Reserved.",
        "The original files are bundled under the HarmonyOS Sans Fonts License Agreement.",
        "See fonts/harmonyossans/LICENSE.txt. Do not modify or distribute those fonts standalone.",
        "Caladea 1.002 is distributed unmodified under the Apache License 2.0.",
        "Ubuntu Mono and Ubuntu Sans Mono retain the Ubuntu Font Licence 1.0.",
        "Hack retains the MIT and Bitstream Vera terms and the original DejaVu notice.",
        "This software uses MiSans fonts. See fonts/misans/LICENSE.pdf for the original agreement.",
        "All remaining fonts are distributed under the SIL Open Font License 1.1.",
        "This release uses complete upstream font files, including their shaping tables.",
        "Keep the original licences, copyright statements and any reserved names with the fonts.",
        "Consult fonts/manifest.json for per-file SHA-256 digests and pinned download sources.",
        *lock["licenses"].values(),
    ]
    for family in lock["families"]:
        lines.extend(
            ["", family["family"], family["license"], family["project"], family["license_file"]["path"]]
        )
        lines.extend(dict.fromkeys(family["font_copyrights"]))
        lines.extend(item["path"] for item in family.get("extra_notices", []))
        lines.extend(item["path"] for item in family["files"])
    return ("\n".join(lines) + "\n").encode("utf-8")


def destination(relative, package):
    p = PurePosixPath(relative)
    if package:
        base, rest = package, p
    elif p.parts[0] == "notices":
        base, rest = PROJECT / "runtime", p.name
    else:
        base = PROJECT / "assets"
        rest = "NotoSansSC.ttf" if p.name == "NotoSansSC.ttf" else p
    path = base / rest
    require(path.resolve().is_relative_to(base.resolve()), f"Path escaped staging area {p}")
    return path


def download(info, revision):
    url = info["url"]
    urls = [url]
    prefix = f"https://raw.githubusercontent.com/google/fonts/{revision}/"
    if url.startswith(prefix):
        urls.append(f"https://cdn.jsdelivr.net/gh/google/fonts@{revision}/{url[len(prefix) :]}")
    elif url.startswith("https://raw.githubusercontent.com/"):
        org, repo, commit, name = url.split(".com/")[1].split("/", 3)
        urls.append(f"https://cdn.jsdelivr.net/gh/{org}/{repo}@{commit}/{name}")
    if "git_blob" in info and url.startswith("https://raw.githubusercontent.com/"):
        org, repo = url.split(".com/")[1].split("/")[:2]
        require(re.fullmatch("[a-f0-9]{40}", info["git_blob"]), "Invalid source blob identifier")
        urls.append(f"https://api.github.com/repos/{org}/{repo}/git/blobs/{info['git_blob']}")
    error = None
    for attempt in range(3):
        if attempt:
            time.sleep(attempt)
        for endpoint in urls:
            try:
                headers = {"User-Agent": "Chameleon-font-pack/1"}
                api = endpoint.startswith("https://api.github.com/")
                if api:
                    headers["Accept"] = "application/vnd.github.raw+json"
                request = Request(endpoint, headers=headers)
                with urlopen(request, timeout=120) as response:
                    data = response.read(info["bytes"] * 2 + 4096 if api else info["bytes"] + 1)
                if api and data.startswith(b"{"):
                    data = base64.b64decode(json.loads(data)["content"])
                require(verified(data, info), f"Size or SHA-256 mismatch at {endpoint}")
                return data
            except (OSError, ValueError) as exc:
                error = exc
    raise OSError(f"Cannot restore {url} ({error})")


def recover(item, lock, archives):
    return upstream(item, lock, archives)


def upstream(item, lock, archives):
    revision = lock["google_fonts_commit"]
    if "archive" not in item:
        return download(item, revision)
    key = item["archive"]
    if key not in archives:
        # Adjacent members of one release share its download. Discard
        # previous archives before fetching another large collection.
        archives.clear()
        archives[key] = download(lock["archives"][key], revision)
    # No archive member is ever extracted by path.
    if lock["archives"][key]["url"].endswith(".zip"):
        with zipfile.ZipFile(io.BytesIO(archives[key])) as archive:
            member = archive.getinfo(item["member"])
            require(member.file_size == item["bytes"], "Unexpected archive member")
            with archive.open(member) as stream:
                data = stream.read(item["bytes"] + 1)
            require(verified(data, item), f"Invalid archive member {item['member']}")
            return data
    with tarfile.open(fileobj=io.BytesIO(archives[key]), mode="r:gz") as archive:
        member = archive.getmember(item["member"])
        require(member.isfile() and member.size == item["bytes"], "Unexpected archive member")
        with archive.extractfile(member) as stream:
            data = stream.read(item["bytes"] + 1)
        require(verified(data, item), f"Invalid archive member {item['member']}")
        return data


def write_atomic(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as stream:
        staged = Path(stream.name)
        stream.write(data)
    try:
        os.replace(staged, path)
    finally:
        staged.unlink(missing_ok=True)


def run(package, build):
    raw = LOCK.read_bytes()
    lock = json.loads(raw)
    assets = list(entries(lock))
    archives = {}
    issues = []
    for item in assets:
        path = destination(item["path"], package)
        valid = (
            path.is_file() and path.stat().st_size == item["bytes"] and verified(path.read_bytes(), item)
        )
        if not valid and build:
            data = recover(item, lock, archives)
            write_atomic(path, data)
            valid = verified(path.read_bytes(), item)
            print("Restored", item["path"])
        if not valid:
            issues.append(f"Missing or modified {item['path']}")
    for relative, expected in [(MANIFEST, raw), (NOTICE, notice(lock))]:
        path = destination(relative, package)
        if not path.is_file() or path.read_bytes() != expected:
            if build:
                write_atomic(path, expected)
            else:
                issues.append(f"Missing or modified {relative}")
    allowed = {destination(item["path"], package) for item in assets}
    directory = destination(MANIFEST, package).parent
    for path in directory.rglob("*"):
        if (
            path.suffix.lower() in {".ttf", ".otf", ".ttc", ".otc", ".woff", ".woff2"}
            and path not in allowed
        ):
            issues.append(f"Unreviewed font {path.relative_to(directory)}")
    require(not issues, "\n".join(issues))
    fonts = [item for family in lock["families"] for item in family["files"]]
    print(
        f"Verified {len(lock['families'])} families, {len(fonts)} files, "
        f"{sum(f['bytes'] for f in fonts):,} font bytes, all licences and SHA-256 checksums."
    )


def samples(output, package, code=False, selected=None):
    """Generate independent source and replacement pairs with local webfonts."""
    from playwright.sync_api import sync_playwright

    require(
        output not in {LOCK.parent.resolve(), destination(MANIFEST, package).parent.resolve()},
        "Use a separate temporary directory for the sample images",
    )
    output.mkdir(parents=True, exist_ok=True)
    families = json.loads(LOCK.read_bytes())["families"]
    if selected:
        missing = set(selected).difference(f["key"] for f in families)
        require(not missing, f"Unknown font families: {sorted(missing)}")
        families = [f for f in families if f["key"] in selected]
    rules = []
    for index, group in enumerate(families):
        for asset in group["files"]:
            weights = asset["weights"]
            weight = f"{min(weights)} {max(weights)}" if len(weights) > 1 else str(weights[0])
            # A single oblique design has no separate upright/italic pair.
            style = "italic" if asset["italic"] and not group.get("inherent_slant") else "normal"
            uri = destination(asset["path"], package).as_uri()
            fmt = "opentype" if uri.endswith(".otf") else "truetype"
            rules.append(
                f"@font-face{{font-family:Pack{index};font-style:{style};"
                f'font-weight:{weight};src:url("{uri}") format("{fmt}");}}'
            )
    plans = [
        ("r100", 1, 16, 400, False),
        ("r106", 1.0625, 16, 400, False),
        ("b125", 1.25, 15, 700, False),
        ("i100", 1, 16, 400, True),
    ]
    if code:
        plans = [
            ("code100", 1, 15, 400, False),
            ("ops125", 1.25, 15, 400, False),
            ("mixed100", 1, 17, 400, False),
        ]
    groups = []
    with sync_playwright() as playwright, tempfile.TemporaryDirectory(dir=output) as scratch:
        browser = playwright.chromium.launch(
            channel="msedge", headless=True, args=["--disable-background-networking"]
        )
        for key, scale, size, weight, italic in plans:
            rows = []
            for index, group in enumerate(families):
                if code and not group["kind"].endswith("mono"):
                    continue
                if key == "mixed100" and group["kind"] != "CJK mono":
                    continue
                if not any(
                    (f["italic"] and not group.get("inherent_slant")) == italic
                    and weight in f["weights"]
                    for f in group["files"]
                ):
                    continue
                if key == "code100":
                    source, replacement = "let size = nums[2] + 7;", "let next = line[1] * 3;"
                elif key == "ops125":
                    source, replacement = "if (start != end && ok)", "if (count >= max || go)"
                elif key == "mixed100":
                    source, replacement = "子任务总数 = count + 1", "项目提交数 = total + 2"
                elif group.get("language") == "zh-TW":
                    source, replacement = "表格中的項目進度已經更新", "風吹林間最後一片銀杏葉子"
                elif group["kind"].startswith("CJK"):
                    source, replacement = "表格中的项目进度已经更新", "风吹林间最后一片银杏叶子"
                elif group["kind"] == "mono":
                    source, replacement = "count = total + 20", "value = index + 24"
                else:
                    source, replacement = "Budget review 24", "Silver cloud 15"
                slant = "italic" if italic else "normal"
                css = (
                    f"font-family:Pack{index};font-size:{size}px;"
                    f"font-weight:{weight};font-style:{slant};"
                )
                top = round(len(rows) * 48 * scale)
                rows.append(
                    dict(
                        family=group["family"],
                        style=css,
                        source=source,
                        replacement=replacement,
                        y=top,
                        end=top + round(48 * scale),
                    )
                )
            if not rows:
                continue
            page = browser.new_page(
                viewport={"width": 410, "height": 48 * len(rows)}, device_scale_factor=scale
            )
            page.context.set_offline(True)
            for side in ("source", "replacement"):
                language = {g["family"]: g.get("language", "zh-CN") for g in families}
                lines = "".join(
                    f'<div lang="{language[r["family"]]}" style="{r["style"]}">'
                    f"{html.escape(r[side])}</div>"
                    for r in rows
                )
                markup = (
                    '<!doctype html><html lang="zh-CN"><meta charset="utf-8"><style>'
                    "body{margin:0;background:#fff;color:#222831;}"
                    "div{box-sizing:border-box;white-space:pre;height:48px;line-height:48px;"
                    "padding-left:24px;font-synthesis:none;}"
                    + "".join(rules)
                    + "</style><body>"
                    + lines
                    + "</body></html>"
                )
                path = Path(scratch) / f"{key}.{side}.html"
                path.write_text(markup, "utf-8")
                page.goto(path.as_uri())
                faces = page.evaluate("""async () => {
                    await document.fonts.ready;
                    return [...document.fonts].filter(f => f.status !== 'unloaded')
                        .map(f => [f.family, f.status]);
                }""")
                require(
                    len(faces) == len(rows) and all(f[1] == "loaded" for f in faces),
                    f"Webfont did not load for {key}",
                )
                page.screenshot(path=output / f"{key}.{side}.png")
            page.close()
            groups.append(
                dict(stem=key, scale=scale, weight=weight, size=size, italic=italic, rows=rows)
            )
        require(groups, "No samples for the selected font families")
        result = dict(browser=browser.version, groups=groups)
        browser.close()
    write_atomic(
        output / "manifest.json", json.dumps(result, ensure_ascii=False, indent=2).encode("utf-8")
    )
    print("Generated", sum(len(g["rows"]) for g in groups), "local Edge row pairs.")


def main():
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    action = parser.add_mutually_exclusive_group()
    action.add_argument("--check", action="store_true", help="Verify all files offline (default)")
    action.add_argument(
        "--build", action="store_true", help="Fetch missing or modified upstream files and verify"
    )
    action.add_argument("--samples", type=Path, help="Capture offline webfont pairs with headless Edge")
    action.add_argument("--code-samples", type=Path, help="Capture additional independent editor syntax probes")
    parser.add_argument(
        "--package", type=Path, help="Use release directory layout instead of the worktree"
    )
    parser.add_argument("--families", nargs="+", help="Include only these manifest keys in browser samples")
    args = parser.parse_args()
    if args.families and not (args.samples or args.code_samples):
        parser.error("--families requires --samples or --code-samples")
    try:
        package = args.package.resolve() if args.package else None
        run(package, args.build)
        if args.samples:
            samples(args.samples.resolve(), package, selected=args.families)
        if args.code_samples:
            samples(args.code_samples.resolve(), package, code=True, selected=args.families)
    except (KeyError, ImportError, ValueError, OSError, tarfile.TarError, zipfile.BadZipFile) as exc:
        print(str(exc), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
