"""Offline integration test for the persistent So Novel worker. All HTML is synthetic."""

import argparse
import json
import os
import re
import subprocess
import tempfile
import time
from pathlib import Path

from fixture import AUTHOR, BULK, CHAPTERS, CONCURRENCY, TEXT, TITLE, WORD_COUNT, serve

HOME = Path(__file__).resolve().parent


def verify_progress(frames, total, work):
    assert [i["done"] for i in frames] == list(range(total + 1))
    assert all(
        i["kind"] == "progress" and i["workers"] == min(CONCURRENCY, total) and i["total"] == total
        for i in frames
    )
    assert all(i["written"] <= i["done"] and i["failed"]==0 for i in frames)
    assert frames[-1]["written"]==total
    sizes = [i["bytes"] for i in frames]
    assert sizes[0] == 0 and sizes == sorted(set(sizes))
    file = work / "book.txt"
    assert file.stat().st_size == sizes[-1]
    return file.read_text("utf8")


def verify(root, classes, work):
    def launch(fixture=True):
        args = [str(root / "runtime/bin/java.exe"), "-Dfile.encoding=UTF-8", "-Xms8m", "-Xmx192m"]
        if fixture:
            args.append("-Dchameleon.fixture=true")
        args += ["-cp", os.pathsep.join((str(classes), str(root / "app.jar"))), "Bridge"]
        env = {
            k: v
            for k, v in os.environ.items()
            if k.upper() not in ("JAVA_TOOL_OPTIONS", "_JAVA_OPTIONS", "JDK_JAVA_OPTIONS", "CLASSPATH")
        }
        return args, env

    def call(payload, ok=True, fixture=True):
        args, env = launch(fixture)
        p = subprocess.run(
            args,
            input=(json.dumps(payload, ensure_ascii=False) + "\n").encode(),
            env=env,
            cwd=work,
            timeout=12,
            capture_output=True,
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
        )
        assert not p.stderr and p.stdout, (p.stderr, p.stdout)
        items = []
        for line in p.stdout.decode("utf8").splitlines():
            assert line.startswith("@SONOVEL@"), line
            items.append(json.loads(line[len("@SONOVEL@") :]))
        assert (p.returncode == 0) == ok and items[-1]["kind"] == ("done" if ok else "error"), items
        if not ok and payload["op"] == "download":
            assert not (work / "book.txt").exists()
        assert not (work / "book.part").exists()
        assert not list(work.rglob("*.log"))
        return items[:-1]

    metrics = {}
    with serve(work, metrics) as url:
        search = {"op": "search", "term": "渡口 +& #"}
        book_path = url + "book/1/"
        book = dict(
            kind="book",
            title=TITLE,
            author=AUTHOR,
            sourceId=1,
            source="本地样书",
            url=book_path,
            size=f"{WORD_COUNT}字",
            latest="第3章 黎明",
            capacity=CONCURRENCY,
            total=0,
        )
        # Only copy timing settings. Every request stays on the fixture's loopback server.
        rule_path = work / "rules/main.json"
        config_path = work / "config.ini"
        original = rule_path.read_bytes()
        profile = (root / "config.ini").read_bytes()
        config_path.write_bytes(profile)
        sources = json.loads((root / "rules/main.json").read_bytes())
        direct = [
            src for src in sources
            if src["url"].startswith("https://") and not src.get("disabled")
            and not src.get("needProxy") and not src.get("search", {}).get("disabled")
            and all(src.get(section) for section in ("search", "book", "toc", "chapter"))
        ]
        assert direct
        for src in direct:
            test_rule = json.loads(original)[0]
            test_rule["crawl"] = src.get("crawl", {})
            rule_path.write_text(json.dumps([test_rule], ensure_ascii=False), "utf8")
            assert call(search) == [dict(book, capacity=100)], src["name"]
        config_path.write_bytes(profile.replace(b"concurrency = 100", b"concurrency = 2"))
        assert call(search) == [dict(book, capacity=2)]
        config_path.write_bytes(profile)
        rule_path.write_bytes(original)
        assert call(search) == [book]
        assert not call(dict(search, term="blank"))
        for word in ["deny", "redirect"]:
            call(dict(search, term=word), False)
        case = {"op": "preview", "sourceId": 1, "url": book_path}
        metadata = dict(case, op="metadata")
        other = url + "book/2/"
        mixed = [case, dict(case, url=other), dict(case, url="https://catalog.invalid/")]
        index = {r["url"]: r for r in call(dict(op="metadata", items=mixed))}
        assert index[book_path] == dict(
            kind="metadata", sourceId=1, url=book_path, total=3, size=book["size"], latest=book["latest"]
        )
        assert index[other]["size"] == "" and index[mixed[-1]["url"]]["total"] == 0
        assert not any(path.startswith("/chapter/") for path in metrics["paths"])
        assert metrics["paths"]["/book/1/"] == 1
        args, env = launch()
        args[1:1] = ["-XX:ActiveProcessorCount=2", "-XX:+UseSerialGC"]
        start = time.perf_counter()
        with subprocess.Popen(
            args,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            env=env,
            cwd=work,
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
        ) as proc:

            def send(message, ok=True):
                proc.stdin.write((json.dumps(message, ensure_ascii=False) + "\n").encode())
                proc.stdin.flush()
                result = []
                while True:
                    line = proc.stdout.readline()
                    assert line.startswith(b"@SONOVEL@"), line
                    frame = json.loads(line[len(b"@SONOVEL@") :])
                    if frame["kind"] in ("done", "error"):
                        assert (frame["kind"] == "done") == ok, frame
                        return result
                    result.append(frame)

            try:
                assert send(dict(search, term="unknown")) == [dict(book, size="")]
                cold_ms = round((time.perf_counter() - start) * 1000)
                assert send(dict(search, term="known")) == [dict(book, total=3)]
                times = []
                for i, title in enumerate(CHAPTERS):
                    tick = time.perf_counter()
                    p = send(dict(case, chapter=i))[0]
                    times.append(round(1000 * (time.perf_counter() - tick), 1))
                    assert p["total"] == len(CHAPTERS) and p["chapter"] == i and title in p["heading"]
                    assert p["author"] == AUTHOR and p["title"] == TITLE and p["intro"]
                    assert TEXT[i] in p["text"] and "✨" in p["text"]
                assert metrics["paths"]["/book/1/"] == 1
                assert send(case)[0]["chapter"] == 0
                assert metrics["paths"]["/chapter/1/1"] == 1
                for i in [-1, 3]:
                    send(dict(case, chapter=i), False)
                for cache in (work / "toc").glob("*.toc"):
                    assert TEXT[0].encode() not in cache.read_bytes()
                    cache.write_bytes(b"invalid")
                assert send(metadata)[0]["total"] == 3 and metrics["paths"]["/book/1/"] == 2
                tick = time.perf_counter()
                result = send(dict(case, op="download", url=url + "book/5/"))
                bulk_ms = round(1000 * (time.perf_counter() - tick))
                text = verify_progress(result, BULK, work)
                assert [int(n) for n in re.findall(r"标记\s*(\d+)", text)] == list(range(1, BULK + 1))
                assert 2 <= metrics["peak"] <= CONCURRENCY
                assert len(metrics["completed"]) == BULK
                assert metrics["completed"] != sorted(metrics["completed"])
                (work / "book.txt").rename(work / "verified-bulk.txt")
                invalid = dict(case, op="download",url=url+"book/3/")
                send(invalid, False)
                assert not (work/"book.txt").exists()
                for number in [2,4]:
                    partial = send(dict(case,op="download",url=url+f"book/{number}/"))
                    assert partial[-1]["failed"] == 1 and partial[-1]["written"]==3
                    ledger = json.loads((work/"missing.json").read_text("utf8"))
                    assert len(ledger)==1 and ledger[0]["index"]==1 and ledger[0]["heading"]=="第2章 晚风"
                    raw=(work/"book.txt").read_bytes()
                    assert raw[ledger[0]["offset"]:].decode("utf8").startswith("\n\n第3章")
                    assert TEXT[0] in raw.decode("utf8") and TEXT[1] not in raw.decode("utf8") and TEXT[2] in raw.decode("utf8")
                    (work/"missing.json").unlink()
                    (work/"book.txt").unlink()
                    assert not (work/"book.part").exists()
                result = send(dict(case, op="download"))
                text = verify_progress(result, 3, work)
                assert all(text.count(s) == 1 for s in [*CHAPTERS, *TEXT])
                assert all(text.index(TEXT[i]) < text.index(TEXT[i + 1]) for i in (0, 1))
                (work / "book.txt").rename(work / "verified.txt")
                send(dict(search, term="limited"), False)
                before = sum(metrics["paths"].values())
                send(search, False)
                assert before == sum(metrics["paths"].values())
            finally:
                proc.stdin.close()
            assert proc.wait(timeout=8) == 1 and not proc.stderr.read()
        print(
            json.dumps(
                dict(
                    cold_ms=cold_ms,
                    preview_ms=times,
                    bulk_ms=bulk_ms,
                    chapters=BULK,
                    max_parallel=metrics["peak"],
                    limit=CONCURRENCY,
                    source_profiles=len(direct),
                    default_workers=100,
                    reduced_workers=2,
                )
            )
        )
        for target in [
            "https://other.invalid/",
            "file:///C:/ignored",
            "http://127.0.0.1:1/",
            "http://user@127.0.0.1/",
            "//unrelated.invalid/",
        ]:
            call(dict(case, url=target), False)
        # The production worker cannot load synthetic or modified rule files.
        call(case, False, fixture=False)
        if (root / "rules/main.json").is_file():
            (work / "rules/main.json").write_bytes((root / "rules/main.json").read_bytes())
            # Cross-origin requests are refused before any network operation.
            call(dict(case, sourceId=8), False, fixture=False)
            call(dict(case, sourceId=1), False, fixture=False)
        print(
            "PASS search, chapter navigation, complete three-chapter download, "
            "empty/missing chapter, failed responses, invalid URLs, restricted rules, UTF-8 and clean shutdown"
        )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--runtime-root", type=Path, default=HOME.parent)
    parser.add_argument("--classes", type=Path, default=HOME / "classes")
    parser.add_argument("--work", type=Path, default=None)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="So Novel 样书 ", dir=args.work) as folder:
        verify(args.runtime_root.resolve(), args.classes.resolve(), Path(folder).resolve())
