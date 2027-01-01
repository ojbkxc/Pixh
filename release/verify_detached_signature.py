"""Verify Tauri CLI 2.12.1 detached updater signatures, never sign or publish.

Caller must supply independently approved public-key fingerprint AND trusted
minisign 0.12 executable SHA-256 from a reviewed, pinned distribution. The
receipt binds bytes only, not OS code signing, installability or auto updates.
Run in an isolated, secret-free verification job with an exclusively owned
artifact directory and trusted executable/dependencies.
"""
from __future__ import annotations

import base64
import binascii
import hashlib
import os
from pathlib import Path
import re
import stat
import subprocess
import tempfile

from release_mode import require_version

VERSION = "1.0.1"
VERIFIER_VERSION = "0.12"
_HEX = re.compile(r"[0-9a-f]{64}\Z")
_NAME = re.compile(r"[A-Za-z0-9][A-Za-z0-9._-]{0,199}\Z")


class VerificationError(ValueError):
    """No positive signature receipt exists."""


def _require(condition: bool, reason: str) -> None:
    if not condition:
        raise VerificationError(reason)


def _sha_hex(value: str) -> str:
    _require(isinstance(value, str) and _HEX.fullmatch(value) is not None,
             "invalid expected digest")
    return value


def _regular(path: Path) -> os.stat_result:
    info = path.lstat()
    _require(stat.S_ISREG(info.st_mode), "not a regular file")
    return info


def _digest(path: Path) -> str:
    before = _regular(path)
    with path.open("rb") as stream:
        opened = os.fstat(stream.fileno())
        _require(os.path.samestat(before, opened), "file replaced")
        result = hashlib.file_digest(stream, "sha256").hexdigest()
        after = os.fstat(stream.fileno())
    _require(os.path.samestat(after, _regular(path)) and
             (opened.st_size, opened.st_mtime_ns, opened.st_ctime_ns) ==
             (after.st_size, after.st_mtime_ns, after.st_ctime_ns),
             "file changed")
    return result


def _read_small(path: Path, limit: int) -> bytes:
    _require(_regular(path).st_size <= limit, "oversize envelope")
    with path.open("rb") as stream:
        data = stream.read(limit + 1)
    _require(len(data) <= limit, "oversize envelope")
    return data


def _b64(data: bytes, size: int | None = None) -> bytes:
    try:
        decoded = base64.b64decode(data, validate=True)
    except (binascii.Error, ValueError) as exc:
        raise VerificationError("invalid base64") from exc
    _require(base64.b64encode(decoded) == data, "noncanonical base64")
    _require(size is None or len(decoded) == size, "invalid envelope size")
    return decoded


def _public_key(outer: bytes) -> tuple[bytes, str]:
    # Tauri serializes the full Minisign PublicKeyBox, not only payload.
    lines = _b64(outer).split(b"\n")
    _require(len(lines) == 3 and not lines[-1] and
             lines[0].startswith(b"untrusted comment: ") and
             all(32 <= char <= 126 for char in lines[0]),
             "invalid public key envelope")
    key = _b64(lines[1], 42)
    _require(key.startswith(b"Ed"), "unsupported public key algorithm")
    return lines[1], hashlib.sha256(key).hexdigest()


def _signature(outer: bytes, basename: str, version=VERSION) -> tuple[bytes, bytes]:
    require_version(version)
    raw = _b64(outer)
    lines = raw.split(b"\n")
    _require(len(lines) == 5 and not lines[-1] and
             lines[0] == b"untrusted comment: signature from tauri secret key",
             "invalid Tauri signature envelope")
    _require(_b64(lines[1], 74).startswith(b"ED"),
             "unsupported or legacy signature algorithm")
    _b64(lines[3], 64)
    prefix = b"trusted comment: "
    _require(lines[2].startswith(prefix), "missing trusted comment")
    comment = lines[2][len(prefix):]
    suffix = b"\tfile:" + basename.encode("ascii") + b"\tversion:" + version.encode()
    _require(comment.startswith(b"timestamp:") and comment.endswith(suffix),
             "unexpected trusted filename or version")
    stamp = comment[len(b"timestamp:"):-len(suffix)]
    _require(re.fullmatch(rb"[1-9][0-9]{0,19}", stamp) is not None and
             int(stamp) <= (1 << 64) - 1, "invalid trusted timestamp")
    return raw, comment


def verify_detached_signature(
    *, asset: Path, signature: Path, public_key: Path, verifier: Path,
    expected_basename: str, expected_asset_sha256: str,
    expected_key_fingerprint: str, expected_verifier_sha256: str, version=VERSION,
) -> dict[str, str | bool]:
    """Return a receipt only after pinned Minisign authenticates file + comment.

    expected_* values are trusted inputs from the existing final asset manifest
    and separately approved verification policy, NEVER inferred from outputs
    of the signer under review. Fingerprint is SHA-256 of the 42 decoded public
    key payload bytes (algorithm, key ID, Ed25519 public key).
    """
    require_version(version)
    _require(_NAME.fullmatch(expected_basename) is not None, "invalid basename")
    _require(asset.name == expected_basename and signature.name == expected_basename + ".sig",
             "asset/signature name mismatch")
    _require(verifier.is_absolute(), "verifier must be an absolute pinned path")
    asset_hash = _sha_hex(expected_asset_sha256)
    key_hash = _sha_hex(expected_key_fingerprint)
    verifier_hash = _sha_hex(expected_verifier_sha256)
    _require(_digest(asset) == asset_hash, "asset digest mismatch")
    _require(_digest(verifier) == verifier_hash, "verifier digest mismatch")
    signature_outer = _read_small(signature, 8192)
    key_outer = _read_small(public_key, 8192)
    pub_payload, fingerprint = _public_key(key_outer)
    _require(fingerprint == key_hash, "public key fingerprint mismatch")
    decoded, comment = _signature(signature_outer, expected_basename, version)

    # Only use the verified decoded envelope, never the untrusted signature
    # pathname as interpreted by an external parser. -Q prints the trusted
    # comment ONLY after both data and global-comment signature authenticate.
    with tempfile.TemporaryDirectory(prefix="pixh-minisign-") as scratch:
        decoded_path = Path(scratch) / "detached.minisig"
        decoded_path.write_bytes(decoded)
        version_result = subprocess.run(
            [str(verifier), "-v"], cwd=scratch, stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False, timeout=10,
        )
        _require(version_result.returncode == 0 and version_result.stderr == b"" and
                 version_result.stdout in (b"minisign 0.12\n", b"minisign 0.12\r\n"),
                 "unexpected verifier version")
        result = subprocess.run(
            [str(verifier), "-Vm", str(asset.absolute()), "-x", str(decoded_path),
             "-P", pub_payload.decode("ascii"), "-Q"],
            cwd=scratch, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
            stderr=subprocess.PIPE, check=False, timeout=120,
        )
    _require(result.returncode == 0 and result.stderr == b"" and
             result.stdout in (comment + b"\n", comment + b"\r\n"),
             "cryptographic verification or authenticated comment rejected")
    _require(_digest(asset) == asset_hash and _digest(verifier) == verifier_hash
             and _read_small(signature, 8192) == signature_outer
             and _read_small(public_key, 8192) == key_outer,
             "verified inputs changed")
    return {
        "schema": "pixh-tauri-detached-signature-v1",
        "asset": expected_basename,
        "version": version,
        "assetSha256": asset_hash,
        "signatureSha256": hashlib.sha256(signature_outer).hexdigest(),
        "publicKeyFingerprint": fingerprint,
        "verifierVersion": VERIFIER_VERSION,
        "verifierSha256": verifier_hash,
        "trustedComment": comment.decode("ascii"),
        "detachedSignatureVerified": True,
        "osCodeSigningVerified": False,
        "automaticUpdaterVerified": False,
        "publicationAuthorized": False,
    }
