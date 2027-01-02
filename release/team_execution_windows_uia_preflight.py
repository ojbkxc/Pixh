"""Direct installed application read-only UIA exposure. No WebDriver or input action."""
from __future__ import annotations
import json
import os
from pathlib import Path
import stat
import subprocess

from team_execution_windows_preflight import TARGET,VERSION,Lease,probe,safe_environment,unique,require

INTENT="verify-installed-team-windows-uia-readonly-v1"
SCRIPT=Path(__file__).with_name("team_execution_windows_uia_probe.ps1")
REASONS=frozenset(("process","window","uia-root","tree","control","control-owner","control-pattern",
                   "changed","uia-unavailable","probe-timeout","probe-invalid","profile-not-ready"))
FALSES=("nativeConsentVerified","nativeModalObserved","controlledExecutionVerified","teamExecutionVerified",
        "externalNetworkIsolationVerified","publicationAuthorized","inputActionPerformed")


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


def probe_existing_installed_process(process,native,installer,record,expected,profile,platform,launch_bounds):
    from private_candidate import command,file_digest
    from private_normal_launch import profile_identity,verify_product_startup_disabled
    from private_product_build import source_context,receipt_path
    from private_system_install import ordinary,win_read,windows_installed_view
    from reset_candidate_policy import canonical,sha,no_secret_env
    from team_execution_acceptance import WIN_UIA_ENTRYPOINT,build_record
    import winreg,time
    no_secret_env(os.environ)
    require(os.name=="nt" and platform==TARGET and
            os.environ.get("PIXH_WINDOWS_TEAM_UIA_PREFLIGHT_INTENT")==INTENT and
            os.environ.get("PIXH_ALLOW_DISPOSABLE_SYSTEM_INSTALL")=="1","windows-uia-preflight-scope")
    ctx=source_context(TARGET)
    require(ctx["entrypoint"]==WIN_UIA_ENTRYPOINT and ctx["publicationAuthorized"] is False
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
    lease=Lease(process.pid,native)
    try:
        stamp=probe("stamp",env,RootPid=process.pid)
        require(stamp.get("pid")==process.pid and Path(stamp.get("image","")).resolve(strict=True)==native
                and type(stamp.get("creation")) is str and stamp["creation"].isascii() and stamp["creation"].isdecimal(),
                "windows-uia-preflight-stamp")
        creation=stamp["creation"]
        # CIM UTC ticks from Windows epoch; verify same exact Popen interval,
        # allowing 1s for platform creation-time granularity only.
        unix_ns=(int(creation)-621355968000000000)*100
        require(launch_bounds[0]-1_000_000_000<=unix_ns<=launch_bounds[1]+1_000_000_000,"windows-uia-preflight-launch-time")
        result=run_probe(process,native,creation,version,env)
        lease.verify();require(process.poll() is None,"windows-uia-preflight-process-exit")
        again=probe("stamp",env,RootPid=process.pid)
        require(again==stamp and file_digest(native)==expected and
                file_digest(installer)==(record["bytes"],record["sha256"])
                and receipt_path(ctx).read_bytes()==raw,"windows-uia-preflight-changed")
    finally:lease.close()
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
