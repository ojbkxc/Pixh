"""Candidate-only vendor driver acquisition. No driver execution before OS signature verification."""
from __future__ import annotations
import http.client
import json
import os
from pathlib import Path
import stat
import socket
import ssl
import subprocess
import zipfile

from team_execution_windows_preflight import (TARGET, VERSION, MAX_DRIVER, require,
    safe_environment, probe, guarded_driver, SignatureProbeTimeout)


def vendor_path(version):
    require(type(version) is str and VERSION.fullmatch(version),"win-team-provision-version")
    return "/"+version+"/edgedriver_win64.zip"


def extract_driver(archive,driver):
    with zipfile.ZipFile(archive) as z:
        entries=z.infolist()
        require(1<=len(entries)<=64,"win-team-provision-zip-count")
        selected=[e for e in entries if e.filename=="msedgedriver.exe"]
        require(len(selected)==1,"win-team-provision-zip-entry")
        entry=selected[0]
        require(not entry.is_dir() and (entry.external_attr>>16)&0o170000 in (0,stat.S_IFREG)
                and 0<entry.file_size<=MAX_DRIVER and not entry.flag_bits&1,
                "win-team-provision-zip-size-type")
        with z.open(entry) as src,driver.open("xb") as dest:
            data=src.read(MAX_DRIVER+1)
            require(len(data)==entry.file_size and len(data)<=MAX_DRIVER,"win-team-provision-zip-bytes")
            dest.write(data)


PHASES=frozenset(("CONTEXT","PROFILE","REGISTRY","HTTPS_CONNECT","HTTPS_STATUS","HTTPS_READ",
                  "ZIP_EXTRACT","ARCHITECTURE","AUTHENTICODE","DIGEST","MANIFEST",
                  "DRIVER_REVALIDATE","ENV_FILE"))
# Only literals known to this code may be propagated as diagnostics.
FIXED_CODES=frozenset(("win-team-provision-version","win-team-provision-zip-count",
    "win-team-provision-zip-entry","win-team-provision-zip-size-type","win-team-provision-zip-bytes",
    "win-team-provision-context","win-team-provision-stale-digest","win-team-provision-path",
    "win-team-provision-runtime-ambiguous","win-team-provision-official-download-unavailable",
    "win-team-provision-official-download-redirect-refused","win-team-provision-official-download-not-found",
    "win-team-provision-official-download-forbidden","win-team-provision-download-limit",
    "win-team-provision-download-empty","win-team-provision-authenticode-or-version",
    "win-team-provision-driver-size","win-team-driver-authenticode-or-version",
    "win-team-driver-runtime-version-mismatch","win-team-driver-digest",
    "win-team-driver-provenance","win-team-driver-reported-version","win-team-driver-changed",
    "win-team-native-probe","win-team-probe-output","win-team-driver-not-provisioned"))


def failure_category(error):
    if isinstance(error,SignatureProbeTimeout):return "SIGNATURE_TIMEOUT_"+error.phase
    if isinstance(error,subprocess.TimeoutExpired):return "SUBPROCESS_TIMEOUT"
    if isinstance(error,subprocess.CalledProcessError):return "SUBPROCESS_EXIT"
    if isinstance(error,ssl.SSLCertVerificationError):return "TLS_CERTIFICATE"
    if isinstance(error,ssl.SSLError):return "TLS_OTHER"
    if isinstance(error,socket.gaierror):return "DNS"
    if isinstance(error,TimeoutError):return "IO_TIMEOUT"
    if isinstance(error,ConnectionError):return "CONNECTION"
    if isinstance(error,http.client.HTTPException):return "HTTP_PROTOCOL"
    if isinstance(error,zipfile.BadZipFile):return "ZIP_INVALID"
    if isinstance(error,PermissionError):return "PERMISSION"
    if isinstance(error,FileNotFoundError):return "FILE_ABSENT"
    if isinstance(error,FileExistsError):return "FILE_EXISTS"
    if isinstance(error,OSError):return "OS_ERROR"
    if isinstance(error,UnicodeError):return "ENCODING"
    if isinstance(error,ImportError):return "IMPORT"
    if isinstance(error,KeyError):return "MISSING_KEY"
    if isinstance(error,ValueError):return "VALUE_REFUSED"
    if isinstance(error,RuntimeError):return "RUNTIME"
    return "UNCLASSIFIED"


def failure_code(error):
    if isinstance(error,ValueError) and len(error.args)==1 and type(error.args[0]) is str:
        if error.args[0] in FIXED_CODES:return error.args[0]
    return "win-team-provision-"+failure_category(error).lower().replace("_","-")


def check_status(status):
    if status==200:return
    if 300<=status<400:raise ValueError("win-team-provision-official-download-redirect-refused")
    if status==404:raise ValueError("win-team-provision-official-download-not-found")
    if status in (401,403):raise ValueError("win-team-provision-official-download-forbidden")
    raise ValueError("win-team-provision-official-download-unavailable")


def provision(stage):
    stage("CONTEXT")
    import winreg
    from private_product_build import source_context
    from team_execution_acceptance import WIN_PREFLIGHT_ENTRYPOINT
    from private_system_install import ordinary,win_read
    from private_candidate import file_digest,assert_arch
    context=source_context(TARGET)
    require(os.name=="nt" and context["entrypoint"]==WIN_PREFLIGHT_ENTRYPOINT
            and context["publicationAuthorized"] is False,"win-team-provision-context")
    require("PIXH_WINDOWS_EDGE_DRIVER_SHA256" not in os.environ,"win-team-provision-stale-digest")
    stage("PROFILE")
    temp=Path(os.environ["RUNNER_TEMP"]).resolve(strict=True)
    ordinary(temp,stat.S_ISDIR)
    folder=temp/"pixh-windows-webdriver-tools";folder.mkdir(exist_ok=False)
    ordinary(folder,stat.S_ISDIR);require(folder.resolve(strict=True)==folder,"win-team-provision-path")
    stage("REGISTRY")
    key=r"Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
    versions={v for root,view in ((winreg.HKEY_LOCAL_MACHINE,winreg.KEY_WOW64_32KEY),
              (winreg.HKEY_CURRENT_USER,winreg.KEY_WOW64_32KEY),(winreg.HKEY_CURRENT_USER,winreg.KEY_WOW64_64KEY))
              for v in [win_read(root,key,view,"pv")] if v is not None}
    require(len(versions)==1,"win-team-provision-runtime-ambiguous")
    version=next(iter(versions));path=vendor_path(version)
    archive=folder/"vendor.zip"
    # Microsoft official HTTPS host and exact version; no redirects, fallback,
    # proxy environment, authorization header or arbitrary download URL.
    stage("HTTPS_CONNECT")
    conn=http.client.HTTPSConnection("msedgedriver.microsoft.com",443,timeout=45)
    try:
        conn.request("GET",path,headers={"Accept":"application/zip","Connection":"close"})
        stage("HTTPS_STATUS")
        with conn.getresponse() as response:
            check_status(response.status)
            stage("HTTPS_READ")
            total=0
            with archive.open("xb") as out:
                while chunk:=response.read(64*1024):
                    total+=len(chunk);require(total<=MAX_DRIVER,"win-team-provision-download-limit")
                    out.write(chunk)
            require(total>0,"win-team-provision-download-empty")
    finally:conn.close()
    driver=folder/"msedgedriver.exe"
    stage("ZIP_EXTRACT")
    extract_driver(archive,driver)
    stage("ARCHITECTURE")
    ordinary(driver,stat.S_ISREG);assert_arch(driver,TARGET)
    env=safe_environment(os.environ,folder)
    stage("AUTHENTICODE")
    auth=probe("tool",env,DriverPath=driver)
    require(auth=={"valid":True,"productVersion":version,"fileVersion":version},
            "win-team-provision-authenticode-or-version")
    stage("DIGEST")
    size,checksum=file_digest(driver)
    require(0<size<=MAX_DRIVER,"win-team-provision-driver-size")
    # Measured same-job digest binds later execution; this is NOT a vendor
    # published independent checksum or a project signing authorization.
    doc={"schema":"pixh-windows-webview2-driver-provision-v1",
         **{k:context[k] for k in ("sourceCommit","sourceTree","runId","runAttempt","target")},
         "runtimeVersion":version,"driverVersion":version,"driverBytes":size,
         "driverSha256":checksum,"provenance":"microsoft-official-webdriver"}
    stage("MANIFEST")
    with (folder/"provision.json").open("x",encoding="utf-8") as out:
        json.dump(doc,out,separators=(",",":"))
    os.environ["PIXH_WINDOWS_EDGE_DRIVER_SHA256"]=checksum
    stage("DRIVER_REVALIDATE")
    guarded_driver(temp,context,env)
    stage("ENV_FILE")
    with Path(os.environ["GITHUB_ENV"]).open("a",encoding="utf-8") as out:
        out.write("PIXH_WINDOWS_EDGE_DRIVER_SHA256="+checksum+"\n")
    print("PIXH_WINDOWS_TEAM_DRIVER_PROVISIONED",flush=True)


def main():
    phase="CONTEXT"
    def stage(name):
        nonlocal phase
        if name not in PHASES:raise RuntimeError("unexpected-phase")
        phase=name
        print("PIXH_WINDOWS_TEAM_DRIVER_PHASE="+phase,flush=True)
    try:
        provision(stage)
    except Exception as error:
        print("PIXH_WINDOWS_TEAM_DRIVER_PREFLIGHT_BLOCKED="+failure_code(error),flush=True)
        print("PIXH_WINDOWS_TEAM_DRIVER_FAILURE_PHASE="+phase+":"+failure_category(error),flush=True)
        raise SystemExit(1) from None


if __name__=="__main__":
    main()
