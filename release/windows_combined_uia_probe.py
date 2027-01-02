"""Private combined installed Windows navigation receipt; no release authority.

Caller must independently authenticate dedicated combined build context and
artifact/receipt bytes, exact runner/ref/owner, and disposable installer owned
Popen, as described in the admission design. This module never chooses a
feature, invokes a model, provisions an area, or grants permissions.
"""
from __future__ import annotations
import json
from pathlib import Path
import subprocess

from team_execution_windows_preflight import TARGET, VERSION, unique, require
from team_execution_windows_uia_preflight import owned_popen_creation, initial_revision

INTENT = "verify-installed-combined-windows-navigation-v1"
FEATURES = "native-workspace-windows,tauri/custom-protocol"
OVERLAY = "apps/desktop/src-tauri/tauri.workspace-windows-overlay.json"
SCRIPT = Path(__file__).with_name("windows_combined_uia_probe.ps1")
EXPECTED = {
    "status": "combined-navigation-observed", "reason": "none", "phase": "complete",
    "settingsInvoked": True, "securityFilterInvoked": True,
    "expectedNavigation": ["models", "discovery", "chat", "team"],
    "unexpectedNavigationAbsent": True,
}
PHASES = frozenset(("startup", "settings", "security", "readback"))
REASONS = frozenset(("process", "window", "uia-root", "tree", "control",
                     "control-owner", "control-pattern", "changed", "action",
                     "readback", "uia-unavailable", "probe-invalid", "probe-timeout",
                     "main-window-missing", "main-window-disabled", "main-window-ambiguous",
                     "additional-owned-window", "main-window-unstable", "main-window-changed"))


def blocked(reason="probe-invalid", phase="startup"):
    return {"status": "blocked", "reason": reason, "phase": phase}


def checked_extra_windows(value):
    if type(value) is not dict:
        return False
    if set(value)=={"status"}:
        return value["status"] in ("unavailable","over-bound")
    if set(value)!={"status","items"} or value["status"]!="observed" or type(value["items"]) is not list or not 1<=len(value["items"])<=4:
        return False
    bool_fields=("enabled","foreground","toolWindow","noActivate","appWindow","popup","sameProcess")
    return all(type(item) is dict and set(item)=={"class","owner",*bool_fields}
               and item["class"] in ("native-dialog","chromium-widget","chromium-render-host","webview2-class","unknown")
               and item["owner"] in ("main","none","other")
               and all(type(item[k]) is bool for k in bool_fields)
               and item["sameProcess"] is True for item in value["items"])


def parse_observation(raw, returncode):
    if returncode != 0 or type(raw) is not bytes or not 0 < len(raw) <= 1024:
        return blocked()
    try:
        value = json.loads(raw, object_pairs_hook=unique)
    except (ValueError, UnicodeError):
        return blocked()
    if value == EXPECTED and all(value.get(key) is True for key in (
            "settingsInvoked", "securityFilterInvoked", "unexpectedNavigationAbsent")):
        return value
    if (type(value) is dict and set(value) in ({"status", "reason", "phase"},{"status","reason","phase","extraWindows"})
            and value["status"] == "blocked" and type(value["reason"]) is str
            and value["reason"] in REASONS and type(value["phase"]) is str
            and value["phase"] in PHASES
            and ("extraWindows" not in value or (value["reason"]=="additional-owned-window" and checked_extra_windows(value["extraWindows"])))):
        return value
    return blocked()


def run_probe(process, native, creation, runtime_version, env):
    """Only call from separately authenticated, exact installer owner callback."""
    require(VERSION.fullmatch(runtime_version) and type(creation) is int and creation > 0,
            "combined-uia-probe-scope")
    powershell = Path(env["SYSTEMROOT"]) / "System32/WindowsPowerShell/v1.0/powershell.exe"
    try:
        result = subprocess.run(
            [str(powershell), "-NoProfile", "-NonInteractive", "-STA", "-File", str(SCRIPT),
             "-ProductPid", str(process.pid), "-Creation", str(creation),
             "-NativePath", str(native), "-RuntimeVersion", runtime_version],
            env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=65)
    except subprocess.TimeoutExpired:
        return blocked("probe-timeout")
    return parse_observation(result.stdout, result.returncode)


def area_absent(profile):
    try:
        (profile / "projects").lstat()
    except FileNotFoundError:
        return True
    return False


def observe_owned_process(process, native, profile, runtime_version, env):
    """Private narrow substep, not an authenticated build/installer entrypoint.

    A separately reviewed owner callback must bind exact candidate/installer,
    launch time, repository and run before calling, recheck immutable digests
    afterward, and await verified normal close/reopen/profile removal.
    """
    require(area_absent(profile),
            "combined-uia-profile-area-not-fresh")
    prior, owner = initial_revision(profile)
    creation = owned_popen_creation(process, native)
    observed = run_probe(process, native, creation, runtime_version, env)
    from private_normal_launch import cleanup_identity
    from team_execution_windows_preflight import revision
    require(owned_popen_creation(process, native) == creation and process.poll() is None
            and revision(profile) == prior and cleanup_identity(profile, TARGET) == owner
            and area_absent(profile),
            "combined-uia-profile-changed")
    if observed != EXPECTED:
        print("PIXH_WINDOWS_COMBINED_UIA_BLOCKED "+json.dumps(observed,separators=(",",":")),flush=True)
    require(observed == EXPECTED, "combined-uia-navigation-unproven")
    return {**observed, "nativeCatalogUnchanged": True, "ownedAreaAbsent": True,
            "nativeConsentObserved": False, "providerConfigured": False,
            "providerRequestsMeasured": False, "controlledExecutionVerified": False,
            "projectGrantVerified": False, "waveExecutionVerified": False,
            "publicationAuthorized": False}


def probe_installed(process,native,installer,record,expected,profile,platform,launch_bounds):
    """Called only inside the same exact candidate's installed normal-launch owner."""
    import os, stat, time, winreg
    from private_candidate import command, file_digest
    from private_product_build import source_context, receipt_path
    from private_system_install import ordinary, win_read, windows_installed_view
    from reset_candidate_policy import canonical, sha, no_secret_env
    from windows_combined_acceptance import checked, build_record, ENV, REF, INTENT
    from team_execution_windows_preflight import safe_environment
    from team_execution_windows_uia_preflight import unix_time_ns
    no_secret_env(os.environ)
    require(os.name=="nt" and platform==TARGET and os.environ.get(ENV)==INTENT
            and os.environ.get("GITHUB_REF")==REF and os.environ.get("PIXH_ALLOW_DISPOSABLE_SYSTEM_INSTALL")=="1",
            "combined-uia-installed-scope")
    ctx=source_context(TARGET);checked(ctx)
    native,installer,profile=map(Path,(native,installer,profile))
    temp=Path(os.environ["RUNNER_TEMP"]).resolve(strict=True)
    local=Path(command("pwsh","-NoProfile","-NonInteractive","-Command","[Environment]::GetFolderPath('LocalApplicationData')").decode().strip())
    require(native==local/"Pixh"/"pixh.exe" and profile==local/"com.ojbkxc.pixh"
            and native.resolve(strict=True)==native and installer.is_relative_to(temp)
            and installer.resolve(strict=True)==installer,"combined-uia-installed-custody")
    ordinary(native,stat.S_ISREG);ordinary(installer,stat.S_ISREG)
    require(record["sourceCommit"]==ctx["sourceCommit"] and record["version"]==ctx["version"]
            and record["tag"]=="v"+ctx["version"] and record["target"]==TARGET
            and record["asset"]==installer.name==f"Pixh-{ctx['version']}-windows-x64.exe"
            and file_digest(installer)==(record["bytes"],record["sha256"])
            and file_digest(native)==expected,"combined-uia-installed-bytes")
    views=(winreg.KEY_WOW64_32KEY,winreg.KEY_WOW64_64KEY)
    windows_installed_view(native.parent,r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Pixh",views,ctx["version"])
    raw=receipt_path(ctx).read_bytes()
    require(0<len(raw)<=8192,"combined-uia-installed-build")
    build=json.loads(raw,object_pairs_hook=unique)
    require(build==build_record(ctx,build["baselineNativeSha256"],expected),"combined-uia-installed-build")
    key=r"Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
    versions={v for root,view in ((winreg.HKEY_LOCAL_MACHINE,winreg.KEY_WOW64_32KEY),
                (winreg.HKEY_CURRENT_USER,winreg.KEY_WOW64_32KEY),(winreg.HKEY_CURRENT_USER,winreg.KEY_WOW64_64KEY))
              for v in [win_read(root,key,view,"pv")] if v is not None}
    require(len(versions)==1,"combined-uia-runtime-ambiguous")
    version=next(iter(versions));require(VERSION.fullmatch(version),"combined-uia-runtime-version")
    require(len(launch_bounds)==2 and launch_bounds[0]<=launch_bounds[1]<=time.time_ns(),
            "combined-uia-launch-time")
    creation=owned_popen_creation(process,native)
    require(launch_bounds[0]-1_000_000_000<=unix_time_ns(creation)<=launch_bounds[1]+1_000_000_000,
            "combined-uia-launch-time")
    observed=observe_owned_process(process,native,profile,version,safe_environment(os.environ,temp))
    require(source_context(TARGET)==ctx and receipt_path(ctx).read_bytes()==raw
            and owned_popen_creation(process,native)==creation and process.poll() is None
            and file_digest(native)==expected and file_digest(installer)==(record["bytes"],record["sha256"]),
            "combined-uia-installed-changed")
    return {"schema":"pixh-windows-combined-uia-navigation-v1",**observed,
            **{k:ctx[k] for k in ("sourceCommit","sourceTree","target","runId","runAttempt","features","overlaySha256","entrypoint")},
            "nativeSha256":expected[1],"assetSha256":record["sha256"],"buildReceiptSha256":sha(canonical(build))}


def verify_final(context,build,candidate,installed,asset,expected_notice):
    """No exportable pair. Called only after real uninstall and normal reopen."""
    from reset_candidate_policy import canonical,sha,matches,SHA
    from windows_combined_acceptance import checked,build_record
    checked(context)
    launch=installed["normalLaunch"];observed=launch["windowsCombinedUiaNavigation"]
    require(type(asset) is dict and set(asset)=={"schemaVersion","version","tag","sourceCommit","target","asset","bytes","sha256"}
            and type(asset["schemaVersion"]) is int and asset["schemaVersion"]==1
            and asset["sourceCommit"]==context["sourceCommit"] and asset["version"]==context["version"]
            and asset["target"]==context["target"] and asset["tag"]=="v"+context["version"]
            and asset["asset"]==f"Pixh-{context['version']}-windows-x64.exe"
            and type(asset["bytes"]) is int and 0<asset["bytes"]<=128*1024*1024
            and matches(SHA,asset["sha256"]) and matches(SHA,expected_notice),"combined-uia-final-asset")
    require(build==build_record(context,build["baselineNativeSha256"],(build["nativeBytes"],build["nativeSha256"]))
            and candidate["nativeProductBuild"]==build and launch["nativeProductBuild"]==build
            and candidate["candidate"]==asset and candidate["sourceTree"]==context["sourceTree"]
            and candidate["runId"]==context["runId"] and candidate["runAttempt"]==context["runAttempt"]
            and candidate["status"]=="verified-unsigned-candidate-byte-inspection"
            and candidate["actualSystemInstallation"] is False
            and candidate["signatureStatus"]==installed["signatureStatus"]=="not-verified"
            and candidate["publication"]==installed["publication"]=="disabled"
            and installed["licenseComplianceVerified"] is False and installed["gatekeeperOrSmartScreenVerified"] is False
            and installed["scope"]=="native-package-install"
            and installed["uninstallScope"]=="native-package-removed-installer-may-retain-preference"
            and type(launch["nativeBytes"]) is int and launch["nativeBytes"]==build["nativeBytes"]
            and candidate["nativeSha256"]==launch["nativeSha256"]==build["nativeSha256"]
            and candidate["noticeResources"]["inventorySha256"]==installed["noticeInventorySha256"]==expected_notice
            and installed["status"]=="disposable-runner-system-install-and-remove-verified"
            and installed["systemInstallationPerformed"] is True
            and installed["sourceCommit"]==context["sourceCommit"] and installed["target"]==context["target"]
            and installed["assetSha256"]==asset["sha256"],"combined-uia-final-install")
    require(all(launch.get(k) is True and candidate.get(k) is True for k in
              ("normalBinaryExecution","normalWindowObserved","normalExitVerified","profileReopenVerified",
               "profileRemoved","productStartupNoMigration","productStartupNoProviderMetadata")),
            "combined-uia-final-launch")
    require(type(observed) is dict and set(observed)==set(EXPECTED)|{"schema","sourceCommit","sourceTree","target",
            "runId","runAttempt","features","overlaySha256","entrypoint","nativeSha256","assetSha256","buildReceiptSha256",
            "nativeCatalogUnchanged","ownedAreaAbsent","nativeConsentObserved","providerConfigured","providerRequestsMeasured",
            "controlledExecutionVerified","projectGrantVerified","waveExecutionVerified","publicationAuthorized"}
            and observed.get("schema")=="pixh-windows-combined-uia-navigation-v1"
            and all(observed.get(k)==context[k] for k in ("sourceCommit","sourceTree","target","runId","runAttempt","features","overlaySha256","entrypoint"))
            and observed["nativeSha256"]==build["nativeSha256"] and observed["assetSha256"]==asset["sha256"]
            and observed["buildReceiptSha256"]==sha(canonical(build))
            and parse_observation(json.dumps({k:observed.get(k) for k in EXPECTED}).encode(),0)==EXPECTED
            and all(observed.get(k) is True for k in ("nativeCatalogUnchanged","ownedAreaAbsent"))
            and all(observed.get(k) is False for k in ("nativeConsentObserved","providerConfigured","providerRequestsMeasured",
                 "controlledExecutionVerified","projectGrantVerified","waveExecutionVerified","publicationAuthorized")),
            "combined-uia-final-observation")
    return observed
