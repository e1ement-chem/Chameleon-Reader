"""Exercise the real Rust UI and So Novel worker against synthetic chapters only."""
import argparse
import hashlib
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT=Path(__file__).resolve().parents[1]
sys.path.insert(0,str(ROOT/"SoNovel/bridge"))
from fixture import serve

def check(runtime,report,images):
    env=dict(os.environ)
    folder=ROOT/"target"
    folder.mkdir(exist_ok=True)
    output=ROOT/"reports"
    output.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=folder,prefix="书架 75-") as tmp:
        work=Path(tmp)
        env.update(LOCALAPPDATA=str(work/"profile"),APPDATA=str(work/"user"),CHAMELEON_SO_FIXTURE=tmp,CHAMELEON_SO_TEST_RUNTIME=str(runtime))
        if images:
            env["CHAMELEON_CPU_REPORT"]=str(output)
        with serve(work):
            subprocess.run(["cargo","test","--release","--locked","--offline","--bin","chameleon",
                        "bundled_search_preview_and_import","--","--ignored","--nocapture"],cwd=ROOT,env=env,check=True,timeout=300)
            books=list((work/"downloads").glob("*.txt"))
            assert len(books)==1
            text=books[0].read_text(encoding="utf8")
            assert text.count("✨")==3 and "细雨落下" in text and "纸船" in text and "旧码头" in text
        assert not list(work.rglob("book.part"))
        patched=list((work/"自选目录").glob("*.txt"))
        assert len(patched)==2
        texts=[f.read_text("utf8") for f in patched]
        assert text in texts and any("第2章 晚风\n\n\n\n第3章" in v for v in texts)
        assert not (work/"pending/pending.json").exists()
    checks = subprocess.run([sys.executable,"-X","utf8","-B",str(ROOT/"SoNovel/bridge/check.py"),
               "--runtime-root",str(runtime),"--classes",str(runtime/"bridge/classes"),"--work",str(folder)],cwd=ROOT,check=True,capture_output=True,text=True,encoding="utf8",timeout=180)
    metrics=json.loads(next(line for line in checks.stdout.splitlines() if line.startswith("{")))
    print(checks.stdout.strip())
    result={"ok":True,"direct_download":True,"review_before_merge":True,"manual_repair":True,"blank_merge":True,"custom_directory":True,"restart_pending":True,"parallel_test":metrics,"version":"1.12.1","engine_sha256":hashlib.sha256((runtime/"app.jar").read_bytes()).hexdigest(),
            "worker_sha256":hashlib.sha256((runtime/"bridge/classes/Bridge.class").read_bytes()).hexdigest(),
            "fixture":"synthetic","external_requests":False,"chapters":3,"copies":1,"cancelled_clean":True,"previous_reading_intact":True}
    (output/f"{report}.json").write_text(json.dumps(result,ensure_ascii=False,indent=2),encoding="utf8")
    print(result)

if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--runtime",type=Path,default=ROOT/"SoNovel")
    p.add_argument("--report",default="sonovel-check")
    p.add_argument("--images",action="store_true")
    a=p.parse_args()
    assert a.report.isidentifier() or a.report=="sonovel-check"
    check(a.runtime.resolve(),a.report,a.images)
