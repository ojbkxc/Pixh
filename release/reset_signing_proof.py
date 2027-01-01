"""Fresh reset signing-intake and independent final-byte proof.

Not an Actions, decrypt, signing or publication entrypoint. The caller must
authenticate the separate candidate collection/selection and protected owner
approval. This module verifies real local stage bytes after a future decrypt,
using the original producer attempt per target, never the signer's attempt.
It deliberately cannot enter the legacy v1.0.1 replacement/v1.0.2 signer.
"""
from __future__ import annotations

from pathlib import Path
import hashlib
import os
import re

from actions_ciphertext_intake import strict_json
from private_candidate import command
from export_unsigned_release import load_identity
from product_build_policy import resolve_product_policy, verified_overlay
from reset_candidate_policy import (INTENT, VERSION, REPO_ID, WORKFLOW_PATH, canonical, sha,
    matches, require, OID, SHA, ID, validate_baseline, pinned_baseline, no_secret_env)
from reset_candidate_selection import (SCHEMA as SELECTION_SCHEMA, AGE_PINS, positive,
    MAX_TARGET, MAX_CIPHER, MAX_ARCHIVE, UTC_TIMESTAMP)
from reset_encrypted_target import make_handoff
from signing_handoff import owned_directory
from sign_verified_candidate import (digest, read_small, MAX_RECEIPT, MAX_SIGNATURE,
    secret_free_verifier_environment)
from verify_detached_signature import verify_detached_signature
from target_policy import RUNNERS, ARTIFACT_EXTENSIONS

INTAKE_SCHEMA="pixh-reset-signing-intake-v1"
SIGNED_RECEIPT_SCHEMA="pixh-reset-private-detached-signing-v1"
SIGNED_SET_SCHEMA="pixh-reset-private-signed-set-v1"
MAX_SELECTION=32*1024
SUMS="SHA256SUMS.txt"


def read_canonical(path,limit):
    raw=read_small(path,limit)
    obj=strict_json(raw)
    require(type(obj) is dict and raw==canonical(obj),"reset-proof-canonical")
    return raw,obj


def read_selection(path,expected_sha):
    raw,obj=read_canonical(path,MAX_SELECTION)
    require(matches(SHA,expected_sha) and sha(raw)==expected_sha,"reset-proof-selection-pin")
    require(set(obj)=={"schema","repositoryId","workflow","sourceCommit","sourceTree",
                "overlaySha256","runId","baselineSha256","recipientSha256","intent","version",
                "features","initialVerifyJobId","targets","ciphertextBytesVerifiedHere","publicationAuthorized"}
            and obj["schema"]==SELECTION_SCHEMA and obj["repositoryId"]==REPO_ID
            and type(obj["repositoryId"]) is int and obj["workflow"]==WORKFLOW_PATH
            and obj["intent"]==INTENT and obj["version"]==VERSION
            and obj["features"]==resolve_product_policy(VERSION,INTENT).features
            and all(matches(OID,obj[k]) for k in ("sourceCommit","sourceTree"))
            and obj["sourceCommit"] not in {r["sourceCommit"] for r in pinned_baseline()["releases"]}
            and all(matches(SHA,obj[k]) for k in ("overlaySha256","baselineSha256","recipientSha256"))
            and obj["baselineSha256"]==sha(canonical(pinned_baseline()))
            and matches(ID,obj["runId"]) and positive(obj["initialVerifyJobId"])
            and obj["ciphertextBytesVerifiedHere"] is False and obj["publicationAuthorized"] is False,
            "reset-proof-selection-shape")
    rows=obj["targets"]
    require(type(rows) is list and len(rows)==len(RUNNERS),"reset-proof-targets")
    expected_keys={"target","runAttempt","jobId","envelopeStep","recordStep","artifactId",
                   "artifactName","artifactBytes","artifactSha256","envelopeSha256","handoffSha256",
                   "stageReceiptSha256","assetSha256","assetBytes","nativeSha256","ciphertextSha256",
                   "ciphertextBytes","ageSha256","expiresAt"}
    for row,target in zip(rows,sorted(RUNNERS)):
        require(type(row) is dict and set(row)==expected_keys and row["target"]==target
                and matches(ID,row["runAttempt"]) and int(row["runAttempt"])<=30
                and all(positive(row[k]) for k in ("jobId","artifactId","envelopeStep","recordStep",
                                                  "artifactBytes","assetBytes","ciphertextBytes"))
                and row["envelopeStep"]<row["recordStep"]
                and row["assetBytes"]<=MAX_TARGET and row["assetBytes"]<row["ciphertextBytes"]<=MAX_CIPHER
                and row["artifactBytes"]<=MAX_ARCHIVE
                and row["artifactName"]==f"pixh-reset-encrypted-v{VERSION}-{obj['runId']}-{row['runAttempt']}-{target}"
                and all(matches(SHA,row[k]) for k in ("artifactSha256","envelopeSha256","handoffSha256",
                           "stageReceiptSha256","assetSha256","nativeSha256","ciphertextSha256"))
                and row["ageSha256"]==AGE_PINS[target]
                and type(row["expiresAt"]) is str and UTC_TIMESTAMP.fullmatch(row["expiresAt"]),
                "reset-proof-target-row")
    require(len({r["jobId"] for r in rows})==len(rows)
            and obj["initialVerifyJobId"] not in {r["jobId"] for r in rows}
            and len({r["artifactId"] for r in rows})==len(rows)
            and len({r["handoffSha256"] for r in rows})==len(rows),"reset-proof-selection-duplicate")
    return obj


def source_identity(root,selection,*,git=command):
    """Actual immutable source checkout, not the current signer workflow SHA."""
    owned_directory(root)
    require(git("git","rev-parse","HEAD","HEAD^{tree}",cwd=root).decode().split()==
            [selection["sourceCommit"],selection["sourceTree"]]
            and not git("git","status","--porcelain","--untracked-files=no",cwd=root),
            "reset-proof-source")
    identity=load_identity(root)
    tracked_identity=strict_json(git("git","show","HEAD:release/identity.json",cwd=root))
    require(identity==tracked_identity and identity["version"]==VERSION,"reset-proof-source-version")
    policy=resolve_product_policy(VERSION,INTENT)
    _,overlay_sha=verified_overlay(policy,read_small(root/policy.overlay,4096),
                      git("git","show","HEAD:"+policy.overlay,cwd=root))
    require(overlay_sha==selection["overlaySha256"],"reset-proof-source-overlay")
    return identity


def backup_bindings(baseline):
    # Only external, separately verified backup identities are bound here.
    # Future executor must re-read the actual owner-held backups independently.
    return [{"tag":r["tag"],"releaseId":r["releaseId"],"tagObjectSha":r["tagObjectSha"],
             "backupArchiveSha256":r["backupArchiveSha256"],
             "backupManifestSha256":r["backupManifestSha256"]}
            for r in baseline["releases"]]


def load_authority(selection_path,expected_selection_sha,baseline_path,expected_baseline_sha,
                   collection_receipt_path,expected_collection_sha,source_root,intake):
    no_secret_env(os.environ)
    owned_directory(intake)
    # The reviewed plan/hash and baseline evidence must originate outside
    # the decrypted/downloaded installer tree itself.
    for path in (selection_path,baseline_path,collection_receipt_path):
        require(path.is_absolute() and not path.is_relative_to(intake),
                "reset-proof-external-authority")
    selected=read_selection(selection_path,expected_selection_sha)
    raw=read_small(baseline_path,MAX_SELECTION)
    baseline=validate_baseline(raw,expected_baseline_sha)
    require(selected["baselineSha256"]==expected_baseline_sha,"reset-proof-baseline-binding")
    collection_raw,collection=read_canonical(collection_receipt_path,4096)
    require(matches(SHA,expected_collection_sha) and sha(collection_raw)==expected_collection_sha
            and set(collection)=={"schema","selectionSha256","planSha256","ciphertextCount",
                                 "ciphertextBytesVerified","decrypted","signed","publicationAuthorized"}
            and collection["schema"]=="pixh-reset-ciphertext-collection-v1"
            and collection["selectionSha256"]==expected_selection_sha
            and matches(SHA,collection["planSha256"]) and type(collection["ciphertextCount"]) is int
            and collection["ciphertextCount"]==4 and collection["ciphertextBytesVerified"] is True
            and collection["decrypted"] is False and collection["signed"] is False
            and collection["publicationAuthorized"] is False,"reset-proof-collection-binding")
    identity=source_identity(source_root,selected)
    return selected,baseline,collection,identity


def producer_context(selected,row):
    return {**{k:selected[k] for k in ("sourceCommit","sourceTree","overlaySha256","runId",
             "baselineSha256","recipientSha256","features","intent","version")},
            "runAttempt":row["runAttempt"],"target":row["target"]}


def verify_target(intake,identity,selected,row,*,signed):
    target=row["target"];directory=intake/target
    owned_directory(directory)
    name=f"Pixh-{VERSION}-{target}.{ARTIFACT_EXTENSIONS[target]}"
    asset=directory/name;receipt=directory/(target+".receipt.json")
    handoff_file=directory/(target+".handoff.json")
    members={name,receipt.name,handoff_file.name}
    if signed:members.update({name+".sig",target+".signed.json"})
    require({p.name for p in directory.iterdir()}==members,"reset-proof-target-members")
    handoff=make_handoff(producer_context(selected,row),asset,receipt,identity=identity)
    handoff_raw=read_small(handoff_file,MAX_RECEIPT)
    require(handoff_raw==canonical(handoff) and sha(handoff_raw)==row["handoffSha256"]
            and all(handoff[k]==row[k] for k in ("assetBytes","assetSha256","nativeSha256","stageReceiptSha256")),
            "reset-proof-handoff-binding")
    return handoff


def intake_records(intake,selected,identity,*,signed):
    owned_directory(intake)
    require({p.name for p in intake.iterdir()}==set(RUNNERS),"reset-proof-intake-targets")
    return [verify_target(intake,identity,selected,row,signed=signed) for row in selected["targets"]]


def verify_unsigned_intake(*,intake,selection_path,expected_selection_sha,baseline_path,expected_baseline_sha,
                           collection_receipt_path,expected_collection_sha,source_root):
    selected,baseline,collection,identity=load_authority(selection_path,expected_selection_sha,
                           baseline_path,expected_baseline_sha,collection_receipt_path,expected_collection_sha,
                           source_root,intake)
    records=intake_records(intake,selected,identity,signed=False)
    require(source_identity(source_root,selected)==identity,"reset-proof-source-changed")
    require(sha(read_small(selection_path,MAX_SELECTION))==expected_selection_sha
            and sha(read_small(baseline_path,MAX_SELECTION))==expected_baseline_sha
            and sha(read_small(collection_receipt_path,4096))==expected_collection_sha,
            "reset-proof-authority-changed")
    return {"schema":INTAKE_SCHEMA,"selectionSha256":expected_selection_sha,
            "collectionReceiptSha256":expected_collection_sha,"collectionPlanSha256":collection["planSha256"],
            "baselineSha256":expected_baseline_sha,"backupBindings":backup_bindings(baseline),
            **{k:selected[k] for k in ("sourceCommit","sourceTree","overlaySha256","runId",
                                      "intent","version","recipientSha256","features")},
            "targets":records,"installedReceiptsBound":True,
            "backupBytesVerifiedHere":False,"signatureVerificationPerformedHere":False,
            "publicationAuthorized":False}


def expected_signed_receipt(*,selected,row,handoff,selection_sha,collection_sha,signer_sha,key_fingerprint,
                            verifier_sha,signature_bytes,signature_sha,proof):
    """Construct the exact reset-specific sidecar receipt, not a signing grant."""
    name=handoff["asset"]
    require(all(matches(SHA,k) for k in (selection_sha,collection_sha,signer_sha,key_fingerprint,verifier_sha,signature_sha))
            and positive(signature_bytes) and signature_bytes<=MAX_SIGNATURE,"reset-proof-signer-policy")
    require(type(proof) is dict and set(proof)=={"schema","asset","version","assetSha256",
                    "signatureSha256","publicKeyFingerprint","verifierVersion","verifierSha256",
                    "trustedComment","detachedSignatureVerified","osCodeSigningVerified",
                    "automaticUpdaterVerified","publicationAuthorized"}
            and proof["schema"]=="pixh-tauri-detached-signature-v1" and proof["asset"]==name
            and proof["version"]==VERSION and proof["assetSha256"]==handoff["assetSha256"]
            and proof["signatureSha256"]==signature_sha and proof["publicKeyFingerprint"]==key_fingerprint
            and proof["verifierVersion"]=="0.12" and proof["verifierSha256"]==verifier_sha
            and type(proof["trustedComment"]) is str
            and re.fullmatch(r"timestamp:[1-9][0-9]{0,19}\tfile:"+re.escape(name)+r"\tversion:1\.0\.1",
                             proof["trustedComment"])
            and int(proof["trustedComment"].split("\t",1)[0].removeprefix("timestamp:")) <= (1 << 64)-1
            and proof["detachedSignatureVerified"] is True and proof["osCodeSigningVerified"] is False
            and proof["automaticUpdaterVerified"] is False and proof["publicationAuthorized"] is False,
            "reset-proof-detached-receipt")
    return {"schema":SIGNED_RECEIPT_SCHEMA,**producer_context(selected,row),
            "selectionSha256":selection_sha,"collectionReceiptSha256":collection_sha,
            "handoffSha256":row["handoffSha256"],
            "stageReceiptSha256":handoff["stageReceiptSha256"],"nativeSha256":handoff["nativeSha256"],
            "asset":name,"assetBytes":handoff["assetBytes"],"assetSha256":handoff["assetSha256"],
            "signature":name+".sig","signatureBytes":signature_bytes,"signatureSha256":signature_sha,
            "signerVersion":"2.12.1","signerSha256":signer_sha,"verification":proof,
            "osCodeSigningVerified":False,"automaticUpdaterVerified":False,"publicationAuthorized":False}


def verify_signed_intake(*,intake,selection_path,expected_selection_sha,baseline_path,expected_baseline_sha,
                         collection_receipt_path,expected_collection_sha,source_root,
                         signer_sha256,public_key,key_fingerprint,verifier,verifier_sha256):
    """Independently reauthenticate all four signature bytes, no signing key.

    Output is a canonical proof manifest and exact checksum bytes to be bound
    into a future encrypted publishing handoff, not public-ready custody.
    """
    selected,baseline,collection,identity=load_authority(selection_path,expected_selection_sha,
                           baseline_path,expected_baseline_sha,collection_receipt_path,expected_collection_sha,
                           source_root,intake)
    records=intake_records(intake,selected,identity,signed=True)
    signed=[];sums={}
    for row,handoff in zip(selected["targets"],records):
        directory=intake/row["target"];name=handoff["asset"]
        sig=directory/(name+".sig")
        signature_bytes,signature_sha=digest(sig,MAX_SIGNATURE)
        raw,receipt=read_canonical(directory/(row["target"]+".signed.json"),MAX_RECEIPT)
        # Existing pinned verifier authenticates the exact asset and trusted
        # filename/version comment, using a separately approved public key.
        with secret_free_verifier_environment():
            proof=verify_detached_signature(asset=directory/name,signature=sig,
                  public_key=public_key,verifier=verifier,expected_basename=name,
                  expected_asset_sha256=handoff["assetSha256"],expected_key_fingerprint=key_fingerprint,
                  expected_verifier_sha256=verifier_sha256,version=VERSION)
        expected=expected_signed_receipt(selected=selected,row=row,handoff=handoff,
            selection_sha=expected_selection_sha,collection_sha=expected_collection_sha,
            signer_sha=signer_sha256,key_fingerprint=key_fingerprint,
            verifier_sha=verifier_sha256,signature_bytes=signature_bytes,signature_sha=signature_sha,proof=proof)
        require(raw==canonical(expected),"reset-proof-signed-receipt")
        signed.append({"target":row["target"],"runAttempt":row["runAttempt"],"jobId":row["jobId"],
            "artifactId":row["artifactId"],"asset":name,"assetBytes":handoff["assetBytes"],
            "assetSha256":handoff["assetSha256"],"signature":sig.name,"signatureBytes":signature_bytes,
            "signatureSha256":signature_sha,"nativeSha256":handoff["nativeSha256"],
            "handoffSha256":row["handoffSha256"],"stageReceiptSha256":handoff["stageReceiptSha256"],
            "signedReceiptSha256":sha(raw)})
        sums[name]=handoff["assetSha256"];sums[sig.name]=signature_sha
    require(intake_records(intake,selected,identity,signed=True)==records
            and source_identity(source_root,selected)==identity,"reset-proof-final-source")
    for r in signed:
        directory=intake/r["target"]
        require(digest(directory/r["signature"],MAX_SIGNATURE)==(r["signatureBytes"],r["signatureSha256"])
                and sha(read_small(directory/(r["target"]+".signed.json"),MAX_RECEIPT))==r["signedReceiptSha256"],
                "reset-proof-final-signature")
    checksum="".join(f"{sums[name]}  {name}\n" for name in sorted(sums)).encode("ascii")
    manifest={"schema":SIGNED_SET_SCHEMA,"selectionSha256":expected_selection_sha,
        "collectionReceiptSha256":expected_collection_sha,"collectionPlanSha256":collection["planSha256"],
        "baselineSha256":expected_baseline_sha,"backupBindings":backup_bindings(baseline),
        **{k:selected[k] for k in ("sourceCommit","sourceTree","overlaySha256","runId","intent",
                                   "version","recipientSha256","features")},
        "signerSha256":signer_sha256,"publicKeyFingerprint":key_fingerprint,"verifierSha256":verifier_sha256,
        "targets":signed,"checksum":{"name":SUMS,"bytes":len(checksum),"sha256":sha(checksum)},
        "detachedSignaturesVerified":True,"installedReceiptsBound":True,"backupBytesVerifiedHere":False,
        "osCodeSigningVerified":False,"automaticUpdaterVerified":False,"publicationAuthorized":False}
    # Both authoritative local evidence files must remain identical across proof.
    require(sha(read_small(selection_path,MAX_SELECTION))==expected_selection_sha
            and sha(read_small(baseline_path,MAX_SELECTION))==expected_baseline_sha
            and sha(read_small(collection_receipt_path,4096))==expected_collection_sha,
            "reset-proof-authority-changed")
    return canonical(manifest),checksum


def verify_final_set(*,approved_signed_set,expected_signed_set_sha,checksum_file,**kwargs):
    """Read-only independent consumer verifies exact approved final proof bytes.

    This is a later protected consumer's local verification; it grants no
    publishing or cutover authority and does not upload the checksum file.
    """
    raw=read_small(approved_signed_set,MAX_SELECTION)
    require(matches(SHA,expected_signed_set_sha) and sha(raw)==expected_signed_set_sha,
            "reset-proof-approved-signed-set")
    checksum=read_small(checksum_file,4096)
    regenerated,expected_checksum=verify_signed_intake(**kwargs)
    require(raw==regenerated and checksum==expected_checksum
            and read_small(approved_signed_set,MAX_SELECTION)==raw
            and read_small(checksum_file,4096)==checksum,"reset-proof-final-set-readback")
    return {"schema":"pixh-reset-independent-signed-set-readback-v1",
            "signedSetSha256":expected_signed_set_sha,"checksumSha256":sha(checksum),
            "detachedSignaturesVerified":True,"assetCount":9,"backupBytesVerifiedHere":False,
            "publicationAuthorized":False}
