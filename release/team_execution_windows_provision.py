"""Candidate-only vendor driver acquisition. No driver execution before OS signature verification."""
from __future__ import annotations
import hashlib
import http.client
import json
import os
from pathlib import Path
import stat
import zipfile

from team_execution_windows_preflight import (TARGET, VERSION, MAX_DRIVER, require,
    safe_environment, probe, guarded_driver)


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


def provision():
    import winreg
    from private_product_build import source_context
    from team_execution_acceptance import WIN_PREFLIGHT_ENTRYPOINT
    from private_system_install import ordinary,win_read
    from private_candidate import file_digest,assert_arch
    context=source_context(TARGET)
    require(os.name=="nt" and context["entrypoint"]==WIN_PREFLIGHT_ENTRYPOINT
            and context["publicationAuthorized"] is False,"win-team-provision-context")
    require("PIXH_WINDOWS_EDGE_DRIVER_SHA256" not in os.environ,"win-team-provision-stale-digest")
    temp=Path(os.environ["RUNNER_TEMP"]).resolve(strict=True)
    ordinary(temp,stat.S_ISDIR)
    folder=temp/"pixh-windows-webdriver-tools";folder.mkdir(exist_ok=False)
    ordinary(folder,stat.S_ISDIR);require(folder.resolve(strict=True)==folder,"win-team-provision-path")
    key=r"Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
    versions={v for root,view in ((winreg.HKEY_LOCAL_MACHINE,winreg.KEY_WOW64_32KEY),
              (winreg.HKEY_CURRENT_USER,winreg.KEY_WOW64_32KEY),(winreg.HKEY_CURRENT_USER,winreg.KEY_WOW64_64KEY))
              for v in [win_read(root,key,view,"pv")] if v is not None}
    require(len(versions)==1,"win-team-provision-runtime-ambiguous")
    version=next(iter(versions));path=vendor_path(version)
    archive=folder/"vendor.zip"
    # Microsoft official HTTPS host and exact version; no redirects, fallback,
    # proxy environment, authorization header or arbitrary download URL.
    conn=http.client.HTTPSConnection("msedgedriver.microsoft.com",443,timeout=45)
    try:
        conn.request("GET",path,headers={"Accept":"application/zip","Connection":"close"})
        with conn.getresponse() as response:
            require(response.status==200,"win-team-provision-official-download-unavailable")
            total=0
            with archive.open("xb") as out:
                while chunk:=response.read(64*1024):
                    total+=len(chunk);require(total<=MAX_DRIVER,"win-team-provision-download-limit")
                    out.write(chunk)
            require(total>0,"win-team-provision-download-empty")
    finally:conn.close()
    driver=folder/"msedgedriver.exe"
    extract_driver(archive,driver)
    ordinary(driver,stat.S_ISREG);assert_arch(driver,TARGET)
    env=safe_environment(os.environ,folder)
    auth=probe("tool",env,DriverPath=driver)
    require(auth=={"valid":True,"productVersion":version,"fileVersion":version},
            "win-team-provision-authenticode-or-version")
    size,checksum=file_digest(driver)
    require(0<size<=MAX_DRIVER,"win-team-provision-driver-size")
    # Measured same-job digest binds later execution; this is NOT a vendor
    # published independent checksum or a project signing authorization.
    doc={"schema":"pixh-windows-webview2-driver-provision-v1",
         **{k:context[k] for k in ("sourceCommit","sourceTree","runId","runAttempt","target")},
         "runtimeVersion":version,"driverVersion":version,"driverBytes":size,
         "driverSha256":checksum,"provenance":"microsoft-official-webdriver"}
    with (folder/"provision.json").open("x",encoding="utf-8") as out:
        json.dump(doc,out,separators=(",",":"))
    os.environ["PIXH_WINDOWS_EDGE_DRIVER_SHA256"]=checksum
    guarded_driver(temp,context,env)
    with Path(os.environ["GITHUB_ENV"]).open("a",encoding="utf-8") as out:
        out.write("PIXH_WINDOWS_EDGE_DRIVER_SHA256="+checksum+"\n")
    print("PIXH_WINDOWS_TEAM_DRIVER_PROVISIONED",flush=True)


if __name__=="__main__":
    try:
        provision()
    except Exception as error:
        import re
        code=str(error)
        if not isinstance(error,ValueError) or not re.fullmatch(r"win-team-[a-z0-9-]{1,74}",code):
            code="win-team-provision-unclassified"
        print("PIXH_WINDOWS_TEAM_DRIVER_PREFLIGHT_BLOCKED="+code,flush=True)
        raise SystemExit(1) from None
