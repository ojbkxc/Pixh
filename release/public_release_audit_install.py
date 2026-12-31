"""Independent exact published Pixh v1.0.1 installation audit.

Only reviewed manual GitHub-hosted jobs may download or install. The audit
harness commit and the public release source commit are distinct provenance.
No rebuild, signing, upload, release/tag mutation, or original pair replay.
"""
import argparse
from contextlib import contextmanager
import errno
import json
import os
import platform as host_platform
from pathlib import Path
import re
import shutil
import sqlite3
import stat
import subprocess
import tempfile

from private_candidate import (ROOT, POLICY, assert_arch, command, file_digest,
                               inspect_deb, inspect_dmg, inspect_nsis, require)
from private_notice_resources import prepare_notice_resources, verify_notice_readback
import private_normal_launch as normal_launch
from private_normal_launch import verify_normal_launch, cleanup_identity
from private_system_install import ordinary, _install_after_verified_guard
from public_release_audit_context import (CONTEXT_ENV, TOKEN_ENV, audit_environment, read_context)

SOURCE = "3f89d5fad4ee2b003a7e363e16b02aaf2c4e933d"
TREE = "c6ca21a4cd49339c05f0c94565619aff1876ea83"
TAG_OBJECT = "f87f41083518fee60e7f47874d902b170fd69d9b"
NOTICE = "939d61e4cd2121c20dfad5fbab0bb2eeeab8ae23b64d1d8947752070f8734260"
PUBLIC_LOCK = {
    "schemaVersion": 1,
    "scope": "pinned-public-release-post-publication-audit-input-not-authorization",
    "repository": "ojbkxc/Pixh", "repositoryId": 1519224815, "releaseId": 505612377,
    "version": "1.0.1", "tag": "v1.0.1", "tagObjectSha": TAG_OBJECT,
    "sourceCommit": SOURCE, "sourceTree": TREE,
    "originalRunId": "52998920799", "originalRunAttempt": "1",
    "originalEvidenceScope": "unsigned-candidate-extraction-and-normal-launch-not-system-install",
}
# Independently pin the exact original build logs' asset and native digests.
# The original receipt did not give native size; derive it only after SHA
# match of the actual public installer payload.
ASSETS = {
    "linux-x64": (979150373, "Pixh-1.0.1-linux-x64.deb", 4744318,
        "a69bfc42558b451b57f25ec8939821c910d6bf55b5f51b1e1ba53886f2f1e034",
        "5e468311365b573a7d38c0e082e6cbea5532904123f2bbcb8a3de54e42a517aa", "164100669038"),
    "windows-x64": (979150369, "Pixh-1.0.1-windows-x64.exe", 2978339,
        "4130dfefea098457571b8c5925086a35418e6994667d4db34ecae4fb31836f0d",
        "7d522056974befd3fdd7daa6ddbe4e2f6ba1b4867f0e8607d0b1713c78e12b3b", "164100669063"),
    "macos-arm64": (979150352, "Pixh-1.0.1-macos-arm64.dmg", 4510700,
        "e73cddb802374e49545e00b1641d85f42419aafac4a7292fd3fba11ee17b7611",
        "4bbc50f86ac9479da32525a55e6fb9c7916365790a3026d7cada2e44c1fdfd96", "164100668986"),
    "macos-x64": (979150358, "Pixh-1.0.1-macos-x64.dmg", 4714963,
        "f6f8f2c635d91710b2c2fcb0c5470fb6400805619ec5cd08656d16c0f5a3ca0b",
        "1bab16757a6745a96d1fc5854fd936b1b5d71c911c20a1af52bc2c7205558815", "164100668990"),
}
SOURCE_HELPERS = {
    "release/private_candidate.py": "25ad2b400777948a7c0676ea153a91f19a3bd5ca",
    "release/private_system_install.py": "35bc15c903539df949b87947a9200169cf859ae4",
    "release/private_normal_launch.py": "88498ca4921e0c4a56271f3dd30097e9b24a7b3f",
    "release/private_notice_resources.py": "f8cf6ea4949e17f7804c1d456d7b4d6a44b73dad",
    "release/private_job_context.py": "5046c2a268c7c780b20725dc3f455915f74de192",
    "release/identity.json": "afad0a18d95b4e40010ea335090d1fd8c82cda61",
    "scripts/verify_installer_notices.py": "66a0b6956a36e7a65fdf0180976e363759ce9e97",
}
NORMAL_FLAGS = ("normalBinaryExecution", "normalWindowObserved", "normalExitVerified",
                "profileReopenVerified", "profileRemoved")
HEX64 = re.compile(r"[0-9a-f]{64}")



# Diagnostics are deliberately limited to fixed labels. Never print exception
# strings, traceback paths, command arguments, stdout/stderr or actual profile
# data. Inspect code object identity only to distinguish trusted helper phases.
_NORMAL_PHASES = {
    normal_launch.verify_normal_launch.__code__: "NORMAL",
    normal_launch.fresh_profile.__code__: "NORMAL_PROFILE_CREATE",
    normal_launch.profile_identity.__code__: "NORMAL_PROFILE_READBACK",
    normal_launch.launch_once.__code__: "NORMAL_LAUNCH_EXIT",
    normal_launch.cleanup_identity.__code__: "NORMAL_PROFILE_IDENTITY",
    normal_launch.remove_owned_profile.__code__: "NORMAL_PROFILE_CLEANUP",
}
_KNOWN_VALUE_ERRORS = frozenset({
    "public-audit-asset-changed", "profile-not-owned-directory",
    "profile-file-not-regular", "profile-db-integrity", "profile-catalog-meta",
    "known-local-appdata", "existing-profile-refused", "ambiguous-native-window",
    "normal-window-not-observed", "windows-window", "macos-window",
    "normal-exit-not-success", "profile-cleanup-identity", "profile-cleanup",
    "profile-cleanup-unavailable-error", "profile-cleanup-descendant-changed",
    "not-pixh-ci", "normal-binary-digest", "normal-product-name",
    "unexpected-smoke-environment", "installed-native-not-executable",
    "linux-window-tools", "linux-window-manager", "profile-not-reopened-exactly",
    "normal-binary-modified", "normal-launch-failed",
})


def failure_reason(error):
    if type(error) is ValueError and len(error.args) == 1 and type(error.args[0]) is str:
        if error.args[0] in _KNOWN_VALUE_ERRORS:
            return error.args[0].upper().replace("-", "_")
    if isinstance(error, subprocess.TimeoutExpired):
        return "SUBPROCESS_TIMEOUT"
    if isinstance(error, subprocess.CalledProcessError):
        return "SUBPROCESS_FAILED"
    if isinstance(error, sqlite3.Error):
        return "SQLITE_FAILED"
    if isinstance(error, OSError):
        windows = {2: "WIN_FILE_NOT_FOUND", 3: "WIN_PATH_NOT_FOUND",
                   5: "WIN_ACCESS_DENIED", 32: "WIN_SHARING_VIOLATION",
                   145: "WIN_DIR_NOT_EMPTY"}
        code = getattr(error, "winerror", None)
        if type(code) is int and code in windows:
            return windows[code]
        posix = {errno.ENOENT: "FILE_NOT_FOUND", errno.EACCES: "ACCESS_DENIED",
                 errno.EPERM: "OPERATION_NOT_PERMITTED", errno.ENOTEMPTY: "DIR_NOT_EMPTY"}
        if type(error.errno) is int and error.errno in posix:
            return posix[error.errno]
        return "OS_ERROR"
    return "UNCLASSIFIED"



def cleanup_path_category(root, callback_path, error_filename):
    # Pure lexical classification of the original callback path; never
    # probe, resolve, open, delete, display or authorize it. Categorize only
    # fixed known names/patterns; never return path strings or UUID values.
    if not all(isinstance(p, (str, Path)) for p in (root, callback_path, error_filename)):
        return "PATH_UNAVAILABLE"
    root, path, filename = Path(root), Path(callback_path), Path(error_filename)
    if not root.is_absolute() or not path.is_absolute():
        return "NOT_ABSOLUTE"
    if path != filename:
        return "FILENAME_MISMATCH"
    if path == root:
        return "ROOT"
    try:
        parts = path.relative_to(root).parts
    except ValueError:
        return "OUTSIDE_ROOT"
    if not parts or any(p in (".", "..") or ":" in p for p in parts):
        return "UNSAFE_COMPONENT"
    folded = tuple(p.casefold() for p in parts)
    if folded[:1] != ("ebwebview",):
        scope = "OTHER_ROOT_CHILD"
    elif folded[:2] != ("ebwebview", "default"):
        scope = "OTHER_WEBVIEW"
    elif len(folded) <= 2:
        scope = "DEFAULT_DIRECTORY"
    elif len(folded) == 3:
        scope = "DEFAULT_DIRECT"
    elif folded[2] == "network":
        scope = "NETWORK_DIRECT" if len(folded) == 4 else "NETWORK_NESTED"
    elif folded[2] == "cache":
        scope = "CACHE_DIRECT" if len(folded) == 4 else "CACHE_NESTED"
    else:
        scope = "OTHER_DEFAULT_CHILD"
    leaf = folded[-1]
    uuid = r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}"
    if leaf == "snapshot-new.baf":
        kind = "SNAPSHOT_NEW_BAF"
    elif re.fullmatch(uuid + r"\.tmp", leaf):
        kind = "UUID_TMP"
    elif re.fullmatch(r"sdch dictionaries" + uuid + r"\.tmp", leaf):
        kind = "SDCH_UUID_TMP"
    elif re.fullmatch(r".+" + uuid + r"\.tmp", leaf):
        kind = "OTHER_PREFIX_UUID_TMP"
    elif leaf.endswith(".tmp"):
        kind = "OTHER_TMP"
    elif leaf.endswith(".baf"):
        kind = "OTHER_BAF"
    else:
        kind = "OTHER_LEAF"
    return scope + "_" + kind


def cleanup_failure_detail(error):
    # The pinned helper already retains its exact callback and proof results
    # in the traceback. Use only its trusted code object and those captured
    # values. Do not rerun a probe: that could misstate a transient race.
    tb = error.__traceback__
    frame = None
    retry_frame = None
    while tb is not None:
        if tb.tb_frame.f_code is normal_launch._windows_cleanup_error.__code__:
            frame = tb.tb_frame
        if tb.tb_frame.f_code is normal_launch.remove_owned_profile.__code__:
            retry_frame = tb.tb_frame
        tb = tb.tb_next
    if frame is None:
        # When the callback accepted the missing leaf it raises a private
        # retry sentinel from the original OS error, not the error itself.
        # If the retry loop subsequently propagates that same error, the
        # exact pending proof is retained by remove_owned_profile instead.
        facts = retry_frame.f_locals if retry_frame is not None else {}
        missing = facts.get("missing")
        if type(missing) is tuple and len(missing) == 2 and facts.get("error") is error:
            category = cleanup_path_category(facts.get("root"), missing[0],
                                             getattr(error, "filename", None))
            return "UNLINK_ACCEPTED_RETRY_PENDING_" + category
        return "NO_CALLBACK"
    facts = frame.f_locals
    func = facts.get("func")
    op = next((label for name, label in (
        ("unlink", "UNLINK"), ("rmdir", "RMDIR"), ("scandir", "SCANDIR"),
        ("open", "OPEN"), ("lstat", "LSTAT"))
        if func is not None and func is getattr(os, name, None)), "OTHER_OPERATION")
    original = facts.get("error")
    if op != "UNLINK":
        decision = "NOT_UNLINK"
    elif not isinstance(original, FileNotFoundError) or getattr(original, "winerror", None) != 2:
        decision = "NOT_WIN_FILE_NOT_FOUND"
    elif "child" not in facts:
        decision = "PATH_DECISION_UNAVAILABLE"
    elif facts["child"] is None:
        decision = "PATH_REJECTED"
    elif "parents" not in facts:
        decision = "MISSING_PROOF_INTERRUPTED"
    elif facts["parents"] is None:
        decision = "MISSING_PROOF_REJECTED"
    else:
        # Accepted by original callback, but no successful cleanup receipt.
        # It may have exhausted the existing retry; do not assume reason.
        decision = "MISSING_PROOF_ACCEPTED"
    category = cleanup_path_category(facts.get("root"), facts.get("path"),
                                     getattr(original, "filename", None))
    return op + "_" + decision + "_" + category


@contextmanager
def audit_failure_boundary(stage):
    # Only two fixed call sites. Not a retry/suppression mechanism; original
    # error continues unchanged to the generic outer refusal.
    if stage not in ("ASSET_CHECK", "EXTRACTED_NORMAL"):
        raise ValueError("invalid-audit-diagnostic-boundary")
    try:
        yield
    except Exception as error:
        phase = stage
        if stage == "EXTRACTED_NORMAL":
            tb = error.__traceback__
            while tb is not None:
                label = _NORMAL_PHASES.get(tb.tb_frame.f_code)
                # Cleanup remains the outer semantic phase, even if its
                # inner identity recheck is the deepest trusted frame.
                if label and phase != "NORMAL_PROFILE_CLEANUP":
                    phase = label
                tb = tb.tb_next
        reason = failure_reason(error)
        print("PIXH_PUBLIC_AUDIT_FAILURE_" + phase + "_" + reason, flush=True)
        if phase == "NORMAL_PROFILE_CLEANUP" and reason == "WIN_FILE_NOT_FOUND":
            try:
                detail = cleanup_failure_detail(error)
            except Exception:
                detail = "UNAVAILABLE"
            print("PIXH_PUBLIC_AUDIT_CLEANUP_" + detail, flush=True)
        raise


def git_text(root, *args):
    return command("git", *args, cwd=root).decode("ascii", "strict").strip()


def canonical_directory(path):
    path = Path(path)
    require(path.is_absolute(), "public-audit-path-not-absolute")
    ordinary(path, stat.S_ISDIR)
    return path


def guard_sources(source_root, target, env, *, harness=ROOT):
    context = read_context(env, target)
    host, arch, _, _ = POLICY[target]
    actual_system = {"Linux": "Linux", "Windows": "Windows", "macOS": "Darwin"}[host]
    actual_arch = host_platform.machine().lower()
    require(host_platform.system() == actual_system and
            actual_arch in ({"arm64", "aarch64"} if arch == "ARM64" else {"amd64", "x86_64"}),
            "public-audit-real-host")
    # Authenticated lookup was in a separate step. Neither authorization nor
    # any signing/API credentials are passed to the public installer.
    names = {"GH_TOKEN", "GITHUB_TOKEN", "PIXH_JOB_LOOKUP_TOKEN", TOKEN_ENV,
             "ACTIONS_RUNTIME_TOKEN", "ACTIONS_ID_TOKEN_REQUEST_TOKEN",
             "APPLE_CERTIFICATE", "APPLE_CERTIFICATE_PASSWORD", "APPLE_SIGNING_IDENTITY",
             "APPLE_ID", "APPLE_PASSWORD", "APPLE_TEAM_ID", "APPLE_API_KEY",
             "APPLE_API_ISSUER", "WINDOWS_CERTIFICATE", "WINDOWS_CERTIFICATE_PASSWORD",
             "OPENAI_API_KEY", "ANTHROPIC_API_KEY"}
    require(not any(env.get(k) and (k in names or k.startswith("TAURI_SIGNING_"))
                    for k in env), "public-audit-unexpected-credential")
    workspace = canonical_directory(env["GITHUB_WORKSPACE"])
    harness, source = canonical_directory(harness), canonical_directory(source_root)
    require(harness != workspace and source != workspace and harness != source
            and harness.is_relative_to(workspace) and source.is_relative_to(workspace)
            and not harness.is_relative_to(source) and not source.is_relative_to(harness),
            "public-audit-distinct-checkouts")
    require(git_text(harness, "rev-parse", "HEAD") == context["auditCommit"]
            and git_text(harness, "rev-parse", "HEAD^{tree}") == context["auditTree"]
            and not git_text(harness, "status", "--porcelain", "--untracked-files=no"),
            "public-audit-harness-source")
    require(git_text(source, "rev-parse", "HEAD") == SOURCE
            and git_text(source, "rev-parse", "HEAD^{tree}") == TREE
            and not git_text(source, "status", "--porcelain", "--untracked-files=no"),
            "public-audit-published-source")
    for path, blob in SOURCE_HELPERS.items():
        require(git_text(source, "rev-parse", "--verify", "HEAD:" + path) == blob,
                "public-audit-published-helper-binding")
    identity_file = source / "release/identity.json"
    ordinary(identity_file, stat.S_ISREG)
    identity = json.loads(identity_file.read_text(encoding="utf-8"))
    require(identity.get("schemaVersion") == 1 and identity.get("version") == "1.0.1"
            and identity.get("product") == "Pixh" and identity.get("repository") == "ojbkxc/Pixh"
            and identity.get("appIdentifier") == "com.ojbkxc.pixh"
            and identity.get("executable") == "pixh"
            and identity.get("publication") == {"state": "disabled", "updateEndpoint": None,
                                                 "updaterPublicKey": None, "signingEnabled": False},
            "public-audit-published-identity")
    return context, identity


def guard_work(work, env, *, empty=False):
    workspace = canonical_directory(env["GITHUB_WORKSPACE"])
    temp = canonical_directory(env["RUNNER_TEMP"])
    work = canonical_directory(work)
    require(work != temp and work.is_relative_to(temp)
            and not work.is_relative_to(workspace) and not workspace.is_relative_to(work),
            "public-audit-private-work")
    if empty:
        require(not any(work.iterdir()), "public-audit-private-work-not-empty")
    return work


def guard_asset(verified, target, work):
    # Even an injected fetch result must match the independent job and
    # public asset pins before extraction or installing any executable.
    require(verified.target == target and target in ASSETS, "public-audit-asset-target")
    manifest, asset = verified.manifest, verified.asset
    require(type(manifest) is dict and all(manifest.get(k) == v for k,v in PUBLIC_LOCK.items())
            and type(manifest.get("assets")) is dict and set(manifest["assets"]) == set(ASSETS)
            and type(asset) is dict and manifest["assets"].get(target) == asset,
            "public-audit-manifest-binding")
    notices = manifest.get("notices")
    require(type(notices) is dict and notices.get("inventorySha256") == NOTICE
            and notices.get("projectLicenseVerified") is True
            and notices.get("licenseComplianceVerified") is False,
            "public-audit-pinned-notices")
    keys = ("id", "name", "bytes", "sha256", "nativeSha256", "originalJobId")
    for name, expected in ASSETS.items():
        row = manifest["assets"][name]
        require(type(row) is dict and tuple(row.get(k) for k in keys) == expected
                and type(row.get("id")) is int and type(row.get("bytes")) is int
                and isinstance(row.get("originalCandidateReceiptSha256"), str)
                and HEX64.fullmatch(row["originalCandidateReceiptSha256"]),
                "public-audit-pinned-asset")
    # The full checked-in reviewed manifest (including checksum and original
    # receipt digests) must also match before any installer execution.
    from public_release_audit_fetch import MANIFEST, _json, _manifest_shape
    pinned_manifest = _manifest_shape(_json(MANIFEST.read_bytes()))
    require(manifest == pinned_manifest, "public-audit-full-manifest-binding")
    candidate = Path(verified.path)
    require(candidate == work / asset["name"] and candidate.parent == work,
            "public-audit-asset-path")
    ordinary(candidate, stat.S_ISREG)
    require(file_digest(candidate) == (asset["bytes"], asset["sha256"]), "public-audit-asset-digest")
    # Bind the exact file object as well as its byte digest across both
    # normal launch and OS install. Fresh controlled path, no overwrite.
    meta = candidate.lstat()
    return candidate, (meta.st_dev, meta.st_ino, meta.st_size)


def check_same_asset(candidate, identity, asset):
    meta = ordinary(candidate, stat.S_ISREG)
    require((meta.st_dev, meta.st_ino, meta.st_size) == identity
            and file_digest(candidate) == (asset["bytes"], asset["sha256"]),
            "public-audit-asset-changed")


def extract_public(candidate, target, work, identity, plan, asset):
    host, _, _, bundle = POLICY[target]
    if bundle == "deb":
        native = inspect_deb(candidate, work, identity["version"], plan)
        notices = verify_notice_readback(work / "notice-readback", plan, "linux")
    elif bundle == "nsis":
        native, notices = inspect_nsis(candidate, work, plan)
    else:
        native, notices = inspect_dmg(candidate, work, identity, target, None, True, plan,
                                      published_native_sha=asset["nativeSha256"])
    assert_arch(native, target)
    expected = file_digest(native)
    require(expected[1] == asset["nativeSha256"], "public-audit-native-digest")
    require(notices.get("inventorySha256") == NOTICE
            and notices.get("projectLicenseVerified") is True
            and notices.get("licenseComplianceVerified") is False,
            "public-audit-notice-readback")
    return native, expected, notices


def record_for(asset, target):
    return {"schemaVersion": 1, "version": "1.0.1", "tag": "v1.0.1",
            "sourceCommit": SOURCE, "target": target, "asset": asset["name"],
            "bytes": asset["bytes"], "sha256": asset["sha256"]}


def exact_public_install(verified, source_root, target, work, env, normal, native, expected, plan,
                         asset_identity, *, harness=ROOT):
    # The old private candidate guard is unchanged. This public entry
    # independently repeats its hosted/source/temp/digest checks, separating
    # actual audit workflow SHA from the pinned published source SHA.
    context, identity = guard_sources(source_root, target, env, harness=harness)
    work = guard_work(work, env)
    candidate, current_identity = guard_asset(verified, target, work)
    require(current_identity == asset_identity, "public-audit-asset-identity")
    require(normal.get("scope") == "private-extracted-normal-executable"
            and all(normal.get(key) is True for key in NORMAL_FLAGS),
            "public-audit-extracted-normal-proof")
    expected_native = (work / "pixh" if target == "linux-x64" else work / "pixh.exe"
                       if target == "windows-x64" else work / "Pixh.app/Contents/MacOS/pixh")
    require(Path(native) == expected_native, "public-audit-extracted-path")
    ordinary(Path(native), stat.S_ISREG)
    assert_arch(Path(native), target)
    require(plan.inventory_sha256 == NOTICE and expected == file_digest(native)
            and expected[1] == verified.asset["nativeSha256"], "public-audit-extracted-binding")
    installed = _install_after_verified_guard(candidate,record_for(verified.asset,target),identity,
                target,work,expected,plan,native,normal)
    require(installed.get("status") == "disposable-runner-system-install-and-remove-verified"
            and installed.get("sourceCommit") == SOURCE and installed.get("target") == target
            and installed.get("assetSha256") == verified.asset["sha256"]
            and installed.get("noticeInventorySha256") == NOTICE
            and installed.get("systemInstallationPerformed") is True
            and installed.get("signatureStatus") == "not-verified"
            and installed.get("licenseComplianceVerified") is False
            and installed.get("gatekeeperOrSmartScreenVerified") is False
            and installed.get("publication") == "disabled"
            and installed.get("normalLaunch", {}).get("scope") == "system-installed-normal-executable"
            and all(installed["normalLaunch"].get(k) is True for k in NORMAL_FLAGS),
            "public-audit-installed-proof")
    check_same_asset(candidate, asset_identity, verified.asset)
    return context, installed


def audit(source_root, target):
    env = os.environ.copy()
    context, identity = guard_sources(source_root, target, env)
    print("PIXH_PUBLIC_AUDIT_STAGE_1", flush=True)
    temp = canonical_directory(env["RUNNER_TEMP"])
    work = Path(tempfile.mkdtemp(prefix="pixh-public-v101-audit-", dir=temp)).resolve(strict=True)
    guard_work(work, env, empty=True)
    work_identity = cleanup_identity(work, target)
    # Import only after the actual hosted runner/source/intent guard passed.
    from public_release_audit_fetch import fetch_public_v101, recheck_public_v101
    verified = fetch_public_v101(target, work)
    candidate, asset_identity = guard_asset(verified, target, work)
    print("PIXH_PUBLIC_AUDIT_STAGE_2", flush=True)
    plan = prepare_notice_resources(Path(source_root), work / "notice-stage", POLICY[target][0].lower())
    require(plan.inventory_sha256 == NOTICE, "public-audit-source-notice-inventory")
    print("PIXH_PUBLIC_AUDIT_STAGE_3", flush=True)
    native, expected, notices = extract_public(candidate, target, work, identity, plan, verified.asset)
    print("PIXH_PUBLIC_AUDIT_STAGE_4", flush=True)
    with audit_failure_boundary("ASSET_CHECK"):
        check_same_asset(candidate, asset_identity, verified.asset)
    print("PIXH_PUBLIC_AUDIT_STAGE_41", flush=True)
    with audit_failure_boundary("EXTRACTED_NORMAL"):
        normal = verify_normal_launch(native, target, work, identity, expected)
    print("PIXH_PUBLIC_AUDIT_STAGE_5", flush=True)
    post_context, installed = exact_public_install(verified, source_root, target, work, env,
                 normal, native, expected, plan, asset_identity)
    require(post_context == context, "public-audit-job-context-changed")
    print("PIXH_PUBLIC_AUDIT_STAGE_6", flush=True)
    # Verify the public tag/release/all locked asset metadata again after
    # system uninstall. This never downloads a different installer.
    recheck_public_v101(verified)
    check_same_asset(candidate, asset_identity, verified.asset)
    print("PIXH_PUBLIC_AUDIT_STAGE_7", flush=True)
    final_context, _ = guard_sources(source_root, target, env)
    require(final_context == context and cleanup_identity(work, target) == work_identity,
            "public-audit-final-custody")
    shutil.rmtree(work)
    require(not work.exists() and not work.is_symlink(), "public-audit-work-cleanup")
    print("PIXH_PUBLIC_AUDIT_STAGE_8", flush=True)
    print(json.dumps({
        "status": "public-v1.0.1-exact-byte-install-remove-verified",
        "scope": "post-publication-independent-disposable-runner-audit",
        "published": {"repository": PUBLIC_LOCK["repository"], "releaseId": PUBLIC_LOCK["releaseId"],
            "tag": PUBLIC_LOCK["tag"], "tagObjectSha": TAG_OBJECT,
            "sourceCommit": SOURCE, "sourceTree": TREE, "originalRunId": PUBLIC_LOCK["originalRunId"],
            "originalRunAttempt": PUBLIC_LOCK["originalRunAttempt"],
            "originalJobId": verified.asset["originalJobId"],
            "originalCandidateReceiptSha256": verified.asset["originalCandidateReceiptSha256"],
            "assetId": verified.asset["id"], "asset": verified.asset["name"],
            "bytes": verified.asset["bytes"], "sha256": verified.asset["sha256"]},
        "audit": context, "native": {"sha256": expected[1], "bytes": expected[0]},
        "noticeResources": notices, "extractedNormalLaunch": normal, "installed": installed,
        "publicMetadataRechecked": True, "samePublicAssetVerified": True, "workRemoved": True,
        "signatureStatus": "not-verified", "licenseComplianceVerified": False,
        "gatekeeperOrSmartScreenVerified": False, "stagingAuthorized": False,
        "publication": "disabled",
    }, separators=(",", ":")))


def main(argv=None):
    p = argparse.ArgumentParser()
    p.add_argument("--source-root", required=True)
    p.add_argument("--platform", required=True, choices=POLICY)
    args = p.parse_args(argv)
    try:
        audit(Path(args.source_root), args.platform)
    except Exception:
        # Do not print arbitrary downloaded metadata, paths or subprocess
        # stderr. Detailed proofs are emitted only on full verified success.
        raise SystemExit("public-v101-exact-byte-install-audit-refused") from None


if __name__ == "__main__":
    main()
