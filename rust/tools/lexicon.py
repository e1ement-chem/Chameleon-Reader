"""Regenerate offline word lists and notices from pinned public dictionaries."""
import hashlib
import re
from pathlib import Path
from urllib.request import urlopen

ROOT = Path(__file__).resolve().parents[1]
SOURCES = [
    ("zh", "fxsjy/jieba", "67fa2e36e72f69d9134b8a1037b83fbb070b9775", "jieba/dict.txt", "7197c3211ddd98962b036cdf40324d1ea2bfaa12bd028e68faa70111a88e12a8"),
    ("en", "cmusphinx/cmudict", "74790861f652b15e4ac49015a90074ad62a27690", "cmudict.dict", "81917843c7f44ce2b094ac63873c2c7a4cf802040792c455ba3ca406891c3d22"),
]
for code, repo, revision, path, expected in SOURCES:
    url = f"https://raw.githubusercontent.com/{repo}/{revision}/"

    def fetch(part, name):
        f = ROOT / "target" / (code + "-" + name)
        return f.read_bytes() if f.exists() else urlopen(url + part, timeout=60).read()

    data = fetch(path, "dict")
    assert hashlib.sha256(data).hexdigest() == expected
    words = set()
    for line in data.decode("utf8").splitlines():
        if not line.strip():
            continue
        word = line.split()[0]
        if code == "en":
            word = word.split("(")[0].lower()
            if re.fullmatch(r"[a-z]{2,24}", word):
                words.add(word)
        elif re.fullmatch(r"[\u3400-\u9fff]{2,6}", word):
            words.add(word)
    terms = ("\n".join(sorted(words)) + "\n").encode("utf8")
    (ROOT / "assets" / f"words-{code}.txt").write_bytes(terms)
    title = f"Chameleon local word plausibility checks. Selected word spellings, no pronunciations or frequencies.\nSource {url}{path}\nSHA256 {expected}\n\n"
    (ROOT / "runtime" / (repo.split("/")[1] + "-NOTICE.txt")).write_bytes(title.encode("utf8") + fetch("LICENSE", "license"))
    print(code, len(words), len(terms))
