"""Private Windows CI normal-launch quiescence only, not a group-release proof.

Retain the exact direct WebView2 browser child of this owned Popen before
ordinary close; wait for its natural exit before the next launch or cleanup.
No global process inventory, command-line capture, termination, permission
change, relaxed cleanup, or claim that all browser descendants were observed.
"""
import ctypes
import json
import os
from pathlib import Path
import subprocess
import time

from private_candidate import require
from team_execution_windows_uia_preflight import owned_popen_creation

CIM_CHILD = r"""
param([uint32]$Parent)
$ErrorActionPreference='Stop'
[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
$rows=@(Get-CimInstance -ClassName Win32_Process -Filter ("ParentProcessId="+$Parent+" AND Name='msedgewebview2.exe'"))
$items=@(foreach($r in $rows){
    if($r.Name -cne 'msedgewebview2.exe' -or $r.ParentProcessId -ne $Parent -or
       -not $r.ExecutablePath -or $null -eq $r.CreationDate){throw 'browser identity unavailable'}
    @{pid=[int]$r.ProcessId;parent=[int]$r.ParentProcessId;image=[string]$r.ExecutablePath;created=[string]$r.CreationDate.ToFileTimeUtc()}
})
ConvertTo-Json -InputObject $items -Compress
"""


def _kernel():
    from ctypes import wintypes as w
    k=ctypes.WinDLL("kernel32",use_last_error=True)
    k.OpenProcess.argtypes=[w.DWORD,w.BOOL,w.DWORD];k.OpenProcess.restype=w.HANDLE
    k.CloseHandle.argtypes=[w.HANDLE];k.CloseHandle.restype=w.BOOL
    k.WaitForSingleObject.argtypes=[w.HANDLE,w.DWORD];k.WaitForSingleObject.restype=w.DWORD
    return k


def _rows(work,parent,timeout):
    script=work/"observe-webview-child.ps1"
    script.write_text(CIM_CHILD,encoding="ascii")
    try:
        result=subprocess.run(["pwsh","-NoProfile","-NonInteractive","-File",str(script),str(parent)],
                              stdout=subprocess.PIPE,stderr=subprocess.PIPE,timeout=timeout)
    except (OSError,subprocess.TimeoutExpired):
        raise ValueError("windows-webview-child-observation-unavailable") from None
    require(result.returncode==0 and 0<len(result.stdout)<=8192,"windows-webview-child-observation-unavailable")
    try:
        rows=json.loads(result.stdout)
    except (ValueError,UnicodeError):
        raise ValueError("windows-webview-child-observation-unavailable") from None
    require(type(rows) is list and len(rows)<=1,"windows-webview-child-ambiguous")
    return rows


class RetainedBrowser:
    """Own one limited-rights process handle; never reopen by PID after capture."""
    def __init__(self,k,pid,handle):
        self.k=k
        self.pid=pid
        self._handle=handle

    def poll(self):
        result=self.k.WaitForSingleObject(self._handle,0)
        require(result in (0,258),"windows-webview-child-wait")
        return None if result==258 else 0

    def wait_natural_exit(self):
        # Bounded separate from the narrow existing cleanup retry. A timeout
        # is a failure, not an opportunity to terminate or skip the check.
        require(self.k.WaitForSingleObject(self._handle,15000)==0,"windows-webview-child-exit-unconfirmed")

    def close(self):
        if self._handle is not None:
            handle=self._handle
            self._handle=None
            require(bool(self.k.CloseHandle(handle)),"windows-webview-child-handle-close")


def capture_owned_browser(process,native,work):
    require(os.name=="nt" and process.poll() is None,"windows-webview-child-host")
    native=Path(native)
    root_birth=owned_popen_creation(process,native)
    # Read-only bounded startup polling, not a replay of an app action.
    deadline=time.monotonic()+20
    rows=[]
    while not rows:
        remaining=deadline-time.monotonic()
        require(remaining>0 and process.poll() is None,"windows-webview-child-missing")
        rows=_rows(work,process.pid,min(remaining,10))
        if not rows:
            time.sleep(min(0.3,max(0,deadline-time.monotonic())))
    row=rows[0]
    require(type(row) is dict and set(row)=={"pid","parent","image","created"}
            and type(row["pid"]) is int and 0<row["pid"]<=0xffffffff
            and row["pid"]!=process.pid and type(row["parent"]) is int and row["parent"]==process.pid
            and type(row["image"]) is str and 0<len(row["image"])<=32768
            and type(row["created"]) is str and row["created"].isascii() and row["created"].isdecimal()
            and len(row["created"])<=20,"windows-webview-child-identity")
    image=Path(row["image"])
    try:
        require(image.is_absolute() and image.name.casefold()=="msedgewebview2.exe"
                and image.resolve(strict=True)==image,"windows-webview-child-image")
    except OSError:
        raise ValueError("windows-webview-child-image") from None
    # READ_CONTROL/PROCESS_ALL_ACCESS deliberately not requested. Only wait
    # and exact native identity query rights, no process mutation right.
    k=_kernel()
    handle=k.OpenProcess(0x00100000|0x1000,False,row["pid"])
    require(bool(handle),"windows-webview-child-handle")
    browser=RetainedBrowser(k,row["pid"],handle)
    try:
        birth=owned_popen_creation(browser,image)
        # CIM DateTime is microsecond precision. Match the existing native UIA
        # rule: same 100ns-to-microsecond bucket, and actual parent no newer.
        require(birth//10==int(row["created"])//10 and root_birth<=birth
                and owned_popen_creation(process,native)==root_birth
                and process.poll() is None and browser.poll() is None
                and time.monotonic()<deadline,"windows-webview-child-identity")
        return browser
    except BaseException:
        browser.close()
        raise
