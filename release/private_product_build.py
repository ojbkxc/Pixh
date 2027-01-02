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
from product_build_policy import resolve_product_policy, verified_overlay
import team_execution_acceptance as execution
import windows_combined_acceptance as combined
import linux_lsp_acceptance as lsp
from reset_candidate_policy import (INTENT as RESET_INTENT, WORKFLOW as RESET_WORKFLOW,
    WORKFLOW_PATH as RESET_WORKFLOW_PATH, candidate_context, pinned_baseline,
    canonical as reset_canonical, unique as reset_unique, sha as reset_sha)

FEATURES = "native-model-runtime,tauri/custom-protocol"
OVERLAY = "apps/desktop/src-tauri/tauri.model-runtime-overlay.json"
RECEIPT = "pixh-native-model-build-v1.json"
EXPECTED_OVERLAY = {"app": {"security": {"capabilities": ["pixh-main", "pixh-transcript", "pixh-model"]}}}


_BASE_CONTEXT = {"sourceCommit","sourceTree","runId","runAttempt","target"}
_RESET_CONTEXT = {"intent","version","baselineSha256","recipientSha256"}


def reset_requested(env):
    # A malformed reset workflow or intent must never fall back to the old
    # model-only product mode, even though both releases use version 1.0.1.
    return ("PIXH_RESET_INTENT" in env or env.get("PIXH_SIGNING_INTENT")==RESET_INTENT
            or env.get("GITHUB_WORKFLOW")==RESET_WORKFLOW
            or RESET_WORKFLOW_PATH in env.get("GITHUB_WORKFLOW_REF",""))


def execution_requested(env):
    return ("PIXH_TEAM_EXECUTION_ACCEPTANCE_INTENT" in env
            or env.get("GITHUB_WORKFLOW")==execution.WORKFLOW
            or execution.WORKFLOW_PATH in env.get("GITHUB_WORKFLOW_REF",""))


def execution_context(context):
    return type(context) is dict and (context.get("intent")==execution.INTENT
            or context.get("schema") in ("pixh-team-execution-acceptance-context-v1",
                                         "pixh-native-team-execution-acceptance-build-v1"))


def reset_context(context):
    return (type(context) is dict and not execution_context(context) and not combined.is_context(context) and not lsp.is_context(context)
            and any(k in context for k in _RESET_CONTEXT))


def policy_for_context(context):
    if lsp.is_context(context):
        lsp.checked(context)
        return resolve_product_policy(context["version"],lsp.INTENT)
    if combined.is_context(context):
        combined.checked(context)
        return resolve_product_policy(context["version"],combined.INTENT)
    if execution_context(context):
        execution._check_context(context)
        return resolve_product_policy(context["version"], execution.INTENT)
    if not reset_context(context):
        require(context is None or set(context)==_BASE_CONTEXT,"product-build-context-shape")
        return None  # preserve historical model-only receipt schema/path
    require(set(context)==_BASE_CONTEXT | _RESET_CONTEXT
            and context["intent"]==RESET_INTENT and context["version"]=="1.0.1"
            and context["baselineSha256"]==reset_sha(reset_canonical(pinned_baseline()))
            and isinstance(context["recipientSha256"],str)
            and re.fullmatch(r"[0-9a-f]{64}",context["recipientSha256"]),
            "product-build-reset-context")
    return resolve_product_policy(context["version"], context["intent"])


def read_reset_file(path, limit):
    size, digest = file_digest(path)
    require(size <= limit and not path.is_symlink(),"product-build-reset-file")
    raw=path.read_bytes()
    require(len(raw)==size and hashlib.sha256(raw).hexdigest()==digest,
            "product-build-reset-file-changed")
    return raw


def reset_product_admission(root, source, tree, *, command_fn=command, env=None, allow_verify=False):
    """Same trusted reset dispatch/identity/overlay gate at build and export.

    Caller has already verified exact HEAD, clean tracked state and runner.
    This does not replace the separate authenticated remote baseline preflight.
    """
    if env is None:env=os.environ
    require(reset_requested(env) and not lsp.requested(env) and not combined.requested(env) and env.get("PIXH_RESET_INTENT")==RESET_INTENT
            and (env.get("GITHUB_JOB")=="build" or (allow_verify is True and env.get("GITHUB_JOB")=="verify")),
            "product-build-reset-workflow")
    root=Path(root)
    raw=read_reset_file(root/"release/identity.json",8192)
    identity=json.loads(raw,object_pairs_hook=reset_unique)
    tracked=json.loads(command_fn("git","show","HEAD:release/identity.json",cwd=root),
                       object_pairs_hook=reset_unique)
    require(identity==tracked,"product-build-reset-identity-blob")
    policy=resolve_product_policy(identity.get("version"),env.get("PIXH_RESET_INTENT"))
    overlay=read_reset_file(root/policy.overlay,4096)
    tracked_overlay=command_fn("git","show","HEAD:"+policy.overlay,cwd=root)
    event=json.loads(read_reset_file(Path(env["GITHUB_EVENT_PATH"]),256*1024),
                     object_pairs_hook=reset_unique)
    admission=candidate_context(env,event,{"commit":source,"tree":tree,"trackedClean":True},
                    identity,overlay,tracked_overlay,reset_canonical(pinned_baseline()))
    return admission


def execution_product_admission(root,source,tree,*,command_fn=command,env=None):
    if env is None:env=os.environ
    require(execution_requested(env) and not reset_requested(env) and not combined.requested(env) and not lsp.requested(env),"product-build-execution-mode")
    root=Path(root)
    raw=read_reset_file(root/"release/identity.json",8192)
    identity=json.loads(raw,object_pairs_hook=reset_unique)
    tracked=json.loads(command_fn("git","show","HEAD:release/identity.json",cwd=root),
                       object_pairs_hook=reset_unique)
    require(identity==tracked,"product-build-execution-identity-blob")
    policy=resolve_product_policy(identity.get("version"),execution.INTENT)
    overlay=read_reset_file(root/policy.overlay,4096)
    tracked_overlay=command_fn("git","show","HEAD:"+policy.overlay,cwd=root)
    event=json.loads(read_reset_file(Path(env["GITHUB_EVENT_PATH"]),256*1024),object_pairs_hook=reset_unique)
    return execution.admit(env,event,{"commit":source,"tree":tree,"trackedClean":True},
                           identity,overlay,tracked_overlay)


def _private_installed_admission(root,source,tree,mode,*,command_fn=command,env=None):
    if env is None:env=os.environ
    require(mode in (combined,lsp) and mode.requested(env)
            and not (combined.requested(env) and lsp.requested(env))
            and not reset_requested(env) and not execution_requested(env),
            "private-installed-product-mode")
    root=Path(root)
    raw=read_reset_file(root/"release/identity.json",8192)
    identity=json.loads(raw,object_pairs_hook=reset_unique)
    require(raw==command_fn("git","show","HEAD:release/identity.json",cwd=root),
            "private-installed-product-identity-blob")
    policy=resolve_product_policy(identity.get("version"),mode.INTENT)
    overlay=read_reset_file(root/policy.overlay,4096)
    tracked=command_fn("git","show","HEAD:"+policy.overlay,cwd=root)
    event=json.loads(read_reset_file(Path(env["GITHUB_EVENT_PATH"]),256*1024),object_pairs_hook=reset_unique)
    return mode.admit(env,event,{"commit":source,"tree":tree,"trackedClean":True},identity,overlay,tracked)


def combined_product_admission(root,source,tree,*,command_fn=command,env=None):
    return _private_installed_admission(root,source,tree,combined,command_fn=command_fn,env=env)


def lsp_product_admission(root,source,tree,*,command_fn=command,env=None):
    return _private_installed_admission(root,source,tree,lsp,command_fn=command_fn,env=env)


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
    context = {"sourceCommit": source, "sourceTree": tree, "runId": run_id,
               "runAttempt": attempt, "target": platform}
    if lsp.requested(os.environ):
        require(platform==lsp.TARGET,"lsp-product-target")
        admission=lsp_product_admission(ROOT,source,tree,command_fn=command)
        require(all(admission[k]==v for k,v in context.items()),"lsp-product-admission")
        policy_for_context(admission)
        return admission
    if combined.requested(os.environ):
        require(platform==combined.TARGET,"combined-product-target")
        admission=combined_product_admission(ROOT,source,tree,command_fn=command)
        require(all(admission[k]==v for k,v in context.items()),"combined-product-admission")
        policy_for_context(admission)
        return admission
    if execution_requested(os.environ):
        require(not reset_requested(os.environ),"product-build-execution-mode")
        admission=execution_product_admission(ROOT,source,tree,command_fn=command)
        require(all(admission[k]==v for k,v in context.items()),"product-build-execution-admission")
        policy_for_context(admission)
        return admission
    if reset_requested(os.environ):
        admission=reset_product_admission(ROOT,source,tree,command_fn=command)
        require(admission["target"]==platform and all(admission[k]==v for k,v in context.items()),
                "product-build-reset-admission")
        context.update({k:admission[k] for k in _RESET_CONTEXT})
        policy_for_context(context)
    return context


def read_overlay(context=None):
    policy=policy_for_context(context)
    overlay_path=policy.overlay if policy else OVERLAY
    path = ROOT / overlay_path
    size, digest = file_digest(path)
    require(size <= 4096, "product-build-overlay-size")
    raw = path.read_bytes()
    tracked=command("git", "show", f"HEAD:{overlay_path}", cwd=ROOT)
    require(raw == tracked,"product-build-overlay-git-blob")
    require(hashlib.sha256(raw).hexdigest() == digest,"product-build-overlay")
    if policy:
        return verified_overlay(policy,raw,tracked)
    require(json.loads(raw) == EXPECTED_OVERLAY,"product-build-overlay")
    return raw.decode("utf-8"), digest


def receipt_path(context=None):
    policy=policy_for_context(context)
    root = Path(os.environ["RUNNER_TEMP"]).resolve(strict=True)
    require(root.is_dir(), "product-build-receipt-root")
    return root / (policy.receipt if policy else RECEIPT)


def native_path(platform):
    target = Path(json.loads(command("cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"))["target_directory"])
    return target / "release" / ("pixh.exe" if platform == "windows-x64" else "pixh")


def build_record(context, overlay_sha, baseline, native):
    if lsp.is_context(context):
        require(context["overlaySha256"]==overlay_sha,"lsp-product-overlay")
        return lsp.build_record(context,baseline,native)
    if combined.is_context(context):
        require(context["overlaySha256"]==overlay_sha,"combined-product-overlay")
        return combined.build_record(context,baseline,native)
    if execution_context(context):
        require(context["overlaySha256"]==overlay_sha,"product-build-execution-overlay")
        return execution.build_record_from_digest(context,baseline,native)
    require(isinstance(baseline, str) and re.fullmatch(r"[0-9a-f]{64}", baseline)
            and baseline != native[1], "product-build-output-not-distinct")
    policy=policy_for_context(context)
    return {"schemaVersion": 2 if policy else 1, **context,
            "features": policy.features if policy else FEATURES,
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
    _, overlay_sha = read_overlay(context)
    path = receipt_path(context)
    size, receipt_sha = file_digest(path)
    require(size <= 4096, "product-build-receipt-size")
    raw = path.read_bytes()
    require(hashlib.sha256(raw).hexdigest() == receipt_sha, "product-build-receipt-changed")
    actual = json.loads(raw,object_pairs_hook=reset_unique) if (reset_context(context) or execution_context(context) or combined.is_context(context) or lsp.is_context(context)) else json.loads(raw)
    require(type(actual) is dict, "product-build-receipt-shape")
    expected = build_record(context, overlay_sha, actual.get("baselineNativeSha256"), digest)
    require((execution_context(context) or combined.is_context(context) or lsp.is_context(context) or type(actual.get("schemaVersion")) is int)
            and type(actual.get("nativeBytes")) is int and actual == expected,
            "product-build-receipt-mismatch")
    return expected


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--platform", required=True, choices=POLICY)
    modes=parser.add_mutually_exclusive_group()
    modes.add_argument("--reset-team-product",action="store_true")
    modes.add_argument("--team-execution-acceptance",action="store_true")
    modes.add_argument("--windows-combined-acceptance",action="store_true")
    modes.add_argument("--linux-lsp-acceptance",action="store_true")
    args = parser.parse_args()
    context = source_context(args.platform)
    policy=policy_for_context(context)
    require(args.reset_team_product is reset_context(context),"product-build-reset-mode")
    require(args.team_execution_acceptance is execution_context(context),
            "product-build-execution-acceptance-mode")
    require(args.windows_combined_acceptance is combined.is_context(context),"combined-product-build-mode")
    require(args.linux_lsp_acceptance is lsp.is_context(context),"lsp-product-build-mode")
    path = receipt_path(context)
    require(not path.exists() and not path.is_symlink(), "product-build-receipt-exists")
    overlay, overlay_sha = read_overlay(context)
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
    flags = ["--locked", "-p", "pixh-desktop", "--features", policy.features if policy else FEATURES]
    for argv in (
        ["cargo", "clippy", *flags, "--all-targets", "--", "-D", "warnings"],
        ["cargo", "test", *flags, "--all-targets"],
        ["cargo", "build", *flags, "--release", "--bin", "pixh"],
    ):
        subprocess.run(argv, cwd=ROOT, env=env, check=True)
    require(source_context(args.platform) == context and read_overlay(context)[1] == overlay_sha,
            "product-build-context-changed")
    assert_arch(native, args.platform)
    record = build_record(context, overlay_sha, baseline[1], file_digest(native))
    with path.open("x", encoding="utf-8") as file:
        json.dump(record, file, separators=(",", ":"))
    # Fixed fields only; no environment, user path, key or provider data.
    print(json.dumps({"status": "verified-native-product-build", **record}, separators=(",", ":")))


if __name__ == "__main__":
    main()
