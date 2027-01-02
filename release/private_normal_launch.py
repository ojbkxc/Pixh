"""Normal candidate executable launch on a disposable native CI runner.

No feature/smoke mode, injected JavaScript, test IPC, signing bypass or install
into a user's production directories. Linux and Windows use the exact extracted
native member; macOS copies the whole readonly DMG app into private scratch.
"""
from repo_identity import same_repository
import errno
import os
from contextlib import closing
from pathlib import Path
import re
import shutil
import sqlite3
import stat
import subprocess
import time

from private_candidate import require, command, file_digest

WINDOWS_CLOSE = r"""
param([int]$ExpectedPid, [string]$ExpectedTitle)
$ErrorActionPreference='Stop'
$deadline=[DateTime]::UtcNow.AddSeconds(25)
do {
    $p=Get-Process -Id $ExpectedPid -ErrorAction Stop
    $p.Refresh()
    if ($p.MainWindowHandle -ne 0 -and $p.MainWindowTitle -ceq $ExpectedTitle) {
        if (-not $p.CloseMainWindow()) { throw 'normal close refused' }
        Write-Output 'native-window-close-requested'
        exit 0
    }
    Start-Sleep -Milliseconds 200
} while ([DateTime]::UtcNow -lt $deadline)
throw 'normal window not observed'
"""
MAC_CLOSE = r"""
import AppKit
import CoreGraphics
import Foundation

guard CommandLine.arguments.count == 3, let pid = Int32(CommandLine.arguments[1]) else { exit(2) }
let expectedTitle = CommandLine.arguments[2]
let deadline = Date().addingTimeInterval(25)
repeat {
    let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
    let seen = windows.contains { w in
        guard (w[kCGWindowOwnerPID as String] as? NSNumber)?.int32Value == pid,
              (w[kCGWindowLayer as String] as? NSNumber)?.intValue == 0,
              let bounds = w[kCGWindowBounds as String] as? [String: Any],
              ((bounds["Width"] as? NSNumber)?.doubleValue ?? 0) >= 320,
              ((bounds["Height"] as? NSNumber)?.doubleValue ?? 0) >= 480
        else { return false }
        // macOS may redact titles without Screen Recording permission. In
        // that case prove exact owner PID and visible native window bounds.
        return (w[kCGWindowName as String] as? String).map { $0 == expectedTitle } ?? true
    }
    if seen, let app = NSRunningApplication(processIdentifier: pid), app.terminate() {
        print("native-window-close-requested")
        exit(0)
    }
    Thread.sleep(forTimeInterval: 0.2)
} while Date() < deadline
exit(3)
"""

def fresh_profile(platform, work, identifier, env):
    if platform == "windows-x64":
        local = command("pwsh", "-NoProfile", "-NonInteractive", "-Command",
                        "[Environment]::GetFolderPath('LocalApplicationData')").decode().strip()
        require(local and Path(local).is_absolute(), "known-local-appdata")
        root = Path(local) / identifier
    elif platform.startswith("macos-"):
        root = Path.home() / "Library" / "Application Support" / identifier
    else:
        # Native XDG data origin in an isolated Linux profile, not an app flag.
        for name in ("HOME", "XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "XDG_RUNTIME_DIR"):
            path = work / name.lower()
            path.mkdir(mode=0o700)
            env[name] = str(path)
        root = Path(env["XDG_DATA_HOME"]) / identifier
    require(not root.exists() and not root.is_symlink(), "existing-profile-refused")
    return root

def profile_identity(root):
    root_meta = root.lstat()
    require(stat.S_ISDIR(root_meta.st_mode) and not getattr(root_meta,"st_file_attributes",0) & 0x400, "profile-not-owned-directory")
    profile = root / "profile-v1"
    profile_meta = profile.lstat()
    require(stat.S_ISDIR(profile_meta.st_mode) and not getattr(profile_meta,"st_file_attributes",0) & 0x400, "profile-not-owned-directory")
    lock = profile / "host.lock"
    db = profile / "catalog-v2.sqlite3"
    for path in (lock,db):
        meta=path.lstat()
        require(stat.S_ISREG(meta.st_mode) and not getattr(meta,"st_file_attributes",0) & 0x400, "profile-file-not-regular")
    with closing(sqlite3.connect(db.as_uri()+"?mode=ro", uri=True)) as conn:
        require(conn.execute("PRAGMA integrity_check").fetchall() == [("ok",)], "profile-db-integrity")
        # Do not read or display actual customer data. This profile was absent
        # before launch and no user actions were sent to the application.
        row=conn.execute("SELECT revision,entries FROM catalog_meta WHERE singleton=1").fetchone()
        require(row is not None and len(row)==2, "profile-catalog-meta")
    return (root_meta.st_dev,root_meta.st_ino,lock.stat().st_dev,lock.stat().st_ino,row)

def linux_close(pid, expected_title):
    deadline=time.monotonic()+25
    while time.monotonic()<deadline:
        try:
            raw=command("xdotool","search","--onlyvisible","--pid",str(pid)).decode().splitlines()
            ids=[]
            for window in raw:
                if window.isdigit() and command("xdotool","getwindowpid",window).decode().strip()==str(pid) and command("xdotool","getwindowname",window).decode().rstrip("\r\n")==expected_title:
                    ids.append(window)
            if len(ids)==1:
                # wmctrl uses the window manager's close request, not XDestroyWindow.
                command("wmctrl","-ic",hex(int(ids[0])))
                return
            require(len(ids)<=1,"ambiguous-native-window")
        except subprocess.CalledProcessError:
            pass
        time.sleep(0.2)
    raise ValueError("normal-window-not-observed")

def launch_once(native, platform, work, env, expected_title, *, before_close=None, windows_uia=False):
    require(type(windows_uia) is bool and (not windows_uia or (platform=="windows-x64" and before_close is not None)),
            "normal-windows-uia-scope")
    require(before_close is None or platform.startswith("macos-") or windows_uia,"normal-macos-preflight-scope")
    launch_started=time.time_ns() if before_close is not None else None
    proc=subprocess.Popen([str(native)],cwd=work,env=env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    observation=None
    browser=None
    try:
        if before_close is not None:
            launch_returned=time.time_ns()
            observation=before_close(proc,(launch_started,launch_returned))
            require(proc.poll() is None,"normal-macos-preflight-process-exit")
        if platform=="windows-x64":
            from windows_webview_process_wait import capture_owned_browser
            browser=capture_owned_browser(proc,native,work)
            script=work/"close-window.ps1"
            script.write_text(WINDOWS_CLOSE,encoding="utf-8")
            result=subprocess.run(["pwsh","-NoProfile","-NonInteractive","-File",str(script),str(proc.pid),expected_title],check=True,stdout=subprocess.PIPE,stderr=subprocess.PIPE,timeout=45)
            require(result.stdout.strip()==b"native-window-close-requested","windows-window")
        elif platform.startswith("macos-"):
            script=work/"close-window.swift"
            script.write_text(MAC_CLOSE,encoding="utf-8")
            result=subprocess.run(["swift",str(script),str(proc.pid),expected_title],check=True,stdout=subprocess.PIPE,stderr=subprocess.PIPE,timeout=75)
            require(result.stdout.strip()==b"native-window-close-requested","macos-window")
        else:
            linux_close(proc.pid,expected_title)
        require(proc.wait(timeout=20)==0,"normal-exit-not-success")
        if browser is not None:
            browser.wait_natural_exit()
        return observation
    finally:
        # Failure path only: reap the exact child, never kill by global name.
        try:
            if proc.poll() is None:
                proc.kill()
                proc.wait(timeout=10)
        finally:
            if browser is not None:
                browser.close()

def cleanup_identity(root, platform):
    meta=root.lstat()
    require(stat.S_ISDIR(meta.st_mode) and not root.is_symlink() and
            not getattr(meta,"st_file_attributes",0)&0x400,"profile-cleanup-identity")
    identity=(meta.st_dev,meta.st_ino)
    if platform=="windows-x64":
        # Python 3.12 exposes Windows creation time as birthtime; older
        # supported Python reports it as ctime. Neither changes as files are
        # removed from this directory. Reject aliases/redirected parents.
        require(root.resolve(strict=True)==root.absolute(),"profile-cleanup-identity")
        identity+=(getattr(meta,"st_birthtime_ns",meta.st_ctime_ns),)
    return identity

class _RetryMissingOwnedDescendant(Exception):
    """Only raised by rmtree's actual unlink error callback."""
    def __init__(self, path, error, parents):
        self.path=path
        self.error=error
        self.parents=parents
        super().__init__("profile-cleanup-owned-descendant-vanished")


def _canonical_descendant(root, path, filename):
    # Callback path and OS error filename must denote the same absolute
    # ordinary child. No relative/parent traversal, ADS or alternate spelling.
    if not isinstance(path,(str,Path)) or not isinstance(filename,(str,Path)):
        return None
    child=Path(path)
    if not child.is_absolute() or child!=Path(filename) or child==root:
        return None
    try:
        relative=child.relative_to(root)
    except ValueError:
        return None
    parts=relative.parts
    if any(p in (".","..") or ":" in p for p in parts):
        return None
    folded=tuple(p.casefold() for p in parts)
    # WebView2 publishes transient UUID-named files in the Default profile
    # itself and its Network/Cache directories. Treat that naming+containment
    # class coherently instead of chasing individual subdirectory paths.
    # Never include other profile/data-store descendants or arbitrary .tmp
    # basenames. The exact observed replacement snapshot is the only exception.
    cache_scope=(len(folded)>=3 and folded[:2]==("ebwebview","default")
                 and (len(folded)==3 or folded[2] in ("network","cache")))
    uuid_temp=(cache_scope and re.fullmatch(
        r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\.tmp",
        folded[-1]) is not None)
    # Network's SDCH dictionary cache uses this exact prefixed UUID
    # temporary filename (observed during Windows WebView2 shutdown).
    # Do not permit prefixed files in Cache, other profiles or nested paths.
    sdch_temp=(len(folded)==4 and folded[:3]==("ebwebview","default","network")
               and re.fullmatch(
                   r"sdch dictionaries[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\.tmp",
                   folded[-1]) is not None)
    # WebView2 atomically replaces Default/Preferences through two exact
    # observed prefixed UUID temporary basenames (including Preferences.bak
    # plus UUID during installed Windows shutdown). The durable Preferences
    # and Preferences.bak files, other prefixes and all other directories
    # remain refused; only the existing absent-leaf identity checks can retry.
    preferences_temp=(len(folded)==3 and folded[:2]==("ebwebview","default")
                      and re.fullmatch(
                          r"preferences(?:\.bak)?[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\.tmp",
                          folded[-1]) is not None)
    # The installed Windows 4e2 candidate's shutdown also observed the exact
    # Secure Preferences.bak + canonical UUID replacement temp. Only that
    # direct Default leaf class is admitted, never the durable Secure
    # Preferences file, another prefix, non-backup name or nested directory.
    secure_preferences_backup_temp=(len(folded)==3 and folded[:2]==("ebwebview","default")
                                    and re.fullmatch(
                                        r"secure preferences\.bak[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\.tmp",
                                        folded[-1]) is not None)
    # Hosted WebView2 shutdown also observed a vanished Default profile
    # bookmark surface ordering through this exact prefixed UUID temporary
    # basename (WinError 2). Same narrow replacement-temp class as the
    # Preferences temp above: no other prefix, directory or suffix is admitted.
    bookmark_ordering_temp=(len(folded)==3 and folded[:2]==("ebwebview","default")
                            and re.fullmatch(
                                r"bookmarkmergedsurfaceordering[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\.tmp",
                                folded[-1]) is not None)
    # Hosted WebView2 shutdown also observed a vanished Local State UUID
    # replacement temp directly beneath EBWebView (WinError 2). Do not admit
    # the durable Local State file, other directories, or arbitrary prefixes.
    local_state_temp=(len(folded)==2 and folded[0]=="ebwebview"
                      and re.fullmatch(
                          r"local state[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\.tmp",
                          folded[-1]) is not None)
    # Hosted WebView2 shutdown also observed the EBWebView lockfile vanishing
    # during profile removal (WinError 2). It is a fixed leaf directly beneath
    # EBWebView; no other durable WebView2 file or directory is admitted.
    lockfile=(folded==("ebwebview","lockfile"))
    snapshot=(folded==("ebwebview","default","cache","no_vary_search","snapshot-new.baf"))
    return child if (uuid_temp or sdch_temp or preferences_temp or secure_preferences_backup_temp
                     or bookmark_ordering_temp or local_state_temp or lockfile or snapshot) else None


def _existing_cleanup_parents(root, child, observed):
    # Preserve exact identities, not just existence. A replaced ordinary
    # directory is no more trusted than a redirected/reparse parent.
    require(cleanup_identity(root,"windows-x64")==observed,"profile-cleanup-identity")
    identities=[]
    for parent in child.parents:
        if parent==root:
            return tuple(identities)
        try:
            identity=cleanup_identity(parent,"windows-x64")
            if not identity[0] or not identity[1] or cleanup_identity(parent,"windows-x64")!=identity:
                return None
            identities.append(identity)
        except (OSError,ValueError):
            return None
    return None


def _missing_owned_leaf(root, child, observed, expected_parents=None):
    parents=_existing_cleanup_parents(root,child,observed)
    if parents is None or (expected_parents is not None and parents!=expected_parents):
        return None
    try:
        child.lstat()
        return None  # A present file, link or replacement cannot be retried.
    except FileNotFoundError as probe:
        if (probe.errno!=errno.ENOENT
                or (os.name=="nt" and getattr(probe,"winerror",None)!=2)
                or getattr(probe,"winerror",2)!=2):
            return None
    except OSError:
        return None
    if _existing_cleanup_parents(root,child,observed)!=parents:
        return None
    return parents


def _observed_cleanup_directory(root, child, observed):
    # Capture the exact nominated directory before rmtree begins. A directory
    # created or replaced during traversal is not owned by this authority.
    try:
        parents=_existing_cleanup_parents(root,child,observed)
        identity=cleanup_identity(child,"windows-x64")
        if (parents is not None and identity[0] and identity[1]
                and _existing_cleanup_parents(root,child,observed)==parents
                and cleanup_identity(child,"windows-x64")==identity):
            return child,identity,parents
    except (OSError,ValueError):
        pass
    return None


def _same_no_vary_search(root, observed, owned):
    child,identity,parents=owned
    try:
        return (_existing_cleanup_parents(root,child,observed)==parents
                and cleanup_identity(child,"windows-x64")==identity
                and _existing_cleanup_parents(root,child,observed)==parents)
    except (OSError,ValueError):
        return False


def _no_vary_search_transients(root, child, observed, owned, *, require_unknown_identity=False):
    # Inspect only immediate names/metadata, never file contents. Observe
    # ordinary entries while they vanish naturally; an unknown name grants
    # no unlink authority. Nonregular, redirected and persistent unknown
    # entries fail closed. There is no recursive retry here.
    entries={}
    with os.scandir(child) as scan:
        for index,entry in enumerate(scan):
            require(index<64,"profile-cleanup-cache-content")
            path=Path(entry.path)
            # A vanished enumerated leaf may no longer have metadata, but
            # its direct name/path still must be exact. Do not accept ADS,
            # aliases, path traversal, or an entry under a different parent.
            require(path.is_absolute() and path.parent==child
                    and isinstance(entry.name,str) and path.name==entry.name
                    and entry.name not in ("",".","..")
                    and not entry.name.endswith((".", " "))
                    and not any(ord(c)<32 or c in (":","/","\\") for c in entry.name),
                    "profile-cleanup-cache-content-path")
            known=_canonical_descendant(root,path,path)==path
            # Default may also contain durable browser-profile files. An
            # unknown ordinary leaf can be observed, but never removed here.
            # Require a real stable identity in Default before waiting on an
            # unknown class; an enumerated name alone grants no authority.
            try:
                # Windows DirEntry.stat can omit stable file identity fields;
                # use the actual path's no-follow stat instead.
                meta=path.lstat()
            except FileNotFoundError as probe:
                if require_unknown_identity and not known:
                    # Cannot infer ordinary identity from a vanished name;
                    # suppress the path-bearing OS exception context.
                    raise ValueError("profile-cleanup-default-unknown-identity-unavailable") from None
                if (probe.errno!=errno.ENOENT
                        or (os.name=="nt" and getattr(probe,"winerror",None)!=2)
                        or getattr(probe,"winerror",2)!=2
                        or probe.filename is None or Path(probe.filename)!=path):
                    raise
                # An exact direct entry disappeared naturally before stat.
                # Even a previously unrecognized basename is NOT permission
                # to unlink it. Prove current absence again, with the exact
                # observed directory and ancestors unchanged, before omitting
                # it from the inventory. The only removal is atomic rmdir.
                expected_parents=(owned[1],)+owned[2]
                require(_same_no_vary_search(root,observed,owned)
                        and _missing_owned_leaf(root,path,observed,expected_parents) is not None
                        and _same_no_vary_search(root,observed,owned),
                        "profile-cleanup-cache-content-absence-unproven")
                continue
            except OSError:
                if require_unknown_identity and not known:
                    raise ValueError("profile-cleanup-default-unknown-identity-unavailable") from None
                raise
            require(stat.S_ISREG(meta.st_mode) and not getattr(meta,"st_file_attributes",0)&0x400
                    and meta.st_dev and meta.st_ino and meta.st_nlink==1,
                    ("profile-cleanup-cache-content" if known
                     else "profile-cleanup-cache-content-unknown-nonregular"))
            name=entry.name.casefold()
            require(name not in entries,"profile-cleanup-cache-content")
            # Unknown ordinary names are only observed, never unlinked.
            # The immutable identity and classification must match every
            # later scan until the entry disappears.
            birth=getattr(meta,"st_birthtime_ns",meta.st_ctime_ns)
            if require_unknown_identity and not known:
                require(birth > 0,"profile-cleanup-default-unknown-identity-unavailable")
            entries[name]=(meta.st_dev,meta.st_ino,birth,known)
    return entries


def _retry_no_vary_search_rmdir(root, observed, owned, deadline, error, *, require_unknown_identity=False):
    child,_,parents=owned
    prior=None
    observed_unknown=False
    def exhausted():
        if prior and any(not identity[3] for identity in prior.values()):
            raise ValueError("profile-cleanup-cache-content-unknown-present") from error
        raise error
    while True:
        if time.monotonic()>=deadline:
            exhausted()
        require(_same_no_vary_search(root,observed,owned),"profile-cleanup-cache-directory-changed")
        current=_no_vary_search_transients(root,child,observed,owned,require_unknown_identity=require_unknown_identity)
        require(_same_no_vary_search(root,observed,owned),"profile-cleanup-cache-directory-changed")
        # The observed transient inventory may only shrink. A new name,
        # replaced file at the same name or reappearing file is not ignored.
        require(prior is None or all(prior.get(name)==identity for name,identity in current.items()),
                "profile-cleanup-cache-content-changed")
        prior=current
        if require_unknown_identity and not observed_unknown and any(not identity[3] for identity in current.values()):
            # Fixed class only: never print an observed basename, path, file
            # identity value or content from the browser profile.
            observed_unknown=True
            print("profile-cleanup-default-unknown-ordinary-observed",flush=True)
        if time.monotonic()>=deadline:
            exhausted()
        if not current:
            # rmdir is the atomic emptiness check. If another file appeared,
            # it cannot be accidentally deleted by a recursive retry.
            try:
                os.rmdir(child)
            except OSError as retry:
                if (getattr(retry,"winerror",None)!=145
                        or retry.filename is None or Path(retry.filename)!=child):
                    raise ValueError("profile-cleanup-cache-rmdir-refused") from retry
            else:
                require(_missing_owned_leaf(root,child,observed,parents) is not None,
                        "profile-cleanup-cache-directory-reappeared")
                if time.monotonic()>=deadline:
                    raise error
                if observed_unknown:
                    print("profile-cleanup-default-unknown-ordinary-disappeared",flush=True)
                return
        remaining=deadline-time.monotonic()
        if remaining<=0:
            exhausted()
        time.sleep(min(0.2,remaining))


def _windows_cleanup_error(root, observed, func, path, exc_info, owned_cache=None, deadline=None, owned_default=None):
    error=exc_info[1]
    # Python 3.12 rmtree reports enumeration/unlink/rmdir separately.
    # Accept only a real vanished leaf at unlink, never a missing root/parent/scan.
    # Only the exact pre-observed No_Vary_Search and Default directories may
    # receive their own atomic rmdir retry, never recursive removal of contents.
    if func is os.unlink and isinstance(error,FileNotFoundError) and getattr(error,"winerror",None)==2:
        child=_canonical_descendant(root,path,error.filename)
        if child is not None:
            parents=_missing_owned_leaf(root,child,observed)
            if parents is not None:
                raise _RetryMissingOwnedDescendant(child,error,parents) from error
    owned=None
    if (func is os.rmdir and isinstance(error,OSError) and getattr(error,"winerror",None)==145
            and deadline is not None and isinstance(path,(str,Path))
            and isinstance(error.filename,(str,Path))):
        for candidate in (owned_cache,owned_default):
            if candidate is not None and Path(path)==candidate[0] and Path(error.filename)==candidate[0]:
                owned=candidate
                break
    if owned is not None:
        # A sharing violation inside this narrow directory retry must not
        # escape into the outer whole-tree sharing-violation retry.
        try:
            _retry_no_vary_search_rmdir(root,observed,owned,deadline,error,require_unknown_identity=owned is owned_default)
        except PermissionError as retry:
            raise ValueError("profile-cleanup-cache-rmdir-refused") from retry
        return True
    if error is None:
        raise ValueError("profile-cleanup-unavailable-error")
    raise error


def remove_owned_profile(root, platform, observed):
    root=Path(root)
    deadline=time.monotonic()+5 if platform=="windows-x64" else None
    missing=None
    owned_cache=owned_default=None
    if platform=="windows-x64":
        default=root/"EBWebView"/"Default"
        owned_cache=_observed_cleanup_directory(root,default/"Cache"/"No_Vary_Search",observed)
        owned_default=_observed_cleanup_directory(root,default,observed)
    narrow_removed=False

    def windows_onerror(func,path,info):
        nonlocal narrow_removed
        if _windows_cleanup_error(root,observed,func,path,info,owned_cache,deadline,owned_default):
            narrow_removed=True

    while True:
        require(cleanup_identity(root,platform)==observed,"profile-cleanup-identity")
        if missing is not None:
            # A leaf that reappeared, acquired a redirected parent, or lost
            # an ancestor during the wait must not be silently removed.
            child,parents=missing
            require(_missing_owned_leaf(root,child,observed,parents) is not None,
                    "profile-cleanup-descendant-changed")
            missing=None
        try:
            if platform=="windows-x64":
                shutil.rmtree(root,onerror=windows_onerror)
            else:
                shutil.rmtree(root)
            break
        except (PermissionError,_RetryMissingOwnedDescendant) as caught:
            # The normal process has exited and both launches were verified.
            # A fresh WebView2 child may hold a temporary cache handle or
            # remove a file already enumerated by Python 3.12's rmtree.
            # Never ignore errors; retry only the exact sharing violation or
            # positively verified vanished descendant unlink in this root.
            if isinstance(caught,_RetryMissingOwnedDescendant):
                if platform!="windows-x64":
                    raise
                missing=(caught.path,caught.parents)
                error=caught.error
            else:
                if platform!="windows-x64" or getattr(caught,"winerror",None)!=32:
                    raise
                error=caught
            # Once the narrow atomic rmdir has removed an observed directory,
            # no later whole-tree retry has authority to remove a replacement.
            # An absence/identity check cannot bind a subsequent recursive walk.
            if narrow_removed:
                raise ValueError("profile-cleanup-cache-rewalk-refused") from error
            remaining=deadline-time.monotonic()
            if remaining<=0:
                raise error
            time.sleep(min(0.2,remaining))
            if time.monotonic()>=deadline:
                raise error
    require(not root.exists() and not root.is_symlink(),"profile-cleanup")


def verify_product_startup_disabled(root):
    # Fresh ordinary startup must not create provider metadata or migrate the
    # journal before user opt-in. This checks durable side effects, not an
    # inferred in-memory runtime flag or proof of external model execution.
    profile = root / "profile-v1"
    for suffix in ("", "-wal", "-shm", "-journal"):
        path = profile / ("provider-profiles-v1.sqlite3" + suffix)
        try:
            path.lstat()
        except FileNotFoundError:
            pass
        else:
            raise ValueError("product-startup-provider-metadata")
    db = profile / "catalog-v2.sqlite3"
    with closing(sqlite3.connect(db.as_uri()+"?mode=ro", uri=True)) as conn:
        require(conn.execute("PRAGMA application_id").fetchone() == (0x50495848,)
                and conn.execute("PRAGMA user_version").fetchone() == (2,),
                "product-startup-catalog-migrated")


def verify_normal_launch(native, platform, work, identity, expected_digest, *, installed=False,
                         product_runtime=False, installed_macos_preflight=None, installed_windows_uia_preflight=None,
                         installed_windows_combined_uia=None):
    require(installed_windows_combined_uia is None or (installed is True and product_runtime is True
            and platform=="windows-x64" and installed_windows_uia_preflight is None and installed_macos_preflight is None),
            "normal-windows-combined-uia-scope")
    require(installed_windows_uia_preflight is None or (installed is True and product_runtime is True and
            platform=="windows-x64" and installed_macos_preflight is None),"normal-windows-uia-scope")
    require(installed_macos_preflight is None or (installed is True and product_runtime is True and
            platform.startswith("macos-")),"normal-macos-preflight-scope")
    require(same_repository(os.environ.get("GITHUB_REPOSITORY")) and os.environ.get("CI")=="true","not-pixh-ci")
    require(file_digest(native)==expected_digest,"normal-binary-digest")
    expected_title=identity.get("product")
    require(expected_title=="Pixh","normal-product-name")
    env=os.environ.copy()
    # No development or smoke permissions are passed to this binary.
    require(not any(k.startswith("PIXH_NATIVE_SMOKE") for k in env),"unexpected-smoke-environment")
    root=fresh_profile(platform,work,identity["appIdentifier"],env)
    if installed_macos_preflight is not None:
        # Do not pass workflow credentials or test/driver settings to the
        # installed app, even in this read-only startup observation.
        env={k:v for k,v in env.items() if k in ("PATH","HOME","USER","LOGNAME","TMPDIR",
                "LANG","LC_ALL","LC_CTYPE","__CF_USER_TEXT_ENCODING")}
    if installed_windows_uia_preflight is not None or installed_windows_combined_uia is not None:
        from team_execution_windows_preflight import safe_environment
        env=safe_environment(env,work)
    if platform=="linux-x64" and not installed: native.chmod(0o700)
    if installed: require(os.access(native,os.X_OK),"installed-native-not-executable")
    wm=None
    observed_root=None
    clean=False
    try:
        if platform=="linux-x64":
            require(env.get("DISPLAY") and shutil.which("openbox") and shutil.which("wmctrl") and shutil.which("xdotool"),"linux-window-tools")
            wm=subprocess.Popen(["openbox"],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
            # Allow WM initialization; the actual window checks still gate success.
            time.sleep(1)
            require(wm.poll() is None,"linux-window-manager")
        if installed_windows_uia_preflight is not None:
            preflight=launch_once(native,platform,work,env,expected_title,windows_uia=True,
                before_close=lambda process,started: installed_windows_uia_preflight(process,root,started))
            from team_execution_windows_uia_preflight import DENIAL_INTENT
            denial=os.environ.get("PIXH_WINDOWS_TEAM_UIA_PREFLIGHT_INTENT")==DENIAL_INTENT
            if denial:
                require(type(preflight) is dict and preflight.get("schema")=="pixh-windows-team-uia-denial-v1" and
                        preflight.get("status")=="native-modal-denial-observed" and
                        all(preflight.get(k) is True for k in ("modalObserved","noInvoked","denialReadback","catalogUnchanged","providerMetadataAbsent")) and
                        all(preflight.get(k) is False for k in ("providerConfigured","controlledExecutionVerified","teamExecutionVerified",
                            "externalNetworkIsolationVerified","fixturePostsMeasured","publicationAuthorized")),
                        "normal-windows-uia-denial-receipt")
            else:
                require(type(preflight) is dict and preflight.get("schema")=="pixh-windows-team-uia-preflight-v1" and
                        preflight.get("status") in ("blocked","read-only-uia-exposure-observed") and
                        all(preflight.get(k) is False for k in ("nativeConsentVerified","nativeModalObserved","controlledExecutionVerified",
                             "teamExecutionVerified","externalNetworkIsolationVerified","publicationAuthorized","inputActionPerformed")),
                        "normal-windows-uia-receipt")
        elif installed_windows_combined_uia is not None:
            preflight=launch_once(native,platform,work,env,expected_title,windows_uia=True,
                before_close=lambda process,started: installed_windows_combined_uia(process,root,started))
            require(type(preflight) is dict and preflight.get("schema")=="pixh-windows-combined-uia-navigation-v1"
                    and preflight.get("status")=="combined-navigation-observed"
                    and all(preflight.get(k) is True for k in ("nativeCatalogUnchanged","ownedAreaAbsent"))
                    and all(preflight.get(k) is False for k in ("nativeConsentObserved","providerConfigured",
                        "providerRequestsMeasured","controlledExecutionVerified","projectGrantVerified","waveExecutionVerified",
                        "publicationAuthorized")),"normal-windows-combined-uia-receipt")
        elif installed_macos_preflight is None:
            launch_once(native,platform,work,env,expected_title)
            preflight=None
        else:
            preflight=launch_once(native,platform,work,env,expected_title,
                before_close=lambda process,started: installed_macos_preflight(process,root,started))
            require(type(preflight) is dict and preflight.get("schema")=="pixh-macos-team-ax-preflight-v1" and
                    preflight.get("status") in ("blocked","read-only-ax-exposure-observed") and
                    all(preflight.get(k) is False for k in ("nativeConsentVerified","controlledExecutionVerified",
                        "externalNetworkIsolationVerified","publicationAuthorized")),"normal-macos-preflight-receipt")
        first=profile_identity(root)
        if installed_windows_uia_preflight is not None and denial:
            require(first[-1]==(preflight["catalogRevision"],preflight["catalogEntries"]),"normal-windows-uia-denial-closed-catalog")
        if product_runtime:
            verify_product_startup_disabled(root)
        observed_root=cleanup_identity(root,platform)
        require(observed_root[:2]==first[:2],"profile-cleanup-identity")
        launch_once(native,platform,work,env,expected_title)
        require(profile_identity(root)==first,"profile-not-reopened-exactly")
        if product_runtime:
            verify_product_startup_disabled(root)
        require(file_digest(native)==expected_digest,"normal-binary-modified")
        clean=True
    finally:
        if wm is not None and wm.poll() is None:
            wm.terminate()
            wm.wait(timeout=10)
        # Do not delete an unexpected or previously unobserved directory.
        # On a failed run retain only the disposable runner's isolated profile;
        # the job cannot pass and the runner is destroyed.
        if clean and observed_root is not None:
            remove_owned_profile(root,platform,observed_root)
    require(clean,"normal-launch-failed")
    proof = {"normalBinaryExecution":True,"normalWindowObserved":True,"normalExitVerified":True,
             "profileReopenVerified":True,"profileRemoved":True,"systemInstallationPerformed":False,
             "scope":"system-installed-normal-executable" if installed else "private-extracted-normal-executable"}
    if product_runtime:
        proof.update(productStartupNoMigration=True, productStartupNoProviderMetadata=True)
    if installed_macos_preflight is not None:
        proof["macTeamAxPreflight"]=preflight
    if installed_windows_uia_preflight is not None:
        proof["windowsTeamUiaDenial" if denial else "windowsTeamUiaPreflight"]=preflight
    if installed_windows_combined_uia is not None:
        proof["windowsCombinedUiaNavigation"]=preflight
    return proof
