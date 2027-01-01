"""Build the normal product feature in a hosted native job, not a release.

The local, same-job receipt describes the exact fixed cargo invocation and
binds its output bytes to source/tree/runner/overlay. It is not a signature,
publication receipt, or evidence of an external model request.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess

from private_candidate import ROOT, assert_arch, command, file_digest, require
from repo_identity import same_repository
from target_policy import POLICY

FEATURES = "native-model-runtime,tauri/custom-protocol"
OVERLAY = "apps/desktop/src-tauri/tauri.model-runtime-overlay.json"
RECEIPT = "pixh-native-model-build-v1.json"
EXPECTED_OVERLAY = {"app": {"security": {"capabilities": ["pixh-main", "pixh-transcript", "pixh-model"]}}}


def source_context(platform):
    host_os, arch, triple, _ = POLICY[platform]
    require(os.environ.get("GITHUB_ACTIONS") == "true"
            and os.environ.get("CI") == "true"
            and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted"
            and same_repository(os.environ.get("GITHUB_REPOSITORY")), "product-build-hosted-ci")
    require(os.environ.get("RUNNER_OS") == host_os
            and os.environ.get("RUNNER_ARCH") == arch, "product-build-runner")
    source = os.environ.get("GITHUB_SHA", "")
    tree = command("git", "rev-parse", "HEAD^{tree}").decode().strip()
    require(re.fullmatch(r"[0-9a-f]{40}", source)
            and re.fullmatch(r"[0-9a-f]{40}", tree)
            and command("git", "rev-parse", "HEAD").decode().strip() == source
            and not command("git", "status", "--porcelain", "--untracked-files=no"),
            "product-build-source")
    require(f"host: {triple}" in command("rustc", "-vV").decode().splitlines(),
            "product-build-rust-host")
    run_id, attempt = (os.environ.get(key, "") for key in ("GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT"))
    require(all(re.fullmatch(r"[1-9][0-9]*", x) for x in (run_id, attempt)),
            "product-build-run")
    return {"sourceCommit": source, "sourceTree": tree, "runId": run_id,
            "runAttempt": attempt, "target": platform}


def read_overlay():
    path = ROOT / OVERLAY
    size, digest = file_digest(path)
    require(size <= 4096, "product-build-overlay-size")
    raw = path.read_bytes()
    require(raw == command("git", "show", f"HEAD:{OVERLAY}", cwd=ROOT),
            "product-build-overlay-git-blob")
    require(hashlib.sha256(raw).hexdigest() == digest
            and json.loads(raw) == EXPECTED_OVERLAY, "product-build-overlay")
    return raw.decode("utf-8"), digest


def receipt_path():
    root = Path(os.environ["RUNNER_TEMP"]).resolve(strict=True)
    require(root.is_dir(), "product-build-receipt-root")
    return root / RECEIPT


def native_path(platform):
    target = Path(json.loads(command("cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"))["target_directory"])
    return target / "release" / ("pixh.exe" if platform == "windows-x64" else "pixh")


def build_record(context, overlay_sha, baseline, native):
    require(isinstance(baseline, str) and re.fullmatch(r"[0-9a-f]{64}", baseline)
            and baseline != native[1], "product-build-output-not-distinct")
    return {"schemaVersion": 1, **context, "features": FEATURES,
            "overlaySha256": overlay_sha, "baselineNativeSha256": baseline,
            "nativeBytes": native[0], "nativeSha256": native[1]}


def verify_product_build(platform, native, source, tree, digest):
    # Called by the candidate inspector before package construction. Never
    # infer product features from a filename, feature flag, or a previous job.
    context = source_context(platform)
    require(context["sourceCommit"] == source and context["sourceTree"] == tree,
            "product-build-candidate-source")
    require(native == native_path(platform) and file_digest(native) == digest,
            "product-build-candidate-binary")
    _, overlay_sha = read_overlay()
    path = receipt_path()
    size, receipt_sha = file_digest(path)
    require(size <= 4096, "product-build-receipt-size")
    raw = path.read_bytes()
    require(hashlib.sha256(raw).hexdigest() == receipt_sha, "product-build-receipt-changed")
    actual = json.loads(raw)
    require(type(actual) is dict, "product-build-receipt-shape")
    expected = build_record(context, overlay_sha, actual.get("baselineNativeSha256"), digest)
    require(type(actual.get("schemaVersion")) is int and type(actual.get("nativeBytes")) is int
            and actual == expected, "product-build-receipt-mismatch")
    return expected


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--platform", required=True, choices=POLICY)
    args = parser.parse_args()
    context = source_context(args.platform)
    path = receipt_path()
    require(not path.exists() and not path.is_symlink(), "product-build-receipt-exists")
    overlay, overlay_sha = read_overlay()
    native = native_path(args.platform)
    baseline = file_digest(native)
    assert_arch(native, args.platform)
    env = os.environ.copy()
    require("TAURI_CONFIG" not in env and not any(k.startswith("PIXH_NATIVE_SMOKE") for k in env),
            "product-build-unexpected-environment")
    env["TAURI_CONFIG"] = overlay
    # All gates use precisely the same feature/overlay; normal product has
    # the original identifier and no smoke configuration. No dialog or live
    # provider call is made by these unit/integration tests.
    flags = ["--locked", "-p", "pixh-desktop", "--features", FEATURES]
    for argv in (
        ["cargo", "clippy", *flags, "--all-targets", "--", "-D", "warnings"],
        ["cargo", "test", *flags, "--all-targets"],
        ["cargo", "build", *flags, "--release", "--bin", "pixh"],
    ):
        subprocess.run(argv, cwd=ROOT, env=env, check=True)
    require(source_context(args.platform) == context and read_overlay()[1] == overlay_sha,
            "product-build-context-changed")
    assert_arch(native, args.platform)
    record = build_record(context, overlay_sha, baseline[1], file_digest(native))
    with path.open("x", encoding="utf-8") as file:
        json.dump(record, file, separators=(",", ":"))
    # Fixed fields only; no environment, user path, key or provider data.
    print(json.dumps({"status": "verified-native-product-build", **record}, separators=(",", ":")))


if __name__ == "__main__":
    main()
