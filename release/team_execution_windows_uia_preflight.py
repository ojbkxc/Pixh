"""Direct installed application read-only UIA exposure. No WebDriver or input action."""
from __future__ import annotations
import ctypes
import json
import os
from pathlib import Path
import stat
import subprocess
import time

from team_execution_windows_preflight import TARGET,VERSION,safe_environment,unique,require,expected_body,revision

INTENT="verify-installed-team-windows-uia-readonly-v1"
DENIAL_INTENT="verify-installed-team-windows-uia-denial-v1"
DENIAL_SCRIPT=Path(__file__).with_name("team_execution_windows_uia_denial.ps1")
DENIAL_PHASES=frozenset(("bootstrap","common-load","compile-helper","startup","team-nav","team-refresh","team-enable","modal","deny","readback","complete"))
DENIAL_REASONS=frozenset(("process","window","uia-root","tree","control","control-owner","control-pattern","changed",
                         "dialog","dialog-body","dialog-control","dialog-focus","dialog-uncertain","action","denial-readback","uia-unavailable","probe-timeout","probe-invalid",
                         "control-missing","control-duplicate","control-offscreen","control-disabled","control-root","control-name",
                         "control-scroll-pattern","control-scroll-action"))
REFRESH_TARGET_REASONS=frozenset(("control-missing","control-duplicate","control-offscreen","control-disabled","control-root","control-name",
                 "control-owner","control-pattern","changed","window","uia-root","process","uia-unavailable",
                 "control-scroll-pattern","control-scroll-action"))
REFRESH_MARKERS=frozenset(("TEAM_HEADING","RUNS_HEADING","SETUP_HEADING","CONNECTION_NATIVE","CONNECTION_UNCONFIRMED","CONNECTION_LOCAL",
                          "SETUP_NEEDS_READ","SETUP_BUSY","SETUP_INITIAL"))
REFRESH_MARKER_VALUES=frozenset(("MISSING","DUPLICATE","UNOWNED","OFFSCREEN","VISIBLE","UNAVAILABLE"))
SCRIPT=Path(__file__).with_name("team_execution_windows_uia_probe.ps1")
REASONS=frozenset(("process","window","uia-root","tree","control","control-owner","control-pattern",
                   "changed","uia-unavailable","probe-timeout","probe-invalid","profile-not-ready"))
FALSES=("nativeConsentVerified","nativeModalObserved","controlledExecutionVerified","teamExecutionVerified",
        "externalNetworkIsolationVerified","publicationAuthorized","inputActionPerformed")


FILETIME_UNIX_EPOCH=116444736000000000
FILETIME_DATETIME_EPOCH=504911232000000000


def filetime_ticks(high,low):
    require(type(high) is int and type(low) is int and 0<=high<=0xffffffff and 0<=low<=0xffffffff,
            "windows-uia-filetime-word")
    return (high<<32)|low


def unix_time_ns(filetime):
    require(type(filetime) is int and FILETIME_UNIX_EPOCH<=filetime<=0x7fffffffffffffff,
            "windows-uia-filetime-range")
    return (filetime-FILETIME_UNIX_EPOCH)*100


def datetime_ticks(filetime):
    require(type(filetime) is int and 0<=filetime<=3155378975999999999-FILETIME_DATETIME_EPOCH,
            "windows-uia-filetime-range")
    return FILETIME_DATETIME_EPOCH+filetime


def owned_popen_creation(process,native):
    """Read the actual retained Popen process object, not a new PID lookup.
    The handle belongs to subprocess.Popen; never close or terminate it here.
    """
    from ctypes import wintypes as w
    handle=getattr(process,"_handle",None)
    require(handle is not None and process.poll() is None,"windows-uia-popen-handle")
    h=w.HANDLE(int(handle));require(bool(h),"windows-uia-popen-handle")
    k=ctypes.WinDLL("kernel32",use_last_error=True)
    k.GetProcessId.argtypes=[w.HANDLE];k.GetProcessId.restype=w.DWORD
    k.WaitForSingleObject.argtypes=[w.HANDLE,w.DWORD];k.WaitForSingleObject.restype=w.DWORD
    k.QueryFullProcessImageNameW.argtypes=[w.HANDLE,w.DWORD,w.LPWSTR,ctypes.POINTER(w.DWORD)]
    k.QueryFullProcessImageNameW.restype=w.BOOL
    k.GetProcessTimes.argtypes=[w.HANDLE]+[ctypes.POINTER(w.FILETIME)]*4
    k.GetProcessTimes.restype=w.BOOL
    require(k.GetProcessId(h)==process.pid and k.WaitForSingleObject(h,0)==258,"windows-uia-popen-identity")
    size=w.DWORD(32768);image=ctypes.create_unicode_buffer(size.value)
    require(bool(k.QueryFullProcessImageNameW(h,0,image,ctypes.byref(size)))
            and Path(image.value).resolve(strict=True)==native,"windows-uia-popen-image")
    created,exited,kernel,user=(w.FILETIME() for _ in range(4))
    require(bool(k.GetProcessTimes(h,ctypes.byref(created),ctypes.byref(exited),ctypes.byref(kernel),ctypes.byref(user))),
            "windows-uia-popen-filetime")
    value=filetime_ticks(created.dwHighDateTime,created.dwLowDateTime)
    require(value>=FILETIME_UNIX_EPOCH and k.WaitForSingleObject(h,0)==258 and process.poll() is None,
            "windows-uia-popen-exited")
    return value


def parse_observation(raw,returncode):
    if returncode!=0 or not isinstance(raw,bytes) or not 0<len(raw)<=1024:
        return {"status":"blocked","reason":"probe-invalid"}
    try:value=json.loads(raw,object_pairs_hook=unique)
    except (ValueError,UnicodeError):return {"status":"blocked","reason":"probe-invalid"}
    if type(value) is dict and set(value)=={"status","reason"}:
        if value=={"status":"read-only-uia-exposure-observed","reason":"none"}:return value
        if value["status"]=="blocked" and type(value["reason"]) is str and value["reason"] in REASONS:return value
    return {"status":"blocked","reason":"probe-invalid"}


def run_probe(process,native,creation,version,env):
    powershell=Path(env["SYSTEMROOT"])/"System32"/"WindowsPowerShell"/"v1.0"/"powershell.exe"
    require(VERSION.fullmatch(version) and creation.isascii() and creation.isdecimal(),"windows-uia-probe-scope")
    try:
        done=subprocess.run([str(powershell),"-NoProfile","-NonInteractive","-STA","-File",str(SCRIPT),
                             "-ProductPid",str(process.pid),"-Creation",creation,
                             "-NativePath",str(native),"-RuntimeVersion",version],
                            env=env,stdout=subprocess.PIPE,stderr=subprocess.PIPE,timeout=45)
    except subprocess.TimeoutExpired:return {"status":"blocked","reason":"probe-timeout"}
    return parse_observation(done.stdout,done.returncode)


def parse_denial_observation(raw,returncode):
    blocked={"status":"blocked","reason":"probe-invalid","phase":"startup"}
    if returncode!=0 or not isinstance(raw,bytes) or not 0<len(raw)<=2048:return blocked
    try:value=json.loads(raw,object_pairs_hook=unique)
    except (ValueError,UnicodeError):return blocked
    if value=={"status":"native-modal-denial-observed","reason":"none","phase":"complete",
               "modalObserved":True,"noInvoked":True,"denialReadback":True} and all(
               value.get(k) is True for k in ("modalObserved","noInvoked","denialReadback")):return value
    if type(value) is dict and set(value) in ({"status","reason","phase"},{"status","reason","phase","markers"}) and value["status"]=="blocked" and type(value["reason"]) is str and value["reason"] in DENIAL_REASONS and type(value["phase"]) is str and value["phase"] in DENIAL_PHASES:
        if "markers" not in value:return value
        markers=value["markers"]
        if value["phase"]=="team-refresh" and type(markers) is dict and set(markers)==REFRESH_MARKERS and all(type(v) is str and v in REFRESH_MARKER_VALUES for v in markers.values()):return value
    return blocked


def denial_stream_category(raw,limit):
    if not isinstance(raw,bytes):return "INVALID_TYPE"
    if not raw:return "EMPTY"
    if len(raw)>limit:return "OVERSIZED"
    try:raw.decode("utf-8","strict")
    except UnicodeDecodeError:return "NON_UTF8"
    return "BOUNDED_UTF8"


def refresh_target_hint(stderr):
    if not isinstance(stderr,bytes) or len(stderr)>8192:return None
    matches=[]
    for line in stderr.splitlines():
        for reason in REFRESH_TARGET_REASONS:
            if line==("PIXH_UIA_REFRESH_TARGET="+reason).encode("ascii"):matches.append(reason)
    return matches[0] if len(matches)==1 else None


def denial_subprocess_observation(returncode,stdout,stderr):
    # Never print the command, exception text, raw stdout/stderr or a path.
    out=denial_stream_category(stdout,2048);err=denial_stream_category(stderr,8192)
    if out=="BOUNDED_UTF8":
        if stdout.startswith(bytes([239,187,191])):out="UTF8_BOM"
        else:
            try:out="JSON_OBJECT" if type(json.loads(stdout,object_pairs_hook=unique)) is dict else "JSON_NONOBJECT"
            except (ValueError,UnicodeError):out="JSON_INVALID"
    stage="NONE";error="NONE"
    if err=="BOUNDED_UTF8":
        lines=stderr.splitlines()
        for line in lines:
            for candidate in DENIAL_PHASES:
                if line==("PIXH_UIA_DENIAL_PHASE="+candidate).encode("ascii"):stage=candidate.upper().replace("-","_")
        for token,category in ((b"ParserError","PARSER"),(b"UnexpectedToken","PARSER"),
             (b"MissingEndCurlyBrace","PARSER"),(b"ParameterBinding","PARAMETER_BINDING"),
             (b"CompilationError","COMPILATION"),(b"Add-Type","ADD_TYPE")):
            if token in stderr:error=category;break
        if error=="NONE" and any(not line.startswith((b"PIXH_UIA_DENIAL_PHASE=",b"PIXH_UIA_REFRESH_TARGET=")) for line in lines):
            error="OTHER"
    return "RC_"+("UNKNOWN" if returncode is None else "ZERO" if returncode==0 else "NONZERO")+":STDOUT_"+out+":STDERR_"+err+":PHASE_"+stage+":ERROR_"+error


def run_denial_probe(process,native,creation,version,env,body):
    powershell=Path(env["SYSTEMROOT"])/"System32"/"WindowsPowerShell"/"v1.0"/"powershell.exe"
    require(VERSION.fullmatch(version) and creation.isascii() and creation.isdecimal() and type(body) is str
            and 0<len(body)<2048,"windows-uia-denial-probe-scope")
    try:
        done=subprocess.run([str(powershell),"-NoProfile","-NonInteractive","-STA","-File",str(DENIAL_SCRIPT),
                             "-ProductPid",str(process.pid),"-Creation",creation,
                             "-NativePath",str(native),"-RuntimeVersion",version,"-ExpectedBody",body],
                            env=env,stdout=subprocess.PIPE,stderr=subprocess.PIPE,timeout=150)
    except subprocess.TimeoutExpired as exc:
        print("PIXH_WINDOWS_UIA_DENIAL_PROBE_TIMEOUT="+denial_subprocess_observation(None,exc.stdout,exc.stderr),flush=True)
        hint=refresh_target_hint(exc.stderr)
        if hint:print("PIXH_WINDOWS_UIA_REFRESH_TARGET="+hint,flush=True)
        return {"status":"blocked","reason":"probe-timeout","phase":"startup"}
    result=parse_denial_observation(done.stdout,done.returncode)
    if result["status"]=="blocked":
        print("PIXH_WINDOWS_UIA_DENIAL_PROBE_DIAGNOSTIC="+denial_subprocess_observation(done.returncode,done.stdout,done.stderr),flush=True)
        hint=refresh_target_hint(done.stderr)
        if hint:print("PIXH_WINDOWS_UIA_REFRESH_TARGET="+hint,flush=True)
    return result


def initial_revision(profile):
    from private_normal_launch import cleanup_identity
    deadline=time.monotonic()+12
    while True:
        try:
            state=revision(profile)
            return state,cleanup_identity(profile,TARGET)
        except FileNotFoundError:
            if time.monotonic()>=deadline:raise ValueError("windows-uia-denial-profile-not-ready") from None
            time.sleep(.2)


def probe_existing_installed_process(process,native,installer,record,expected,profile,platform,launch_bounds,*,denial=False):
    from private_candidate import command,file_digest
    from private_normal_launch import profile_identity,verify_product_startup_disabled
    from private_product_build import source_context,receipt_path
    from private_system_install import ordinary,win_read,windows_installed_view
    from reset_candidate_policy import canonical,sha,no_secret_env
    from team_execution_acceptance import WIN_UIA_ENTRYPOINT,WIN_UIA_DENIAL_ENTRYPOINT,build_record
    import winreg,time
    no_secret_env(os.environ)
    require(type(denial) is bool and os.name=="nt" and platform==TARGET and
            os.environ.get("PIXH_WINDOWS_TEAM_UIA_PREFLIGHT_INTENT")== (DENIAL_INTENT if denial else INTENT) and
            os.environ.get("PIXH_ALLOW_DISPOSABLE_SYSTEM_INSTALL")=="1","windows-uia-preflight-scope")
    ctx=source_context(TARGET)
    require(ctx["entrypoint"]==(WIN_UIA_DENIAL_ENTRYPOINT if denial else WIN_UIA_ENTRYPOINT) and ctx["publicationAuthorized"] is False
            and ctx["linuxLoopbackRequested"] is False,"windows-uia-preflight-context")
    native,installer,profile=map(Path,(native,installer,profile))
    temp=Path(os.environ["RUNNER_TEMP"]).resolve(strict=True)
    local=Path(command("pwsh","-NoProfile","-NonInteractive","-Command","[Environment]::GetFolderPath('LocalApplicationData')").decode().strip())
    require(native==local/"Pixh"/"pixh.exe" and profile==local/"com.ojbkxc.pixh"
            and native.resolve(strict=True)==native and installer.is_relative_to(temp)
            and installer.resolve(strict=True)==installer,"windows-uia-preflight-custody")
    ordinary(native,stat.S_ISREG);ordinary(installer,stat.S_ISREG)
    require(record["sourceCommit"]==ctx["sourceCommit"] and record["version"]==ctx["version"]
            and record["tag"]=="v"+ctx["version"] and record["target"]==TARGET
            and record["asset"]==installer.name==f"Pixh-{ctx['version']}-windows-x64.exe"
            and file_digest(installer)==(record["bytes"],record["sha256"])
            and file_digest(native)==expected,"windows-uia-preflight-bytes")
    views=(winreg.KEY_WOW64_32KEY,winreg.KEY_WOW64_64KEY)
    key=r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Pixh"
    windows_installed_view(native.parent,key,views,ctx["version"])
    raw=receipt_path(ctx).read_bytes()
    require(0<len(raw)<=8192,"windows-uia-preflight-build")
    build=json.loads(raw,object_pairs_hook=unique)
    require(build==build_record(ctx,build["baselineNativeSha256"],native),"windows-uia-preflight-build")
    versions={v for root,view in ((winreg.HKEY_LOCAL_MACHINE,winreg.KEY_WOW64_32KEY),
              (winreg.HKEY_CURRENT_USER,winreg.KEY_WOW64_32KEY),(winreg.HKEY_CURRENT_USER,winreg.KEY_WOW64_64KEY))
              for v in [win_read(root,r"Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}",view,"pv")] if v is not None}
    require(len(versions)==1,"windows-uia-runtime-ambiguous")
    version=next(iter(versions));require(VERSION.fullmatch(version),"windows-uia-runtime-version")
    env=safe_environment(os.environ,temp)
    require(process.poll() is None and len(launch_bounds)==2 and launch_bounds[0]<=launch_bounds[1]<=time.time_ns(),"windows-uia-preflight-process")
    creation=owned_popen_creation(process,native)
    # Existing one-second sanity window retained, never used as identity:
    # exact native FILETIME binds the retained process and script's handle.
    unix_ns=unix_time_ns(creation)
    require(launch_bounds[0]-1_000_000_000<=unix_ns<=launch_bounds[1]+1_000_000_000,
            "windows-uia-preflight-launch-time")
    if denial:
        prior,profile_owner=initial_revision(profile)
        result=run_denial_probe(process,native,str(creation),version,env,expected_body(prior[1]))
        # Denial failure after a possible modal action must never become clean
        # acceptance. Preserve the fixed stage and let owner terminate its exact Popen.
        if result["status"]!="native-modal-denial-observed":
            print("PIXH_WINDOWS_TEAM_UIA_DENIAL_BLOCKED "+json.dumps(result,separators=(",",":")),flush=True)
            raise ValueError("windows-uia-denial-unproven")
        from private_normal_launch import cleanup_identity
        require(revision(profile)==prior and cleanup_identity(profile,TARGET)==profile_owner,"windows-uia-denial-catalog-changed")
    else:
        result=run_probe(process,native,str(creation),version,env)
    require(owned_popen_creation(process,native)==creation and process.poll() is None
            and file_digest(native)==expected and file_digest(installer)==(record["bytes"],record["sha256"])
            and receipt_path(ctx).read_bytes()==raw,"windows-uia-preflight-changed")
    if denial:
        return {"schema":"pixh-windows-team-uia-denial-v1",**result,
                **{k:ctx[k] for k in ("sourceCommit","sourceTree","target","runId","runAttempt","features","overlaySha256","entrypoint")},
                "nativeSha256":expected[1],"assetSha256":record["sha256"],"buildReceiptSha256":sha(canonical(build)),
                "catalogUnchanged":True,"catalogRevision":prior[0][-1][0],"catalogEntries":prior[0][-1][1],
                "providerMetadataAbsent":True,"providerConfigured":False,
                "controlledExecutionVerified":False,"teamExecutionVerified":False,"externalNetworkIsolationVerified":False,
                "fixturePostsMeasured":False,"publicationAuthorized":False}
    return {"schema":"pixh-windows-team-uia-preflight-v1",**result,
            **{k:ctx[k] for k in ("sourceCommit","sourceTree","target","runId","runAttempt","features","overlaySha256","entrypoint")},
            "nativeSha256":expected[1],"assetSha256":record["sha256"],"buildReceiptSha256":sha(canonical(build)),
            "visibleTeamSettingsNavObserved":result["status"]=="read-only-uia-exposure-observed",
            "invokePatternAvailabilityObserved":result["status"]=="read-only-uia-exposure-observed",
            "providerConfigured":False,**{k:False for k in FALSES}}


def validate_final_preflight(observed,context,build,asset):
    from team_execution_acceptance import WIN_UIA_ENTRYPOINT
    from reset_candidate_policy import canonical,sha
    require(type(observed) is dict and observed.get("schema")=="pixh-windows-team-uia-preflight-v1"
            and context["entrypoint"]==WIN_UIA_ENTRYPOINT and context["target"]==TARGET
            and all(observed.get(k)==context[k] for k in ("sourceCommit","sourceTree","target","runId","runAttempt","features","overlaySha256","entrypoint"))
            and observed.get("nativeSha256")==build["nativeSha256"] and observed.get("assetSha256")==asset[1]
            and observed.get("buildReceiptSha256")==sha(canonical(build))
            and all(observed.get(k) is False for k in (*FALSES,"providerConfigured")),
            "windows-uia-preflight-final-binding")
    status=observed.get("status");ready=status=="read-only-uia-exposure-observed"
    require((ready and observed.get("reason")=="none" or status=="blocked" and observed.get("reason") in REASONS)
            and observed.get("visibleTeamSettingsNavObserved") is ready
            and observed.get("invokePatternAvailabilityObserved") is ready,"windows-uia-preflight-final-status")
    return observed

def validate_final_denial(observed,context,build,asset):
    from team_execution_acceptance import WIN_UIA_DENIAL_ENTRYPOINT
    from reset_candidate_policy import canonical,sha
    require(type(observed) is dict and observed.get("schema")=="pixh-windows-team-uia-denial-v1"
            and context["entrypoint"]==WIN_UIA_DENIAL_ENTRYPOINT and context["target"]==TARGET
            and all(observed.get(k)==context[k] for k in ("sourceCommit","sourceTree","target","runId","runAttempt","features","overlaySha256","entrypoint"))
            and observed.get("nativeSha256")==build["nativeSha256"] and observed.get("assetSha256")==asset[1]
            and observed.get("buildReceiptSha256")==sha(canonical(build))
            and observed.get("status")=="native-modal-denial-observed" and observed.get("phase")=="complete" and observed.get("reason")=="none"
            and all(type(observed.get(k)) is int and observed[k]>=0 for k in ("catalogRevision","catalogEntries"))
            and all(observed.get(k) is True for k in ("modalObserved","noInvoked","denialReadback","catalogUnchanged","providerMetadataAbsent"))
            and all(observed.get(k) is False for k in ("providerConfigured","controlledExecutionVerified","teamExecutionVerified",
                                                        "externalNetworkIsolationVerified","fixturePostsMeasured","publicationAuthorized")),
            "windows-uia-denial-final-binding")
    return observed
