"""Offline pairing of private candidate and disposable-runner install receipts.

The caller must take both reports from the same successful invocation, before
the temporary candidate is removed, and supply independently trusted job facts.
JSON consistency is NOT attestation, private custody, signing or permission.
No file is written, uploaded, published or installed here.
"""
from pathlib import Path
import hashlib
import json
import stat

from private_candidate import file_digest, require
from staging_preflight import bind_candidate, NORMAL, POSITIVE


PAIR_SCOPE = "local-private-installed-candidate-pair-not-authentication"
JOB_FIELDS = ("sourceCommit", "sourceTree", "runId", "runAttempt", "jobId", "target")
SYSTEM_FIELDS = {
    "status", "scope", "sourceCommit", "target", "assetSha256",
    "noticeInventorySha256", "normalLaunch", "systemInstallationPerformed",
    "signatureStatus", "uninstallScope", "licenseComplianceVerified",
    "gatekeeperOrSmartScreenVerified", "publication",
}


def receipt_digest(receipt):
    """Digest a JSON receipt's canonical logical content, not its log formatting."""
    require(type(receipt) is dict, "install-pair-receipt-type")
    raw = json.dumps(receipt, sort_keys=True, separators=(",", ":"),
                     ensure_ascii=True, allow_nan=False).encode("ascii")
    require(0 < len(raw) <= 64 * 1024, "install-pair-receipt-size")
    return hashlib.sha256(raw).hexdigest()


def artifact_snapshot(artifact):
    """Reject aliases and linked inputs; catch observed changes across hashing."""
    p = Path(artifact)
    require(p.is_absolute() and p.resolve(strict=True) == p,
            "install-pair-noncanonical-path")
    m = p.lstat()
    require(stat.S_ISREG(m.st_mode) and m.st_nlink == 1 and
            not getattr(m, "st_file_attributes", 0) & 0x400,
            "install-pair-nonordinary-file")
    return (m.st_dev, m.st_ino, m.st_size, m.st_mtime_ns, m.st_ctime_ns)


def bind_installed_candidate(identity, candidate_receipt, system_receipt, artifact,
                             *, job_context, source, tree, run_id, attempt,
                             job_id, target, notice_inventory):
    """Pair same-invocation reports and verify the exact post-install bytes.

    job_context is the caller's observed same-job envelope, not a field generated
    by either receipt; expected identifiers must come from independent trusted CI
    facts. A forged envelope or copied log cannot authenticate itself here.
    """
    require(isinstance(job_id, str) and POSITIVE.fullmatch(job_id),
            "install-pair-job-id")
    expected_job = dict(zip(JOB_FIELDS, (source, tree, run_id, attempt, job_id, target)))
    require(type(job_context) is dict and job_context == expected_job,
            "install-pair-job-binding")
    candidate_before = receipt_digest(candidate_receipt)
    system_before = receipt_digest(system_receipt)
    snap = artifact_snapshot(artifact)
    bound = bind_candidate(identity, candidate_receipt, artifact, source=source,
                           tree=tree, run_id=run_id, attempt=attempt,
                           target=target, notice_inventory=notice_inventory)
    require(set(system_receipt) == SYSTEM_FIELDS
            and system_receipt.get("status") == "disposable-runner-system-install-and-remove-verified"
            and system_receipt.get("sourceCommit") == source
            and system_receipt.get("target") == target
            and system_receipt.get("assetSha256") == bound["sha256"]
            and system_receipt.get("noticeInventorySha256") == notice_inventory,
            "install-pair-system-binding")
    install_scope = "user-app-copy" if target.startswith("macos-") else "native-package-install"
    uninstall_scope = ("native-package-removed-installer-may-retain-preference"
                       if target == "windows-x64" else "owned-package-or-app-removed")
    require(system_receipt.get("scope") == install_scope
            and system_receipt.get("uninstallScope") == uninstall_scope
            and system_receipt.get("systemInstallationPerformed") is True
            and system_receipt.get("signatureStatus") == "not-verified"
            and system_receipt.get("licenseComplianceVerified") is False
            and system_receipt.get("gatekeeperOrSmartScreenVerified") is False
            and system_receipt.get("publication") == "disabled",
            "install-pair-system-scope")
    normal = system_receipt["normalLaunch"]
    # This nested proof covers the installed executable, not installation itself;
    # the outer receipt is the evidence of disposable package/app installation.
    require(type(normal) is dict
            and normal.get("scope") == "system-installed-normal-executable"
            and normal.get("systemInstallationPerformed") is False
            and all(normal.get(k) is True for k in NORMAL),
            "install-pair-installed-launch")
    require(file_digest(Path(artifact)) == (bound["bytes"], bound["sha256"])
            and artifact_snapshot(artifact) == snap,
            "install-pair-artifact-mutated")
    require(receipt_digest(candidate_receipt) == candidate_before
            and receipt_digest(system_receipt) == system_before
            and job_context == expected_job, "install-pair-receipt-mutated")
    return {
        **{key: bound[key] for key in (
            "repository", "sourceCommit", "sourceTree", "runId", "runAttempt",
            "version", "tag", "target", "asset", "bytes", "sha256",
            "nativeSha256", "noticeInventorySha256")},
        "jobId": job_id,
        "candidateReceiptSha256": candidate_before,
        "systemReceiptSha256": system_before,
        "scope": PAIR_SCOPE,
        "installScope": install_scope,
        "uninstallScope": uninstall_scope,
        "systemInstallationPerformed": True,
        "signatureStatus": "not-verified",
        "licenseComplianceVerified": False,
        "gatekeeperOrSmartScreenVerified": False,
        "publication": "disabled",
        "stagingAuthorized": False,
        "blockers": [
            "authoritative-same-job-and-full-target-evidence-required",
            "signature-and-distribution-policy-required",
            "distribution-license-review-required",
            "live-tag-release-and-draft-identity-check-required",
            "trusted-private-transfer-and-owner-publication-decision-required",
        ],
    }


def verify_installed_binding(binding, identity, candidate_receipt, system_receipt,
                             artifact, **trusted):
    """Re-bind after transfer, reject any mutation of the evidence or bytes."""
    actual = bind_installed_candidate(identity, candidate_receipt, system_receipt,
                                      artifact, **trusted)
    require(type(binding) is dict and binding == actual,
            "install-pair-rebinding-mismatch")
    return actual


def bind_installed_matrix(identity, bindings, *, job_ids):
    """Check a complete matrix; every target must have a distinct trusted job."""
    targets = identity["targets"]
    require(type(job_ids) is dict and set(job_ids) == set(targets)
            and all(isinstance(n, str) and POSITIVE.fullmatch(n) for n in job_ids.values())
            and len(set(job_ids.values())) == len(targets),
            "install-matrix-job-ids")
    require(len(bindings) == len(targets)
            and {b["target"] for b in bindings} == set(targets),
            "install-matrix-targets")
    common = ("repository", "sourceCommit", "sourceTree", "runId", "runAttempt",
              "version", "tag", "noticeInventorySha256")
    require(all(all(b[k] == bindings[0][k] for k in common) for b in bindings),
            "install-matrix-binding")
    require(all(b.get("jobId") == job_ids[b["target"]]
                and b.get("scope") == PAIR_SCOPE
                and b.get("systemInstallationPerformed") is True
                and b.get("signatureStatus") == "not-verified"
                and b.get("licenseComplianceVerified") is False
                and b.get("gatekeeperOrSmartScreenVerified") is False
                and b.get("publication") == "disabled"
                and b.get("stagingAuthorized") is False for b in bindings),
            "install-matrix-scope")
    for field in ("asset", "sha256", "candidateReceiptSha256", "systemReceiptSha256"):
        require(len({b[field] for b in bindings}) == len(targets),
                "install-matrix-duplicate-evidence")
    return {
        "status": "installed-matrix-binding-consistent-not-authenticated",
        **{key: bindings[0][key] for key in common},
        "targets": sorted(targets),
        "jobIds": {t: job_ids[t] for t in sorted(targets)},
        "stagingAuthorized": False,
        "publication": "disabled",
    }
