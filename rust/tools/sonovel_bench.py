"""Time a cold So Novel download against a local, deterministic Chinese book.

Run in rust/ with Python 3.11+. Example:
    python -B tools/sonovel_bench.py --chapters 1500 --delay-ms 100 --limit 100 \
        --report sonovel10

No external requests or existing book data. The clock starts before spawning the
bundled JVM and stops when its done frame arrives, before Python verifies the TXT.
Older fixture builds may omit delays. Check the pacing flag before comparing results.
"""

import argparse
import asyncio
import hashlib
import json
import os
import re
import subprocess
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LEGACY_CLASS = "f14f1cdf13f72863b3041ed00876636cdaeb637c234d2063b34850f69a98143f"
STORY = (
    "薄雾散尽，岸边的树渐渐露出了枝条。小船从一座石桥下穿过，桥上的人停住脚步，望向远处的码头。"
    "船舱里放着一张新的航线图，河道两边的村落都注着名字。再过两个弯，就能看见对岸的灯塔。"
    "我把路上记下的水位、风向和里程抄在本子上，末尾画了一只正在起飞的白鹭。"
)


def heading(n):
    return f"第{n}章 河道记录{n:04d}"


def paragraphs(n):
    return [f"河段{n:04d}第{k}次记录。{STORY}" for k in range(1, 9)]


def chapter(n):
    return "<article>" + "".join(f"<p>{line}</p>" for line in paragraphs(n)) + "</article>"


def verify_txt(path, count):
    """Validate every paragraph and separator, including chapter order."""
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for n in range(1, count + 1):
            text = "\n".join("　　" + p for p in paragraphs(n))
            expected = f"{heading(n)}\n\n{text}\n\n".encode()
            if stream.read(len(expected)) != expected:
                raise ValueError(f"TXT differs from the generated book at chapter {n}")
            digest.update(expected)
        if stream.read(1):
            raise ValueError("Unexpected trailing chapters or content")
    return digest.hexdigest()


def make_fixture(work, url, options):
    rule = {
        "name": "河道测试书",
        "url": url,
        "search": {"method": "get", "url": url + "search?q=%s", "result": "main li", "bookName": "a"},
        "book": {"bookName": "h1", "author": "i", "intro": "#intro"},
        "crawl": {"concurrency": options.limit, "minInterval": options.min_interval_ms},
        "toc": {"item": "ol > li > a"},
        "chapter": {
            "content": "article",
            "paragraphTagClosed": True,
            "filterTxt": "(?!)",
            "filterTag": "script",
        },
    }
    (work / "rules").mkdir()
    (work / "rules/main.json").write_text(json.dumps([rule], ensure_ascii=False), "utf8")
    # Only the bundled runtime and compiled code are read from each installation.
    # The working profile, configuration and all HTTP content are synthetic.
    (work / "config.ini").write_text(
        f"""[global]
auto-update = 0
[source]
active-rules = main.json
search-limit = 30
search-filter = 1
[download]
extname = txt
txt-encoding = UTF-8
preserve-chapter-cache = 0
enable-progressbar = 0
[crawl]
concurrency = 100
min-interval = {options.min_interval_ms}
max-interval = {options.min_interval_ms}
enable-retry = 0
max-retries = 0
[web]
enabled = 0
[proxy]
enabled = 0
""",
        "utf8",
    )


class BookServer:
    """A single event loop services all connections, including idle HTTP/1.1 sockets."""

    def __init__(self, options):
        self.options = options
        toc = "".join(
            f'<li><a href="/chapter/{n}">{heading(n)}</a></li>' for n in range(1, options.chapters + 1)
        )
        self.index = f'<h1>河道测试书</h1><i>测试作者</i><p id="intro">河道见闻</p><ol>{toc}</ol>'
        self.connections = self.toc_reads = self.active = self.peak = 0
        self.started = []
        self.finished = []
        self.requests = set()
        self.completed_before_first = None
        self.out_of_order = False

    async def handle(self, reader, writer):
        self.connections += 1
        try:
            while True:
                header = await reader.readuntil(b"\r\n\r\n")
                line = header.partition(b"\r\n")[0]
                keep = self.options.keep_alive and b"connection: close" not in header.lower()
                if line == b"GET /book/1/ HTTP/1.1":
                    self.toc_reads += 1
                    data = self.index
                elif match := re.fullmatch(rb"GET /chapter/(\d+) HTTP/1\.1", line):
                    n = int(match[1])
                    if not 1 <= n <= self.options.chapters:
                        return
                    self.requests.add(n)
                    self.started.append(time.perf_counter())
                    self.active += 1
                    self.peak = max(self.peak, self.active)
                    # Five deterministic latency bands around the configured mean.
                    delay = self.options.delay_ms * (0.8 + (n * 3 % 5) / 10)
                    if n == 1:
                        delay = self.options.first_delay_ms
                    try:
                        await asyncio.sleep(delay / 1000)
                        data = chapter(n)
                    finally:
                        self.active -= 1
                    if n == 1:
                        self.completed_before_first = len(self.finished)
                    self.out_of_order |= n != len(self.finished) + 1
                    self.finished.append(time.perf_counter())
                else:
                    return
                payload = ('<!doctype html><meta charset="utf-8"><body>' + data + "</body>").encode()
                headers = (
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n"
                    f"Content-Length: {len(payload)}\r\nConnection: {'keep-alive' if keep else 'close'}\r\n\r\n"
                )
                writer.write(headers.encode("ascii") + payload)
                await writer.drain()
                if not keep:
                    return
        except (asyncio.IncompleteReadError, ConnectionError):
            pass
        finally:
            writer.close()


async def download(root, work, url, deadline):
    executable = root / "runtime/bin/java.exe"
    args = [
        str(executable),
        "-Dfile.encoding=UTF-8",
        "-Dchameleon.fixture=true",
        "-Djava.awt.headless=true",
        "-Xms12m",
        "-Xmx192m",
        "-XX:+UseSerialGC",
        "-XX:ActiveProcessorCount=2",
        "-cp",
        os.pathsep.join((str(root / "bridge/classes"), str(root / "app.jar"))),
        "Bridge",
    ]
    env = {
        k: v
        for k, v in os.environ.items()
        if k.upper() not in ("JAVA_TOOL_OPTIONS", "_JAVA_OPTIONS", "JDK_JAVA_OPTIONS", "CLASSPATH")
    }
    env.update(LOCALAPPDATA=str(work), APPDATA=str(work), TEMP=str(work), TMP=str(work))
    cmd = json.dumps({"op": "download", "sourceId": 1, "url": url + "book/1/"}).encode()
    frames = []
    start = time.perf_counter()
    proc = await asyncio.create_subprocess_exec(
        *args,
        env=env,
        cwd=work,
        stdin=asyncio.subprocess.PIPE,
        stdout=asyncio.subprocess.PIPE,
        stderr=asyncio.subprocess.DEVNULL,
        creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
    )
    try:
        proc.stdin.write(cmd + b"\n")
        await proc.stdin.drain()
        proc.stdin.close()
        async with asyncio.timeout(deadline):
            while line := await proc.stdout.readline():
                now = time.perf_counter()
                if not line.startswith(b"@SONOVEL@"):
                    raise ValueError("Unexpected output from the worker")
                frame = json.loads(line[len(b"@SONOVEL@") :])
                if frame["kind"] == "done":
                    break
                if frame["kind"] != "progress":
                    raise ValueError(frame.get("message", "Unexpected worker frame"))
                frames.append((now, frame))
            else:
                raise RuntimeError("Worker exited before confirming the download")
        if await asyncio.wait_for(proc.wait(), 10):
            raise RuntimeError(f"Worker exited with code {proc.returncode}")
        return start, now, frames
    finally:
        if proc.returncode is None:
            proc.kill()
            await proc.wait()


def summarize(root, work, host, start, end, frames):
    total = host.options.chapters
    if host.toc_reads != 1 or len(host.requests) != total or len(host.finished) != total:
        raise ValueError("Expected exactly one request for the TOC and one per chapter")
    if not frames or host.peak > host.options.limit:
        raise ValueError(f"Missing progress frames or concurrency exceeded ({host.peak})")
    done = written = size = 0
    workers = frames[0][1]["workers"]
    if not host.peak <= workers <= min(host.options.limit, total):
        raise ValueError(f"Unexpected worker count: {workers}")
    for _, row in frames:
        current = row["done"]
        committed = row.get("written", current)
        if (
            row["total"] != total
            or row["workers"] != workers
            or not (
                done <= current <= total and written <= committed <= current and row["bytes"] >= size
            )
        ):
            raise ValueError(f"Invalid download progress: {row}")
        done, written, size = current, committed, row["bytes"]
    output = work / "book.txt"
    if (
        (done, written) != (total, total)
        or (work / "book.part").exists()
        or output.stat().st_size != size
    ):
        raise ValueError("Incomplete download or incorrect byte counter")
    sha = verify_txt(output, total)
    samples = []
    for second in (1, 2, 5, 10, 20, 30, 45, 60):
        checkpoint = start + second
        if checkpoint > end:
            break
        item = next((f for t, f in reversed(frames) if t <= checkpoint), {})
        samples.append(
            {
                "second": second,
                "responses": sum(t <= checkpoint for t in host.finished),
                "done": item.get("done", 0),
                "written": item.get("written", item.get("done", 0)),
            }
        )
    elapsed = end - start
    fingerprint = hashlib.sha256((root / "bridge/classes/Bridge.class").read_bytes()).hexdigest()
    return {
        "worker_sha256": fingerprint,
        "legacy_fixture_pacing_skipped": fingerprint == LEGACY_CLASS,
        "elapsed_ms": round(elapsed * 1000, 1),
        "under_minute": elapsed <= 60,
        "chapters_per_second": round(total / elapsed, 2),
        "bytes": size,
        "mib": round(size / 1048576, 3),
        "txt_sha256": sha,
        "chapters_verified": total,
        "workers": workers,
        "peak_concurrency": host.peak,
        "connections": host.connections,
        "chapter_requests": len(host.started),
        "completed_before_first": host.completed_before_first,
        "out_of_order": host.out_of_order,
        "first_request_ms": round((host.started[0] - start) * 1000, 1),
        "first_response_ms": round((host.finished[0] - start) * 1000, 1),
        "first_progress_ms": round((next(t for t, f in frames if f["done"]) - start) * 1000, 1),
        "first_written_ms": round(
            (next(t for t, f in frames if f.get("written", f["done"])) - start) * 1000, 1
        ),
        "progress_frames": len(frames),
        "progress": samples,
        "last_frame": frames[-1][1],
    }


async def run(root, options):
    root = root.resolve(strict=True)
    host = BookServer(options)
    server = await asyncio.start_server(host.handle, "127.0.0.1", 0, backlog=256)
    async with server:
        url = f"http://127.0.0.1:{server.sockets[0].getsockname()[1]}/"
        target = ROOT / "target"
        target.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=target, prefix="目录测速-") as tmp:
            work = Path(tmp)
            make_fixture(work, url, options)
            deadline = 180 + 2 * options.chapters * (options.delay_ms + options.min_interval_ms) / (
                1000 * options.limit
            )
            return summarize(root, work, host, *await download(root, work, url, deadline))


async def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--runtime", type=Path, default=ROOT / "SoNovel")
    parser.add_argument(
        "--compare-runtime", type=Path, help="Run this baseline first on the same synthetic book"
    )
    parser.add_argument("--report", help="Optionally save reports/NAME.json")
    parser.add_argument("--chapters", type=int, default=1500)
    parser.add_argument(
        "--delay-ms",
        type=int,
        default=100,
        help="Mean response time, with deterministic +/-20%% variation",
    )
    parser.add_argument("--first-delay-ms", type=int, default=1200)
    parser.add_argument("--min-interval-ms", type=int, default=500)
    parser.add_argument("--limit", type=int, default=100)
    parser.add_argument("--keep-alive", action=argparse.BooleanOptionalAction, default=True)
    opts = parser.parse_args()
    if not (
        1 <= opts.chapters <= 10000
        and 1 <= opts.limit <= 100
        and 0 <= opts.delay_ms <= 5000
        and 0 <= opts.first_delay_ms <= 10000
        and 0 <= opts.min_interval_ms <= 3000
    ):
        parser.error("Expected 1–10000 chapters, 1–100 workers and delays within the fixture timeout")
    if opts.report and not re.fullmatch(r"[A-Za-z0-9_-]+", opts.report):
        parser.error("Use a report name without a path or extension")
    result = {
        "synthetic_loopback": True,
        "settings": {
            k: v for k, v in vars(opts).items() if k not in ("runtime", "compare_runtime", "report")
        },
    }
    if opts.compare_runtime:
        result["baseline"] = await run(opts.compare_runtime, opts)
    result["current"] = await run(opts.runtime, opts)
    if opts.compare_runtime and result["current"]["txt_sha256"] != result["baseline"]["txt_sha256"]:
        raise ValueError("Baseline and current worker generated different TXT files")
    data = json.dumps(result, indent=2, ensure_ascii=False)
    if opts.report:
        (ROOT / "reports").mkdir(exist_ok=True)
        (ROOT / "reports" / f"{opts.report}.json").write_text(data + "\n", "utf8")
    print(data)


if __name__ == "__main__":
    asyncio.run(main())
