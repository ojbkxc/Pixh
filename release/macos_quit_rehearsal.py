"""Private own-process Mac menu action rehearsal, never a release gate."""
from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import platform
import re
import stat
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
BRANCH = "refs/heads/release-candidate/core-parity-20270102-0051"
OVERLAY = "apps/desktop/src-tauri/tauri.macos-quit-rehearsal-overlay.json"
BINARY = "target/debug/pixh-macos-quit-rehearsal"
EXPECTED = {
    "schema": "pixh-macos-own-menu-quit-rehearsal-v1",
    "nativeMenuActionVerified": True,
    "actualMenuEventVerified": True,
    "normalRunReturnVerified": True,
    "nativeProfileReopenVerified": True,
    "ownedProfileRemoved": True,
    "physicalCmdQVerified": False,
    "ordinaryPackagedMenuVerified": False,
    "webContentProcessTerminationObserved": False,
    "externalModelRequestTested": False,
    "publicationAuthorized": False,
}
MARKERS = [f"PIXH_MAC_QUIT_REHEARSAL_STAGE_{n}".encode() for n in (1, 2, 3, 31, 32, 33, 4, 5, 6)]
SHA = re.compile(r"[0-9a-f]{40}")


def require(value, reason):
    if not value:
        raise ValueError(reason)


def unique(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, "receipt-duplicate")
        result[key] = value
    return result


def decode_result(result):
    require(result.returncode == 0, "child-exit")
    require(len(result.stdout) < 4096 and len(result.stderr) < 4096, "child-output")
    require(result.stderr.splitlines() == MARKERS, "stage-sequence")
    require(len(result.stdout.splitlines()) == 1, "receipt-lines")
    value = json.loads(result.stdout, object_pairs_hook=unique)
    require(type(value) is dict and value.keys() == EXPECTED.keys()
            and all(type(value[key]) is type(expected) and value[key] == expected
                    for key, expected in EXPECTED.items()), "receipt-shape")
    return value


def scope(env, system, machine):
    required = {
        "GITHUB_ACTIONS": "true", "CI": "true",
        "GITHUB_REPOSITORY": "ojbkxc/Pixh", "RUNNER_OS": "macOS",
        "RUNNER_ENVIRONMENT": "github-hosted", "GITHUB_REF": BRANCH,
        "GITHUB_EVENT_NAME": "push",
    }
    require(system == "Darwin" and all(env.get(k) == v for k, v in required.items()), "scope")
    native = {"x86_64": ("X64", "macos-x64"), "arm64": ("ARM64", "macos-arm64")}.get(machine)
    require(native is not None and env.get("RUNNER_ARCH") == native[0], "arch")
    require(SHA.fullmatch(env.get("GITHUB_SHA", "")) is not None
            and re.fullmatch(r"[1-9][0-9]*", env.get("GITHUB_RUN_ID", "")) is not None
            and re.fullmatch(r"[1-9][0-9]*", env.get("GITHUB_RUN_ATTEMPT", "")) is not None, "source")
    return native[1]


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT)


def file_digest(path):
    require(path.is_absolute() and path.resolve(strict=True) == path and
            not path.is_symlink() and stat.S_ISREG(path.lstat().st_mode), "owned-file")
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def main():
    env = os.environ.copy()
    target = scope(env, platform.system(), platform.machine())
    require(git("rev-parse", "HEAD").decode().strip() == env["GITHUB_SHA"], "commit")
    tree = git("rev-parse", "HEAD^{tree}").decode().strip()
    require(SHA.fullmatch(tree) is not None, "tree")
    require(subprocess.run(["git", "diff", "--quiet", "HEAD", "--"], cwd=ROOT).returncode == 0,
            "tracked-dirty")
    overlay = ROOT / OVERLAY
    overlay_digest = file_digest(overlay)
    require(overlay.read_bytes() == git("show", "HEAD:" + OVERLAY), "overlay")
    binary = ROOT / BINARY
    digest = file_digest(binary)
    require(os.access(binary, os.X_OK), "native-executable")
    arch = subprocess.check_output(["/usr/bin/lipo", "-archs", str(binary)], cwd=ROOT).decode().strip()
    require(arch == platform.machine(), "native-arch")
    parent = Path(env["RUNNER_TEMP"]).resolve(strict=True)
    require(parent.is_dir(), "runner-temp")
    # Deliberately restrict inherited variables. This private process uses
    # its own scratch profile and has no invoke handler, model or credentials.
    with tempfile.TemporaryDirectory(prefix="pixh-mac-quit-", dir=parent) as where:
        scratch = Path(where).resolve(strict=True)
        home = scratch / "home"
        home.mkdir(mode=0o700)
        child_env = {key: env[key] for key in (
            "GITHUB_ACTIONS", "GITHUB_REPOSITORY", "GITHUB_REF", "GITHUB_EVENT_NAME",
            "RUNNER_OS", "RUNNER_ARCH", "RUNNER_ENVIRONMENT")}
        child_env.update(PATH="/usr/bin:/bin:/usr/sbin:/sbin", HOME=str(home),
                         TMPDIR=str(scratch), LANG="en_US.UTF-8")
        result = subprocess.run([str(binary), "--pixh-native-macos-quit-rehearsal"],
                                cwd=scratch, env=child_env, capture_output=True,
                                check=False, timeout=90)
        if result.returncode != 0:
            # Fixed progress codes only; arbitrary child output is never relayed.
            observed = [line for line in result.stderr.splitlines() if line in MARKERS]
            if observed:
                print(observed[-1].decode("ascii"), file=sys.stderr)
        value = decode_result(result)
        require(file_digest(binary) == digest and file_digest(overlay) == overlay_digest,
                "byte-binding")
    print(json.dumps({**value, "target": target, "sourceCommit": env["GITHUB_SHA"],
                      "sourceTree": tree, "runId": env["GITHUB_RUN_ID"],
                      "runAttempt": env["GITHUB_RUN_ATTEMPT"], "nativeSha256": digest,
                      "overlaySha256": overlay_digest}, separators=(",", ":")))


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, KeyError, subprocess.SubprocessError, UnicodeError) as error:
        # Only fixed internal refusal categories; no child stdout/stderr,
        # app title, paths, credentials, or other exception values leave.
        code = error.args[0] if type(error) is ValueError and error.args else ""
        known = {"receipt-duplicate", "child-exit", "child-output", "stage-sequence",
                 "receipt-lines", "receipt-shape", "scope", "arch", "source",
                 "owned-file", "commit", "tree", "tracked-dirty", "overlay",
                 "native-executable", "native-arch", "runner-temp", "byte-binding"}
        raise SystemExit("PIXH_MAC_QUIT_REHEARSAL_REFUSED_" +
                         (code if type(code) is str and code in known else "unknown"))
