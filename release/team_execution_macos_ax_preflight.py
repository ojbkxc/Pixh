"""Read-only AX preflight for an already-running owned installed Mac candidate.

No CLI, no install/launch/termination, no actual AX action or provider call.
Only the existing verified system-install owner may call this while its exact
fresh-profile Popen remains live. This is feasibility, never acceptance.
"""
from __future__ import annotations

import json
import sqlite3
import os
from pathlib import Path
import plistlib
import re
import stat
import subprocess
import tempfile
import time


INTENT_PREFLIGHT = "verify-installed-team-ax-readonly-v1"
SCHEMA = "pixh-macos-team-ax-preflight-v1"
SOURCE = "release/macos_team_ax_preflight.swift"
KERNEL_HEADER = "release/macos_team_process_identity.h"
READY = {
    "schema": SCHEMA,
    "axTrusted": True,
    "exactOwnerWindow": True,
    "webAreaAndControlsExposed": True,
    "nativeConsentVerified": False,
    "controlledExecutionVerified": False,
    "externalNetworkIsolationVerified": False,
}
FAILURE_STAGES = (10, 11, 12, 13, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29,
                  31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43,
                  44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56,
                  57, 58, 59, 60)
# 21, 24, 36 and 52 remain admissible historical refusals.
# 41..43 distinguish kernel metadata, birth interval and changed identity.
# 44..56 distinguish strict owned-tree refusal conditions.
# 57..60 distinguish unsupported contradiction, count failure, nonzero
# count (including sentinel), and failed ownership revalidation.
FAILURE = re.compile(r"PIXH_MAC_TEAM_AX_PREFLIGHT_REFUSED_(" +
                     "|".join(map(str, FAILURE_STAGES)) + ")")


def require(condition, code):
    if not condition:
        raise ValueError(code)


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, "mac-team-ax-preflight-duplicate")
        result[key] = value
    return result


def parse_probe_result(result):
    """Bounded exact fixed marker. Unknown error is not positive evidence."""
    require(len(result.stdout) <= 2048 and len(result.stderr) <= 2048,
            "mac-team-ax-preflight-output")
    if result.returncode == 0:
        require(not result.stderr, "mac-team-ax-preflight-stderr")
        try:
            value = json.loads(result.stdout, object_pairs_hook=unique_object)
        except (ValueError, UnicodeDecodeError) as error:
            raise ValueError("mac-team-ax-preflight-output") from error
        require(type(value) is dict and set(value) == set(READY) and
                all(type(value[k]) is type(v) and value[k] == v for k, v in READY.items()),
                "mac-team-ax-preflight-output")
        return {**READY, "status": "read-only-ax-exposure-observed"}
    # A fixed refusal stage is useful for hosted feasibility, never a pass.
    require(not result.stdout, "mac-team-ax-preflight-unexpected-output")
    try:
        marker = result.stderr.decode("ascii").strip()
    except UnicodeDecodeError as error:
        raise ValueError("mac-team-ax-preflight-refused") from error
    match = FAILURE.fullmatch(marker)
    require(match is not None and int(match[1]) == result.returncode,
            "mac-team-ax-preflight-refused")
    return {
        "schema": SCHEMA, "status": "blocked",
        "failureStage": int(match[1]),
        "axTrusted": False if result.returncode == 20 else None,
        "exactOwnerWindow": False,
        "webAreaAndControlsExposed": False,
        "nativeConsentVerified": False,
        "controlledExecutionVerified": False,
        "externalNetworkIsolationVerified": False,
    }


def _regular(path):
    return path.is_absolute() and path.resolve(strict=True) == path and (
        not path.is_symlink() and stat.S_ISREG(path.lstat().st_mode)
    )


def launch_interval(bounds, now):
    require(type(bounds) is tuple and len(bounds) == 2 and
            all(type(value) is int and value > 0 for value in bounds) and
            type(now) is int and 0 < bounds[0] <= bounds[1] <= now and
            now - bounds[0] < 90_000_000_000,
            "mac-team-ax-preflight-launch-interval")
    return tuple(value // 1000 for value in bounds)


def _live(process, native, launch_bounds):
    require(type(process) is subprocess.Popen and process.args == [str(native)] and
            type(process.pid) is int and process.pid > 1 and process.poll() is None,
            "mac-team-ax-preflight-live-owned-process")
    return launch_interval(launch_bounds, time.time_ns())


def probe_existing_installed_process(process, native, installer, candidate_record,
                                     expected, profile, platform, launch_bounds):
    """Call only after fresh_profile() and same-byte ordinary Popen in the
    existing installed-app owner. No user input, no process discovery/launch.

    The caller separately owns closure/reap, binary+asset recheck and cleanup.
    A blocked receipt is not installed acceptance. No external network
    isolation is established by this function, including when AX is trusted.
    """
    from private_candidate import ROOT, command, file_digest
    from private_normal_launch import profile_identity, verify_product_startup_disabled
    from private_product_build import source_context, receipt_path
    from reset_candidate_policy import canonical, sha, no_secret_env
    from team_execution_acceptance import INTENT, MAC_AX_ENTRYPOINT, build_record

    env = os.environ.copy()
    no_secret_env(env)
    require(platform in ("macos-x64", "macos-arm64") and
            env.get("GITHUB_ACTIONS") == "true" and env.get("CI") == "true" and
            env.get("RUNNER_ENVIRONMENT") == "github-hosted" and
            env.get("RUNNER_OS") == "macOS" and
            env.get("RUNNER_ARCH") == ("X64" if platform == "macos-x64" else "ARM64") and
            env.get("PIXH_ALLOW_DISPOSABLE_SYSTEM_INSTALL") == "1" and
            env.get("PIXH_MAC_TEAM_AX_PREFLIGHT_INTENT") == INTENT_PREFLIGHT,
            "mac-team-ax-preflight-scope")
    context = source_context(platform)
    require(context["intent"] == INTENT and context["target"] == platform and
            context["entrypoint"] == MAC_AX_ENTRYPOINT and context["linuxLoopbackRequested"] is False and
            context["publicationAuthorized"] is False, "mac-team-ax-preflight-context")
    native, installer, profile = map(Path, (native, installer, profile))
    app = Path.home() / "Applications" / "Pixh.app"
    root = Path.home() / "Library" / "Application Support" / "com.ojbkxc.pixh"
    temp = Path(env["RUNNER_TEMP"]).resolve(strict=True)
    require(native == app / "Contents/MacOS/pixh" and profile == root and
            _regular(native) and installer.is_relative_to(temp) and _regular(installer),
            "mac-team-ax-preflight-custody")
    asset = file_digest(installer)
    require(candidate_record["sourceCommit"] == context["sourceCommit"] and
            candidate_record["version"] == context["version"] and
            candidate_record["tag"] == "v" + context["version"] and
            candidate_record["target"] == platform and
            candidate_record["asset"] == installer.name ==
            f"Pixh-{context['version']}-{platform}.dmg" and
            asset == (candidate_record["bytes"], candidate_record["sha256"]) and
            file_digest(native) == expected, "mac-team-ax-preflight-byte-binding")
    plist = app / "Contents/Info.plist"
    require(_regular(plist), "mac-team-ax-preflight-app-metadata")
    with plist.open("rb") as stream:
        info = plistlib.load(stream)
    require(info["CFBundleIdentifier"] == "com.ojbkxc.pixh" and
            info["CFBundleExecutable"] == "pixh" and
            info["CFBundleShortVersionString"] == context["version"],
            "mac-team-ax-preflight-app-metadata")
    receipt = receipt_path(context)
    raw = receipt.read_bytes()
    build = json.loads(raw)
    require(build == build_record(context, build["baselineNativeSha256"], native),
            "mac-team-ax-preflight-build")
    source, header = ROOT / SOURCE, ROOT / KERNEL_HEADER
    require(all(_regular(path) and path.read_bytes() == command("git", "show", "HEAD:" + relative)
                for path, relative in ((source, SOURCE), (header, KERNEL_HEADER))),
            "mac-team-ax-preflight-source")
    source_digest, header_digest = file_digest(source), file_digest(header)
    _live(process, native, launch_bounds)
    # Actual fresh v2 product state; no setup nor provider table yet.
    deadline = time.monotonic() + 20
    while True:
        _live(process, native, launch_bounds)
        try:
            before = profile_identity(profile)
        except ValueError as pending:
            require(pending.args == ("profile-catalog-meta",) and time.monotonic() < deadline,
                    "mac-team-ax-preflight-profile-not-ready")
            time.sleep(0.2)
            continue
        except (FileNotFoundError, sqlite3.OperationalError):
            # Only fresh profile startup may still be materializing its
            # ordinary DB. No permission, schema or ownership failure hidden.
            require(time.monotonic() < deadline, "mac-team-ax-preflight-profile-not-ready")
            time.sleep(0.2)
            continue
        verify_product_startup_disabled(profile)
        break
    with tempfile.TemporaryDirectory(prefix="pixh-team-ax-preflight-", dir=temp) as location:
        scratch = Path(location).resolve(strict=True)
        require(stat.S_IMODE(scratch.stat().st_mode) == 0o700,
                "mac-team-ax-preflight-scratch")
        tool = scratch / "probe"
        clean_env = {
            "PATH": "/usr/bin:/bin:/usr/sbin:/sbin",
            "HOME": str(Path.home()),
            "TMPDIR": str(scratch),
            "LANG": "en_US.UTF-8",
            **{k: env[k] for k in ("GITHUB_ACTIONS", "RUNNER_OS", "RUNNER_ARCH",
                                   "RUNNER_ENVIRONMENT", "PIXH_MAC_TEAM_AX_PREFLIGHT_INTENT")},
        }
        # Compile our reviewed local probe using system Swift. No access
        # grant, service, download, production modification or re-sign.
        compiled = subprocess.run(
            ["/usr/bin/swiftc", "-O", "-import-objc-header", str(header), str(source), "-o", str(tool)],
            cwd=scratch, env=clean_env, capture_output=True, check=False, timeout=75,
        )
        require(compiled.returncode == 0 and _regular(tool) and os.access(tool, os.X_OK),
                "mac-team-ax-preflight-compile")
        tool_digest = file_digest(tool)
        lower, upper = _live(process, native, launch_bounds)
        result = subprocess.run(
            [str(tool), str(process.pid), str(native), str(os.getpid()), str(lower), str(upper)],
            cwd=scratch, env=clean_env, capture_output=True, check=False, timeout=50,
        )
        observed = parse_probe_result(result)
        require(file_digest(tool) == tool_digest, "mac-team-ax-preflight-tool-changed")
    _live(process, native, launch_bounds)
    verify_product_startup_disabled(profile)
    require(profile_identity(profile) == before and file_digest(native) == expected and
            file_digest(installer) == asset and receipt.read_bytes() == raw and
            file_digest(source) == source_digest and file_digest(header) == header_digest,
            "mac-team-ax-preflight-readonly-custody")
    # Neither blocked nor ready can stand in for an installed native test.
    return {
        **observed, **{k: context[k] for k in (
            "sourceCommit", "sourceTree", "target", "runId", "runAttempt", "overlaySha256")},
        "nativeSha256": expected[1], "assetSha256": asset[1],
        "buildReceiptSha256": sha(canonical(build)), "probeSourceSha256": source_digest[1],
        "probeKernelHeaderSha256": header_digest[1],
        "probeBinarySha256": tool_digest[1], "profileStateUnchanged": True,
        "publicationAuthorized": False,
    }

def validate_final_preflight(value, context, build, asset):
    """Separate receipt, validated only after actual installed owner closure,
    reopen and cleanup. Never convertible to native execution acceptance."""
    from reset_candidate_policy import canonical, sha, matches, SHA
    from team_execution_acceptance import MAC_AX_ENTRYPOINT
    require(context["entrypoint"] == MAC_AX_ENTRYPOINT and context["target"] in
            ("macos-x64", "macos-arm64") and context["linuxLoopbackRequested"] is False,
            "mac-team-ax-preflight-final-context")
    bound = {k: context[k] for k in (
        "sourceCommit", "sourceTree", "target", "runId", "runAttempt", "overlaySha256")}
    bound.update(nativeSha256=build["nativeSha256"], assetSha256=asset[1],
                 buildReceiptSha256=sha(canonical(build)), profileStateUnchanged=True,
                 publicationAuthorized=False)
    require(type(value) is dict and all(type(value.get(k)) is type(v) and value[k] == v
            for k,v in bound.items()) and all(matches(SHA,value.get(k)) for k in
            ("probeSourceSha256","probeKernelHeaderSha256","probeBinarySha256")), "mac-team-ax-preflight-final-binding")
    if value.get("status") == "read-only-ax-exposure-observed":
        observed = {**READY, "status":"read-only-ax-exposure-observed"}
    else:
        stage = value.get("failureStage")
        require(type(stage) is int and stage in FAILURE_STAGES,
                "mac-team-ax-preflight-final-stage")
        observed = {"schema":SCHEMA,"status":"blocked","failureStage":stage,
                    "axTrusted":False if stage==20 else None,"exactOwnerWindow":False,
                    "webAreaAndControlsExposed":False,"nativeConsentVerified":False,
                    "controlledExecutionVerified":False,"externalNetworkIsolationVerified":False}
    require(set(value)==set(bound)|set(observed)|{"probeSourceSha256","probeKernelHeaderSha256","probeBinarySha256"} and
            all(type(value.get(k)) is type(v) and value[k]==v for k,v in observed.items()),
            "mac-team-ax-preflight-final-receipt")
    return value
