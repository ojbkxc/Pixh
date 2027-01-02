"""Private same-run handoff validation, not transport or publication authority.

The record SHA256 must be obtained independently from the trusted Actions
control plane (exact source/run/attempt/platform successful build job receipt),
NOT merely copied from the downloaded archive or its sibling manifest.
No upload/download, signing-secret access or public replacement is performed.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import sys

from sign_verified_candidate import (MAX_ASSET, MAX_RECEIPT, VERSION,
                                      digest, read_small, validate_stage)
from verify_detached_signature import verify_detached_signature
from release_mode import require_version, VERSIONS

TARGETS = ("windows-x64", "linux-x64", "macos-x64", "macos-arm64")
SCHEMA = "pixh-private-signing-handoff-v1"
SHA = re.compile(r"[0-9a-f]{64}\Z")
COMMIT = re.compile(r"[0-9a-f]{40}\Z")


class HandoffError(ValueError):
    """No valid handoff."""


def require(condition, reason):
    if not condition:
        raise HandoffError(reason)


def canonical(record):
    return (json.dumps(record, sort_keys=True, separators=(",", ":"),
                       ensure_ascii=True) + "\n").encode("ascii")


def owned_directory(path):
    require(path.is_absolute() and path.resolve(strict=True) == path
            and path.is_dir() and not path.is_symlink(), "noncanonical intake directory")


def make_handoff(*, platform, asset, receipt, expected_source, version=VERSION):
    require(not any(name.upper().startswith("TAURI_SIGNING_") for name in os.environ),
            "handoff verification must not inherit signing secrets")
    require(platform in TARGETS and COMMIT.fullmatch(expected_source),
            "invalid reviewed target or source")
    context, name, expected, receipt_hash = validate_stage(receipt, platform, expected_source, version)
    require(context["sourceCommit"] == expected_source and asset.name == name
            and receipt.name == platform + ".receipt.json" and
            digest(asset, MAX_ASSET) == expected and
            hashlib.sha256(read_small(receipt, MAX_RECEIPT)).hexdigest() == receipt_hash,
            "exact local product stage mismatch")
    record = {"schema": SCHEMA, **context, "target": platform, "version": version,
              "asset": name, "assetBytes": expected[0], "assetSha256": expected[1],
              "stageReceipt": receipt.name, "stageReceiptSha256": receipt_hash,
              "handoffAuthorization": False, "publicationAuthorized": False}
    return record


def write_handoff(*, platform, asset, receipt, out, expected_source, version=VERSION):
    record = make_handoff(platform=platform, asset=asset, receipt=receipt,
                          expected_source=expected_source, version=version)
    owned_directory(out.parent)
    require(out.name == platform + ".handoff.json", "unexpected handoff filename")
    raw = canonical(record)
    # Refuse stale/duplicate outputs even when bytes happen to agree.
    with out.open("xb") as stream:
        stream.write(raw)
    require(read_small(out, MAX_RECEIPT) == raw, "handoff readback mismatch")
    # This compact digest line is intended for independently authenticated
    # build-job log retrieval. It is evidence of bytes, not an attestation.
    return {"status": "private-signing-handoff-created", "target": platform,
            "sourceCommit": record["sourceCommit"], "sourceTree": record["sourceTree"],
            "runId": record["runId"], "runAttempt": record["runAttempt"],
            "handoffSha256": hashlib.sha256(raw).hexdigest(),
            "publicationAuthorized": False}


def _verify_intake(*, root, trusted_digests, expected_source, signed, version=VERSION):
    """Return exactly four verified local records before any secret injection.

    trusted_digests must be independently collected by an authorized
    orchestrator. This helper does not authenticate that external input.
    Each platform directory must contain exactly three owned files.
    """
    require_version(version)
    owned_directory(root)
    require(COMMIT.fullmatch(expected_source)
            and type(trusted_digests) is dict and set(trusted_digests) == set(TARGETS)
            and all(isinstance(x, str) and SHA.fullmatch(x) for x in trusted_digests.values())
            and len(set(trusted_digests.values())) == len(TARGETS),
            "trusted all-target handoff digests required")
    require({p.name for p in root.iterdir()} == set(TARGETS),
            "unexpected intake targets")
    records = []
    baseline = None
    for target in TARGETS:
        directory = root / target
        owned_directory(directory)
        path = directory / (target + ".handoff.json")
        raw = read_small(path, MAX_RECEIPT)
        require(hashlib.sha256(raw).hexdigest() == trusted_digests[target],
                "handoff digest does not match trusted build record")
        record = json.loads(raw)
        require(type(record) is dict and record.get("schema") == SCHEMA
                and record.get("target") == target and raw == canonical(record)
                and record.get("stageReceipt") == target + ".receipt.json",
                "invalid handoff record")
        name = record.get("asset")
        require(isinstance(name, str) and name == Path(name).name
                and re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]{0,199}", name),
                "invalid asset basename")
        expected_files = {name, target + ".receipt.json", target + ".handoff.json"}
        if signed:
            expected_files.update({name + ".sig", target + ".signed.json"})
        require({p.name for p in directory.iterdir()} == expected_files,
                "unexpected handoff files")
        actual = make_handoff(platform=target, asset=directory / name,
                              receipt=directory / (target + ".receipt.json"),
                              expected_source=expected_source, version=version)
        require(actual == record, "handoff product stage mismatch")
        run = tuple(actual[key] for key in ("sourceCommit", "sourceTree", "runId", "runAttempt", "overlaySha256"))
        if baseline is None:
            baseline = run
        require(run == baseline, "cross-run or source handoff")
        records.append(record)
    return {"schema": "pixh-private-signing-intake-v1",
            "sourceCommit": expected_source, "targets": records,
            "trustedDigestOriginVerifiedHere": False,
            "signaturesVerifiedHere": False, "publicationAuthorized": False}


def verify_unsigned_intake(*, root, trusted_digests, expected_source, version=VERSION):
    return _verify_intake(root=root, trusted_digests=trusted_digests,
                          expected_source=expected_source, signed=False, version=version)


def verify_signed_intake(*, root, trusted_digests, expected_source, signer_sha256,
                         public_key, key_fingerprint, verifier, verifier_sha256, version=VERSION):
    """Reverify all four detached sidecars from local final bytes, no key."""
    require(not any(name.upper().startswith("TAURI_SIGNING_") for name in os.environ),
            "signed aggregate verifier must not inherit signing secrets")
    require(all(isinstance(x, str) and SHA.fullmatch(x)
                for x in (signer_sha256, key_fingerprint, verifier_sha256)),
            "approved signer/verifier/key digests required")
    intake = _verify_intake(root=root, trusted_digests=trusted_digests,
                            expected_source=expected_source, signed=True, version=version)
    signed_records = []
    for record in intake["targets"]:
        target, name = record["target"], record["asset"]
        directory = root / target
        path = directory / (target + ".signed.json")
        raw = read_small(path, MAX_RECEIPT)
        receipt = json.loads(raw)
        context = {key: record[key] for key in (
            "sourceCommit", "sourceTree", "runId", "runAttempt", "overlaySha256")}
        expected = {"schema": "pixh-private-detached-signing-v1", **context,
                    "target": target, "version": version,
                    "stageReceiptSha256": record["stageReceiptSha256"],
                    "asset": name, "assetBytes": record["assetBytes"],
                    "assetSha256": record["assetSha256"], "signature": name + ".sig",
                    "signerVersion": "2.12.1", "signerSha256": signer_sha256,
                    "osCodeSigningVerified": False, "automaticUpdaterVerified": False,
                    "publicationAuthorized": False}
        require(type(receipt) is dict and
                set(receipt) == set(expected) | {"signatureBytes", "signatureSha256", "verification"}
                and all(type(receipt[key]) is type(value) and receipt[key] == value
                        for key, value in expected.items()), "signed receipt mismatch")
        signature = directory / (name + ".sig")
        sig = read_small(signature, 8192)
        sig_sha = hashlib.sha256(sig).hexdigest()
        require(type(receipt["signatureBytes"]) is int and receipt["signatureBytes"] == len(sig)
                and receipt["signatureSha256"] == sig_sha, "signed sidecar mismatch")
        proof = verify_detached_signature(
            asset=directory / name, signature=signature, public_key=public_key,
            verifier=verifier, expected_basename=name,
            expected_asset_sha256=record["assetSha256"],
            expected_key_fingerprint=key_fingerprint,
            expected_verifier_sha256=verifier_sha256, version=version)
        require(type(proof) is dict and proof == receipt["verification"]
                and proof.get("schema") == "pixh-tauri-detached-signature-v1"
                and proof.get("version") == version and proof.get("asset") == name
                and proof.get("assetSha256") == record["assetSha256"]
                and proof.get("signatureSha256") == sig_sha
                and proof.get("publicKeyFingerprint") == key_fingerprint
                and proof.get("verifierSha256") == verifier_sha256
                and proof.get("detachedSignatureVerified") is True
                and proof.get("osCodeSigningVerified") is False
                and proof.get("automaticUpdaterVerified") is False
                and proof.get("publicationAuthorized") is False
                and read_small(path, MAX_RECEIPT) == raw
                and read_small(signature, 8192) == sig,
                "signed receipt cryptographic verification mismatch")
        signed_records.append({"target": target, "asset": name,
            "assetBytes": record["assetBytes"], "assetSha256": record["assetSha256"],
            "signature": signature.name, "signatureBytes": len(sig), "signatureSha256": sig_sha,
            "handoffSha256": trusted_digests[target],
            "stageReceiptSha256": record["stageReceiptSha256"],
            "signedReceiptSha256": hashlib.sha256(raw).hexdigest()})
    # Check complete exact stage again after all crypto steps before issuing
    # aggregate evidence; this still assumes exclusive owned local custody.
    require(_verify_intake(root=root, trusted_digests=trusted_digests,
                           expected_source=expected_source, signed=True, version=version) == intake,
            "intake changed during signed verification")
    for signed_record in signed_records:
        directory = root / signed_record["target"]
        require(digest(directory / signed_record["signature"], 8192) ==
                (signed_record["signatureBytes"], signed_record["signatureSha256"])
                and hashlib.sha256(read_small(directory / (signed_record["target"] + ".signed.json"),
                                              MAX_RECEIPT)).hexdigest() == signed_record["signedReceiptSha256"],
                "signed inputs changed during aggregate verification")
    return {"schema": "pixh-private-signed-set-v1", **context, "version": version,
            "signerSha256": signer_sha256, "publicKeyFingerprint": key_fingerprint,
            "verifierSha256": verifier_sha256, "targets": signed_records,
            "detachedSignaturesVerified": True, "trustedDigestOriginVerifiedHere": False,
            "osCodeSigningVerified": False, "automaticUpdaterVerified": False,
            "publicationAuthorized": False}


def main():
    p = argparse.ArgumentParser(description=__doc__)
    modes = p.add_subparsers(dest="mode", required=True)
    create = modes.add_parser("create")
    create.add_argument("--platform", required=True, choices=TARGETS)
    create.add_argument("--asset", required=True, type=Path)
    create.add_argument("--receipt", required=True, type=Path)
    create.add_argument("--out", required=True, type=Path)
    create.add_argument("--expected-source", required=True)
    intake = modes.add_parser("verify-intake")
    intake.add_argument("--root", required=True, type=Path)
    intake.add_argument("--trusted-digests-json", required=True, type=Path)
    intake.add_argument("--expected-source", required=True)
    signed = modes.add_parser("verify-signed")
    signed.add_argument("--root", required=True, type=Path)
    signed.add_argument("--trusted-digests-json", required=True, type=Path)
    signed.add_argument("--expected-source", required=True)
    signed.add_argument("--signer-sha256", required=True)
    signed.add_argument("--public-key", required=True, type=Path)
    signed.add_argument("--key-fingerprint", required=True)
    signed.add_argument("--verifier", required=True, type=Path)
    signed.add_argument("--verifier-sha256", required=True)
    for mode in (create,intake,signed):
        mode.add_argument("--version", choices=VERSIONS, default=VERSION)
    args = p.parse_args()
    try:
        if args.mode == "create":
            result = write_handoff(platform=args.platform, asset=args.asset, receipt=args.receipt,
                                   out=args.out, expected_source=args.expected_source, version=args.version)
        else:
            # Must be independent protected control-plane evidence, outside
            # the downloaded intake. Equality alone cannot authenticate it.
            require(not args.trusted_digests_json.is_relative_to(args.root),
                    "digest authority must not originate inside intake")
            expected = json.loads(read_small(args.trusted_digests_json, MAX_RECEIPT))
            common = dict(root=args.root, trusted_digests=expected,
                          expected_source=args.expected_source, version=args.version)
            if args.mode == "verify-signed":
                result = verify_signed_intake(**common, signer_sha256=args.signer_sha256,
                    public_key=args.public_key, key_fingerprint=args.key_fingerprint,
                    verifier=args.verifier, verifier_sha256=args.verifier_sha256)
            else:
                result = verify_unsigned_intake(**common)
        if args.mode == "verify-signed" and args.version == "1.0.3":
            # New release proofs bind the exact bytes, not merely an equal
            # JSON object. Bypass text newline conversion and emit one LF.
            sys.stdout.buffer.write(canonical(result))
        else:
            print(json.dumps(result, sort_keys=True))
    except Exception:
        print("Private signing handoff verification failed.", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
