"""Serve a synthetic book on loopback for the So Novel worker's integration tests."""

import argparse
import json
import threading
import time
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

TITLE = "渡口的灯"
AUTHOR = "陈小川"
CHAPTERS = ["河岸", "晚风", "黎明"]
TEXT = [
    "细雨落下，船沿着木桥慢慢靠岸。",
    "风从窗外吹来，桌上的纸船转了半圈。",
    "清晨第一束阳光穿过柳树，照亮了旧码头。",
]


FIRST_PAGE = [
    "河面上还浮着一层薄雾，老船工坐在舱门口，拿一截短绳修补篷布。听见有人踩上跳板，他抬了抬眼睛。",
    "“去东岸？”",
    "我摇摇头，把手里的旧照片递过去。照片上是一间临水的小屋，门口挂着一盏铜灯。屋檐下站着一个穿白衬衫的少年。",
    "他把照片凑近了些，又移远，最后用拇指轻轻抹掉了右上角的一滴雨水。",
    "“这灯我认得。那时候，每天最后一班船开出去，岸上就有人点亮它。”",
    "我问他那个人是谁。他没回答，转身从船舱里取出一把蓝布伞，示意我往桥的另一头走。",
    "石阶上长满青苔。每隔几步，就有一块石板被来往的人磨出了浅浅的凹痕。走到第三处转弯，我听见了收音机里断断续续的歌声。",
    "这里早已没有照片上那间小屋。原地开了一家修表铺，玻璃柜里摆着十几只停在不同时间的钟表。",
    "柜台后面的人正低头擦一盏灯。",
    "我收起伞，在门口站了一会儿。他也没有抬头，仿佛知道我迟早会找来。",
    "“进来吧，雨还得下好一阵。”",
    "门边的小凳上放着一只敞开的铁盒。盒里有一叠旧船票，最上面那张写着我的名字。",
]


WORD_COUNT = sum(len(t) for t in (TEXT + FIRST_PAGE)) + len(CHAPTERS) * len("第1盏灯也亮了。✨")
BULK = 24
CONCURRENCY = 5


class Handler(BaseHTTPRequestHandler):
    def handle(self):
        try:
            super().handle()
        except (ConnectionResetError, BrokenPipeError):
            # A cancelled download closes the synthetic connection mid-response.
            return

    def log_message(self, fmt, *args):
        pass

    def do_GET(self):
        path = urlsplit(self.path).path
        stats = self.server.metrics
        with self.server.counter:
            stats["paths"][path] = stats["paths"].get(path, 0) + 1
            if path.startswith("/chapter/5/"):
                stats["active"] += 1
                stats["peak"] = max(stats["peak"], stats["active"])
        try:
            self.respond()
        except (BrokenPipeError, ConnectionAbortedError, ConnectionResetError):
            pass
        finally:
            if path.startswith("/chapter/5/"):
                with self.server.counter:
                    stats["active"] -= 1
                    stats["completed"].append(int(path.rsplit("/", 1)[1]))

    def respond(self):
        request = urlsplit(self.path)
        path = request.path
        if path == "/search":
            kw = parse_qs(request.query).get("q", [""])[0]
            if kw == "deny":
                return self.send_error(403)
            if kw == "redirect":
                self.send_response(302)
                self.send_header("Connection", "close")
                self.send_header("Location", "https://catalog.invalid/other")
                self.end_headers()
                return
            if kw == "limited":
                self.send_response(429)
                self.send_header("Retry-After", "2")
                self.send_header("Connection", "close")
                self.end_headers()
                return
            if kw == "blank":
                body = "<main></main>"
            else:
                size = "" if kw == "unknown" else f"<b>{WORD_COUNT}字</b>"
                count = "共3章" if kw == "known" else "最新章节 第99章"
                body = f'<main><li><a href="/book/1/">{TITLE}</a><i>{AUTHOR}</i>{size}<span>{count}</span><em>第3章 黎明</em></li></main>'
        elif path.startswith("/book/") and path.endswith("/"):
            number = path.split("/")[2]
            body = f'<h1>{TITLE}</h1><i>{AUTHOR}</i><p id="intro">从前有座旧码头。</p><ol>'
            if number == "5":
                headings = [f"小船 {n:02}" for n in range(BULK)]
            else:
                headings = CHAPTERS
            if number == "1":
                body = f'<meta itemprop="wordCount" content="{WORD_COUNT}">' + body
            for n, heading in enumerate(headings, 1):
                link = f"/chapter/{number}/{n}"
                if number == "3" and n == 2:
                    link = "https://catalog.invalid/other"
                body += f'<li><a href="{link}">第{n}章 {heading}</a></li>'
            body += "</ol>"
        elif path.startswith("/chapter/"):
            _, _, number, n = path.split("/")
            if n == "2" and number == "2":
                return self.send_error(404)
            if number == "5":
                time.sleep(0.18 if int(n) % 5 == 1 else 0.065)
                body = f"<article><p>标记 {int(n):03d}。晚霞映在水面上。</p></article>"
            elif n == "2" and number == "4":
                body = "<article></article>"
            else:
                extra = "".join(f"<p>{p}</p>" for p in FIRST_PAGE) if n == "1" else ""
                body = f"<article><p>{TEXT[int(n) - 1]}</p><p>第{n}盏灯也亮了。✨</p>{extra}</article>"
        else:
            return self.send_error(404)
        payload = ('<!doctype html><meta charset="utf-8"><body>' + body + "</body>").encode()
        self.send_response(200)
        self.send_header("Connection", "close")
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


@contextmanager
def serve(workdir, metrics=None):
    work = Path(workdir)
    (work / "rules").mkdir(parents=True, exist_ok=True)
    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        url = f"http://127.0.0.1:{server.server_port}/"
        server.counter = threading.Lock()
        server.metrics = metrics if metrics is not None else {}
        server.metrics.update(active=0, peak=0, completed=[], paths={})
        rule = dict(
            name="本地样书",
            url=url,
            search=dict(
                method="get",
                url=url + "search?q=%s",
                result="main li",
                bookName="a",
                author="i",
                wordCount="b",
                latestChapter="em",
            ),
            crawl=dict(concurrency=CONCURRENCY,minInterval=10),
            book=dict(bookName="h1", author="i", intro="#intro"),
            toc=dict(item="ol > li > a"),
            chapter=dict(
                content="article", paragraphTagClosed=True, filterTxt="(?!)", filterTag="script"
            ),
        )
        with (work / "rules" / "main.json").open("x", encoding="utf8") as f:
            json.dump([rule], f, ensure_ascii=False)
        with (work / "config.ini").open("xb") as f:
            f.write((Path(__file__).resolve().parents[1] / "config.ini").read_bytes())
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield url
        finally:
            server.shutdown()
            thread.join(2)


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("workdir", type=Path)
    args = p.parse_args()
    with serve(args.workdir) as url:
        print(url, flush=True)
        threading.Event().wait()
