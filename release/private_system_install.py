"""Explicit opt-in system install rehearsal ONLY on disposable GitHub-hosted runners.

No command-line entrypoint, upload, signature bypass, package manager dependency
installation or production profile use. Call from trusted candidate process
after exact byte, notice, feature-smoke and normal-launch checks.
"""
from repo_identity import same_repository
import os
from pathlib import Path, PurePosixPath
import plistlib
import re
import shutil
import stat
import subprocess
import tarfile
import time

from private_candidate import POLICY, assert_arch, command, file_digest, require
from private_normal_launch import verify_normal_launch
from private_notice_resources import verify_notice_readback

def fresh(path):
    require(not path.exists() and not path.is_symlink(), "install-path-already-present")

def ordinary(path, kind):
    meta=path.lstat()
    require(kind(meta.st_mode) and not getattr(meta,"st_file_attributes",0)&0x400 and
            not path.is_symlink() and path.resolve(strict=True)==path.absolute(),
            "install-path-not-ordinary")
    return meta

def guard(candidate, record, identity, platform, work, env):
    host, arch, _, _ = POLICY[platform]
    require(env.get("GITHUB_ACTIONS")=="true" and env.get("CI")=="true" and
            env.get("RUNNER_ENVIRONMENT")=="github-hosted" and
            same_repository(env.get("GITHUB_REPOSITORY")) and
            env.get("PIXH_ALLOW_DISPOSABLE_SYSTEM_INSTALL")=="1" and
            env.get("RUNNER_OS")==host and env.get("RUNNER_ARCH")==arch,
            "system-install-hosted-opt-in-required")
    require(identity["repository"]=="ojbkxc/Pixh" and identity["product"]=="Pixh" and
            identity["appIdentifier"]=="com.ojbkxc.pixh" and
            identity["publication"]=={"state":"disabled","updateEndpoint":None,
                                      "updaterPublicKey":None,"signingEnabled":False},
            "system-install-private-identity")
    temp=Path(env["RUNNER_TEMP"]).resolve(strict=True)
    ordinary(work,stat.S_ISDIR)
    require(work!=temp and work.is_relative_to(temp) and candidate.parent==work,
            "system-install-private-candidate-path")
    ordinary(candidate,stat.S_ISREG)
    source=env.get("GITHUB_SHA","")
    version=identity["version"]
    name=f"Pixh-{version}-{platform}.{identity['artifactExtensions'][platform]}"
    require(re.fullmatch("[0-9a-f]{40}",source) and
            command("git","rev-parse","HEAD").decode().strip()==source and
            not command("git","status","--porcelain","--untracked-files=no") and
            record["sourceCommit"]==source and record["version"]==version and
            record["tag"]=="v"+version and record["target"]==platform and
            record["asset"]==name and candidate.name==name and
            file_digest(candidate)==(record["bytes"],record["sha256"]),
            "system-install-candidate-binding")

def stream_members(candidate, flag, limit=8192):
    proc=subprocess.Popen(["dpkg-deb",flag,str(candidate)],stdout=subprocess.PIPE,stderr=subprocess.DEVNULL)
    try:
        with tarfile.open(fileobj=proc.stdout,mode="r|*") as archive:
            for n,item in enumerate(archive):
                require(n<limit,"deb-install-entry-limit")
                yield item
        proc.stdout.close()
        require(proc.wait()==0,"deb-install-tar-read")
    finally:
        proc.stdout.close()
        if proc.poll() is None:
            proc.kill()
            proc.wait()

def member_path(item):
    raw=item.name
    if raw in (".","./"):
        require(item.isdir(),"deb-install-root-not-directory")
        return None
    name=raw.removeprefix("./").rstrip("/")
    require(name and not raw.startswith("/") and "\\" not in raw and
            all(part not in ("",".","..") for part in name.split("/")) and
            (item.isfile() or item.isdir()) and not item.mode & 0o7000 and
            (item.isdir() or not raw.endswith("/")),
            "deb-install-unsafe-member")
    return name

def deb_paths(items, plan):
    """Allow source-generated application resources only; no arbitrary /usr payload."""
    notice_files={"usr/lib/Pixh/"+p for p in plan.files}
    exact={"usr/bin/pixh","usr/share/applications/Pixh.desktop"}|notice_files
    required=exact.copy()
    files=set()
    dirs=set()
    for item in items:
        name=member_path(item)
        if name is None:
            continue
        require(name not in files and name not in dirs,"deb-install-duplicate-member")
        if item.isdir():
            dirs.add(name)
        else:
            require((name in exact or
                     re.fullmatch(r"usr/share/icons/hicolor/[0-9]{1,4}x[0-9]{1,4}(?:@2x)?/apps/pixh\.png",name))
                    and item.size>0, "deb-install-unexpected-payload")
            files.add(name)
    ancestors={str(p) for name in files for p in PurePosixPath(name).parents if str(p)!="."}
    require(required<=files and dirs<=ancestors and not files&ancestors,"deb-install-payload-incomplete")
    return files,ancestors

def deb_controls(items):
    seen=set()
    for item in items:
        name=member_path(item)
        if name is None:
            continue
        require(name in {"control","md5sums"} and item.isfile() and name not in seen and
                0<item.size<=2*1024*1024,"deb-install-unexpected-control")
        seen.add(name)
    require(seen=={"control","md5sums"},"deb-install-control-incomplete")

def dpkg_status():
    result=subprocess.run(["dpkg-query","-W","-f=${Status}\t${Version}\t${Architecture}", "pixh"],
                          stdout=subprocess.PIPE,stderr=subprocess.PIPE)
    if result.returncode==1 and not result.stdout:
        return None
    require(result.returncode==0,"deb-install-query")
    values=result.stdout.decode().split("\t")
    require(len(values)==3,"deb-install-status")
    return tuple(values)

def require_product_proof(proof, product_runtime):
    # Product intent is passed only by the verified same-job product build
    # caller. Optional receipt fields never independently authorize a product
    # launch, and partial/false markers cannot masquerade as legacy proof.
    fields=("productStartupNoMigration","productStartupNoProviderMetadata")
    require(type(product_runtime) is bool and
            (all(proof.get(key) is True for key in fields) if product_runtime
             else all(key not in proof for key in fields)), "system-install-product-proof")


def installed_proof(native, resource_root, platform, work, identity, expected, plan, *, product_runtime=False,
                    installed_macos_preflight=None,installed_windows_uia_preflight=None,installed_windows_combined_uia=None):
    require(type(product_runtime) is bool,"system-install-product-proof")
    ordinary(native,stat.S_ISREG)
    observed_native=file_digest(native)
    require(observed_native==expected,"installed-native-byte-mismatch")
    assert_arch(native,platform)
    notices=verify_notice_readback(resource_root,plan,POLICY[platform][0].lower())
    options={"installed_macos_preflight":installed_macos_preflight} if installed_macos_preflight is not None else {}
    if installed_windows_uia_preflight is not None:options["installed_windows_uia_preflight"]=installed_windows_uia_preflight
    if installed_windows_combined_uia is not None:options["installed_windows_combined_uia"]=installed_windows_combined_uia
    proof=verify_normal_launch(native,platform,work,identity,expected,installed=True,
                               product_runtime=product_runtime,**options)
    require(proof.get("normalExitVerified") is True and proof.get("profileRemoved") is True,
            "installed-normal-launch-incomplete")
    require_product_proof(proof,product_runtime)
    if product_runtime:
        # Bind the bytes independently observed at the installed path, not
        # a digest copied from the candidate or an optional feature marker.
        after=file_digest(native)
        require(after==observed_native,"installed-native-byte-changed")
        proof={**proof,"nativeBytes":after[0],"nativeSha256":after[1]}
    return notices,proof

def install_deb(candidate, platform, work, identity, expected, plan, *, product_runtime=False, team_execution_loopback=False,
                team_linux_atspi_preflight=False,linux_lsp_acceptance=False):
    for field,value in (("Package","pixh"),("Architecture","amd64"),("Version",identity["version"])):
        require(command("dpkg-deb","-f",str(candidate),field).decode().strip()==value,
                "deb-install-metadata")
    require(dpkg_status() is None,"deb-install-existing-package")
    files,dirs=deb_paths(stream_members(candidate,"--fsys-tarfile"),plan)
    deb_controls(stream_members(candidate,"--ctrl-tarfile"))
    fresh(Path("/usr/lib/Pixh"))
    for name in files:
        fresh(Path("/")/name)
    for name in dirs:
        path=Path("/")/name
        if path.exists() or path.is_symlink():
            ordinary(path,stat.S_ISDIR)
    require(subprocess.run(["sudo","-n","true"],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL).returncode==0,
            "deb-install-runner-no-sudo")
    version=identity["version"]
    try:
        # No apt-get/fix-broken or installing dependencies; refuse a non-ready image.
        subprocess.run(["sudo","-n","dpkg","--install",str(candidate)],check=True,timeout=180)
        require(dpkg_status()==("install ok installed",version,"amd64"),"deb-install-dpkg-state")
        result=installed_proof(Path("/usr/bin/pixh"),Path("/usr/lib/Pixh"),platform,work,identity,expected,plan,
                               product_runtime=product_runtime)
        if team_execution_loopback:
            require(platform=="linux-x64" and product_runtime is True,"team-ui-install-mode")
            from team_execution_linux_launch import launch
            proof=launch(Path("/usr/bin/pixh"),candidate,expected)
            result=(result[0],{**result[1],"teamExecutionLoopback":proof})
        if linux_lsp_acceptance:
            require(platform=="linux-x64" and product_runtime is True and not team_execution_loopback and not team_linux_atspi_preflight,
                    "linux-lsp-install-mode")
            from team_execution_linux_atspi_preflight import launch_lsp
            observed=launch_lsp(Path("/usr/bin/pixh"),candidate,expected)
            result=(result[0],{**result[1],"linuxLspStatus":observed})
        if team_linux_atspi_preflight:
            require(platform=="linux-x64" and product_runtime is True and not team_execution_loopback,
                    "team-linux-atspi-preflight-install-mode")
            from team_execution_linux_atspi_preflight import launch
            observed=launch(Path("/usr/bin/pixh"),candidate,expected)
            result=(result[0],{**result[1],"linuxTeamAtspiPreflight":observed})
    finally:
        status=dpkg_status()
        if status is not None:
            # Never purge another version or a preexisting package.
            require(status[1:]==(version,"amd64"),"deb-install-unowned-cleanup-refused")
            subprocess.run(["sudo","-n","dpkg","--purge","pixh"],check=True,timeout=180)
        require(dpkg_status() is None,"deb-uninstall-dpkg-state")
        for name in files:
            fresh(Path("/")/name)
    return result

def win_read(root,key,view,name=None):
    import winreg
    try:
        with winreg.OpenKey(root,key,0,winreg.KEY_READ|view) as k:
            if name is None:
                return True
            return winreg.QueryValueEx(k,name)[0]
    except FileNotFoundError:
        return None

def windows_prep():
    import winreg
    local=Path(command("pwsh","-NoProfile","-NonInteractive","-Command",
        "[Environment]::GetFolderPath('LocalApplicationData')").decode().strip())
    ordinary(local,stat.S_ISDIR)
    destination=local/"Pixh"
    fresh(destination)
    fresh(local/"com.ojbkxc.pixh")
    key=r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Pixh"
    manufacturer=r"Software\ojbkxc\Pixh"
    views=(winreg.KEY_WOW64_32KEY,winreg.KEY_WOW64_64KEY)
    for root in (winreg.HKEY_CURRENT_USER,winreg.HKEY_LOCAL_MACHINE):
        for view in views:
            for k in (key,manufacturer):
                require(win_read(root,k,view) is None,"windows-install-existing-registry")
    # Refuse to trigger Tauri's network runtime-bootstrapper fallback.
    runtime=r"Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
    versions=[win_read(root,runtime,view,"pv") for root,view in
              ((winreg.HKEY_LOCAL_MACHINE,winreg.KEY_WOW64_32KEY),(winreg.HKEY_CURRENT_USER,winreg.KEY_WOW64_32KEY),
               (winreg.HKEY_CURRENT_USER,winreg.KEY_WOW64_64KEY))]
    require(any(isinstance(v,str) and re.fullmatch(r"[0-9]+(?:\.[0-9]+){3}",v) and
                any(int(x)>0 for x in v.split(".")) for v in versions),"windows-install-webview-runtime")
    return destination,key,manufacturer,views

def windows_installed_view(destination,key,views,version):
    import winreg
    present=[]
    for view in views:
        require(win_read(winreg.HKEY_LOCAL_MACHINE,key,view) is None,"windows-install-not-per-user")
        if win_read(winreg.HKEY_CURRENT_USER,key,view):
            def value(name): return win_read(winreg.HKEY_CURRENT_USER,key,view,name)
            require(value("InstallLocation")==f'"{destination}"' and
                    value("UninstallString")==f'"{destination/"uninstall.exe"}"' and
                    value("DisplayVersion")==version and value("DisplayName")=="Pixh" and
                    value("MainBinaryName")=="pixh.exe","windows-install-registry-binding")
            present.append(view)
    require(present,"windows-install-registry-missing")
    return present

def install_windows(candidate, platform, work, identity, expected, plan, *, product_runtime=False,
                    team_windows_preflight=False,windows_uia_record=None,windows_combined_record=None):
    import winreg
    destination,key,manufacturer,views=windows_prep()
    # Pinned Tauri NSIS default currentUser; do not override location, use
    # installers' normal silent/no-shortcuts flags; no /R or signature bypass.
    subprocess.run([str(candidate),"/S","/NS"],check=True,timeout=180)
    ordinary(destination,stat.S_ISDIR)
    native=destination/"pixh.exe"
    uninstaller=destination/"uninstall.exe"
    ordinary(uninstaller,stat.S_ISREG)
    # NSIS bootstrap/uninstaller can be x86 even for an x64 application.
    uninstaller_digest=file_digest(uninstaller)
    windows_installed_view(destination,key,views,identity["version"])
    # Only uninstall the exact fresh installation we have positively identified.
    try:
        options={}
        if windows_uia_record is not None:
            from team_execution_windows_uia_preflight import probe_existing_installed_process, DENIAL_INTENT
            def preflight(process,profile,started):
                return probe_existing_installed_process(process,native,candidate,windows_uia_record,expected,profile,platform,started,
                            denial=os.environ.get("PIXH_WINDOWS_TEAM_UIA_PREFLIGHT_INTENT")==DENIAL_INTENT)
            options["installed_windows_uia_preflight"]=preflight
        if windows_combined_record is not None:
            from windows_combined_uia_probe import probe_installed
            def combined_preflight(process,profile,started):
                return probe_installed(process,native,candidate,windows_combined_record,expected,profile,platform,started)
            options["installed_windows_combined_uia"]=combined_preflight
        result=installed_proof(native,destination,platform,work,identity,expected,plan,
                               product_runtime=product_runtime,**options)
        if team_windows_preflight:
            from team_execution_windows_preflight import run_installed_preflight, INTENT
            result[1]["windowsTeamModalPreflight"]=run_installed_preflight(native,candidate,intent=INTENT)
    finally:
        windows_installed_view(destination,key,views,identity["version"])
        ordinary(uninstaller,stat.S_ISREG)
        require(file_digest(uninstaller)==uninstaller_digest,"windows-uninstaller-changed")
        # NSIS may relaunch a temporary child and return early. Wait for
        # actual uninstall state; never kill an arbitrary global process.
        subprocess.run([str(uninstaller),"/S"],check=True,timeout=180)
        deadline=time.monotonic()+90
        while time.monotonic()<deadline:
            if not destination.exists() and all(win_read(winreg.HKEY_CURRENT_USER,key,v) is None for v in views):
                break
            time.sleep(0.25)
        fresh(destination)
        require(all(win_read(winreg.HKEY_CURRENT_USER,key,v) is None and
                    win_read(winreg.HKEY_LOCAL_MACHINE,key,v) is None for v in views),
                "windows-uninstall-registry-remains")
        # Default uninstaller may retain the exact previous install path.
        # Do not delete registry/user data as a substitute for uninstall.
        for v in views:
            previous=win_read(winreg.HKEY_CURRENT_USER,manufacturer,v,"")
            require(previous is None or previous==str(destination),"windows-uninstall-unexpected-registry")
    return result

def install_mac(extracted_native,platform,work,identity,expected,plan, *, product_runtime=False,
                mac_preflight_candidate=None):
    source=extracted_native.parent.parent.parent
    require(source.name=="Pixh.app" and source.parent==work and
            extracted_native==source/"Contents/MacOS/pixh","mac-install-extracted-app")
    ordinary(source,stat.S_ISDIR)
    applications=Path.home()/"Applications"
    made=not applications.exists()
    if made:
        fresh(applications)
        applications.mkdir(mode=0o700)
    ordinary(applications,stat.S_ISDIR)
    destination=applications/"Pixh.app"
    fresh(destination)
    command("ditto",str(source),str(destination))
    meta=ordinary(destination,stat.S_ISDIR)
    try:
        with (destination/"Contents/Info.plist").open("rb") as f: info=plistlib.load(f)
        require(info.get("CFBundleIdentifier")==identity["appIdentifier"] and
                info.get("CFBundleShortVersionString")==identity["version"] and
                info.get("CFBundleExecutable")=="pixh","mac-install-metadata")
        options={}
        if mac_preflight_candidate is not None:
            from team_execution_macos_ax_preflight import probe_existing_installed_process
            candidate,record=mac_preflight_candidate
            def preflight(process,profile,started):
                return probe_existing_installed_process(process,destination/"Contents/MacOS/pixh",
                            candidate,record,expected,profile,platform,started)
            options["installed_macos_preflight"]=preflight
        result=installed_proof(destination/"Contents/MacOS/pixh",destination/"Contents/Resources",
                               platform,work/"system-install-launch",identity,expected,plan,
                               product_runtime=product_runtime,**options)
    finally:
        current=ordinary(destination,stat.S_ISDIR)
        require((meta.st_dev,meta.st_ino)==(current.st_dev,current.st_ino),"mac-install-unowned-cleanup")
        shutil.rmtree(destination)
        fresh(destination)
        if made: applications.rmdir()
    return result

def verify_system_install(candidate,record,identity,platform,work,expected,plan,extracted_native,private_normal_proof,
                          *, product_runtime=False,team_execution_loopback=False,team_macos_ax_preflight=False,
                            team_windows_preflight=False,team_windows_uia_preflight=False,team_linux_atspi_preflight=False,
                            windows_combined_acceptance=False,linux_lsp_acceptance=False):
    from windows_combined_acceptance import requested, ENV, INTENT, REF
    import linux_lsp_acceptance as lsp
    require(type(linux_lsp_acceptance) is bool and linux_lsp_acceptance is lsp.requested(os.environ)
            and (not linux_lsp_acceptance or (platform=="linux-x64" and product_runtime is True
                 and not team_execution_loopback and not team_linux_atspi_preflight
                 and not windows_combined_acceptance and not team_macos_ax_preflight
                 and not team_windows_preflight and not team_windows_uia_preflight
                 and os.environ.get(lsp.ENV)==lsp.INTENT and os.environ.get("GITHUB_REF")==lsp.REF)),
            "linux-lsp-install-mode")

    require(type(windows_combined_acceptance) is bool and windows_combined_acceptance is requested(os.environ)
            and (not windows_combined_acceptance or (platform=="windows-x64" and product_runtime is True
                 and not any((team_windows_preflight,team_windows_uia_preflight,team_execution_loopback,team_macos_ax_preflight,team_linux_atspi_preflight))
                 and os.environ.get(ENV)==INTENT and os.environ.get("GITHUB_REF")==REF)),
            "windows-combined-install-mode")
    require(type(team_linux_atspi_preflight) is bool and (not team_linux_atspi_preflight or
            (platform=="linux-x64" and product_runtime is True and not team_execution_loopback and
             os.environ.get("PIXH_LINUX_TEAM_ATSPI_PREFLIGHT_INTENT")=="verify-installed-team-linux-atspi-readonly-v1" and
             os.environ.get("GITHUB_REF")=="refs/heads/private-team-execution/linux-atspi-readonly-preflight-v1")),
             "team-linux-atspi-preflight-install-mode")
    require(type(team_windows_uia_preflight) is bool and (not team_windows_uia_preflight or
            (platform=="windows-x64" and product_runtime is True and not team_windows_preflight and
             (os.environ.get("PIXH_WINDOWS_TEAM_UIA_PREFLIGHT_INTENT"),os.environ.get("GITHUB_REF")) in (
               ("verify-installed-team-windows-uia-readonly-v1","refs/heads/private-team-execution/windows-uia-preflight-v1"),
               ("verify-installed-team-windows-uia-denial-v1","refs/heads/private-team-execution/windows-uia-denial-v1")))),
             "team-windows-uia-preflight-install-mode")
    require(type(team_windows_preflight) is bool and (not team_windows_preflight or
            (platform=="windows-x64" and product_runtime is True and
             os.environ.get("PIXH_RUN_INSTALLED_TEAM_WINDOWS_PREFLIGHT")=="verify-windows-installed-team-modal-denial-preflight-v1" and
             os.environ.get("GITHUB_REF")=="refs/heads/private-team-execution/windows-modal-preflight-v1")),
             "team-windows-modal-preflight-install-mode")
    require(type(team_macos_ax_preflight) is bool and (not team_macos_ax_preflight or
            (platform.startswith("macos-") and product_runtime is True and
             os.environ.get("PIXH_MAC_TEAM_AX_PREFLIGHT_INTENT")=="verify-installed-team-ax-readonly-v1" and
             os.environ.get("GITHUB_REF")=="refs/heads/private-team-execution/macos-ax-preflight-v1")),
             "team-macos-ax-preflight-install-mode")
    require(type(team_execution_loopback) is bool and
            (not team_execution_loopback or (platform=="linux-x64" and product_runtime is True)),
            "team-ui-install-mode")
    candidate,work=Path(candidate),Path(work)
    guard(candidate,record,identity,platform,work,os.environ)
    if linux_lsp_acceptance:
        from private_product_build import source_context,verify_product_build,native_path
        context=source_context(platform);lsp.checked(context)
        verify_product_build(platform,native_path(platform),context["sourceCommit"],context["sourceTree"],expected)
    options={"team_execution_loopback":True} if team_execution_loopback else {}
    if team_linux_atspi_preflight: options["team_linux_atspi_preflight"]=True
    if team_macos_ax_preflight: options["team_macos_ax_preflight"]=True
    if team_windows_preflight: options["team_windows_preflight"]=True
    if team_windows_uia_preflight: options["team_windows_uia_preflight"]=True
    if windows_combined_acceptance: options["windows_combined_acceptance"]=True
    if linux_lsp_acceptance: options["linux_lsp_acceptance"]=True
    return _install_after_verified_guard(candidate,record,identity,platform,work,expected,plan,
                                         extracted_native,private_normal_proof,product_runtime=product_runtime,**options)


def _install_after_verified_guard(candidate,record,identity,platform,work,expected,plan,
                                  extracted_native,private_normal_proof, *, product_runtime=False,team_execution_loopback=False,
                                  team_macos_ax_preflight=False,team_windows_preflight=False,team_windows_uia_preflight=False,
                                  team_linux_atspi_preflight=False,windows_combined_acceptance=False,linux_lsp_acceptance=False):
    """Shared implementation; callers must first satisfy their distinct source/runner guard."""
    require(private_normal_proof.get("scope")=="private-extracted-normal-executable" and
            all(private_normal_proof.get(key) is True for key in
                ("normalBinaryExecution","normalWindowObserved","normalExitVerified","profileReopenVerified","profileRemoved")),
            "system-install-private-launch-required")
    require_product_proof(private_normal_proof,product_runtime)
    # Distinct normal-launch scratch; the prior extracted proof already used
    # work/home and other private XDG folders.
    launch_work=work/"system-install-launch"
    launch_work.mkdir(mode=0o700)
    if platform=="linux-x64":
        options={"team_execution_loopback":True} if team_execution_loopback else {}
        if team_linux_atspi_preflight: options["team_linux_atspi_preflight"]=True
        if linux_lsp_acceptance: options["linux_lsp_acceptance"]=True
        result=install_deb(candidate,platform,launch_work,identity,expected,plan,product_runtime=product_runtime,**options)
    elif platform=="windows-x64":
        options={"team_windows_preflight":True} if team_windows_preflight else {}
        if team_windows_uia_preflight:options["windows_uia_record"]=record
        if windows_combined_acceptance:options["windows_combined_record"]=record
        result=install_windows(candidate,platform,launch_work,identity,expected,plan,product_runtime=product_runtime,**options)
    else:
        # mac copy source must be the exact inspected private DMG app.
        require(extracted_native.parent.parent.parent.parent==work,"mac-install-source-root")
        options={"mac_preflight_candidate":(candidate,record)} if team_macos_ax_preflight else {}
        result=install_mac(extracted_native,platform,work,identity,expected,plan,product_runtime=product_runtime,**options)
    require(file_digest(candidate)==(record["bytes"],record["sha256"]),"install-candidate-changed")
    notices,launch=result
    require_product_proof(launch,product_runtime)
    if product_runtime:
        require(type(launch.get("nativeBytes")) is int and
                (launch.get("nativeBytes"),launch.get("nativeSha256"))==expected,
                "system-install-product-native-binding")
    return {"status":"disposable-runner-system-install-and-remove-verified",
            "scope":"user-app-copy" if platform.startswith("macos-") else "native-package-install",
            "sourceCommit":record["sourceCommit"],"target":platform,"assetSha256":record["sha256"],
            "noticeInventorySha256":notices["inventorySha256"],"normalLaunch":launch,
            "systemInstallationPerformed":True,"signatureStatus":"not-verified",
            "uninstallScope":"native-package-removed-installer-may-retain-preference" if platform=="windows-x64" else "owned-package-or-app-removed",
            "licenseComplianceVerified":False,"gatekeeperOrSmartScreenVerified":False,
            "publication":"disabled"}
