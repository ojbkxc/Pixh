"""Local encrypted custody envelope using independently pinned official age.

No custom cryptography, key generation, upload, publication or network access.
Ciphertext remains publicly readable if transferred via public Actions.
An authenticated build-job record is required separately: age is anonymous
recipient encryption, not sender authentication or release authorization.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import zipfile

from signing_handoff import (TARGETS, canonical, make_handoff, owned_directory,
                             verify_signed_intake)
from sign_verified_candidate import digest, read_small, minimal_env

from release_mode import require_version, installer_name, VERSIONS

AGE_VERSION = "v1.4.0"
SCHEMA = "pixh-age-custody-v1"
IDENTITY_ENV = "PIXH_HANDOFF_AGE_IDENTITY"
SHA = re.compile(r"[0-9a-f]{64}\Z")
# Native PQ hybrid only; official age validates the full Bech32 checksum/key.
RECIPIENT = re.compile(r"age1pq1[023456789acdefghjklmnpqrstuvwxyz]{100,4096}\Z")
IDENTITY = re.compile(r"AGE-SECRET-KEY-PQ-1[023456789ACDEFGHJKLMNPQRSTUVWXYZ]{20,4096}\Z")
MAX_TARGET = 128 * 1024 * 1024
MAX_SIGNED = 512 * 1024 * 1024
MAX_INFO = 256 * 1024
EXTRA_CIPHER = 2 * 1024 * 1024


class CustodyError(ValueError):
    pass


def require(condition, reason):
    if not condition:
        raise CustodyError(reason)


def no_signing_env():
    require(not any(name.upper().startswith("TAURI_SIGNING_") for name in os.environ),
            "custody must not inherit signing secrets")


def no_identity_env():
    no_signing_env()
    require(not any(name.upper() == IDENTITY_ENV for name in os.environ),
            "encryption must not inherit custody identity")


def age_env():
    # No GitHub tokens, PATH loaders/plugins, key env, or caller-supplied
    # policy overrides. Require native PQ for both encryption/decryption.
    return minimal_env() | {"AGE_PQC_REQUIRED": "YES"}


def check_age(age, age_sha256):
    require(isinstance(age_sha256, str) and SHA.fullmatch(age_sha256)
            and age.name in ("age", "age.exe"), "approved official age executable required")
    before = digest(age, MAX_TARGET)
    require(before[1] == age_sha256, "age executable digest mismatch")
    result = subprocess.run([str(age), "--version"], env=age_env(),
        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        check=False, timeout=15)
    require(result.returncode == 0 and result.stderr == b"" and
            result.stdout in (b"v1.4.0\n", b"v1.4.0\r\n"),
            "unexpected age version")
    require(digest(age, MAX_TARGET) == before, "age executable changed")
    return before


def strict_json(raw):
    def unique(pairs):
        result = {}
        for key,value in pairs:
            require(key not in result,"duplicate JSON member")
            result[key] = value
        return result
    return json.loads(raw,object_pairs_hook=unique)


def safe_name(name):
    require(isinstance(name, str) and len(name) <= 240 and
            all(re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]{0,199}", part)
                and part not in (".", "..") for part in name.split("/"))
            and str(PurePosixPath(name)) == name, "invalid archive member")


def pack_exact(files, archive, limit, *, max_members=21):
    """Canonical ZIP_STORED of a small explicit list; no arbitrary tree."""
    require(type(max_members) is int and max_members in (21,22)
            and type(files) is dict and 0 < len(files) <= max_members, "invalid archive file count")
    proofs = {}
    total = 0
    for name, path in files.items():
        safe_name(name)
        proofs[name] = digest(path, limit)
        total += proofs[name][0]
        require(total <= limit - MAX_INFO, "archive size policy")
    require(not os.path.lexists(archive), "existing archive")
    with zipfile.ZipFile(archive, "x", compression=zipfile.ZIP_STORED,
                         allowZip64=False) as output:
        for name in sorted(files):
            info = zipfile.ZipInfo(name)
            info.create_system = 3
            info.external_attr = (stat.S_IFREG | 0o600) << 16
            info.compress_type = zipfile.ZIP_STORED
            with output.open(info, "w") as dest, files[name].open("rb") as source:
                shutil.copyfileobj(source, dest, length=1024 * 1024)
            require(digest(files[name], limit) == proofs[name], "archive input changed")
    return digest(archive, limit)


def unpack_exact(archive, expected, destination, limit, *, max_members=21):
    """Reject all extra/duplicate/link/compressed/path-traversal entries.
    Do not use extractall; only write previously reviewed relative names.
    """
    require(type(max_members) is int and max_members in (21,22)
            and type(expected) is set and 0 < len(expected) <= max_members, "invalid expected entries")
    for name in expected:
        safe_name(name)
    digest(archive, limit)
    owned_directory(destination)
    require(not any(destination.iterdir()), "nonempty extraction directory")
    with zipfile.ZipFile(archive, "r", allowZip64=False) as source:
        infos = source.infolist()
        require(not source.comment and len(infos) == len(expected)
                and {x.filename for x in infos} == expected, "archive members mismatch")
        total = 0
        for info in infos:
            safe_name(info.filename)
            require(info.create_system == 3 and
                    stat.S_IFMT(info.external_attr >> 16) == stat.S_IFREG and
                    info.compress_type == zipfile.ZIP_STORED and not info.flag_bits
                    and not info.extra and not info.comment and
                    0 < info.file_size == info.compress_size <= limit,
                    "unsupported archive member type")
            total += info.file_size
            require(total <= limit - MAX_INFO, "archive expansion exceeds bound")
        for info in infos:
            target = destination.joinpath(*info.filename.split("/"))
            target.parent.mkdir(parents=True, exist_ok=True)
            owned_directory(target.parent)
            with source.open(info, "r") as body, target.open("xb") as out:
                shutil.copyfileobj(body, out, length=1024 * 1024)
            require(digest(target, limit)[0] == info.file_size, "extracted size mismatch")


def encrypt_files(*, files, ciphertext, recipient, recipient_sha256, age, age_sha256,
                  limit, max_members=21):
    no_identity_env()
    require(RECIPIENT.fullmatch(recipient) and SHA.fullmatch(recipient_sha256)
            and hashlib.sha256(recipient.encode("ascii")).hexdigest() == recipient_sha256,
            "approved native PQ recipient required")
    owned_directory(ciphertext.parent)
    require(ciphertext.suffix == ".age" and not os.path.lexists(ciphertext),
            "existing or invalid ciphertext output")
    age_before = check_age(age, age_sha256)
    with tempfile.TemporaryDirectory(prefix="pixh-age-encrypt-") as scratch:
        work = Path(scratch).resolve()
        archive = work / "payload.zip"
        archive_before = pack_exact(files, archive, limit, max_members=max_members)
        encrypted = work / "payload.age"
        result = subprocess.run([str(age), "-r", recipient, "-o", str(encrypted), str(archive)],
            cwd=work, env=age_env(), stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False, timeout=120)
        require(result.returncode == 0 and digest(age, MAX_TARGET) == age_before
                and digest(archive, limit) == archive_before, "age encryption failed")
        encrypted_proof = digest(encrypted, limit + EXTRA_CIPHER)
        require(encrypted_proof[0] > archive_before[0], "invalid ciphertext size")
        with encrypted.open("rb") as inp:
            require(inp.read(len(b"age-encryption.org/v1\n")) == b"age-encryption.org/v1\n",
                    "invalid age file header")
        # Exclusive local ciphertext only. Do not upload this file here.
        with encrypted.open("rb") as inp, ciphertext.open("xb") as out:
            shutil.copyfileobj(inp, out, length=1024 * 1024)
        require(digest(ciphertext, limit + EXTRA_CIPHER) == encrypted_proof,
                "ciphertext readback mismatch")
    return encrypted_proof


def encrypt_target(*, platform, asset, receipt, handoff, ciphertext, expected_source,
                   recipient, recipient_sha256, age, age_sha256, version="1.0.1"):
    require_version(version)
    no_identity_env()
    record = make_handoff(platform=platform, asset=asset, receipt=receipt,
                          expected_source=expected_source, version=version)
    raw = read_small(handoff, MAX_INFO)
    require(handoff.name == platform + ".handoff.json" and raw == canonical(record),
            "strict handoff mismatch")
    name = platform + ".age"
    require(ciphertext.name == name, "unexpected ciphertext name")
    files = {asset.name: asset, receipt.name: receipt, handoff.name: handoff}
    proof = encrypt_files(files=files, ciphertext=ciphertext, recipient=recipient,
                          recipient_sha256=recipient_sha256, age=age, age_sha256=age_sha256,
                          limit=MAX_TARGET)
    # Final source/receipt/handoff readback after encryption.
    require(make_handoff(platform=platform, asset=asset, receipt=receipt,
                         expected_source=expected_source, version=version) == record
            and read_small(handoff, MAX_INFO) == raw, "handoff inputs changed")
    return {"schema": SCHEMA, "phase": "unsigned-target", "target": platform,
            **{k:record[k] for k in ("sourceCommit","sourceTree","runId","runAttempt","overlaySha256")},
            "handoffSha256": hashlib.sha256(raw).hexdigest(), "asset": record["asset"],
            "ciphertext": name, "ciphertextBytes": proof[0], "ciphertextSha256": proof[1],
            "recipientSha256": recipient_sha256, "ageVersion": AGE_VERSION,
            "ageSha256": age_sha256, "publicationAuthorized": False}


def decrypt_target(*, envelope, ciphertext, destination, expected_source,
                   trusted_recipient_sha256, trusted_encrypt_age_sha256,
                   age, age_sha256, version="1.0.1"):
    require_version(version)
    # Independent verified specific successful build-job log envelope required.
    # No identity on argv, no key file. Consume only in dedicated process;
    # Python strings/bytes are not guaranteed zeroizable.
    no_signing_env()
    identity = os.environ.pop(IDENTITY_ENV, "")
    require(not any(name.upper() == IDENTITY_ENV for name in os.environ)
            and IDENTITY.fullmatch(identity), "native PQ custody identity required")
    keys = {"schema","phase","target","sourceCommit","sourceTree","runId","runAttempt",
            "overlaySha256","handoffSha256","asset","ciphertext","ciphertextBytes",
            "ciphertextSha256","recipientSha256","ageVersion","ageSha256","publicationAuthorized"}
    require(type(envelope) is dict and set(envelope) == keys
            and envelope["schema"] == SCHEMA and envelope["phase"] == "unsigned-target"
            and envelope["target"] in TARGETS and envelope["sourceCommit"] == expected_source
            and envelope["recipientSha256"] == trusted_recipient_sha256
            and envelope["ageSha256"] == trusted_encrypt_age_sha256
            and envelope["ageVersion"] == AGE_VERSION and envelope["publicationAuthorized"] is False
            and type(envelope["ciphertextBytes"]) is int and
            all(isinstance(envelope[k],str) and SHA.fullmatch(envelope[k])
                for k in ("handoffSha256","ciphertextSha256","recipientSha256","ageSha256","overlaySha256")),
            "trusted ciphertext envelope mismatch")
    target = envelope["target"]
    name = envelope["asset"]
    safe_name(name)
    require(name == installer_name(version, target), "unsigned target version mismatch")
    require("/" not in name and destination.name == target
            and ciphertext.name == target + ".age" == envelope["ciphertext"]
            and digest(ciphertext, MAX_TARGET + EXTRA_CIPHER) ==
                  (envelope["ciphertextBytes"], envelope["ciphertextSha256"]),
            "ciphertext digest or name mismatch")
    owned_directory(destination.parent)
    require(not os.path.lexists(destination), "existing target extraction")
    age_before = check_age(age, age_sha256)
    with tempfile.TemporaryDirectory(prefix="pixh-age-decrypt-") as scratch:
        work = Path(scratch).resolve()
        archive = work / "payload.zip"
        try:
            result = subprocess.run([str(age), "-d", "-i", "-", "-o", str(archive), str(ciphertext)],
                cwd=work, env=age_env(), input=(identity + "\n").encode("ascii"),
                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False, timeout=120)
        finally:
            identity = ""
        # A partial plaintext on age failure stays in scratch, never extracted.
        require(result.returncode == 0 and digest(age, MAX_TARGET) == age_before
                and digest(ciphertext, MAX_TARGET + EXTRA_CIPHER) ==
                    (envelope["ciphertextBytes"], envelope["ciphertextSha256"]),
                "age decryption failed")
        extracted = work / target
        extracted.mkdir()
        receipt_name, handoff_name = target + ".receipt.json", target + ".handoff.json"
        unpack_exact(archive, {name,receipt_name,handoff_name}, extracted, MAX_TARGET)
        record = make_handoff(platform=target, asset=extracted / name,
            receipt=extracted / receipt_name, expected_source=expected_source, version=version)
        raw = read_small(extracted / handoff_name, MAX_INFO)
        require(raw == canonical(record) and hashlib.sha256(raw).hexdigest() == envelope["handoffSha256"]
                and all(record[k] == envelope[k] for k in
                    ("sourceCommit","sourceTree","runId","runAttempt","overlaySha256")),
                "decrypted product handoff mismatch")
        # Bytes revealed only inside recipient-controlled protected runner.
        # Create exactly one target directory, no overwrite or arbitrary extraction.
        destination.mkdir()
        for member in (name,receipt_name,handoff_name):
            with (extracted / member).open("rb") as inp, (destination / member).open("xb") as out:
                shutil.copyfileobj(inp, out, length=1024 * 1024)
        require(make_handoff(platform=target, asset=destination / name,
            receipt=destination / receipt_name, expected_source=expected_source, version=version) == record
            and read_small(destination / handoff_name, MAX_INFO) == raw,
            "decrypted handoff final readback mismatch")
    return {"schema":"pixh-decrypted-target-v1", "target":target,
            "handoffSha256":envelope["handoffSha256"],
            "ciphertextSha256":envelope["ciphertextSha256"],
            "trustedEnvelopeOriginVerifiedHere":False, "publicationAuthorized":False}

def encrypt_signed_set(*, root, trusted_digests, expected_source, signer_sha256,
                       public_key, key_fingerprint, verifier, verifier_sha256,
                       owner_recipient, owner_recipient_sha256, intake_recipient_sha256,
                       ciphertext, signed_manifest, age, age_sha256, version="1.0.1"):
    no_identity_env()
    require_version(version)
    require(SHA.fullmatch(intake_recipient_sha256)
            and owner_recipient_sha256 != intake_recipient_sha256,
            "owner retrieval recipient must be distinct from CI custody")
    require(ciphertext.name == f"pixh-v{version}-signed.age" and signed_manifest.name == "signed-set.json",
            "unexpected signed set filename")
    verified = verify_signed_intake(root=root, trusted_digests=trusted_digests,
        expected_source=expected_source, signer_sha256=signer_sha256,
        public_key=public_key, key_fingerprint=key_fingerprint,
        verifier=verifier, verifier_sha256=verifier_sha256, version=version)
    raw = read_small(signed_manifest, MAX_INFO)
    require(strict_json(raw) == verified, "signed aggregate manifest mismatch")
    if version == "1.0.3":
        require(raw == canonical(verified), "new signed aggregate manifest is not canonical")
    files = {"signed-set.json": signed_manifest}
    for target_record in verified["targets"]:
        target, name = target_record["target"], target_record["asset"]
        for member in (name, name + ".sig", target + ".receipt.json",
                       target + ".handoff.json", target + ".signed.json"):
            files[target + "/" + member] = root / target / member
    proof = encrypt_files(files=files, ciphertext=ciphertext, recipient=owner_recipient,
        recipient_sha256=owner_recipient_sha256, age=age, age_sha256=age_sha256, limit=MAX_SIGNED)
    require(read_small(signed_manifest, MAX_INFO) == raw and
            verify_signed_intake(root=root, trusted_digests=trusted_digests,
                expected_source=expected_source, signer_sha256=signer_sha256,
                public_key=public_key, key_fingerprint=key_fingerprint,
                verifier=verifier, verifier_sha256=verifier_sha256, version=version) == verified,
            "signed set changed during ciphertext creation")
    return {"schema":SCHEMA, "phase":"signed-set",
            **{k:verified[k] for k in ("sourceCommit","sourceTree","runId","runAttempt","overlaySha256")},
            "signedSetSha256":hashlib.sha256(raw).hexdigest(), "ciphertext":ciphertext.name,
            "ciphertextBytes":proof[0], "ciphertextSha256":proof[1],
            "recipientSha256":owner_recipient_sha256, "ageVersion":AGE_VERSION,
            "ageSha256":age_sha256, "publicationAuthorized":False}


def main():
    p = argparse.ArgumentParser(description=__doc__)
    modes = p.add_subparsers(dest="mode", required=True)
    enc = modes.add_parser("encrypt-target")
    dec = modes.add_parser("decrypt-target")
    signed = modes.add_parser("encrypt-signed-set")
    for mode in (enc,dec,signed):
        mode.add_argument("--version", choices=VERSIONS, default="1.0.1")
        for field in ("ciphertext","age"):
            mode.add_argument("--"+field, type=Path, required=True)
        for field in ("expected-source","age-sha256"):
            mode.add_argument("--"+field, required=True)
    for field in ("asset","receipt","handoff","recipient-file"):
        enc.add_argument("--"+field, type=Path, required=True)
    enc.add_argument("--platform", choices=TARGETS, required=True)
    enc.add_argument("--recipient-sha256", required=True)
    dec.add_argument("--trusted-envelope-file", type=Path, required=True)
    dec.add_argument("--destination", type=Path, required=True)
    dec.add_argument("--trusted-recipient-sha256", required=True)
    dec.add_argument("--trusted-encrypt-age-sha256", required=True)
    for field in ("root","trusted-digests-json","public-key","verifier","owner-recipient-file","signed-manifest"):
        signed.add_argument("--"+field,type=Path,required=True)
    for field in ("signer-sha256","key-fingerprint","verifier-sha256",
                  "owner-recipient-sha256","intake-recipient-sha256"):
        signed.add_argument("--"+field,required=True)
    args = p.parse_args()
    opts = vars(args)
    mode = opts.pop("mode")
    try:
        if mode == "encrypt-target":
            opts["recipient"] = read_small(opts.pop("recipient_file"),8192).decode("ascii").rstrip("\n")
            result = encrypt_target(**opts)
        elif mode == "decrypt-target":
            # Log evidence independent of downloaded ciphertext; this function
            # does not authenticate the source of the supplied trusted file.
            opts["envelope"] = strict_json(read_small(opts.pop("trusted_envelope_file"),MAX_INFO))
            result = decrypt_target(**opts)
        else:
            opts["trusted_digests"] = strict_json(read_small(opts.pop("trusted_digests_json"),MAX_INFO))
            opts["owner_recipient"] = read_small(opts.pop("owner_recipient_file"),8192).decode("ascii").rstrip("\n")
            result = encrypt_signed_set(**opts)
        print(json.dumps(result,sort_keys=True))
    except Exception:
        print("Private encrypted custody operation failed.",file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
