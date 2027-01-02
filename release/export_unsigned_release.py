"""Offline unsigned candidate staging and metadata helper.

Stages exact installers already verified by release/private_candidate.py
(--no-sign, no Windows Authenticode or Apple notarization certificates),
generates LF-only SHA256SUMS.txt, and writes honest unsigned RELEASE_NOTES.md.
Never signs, uploads, or overwrites an existing installer asset. Candidate
metadata is not approval to publish or evidence of OS system installation.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys

RELEASE_DIR = Path(__file__).resolve().parent
if str(RELEASE_DIR) not in sys.path:
    sys.path.insert(0, str(RELEASE_DIR))

from private_candidate import ROOT, LIMIT, command, file_digest, require  # noqa: E402
from target_policy import POLICY, RUNNERS, ARTIFACT_EXTENSIONS
from repo_identity import same_repository
from product_build_policy import workspace_overlays
from private_product_build import (FEATURES, OVERLAY, EXPECTED_OVERLAY, build_record,
    reset_requested, reset_context, reset_product_admission, policy_for_context)
from reset_candidate_policy import (INTENT as RESET_INTENT, WORKFLOW as RESET_WORKFLOW,
    WORKFLOW_PATH as RESET_WORKFLOW_PATH)
from staging_install_preflight import SYSTEM_FIELDS  # noqa: E402

SEMVER_PATTERN = re.compile(r"^(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)$")
TAG_PATTERN = re.compile(r"^v((?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*))$")
COMMIT_PATTERN = re.compile(r"^[0-9a-f]{40}$")
SHA256_PATTERN = re.compile(r"^[0-9a-f]{64}$")
PRODUCT_RECEIPT_SCOPE = "same-workflow-product-installed-receipts-not-attestation"
RESET_PRODUCT_RECEIPT_SCOPE = "same-workflow-reset-team-product-installed-receipts-not-attestation"
PRODUCT_FLAGS = ("productStartupNoMigration", "productStartupNoProviderMetadata")
POSITIVE_PATTERN = re.compile(r"^[1-9][0-9]*$")
NORMAL_FLAGS = (
    "normalBinaryExecution",
    "normalWindowObserved",
    "normalExitVerified",
    "profileReopenVerified",
    "profileRemoved",
)

TARGET_LABELS = {
    "windows-x64": "Windows x64 (NSIS, unsigned)",
    "linux-x64": "Linux x64 (DEB, unsigned)",
    "macos-x64": "macOS Intel x64 (DMG, unsigned)",
    "macos-arm64": "macOS Apple Silicon arm64 (DMG, unsigned)",
}


def load_identity(root=ROOT):
    identity = json.loads((Path(root) / "release/identity.json").read_text(encoding="utf-8"))
    require(identity.get("schemaVersion") == 1, "release-schema-version")
    require(identity.get("product") == "Pixh", "release-product")
    require(identity.get("repository") == "ojbkxc/Pixh", "release-repository")
    require(identity.get("appIdentifier") == "com.ojbkxc.pixh", "release-app-identifier")
    require(identity.get("executable") == "pixh", "release-executable")
    require(identity.get("dataNamespace") == "Pixh", "release-data-namespace")
    version = identity.get("version")
    require(
        isinstance(version, str)
        and SEMVER_PATTERN.fullmatch(version) is not None
        and version != "0.0.0"
        and all(int(part) <= 65535 for part in version.split(".")),
        "release-invalid-version",
    )
    targets = identity.get("targets")
    require(isinstance(targets, list) and targets == list(POLICY.keys()), "release-targets")
    extensions = identity.get("artifactExtensions")
    require(isinstance(extensions, dict) and extensions == ARTIFACT_EXTENSIONS, "release-extensions")
    publication = identity.get("publication")
    require(
        isinstance(publication, dict)
        and publication.get("state") == "disabled"
        and publication.get("signingEnabled") is False
        and publication.get("updateEndpoint") is None
        and publication.get("updaterPublicKey") is None,
        "release-publication-policy",
    )
    return identity


def canonical_asset_name(identity, target):
    require(target in identity["targets"], "release-unknown-target")
    return f"Pixh-{identity['version']}-{target}.{identity['artifactExtensions'][target]}"


def workspace_version(cargo_toml_text):
    require("[workspace.package]" in cargo_toml_text, "cargo-workspace-package-missing")
    section = cargo_toml_text.split("[workspace.package]", 1)[1]
    match = re.search(r'^version\s*=\s*"([^"]+)"\s*$', section, re.MULTILINE)
    require(match is not None, "cargo-workspace-version-missing")
    return match.group(1)


def check_tag(tag, root=ROOT):
    require(isinstance(tag, str) and TAG_PATTERN.fullmatch(tag) is not None, "release-invalid-tag")
    root = Path(root)
    identity = load_identity(root)
    version = identity["version"]
    require(tag == f"v{version}", "release-tag-version-mismatch")
    conf = json.loads((root / "apps/desktop/src-tauri/tauri.conf.json").read_text(encoding="utf-8"))
    require(
        conf.get("version") == version
        and conf.get("productName") == identity["product"]
        and conf.get("identifier") == identity["appIdentifier"]
        and conf.get("bundle", {}).get("active") is False
        and conf.get("bundle", {}).get("createUpdaterArtifacts") is False,
        "release-tauri-config-mismatch",
    )
    cargo_text = (root / "Cargo.toml").read_text(encoding="utf-8")
    require(workspace_version(cargo_text) == version, "release-cargo-version-mismatch")
    return {"tag": tag, "version": version, "targets": list(identity["targets"])}


def build_matrix(selection, root=ROOT):
    identity = load_identity(root)
    targets = identity["targets"]
    if selection == "all":
        chosen = list(targets)
    elif selection in targets:
        chosen = [selection]
    else:
        raise ValueError("release-invalid-target-selection")
    rows = []
    for target in chosen:
        runner, arch, host = RUNNERS[target]
        rows.append({"platform": target, "runner": runner, "arch": arch, "host": host})
    return rows


def extract_receipt_records(receipt_path, statuses):
    # Select exactly one of each requested record from the same completed
    # candidate invocation. Private job-lookup/unavailable messages are not
    # authenticated install evidence and cannot satisfy either status.
    raw = Path(receipt_path).read_text(encoding="utf-8")
    matches = {status: [] for status in statuses}
    for line in raw.splitlines():
        stripped = line.strip()
        if not stripped.startswith("{"):
            continue
        try:
            obj = json.loads(stripped)
        except ValueError:
            continue
        if isinstance(obj, dict) and isinstance(obj.get("status"), str) and obj["status"] in matches:
            matches[obj["status"]].append(obj)
    require(len(matches[statuses[0]]) == 1, "release-candidate-receipt-missing-or-ambiguous")
    if len(statuses) > 1:
        require(len(matches[statuses[1]]) == 1, "release-system-receipt-missing-or-ambiguous")
    return tuple(matches[status][0] for status in statuses)


def extract_candidate_receipt(receipt_path):
    return extract_receipt_records(receipt_path,
        ("verified-unsigned-candidate-byte-inspection",))[0]


def extract_product_receipts(receipt_path):
    return extract_receipt_records(receipt_path,
        ("verified-unsigned-candidate-byte-inspection",
         "disposable-runner-system-install-and-remove-verified"))


def validate_receipt(identity, receipt, platform, expected_commit=None):
    require(platform in identity["targets"], "release-unknown-target")
    require(receipt.get("status") == "verified-unsigned-candidate-byte-inspection", "release-receipt-status")
    require(receipt.get("signatureStatus") == "not-verified", "release-receipt-signature-status")
    require(receipt.get("publication") == "disabled", "release-receipt-publication-policy")
    require(all(receipt.get(flag) is True for flag in NORMAL_FLAGS), "release-receipt-normal-launch")
    notices = receipt.get("noticeResources")
    require(
        isinstance(notices, dict) and notices.get("projectLicenseVerified") is True,
        "release-receipt-notice-license",
    )
    candidate = receipt.get("candidate")
    require(isinstance(candidate, dict), "release-receipt-candidate-missing")
    version = identity["version"]
    expected_asset = canonical_asset_name(identity, platform)
    source_commit = candidate.get("sourceCommit")
    require(
        isinstance(source_commit, str) and COMMIT_PATTERN.fullmatch(source_commit) is not None,
        "release-receipt-source-commit",
    )
    if expected_commit is not None:
        require(source_commit == expected_commit, "release-receipt-commit-mismatch")
    require(
        candidate.get("schemaVersion") == 1
        and candidate.get("version") == version
        and candidate.get("tag") == f"v{version}"
        and candidate.get("target") == platform
        and candidate.get("asset") == expected_asset,
        "release-receipt-candidate-binding",
    )
    size = candidate.get("bytes")
    sha256 = candidate.get("sha256")
    require(
        type(size) is int
        and size > 0
        and isinstance(sha256, str)
        and SHA256_PATTERN.fullmatch(sha256) is not None,
        "release-receipt-digest",
    )
    return expected_asset, size, sha256


def require_product_workflow_context(env, version, source, tree):
    """Reserve current product proof for one reviewed release workflow/version.

    The old verify-only release path remains usable with its original identity;
    it cannot produce product receipts for the new version. A matched workflow
    is provenance context, not a signing or publication authorization.
    """
    require(env.get("GITHUB_EVENT_NAME") == "workflow_dispatch"
            and env.get("GITHUB_REF") == "refs/heads/main"
            and env.get("GITHUB_REPOSITORY") == "ojbkxc/Pixh"
            and env.get("GITHUB_REPOSITORY_ID") == "1519224815"
            and env.get("GITHUB_JOB") in ("build", "sign", "publish", "execute_publication")
            and env.get("GITHUB_WORKFLOW_SHA") == source,
            "release-product-workflow-context")
    if reset_requested(env):
        require(version=="1.0.1" and env.get("GITHUB_JOB")=="build"
                and env.get("GITHUB_WORKFLOW")==RESET_WORKFLOW
                and env.get("GITHUB_WORKFLOW_REF")=="ojbkxc/Pixh/"+RESET_WORKFLOW_PATH+"@refs/heads/main"
                and env.get("GITHUB_ACTOR")=="ojbkxc" and env.get("GITHUB_ACTOR_ID")=="48278853"
                and env.get("GITHUB_TRIGGERING_ACTOR")=="ojbkxc"
                and env.get("PIXH_RESET_INTENT")==RESET_INTENT
                and env.get("PIXH_EXPECTED_SOURCE")==source and env.get("PIXH_EXPECTED_TREE")==tree,
                "release-product-reset-workflow-context")
    elif version == "1.0.1":
        require(env.get("GITHUB_WORKFLOW") == "Pixh release candidate verification"
                and env.get("GITHUB_WORKFLOW_REF") == "ojbkxc/Pixh/.github/workflows/release.yml@refs/heads/main",
                "release-product-legacy-workflow-context")
    elif version == "1.0.4":
        require(env.get("GITHUB_WORKFLOW") == "Pixh protected new release"
                and env.get("GITHUB_WORKFLOW_REF") == "ojbkxc/Pixh/.github/workflows/new-release.yml@refs/heads/main"
                and env.get("GITHUB_ACTOR") == "ojbkxc"
                and env.get("GITHUB_ACTOR_ID") == "48278853"
                and env.get("GITHUB_TRIGGERING_ACTOR") == "ojbkxc"
                and env.get("GITHUB_RUN_ATTEMPT") == "1"
                and env.get("PIXH_SIGNING_INTENT") == "publish-new-v1.0.4"
                and env.get("PIXH_EXPECTED_SOURCE") == source
                and env.get("PIXH_EXPECTED_TREE") == tree,
                "release-product-new-workflow-context")
    else:
        raise ValueError("release-product-version-workflow-unreviewed")


def trusted_product_context(root=ROOT):
    """Facts from this trusted release workflow checkout, not receipt JSON."""
    require(os.environ.get("CI") == "true"
            and os.environ.get("GITHUB_ACTIONS") == "true"
            and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted"
            and same_repository(os.environ.get("GITHUB_REPOSITORY")),
            "release-product-hosted-context")
    source = os.environ.get("GITHUB_SHA", "")
    run_id, attempt = (os.environ.get(key, "") for key in ("GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT"))
    tree = command("git", "rev-parse", "HEAD^{tree}", cwd=root).decode().strip()
    require(COMMIT_PATTERN.fullmatch(source) and COMMIT_PATTERN.fullmatch(tree)
            and command("git", "rev-parse", "HEAD", cwd=root).decode().strip() == source
            and not command("git", "status", "--porcelain", "--untracked-files=no", cwd=root)
            and POSITIVE_PATTERN.fullmatch(run_id) and POSITIVE_PATTERN.fullmatch(attempt),
            "release-product-source-context")
    require_product_workflow_context(os.environ, load_identity(root)["version"], source, tree)
    if reset_requested(os.environ):
        admission=reset_product_admission(root,source,tree,command_fn=command)
        return {k:admission[k] for k in ("sourceCommit","sourceTree","runId","runAttempt",
                  "target","overlaySha256","intent","version","baselineSha256","recipientSha256")}
    if load_identity(root)["version"] == "1.0.4":
        _, sha = workspace_overlays(Path(root), lambda path: command("git", "show", f"HEAD:{path}", cwd=root))
        return {"sourceCommit": source, "sourceTree": tree, "runId": run_id,
                "runAttempt": attempt, "overlaySha256": sha}
    overlay = Path(root) / OVERLAY
    size, sha = file_digest(overlay)
    require(size <= 4096, "release-product-overlay-size")
    raw = overlay.read_bytes()
    require(raw == command("git", "show", f"HEAD:{OVERLAY}", cwd=root),
            "release-product-overlay-git-blob")
    require(hashlib.sha256(raw).hexdigest() == sha and json.loads(raw) == EXPECTED_OVERLAY,
            "release-product-overlay")
    return {"sourceCommit": source, "sourceTree": tree, "runId": run_id,
            "runAttempt": attempt, "overlaySha256": sha}


def validate_product_installed(identity, receipt, system, platform, context):
    """Validate same-invocation receipt consistency against workflow facts.
    Neither this JSON pair nor a missing private job lookup is authentication,
    signature verification, legal compliance, or publication authorization.
    """
    reset=reset_context(context)
    keys={"sourceCommit","sourceTree","runId","runAttempt","overlaySha256"}
    if reset:keys.update(("target","intent","version","baselineSha256","recipientSha256"))
    require(type(receipt) is dict and type(system) is dict
            and type(context) is dict and set(context)==keys
            and all(isinstance(value,str) for value in context.values())
            and COMMIT_PATTERN.fullmatch(context["sourceCommit"])
            and COMMIT_PATTERN.fullmatch(context["sourceTree"])
            and POSITIVE_PATTERN.fullmatch(context["runId"])
            and POSITIVE_PATTERN.fullmatch(context["runAttempt"])
            and SHA256_PATTERN.fullmatch(context["overlaySha256"]),
            "release-product-context")
    if reset:
        require(context["target"]==platform and identity["version"]==context["version"]=="1.0.1",
                "release-product-reset-target-version")
    expected_asset, expected_bytes, expected_sha = validate_receipt(
        identity, receipt, platform, expected_commit=context["sourceCommit"])
    require(receipt.get("scope") == "private-extracted-normal-executable"
            and receipt.get("actualSystemInstallation") is False
            and receipt.get("systemInstallationPerformed") is False
            and receipt.get("functionalSmokeScope") == "separate-feature-workflow-gate"
            and all(receipt.get(k) is True for k in PRODUCT_FLAGS)
            and all(receipt.get(k) == context[k] for k in ("sourceTree","runId","runAttempt")),
            "release-product-extracted-proof")
    native = receipt.get("nativeProductBuild")
    require(type(native) is dict and type(native.get("schemaVersion")) is int
            and type(native.get("nativeBytes")) is int
            and 0 < native["nativeBytes"] <= LIMIT
            and isinstance(receipt.get("nativeSha256"), str)
            and SHA256_PATTERN.fullmatch(receipt["nativeSha256"]),
            "release-product-build-shape")
    job_context = {k: context[k] for k in ("sourceCommit","sourceTree","runId","runAttempt")}
    job_context["target"] = platform
    if reset:
        job_context.update({k:context[k] for k in ("intent","version","baselineSha256","recipientSha256")})
    if identity["version"] == "1.0.4":
        job_context["workspaceVersion"] = identity["version"]
    policy=policy_for_context(job_context)
    expected_build = build_record(job_context, context["overlaySha256"],
                                  native.get("baselineNativeSha256"),
                                  (native["nativeBytes"], receipt["nativeSha256"]))
    require(native == expected_build and native["features"] == (policy.features if policy else FEATURES),
            "release-product-build-binding")
    notice = receipt["noticeResources"]
    inventory = notice.get("inventorySha256")
    require(isinstance(inventory,str) and SHA256_PATTERN.fullmatch(inventory)
            and notice.get("licenseComplianceVerified") is False,
            "release-product-notice-binding")
    require(type(system) is dict and set(system) == SYSTEM_FIELDS
            and system.get("status") == "disposable-runner-system-install-and-remove-verified"
            and system.get("sourceCommit") == context["sourceCommit"]
            and system.get("target") == platform
            and system.get("assetSha256") == expected_sha
            and system.get("noticeInventorySha256") == inventory,
            "release-product-system-binding")
    install_scope = "user-app-copy" if platform.startswith("macos-") else "native-package-install"
    uninstall_scope = ("native-package-removed-installer-may-retain-preference"
                       if platform == "windows-x64" else "owned-package-or-app-removed")
    require(system.get("scope") == install_scope
            and system.get("uninstallScope") == uninstall_scope
            and system.get("systemInstallationPerformed") is True
            and system.get("signatureStatus") == "not-verified"
            and system.get("licenseComplianceVerified") is False
            and system.get("gatekeeperOrSmartScreenVerified") is False
            and system.get("publication") == "disabled",
            "release-product-system-policy")
    normal = system.get("normalLaunch")
    require(type(normal) is dict
            and normal.get("scope") == "system-installed-normal-executable"
            and normal.get("systemInstallationPerformed") is False
            and all(normal.get(k) is True for k in NORMAL_FLAGS + PRODUCT_FLAGS)
            and type(normal.get("nativeBytes")) is int
            and normal["nativeBytes"] == native["nativeBytes"]
            and normal.get("nativeSha256") == native["nativeSha256"]
            and normal.get("nativeProductBuild") == expected_build,
            "release-product-installed-proof")
    if reset:
        # Reset staging and decrypted signer intake share this validator.
        # Startup/system installation alone must never admit fresh reset bytes.
        # No full receipt schema exists yet; this real gate always refuses.
        from team_execution_acceptance import require_full_acceptance
        require_full_acceptance(normal)
    return expected_asset, expected_bytes, expected_sha


def require_legacy_receipt(receipt):
    # Future product receipts cannot accidentally fall through the legacy
    # candidate-only exporter if a workflow forgets its strict option.
    require(not any(k in receipt for k in ("nativeProductBuild",*PRODUCT_FLAGS)),
            "release-product-proof-required")


def default_target_dir(root=ROOT):
    out = subprocess.run(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"],
        cwd=root,
        check=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    ).stdout
    return Path(json.loads(out)["target_directory"])


def stage_asset(platform, receipt_path, out_dir, receipt_out, target_dir=None, root=ROOT,
                *, product_context=None):
    identity = load_identity(root)
    if product_context is None:
        receipt = extract_candidate_receipt(receipt_path)
        require_legacy_receipt(receipt)
        expected_asset, expected_bytes, expected_sha = validate_receipt(identity, receipt, platform)
        staged_receipt = receipt
    else:
        receipt, system = extract_product_receipts(receipt_path)
        expected_asset, expected_bytes, expected_sha = validate_product_installed(
            identity, receipt, system, platform, product_context)
        # Preserve both original logical receipts; this wrapper is not an
        # authenticated private job pair or authorization to publish.
        staged_receipt = {"scope":RESET_PRODUCT_RECEIPT_SCOPE if reset_context(product_context)
                                   else PRODUCT_RECEIPT_SCOPE,
                          "candidateReceipt":receipt,"systemReceipt":system}
    _, _, _, bundle = POLICY[platform]
    extension = identity["artifactExtensions"][platform]
    if target_dir is None:
        target_dir = default_target_dir(root)
    bundle_dir = Path(target_dir) / "release" / "bundle" / bundle
    require(bundle_dir.is_dir(), "release-bundle-dir-missing")
    candidates = [
        p for p in bundle_dir.iterdir()
        if p.suffix.lower() == f".{extension}"
    ]
    require(len(candidates) == 1, "release-expected-single-bundle")
    actual = candidates[0]
    require(file_digest(actual) == (expected_bytes, expected_sha), "release-bundle-digest-mismatch")

    out_dir = Path(out_dir)
    receipt_out = Path(receipt_out)
    out_dir.mkdir(parents=True, exist_ok=True)
    receipt_out.mkdir(parents=True, exist_ok=True)
    dest = out_dir / expected_asset
    require(not dest.exists() and not dest.is_symlink(), "release-staged-asset-exists")
    shutil.copyfile(actual, dest)
    require(file_digest(dest) == (expected_bytes, expected_sha), "release-staged-digest-mismatch")

    receipt_dest = receipt_out / f"{platform}.receipt.json"
    require(not receipt_dest.exists() and not receipt_dest.is_symlink(), "release-staged-receipt-exists")
    receipt_dest.write_text(
        json.dumps(staged_receipt, sort_keys=True, separators=(",", ":"), ensure_ascii=True) + "\n",
        encoding="utf-8",
        newline="\n",
    )
    return {
        "platform": platform,
        "asset": expected_asset,
        "bytes": expected_bytes,
        "sha256": expected_sha,
    }


def parse_existing_sums(path, identity):
    sums = {}
    allowed_names = {canonical_asset_name(identity, t) for t in identity["targets"]}
    raw = Path(path).read_text(encoding="utf-8")
    for line in raw.splitlines():
        if not line:
            continue
        parts = line.split("  ")
        require(len(parts) == 2, "release-existing-sum-malformed")
        digest, name = parts
        require(SHA256_PATTERN.fullmatch(digest) is not None, "release-existing-sum-digest")
        require(name in allowed_names, "release-existing-sum-asset")
        require(name not in sums, "release-existing-sum-duplicate")
        sums[name] = digest
    return sums


def render_release_notes(identity, tag, commit, all_sums, *, product_installed=False):
    allowed = {canonical_asset_name(identity, t): t for t in identity["targets"]}
    present_targets = {allowed[name] for name in all_sums if name in allowed}
    missing_targets = [t for t in identity["targets"] if t not in present_targets]

    lines = [
        f"Pixh `{tag}`（Windows / macOS / Linux 独立桌面工作台）。",
        "",
        f"- 源码提交：`{commit}`",
        "- 签名状态：**未签名构建** — 未经过独立 Authenticode、Apple 签名或公证验证。",
        "- 安装提示：Windows SmartScreen 或 macOS Gatekeeper 可能拒绝未签名的安装包。校验和仅用于验证下载文件一致性，不证明发布者身份或安全性，不应仅因校验和一致而绕过系统安全提示。",
        ("- 验收边界：本次新增资产通过隔离 GitHub 托管运行器的同字节安装、普通启动、退出及清理验收；不代表真实用户设备、供应商请求、签名或授权公开发布。"
         if product_installed else
         "- 验收边界：此离线导出记录只核对候选文件，不代表已完成系统安装验收、签名或授权公开发布。"),
        "- 自动更新：未启用（后续如需更新签名，可通过免费 Tauri Updater Ed25519 密钥单独接入）。",
        "",
        "## 安装包与校验和",
        "",
        "| 平台 | 文件 | SHA-256 |",
        "| --- | --- | --- |",
    ]
    for name in sorted(all_sums):
        target = allowed[name]
        lines.append(f"| {TARGET_LABELS[target]} | `{name}` | `{all_sums[name]}` |")
    if missing_targets:
        lines.extend([
            "",
            "> 尚未包含的目标架构：" + "、".join(missing_targets) + "（尚未提供；后续补齐需单独验收和授权，不会覆盖已接受的资产）。",
        ])
    lines.extend([
        "",
        "## 校验下载文件",
        "",
        "下载安装包与 `SHA256SUMS.txt` 后，可使用以下命令核对：",
        "",
        "- **Windows (PowerShell)**:",
        "  ```powershell",
        f"  Get-FileHash .\\Pixh-{identity['version']}-windows-x64.exe -Algorithm SHA256",
        "  ```",
        "- **Linux**:",
        "  ```sh",
        "  sha256sum -c --ignore-missing SHA256SUMS.txt",
        "  ```",
        "- **macOS**:",
        "  ```sh",
        "  shasum -a 256 -c SHA256SUMS.txt",
        "  ```",
        "",
        "## 许可证与第三方声明",
        "",
        "Pixh 原创代码采用 MIT 许可证；第三方依赖来源锁定范围的许可证与声明保存在安装包内 `pixh-notices/` 目录。资源检查不是最终链接范围或法律合规确认。",
    ])
    return "\n".join(lines) + "\n"


def finalize_release(
    tag,
    commit,
    assets_dir,
    receipts_dir,
    out_dir,
    existing_sums=None,
    existing_assets_json=None,
    root=ROOT,
    *,
    product_context=None,
):
    require(not reset_context(product_context) and not reset_requested(os.environ),
            "release-reset-finalize-forbidden")
    info = check_tag(tag, root)
    identity = load_identity(root)
    require(isinstance(commit, str) and COMMIT_PATTERN.fullmatch(commit) is not None, "release-invalid-commit")
    if product_context is not None:
        require(product_context.get("sourceCommit") == commit, "release-product-finalize-source")
    assets_dir = Path(assets_dir)
    receipts_dir = Path(receipts_dir)
    out_dir = Path(out_dir)
    require(assets_dir.is_dir() and receipts_dir.is_dir(), "release-inputs-missing")

    allowed = {canonical_asset_name(identity, t): t for t in identity["targets"]}
    new_sums = {}
    entries = sorted(assets_dir.iterdir(), key=lambda p: p.name)
    require(entries, "release-no-assets")
    for entry in entries:
        meta = entry.lstat()
        require(stat.S_ISREG(meta.st_mode) and not entry.is_symlink(), "release-asset-not-regular")
        require(entry.name in allowed, "release-unexpected-asset-name")
        target = allowed[entry.name]
        receipt_path = receipts_dir / f"{target}.receipt.json"
        require(receipt_path.is_file() and not receipt_path.is_symlink(), "release-receipt-missing")
        receipt = json.loads(receipt_path.read_text(encoding="utf-8"))
        if product_context is None:
            require_legacy_receipt(receipt)
            expected_asset, expected_bytes, expected_sha = validate_receipt(
                identity, receipt, target, expected_commit=commit)
        else:
            require(type(receipt) is dict and set(receipt) == {"scope","candidateReceipt","systemReceipt"}
                    and receipt.get("scope") == PRODUCT_RECEIPT_SCOPE,
                    "release-product-staged-pair")
            expected_asset, expected_bytes, expected_sha = validate_product_installed(
                identity, receipt["candidateReceipt"], receipt["systemReceipt"], target, product_context)
        require(entry.name == expected_asset, "release-asset-name-mismatch")
        require(file_digest(entry) == (expected_bytes, expected_sha), "release-asset-digest-mismatch")
        new_sums[entry.name] = expected_sha

    if existing_assets_json is not None:
        existing_names = json.loads(Path(existing_assets_json).read_text(encoding="utf-8"))
        require(
            isinstance(existing_names, list) and all(isinstance(n, str) for n in existing_names),
            "release-existing-assets-malformed",
        )
        collisions = sorted(set(new_sums) & set(existing_names))
        require(not collisions, "release-asset-already-exists")

    merged = {}
    if existing_sums is not None and Path(existing_sums).exists():
        merged = parse_existing_sums(existing_sums, identity)
        collisions = sorted(set(new_sums) & set(merged))
        require(not collisions, "release-existing-sum-collision")
    merged.update(new_sums)

    out_dir.mkdir(parents=True, exist_ok=True)
    sums_path = out_dir / "SHA256SUMS.txt"
    notes_path = out_dir / "RELEASE_NOTES.md"
    sums_text = "".join(f"{merged[name]}  {name}\n" for name in sorted(merged))
    notes_text = render_release_notes(identity, info["tag"], commit, merged,
                                      product_installed=product_context is not None)
    sums_path.write_text(sums_text, encoding="utf-8", newline="\n")
    notes_path.write_text(notes_text, encoding="utf-8", newline="\n")
    return {
        "tag": info["tag"],
        "commit": commit,
        "newAssets": sorted(new_sums),
        "allAssets": sorted(merged),
        "sumsPath": str(sums_path),
        "notesPath": str(notes_path),
    }


def main(argv=None):
    parser = argparse.ArgumentParser()
    sub = parser.add_subparsers(dest="cmd", required=True)

    p_check = sub.add_parser("check-tag")
    p_check.add_argument("--tag", required=True)

    p_matrix = sub.add_parser("matrix")
    p_matrix.add_argument("--selection", required=True)

    p_stage = sub.add_parser("stage-asset")
    p_stage.add_argument("--platform", required=True, choices=POLICY)
    p_stage.add_argument("--receipt", required=True)
    p_stage.add_argument("--out-dir", required=True)
    p_stage.add_argument("--receipt-out", required=True)
    p_stage.add_argument("--target-dir")
    quality=p_stage.add_mutually_exclusive_group()
    quality.add_argument("--require-product-installed", action="store_true")
    quality.add_argument("--require-reset-team-product-installed", action="store_true")

    p_fin = sub.add_parser("finalize")
    p_fin.add_argument("--tag", required=True)
    p_fin.add_argument("--commit", required=True)
    p_fin.add_argument("--assets-dir", required=True)
    p_fin.add_argument("--receipts-dir", required=True)
    p_fin.add_argument("--out-dir", required=True)
    p_fin.add_argument("--existing-sums")
    p_fin.add_argument("--existing-assets-json")
    p_fin.add_argument("--require-product-installed", action="store_true")

    args = parser.parse_args(argv)
    if args.cmd == "check-tag":
        result = check_tag(args.tag)
    elif args.cmd == "matrix":
        result = build_matrix(args.selection)
    elif args.cmd == "stage-asset":
        target_dir = Path(args.target_dir) if args.target_dir else None
        require(args.require_reset_team_product_installed is reset_requested(os.environ),
                "release-reset-stage-mode")
        context=(trusted_product_context() if (args.require_product_installed or
                     args.require_reset_team_product_installed) else None)
        require(reset_context(context) is args.require_reset_team_product_installed,
                "release-reset-stage-context")
        result = stage_asset(args.platform, args.receipt, args.out_dir, args.receipt_out, target_dir,
                             product_context=context)
    else:
        result = finalize_release(
            args.tag,
            args.commit,
            args.assets_dir,
            args.receipts_dir,
            args.out_dir,
            existing_sums=args.existing_sums,
            existing_assets_json=args.existing_assets_json,
            product_context=trusted_product_context() if args.require_product_installed else None,
        )
    print(json.dumps(result, separators=(",", ":")))


if __name__ == "__main__":
    main()
