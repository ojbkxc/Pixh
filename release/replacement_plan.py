"""Read-only plan for the approved same-version Pixh v1.0.1 replacement.

No network, mutation, extraction, secret acquisition, signing, upload or
publication. This plan is not a publisher, lock, or authorization token.
Caller must independently authenticate run/job digests and freshly recheck
remote old state in the owner-approved maintenance session.
"""
from __future__ import annotations

import hashlib
import io
import json
import os
from pathlib import Path
import re
import stat
import zipfile

from replacement_preflight import (ASSETS, BACKUP_ARCHIVE, BACKUP_MANIFEST,
                                   OLD_COMMIT, OLD_RELEASE, OLD_TAG, TAG,
                                   REPOSITORY_ID, same_repository,
                                   validate_release, require)
from sign_verified_candidate import read_small, MAX_RECEIPT, MAX_ASSET

BACKUP_BYTES = 16_973_767
OLD_TREE = "c6ca21a4cd49339c05f0c94565619aff1876ea83"
SHA256 = re.compile(r"[0-9a-f]{64}\Z")
COMMIT = re.compile(r"[0-9a-f]{40}\Z")
POSITIVE = re.compile(r"[1-9][0-9]{0,19}\Z")
TARGETS = {"windows-x64": "exe", "linux-x64": "deb",
           "macos-x64": "dmg", "macos-arm64": "dmg"}
META = {"BACKUP-MANIFEST.json", "metadata/commit.json",
        "metadata/release.json", "metadata/repository.json",
        "metadata/tag-object.json", "metadata/tag-object.raw",
        "metadata/tag-ref.json"}


def sha(data):
    return hashlib.sha256(data).hexdigest()


def exact_object(value, keys):
    require(type(value) is dict and set(value) == set(keys), "plan-object-shape")
    return value


def parse_json(raw):
    def unique(pairs):
        out = {}
        for key, value in pairs:
            require(key not in out, "plan-duplicate-json-key")
            out[key] = value
        return out
    return json.loads(raw, object_pairs_hook=unique)


def verify_old_backup_bytes(raw):
    """Read exact pinned public backup in memory; never extract an archive."""
    require(type(raw) is bytes and len(raw) == BACKUP_BYTES
            and sha(raw) == BACKUP_ARCHIVE, "full-backup-digest")
    expected = META | {"assets/" + name for name, _, _ in ASSETS.values()}
    with zipfile.ZipFile(io.BytesIO(raw)) as archive:
        entries = archive.infolist()
        require(len(entries) == len(expected)
                and {e.filename for e in entries} == expected,
                "backup-exact-member-set")
        for entry in entries:
            mode = entry.external_attr >> 16
            require(not entry.is_dir() and not entry.flag_bits & 1
                    and not stat.S_ISLNK(mode)
                    and 0 < entry.file_size <= (max(size for _, size, _ in ASSETS.values())
                                               if entry.filename.startswith("assets/") else MAX_RECEIPT),
                    "backup-member-shape")
        def read(name, size_limit):
            item = archive.getinfo(name)
            require(item.file_size <= size_limit, "backup-member-bound")
            with archive.open(item, "r") as stream:
                value = stream.read(size_limit + 1)
            require(len(value) == item.file_size and len(value) <= size_limit,
                    "backup-member-size")
            return value
        manifest_raw = read("BACKUP-MANIFEST.json", MAX_RECEIPT)
        require(sha(manifest_raw) == BACKUP_MANIFEST, "backup-manifest-digest")
        manifest = parse_json(manifest_raw)
        require(type(manifest) is dict and manifest.get("repositoryId") == REPOSITORY_ID
                and manifest.get("releaseId") == OLD_RELEASE and manifest.get("tag") == TAG
                and manifest.get("tagObject") == OLD_TAG and manifest.get("sourceCommit") == OLD_COMMIT
                and manifest.get("sourceTree") == OLD_TREE
                and manifest.get("rawGitTagObjectPayloadPath") == "metadata/tag-object.raw"
                and manifest.get("signatureStatus") == "unsigned"
                and manifest.get("rawGitTagObjectVerified") is True
                and manifest.get("externalMutationPerformed") is False
                and manifest.get("checksumFileVerified") is True,
                "backup-manifest-identity")
        rows = manifest.get("assets")
        require(type(rows) is list and len(rows) == len(ASSETS), "backup-manifest-assets")
        seen = set()
        checksums = None
        for row in rows:
            exact_object(row, {"id", "name", "bytes", "sha256"})
            aid = row["id"]
            require(type(aid) is int and aid in ASSETS and aid not in seen, "backup-asset-id")
            name, size, digest = ASSETS[aid]
            require(row == {"id": aid, "name": name, "bytes": size, "sha256": digest}
                    and type(row["bytes"]) is int, "backup-asset-identity")
            value = read("assets/" + name, size)
            require(len(value) == size and sha(value) == digest, "backup-asset-bytes")
            if name == "SHA256SUMS.txt":
                checksums = value
            seen.add(aid)
        require(seen == set(ASSETS) and checksums is not None, "backup-complete-assets")
        expected_checksums = {name: digest for name, _, digest in ASSETS.values()
                              if name != "SHA256SUMS.txt"}
        actual = {}
        for line in checksums.decode("ascii").splitlines():
            match = re.fullmatch(r"([0-9a-f]{64})  ([A-Za-z0-9._-]+)", line)
            require(match is not None and match[2] not in actual, "backup-checksum-format")
            actual[match[2]] = match[1]
        require(actual == expected_checksums, "backup-checksum-set")
        payload = read("metadata/tag-object.raw", MAX_RECEIPT)
        require(hashlib.sha1(b"tag " + str(len(payload)).encode("ascii") + b"\0" + payload).hexdigest() == OLD_TAG
                and payload.startswith(("object " + OLD_COMMIT + "\ntype commit\ntag " + TAG + "\n").encode("ascii")),
                "backup-raw-tag-object")
        repo = parse_json(read("metadata/repository.json", MAX_RECEIPT))
        release = parse_json(read("metadata/release.json", MAX_RECEIPT))
        commit = parse_json(read("metadata/commit.json", MAX_RECEIPT))
        ref = parse_json(read("metadata/tag-ref.json", MAX_RECEIPT))
        tag = parse_json(read("metadata/tag-object.json", MAX_RECEIPT))
        require(all(type(x) is dict for x in (repo, release, commit, ref, tag)), "backup-metadata-shape")
        require(repo.get("id") == REPOSITORY_ID and same_repository(repo.get("full_name")),
                "backup-repository-identity")
        validate_release(release)
        require("name" in release and (release["name"] is None or type(release["name"]) is str)
                and "body" in release and (release["body"] is None or type(release["body"]) is str)
                and type(release.get("target_commitish")) is str,
                "backup-release-restoration-metadata")
        require(commit.get("sha") == OLD_COMMIT
                and (commit.get("commit", {}).get("tree", {}) or commit.get("tree", {})).get("sha") == OLD_TREE
                and ref.get("ref") == "refs/tags/" + TAG
                and ref.get("object", {}).get("sha") == OLD_TAG
                and ref.get("object", {}).get("type") == "tag"
                and tag.get("sha") == OLD_TAG
                and tag.get("object", {}).get("sha") == OLD_COMMIT
                and tag.get("object", {}).get("type") == "commit"
                and tag.get("tag") == TAG, "backup-tag-metadata")
    return {"archiveSha256": BACKUP_ARCHIVE, "manifestSha256": BACKUP_MANIFEST,
            "archiveBytes": BACKUP_BYTES, "oldAssetCount": len(ASSETS),
            "oldAssetBytesVerified": True, "rawAnnotatedTagVerified": True,
            "restorationMetadataVerified": True}


def old_preflight_expected(source):
    return {"status": "replacement-preflight-read-only", "sourceCommit": source,
            "oldTagObject": OLD_TAG, "oldCommit": OLD_COMMIT, "oldReleaseId": OLD_RELEASE,
            "oldAssetCount": len(ASSETS), "backupManifestSha256": BACKUP_MANIFEST,
            "backupArchiveSha256": BACKUP_ARCHIVE, "backupBytesVerifiedHere": False,
            "signaturesVerifiedHere": False, "publicationAuthorized": False}


def _plan_from_verified(*, preflight, context, signed_raw, verified_signed,
                       trusted_signed_set_sha256, trusted_handoffs, backup,
                       signer_sha256, key_fingerprint, verifier_sha256, fresh_rollback=None):
    """Pure structural binding after caller's actual backup and crypto verification."""
    exact_object(context, {"sourceCommit", "sourceTree", "runId", "runAttempt", "overlaySha256"})
    require(all(type(v) is str for v in context.values())
            and COMMIT.fullmatch(context["sourceCommit"])
            and context["sourceCommit"] != OLD_COMMIT
            and COMMIT.fullmatch(context["sourceTree"])
            and POSITIVE.fullmatch(context["runId"]) and POSITIVE.fullmatch(context["runAttempt"])
            and SHA256.fullmatch(context["overlaySha256"]), "plan-trusted-context")
    expected_preflight = old_preflight_expected(context["sourceCommit"])
    exact_object(preflight, expected_preflight)
    require(all(type(preflight[k]) is type(v) and preflight[k] == v for k,v in expected_preflight.items()), "plan-old-preflight")
    expected_backup = {"archiveSha256": BACKUP_ARCHIVE, "manifestSha256": BACKUP_MANIFEST,
                        "archiveBytes": BACKUP_BYTES, "oldAssetCount": len(ASSETS),
                        "oldAssetBytesVerified": True, "rawAnnotatedTagVerified": True,
                        "restorationMetadataVerified": True}
    if fresh_rollback is not None:
        expected_backup={"archiveSha256":BACKUP_ARCHIVE,"manifestSha256":BACKUP_MANIFEST,
                         "originalExternalBackupBytesVerifiedHere":False}
        require(type(fresh_rollback) is dict and fresh_rollback.get("schema")=="pixh-v101-hosted-fresh-rollback-v1"
                and fresh_rollback.get("sourceCommit")==context["sourceCommit"]
                and fresh_rollback.get("oldTagObject")==OLD_TAG and fresh_rollback.get("oldCommit")==OLD_COMMIT
                and fresh_rollback.get("oldReleaseId")==OLD_RELEASE
                and fresh_rollback.get("oldAssets")==[{"id":aid,"name":name,"bytes":size,"sha256":digest}
                    for aid,(name,size,digest) in sorted(ASSETS.items())]
                and fresh_rollback.get("originalExternalBackupManifestSha256")==BACKUP_MANIFEST
                and fresh_rollback.get("originalExternalBackupArchiveSha256")==BACKUP_ARCHIVE
                and fresh_rollback.get("originalExternalBackupBytesVerifiedHere") is False
                and fresh_rollback.get("freshRollbackBytesVerifiedHere") is True
                and fresh_rollback.get("publicationAuthorized") is False,
                "plan-fresh-rollback-proof")
    exact_object(backup, expected_backup)
    require(all(type(backup[k]) is type(v) and backup[k] == v for k,v in expected_backup.items()), "plan-backup-proof")
    require(type(signed_raw) is bytes and 0 < len(signed_raw) <= MAX_RECEIPT
            and all(type(v) is str and SHA256.fullmatch(v) for v in
                    (trusted_signed_set_sha256, signer_sha256, key_fingerprint, verifier_sha256))
            and sha(signed_raw) == trusted_signed_set_sha256, "plan-signed-set-digest")
    signed = parse_json(signed_raw)
    require(signed == verified_signed, "plan-reverified-signed-set-mismatch")
    fields = {"schema": "pixh-private-signed-set-v1", **context, "version": "1.0.1",
              "signerSha256": signer_sha256, "publicKeyFingerprint": key_fingerprint,
              "verifierSha256": verifier_sha256, "detachedSignaturesVerified": True,
              "trustedDigestOriginVerifiedHere": False, "osCodeSigningVerified": False,
              "automaticUpdaterVerified": False, "publicationAuthorized": False}
    exact_object(signed, set(fields) | {"targets"})
    require(all(type(signed[key]) is type(v) and signed[key] == v for key, v in fields.items()),
            "plan-signed-context")
    rows = signed["targets"]
    require(type(rows) is list and len(rows) == len(TARGETS)
            and type(trusted_handoffs) is dict and set(trusted_handoffs) == set(TARGETS),
            "plan-four-platform-coverage")
    assets, seen = [], set()
    for row in rows:
        exact_object(row, {"target","asset","assetBytes","assetSha256","signature",
                           "signatureBytes","signatureSha256","handoffSha256",
                           "stageReceiptSha256","signedReceiptSha256"})
        target = row["target"]
        require(type(target) is str and target in TARGETS and target not in seen,
                "plan-target-duplicate-or-unknown")
        seen.add(target)
        name = f"Pixh-1.0.1-{target}.{TARGETS[target]}"
        require(row["asset"] == name and row["signature"] == name + ".sig"
                and type(row["assetBytes"]) is int and 0 < row["assetBytes"] <= MAX_ASSET
                and type(row["signatureBytes"]) is int and 0 < row["signatureBytes"] <= 8192
                and all(type(row[k]) is str and SHA256.fullmatch(row[k]) for k in
                        ("assetSha256","signatureSha256","handoffSha256","stageReceiptSha256","signedReceiptSha256"))
                and row["handoffSha256"] == trusted_handoffs[target],
                "plan-asset-identity")
        assets.extend([{"name": name, "bytes": row["assetBytes"], "sha256": row["assetSha256"]},
                       {"name": row["signature"], "bytes": row["signatureBytes"],
                        "sha256": row["signatureSha256"]}])
    require(seen == set(TARGETS), "plan-all-platforms")
    assets.sort(key=lambda a: a["name"])
    sums = "".join(f'{a["sha256"]}  {a["name"]}\n' for a in assets).encode("ascii")
    assets.append({"name": "SHA256SUMS.txt", "bytes": len(sums), "sha256": sha(sums)})
    return {"schema": "pixh-v101-replacement-read-only-plan-v1", **context,
            "version": "1.0.1", "oldReleaseId": OLD_RELEASE, "oldTagObject": OLD_TAG,
            "oldCommit": OLD_COMMIT, "backup": backup,
            **({"freshRollback":fresh_rollback} if fresh_rollback is not None else {}),
            "oldAssets": [{"id": aid, "name": name, "bytes": size, "sha256": digest}
                          for aid,(name,size,digest) in sorted(ASSETS.items())],
            "signedSetSha256": trusted_signed_set_sha256,
            "publicKeyFingerprint": key_fingerprint,
            "newAssets": assets, "checksumFileText": sums.decode("ascii"),
            "manualInstallSameVersionOnly": True, "detachedSignaturesVerified": True,
            "osCodeSigningVerified": False, "automaticUpdaterVerified": False,
            "remoteIdentityReverifiedHere": False, "requiresFreshRemoteRecheck": True,
            "publicationAuthorized": False}


def prepare_plan(*, backup_archive: Path, signed_manifest: Path, signed_root: Path,
                 preflight, context, trusted_signed_set_sha256, trusted_handoffs,
                 signer_sha256, public_key: Path, key_fingerprint, verifier: Path,
                 verifier_sha256):
    """Owner-controlled local bytes only; actual detached verification, no signer."""
    require(not any(k.upper().startswith("TAURI_SIGNING_") or k.upper() == "PIXH_PUBLISH_AGE_IDENTITY"
                    for k in os.environ), "plan-no-secret-environment")
    # Import after the environment guard. The existing verifier independently
    # authenticates all four installers, sidecars and actual stage receipts.
    from signing_handoff import verify_signed_intake
    backup = verify_old_backup_bytes(read_small(backup_archive, BACKUP_BYTES))
    raw = read_small(signed_manifest, MAX_RECEIPT)
    verified = verify_signed_intake(root=signed_root, trusted_digests=trusted_handoffs,
                                    expected_source=context["sourceCommit"],
                                    signer_sha256=signer_sha256, public_key=public_key,
                                    key_fingerprint=key_fingerprint, verifier=verifier,
                                    verifier_sha256=verifier_sha256)
    require(read_small(signed_manifest, MAX_RECEIPT) == raw, "plan-manifest-changed")
    return _plan_from_verified(preflight=preflight, context=context, signed_raw=raw,
                              verified_signed=verified, trusted_signed_set_sha256=trusted_signed_set_sha256,
                              trusted_handoffs=trusted_handoffs, backup=backup,
                              signer_sha256=signer_sha256, key_fingerprint=key_fingerprint,
                              verifier_sha256=verifier_sha256)
