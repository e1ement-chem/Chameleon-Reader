"""Build Bridge classes with javac 21 or a separately supplied Eclipse ECJ 3.40.0.

The packaged Windows JRE can run ECJ but omits javac. The shipped .class files
are precompiled. No compiler or internet access is required by the reader.
Optional ECJ compiler:
https://repo.maven.apache.org/maven2/org/eclipse/jdt/ecj/3.40.0/ecj-3.40.0.jar
"""
import argparse
import hashlib
import os
from pathlib import Path
import subprocess
import sys


HOME = Path(__file__).resolve().parent
DEFAULT = HOME.parent
JAR_HASH = "d0f3ee4c9bcbb94f51aff27f16ec728b7ee2b09ece76b80206ac74a1beadedb9"
ECJ_HASH = "05cc22a24e7982970f63a405fc6c820bc80b806f27f3c5a6236fc475f8f7152b"


def build(root, dest, ecj=None, javac="javac"):
    jar = root / "app.jar"
    if hashlib.sha256(jar.read_bytes()).hexdigest() != JAR_HASH:
        raise ValueError('Expected So Novel 1.12.1 (Windows) app.jar')
    dest.mkdir(parents=True, exist_ok=True)
    env = {k: v for k, v in os.environ.items() if k.upper() not in
           ('JAVA_TOOL_OPTIONS','_JAVA_OPTIONS','JDK_JAVA_OPTIONS','JDK_JAVAC_OPTIONS','CLASSPATH')}
    if ecj:
        if hashlib.sha256(ecj.read_bytes()).hexdigest() != ECJ_HASH:
            raise ValueError("Expected ECJ 3.40.0")
        compiler = [str(root / "runtime/bin/java.exe"),"-Dfile.encoding=UTF-8",
                    "-jar",str(ecj.resolve()),"-21"]
    else:
        compiler = [javac, "--release", "21"]
    proc = subprocess.run([*compiler, "-encoding","UTF-8","-proc:none","-g:none","-classpath",
                           str(jar),"-d",str(dest),str(HOME / 'Bridge.java')], env=env, capture_output=True,
                          creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    if proc.returncode:
        sys.stderr.write((proc.stdout+proc.stderr).decode("utf8", "replace"))
        proc.check_returncode()
    print('Compiled', sorted(p.name for p in dest.glob("Bridge*.class")))


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--runtime-root", type=Path, default=DEFAULT)
    p.add_argument("--out", type=Path, default=HOME / "classes")
    group = p.add_mutually_exclusive_group()
    group.add_argument("--ecj", type=Path)
    group.add_argument("--javac", default="javac")
    args = p.parse_args()
    build(args.runtime_root.resolve(), args.out.resolve(), args.ecj, args.javac)
