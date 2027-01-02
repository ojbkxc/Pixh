"""Protected publisher intake: exact signed ciphertext, no public mutation.

The caller must first authenticate the exact signer job, log markers and
immutable ciphertext artifact from this same workflow run/attempt. This
module never uploads, signs, changes refs or claims publication authority.
"""
from __future__ import annotations

import hashlib
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

from encrypted_handoff import (AGE_VERSION, SCHEMA, IDENTITY, MAX_INFO,
                               MAX_SIGNED, EXTRA_CIPHER, MAX_TARGET,
                               age_env, check_age, no_signing_env,
                               strict_json, unpack_exact)
from signing_handoff import owned_directory, canonical, verify_signed_intake
from sign_verified_candidate import digest, read_small
from release_mode import require_version, installer_name

PUBLISH_IDENTITY = "PIXH_PUBLISH_AGE_IDENTITY"
INTAKE_IDENTITY = "PIXH_HANDOFF_AGE_IDENTITY"
SIGNED_CIPHER = "pixh-v1.0.1-signed.age"
SIGNED_MANIFEST = "signed-set.json"
TARGET_EXT = {"windows-x64":"exe","linux-x64":"deb","macos-x64":"dmg","macos-arm64":"dmg"}
SHA = re.compile(r"[0-9a-f]{64}\Z")
COMMIT = re.compile(r"[0-9a-f]{40}\Z")
POSITIVE = re.compile(r"[1-9][0-9]{0,19}\Z")
CONTEXT = {"sourceCommit","sourceTree","runId","runAttempt","overlaySha256"}


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def signed_cipher(version):
    require_version(version)
    return f"pixh-v{version}-signed.age"


def exact_context(context):
    require(type(context) is dict and set(context) == CONTEXT
            and all(type(v) is str for v in context.values())
            and COMMIT.fullmatch(context["sourceCommit"]) and COMMIT.fullmatch(context["sourceTree"])
            and POSITIVE.fullmatch(context["runId"]) and POSITIVE.fullmatch(context["runAttempt"])
            and SHA.fullmatch(context["overlaySha256"]), "publisher-context")


def validate_signed_envelope(envelope, context, *, recipient_sha256, encrypt_age_sha256,
                             version="1.0.1"):
    exact_context(context)
    keys = CONTEXT | {"schema","phase","signedSetSha256","ciphertext","ciphertextBytes",
                       "ciphertextSha256","recipientSha256","ageVersion","ageSha256","publicationAuthorized"}
    require(type(envelope) is dict and set(envelope) == keys
            and all(envelope[k] == context[k] for k in CONTEXT)
            and envelope["schema"] == SCHEMA and envelope["phase"] == "signed-set"
            and envelope["ciphertext"] == signed_cipher(version)
            and envelope["ageVersion"] == AGE_VERSION and envelope["publicationAuthorized"] is False
            and type(envelope["ciphertextBytes"]) is int
            and 0 < envelope["ciphertextBytes"] <= MAX_SIGNED + EXTRA_CIPHER
            and all(type(envelope[k]) is str and SHA.fullmatch(envelope[k])
                    for k in ("signedSetSha256","ciphertextSha256","recipientSha256","ageSha256"))
            and envelope["recipientSha256"] == recipient_sha256
            and envelope["ageSha256"] == encrypt_age_sha256,
            "publisher-signed-envelope")
    return envelope


def validate_artifact_marker(marker, envelope, context, *, version="1.0.1"):
    expected = {k:context[k] for k in ("sourceCommit","sourceTree","runId","runAttempt")}
    signed_cipher(version)  # Refuse an unreviewed version before deriving names.
    name = f"pixh-signed-encrypted-v{version}-{context['runId']}-{context['runAttempt']}"
    require(type(marker) is dict and set(marker) == set(expected) | {
                "schema","artifactName","artifactId","artifactSha256","envelopeSha256","publicationAuthorized"}
            and all(marker[k] == v for k,v in expected.items())
            and marker["schema"] == "pixh-signed-encrypted-actions-artifact-v1"
            and marker["artifactName"] == name
            and type(marker["artifactId"]) is int and marker["artifactId"] > 0
            and type(marker["artifactSha256"]) is str and SHA.fullmatch(marker["artifactSha256"])
            and marker["envelopeSha256"] == hashlib.sha256(canonical(envelope)).hexdigest()
            and marker["publicationAuthorized"] is False, "publisher-artifact-marker")
    return marker


def expected_members(version="1.0.1"):
    signed_cipher(version)
    names = {SIGNED_MANIFEST}
    for target in TARGET_EXT:
        asset = installer_name(version,target)
        names.update(target + "/" + leaf for leaf in
                     (asset, asset + ".sig", target + ".receipt.json",
                      target + ".handoff.json", target + ".signed.json"))
    return names


def _verify_plaintext(root, manifest, envelope, context, trusted_handoffs,
                      signer_sha256, public_key, key_fingerprint, verifier, verifier_sha256,
                      version="1.0.1"):
    raw = read_small(manifest, MAX_INFO)
    require(hashlib.sha256(raw).hexdigest() == envelope["signedSetSha256"],
            "publisher-signed-set-hash")
    parsed = strict_json(raw)
    if version == "1.0.4":
        require(raw == canonical(parsed), "publisher-signed-set-canonical")
    verified = verify_signed_intake(root=root, trusted_digests=trusted_handoffs,
        expected_source=context["sourceCommit"], signer_sha256=signer_sha256,
        public_key=public_key, key_fingerprint=key_fingerprint, verifier=verifier,
        verifier_sha256=verifier_sha256, version=version)
    require(type(verified) is dict and verified.get("version") == version
            and all(verified.get(k) == context[k] for k in CONTEXT)
            and verified.get("detachedSignaturesVerified") is True
            and verified.get("osCodeSigningVerified") is False
            and verified.get("automaticUpdaterVerified") is False
            and verified.get("publicationAuthorized") is False
            and parsed == verified and read_small(manifest, MAX_INFO) == raw,
            "publisher-final-plaintext-verification")
    return verified


def decrypt_signed_candidate(*, envelope, context, ciphertext: Path, destination: Path,
                            recipient_sha256, encrypt_age_sha256, intake_recipient_sha256,
                            age: Path, age_sha256, trusted_handoffs,
                            signer_sha256, public_key: Path, key_fingerprint,
                            verifier: Path, verifier_sha256, version="1.0.1"):
    """Native PQ key only in stdin. No signing secret, key argv/file or public output."""
    no_signing_env()
    require(not any(k.upper() == INTAKE_IDENTITY for k in os.environ),
            "publisher-must-not-inherit-intake-key")
    require(SHA.fullmatch(intake_recipient_sha256) and recipient_sha256 != intake_recipient_sha256,
            "publisher-recipient-must-be-distinct")
    envelope = validate_signed_envelope(envelope, context,
        recipient_sha256=recipient_sha256, encrypt_age_sha256=encrypt_age_sha256, version=version)
    require(ciphertext.name == signed_cipher(version) and
            digest(ciphertext, MAX_SIGNED + EXTRA_CIPHER) ==
            (envelope["ciphertextBytes"],envelope["ciphertextSha256"]),
            "publisher-ciphertext-digest")
    owned_directory(destination.parent)
    require(not os.path.lexists(destination), "publisher-destination-exists")
    # Pop the publishing identity before any age version/verification child.
    identity = os.environ.pop(PUBLISH_IDENTITY, "")
    require(not any(k.upper() == PUBLISH_IDENTITY for k in os.environ)
            and IDENTITY.fullmatch(identity), "native-pq-publisher-identity-required")
    try:
        age_before=check_age(age,age_sha256)
        with tempfile.TemporaryDirectory(prefix="pixh-publish-decrypt-",dir=destination.parent) as scratch:
            work=Path(scratch).resolve()
            archive=work/"payload.zip"
            try:
                result=subprocess.run([str(age),"-d","-i","-","-o",str(archive),str(ciphertext)],
                    cwd=work,env=age_env(),input=(identity+"\n").encode("ascii"),
                    stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,check=False,timeout=180)
            finally:
                identity=""
            require(result.returncode == 0 and digest(age,MAX_TARGET)==age_before
                    and digest(ciphertext,MAX_SIGNED+EXTRA_CIPHER)==
                    (envelope["ciphertextBytes"],envelope["ciphertextSha256"]), "publisher-decryption-failed")
            plain=work/"plain"
            plain.mkdir(mode=0o700)
            unpack_exact(archive,expected_members(version),plain,MAX_SIGNED)
            target_root=work/"targets"
            target_root.mkdir(mode=0o700)
            for target in sorted(TARGET_EXT):
                (plain/target).rename(target_root/target)
            manifest=plain/SIGNED_MANIFEST
            verified=_verify_plaintext(target_root,manifest,envelope,context,trusted_handoffs,
                                        signer_sha256,public_key,key_fingerprint,verifier,verifier_sha256,version)
            # Do not expose a partial decrypt. Create exactly owned local paths
            # after all bytes have been checked. A failed promotion cannot yield
            # a positive receipt and its exclusive destination is never reused.
            destination.mkdir(mode=0o700)
            with manifest.open("rb") as inp,(destination/SIGNED_MANIFEST).open("xb") as out:
                shutil.copyfileobj(inp,out,length=1024*1024)
            out_targets=destination/"targets"
            out_targets.mkdir(mode=0o700)
            for member in sorted(expected_members(version)-{SIGNED_MANIFEST}):
                target,leaf=member.split("/")
                parent=out_targets/target
                parent.mkdir(mode=0o700,exist_ok=True)
                owned_directory(parent)
                with (target_root/target/leaf).open("rb") as inp,(parent/leaf).open("xb") as out:
                    shutil.copyfileobj(inp,out,length=1024*1024)
            require(_verify_plaintext(out_targets,destination/SIGNED_MANIFEST,envelope,context,trusted_handoffs,
                                     signer_sha256,public_key,key_fingerprint,verifier,verifier_sha256,version)==verified,
                    "publisher-plaintext-changed-on-promotion")
    finally:
        identity=""
    return {"schema":"pixh-protected-publisher-intake-v1",**context,
            "signedSetSha256":envelope["signedSetSha256"],"ciphertextSha256":envelope["ciphertextSha256"],
            "recipientSha256":recipient_sha256,"detachedSignaturesVerified":True,
            "trustedEnvelopeOriginVerifiedHere":False,"publicationAuthorized":False}
