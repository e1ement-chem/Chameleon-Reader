"""Package only the Chinese public-domain body of four pinned editions.

Inputs are local UTF-8 plain text downloads in --input. This tool never
accesses the network. --check verifies the existing offline archive on any OS.
"""
from __future__ import annotations

import argparse
import ctypes as ct
import hashlib
import json
import re
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ASSETS = ROOT / "assets/books"
BOOKS = [
    (23962, "journey", "西游记", "吴承恩", 100, "bd18088ccb70d3164e3a4bc9805a6ea72095d6cc3891e4f172ed0a3d281292bb"),
]

def sha(data):
    return hashlib.sha256(data).hexdigest()

def simplified(s):
    # Source files contain punctuation, rare Han and non-BMP scalars. Always
    # count UTF-16 code units when calling the Windows NLS implementation.
    convert = ct.WinDLL("kernel32", use_last_error=True).LCMapStringEx
    convert.argtypes = [ct.c_wchar_p, ct.c_uint, ct.c_wchar_p, ct.c_int, ct.c_void_p, ct.c_int,
                        ct.c_void_p, ct.c_void_p, ct.c_ssize_t]
    convert.restype = ct.c_int
    def call(buf, size):
        out=convert("zh-CN",0x02000000,s,-1,buf,size,None,None,0)
        if not out:
            raise ct.WinError(ct.get_last_error())
        return out
    size=call(None,0)
    data=ct.create_unicode_buffer(size)
    assert call(data,size)==size
    return data.value.replace("干坤","乾坤").replace("干隆","乾隆")

def ordinal(n):
    han="零一二三四五六七八九"
    x,rest=divmod(n,100)
    y,z=divmod(rest,10)
    t=han[x]+"百" if x else ""
    if y:
        t+=("" if not x and y==1 else han[y])+"十"
    elif x and z:
        t+="零"
    return t+(han[z] if z else "")

def parse(number, raw, count):
    t=raw.decode("utf-8-sig").replace("\r\n","\n")
    t=t[t.index("第一回"):].split("*** END OF")[0].split("End of Project Gutenberg")[0]
    if number==26970:
        for a,b in [("第二十四\n回","第二十四回\n"),("第三十三\n迴","第三十三回\n"),("第六十七\n回","第六十七回\n")]:
            assert t.count(a)==1
            t=t.replace(a,b)
    lines = [l.rstrip() for l in t.splitlines() if not l.strip().startswith("----")]
    chapters=[]
    for i,line in enumerate(lines):
        m=re.fullmatch(r"第[○〇零一二三四五六七八九十百]+回(?:[：\s](.*))?",line.strip())
        if not m:
            continue
        title = (m.group(1) or "").strip()
        if not title:
            j=next(k for k in range(i+1,len(lines)) if lines[k].strip())
            title=lines[j].strip()
            lines[j]=""
        title="　".join(title.split())
        if number==24264 and chapters and title==chapters[-1][1]:
            lines[i]=""
            continue
        assert 0<len(title)<=46,(number,i,title)
        chapters.append((i,title))
    assert len(chapters)==count,(len(chapters),count)
    text=[]
    for idx,(i,title) in enumerate(chapters,1):
        end=chapters[idx][0] if idx<count else len(lines)
        body=[]
        new=True
        for l in lines[i+1:end]:
            word=l.strip()
            if not word:
                new=True
                continue
            if new or l[0].isspace() or not body:
                body.append(word)
            else:
                body[-1]+=word
            new=False
        assert len("".join(body))>=1200
        text.append(f"第{ordinal(idx)}回　{title}\n\n"+"\n".join(body))
    result=simplified("\n\n".join(text)+"\n")
    assert not any(t in result.lower() for t in ("gutenberg","http:","https:","\x00","�"))
    return result

def build(folder):
    ASSETS.mkdir(exist_ok=True,parents=True)
    meta=[]
    package=ASSETS/"classics.zip"
    tmp=package.with_suffix(".tmp")
    with zipfile.ZipFile(tmp,"w") as z:
        for number,key,name,author,count,digest in BOOKS:
            data=(folder/f"{number}-pg.txt").read_bytes()
            assert sha(data)==digest,(name,sha(data))
            text=parse(number,data,count)
            content=text.encode()
            info=zipfile.ZipInfo(f"{key}.txt",(2026,1,1,0,0,0))
            z.writestr(info,content,compress_type=zipfile.ZIP_DEFLATED,compresslevel=9)
            meta.append(dict(key="builtin-"+key,name=name,author=author,chapters=count,chars=len(text),file=info.filename,sha256=sha(content),source=f"https://www.gutenberg.org/ebooks/{number}",source_sha256=digest))
    tmp.replace(package)
    (ASSETS/"catalog.json").write_text(json.dumps(meta,ensure_ascii=False,indent=2)+"\n",encoding="utf8",newline="\n")

def check():
    catalog=json.loads((ASSETS/"catalog.json").read_text("utf8"))
    with zipfile.ZipFile(ASSETS/"classics.zip") as z:
        assert len(z.namelist())==len(BOOKS)==len(catalog)
        for row,(number,key,name,author,count,digest) in zip(catalog,BOOKS,strict=True):
            raw=z.read(key+".txt")
            t=raw.decode("utf8")
            assert sha(raw)==row['sha256'] and row['source_sha256']==digest
            assert len(t)==row["chars"] and row["chapters"]==count
            assert re.findall(r"(?m)^第([一二三四五六七八九十百零]+)回　",t)==list(map(ordinal,range(1,count+1)))
            print(name,count,len(t),flush=True)

if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("--input",type=Path)
    parser.add_argument("--check",action="store_true")
    args=parser.parse_args()
    if args.input:
        build(args.input)
    check()
