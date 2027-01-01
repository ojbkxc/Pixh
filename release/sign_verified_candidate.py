"""Signer-only helper for already verified private Pixh v1.0.1 installer bytes.

Run as a dedicated, single-threaded protected process with an exclusively
owned local staging directory and separately approved offline tools/key trust.
No npm installation, network, signing-key generation or publication occurs
here. Do not run on untrusted checkout or provide secrets to build/test jobs.
"""
from __future__ import annotations

import argparse
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tempfile

from verify_detached_signature import verify_detached_signature

from release_mode import require_version, installer_name, VERSIONS

VERSION = "1.0.1"
SIGNER_VERSION = "2.12.1"
KEY = "TAURI_SIGNING_PRIVATE_KEY"
PASSWORD = "TAURI_SIGNING_PRIVATE_KEY_PASSWORD"
SHA = re.compile(r"[0-9a-f]{64}\Z")
COMMIT = re.compile(r"[0-9a-f]{40}\Z")
MAX_RECEIPT = 256 * 1024
MAX_SIGNATURE = 8192
MAX_ASSET = 1024 * 1024 * 1024


class SigningError(ValueError):
    """No positive signing receipt exists."""


def require(condition, reason):
    if not condition:
        raise SigningError(reason)


def take_signer_secrets():
    # Remove from this process environment before ANY git/version/verifier
    # subprocess. Python strings are not zeroizable; use a one-shot process.
    values = {}
    unsupported = False
    for name in list(os.environ):
        if name.upper().startswith("TAURI_SIGNING_"):
            value = os.environ.pop(name)
            if name in (KEY, PASSWORD):
                values[name] = value
            else:
                unsupported = True
    require(not unsupported and bool(values.get(KEY)) and PASSWORD in values,
            "missing or unsupported signing environment")
    return values


def minimal_env():
    names = {"SYSTEMROOT", "WINDIR", "TMP", "TEMP", "TMPDIR", "LANG", "LC_ALL"}
    return {name: value for name, value in os.environ.items() if name.upper() in names}


@contextmanager
def secret_free_verifier_environment():
    # The verifier module starts pinned Minisign itself; it does not accept
    # env=, so restrict its inherited environment for this dedicated process.
    saved = dict(os.environ)
    os.environ.clear()
    os.environ.update({key: value for key, value in saved.items()
                       if key.upper() in {"SYSTEMROOT", "WINDIR", "TMP", "TEMP",
                                          "TMPDIR", "LANG", "LC_ALL"}})
    try:
        yield
    finally:
        os.environ.clear()
        os.environ.update(saved)


def regular(path):
    require(path.is_absolute() and path.resolve(strict=True) == path,
            "noncanonical or linked file path")
    info = path.lstat()
    require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1, "not an owned regular file")
    return info


def digest(path, limit):
    before = regular(path)
    require(0 < before.st_size <= limit, "file size outside policy")
    with path.open("rb") as stream:
        opened = os.fstat(stream.fileno())
        require(os.path.samestat(before, opened), "file replaced")
        measured = hashlib.file_digest(stream, "sha256").hexdigest()
        after = os.fstat(stream.fileno())
    require(os.path.samestat(after, regular(path)) and
            (opened.st_size, opened.st_mtime_ns, opened.st_ctime_ns) ==
            (after.st_size, after.st_mtime_ns, after.st_ctime_ns),
            "file changed")
    return (after.st_size, measured)


def read_small(path, limit):
    size, sha = digest(path, limit)
    raw = path.read_bytes()
    require(len(raw) == size and hashlib.sha256(raw).hexdigest() == sha,
            "file changed while reading")
    return raw


def validate_stage(receipt_path, platform, expected_source, version=VERSION):
    # Lazy import after signing variables have been removed, including before
    # trusted_product_context invokes git. Exact same strict product validator.
    from export_unsigned_release import (PRODUCT_RECEIPT_SCOPE, load_identity,
        trusted_product_context, validate_product_installed)
    require(COMMIT.fullmatch(expected_source), "invalid reviewed source")
    context = trusted_product_context()
    require(context["sourceCommit"] == expected_source, "reviewed source mismatch")
    require_version(version)
    identity = load_identity()
    require(identity["version"] == version, "version mismatch")
    raw = read_small(receipt_path, MAX_RECEIPT)
    obj = json.loads(raw)
    require(type(obj) is dict and set(obj) == {"scope", "candidateReceipt", "systemReceipt"}
            and obj["scope"] == PRODUCT_RECEIPT_SCOPE, "strict product/system receipt required")
    name, size, sha = validate_product_installed(
        identity, obj["candidateReceipt"], obj["systemReceipt"], platform, context)
    require(name == installer_name(version, platform), "canonical versioned installer name")
    require(type(size) is int and 0 < size <= MAX_ASSET and SHA.fullmatch(sha),
            "invalid exact stage digest")
    return context, name, (size, sha), hashlib.sha256(raw).hexdigest()


def require_not_exists(path):
    # Broken symlinks are not absent. Never overwrite existing outputs.
    require(not os.path.lexists(path), "signature sidecar already exists")


def sign_verified_candidate(*, asset, receipt_path, platform, expected_source,
                            signer, signer_sha256, public_key, key_fingerprint,
                            verifier, verifier_sha256, version=VERSION):
    # Historical public entrypoint: retain its exact workflow/stage validator.
    return _sign_validated_candidate(asset=asset,receipt_path=receipt_path,platform=platform,
              expected_source=expected_source,signer=signer,signer_sha256=signer_sha256,
              public_key=public_key,key_fingerprint=key_fingerprint,verifier=verifier,
              verifier_sha256=verifier_sha256,version=version,stage_validator=validate_stage)


def _sign_validated_candidate(*,asset,receipt_path,platform,expected_source,signer,signer_sha256,
                              public_key,key_fingerprint,verifier,verifier_sha256,version,
                              stage_validator,signer_secrets=None):
    """Internal primitive, never exposed as a caller-selected CLI validator.

    Each reviewed protected mode supplies its own strict admission. The one-shot
    key is removed before any stage validation/child process, as historically.
    """
    require_version(version)
    secrets = take_signer_secrets() if signer_secrets is None else signer_secrets
    try:
        require(type(secrets) is dict and set(secrets)=={KEY,PASSWORD}
                and bool(secrets[KEY]) and not any(k.upper().startswith("TAURI_SIGNING_") for k in os.environ),
                "one-shot signer secret custody")
        require(all(isinstance(x, str) and SHA.fullmatch(x)
                    for x in (signer_sha256, key_fingerprint, verifier_sha256)),
                "approved tool and key fingerprints required")
        context, name, expected, receipt_hash = stage_validator(
            receipt_path, platform, expected_source, version)
        require(asset.name == name and digest(asset, MAX_ASSET) == expected,
                "canonical asset digest mismatch")
        signer_before = digest(signer, MAX_ASSET)
        require(signer_before[1] == signer_sha256 and
                signer.name in ("cargo-tauri", "cargo-tauri.exe"),
                "approved standalone Tauri CLI required")
        verifier_before = digest(verifier, MAX_ASSET)
        require(verifier_before[1] == verifier_sha256, "approved verifier required")
        public_before = digest(public_key, MAX_SIGNATURE)
        # Validate independently pinned public-key identity before using key.
        from verify_detached_signature import _public_key
        _, fingerprint = _public_key(read_small(public_key, MAX_SIGNATURE))
        require(fingerprint == key_fingerprint, "approved public key required")
        dest = asset.with_name(name + ".sig")
        require_not_exists(dest)
        with tempfile.TemporaryDirectory(prefix="pixh-signer-") as scratch:
            work = Path(scratch).resolve(strict=True)
            copy = work / name
            shutil.copyfile(asset, copy)
            require(digest(copy, MAX_ASSET) == expected and
                    digest(asset, MAX_ASSET) == expected, "staged copy mismatch")
            copy_sig = work / (name + ".sig")
            require_not_exists(copy_sig)
            # Standalone cargo-tauri invocation is documented as
            # cargo-tauri tauri --version (not an npm/cargo wrapper).
            version_result = subprocess.run(
                [str(signer), "tauri", "--version"], cwd=work,
                env=minimal_env(), stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=15, check=False)
            require(version_result.returncode == 0 and version_result.stderr == b"" and
                    version_result.stdout in (b"tauri-cli 2.12.1\n", b"tauri-cli 2.12.1\r\n"),
                    "unexpected Tauri CLI version")
            require(digest(signer, MAX_ASSET) == signer_before, "signer changed")
            child_env = minimal_env()
            child_env.update(secrets)
            try:
                result = subprocess.run(
                    [str(signer), "tauri", "signer", "sign", "--app-version", version, str(copy)],
                    cwd=work, env=child_env, stdin=subprocess.DEVNULL,
                    stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                    check=False, timeout=120)
            finally:
                # Not memory erasure. Never reuse this one-shot process.
                child_env.clear()
                secrets.clear()
            require(result.returncode == 0, "detached signing failed")
            require(digest(copy, MAX_ASSET) == expected and
                    digest(asset, MAX_ASSET) == expected and
                    digest(signer, MAX_ASSET) == signer_before,
                    "signer changed approved bytes")
            sig_bytes = read_small(copy_sig, MAX_SIGNATURE)
            sig_sha = hashlib.sha256(sig_bytes).hexdigest()
            with secret_free_verifier_environment():
                proof = verify_detached_signature(
                    asset=copy, signature=copy_sig, public_key=public_key,
                    verifier=verifier, expected_basename=name,
                    expected_asset_sha256=expected[1],
                    expected_key_fingerprint=key_fingerprint,
                    expected_verifier_sha256=verifier_sha256, version=version)
            require(type(proof) is dict and proof.get("schema") == "pixh-tauri-detached-signature-v1" and
                    proof.get("asset") == name and proof.get("version") == version and
                    proof.get("assetSha256") == expected[1] and
                    proof.get("signatureSha256") == sig_sha and
                    proof.get("publicKeyFingerprint") == key_fingerprint and
                    proof.get("verifierSha256") == verifier_sha256 and
                    proof.get("verifierVersion") == "0.12" and
                    isinstance(proof.get("trustedComment"), str) and
                    proof["trustedComment"].endswith("\tfile:" + name + "\tversion:" + version) and
                    proof.get("detachedSignatureVerified") is True and
                    proof.get("osCodeSigningVerified") is False and
                    proof.get("automaticUpdaterVerified") is False and
                    proof.get("publicationAuthorized") is False,
                    "independent verifier receipt mismatch")
            require(digest(copy, MAX_ASSET) == expected and
                    digest(asset, MAX_ASSET) == expected and
                    digest(public_key, MAX_SIGNATURE) == public_before and
                    digest(verifier, MAX_ASSET) == verifier_before and
                    digest(signer, MAX_ASSET) == signer_before and
                    read_small(copy_sig, MAX_SIGNATURE) == sig_bytes and
                    hashlib.sha256(read_small(receipt_path, MAX_RECEIPT)).hexdigest() == receipt_hash,
                    "verified inputs changed")
            require_not_exists(dest)
            # Only now write a new sidecar, never replace or remove another
            # path. An I/O failure can leave a sidecar without a positive
            # receipt; do not reuse it, inspect it in exclusive custody.
            with dest.open("xb") as out:
                out.write(sig_bytes)
                out.flush()
                os.fsync(out.fileno())
            require(read_small(dest, MAX_SIGNATURE) == sig_bytes and
                    digest(asset, MAX_ASSET) == expected,
                    "final signature or asset readback mismatch")
        return {"schema": "pixh-private-detached-signing-v1",
                **context, "target": platform, "version": version,
                "stageReceiptSha256": receipt_hash, "asset": name,
                "assetBytes": expected[0], "assetSha256": expected[1],
                "signature": dest.name, "signatureBytes": len(sig_bytes),
                "signatureSha256": sig_sha, "signerVersion": SIGNER_VERSION,
                "signerSha256": signer_sha256, "verification": proof,
                "osCodeSigningVerified": False, "automaticUpdaterVerified": False,
                "publicationAuthorized": False}
    finally:
        secrets.clear()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("asset", "receipt-path", "signer", "public-key", "verifier"):
        parser.add_argument("--" + name, type=Path, required=True)
    for name in ("platform", "expected-source", "signer-sha256", "key-fingerprint", "verifier-sha256"):
        parser.add_argument("--" + name, required=True)
    parser.add_argument("--version", choices=VERSIONS, default=VERSION)
    args = parser.parse_args()
    try:
        print(json.dumps(sign_verified_candidate(**vars(args)), sort_keys=True))
    except Exception:  # Dedicated signer boundary; suppress all accidental diagnostics.
        # Never emit child stdout/stderr, full exception or environment.
        print("Private detached signing failed; no positive receipt.", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
