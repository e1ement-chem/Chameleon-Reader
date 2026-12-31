"""从本机完整源码 ZIP 补齐 Git 工作区缺少的运行资源。需要 Python 3.11+。

    python -B rust/tools/restore_resources.py -Archive Chameleon-1.0-source.zip
    python -B rust/tools/restore_resources.py Chameleon-1.0-source.zip --check

仅恢复 rust/assets/fonts/、rust/assets/NotoSansSC.ttf、rust/SoNovel/runtime/、
rust/SoNovel/app.jar、rust/SoNovel/SoNovel-1.12.1-source.zip、rust/runtime/*.dll
及 anytext/models69/*.onnx。仓库应保留 rust/assets/sonovel.sha256、rust/SoNovel
下的 bridge、config.ini、rules、许可和声明，以及其他构建输入和第三方声明。
不会安装 Cargo 离线依赖。完整离线构建请直接解压完整源码包。
"""

import argparse
import hashlib
import os
import re
import stat
import tempfile
import zipfile
import zlib
from pathlib import Path, PureWindowsPath

ROOT = Path(__file__).absolute().parents[2]
PREFIX = "Chameleon-1.0-source/"
# SHA-256 of sorted UTF-8 "<sha256>  <relative-path>\n" records for this release.
# This pin covers binary dependencies even if no archive sidecar is available.
RESOURCE_SET = "925ddccefc37ef2c95cad5c1bb0f346a331a49fa7362624e27c5b20835cf5b79"
FILES = {
    "rust/assets/NotoSansSC.ttf",
    "rust/SoNovel/app.jar",
    "rust/SoNovel/SoNovel-1.12.1-source.zip",
    "rust/runtime/libSkiaSharp.dll",
    "rust/runtime/onnxruntime.dll",
    "rust/runtime/onnxruntime_providers_shared.dll",
    "anytext/models69/PP-OCRv6_det_medium.onnx",
    "anytext/models69/PP-OCRv6_rec_medium.onnx",
    "anytext/models69/ch_PP-OCRv5_rec_server.onnx",
}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def file_hash(stream):
    return hashlib.file_digest(stream, "sha256").hexdigest()


def regular(path: Path, *, directory=False) -> bool:
    """Inspect components without resolving symlinks or Windows junctions."""
    for item in (*reversed(path.parents), path):
        try:
            info = item.lstat()
        except FileNotFoundError:
            return False
        folder = item != path or directory
        valid = stat.S_ISDIR(info.st_mode) if folder else stat.S_ISREG(info.st_mode)
        require(
            valid
            and not (getattr(info, "st_file_attributes", 0) & 0x400)
            and (folder or info.st_nlink == 1),
            f"路径包含链接、重解析点或文件类型冲突：{item}",
        )
    return True


def checksum(archive: Path, argument: str | None) -> str | None:
    if argument and re.fullmatch("[a-fA-F0-9]{64}", argument):
        return argument.lower()
    sidecar = Path(argument).absolute() if argument else archive.with_suffix(".sha256")
    if not regular(sidecar):
        require(argument is None, f"找不到摘要文件：{sidecar}")
        return None
    require(sidecar.stat().st_size <= 4096, "摘要文件过大")
    line = sidecar.read_text(encoding="utf-8-sig").strip()
    match = re.fullmatch(r"([a-fA-F0-9]{64})(?:[ \t]+\*?([^\r\n]+))?", line)
    require(match and match[2] in (None, archive.name), f"摘要格式或文件名不匹配：{sidecar}")
    return match[1].lower()


def reserved(name: str) -> bool:
    if hasattr(os.path, "isreserved"):
        return os.path.isreserved(name)
    return PureWindowsPath(name).is_reserved()


def inspect_archive(archive: zipfile.ZipFile) -> dict[str, str]:
    entries = archive.infolist()
    require(len(entries) <= 4000 and sum(e.file_size for e in entries) < 1024**3, "源码包超过大小限制")
    files = {}
    seen = set()
    for entry in entries:
        require(
            entry.orig_filename == entry.filename
            and entry.filename.startswith(PREFIX)
            and not entry.is_dir()
            and not (entry.external_attr & 0x418)
            and stat.S_IFMT(entry.external_attr >> 16) in (0, stat.S_IFREG)
            and not (entry.flag_bits & 1),
            f"源码包版本或条目类型异常：{entry.filename!r}",
        )
        name = entry.filename[len(PREFIX) :]
        require(
            not re.search(r'[\x00-\x1f\\:*?"<>|]', name)
            and all(p and not p.endswith((".", " ")) and not reserved(p) for p in name.split("/"))
            and name.casefold() not in seen,
            f"源码包路径无效或重复：{name!r}",
        )
        seen.add(name.casefold())
        files[name] = entry

    manifest = files.pop("SHA256SUMS", None)
    require(manifest and manifest.file_size <= 2**21, "缺少或无法读取 SHA256SUMS")
    hashes = {}
    for line in archive.read(manifest).decode("utf-8").splitlines():
        value, split, name = line.partition("  ")
        require(
            split and re.fullmatch("[0-9a-f]{64}", value) and name in files and name not in hashes,
            "无效或重复的 SHA256SUMS 条目",
        )
        hashes[name] = value
    require(hashes.keys() == files.keys(), "源码文件与 SHA256SUMS 不一致")
    resources = {
        name: hashes[name]
        for name in sorted(files)
        if name in FILES or name.startswith(("rust/assets/fonts/", "rust/SoNovel/runtime/"))
    }
    records = "".join(f"{digest}  {name}\n" for name, digest in resources.items())
    require(
        hashlib.sha256(records.encode("utf-8")).hexdigest() == RESOURCE_SET,
        "运行资源与此版本不匹配，请使用对应版本的完整源码包",
    )
    for name, entry in files.items():
        with archive.open(entry) as stream:
            require(file_hash(stream) == hashes[name], f"源码包校验失败：{name}")
    return resources


def write_one(archive: zipfile.ZipFile, name: str, digest: str):
    path = ROOT / name
    regular(path.parent, directory=True)
    path.parent.mkdir(parents=True, exist_ok=True)
    require(regular(path.parent, directory=True), f"目录不可用：{path.parent}")
    with archive.open(PREFIX + name) as source:
        tmp = tempfile.NamedTemporaryFile(dir=path.parent, prefix=".restore-", delete=False)
        stage = Path(tmp.name)
        try:
            with tmp:
                actual = hashlib.sha256()
                while chunk := source.read(1024 * 1024):
                    actual.update(chunk)
                    tmp.write(chunk)
            require(actual.hexdigest() == digest, f"资源校验失败：{name}")
            # Both operations fail if another process created the destination.
            if os.name == "nt":
                os.rename(stage, path)
            else:
                os.link(stage, path)
        finally:
            stage.unlink(missing_ok=True)


def restore(path: Path, expected: str | None, check: bool):
    require(regular(path), f"找不到源码包：{path}")
    require(regular(ROOT / "rust/Cargo.toml"), "请从仓库内运行此脚本")
    with path.open("rb") as stream:
        if expected:
            require(file_hash(stream) == expected, "完整源码 ZIP 的 SHA-256 不匹配")
            stream.seek(0)
        with zipfile.ZipFile(stream) as archive:
            resources = inspect_archive(archive)
            missing = []
            for name, digest in resources.items():
                target = ROOT / name
                if not regular(target):
                    missing.append(name)
                else:
                    with target.open("rb") as existing:
                        require(file_hash(existing) == digest, f"已有文件内容不同，未覆盖：{target}")
            if not check:
                for name in missing:
                    write_one(archive, name, resources[name])
    label = "待恢复" if check else "已恢复"
    print(f"校验通过，共 {len(resources)} 项。{label} {len(missing)} 项。")


def main():
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("zip_path", nargs="?", type=Path)
    parser.add_argument("-Archive", "--archive", type=Path, help="本地完整源码 ZIP 路径")
    parser.add_argument(
        "-Sha256", "-SHA256", "--sha256", help="ZIP 摘要或摘要文件，默认读取同名 .sha256"
    )
    parser.add_argument("--check", "-Check", action="store_true", help="只校验并列出缺少的资源数量")
    args = parser.parse_args()
    if bool(args.zip_path) == bool(args.archive):
        parser.error("请指定一个本地完整源码 ZIP")
    path = (args.zip_path or args.archive).absolute()
    try:
        restore(path, checksum(path, args.sha256), args.check)
    except (OSError, ValueError, zipfile.BadZipFile, zlib.error, RuntimeError, EOFError) as error:
        parser.exit(1, f"无法恢复资源：{error}\n")


if __name__ == "__main__":
    main()
