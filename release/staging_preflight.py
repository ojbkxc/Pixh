"""Offline binding for a future trusted release job; deliberately NO upload.

A receipt is CI evidence, not a signed attestation or owner permission. The
caller must independently obtain trusted run identity and GitHub state.
Current unsigned/extracted receipts cannot authorize publication or staging.
"""
from pathlib import Path
import re

from private_candidate import file_digest, require

HEX40 = re.compile(r"[0-9a-f]{40}")
HEX64 = re.compile(r"[0-9a-f]{64}")
POSITIVE = re.compile(r"[1-9][0-9]*")
NORMAL = (
    "normalBinaryExecution", "normalWindowObserved", "normalExitVerified",
    "profileReopenVerified", "profileRemoved",
)

def bind_candidate(identity, receipt, artifact, *, source, tree, run_id, attempt, target, notice_inventory):
    """Validate local bytes against same-run evidence, then enumerate blockers.

    Expected run/source/target are supplied from a separately trusted runner,
    never derived from the receipt. This verifies consistency, not authenticity.
    """
    require(identity["repository"] == "ojbkxc/PIXH" and
            identity["product"] == "PIXH", "staging-repository")
    require(target in identity["targets"] and
            target in identity["artifactExtensions"], "staging-target")
    require(isinstance(source,str) and HEX40.fullmatch(source) and
            isinstance(tree,str) and HEX40.fullmatch(tree), "staging-source")
    require(isinstance(run_id,str) and POSITIVE.fullmatch(run_id) and
            isinstance(attempt,str) and POSITIVE.fullmatch(attempt), "staging-run")
    require(receipt.get("status") == "verified-unsigned-candidate-byte-inspection" and
            receipt.get("sourceTree") == tree and receipt.get("runId") == run_id and
            receipt.get("runAttempt") == attempt, "staging-receipt-binding")
    candidate = receipt["candidate"]
    version = identity["version"]
    asset = f"PIXH-{version}-{target}.{identity['artifactExtensions'][target]}"
    require(type(candidate.get("schemaVersion")) is int and candidate["schemaVersion"] == 1 and candidate.get("version") == version and
            candidate.get("tag") == "v"+version and candidate.get("sourceCommit") == source and
            candidate.get("target") == target and candidate.get("asset") == asset,
            "staging-candidate-binding")
    require(type(candidate.get("bytes")) is int and candidate["bytes"]>0 and
            isinstance(candidate.get("sha256"),str) and HEX64.fullmatch(candidate["sha256"]) and
            isinstance(receipt.get("nativeSha256"),str) and HEX64.fullmatch(receipt["nativeSha256"]),
            "staging-candidate-digest")
    artifact=Path(artifact)
    require(artifact.name == asset and
            file_digest(artifact) == (candidate["bytes"], candidate["sha256"]), "staging-byte-mismatch")
    # Require the actual private normal-launch contract rather than treating
    # compilation or a feature-only smoke binary as the normal executable.
    require(all(receipt.get(k) is True for k in NORMAL) and
            receipt.get("scope") == "private-extracted-normal-executable" and
            receipt.get("functionalSmokeScope") == "separate-feature-workflow-gate",
            "staging-private-launch-evidence")
    notices = receipt["noticeResources"]
    require(isinstance(notice_inventory,str) and HEX64.fullmatch(notice_inventory) and
            notices.get("inventorySha256") == notice_inventory and
            notices.get("scope") == "actual-package-notice-resource-subset-not-linked-runtime-graph" and
            notices.get("projectLicenseVerified") is True, "staging-notice-evidence")
    # This helper accepts only the existing private unsigned receipt schema.
    # Never upgrade its labels from caller-provided alleged approvals.
    require(receipt.get("signatureStatus") == "not-verified" and
            receipt.get("systemInstallationPerformed") is False and
            receipt.get("actualSystemInstallation") is False and
            notices.get("licenseComplianceVerified") is False and
            receipt.get("publication") == "disabled", "staging-private-scope")
    return {
        "repository":identity["repository"], "sourceCommit":source,"sourceTree":tree,
        "runId":run_id, "runAttempt":attempt, "version":version,"tag":"v"+version,
        "target":target,"asset":asset,"bytes":candidate["bytes"],"sha256":candidate["sha256"],
        "nativeSha256":receipt["nativeSha256"],"noticeInventorySha256":notices["inventorySha256"],
        "scope":"local-private-candidate-byte-binding-not-authentication",
        "signatureStatus":"not-verified","systemInstallationPerformed":False,
        "licenseComplianceVerified":False,"stagingAuthorized":False,
        "blockers":[
            "authoritative-source-workflow-and-full-target-evidence-required",
            "actual-system-installation-evidence-required",
            "signature-and-distribution-policy-required",
            "distribution-license-review-required",
            "live-no-existing-tag-or-release-and-draft-identity-check-required",
            "trusted-private-transfer-and-owner-publication-decision-required",
        ],
    }

def bind_matrix(identity, bindings):
    """Compare complete all-target bindings; still no upload or approval."""
    require(len(bindings)==len(identity["targets"]) and
            {x["target"] for x in bindings}==set(identity["targets"]), "staging-matrix-targets")
    fields=("repository","sourceCommit","sourceTree","runId","runAttempt","version","tag",
            "noticeInventorySha256")
    require(all(all(x[k]==bindings[0][k] for k in fields) for x in bindings), "staging-matrix-binding")
    require(all(x.get("scope")=="local-private-candidate-byte-binding-not-authentication" and
                x.get("stagingAuthorized") is False for x in bindings), "staging-matrix-scope")
    require(len({x["asset"] for x in bindings})==len(bindings), "staging-matrix-assets")
    return {"status":"matrix-binding-consistent-not-authenticated",
            "targets":sorted(x["target"] for x in bindings),
            "sourceCommit":bindings[0]["sourceCommit"],"runId":bindings[0]["runId"],
            "runAttempt":bindings[0]["runAttempt"],"tag":bindings[0]["tag"],
            "stagingAuthorized":False}
