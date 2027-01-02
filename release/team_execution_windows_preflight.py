"""Source-only Windows installed team setup DENIAL preflight.

No provider configured; no fixture request counts claimed; no full execution,
no isolation/signing/release proof. Future reviewed installer-owner hook only.
"""
from __future__ import annotations
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import ctypes
import hashlib
import http.client
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys
import tempfile
import threading
import time

TARGET = "windows-x64"
INTENT = "verify-windows-installed-team-modal-denial-preflight-v1"
PORT = 4444
MAX_RESPONSE = 128 * 1024
SESSION_START_TIMEOUT = 75
MAX_DRIVER = 64 * 1024 * 1024
HELPER = Path(__file__).with_name("team_execution_windows_probe.ps1")
SIGNATURE_HELPER = Path(__file__).with_name("team_execution_windows_signature.ps1")
SIGNATURE_TIMEOUT = 90
ELEMENT = "element-6066-11e4-a52e-4f735466cecf"
TOKEN = re.compile(r"[A-Za-z0-9_.:-]{1,128}")
DECIMAL = re.compile(r"[1-9][0-9]{0,19}")
VERSION = re.compile(r"[1-9][0-9]{0,3}(?:\.(?:0|[1-9][0-9]{0,7})){3}")
SHA = re.compile(r"[a-f0-9]{64}")
TEAM = 'button[data-view="team"]'
BUTTONS = {TEAM:"团队任务", "#team-setup-refresh":"读取团队设置",
           "#team-setup-enable":"启用原生团队目录"}
OBSERVE = frozenset((*BUTTONS, "#team-setup-status"))
ORIGINS = frozenset(("http://tauri.localhost", "http://tauri.localhost/", "http://tauri.localhost/index.html",
                     "https://tauri.localhost", "https://tauri.localhost/", "https://tauri.localhost/index.html"))
MANIFEST = {"schema","sourceCommit","sourceTree","runId","runAttempt","target",
            "runtimeVersion","driverVersion","driverBytes","driverSha256","provenance"}


def require(ok, code):
    if not ok: raise ValueError(code)


def unique(pairs):
    out = {}
    for k, v in pairs:
        require(k not in out, "win-team-json-duplicate")
        out[k] = v
    return out


def token(v):
    require(type(v) is str and TOKEN.fullmatch(v), "win-team-driver-token")
    return v


def decimal(v):
    require(type(v) is str and DECIMAL.fullmatch(v), "win-team-native-token")
    return v


def session_payload(native):
    # Official launch mode, not a debugger attach or security override.
    return {"capabilities":{"alwaysMatch":{"browserName":"webview2",
            "ms:edgeOptions":{"binary":str(native)}},"firstMatch":[{}]}}


def permitted(method,path,body,native,session,action):
    if (method,path)==("GET","/status"):return session is None and body is None
    if (method,path)==("POST","/session"):return session is None and body==session_payload(native)
    if type(session) is not str or not TOKEN.fullmatch(session):return False
    prefix="/session/"+session
    if not path.startswith(prefix+"/"):return False
    suffix=path[len(prefix):]
    if method=="GET" and body is None and suffix in ("/url","/title","/window/handles"):return True
    if method=="POST" and suffix=="/elements":
        return type(body) is dict and set(body)=={"using","value"} and body["using"]=="css selector" and type(body["value"]) is str and body["value"] in OBSERVE
    m=re.fullmatch(r"/element/([A-Za-z0-9_.:-]{1,128})/(displayed|enabled|text|click)",suffix)
    if m is None:return False
    if method=="GET":return body is None and m[2] in ("displayed","enabled","text")
    return method=="POST" and m[2]=="click" and body=={} and action==m[1]


def validate_driver(context,doc,pinned,digest,versions,auth):
    require(type(doc) is dict and set(doc)==MANIFEST and doc["schema"]=="pixh-windows-webview2-driver-provision-v1"
            and doc["provenance"]=="microsoft-official-webdriver" and doc["target"]==TARGET
            and all(doc[k]==context[k] for k in ("sourceCommit","sourceTree","runId","runAttempt","target")),
            "win-team-driver-provenance")
    require(type(pinned) is str and SHA.fullmatch(pinned) and doc["driverSha256"]==pinned
            and type(doc["driverBytes"]) is int and 0<doc["driverBytes"]<=MAX_DRIVER
            and digest==(doc["driverBytes"],pinned),"win-team-driver-digest")
    v=doc["runtimeVersion"]
    require(type(v) is str and VERSION.fullmatch(v) and doc["driverVersion"]==v and versions=={v},
            "win-team-driver-runtime-version-mismatch")
    require(type(auth) is dict and set(auth)=={"valid","productVersion","fileVersion"} and auth["valid"] is True
            and auth["productVersion"]==v and auth["fileVersion"]==v,"win-team-driver-authenticode-or-version")
    return v


def process_row(row):
    require(type(row) is dict and set(row)=={"pid","parent","creation","image","runtimeVersion"}
            and type(row["pid"]) is int and row["pid"]>0 and type(row["parent"]) is int and row["parent"]>=0
            and type(row["creation"]) is str and DECIMAL.fullmatch(row["creation"])
            and type(row["image"]) is str and 0<len(row["image"])<=4096
            and (row["runtimeVersion"] is None or type(row["runtimeVersion"]) is str),"win-team-process-facts")
    return row


def snapshot_facts(doc,driver_pid,creation):
    require(type(doc) is dict and set(doc)=={"processes","listeners","nonLoopbackTcp","udpEndpoints"}
            and type(doc["processes"]) is list and 1<=len(doc["processes"])<=64
            and type(doc["listeners"]) is list and len(doc["listeners"])<=128
            and all(type(doc[k]) is int and doc[k]>=0 for k in ("nonLoopbackTcp","udpEndpoints")),
            "win-team-network-observation")
    rows={}
    for row in doc["processes"]:
        row=process_row(row);require(row["pid"] not in rows,"win-team-process-duplicate");rows[row["pid"]]=row
    require(driver_pid in rows and rows[driver_pid]["creation"]==creation,"win-team-driver-changed")
    for pid in rows:
        seen=set()
        while pid!=driver_pid:
            require(pid in rows and pid not in seen,"win-team-child-tree");seen.add(pid)
            parent=rows[pid]["parent"]
            require(parent in rows and int(rows[parent]["creation"])<=int(rows[pid]["creation"]),"win-team-child-age")
            pid=parent
    ports=[]
    for row in doc["listeners"]:
        require(type(row) is dict and set(row)=={"pid","port","loopback"} and type(row["pid"]) is int
                and type(row["port"]) is int and 1<=row["port"]<=65535 and row["loopback"] is True
                and row["pid"] in rows,"win-team-nonloopback-or-unowned-listener")
        if row["port"]==PORT:ports.append(row["pid"])
    require(ports and set(ports)=={driver_pid},"win-team-driver-listener")
    return rows,doc["nonLoopbackTcp"],doc["udpEndpoints"]


def expected_body(revision):
    require(type(revision) is int and 0<=revision<=9007199254740991,"win-team-catalog-revision")
    return ("Enable local team catalog for this Pixh session?\n\n"
            f"Catalog revision: {revision}\n"
            "Pixh will create and verify a private backup, then upgrade the local catalog for long messages and team records.\n"
            "Existing conversations remain local. This does not enable model runtime, launch an agent, execute a task, or contact an external provider. Enabling must be repeated after restart.")


def safe_environment(env,work):
    allowed={"SYSTEMROOT","WINDIR","SYSTEMDRIVE","COMSPEC","PATH","PATHEXT","USERPROFILE","LOCALAPPDATA","APPDATA",
             "PROGRAMDATA","PROGRAMFILES","PROGRAMFILES(X86)","PROGRAMW6432","USERNAME","USERDOMAIN",
             "PROCESSOR_ARCHITECTURE","NUMBER_OF_PROCESSORS"}
    result={k.upper():v for k,v in env.items() if k.upper() in allowed}
    require(all(result.get(k) for k in ("SYSTEMROOT","PATH","USERPROFILE","LOCALAPPDATA")),"win-team-private-environment")
    result["TEMP"]=result["TMP"]=str(work)
    return result


def wait_for(probe,code,seconds=20):
    deadline=time.monotonic()+seconds
    while time.monotonic()<deadline:
        v=probe()
        if v:return v
        time.sleep(.15)
    raise ValueError(code)


def classify_session_error(raw):
    """Only fixed categories from the bounded driver's own W3C response."""
    try:doc=json.loads(raw,object_pairs_hook=unique)
    except (ValueError,UnicodeError):return "INVALID_JSON"
    value=doc.get("value") if type(doc) is dict else None
    if type(value) is not dict:return "INVALID_ENVELOPE"
    error=value.get("error");message=value.get("message")
    if error!="session not created":return "OTHER_ERROR"
    if type(message) is not str:return "SESSION_NOT_CREATED"
    for phrase,category in (("DevToolsActivePort file doesn't exist","DEVTOOLS_ACTIVE_PORT_ABSENT"),
                            ("DevToolsActivePort file does not exist","DEVTOOLS_ACTIVE_PORT_ABSENT"),
                            ("chrome not reachable","BROWSER_NOT_REACHABLE"),
                            ("failed to start","BROWSER_START_FAILED")):
        if phrase in message:return category
    return "SESSION_NOT_CREATED"


@contextmanager
def owned_work(temp,identity,remove):
    """No implicit recursive cleanup on failed ownership or incomplete launch."""
    work=Path(tempfile.mkdtemp(prefix="pixh-win-team-preflight-",dir=temp)).resolve(strict=True)
    observed=identity(work,TARGET)
    try:
        yield work
    except BaseException:
        print("PIXH_WINDOWS_TEAM_WORK_PRESERVED_AFTER_REFUSAL",flush=True)
        raise
    else:
        # Caller returned only after verified children exited and profile removed.
        remove(work,TARGET,observed)


class Client:
    def __init__(self,native):self.native=native;self.session=None;self.action=None
    def request(self,method,path,body=None):
        require(permitted(method,path,body,self.native,self.session,self.action),"win-team-driver-command")
        start=method=="POST" and path=="/session"
        conn=http.client.HTTPConnection("127.0.0.1",PORT,timeout=SESSION_START_TIMEOUT if start else 25)
        try:
            conn.request(method,path,body=None if body is None else json.dumps(body).encode(),
                         headers={"Content-Type":"application/json","Connection":"close"})
            response=conn.getresponse();raw=response.read(MAX_RESPONSE+1)
            if start and response.status!=200:
                category=classify_session_error(raw) if len(raw)<=MAX_RESPONSE else "OVERSIZED"
                print("PIXH_WINDOWS_TEAM_SESSION_REFUSED="+category,flush=True)
            require(response.status==200 and len(raw)<=MAX_RESPONSE,"win-team-driver-http")
            doc=json.loads(raw,object_pairs_hook=unique)
            require(type(doc) is dict and set(doc)=={"value"},"win-team-driver-envelope")
            return doc["value"]
        except TimeoutError:
            if start:
                print("PIXH_WINDOWS_TEAM_SESSION_REFUSED=HTTP_TIMEOUT",flush=True)
                raise ValueError("win-team-session-http-timeout") from None
            raise
        finally:conn.close()
    def ready(self):
        try:
            v=self.request("GET","/status");return type(v) is dict and v.get("ready") is True
        except (OSError,ValueError):return False
    def start(self,version):
        v=self.request("POST","/session",session_payload(self.native));require(type(v) is dict and type(v.get("capabilities")) is dict,"win-team-driver-session")
        caps=v["capabilities"]
        require(caps.get("browserName") in ("webview2","MicrosoftEdge") and caps.get("browserVersion")==version,"win-team-browser-version")
        self.session=token(v.get("sessionId"))
    def get(self,suffix):return self.request("GET","/session/"+token(self.session)+"/"+suffix)
    def window(self):
        h=self.get("window/handles")
        require(type(h) is list and len(h)==1 and self.get("title")=="Pixh" and self.get("url") in ORIGINS,"win-team-driver-origin")
        return token(h[0])
    def element(self,selector):
        require(selector in OBSERVE,"win-team-driver-selector")
        items=self.request("POST","/session/"+token(self.session)+"/elements",{"using":"css selector","value":selector})
        require(type(items) is list and len(items)<=1,"win-team-control-ambiguity")
        if not items:return None
        require(type(items[0]) is dict and set(items[0])=={ELEMENT},"win-team-driver-element")
        return token(items[0][ELEMENT])
    def property(self,item,name):return self.get("element/"+token(item)+"/"+name)
    def visible(self,selector,enabled=False):
        item=self.element(selector)
        return item if item and self.property(item,"displayed") is True and (not enabled or self.property(item,"enabled") is True) else None
    def text(self,selector):
        item=self.visible(selector);return self.property(item,"text") if item else None
    def click(self,selector,recheck):
        require(selector in BUTTONS,"win-team-driver-action")
        item=wait_for(lambda:self.visible(selector,True),"win-team-control")
        require(self.property(item,"text")==BUTTONS[selector],"win-team-control-label")
        recheck()
        require(self.visible(selector,True)==item and self.property(item,"text")==BUTTONS[selector],"win-team-control-changed")
        self.action=item
        try:require(self.request("POST","/session/"+token(self.session)+"/element/"+item+"/click",{}) is None,"win-team-driver-click")
        finally:self.action=None


class SignatureProbeTimeout(TimeoutError):
    """Fixed stage only; never retain subprocess command or output."""
    def __init__(self,stderr):
        lines=stderr.splitlines() if isinstance(stderr,bytes) else ()
        if b"PIXH_WIN_SIGNATURE_VERSION_END" in lines:self.phase="AFTER_VERSION"
        elif b"PIXH_WIN_SIGNATURE_END" in lines:self.phase="VERSION"
        elif b"PIXH_WIN_SIGNATURE_BEGIN" in lines:self.phase="OS_TRUST"
        else:self.phase="STARTUP"
        super().__init__("win-team-signature-probe-timeout")


def probe(action,env,**args):
    system=Path(env.get("SYSTEMROOT",""))
    require(system.is_absolute(),"win-team-powershell-path")
    powershell=system/"System32"/"WindowsPowerShell"/"v1.0"/"powershell.exe"
    signature=action in ("tool","runtime")
    if signature:require(set(args)=={"DriverPath"},"win-team-signature-arguments")
    helper=SIGNATURE_HELPER if signature else HELPER
    cmd=[str(powershell),"-NoProfile","-NonInteractive","-STA","-File",str(helper),"-Action",action]
    for k,v in args.items():cmd.extend(("-"+k,str(v)))
    try:
        done=subprocess.run(cmd,env=env,stdout=subprocess.PIPE,stderr=subprocess.PIPE,
                            timeout=SIGNATURE_TIMEOUT if signature else 25)
    except subprocess.TimeoutExpired as error:
        if signature:raise SignatureProbeTimeout(error.stderr) from None
        raise
    require(len(done.stdout)<=MAX_RESPONSE,"win-team-probe-output")
    try:data=json.loads(done.stdout,object_pairs_hook=unique)
    except (ValueError,UnicodeError):raise ValueError("win-team-native-probe") from None
    if done.returncode:
        code=data.get("refused") if type(data) is dict else None
        raise ValueError(code if type(code) is str and re.fullmatch(r"win-team-[a-z0-9-]{1,74}",code) else "win-team-native-probe")
    require(type(data) is dict and "refused" not in data,"win-team-native-probe")
    if signature:
        require(set(data)=={"valid","productVersion","fileVersion"} and type(data["valid"]) is bool
                and all(type(data[k]) is str and VERSION.fullmatch(data[k]) for k in ("productVersion","fileVersion")),
                "win-team-signature-response")
    return data


class Lease:
    """Retain exact native process handle (not name-based process control)."""
    def __init__(self,pid,path):
        from ctypes import wintypes as w
        k=ctypes.WinDLL("kernel32",use_last_error=True);self.k=k
        k.OpenProcess.argtypes=(w.DWORD,w.BOOL,w.DWORD);k.OpenProcess.restype=w.HANDLE
        k.QueryFullProcessImageNameW.argtypes=(w.HANDLE,w.DWORD,w.LPWSTR,ctypes.POINTER(w.DWORD));k.QueryFullProcessImageNameW.restype=w.BOOL
        k.WaitForSingleObject.argtypes=(w.HANDLE,w.DWORD);k.WaitForSingleObject.restype=w.DWORD
        k.GetExitCodeProcess.argtypes=(w.HANDLE,ctypes.POINTER(w.DWORD));k.GetExitCodeProcess.restype=w.BOOL
        k.CloseHandle.argtypes=(w.HANDLE,);k.CloseHandle.restype=w.BOOL
        self.h=k.OpenProcess(0x1000|0x100000,False,pid);self.path=path
        require(bool(self.h),"win-team-process-handle")
        try:self.verify()
        except Exception:self.close();raise
    def verify(self):
        from ctypes import wintypes as w
        require(self.k.WaitForSingleObject(self.h,0)==258,"win-team-process-exited")
        size=w.DWORD(32768);buf=ctypes.create_unicode_buffer(size.value)
        require(bool(self.k.QueryFullProcessImageNameW(self.h,0,buf,ctypes.byref(size)))
                and Path(buf.value).resolve(strict=True)==self.path,"win-team-process-image")
    def wait(self,clean=False,timeout_ms=25000):
        from ctypes import wintypes as w
        require(0<timeout_ms<=25000 and self.k.WaitForSingleObject(self.h,timeout_ms)==0,"win-team-process-exit")
        if clean:
            code=w.DWORD();require(bool(self.k.GetExitCodeProcess(self.h,ctypes.byref(code))) and code.value==0,"win-team-process-exit-code")
    def close(self):
        if self.h:self.k.CloseHandle(self.h);self.h=None


def reported_version_observation(raw,version):
    """Classify known shapes only. Never return driver output or version text."""
    if not raw:return ("EMPTY","NONE","NONE","NONE")
    if len(raw)>=1024:return ("OVERSIZED","NONE","NONE","NONE")
    encoding="ASCII"
    try:
        if raw.startswith(b"\xef\xbb\xbf"):
            encoding="UTF8_BOM";text=raw.decode("utf-8-sig","strict")
        elif raw.startswith((b"\xff\xfe",b"\xfe\xff")):
            encoding="UTF16_BOM";text=raw.decode("utf-16","strict")
        else:
            try:text=raw.decode("ascii","strict")
            except UnicodeDecodeError:
                encoding="UTF8";text=raw.decode("utf-8","strict")
    except UnicodeDecodeError:
        return ("BOUNDED","INVALID","NONE","NONE")
    # Recognize fixed names solely for diagnostics; only original grammar is
    # authorized by verify_reported_version below.
    candidate=text.lstrip()
    prefix="OTHER";tail=""
    for name,label in (("MSEdgeDriver","MSEDGEDRIVER_EXACT"),
            ("Microsoft Edge WebDriver","MICROSOFT_EDGE_WEBDRIVER"),
            ("Microsoft Edge Driver","MICROSOFT_EDGE_DRIVER"),
            ("msedgedriver","MSEDGEDRIVER_LOWER")):
        if candidate.startswith(name) and (len(candidate)==len(name) or candidate[len(name)].isspace()):
            prefix=label;tail=candidate[len(name):].lstrip();break
    if prefix=="OTHER" and candidate.lower().startswith("msedgedriver "):
        prefix="MSEDGEDRIVER_OTHER_CASE";tail=candidate[len("msedgedriver"):].lstrip()
    parsed=re.match(r"([0-9]+(?:\.[0-9]+){3})(?=\s|$)",tail)
    state="NO_VERSION" if not parsed else ("EXACT_VERSION" if parsed.group(1)==version else "OTHER_VERSION")
    if candidate!=text:prefix="LEADING_"+prefix
    return ("BOUNDED",encoding,prefix,state)


def verify_reported_version(result,version):
    try:
        # Actual signed driver on 406d60 reported the second exact prefix.
        # No generic extraction, case folding, BOM or stderr fallback.
        valid=(result.returncode==0 and len(result.stdout)<1024 and
               re.match(r"(?:MSEdgeDriver|Microsoft Edge WebDriver) "+re.escape(version)+r"(?:\s|$)",result.stdout.decode("ascii","strict")) is not None)
    except UnicodeDecodeError:
        valid=False
    if not valid:
        rc="ZERO" if result.returncode==0 else "NONZERO"
        stdout=reported_version_observation(result.stdout,version)
        stderr=reported_version_observation(result.stderr,version)
        print("PIXH_WINDOWS_TEAM_DRIVER_VERSION_REFUSED=RC_"+rc+":STDOUT_"+":".join(stdout)+
              ":STDERR_"+":".join(stderr),flush=True)
    require(valid,"win-team-driver-reported-version")


def guarded_driver(temp,context,env):
    import winreg
    from private_candidate import file_digest,assert_arch
    from private_system_install import ordinary,win_read
    folder=temp/"pixh-windows-webdriver-tools"
    driver=folder/"msedgedriver.exe";manifest=folder/"provision.json"
    for f in (folder,driver,manifest):
        try:f.lstat()
        except FileNotFoundError:raise ValueError("win-team-driver-not-provisioned") from None
    ordinary(folder,stat.S_ISDIR)
    for f in (driver,manifest):ordinary(f,stat.S_ISREG)
    require(all(p.resolve(strict=True)==p for p in (folder,driver,manifest)),"win-team-driver-path")
    require(0<manifest.stat().st_size<=4096,"win-team-driver-provenance")
    raw=manifest.read_bytes();require(0<len(raw)<=4096,"win-team-driver-provenance")
    doc=json.loads(raw,object_pairs_hook=unique)
    key=r"Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
    versions={v for root,view in ((winreg.HKEY_LOCAL_MACHINE,winreg.KEY_WOW64_32KEY),
              (winreg.HKEY_CURRENT_USER,winreg.KEY_WOW64_32KEY),(winreg.HKEY_CURRENT_USER,winreg.KEY_WOW64_64KEY))
              for v in [win_read(root,key,view,"pv")] if v is not None}
    auth=probe("tool",env,DriverPath=driver)
    version=validate_driver(context,doc,os.environ.get("PIXH_WINDOWS_EDGE_DRIVER_SHA256"),file_digest(driver),versions,auth)
    assert_arch(driver,TARGET)
    result=subprocess.run([str(driver),"--version"],env=env,stdout=subprocess.PIPE,stderr=subprocess.PIPE,timeout=10)
    verify_reported_version(result,version)
    require(manifest.read_bytes()==raw and file_digest(driver)==(doc["driverBytes"],doc["driverSha256"]),"win-team-driver-changed")
    return driver,version,raw


def revision(root):
    from private_normal_launch import verify_product_startup_disabled,profile_identity
    first=profile_identity(root);verify_product_startup_disabled(root)
    # Denial cannot even create a migration backup before changing schema.
    for name in ("catalog-v2.pre-team-backup.sqlite3","catalog-v2.pre-runtime-backup.sqlite3",
                 "catalog-v3.pre-team-backup.sqlite3","catalog-v4.pre-team-queue-backup.sqlite3"):
        try:(root/"profile-v1"/name).lstat()
        except FileNotFoundError:pass
        else:raise ValueError("win-team-denial-backup-created")
    return first,first[-1][0]


def run_installed_preflight(native,installer,*,intent):
    """Only the exact private candidate installer-owner callback."""
    import winreg
    from private_candidate import file_digest,command,assert_arch
    from private_product_build import source_context,receipt_path
    from team_execution_acceptance import build_record, WIN_PREFLIGHT_ENTRYPOINT
    from private_normal_launch import fresh_profile,cleanup_identity,remove_owned_profile
    from private_system_install import ordinary,windows_installed_view
    from reset_candidate_policy import no_secret_env
    require(os.name=="nt" and intent==INTENT and os.environ.get("PIXH_RUN_INSTALLED_TEAM_WINDOWS_PREFLIGHT")==INTENT,"win-team-private-opt-in")
    no_secret_env(os.environ)
    context=source_context(TARGET)
    require(context["target"]==TARGET and context["entrypoint"]==WIN_PREFLIGHT_ENTRYPOINT and context["publicationAuthorized"] is False,"win-team-private-context")
    native=Path(native);installer=Path(installer);temp=Path(os.environ["RUNNER_TEMP"]).resolve(strict=True)
    local=Path(command("pwsh","-NoProfile","-NonInteractive","-Command","[Environment]::GetFolderPath('LocalApplicationData')").decode().strip())
    require(native==local/"Pixh"/"pixh.exe" and native.resolve(strict=True)==native and installer.is_relative_to(temp)
            and installer.resolve(strict=True)==installer and installer.name==f"Pixh-{context['version']}-windows-x64.exe","win-team-installed-identity")
    ordinary(native,stat.S_ISREG);ordinary(installer,stat.S_ISREG);assert_arch(native,TARGET)
    views=(winreg.KEY_WOW64_32KEY,winreg.KEY_WOW64_64KEY);key=r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Pixh"
    windows_installed_view(native.parent,key,views,context["version"])
    require(0<receipt_path(context).stat().st_size<=8192,"win-team-build-receipt")
    raw=receipt_path(context).read_bytes();require(0<len(raw)<=8192,"win-team-build-receipt")
    build=json.loads(raw,object_pairs_hook=unique);require(build==build_record(context,build["baselineNativeSha256"],native),"win-team-build-receipt")
    native_digest=file_digest(native);asset=file_digest(installer)
    with owned_work(temp,cleanup_identity,remove_owned_profile) as work:
        env=safe_environment(os.environ,work)
        root=fresh_profile(TARGET,work,"com.ojbkxc.pixh",env)
        driver,version,manifest=guarded_driver(temp,context,env);driver_digest=file_digest(driver)
        proc=None;leases={};clean=False;observations=[];seen={};fact_lock=threading.RLock()
        try:
            # Preflight fixed port before any driver startup, never existing service.
            require(probe("port",env)=={"free":True},"win-team-driver-port-not-free")
            proc=subprocess.Popen([str(driver),f"--port={PORT}"],cwd=work,env=env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
            leases[proc.pid]=Lease(proc.pid,driver)
            stamp=probe("stamp",env,RootPid=proc.pid)
            require(stamp.get("pid")==proc.pid and Path(stamp.get("image","")).resolve(strict=True)==driver,"win-team-driver-image")
            creation=decimal(stamp.get("creation"))
            def facts():
                with fact_lock:
                    leases[proc.pid].verify();require(proc.poll() is None,"win-team-driver-exit")
                    rows,nonlocal_tcp,udp=snapshot_facts(probe("facts",env,RootPid=proc.pid,Creation=creation),proc.pid,creation)
                    observations.append((nonlocal_tcp,udp));require(len(observations)<=128,"win-team-observation-bound")
                    for pid,row in rows.items():
                        identity=(row["creation"],row["image"])
                        if pid in seen:require(seen[pid]==identity,"win-team-child-pid-reuse")
                        else:seen[pid]=identity
                        if pid not in leases:leases[pid]=Lease(pid,Path(row["image"]).resolve(strict=True))
                    return rows
            client=Client(native)
            def ready():
                try:facts();return client.ready()
                except ValueError as exc:
                    if str(exc)=="win-team-driver-listener":return False
                    raise
            wait_for(ready,"win-team-driver-ready")
            print("PIXH_WINDOWS_TEAM_SESSION_BEGIN",flush=True)
            client.start(version)
            print("PIXH_WINDOWS_TEAM_SESSION_CREATED",flush=True)
            def child():
                rows=facts();matches=[r for r in rows.values() if r["pid"]!=proc.pid and Path(r["image"]).resolve(strict=True)==native]
                require(len(matches)<=1,"win-team-product-child-ambiguity")
                if matches:
                    require(matches[0]["parent"]==proc.pid,"win-team-product-parent")
                    return matches[0]
                return None
            row=wait_for(child,"win-team-product-launch");pid=row["pid"];pcreation=decimal(row["creation"])
            main=probe("main",env,ProductPid=pid,Creation=pcreation);hwnd=decimal(main.get("main"))
            require(main=={"main":hwnd,"focused":True},"win-team-main-focus");window=client.window()
            runtime_proof={}
            def custody():
                leases[pid].verify();rows=facts()
                require(pid in rows and rows[pid]["creation"]==pcreation and rows[pid]["parent"]==proc.pid and Path(rows[pid]["image"]).resolve(strict=True)==native,"win-team-product-identity")
                runtime=[r for r in rows.values() if Path(r["image"]).name.lower()=="msedgewebview2.exe"]
                require(runtime and all(r["runtimeVersion"]==version for r in runtime),"win-team-live-webview-version")
                paths={Path(r["image"]).resolve(strict=True) for r in runtime}
                require(len(paths)==1,"win-team-live-webview-ambiguity")
                rt=next(iter(paths));ordinary(rt,stat.S_ISREG)
                require(rt.name.lower()=="msedgewebview2.exe" and rt.parent.name==version,"win-team-live-webview-path")
                if not runtime_proof:
                    auth=probe("runtime",env,DriverPath=rt)
                    require(auth=={"valid":True,"productVersion":version,"fileVersion":version},"win-team-live-webview-authenticode")
                    runtime_proof.update(path=rt,digest=file_digest(rt))
                require(runtime_proof["path"]==rt and runtime_proof["digest"]==file_digest(rt),"win-team-live-webview-changed")
                require(file_digest(native)==native_digest and file_digest(installer)==asset and file_digest(driver)==driver_digest
                        and receipt_path(context).read_bytes()==raw and (driver.parent/"provision.json").read_bytes()==manifest,"win-team-bytes-changed")
            def recheck():
                custody();require(client.window()==window,"win-team-window-changed")
                require(probe("main",env,ProductPid=pid,Creation=pcreation,Main=hwnd)=={"main":hwnd,"focused":True},"win-team-main-changed")
            recheck();client.click(TEAM,recheck);client.click("#team-setup-refresh",recheck)
            before,rev=revision(root);observed=cleanup_identity(root,TARGET);body=expected_body(rev)
            # The click may block on native modal; only read-only discovery
            # retries, never retry the actual No button.
            with ThreadPoolExecutor(max_workers=1) as pool:
                click=pool.submit(client.click,"#team-setup-enable",recheck)
                def modal():
                    custody()
                    try:return probe("dialog",env,ProductPid=pid,Creation=pcreation,Main=hwnd,ExpectedBody=body)
                    except ValueError as exc:
                        if str(exc) in ("win-team-modal-parent-enabled","win-team-dialog-ambiguity"):return False
                        raise
                dialog=wait_for(modal,"win-team-modal-not-observed")
                dh=decimal(dialog.get("dialog"));require(dialog=={"main":hwnd,"dialog":dh,"bodyVerified":True},"win-team-dialog-proof")
                custody()
                require(probe("deny",env,ProductPid=pid,Creation=pcreation,Main=hwnd,Dialog=dh,ExpectedBody=body)==
                        {"main":hwnd,"dialog":dh,"buttonId":7,"bodyVerified":True},"win-team-denial-proof")
                click.result(timeout=25)
            wait_for(lambda:client.text("#team-setup-status")=="未批准启用团队目录。","win-team-denial-readback")
            recheck();require(revision(root)==(before,rev),"win-team-denial-mutated-catalog")
            require(probe("close",env,ProductPid=pid,Creation=pcreation,Main=hwnd)=={"main":hwnd,"closeRequested":True},"win-team-close-proof")
            leases[pid].wait(clean=True)
            if proc.poll() is None:proc.terminate();proc.wait(timeout=15)
            deadline=time.monotonic()+25
            for child_pid,lease in leases.items():
                if child_pid!=pid:
                    remaining=int((deadline-time.monotonic())*1000)
                    require(remaining>0,"win-team-owned-tree-exit-timeout")
                    lease.wait(timeout_ms=min(remaining,25000))
            require(revision(root)==(before,rev) and cleanup_identity(root,TARGET)==observed,"win-team-closed-catalog-changed")
            remove_owned_profile(root,TARGET,observed);clean=True
            windows_installed_view(native.parent,key,views,context["version"])
            require(file_digest(native)==native_digest and file_digest(installer)==asset,"win-team-final-bytes")
        finally:
            # Only the directly owned Popen process may be terminated on a
            # failed startup. Never terminate unverified descendants; preserve
            # the original refusal and leave their scratch to the disposable VM.
            active_error=sys.exc_info()[0] is not None
            try:
                if proc is not None and proc.poll() is None:proc.terminate();proc.wait(timeout=15)
            except (OSError,subprocess.TimeoutExpired):
                if not active_error:raise
                print("PIXH_WINDOWS_TEAM_OWNED_DRIVER_CLEANUP_REFUSED",flush=True)
            finally:
                for lease in reversed(list(leases.values())):lease.close()
            # Failed runs retain unverified profile AND scratch.
        require(clean,"win-team-preflight-incomplete")
    return {"schema":"pixh-windows-installed-team-modal-denial-preflight-v1",
            **{k:context[k] for k in ("sourceCommit","sourceTree","target","runId","runAttempt","features","overlaySha256")},
            "nativeSha256":native_digest[1],"assetSha256":asset[1],"buildReceiptSha256":hashlib.sha256(raw).hexdigest(),
            "driverSha256":driver_digest[1],"driverVersion":version,
            "nativeMainObserved":True,"ownedNativeDialogDenied":True,"catalogUnchanged":True,"providerMetadataAbsent":True,
            "providerConfigured":False,"fixturePostsMeasured":False,"teamExecutionVerified":False,
            "egressIsolationVerified":False,"networkObservationScope":"owned-process-socket-snapshots",
            "observationSamples":len(observations),"maxNonLoopbackTcpObserved":max(n for n,_ in observations),
            "maxUdpEndpointsObserved":max(n for _,n in observations),"udpRemoteObservation":False,"publicationAuthorized":False}

def validate_final_preflight(observed,context,build,asset):
    """Validate scope only after installer removal and exact installed startup proof."""
    from team_execution_acceptance import WIN_PREFLIGHT_ENTRYPOINT
    from private_product_build import receipt_path
    require(context["entrypoint"]==WIN_PREFLIGHT_ENTRYPOINT and context["target"]==TARGET
            and context["publicationAuthorized"] is False and build["entrypoint"]==WIN_PREFLIGHT_ENTRYPOINT,
            "win-team-final-context")
    require(type(observed) is dict and observed.get("schema")=="pixh-windows-installed-team-modal-denial-preflight-v1"
            and all(observed.get(k)==context[k] for k in ("sourceCommit","sourceTree","target","runId","runAttempt","features","overlaySha256"))
            and observed.get("nativeSha256")==build["nativeSha256"] and observed.get("assetSha256")==asset[1]
            and observed.get("buildReceiptSha256")==hashlib.sha256(receipt_path(context).read_bytes()).hexdigest(),
            "win-team-final-binding")
    require(all(observed.get(k) is True for k in ("nativeMainObserved","ownedNativeDialogDenied","catalogUnchanged","providerMetadataAbsent"))
            and all(observed.get(k) is False for k in ("providerConfigured","fixturePostsMeasured","teamExecutionVerified","egressIsolationVerified","udpRemoteObservation","publicationAuthorized"))
            and observed.get("networkObservationScope")=="owned-process-socket-snapshots"
            and type(observed.get("observationSamples")) is int and observed["observationSamples"]>0
            and all(type(observed.get(k)) is int and observed[k]>=0 for k in ("maxNonLoopbackTcpObserved","maxUdpEndpointsObserved"))
            and type(observed.get("driverVersion")) is str and VERSION.fullmatch(observed["driverVersion"])
            and observed.get("driverSha256")==os.environ.get("PIXH_WINDOWS_EDGE_DRIVER_SHA256")
            and type(observed.get("driverSha256")) is str and SHA.fullmatch(observed["driverSha256"]),
            "win-team-final-scope")
    return observed
