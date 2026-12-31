"""Create and verify Chameleon's offline Windows x64 source release (Python 3.11+).

    python -B rust/tools/source_release.py --trial [path-to-portable-folder]
    python -B rust/tools/source_release.py
    python -B rust/tools/source_release.py --verify path/to/Chameleon-1.0-source.zip

Only the second invocation publishes to dist. It requires the matching portable
package, and refuses existing destinations. No shell, network or desktop input.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import tomllib
import zipfile
from collections import defaultdict
from datetime import datetime, timezone
from pathlib import Path, PurePosixPath

RUST = Path(__file__).resolve().parents[1]
ROOT = RUST.parent
VERSION = "1.0.0"
PORTABLE = "Chameleon-1.0"
SOURCE = PORTABLE + "-source"
ARCHIVE = SOURCE + ".zip"
SIDECAR = SOURCE + ".sha256"
TARGET = "x86_64-pc-windows-msvc"
LOCK = "d5dc613db6dc84661ab37c141a3dd68fa05467377fd3bf791b00c1643597958e"
FONT_LOCK = "dd8a156d81d37754ba49f3c7b6aaa57f67b994753c38a2bfac2e42a9edd9083a"
FIXTURE_SET = "b45526d41c6d6601d41dc7741800338b346b3255a42ac7620b3d99e15e334822"
NATIVE_SET = "9a4722dc941c6c8869ef9cbd51c7d51ed438fb7883c054e13a5116110b2dad93"
INDEX_SET = "33c6f34e76bec25cd140fa60ef00ae47c5eb7bcaba1c82d946d0038980e2ae8d"

# Exact module names, including the live diagnostics implementation. No
# recorded diagnostics, replays, path discovery or top-level directory globs.
MODULES = """
plain plain_panel regions region_ui refill row_tools scene_preview scene_cards hub window_frame palette welcome novel_search merge_view sonovel book_merge sonovel_checks so_process desktop/scan_progress desktop/privacy desktop/privacy/probe desktop/chrome desktop/keys/menu desktop/keys/signals
desktop/reader_window/motion desktop/reader_window/wheel/route analysis/opening analysis/pipeline
analysis app attachment spacing/cjk spacing/original desktop/tracking/feedback reader/adaptive/geometry books decoration desktop desktop/keys desktop/reader_window
desktop/reader_window/checks desktop/reader_window/direct desktop/reader_window/direct/checks
desktop/reader_window/direct/geometry desktop/reader_window/direct/native
desktop/reader_window/direct/paint desktop/reader_window/direct/state desktop/reader_window/paint
desktop/reader_window/toolbar desktop/reader_window/wheel desktop/scenes desktop/selector
desktop/selector/density desktop/selector/layout desktop/selector/paint desktop/selector/review
desktop/selector/snap desktop/selector/tests desktop/visibility diagnostics endurance epub
epub/container epub/package epub/text fitting fitting/bench fitting/correlation fitting/indexed fitting/pack fitting/refine
font_browser font_import font_index guards inline inline/body inline/composite inline/coverage
inline/layout inline/mixed inline/words inspect lib lists live locator main model ocr outline
outline/sink panels peers pixels preferences preview_surface raster raster/variation raster_native
reader reader/quality reader/quality/sampling reader/sampled reading review screens shelf spacing stage
analysis/edge_ink desktop/guard desktop/guard/checks reader/adaptive/body reader/clearance
cpu_painter native_ui ui ui_shell verify vision workspace mode_previews free_surface free_tools free_rail reader/scroll frog pocket_style desktop/reader_window/pointer desktop/labels desktop/labels/checks reader/adaptive reader/breaks desktop/reader_window/wheel/checks analysis/style_memory books/lookup_view books/shelf_text books/pocket_picker books/search
desktop/tracking desktop/tracking/checks desktop/tracking/matcher desktop/tracking/native
desktop/tracking/window desktop/tracking/scroll desktop/tracking/private desktop/tracking/screen desktop/tracking/edge fragment_controls inline/objects inline/refine inline/rules pocket reader/spans workbench
""".split()
EXAMPLES = "holdout65 refill_study ocr_memory window_scroll first_frame quick_flow original_spacing spacing_check benchmark clarity detail_qa lists live_check locate measure paragraph_qa policy_check preview probe scene_flow style_memory_check novel_flow adaptive_qa consistency body_quality".split()
TESTS = """
column_rhythm body_consistency adaptive_layout decisions inline_detail ink_transfer reading_flow verification clarity/performance epub/import fonts/regression
multiface/mask
""".split()
TOOLS = """
holdout65 refill_study footprint ocr_comparison ocr_memory window_scroll scroll_check sonovel_check sonovel_bench quick_flow picker_check shore affinity_check entry_samples
original_spacing reattach_feedback column_report spacing_check body_quality body_report consistency overlay_check bar_check inline_detail classics adaptive native_ui_check wheel_check reattach_check reattach_edge style_memory_check brand direct_check fonts_pack isolated_check live_check locate_check scene_check scene_flow
restore_resources model_pack brand_wave resources69 paragraph_qa paragraph_report portable_reading soak source_release window_check
accuracy archive_check clarity compare_mixed fresh guide lexicon multiface qa_dashboard replay report validation
""".split()
MODELS = """
PP-OCRv6_det_medium.onnx PP-OCRv6_rec_medium.onnx ch_PP-OCRv5_rec_server.onnx
LICENSE.txt MODEL_LICENSES.md SOURCES.txt
""".split()
DLLS = "libSkiaSharp.dll onnxruntime.dll onnxruntime_providers_shared.dll".split()
RUNTIME_NOTICES = """
cmudict-NOTICE.txt FontPack-NOTICE.txt jieba-NOTICE.txt NotoSansSC-LICENSE.txt
onnxruntime-LICENSE onnxruntime-ThirdPartyNotices.txt SkiaSharp-LICENSE.txt
SkiaSharp-NOTICE.txt SkiaSharp-THIRD-PARTY-NOTICES.txt
""".split()
EXTRA_NOTICES = ["Cargo-licenses.txt", "Runtime-components.txt", "Rust-standard-library.html"]
# User documentation ships in the portable folder. Preserve the independent
# test reports only with developer materials, outside the runtime.
DEVELOPER_REPORTS = ["qa"]

def handbook():
    return {"guide":"使用文档.html"}


CONFIG = b"""[source.crates-io]
replace-with = "locked-windows"

[source.locked-windows]
local-registry = "vendor"

[net]
offline = true
"""
GUIDE = r"""# 变色龙 1.0.0 源码

目标为 Windows x64。请整包解压至较短的本地路径，在解压得到的 Chameleon-1.0-source
目录打开 PowerShell。保留 .cargo、vendor、anytext 和 rust 的相对位置。
本包包含 Cargo.lock 对应的 Windows 依赖原件、本地索引、模型、许可及离线字体。
使用本机的 Rust stable MSVC x64 工具链、Visual Studio C++ 生成工具和 Windows SDK。
系统需要 Microsoft Visual C++ x64 运行库，包内未另附该运行库。

书源功能内置 So Novel 1.12.1 及其 Windows Java 运行时。无需安装系统 Java 或启动 Web 服务。
对应的上游源码、GNU AGPL v3 原文和适配器放在 rust/SoNovel，组件来源见 rust/assets/Catalog-NOTICE.txt。
变色龙自有代码以 GPL-3.0-only 授权，参见 LICENSE。So Novel 及其适配器使用 AGPL-3.0，其他组件和素材按各自权利声明使用。

## 离线构建和自检

    Set-Location rust
    cargo build --release --locked --offline --bin chameleon
    cargo check --release --locked --offline --all-targets
    $exe = (Resolve-Path .\target\release\chameleon.exe).Path
    $test = Start-Process -FilePath $exe -ArgumentList '--self-test selftest.json' -WindowStyle Hidden -Wait -PassThru
    if ($test.ExitCode -ne 0) { throw '自检未通过' }
    Get-Content -Encoding UTF8 .\selftest.json

使用默认 rust\target 输出位置。开发程序依赖上级目录 anytext\models69、rust\runtime
和 rust\assets。若需在其他电脑运行，请交付完整的便携目录。
打包还需要本机 PowerShell 5.1 和 Python 3.11 或更高版本。仍在 rust 目录运行

    powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\tools\package.ps1 -StageOnly

去掉 -StageOnly 可生成完整便携发行包。已有同名发行文件会保留。
本地索引仅列出锁文件指定版本，仅附带构建 Windows x64 所需的 crate。
上游模型、依赖和字体的归属见 notices、anytext/models69、rust/runtime 及 rust/assets/fonts。

## 校验与测试范围

SHA256SUMS 列出本目录中除自身以外每个归档文件的 SHA-256。
将原始 ZIP 和同名 .sha256 放在一起，可在 rust 目录执行

    python -B .\tools\source_release.py --verify 'D:\包\Chameleon-1.0-source.zip'

快速框选、窗口保护、字距和重吸附验证命令见 rust/README.md。自检只使用随附的合成样本。字体、列表、多字体、EPUB 和阅读回归样本均按白名单收录。
reports/independent 中十张图是 rust/tests/cases.json 指定的离线测试输入。
rust/tests/lists/baseline.json 是 lists 示例读取的固定计分基线。
rust/reports 包含便携包的使用指南和独立的开发实测。首页动画来自 rust/assets/wave 中的原始素材，已经预生成三帧。使用隔离桌面的扩展测试需另装 pywin32，
部分图像工具还需 Pillow、NumPy、Playwright 和 Edge。构建和自检不依赖这些扩展测试工具。
"""


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def regular(path: Path, *, directory=False):
    """Reject reparse points, including junctions, before following any child."""
    for part in (*reversed(path.parents), path):
        info = part.lstat()
        is_dir = part != path or directory
        ok = stat.S_ISDIR(info.st_mode) if is_dir else stat.S_ISREG(info.st_mode)
        require(ok and not (getattr(info, "st_file_attributes", 0) & 0x400), f"Unsafe path {part}")
    return path


def valid_name(name: str):
    p = PurePosixPath(name)
    require(
        p.parts
        and p.as_posix() == name
        and not p.is_absolute()
        and all(part not in {".", ".."} and not part.endswith((".", " ")) for part in p.parts)
        and not re.search(r'[\x00-\x1f\\:*?"<>|]', name)
        and not any(Path(part).is_reserved() for part in p.parts),
        "Noncanonical release path",
    )
    return name


def sha(data: bytes):
    return hashlib.sha256(data).hexdigest()


def digest(path: Path):
    with regular(path).open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def read(item: Path | bytes):
    return item if isinstance(item, bytes) else regular(item).read_bytes()


def sums(entries):
    return "".join(f"{value}  {key}\n" for key, value in sorted(entries.items())).encode("utf8")


def group_digest(items):
    return sha(sums({key: sha(read(value)) for key, value in items.items()}))


def fixtures():
    """Reviewed synthetic fixture names. One pinned digest covers paths and bytes."""
    files = {}

    def add(prefix, stems, endings):
        for stem in stems:
            for ending in endings:
                name = valid_name(f"{prefix}/{stem}{ending}")
                files[name] = ROOT / name

    add("rust/src/inline", ["alpha.bin"], [""])
    add(
        "rust/assets",
        """coverage.bin rounding.bin shore.png shore-dark.png example.png example_target.png
        night.txt sample.txt words-en.txt words-zh.txt""".split(),
        [""],
    )
    add(
        "rust/tests",
        """cases.json fonts/manifest.json fonts/paragraph/manifest.json
        fonts/digit.png lists/cases.json lists/baseline.json reading/fixture.epub reading/fixture.txt
        multiface/cases.json fresh/cases.json mixed/cases.json clarity/cases.json""".split(),
        [""],
    )
    add("rust/tests/original-spacing",["manifest.json","generate.py"],[""])
    add("rust/tests/original-spacing",["line-"+d for d in ("1","1.0625","1.25","1.5")],[".source.png"])
    add("rust/tests/spacing",["generate.py","manifest.json","holdout/manifest.json"],[""])
    for folder, scales in [("spacing",["1","1.0625","1.25","1.5","2"]),
                           ("spacing/holdout",["0.9","1.1","1.125","1.375","1.75","2.25"])]:
        add(f"rust/tests/{folder}",[f"edge-{dpi}" for dpi in scales],[".source.png",".target.png"])
    pairs = [".png", ".target.png"]
    screens = ["notes","long","report","tight"]
    add("rust/tests/consistency",screens,[".png"])
    add("rust/tests/consistency/5.3",screens,["-story.png","-ink.png","-stress.png"])
    add("rust/tests/consistency/5.3",["measure.json"],[""])
    add("rust/assets/books",["classics.zip","catalog.json"],[""])
    add("rust/tests/novel-flow",["han-100","han-125"],[".png"])
    add("rust/tests/adaptive",["cases.json"],[""])
    for prefix in ["desk","night","dividers","latin"]:
        add("rust/tests/adaptive",[f"{prefix}-{dpi}" for dpi in (100,125)],pairs)
    add("rust/tests/inline-detail", ["cases.json","first.json","mono.png","mono.target.png"], [""])
    add("rust/tests/inline-detail/extra", ["cases.json", "first.json"], [""])
    add("rust/tests/inline-detail/extra", ["holdout", "holdout-125"], pairs)
    for zoom in ["","-125"]:
        add("rust/tests/inline-detail", [n+zoom for n in ("icons","links","sizes","workbench")], pairs)
    add("rust/tests/paragraph-qa", ["cases.json", "paragraphs.txt"], [""])
    for group in ("paper", "work", "muted", "night"):
        add("rust/tests/paragraph-qa", [f"{group}-{zoom}" for zoom in (100, 125, 150)], pairs)
    for zoom in ["1", "1.0625", "1.25"]:
        kinds = "short cjk labels latin size orders latinbold bold mixed".split()
        add("rust/tests/fonts", [f"{name}-{zoom}" for name in kinds], pairs + [".txt"])
    add("rust/tests/fonts/paragraph", "deng17 gray17 simsun18 spaced16 web18 yahei17".split(), pairs)
    add("rust/tests/multiface", "board gray headline latin office opacity windows zoom".split(), pairs)
    add("rust/tests/fresh", "mail station studio tickets".split(), pairs)
    add("rust/tests/mixed", [f"0_{n}" for n in range(7)], pairs)
    add("rust/tests/mixed", [f"1_{n}" for n in range(7)], [".png"])
    add("rust/tests/validation", range(8), ["_0.png", "_1.png", "_bg.png"])
    add(
        "rust/tests/verification",
        "FangSonglabels FangSongsmall short gray".split(),
        [".png", "_target.png", ".truth.json"],
    )
    lists = """box_list dot_list circled_list circled_row circled_tight check_list files_list
        list_list list_row list_tight nav_list nav_row nav_tight todos_list todos_row todos_tight
        ul_list tightul_list table_row table_tight""".split()
    for zoom in ["1", "1.0625", "1.25", "1.5"]:
        add("rust/tests/lists", [f"{name}_{zoom}" for name in lists], pairs + [".blank.png", ".txt"])
        add("tests/fixtures/inline", [f"styled{zoom}"], ["_source.png", "_target.png"])
        add("tests/fixtures/scenarios", [f"scale{zoom}"], ["_0.png", "_1.png", "_empty.png"])
    add("tests/fixtures/browser", "empty grid novel para source target".split(), [".png"])
    add("tests/fixtures/desktop", ["source", "target"], [".png"])
    add("tests/fixtures/office", ["excel", "word"], ["_source.png", "_target.png", "_empty.png"])
    add("tests/fixtures/reading", "article dense long thin tight".split(), ["_0.png", "_1.png"])
    add("tests/fixtures/scenarios", ["chat", "gradient"], ["_0.png", "_1.png", "_empty.png"])
    add("tests/fixtures/scenarios", ["mixed"], [".png"])
    add("reports/independent", range(5), ["_0.png", "_1.png"])
    return files


def native_files():
    files = {f"anytext/models69/{name}": ROOT / "anytext/models69" / name for name in MODELS}
    files.update({f"rust/runtime/{name}": RUST / "runtime" / name for name in DLLS + RUNTIME_NOTICES})
    return files


def key_path(name):
    size = len(name)
    if size < 3:
        return f"{size}/{name}"
    if size == 3:
        return f"3/{name[0]}/{name}"
    return f"{name[:2]}/{name[2:4]}/{name}"


def offline_registry(notices: Path):
    """Reconstruct a minimal public local registry. Never copy Cargo home/config,
    index cache files, unpacked packages or arbitrary registry directories.
    Cargo resolves target-specific edges using the entire lock, but only needs
    source archives for this Windows target and its host-side build tools.
    """
    require(digest(RUST / "Cargo.lock") == LOCK, "Re-review the changed Cargo lock")
    packages = tomllib.loads((RUST / "Cargo.lock").read_text("utf8"))["package"]
    record = read(notices).decode("utf-8-sig").split("License and notice texts")[0]
    require(record.startswith("Chameleon 1.0 for Windows x64"), "Wrong portable release")
    win = set(re.findall(r"(?m)^https://crates.io/crates/([\w.-]+)/([\w.+-]+)\s*$", record))
    require(len(win) == 164, "Unexpected Windows dependency set")
    home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")).absolute()
    registry = home / "registry"
    public = "index.crates.io-1949cf8c6b5b557f"
    local = ROOT / "vendor"
    bundled = local.is_dir()
    index = local / "index" if bundled else registry / "index" / public / ".cache"
    archives = local if bundled else registry / "cache" / public
    rows = defaultdict(list)
    items = {}
    for package in packages:
        name, version = package["name"], package["version"]
        if (name, version) == ("chameleon", VERSION):
            continue
        checksum = package["checksum"]
        require(
            package["source"] == "registry+https://github.com/rust-lang/crates.io-index",
            "Unexpected non-public dependency",
        )
        key = valid_name(key_path(name))
        data = read(index / key)
        records = data.splitlines() if bundled else data.split(b"\0")
        entry = next(
            (
                e
                for raw in records
                if raw.startswith(b"{") and (e := json.loads(raw)).get("vers") == version
            ),
            None,
        )
        require(
            entry and entry["name"] == name and entry["cksum"] == checksum,
            f"Missing or changed public record for {name} {version}",
        )
        # Keep only the public resolver fields. A review pin also covers the
        # nested dependency and feature tables for all 306 locked versions.
        fields = "name vers deps cksum features features2 yanked links rust_version v".split()
        row = {k: entry[k] for k in fields if k in entry}
        rows[key].append(json.dumps(row, sort_keys=True, separators=(",", ":")) + "\n")
        if (name, version) in win:
            filename = valid_name(f"{name}-{version}.crate")
            path = archives / filename
            require(digest(path) == checksum, f"Cargo checksum failed for {filename}")
            items[f"vendor/{filename}"] = path
    require(len(items) == len(win), "Missing archives listed in the portable notices")
    indexes = {f"vendor/index/{k}": "".join(v).encode() for k, v in rows.items()}
    require(group_digest(indexes) == INDEX_SET, "Public dependency index changed")
    items.update(indexes)
    return items, win


def check_sidecar(path: Path):
    actual = digest(path)
    expected = f"{actual}  {path.name}"
    require(
        read(path.with_suffix(".sha256")).decode("ascii").strip() == expected,
        "Archive checksum or filename does not match",
    )
    return actual


def add_fonts(files, public):
    path = RUST / "assets/fonts/manifest.json"
    require(digest(path) == FONT_LOCK, "Re-review the changed font manifest")
    manifest = json.loads(path.read_text("utf8"))
    families = manifest["families"]
    count = sum(len(group["files"]) for group in families)
    require((len(families), count) == (103, 204), "Wrong font pack revision")
    files["rust/assets/fonts/manifest.json"] = path
    public["fonts/manifest.json"] = path
    for group in families:
        require(group["license"] in {"OFL-1.1", "Apache-2.0", "UFL-1.0", "MIT AND Bitstream-Vera", "HarmonyOS-Sans", "MiSans"}, "Unexpected font license")
        entries = [*group["files"], group["license_file"], *group.get("extra_notices", [])]
        if "fontlog" in group:
            entries.append(group["fontlog"])
        for entry in entries:
            name = valid_name(entry["path"])
            if name == "notices/NotoSansSC-LICENSE.txt":
                src = "rust/runtime/NotoSansSC-LICENSE.txt"
            elif name == "fonts/NotoSansSC.ttf":
                src = "rust/assets/NotoSansSC.ttf"
            else:
                require(
                    name.startswith("fonts/" + group["key"] + "/")
                    and (name.endswith((".txt", ".ttf")) or name in {
                        "fonts/misans/LICENSE.pdf",
                        "fonts/glowsanssc/GlowSansSC-Normal-Regular.otf",
                    }),
                    "Unreviewed font resource",
                )
                src = "rust/assets/" + name
            file = ROOT / src
            require(
                digest(file) == entry["sha256"] and file.stat().st_size == entry["bytes"],
                f"Font or license digest failed for {name}",
            )
            files[src] = file
            public[name] = file


def check_portable(directory, public, trial):
    for name, original in public.items():
        require(digest(directory / name) == digest(original), f"Portable mismatch: {name}")
    archive = directory.parent / (PORTABLE + "-Windows-x64.zip")
    if not archive.exists() and trial:
        # package.ps1 -StageOnly emits a directory without the ZIP.
        for key, name in handbook().items():
            require(
                digest(directory / name) == digest(RUST / f"reports/{key}.html"),
                f"Unverified staged document: {key}",
            )
        return
    check_sidecar(archive)
    with zipfile.ZipFile(archive) as package:
        require(len(package.namelist()) == len(set(package.namelist())), "Duplicate portable entries")
        for name, original in public.items():
            with package.open(PORTABLE + "/" + name) as f:
                require(
                    hashlib.file_digest(f, "sha256").hexdigest() == digest(original),
                    f"Portable archive differs at {name}",
                )


def collect(portable, trial):
    regular(portable, directory=True)
    require(portable.name == PORTABLE, "Expected the Chameleon-1.0 portable folder")
    require(
        tomllib.loads(read(RUST / "Cargo.toml").decode())["package"]["version"] == VERSION,
        "Wrong Rust package version",
    )
    files = fixtures()
    require(group_digest(files) == FIXTURE_SET, "A reviewed test fixture or built-in asset changed")
    binary = native_files()
    require(group_digest(binary) == NATIVE_SET, "A model, runtime or license changed")
    files.update(binary)
    for name in [
        "build.rs",
        "Cargo.lock",
        "Cargo.toml",
        "chameleon.ico",
        "chameleon.png",
        "assets/brand-source.png",
        "assets/words-ui.txt",
        "chameleon.manifest",
        "assets/support.png",
        "assets/Catalog-NOTICE.txt",
        "assets/sonovel.sha256",
        "reports/qa10.json",
        "reports/pipeline10.json",
        "reports/sonovel-check.json",
        "tools/package.ps1",
        "tools/installer.ps1",
        "tools/installer.nsi",
        "tools/installer_check.ps1",
        "tests/epub/fixture.py",
        "tests/adaptive/render.py",
        "tests/consistency/render.py",
        "tests/novel-flow/render.py",
        "tools/detail_template.html",
        "tools/adaptive_template.html",
        "tests/inline-detail/render.py",
        "tests/paragraph-qa/render.py",
        "tests/paragraph-qa/README.md",
        "tests/reading/README.md",
        "tests/clarity/README.md",
        "tests/paragraph-qa/report.html",
        "tests/mixed/baseline.json",
        "tests/multiface/baseline.json",
        "tests/clarity/baseline.json",
        "tests/clarity/v4.png",
        "tests/clarity/coverage.png",
        "tests/clarity/report.html",
        "tests/clarity/reference.py",
        "tests/clarity/performance.py",
        "tests/reading/verify.py",
        "tests/fonts/paragraph/generate.py",
    ]:
        files["rust/" + name] = RUST / name
    for folder, names, suffix in [
        ("src", MODULES, ".rs"),
        ("examples", EXAMPLES, ".rs"),
        ("tests", TESTS, ".rs"),
        ("tools", TOOLS, ".py"),
    ]:
        for name in names:
            path = f"rust/{folder}/{name}{suffix}"
            files[path] = ROOT / path
    for file in ("source100.png","source125.png","source150.png","target100.png","target125.png","target150.png","test.json","render.py"):
        files["rust/tests/wordflow/"+file] = RUST/"tests/wordflow"/file
    for name in ("README.md",):
        path = RUST / name
        if path.exists() and "1.0" in read(path).decode("utf-8-sig").splitlines()[0]:
            files["rust/" + name] = path

    public = {"models/" + n: ROOT / "anytext/models69" / n for n in MODELS}
    public.update({n: RUST / "runtime" / n for n in DLLS})
    for name in RUNTIME_NOTICES + EXTRA_NOTICES:
        relative = "notices/" + name
        files[relative] = portable / relative
        public[relative] = RUST / "runtime" / name if name in RUNTIME_NOTICES else files[relative]
    rules = read(RUST/"assets/sonovel.sha256").decode("utf-8")
    for record in rules.splitlines():
        expected,relative=record.split("  ",1)
        part=valid_name("SoNovel/"+relative)
        reviewed=RUST/part
        require(digest(reviewed)==expected, f"Unexpected So Novel component: {part}")
        files["rust/"+part]=reviewed
        if relative not in ("bridge/check.py","bridge/fixture.py"):
            public[part]=reviewed
    files["LICENSE"]=public["LICENSE"]=ROOT/"LICENSE"
    public["notices/Catalog-NOTICE.txt"]=RUST/"assets/Catalog-NOTICE.txt"
    for key, name in handbook().items():
        files[f"rust/reports/{key}.html"] = portable / name
        public[name] = portable / name
    # Use the exact public illustrations shipped with the manual. No arbitrary paths.
    names = re.findall(r'shot\("([a-zA-Z0-9-]+)"', read(RUST/"tools/guide.py").decode("utf-8"))
    for asset in [*(f"{name}.png" for name in sorted(set(names))), "imitation71.webp"]:
        files[f"rust/reports/{asset}"] = RUST / "reports" / asset
    for name in DEVELOPER_REPORTS:
        files[f"rust/reports/{name}.html"]=RUST / f"reports/{name}.html"
    for name in ["wave.js","base.png","yellow.png","render.sh","使用说明.txt","start.png","green.png","end.png"]:
        files["rust/assets/wave/"+name]=RUST/"assets/wave"/name
    add_fonts(files, public)
    check_portable(portable, public, trial)
    registry, packages = offline_registry(files["notices/Cargo-licenses.txt"])
    files.update(registry)
    files[".cargo/config.toml"] = CONFIG
    files["README.md"] = GUIDE.encode("utf8")
    require(len({valid_name(name).casefold() for name in files}) == len(files), "Duplicate source name")
    # Screen for local build paths accidentally embedded in an otherwise
    # approved Rust source file or public guide. Never scan any user folder.
    private = re.compile(rb"(?i)[a-z]:[\\/]+(?:users|learn)[\\/]|-----BEGIN [A-Z ]*PRIVATE KEY-----")
    for name, item in files.items():
        if name.endswith((".py", ".rs", ".html", ".md", ".ps1", ".toml")):
            require(not private.search(read(item)), f"Private path or material in {name}")
    return files, packages


def create_archive(directory: Path, items):
    path = directory / ARCHIVE
    hashes = {}

    def add(name: str, data: bytes):
        entry = zipfile.ZipInfo(SOURCE + "/" + valid_name(name), date_time=(2026, 1, 1, 0, 0, 0))
        entry.create_system = 0
        entry.external_attr = 0x20
        method = zipfile.ZIP_STORED if name.endswith((".crate", ".png")) else zipfile.ZIP_DEFLATED
        archive.writestr(entry, data, compress_type=method, compresslevel=6)

    with zipfile.ZipFile(path, "x") as archive:
        for key, item in sorted(items.items()):
            data = read(item)
            hashes[key] = sha(data)
            add(key, data)
        add("SHA256SUMS", sums(hashes))
    with (directory / SIDECAR).open("x", encoding="ascii", newline="\n") as f:
        f.write(f"{digest(path)}  {ARCHIVE}\n")
    return path, hashes


def verify(path: Path, expected=None, extract=None):
    require(path.name == ARCHIVE, "Incorrect source archive name")
    checksum = check_sidecar(path)
    hashes = {}
    seen = set()
    prefix = SOURCE + "/"
    with zipfile.ZipFile(path) as archive:
        entries = archive.infolist()
        require(len(entries) < 4000 and sum(e.file_size for e in entries) < 1024**3, "Size limit")
        for entry in entries:
            require(entry.filename.startswith(prefix) and not entry.is_dir(), "Unexpected source root")
            name = valid_name(entry.filename[len(prefix) :])
            require(name.casefold() not in seen, "Duplicate archive entry")
            seen.add(name.casefold())
            if extract is None:
                with archive.open(entry) as f:
                    value = hashlib.file_digest(f, "sha256").hexdigest()
            else:
                # Extraction is only used on the freshly created allowlisted ZIP.
                require(
                    expected is not None and (name in expected or name == "SHA256SUMS"),
                    "Unexpected entry in trial extraction",
                )
                target = extract / name
                target.parent.mkdir(parents=True, exist_ok=True)
                regular(target.parent, directory=True)
                with archive.open(entry) as source, target.open("xb") as out:
                    shutil.copyfileobj(source, out, length=1024 * 1024)
                value = digest(target)
            hashes[name] = value
    require(hashes.pop("SHA256SUMS", None) == sha(sums(hashes)), "Source manifest verification failed")
    if expected is not None:
        require(expected == hashes, "Archive differs from approved inputs")
    return checksum, len(hashes)


def run(args, cwd, env, *, capture=False, timeout=1200):
    return subprocess.run(
        list(map(str, args)),
        cwd=cwd,
        env=env,
        timeout=timeout,
        check=True,
        creationflags=subprocess.CREATE_NO_WINDOW,
        stdout=subprocess.PIPE if capture else None,
        encoding="utf8",
        errors="replace",
    ).stdout


def isolated_build(stage, packages):
    unpacked = stage / SOURCE
    project = unpacked / "rust"
    for ancestor in unpacked.parents:
        for config in ["config", "config.toml"]:
            require(
                not (ancestor / ".cargo" / config).exists(), "Ancestor Cargo config would affect trial"
            )
    # Invoke the selected toolchain itself. In particular do not point a
    # child rustup proxy at the developer's profile or cached credentials.
    toolchain = Path(run(["rustc", "--print", "sysroot"], stage, os.environ, capture=True).strip())
    cargo = regular(toolchain / "bin/cargo.exe")
    system = Path(os.environ["SystemRoot"]) / "System32"
    profile, cache, tmp = stage / "profile", stage / "cargo-home", stage / "temp"
    for folder in [cache, profile, tmp]:
        folder.mkdir()
    require(not any(cache.iterdir()) and not (project / "target").exists(), "Dirty build directory")
    env = {
        k: os.environ[k]
        for k in [
            "SystemRoot",
            "ComSpec",
            "WINDIR",
            "PATHEXT",
            "ProgramFiles",
            "ProgramFiles(x86)",
            "ProgramW6432",
            "ProgramData",
            "NUMBER_OF_PROCESSORS",
            "PROCESSOR_ARCHITECTURE",
            "PUBLIC",
        ]
        if k in os.environ
    }
    env.update(
        PATH=os.pathsep.join(
            map(
                str,
                (
                    toolchain / "bin",
                    Path(sys.executable).parent,
                    system,
                    system.parent,
                    system / "Wbem",
                    system / "WindowsPowerShell/v1.0",
                ),
            )
        ),
        USERPROFILE=str(profile),
        HOME=str(profile),
        APPDATA=str(profile),
        LOCALAPPDATA=str(profile),
        TEMP=str(tmp),
        TMP=str(tmp),
        CARGO_HOME=str(cache),
        RUSTC=str(toolchain / "bin/rustc.exe"),
        RUSTDOC=str(toolchain / "bin/rustdoc.exe"),
        CARGO_NET_OFFLINE="true",
        CARGO_BUILD_JOBS="4",
        CARGO_TARGET_DIR=str(project / "target"),
        PYTHONDONTWRITEBYTECODE="1",
    )
    compiler = run([env["RUSTC"], "-Vv"], project, env, capture=True)
    require("host: " + TARGET in compiler, "Trial needs the Windows x64 MSVC toolchain")
    print("Checking the locked graph with a new Cargo home...", flush=True)
    cmd = [
        cargo,
        "metadata",
        "--offline",
        "--locked",
        "--format-version",
        "1",
        "--filter-platform",
        TARGET,
        "--quiet",
    ]
    metadata = json.loads(run(cmd, project, env, capture=True))
    resolved = set()
    for item in metadata["packages"]:
        if item["id"] == metadata["resolve"]["root"]:
            continue
        require(
            Path(item["manifest_path"]).resolve().is_relative_to(cache.resolve()),
            "Dependency resolved outside the clean registry",
        )
        resolved.add((item["name"], item["version"]))
    require(resolved == packages, "Cargo dependencies and bundled notices disagree")
    run([sys.executable, "-B", "-X", "utf8", "tools/fonts_pack.py", "--check"], project, env)
    flags = ["--locked", "--offline", "--release", "--quiet"]
    print("Compiling Windows x64 from the extracted files...", flush=True)
    run([cargo, "build", *flags, "--bin", "chameleon"], project, env)
    run([cargo, "check", *flags, "--all-targets"], project, env)
    print("Running isolated executable and portable packaging checks...", flush=True)
    result = stage / "selftest.json"
    binary = project / "target/release/chameleon.exe"
    run([binary, "--self-test", result], stage, {**env, "PATH": str(system)}, timeout=180)
    data = json.loads(read(result))
    require(
        data["ok"]
        and data["version"] == VERSION
        and data["detected_lines"] == 5
        and data["default_selected"] == 5
        and data["epub_text"]
        and data["auto_exact"] >= 0.99
        and [b["chapters"] for b in data["classics"]]==[100]
        and data["bundled_families"] == 103
        and data["bundled_font_files"] == 204
        and len(data["additional_checks"]) == 2
        and all(c["ok"] and c["ocr_exact"] for c in data["additional_checks"]),
        "Offline source build failed its self-test",
    )
    shell = system / "WindowsPowerShell/v1.0/powershell.exe"
    run(
        [
            shell,
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            project / "tools/package.ps1",
            "-StageOnly",
        ],
        project,
        env,
        capture=True,
        timeout=300,
    )
    require(not (unpacked / "dist").exists(), "Staging wrote a distribution")
    return {
        "rustc": compiler.splitlines()[0],
        "target": TARGET,
        "empty_cargo_home": True,
        "offline": True,
        "all_targets_checked": True,
        "stage_only": True,
        "self_test": {
            k: data[k]
            for k in (
                "ok",
                "version",
                "detected_lines",
                "default_selected",
                "auto_exact",
                "epub_text",
                "bundled_families",
                "bundled_font_files",
                "additional_checks",
            )
        },
    }


def publish(stage, dist):
    """Publish only two new files. Never overwrite or remove an existing path."""
    regular(dist, directory=True)
    for name in (ARCHIVE, SIDECAR):
        require(not os.path.lexists(dist / name), f"Existing release left intact: {name}")
    for name in (ARCHIVE, SIDECAR):
        with (stage / name).open("rb") as source, (dist / name).open("xb") as target:
            shutil.copyfileobj(source, target, length=1024 * 1024)
        require(digest(stage / name) == digest(dist / name), f"Copy error at {name}")
    check_sidecar(dist / ARCHIVE)


def main():
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument(
        "--trial",
        nargs="?",
        const="",
        metavar="PORTABLE",
        help="test under work, using a portable folder or its parent (default target/trial10.txt)",
    )
    mode.add_argument(
        "--verify", type=Path, metavar="ZIP", help="check sidecar and every internal digest"
    )
    parser.add_argument("--output-root",type=Path,help="Optional staging parent containing dist/ and work/")
    args = parser.parse_args()
    if args.verify:
        checksum, count = verify(args.verify.absolute())
        print(f"Verified {count} files and SHA256SUMS. SHA256 {checksum}")
        return
    trial = args.trial is not None
    output=(args.output_root or ROOT).resolve(strict=True)
    dist = output / "dist"
    if trial:
        location = args.trial or read(RUST / "target/trial10.txt").decode("utf-8-sig").strip()
        portable = Path(location).absolute()
        if portable.name != PORTABLE:
            portable /= PORTABLE
    else:
        portable = dist / PORTABLE
        regular(dist, directory=True)
        for name in (ARCHIVE, SIDECAR):
            require(not os.path.lexists(dist / name), f"Existing release left intact: {name}")
    print("Checking approved inputs, public notices and locked dependencies...", flush=True)
    items, packages = collect(portable, trial)
    work = output / "work"
    work.mkdir(exist_ok=True)
    regular(work, directory=True)
    stage = Path(tempfile.mkdtemp(prefix="source10-", dir=work))
    print(f"Staging {len(items)} files under {stage}", flush=True)
    path, expected = create_archive(stage, items)
    require(
        expected == {name: sha(read(item)) for name, item in items.items()},
        "A release input changed during archive creation",
    )
    checksum, count = verify(path, expected, stage / SOURCE if trial else None)
    if trial:
        checks = isolated_build(stage, packages)
        summary = {
            "ok": True,
            "version": VERSION,
            "utc": datetime.now(timezone.utc).isoformat(timespec="seconds"),
            "trial": True,
            "published": False,
            "source_sha256": checksum,
            "archive_bytes": path.stat().st_size,
            "verified_files": count,
            "manifest_verified": True,
            "cargo_crates": len(packages),
            "fixed_fixture_files": len(fixtures()),
            "portable_documents": len(handbook()),
            "runtime_dlls": len(DLLS),
            "vc_runtime_dlls": 0,
            "models": 3,
            "checks": checks,
        }
        reports = regular(RUST / "reports", directory=True)
        output = reports / f".source-check-{os.getpid()}.tmp"
        output.write_text(json.dumps(summary, indent=2, ensure_ascii=False) + "\n", encoding="utf8")
        output.replace(reports / "source-check.json")
        print(f"Trial complete. No distribution changed. {path}")
    else:
        publish(stage, dist)
        print(f"Published {dist / ARCHIVE}")
    print(f"Verified {count} files and SHA256SUMS. SHA256 {checksum}")


if __name__ == "__main__":
    main()
