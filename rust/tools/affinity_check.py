"""Check only the test's two synthetic colour cards on a fresh private desktop."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import uuid
import win32con as c
import win32event as event
import win32process as proc
import win32service as desks
from reattach_check import ROOT, binary


def check():
    exe = binary()
    session = "ChameleonAffinityTest" + uuid.uuid4().hex
    desk = desks.CreateDesktop(session, 0, c.GENERIC_ALL, None)
    try:
        with tempfile.TemporaryDirectory(prefix="exclusion-", dir=ROOT/"target") as tmp:
            p=Path(tmp)
            (p/"private.txt").write_text(session,encoding="utf8")
            copy=Path(shutil.copyfile(exe,p/"affinity.exe"))
            startup=proc.STARTUPINFO()
            startup.lpDesktop="WinSta0\\"+session
            test="desktop::privacy::probe::tests::isolated_two_layer_control"
            child,thread,_,_=proc.CreateProcess(str(copy),subprocess.list2cmdline([str(copy),"--exact","--ignored",test]),
                None,None,False,c.CREATE_NO_WINDOW,dict(os.environ,LOCALAPPDATA=tmp),tmp,startup)
            thread.Close()
            try:
                if event.WaitForSingleObject(child,30000)!=0:
                    proc.TerminateProcess(child,124)
                    event.WaitForSingleObject(child,5000)
                    raise TimeoutError("private surface check")
                assert proc.GetExitCodeProcess(child)==0
            finally:
                child.Close()
            data=json.loads((p/'affinity.json').read_text("utf8"))
            assert data["ok"] and data["readbacks"]==[17,0,17]
            data.update(sha256=hashlib.sha256(copy.read_bytes()).hexdigest(),isolated_desktop=True,
                        user_desktop_read=False,global_input=False)
            (ROOT/'reports/affinity.json').write_text(json.dumps(data,indent=2),"utf8")
            print(data)
    finally:
        desk.CloseDesktop()


if __name__=="__main__":
    check()
