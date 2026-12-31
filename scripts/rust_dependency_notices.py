#!/usr/bin/env python3
"""Offline Cargo registry attribution evidence; no legal clearance or network.

Requires Python 3.11+ (tomllib). The caller supplies a committed Cargo.lock,
Cargo registry cache directory and a new output directory.
"""
from __future__ import annotations

import argparse
import gzip
import hashlib
import json
import os
import re
import stat
import tarfile
import tempfile
import tomllib
from pathlib import Path, PurePosixPath

SOURCE = "registry+https://github.com/rust-lang/crates.io-index"
NAME = re.compile(r"[A-Za-z0-9_-]{1,128}\Z")
VERSION = re.compile(r"[0-9]+\.[0-9]+\.[0-9]+(?:[-+][A-Za-z0-9.+-]+)?\Z")
HEX = re.compile(r"[a-f0-9]{64}\Z")
NOTICE_PREFIX = ("LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT", "AUTHORS", "PATENTS")
MAX_LOCK = 8 * 1024**2
MAX_PACKAGES = 4096
MAX_ARCHIVE = 256 * 1024**2
MAX_INFLATED = 1024 * 1024**2
MAX_MEMBERS = 100000
MAX_METADATA = 1024**2
MAX_NOTICE = 8 * 1024**2
MAX_TOTAL_NOTICES = 128 * 1024**2
MAX_NOTICE_REFS = 50000
MAX_PACKAGE_NOTICE_BYTES = 64 * 1024**2
MAX_MANIFEST = 32 * 1024**2
MAX_PATH = 1024
MAX_CACHE_DIRS = 128


class AuditError(ValueError):
    """Untrusted input failed bounded verification."""


def sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def ordinary(path: Path):
    # No traversals from private Cargo config or network sources.
    if path.is_symlink():
        raise AuditError("symlink-input")
    st = path.stat()
    if not stat.S_ISREG(st.st_mode):
        raise AuditError("nonordinary-input")
    return st


def read_bounded(path: Path, limit: int) -> bytes:
    st = ordinary(path)
    if not 0 < st.st_size <= limit:
        raise AuditError("input-size")
    with path.open("rb") as f:
        data = f.read(limit + 1)
    if len(data) != st.st_size:
        raise AuditError("input-size-changed")
    return data


def safe_path(path: str) -> PurePosixPath:
    if (not isinstance(path, str) or not 0 < len(path.encode("utf8")) <= MAX_PATH
            or "\\" in path or ":" in path or any(ord(c) < 32 or ord(c) == 127 for c in path)
            or any(part in ("", ".", "..") for part in path.split("/"))):
        raise AuditError("unsafe-archive-path")
    result = PurePosixPath(path)
    if result.is_absolute():
        raise AuditError("unsafe-archive-path")
    return result


def lock_packages(lock_bytes: bytes):
    data = tomllib.loads(lock_bytes.decode("utf8"))
    packages = data.get("package", [])
    if not isinstance(packages, list) or len(packages) > MAX_PACKAGES:
        raise AuditError("lock-package-count")
    seen = set()
    result = []
    for p in packages:
        name, version, source = p.get("name"), p.get("version"), p.get("source")
        if not isinstance(name, str) or not NAME.fullmatch(name) or not isinstance(version, str) or len(version) > 128 or not VERSION.fullmatch(version):
            raise AuditError("lock-package-identity")
        identity = name, version, source
        if identity in seen:
            raise AuditError("duplicate-lock-package")
        seen.add(identity)
        if source is None:
            # No access to local application code or arbitrary path dependencies.
            continue
        checksum = p.get("checksum")
        if source != SOURCE or not isinstance(checksum, str) or not HEX.fullmatch(checksum):
            raise AuditError("unsupported-registry-or-checksum")
        result.append((name, version, checksum))
    return sorted(result)


def cache_dirs(cache: Path):
    if cache.is_symlink() or not cache.is_dir():
        raise AuditError("invalid-cache")
    # Cargo uses immediate source-ID subdirectories. Also accept direct cache
    # contents for a fixture; never follow symlink dirs or search user config.
    dirs = [cache]
    for p in cache.iterdir():
        if p.is_dir() and not p.is_symlink():
            dirs.append(p)
            if len(dirs) > MAX_CACHE_DIRS:
                raise AuditError("too-many-cache-directories")
    return dirs


def archive_bytes(dirs, name, version, checksum):
    filename = f"{name}-{version}.crate"
    candidates = [p / filename for p in dirs if os.path.lexists(p / filename)]
    if not candidates:
        raise AuditError(f"missing-archive:{name}@{version}")
    # Duplicate caches are harmless only when each candidate is an exact copy.
    data = None
    for path in candidates:
        current = read_bounded(path, MAX_ARCHIVE)
        if sha(current) != checksum:
            raise AuditError(f"archive-checksum:{name}@{version}")
        data = current
    return data


def archive_notices(raw, name, version):
    """Verify archive structure and identity; never extract paths from tar."""
    import io

    prefix = f"{name}-{version}"
    found = {}
    metadata = None
    # Bound decompression before tarfile parses extended header records.
    # TemporaryFile spills inflated bytes to operating-system scratch, not
    # arbitrary paths taken from tar; no giant gzip allocation is performed.
    with tempfile.TemporaryFile() as inflated:
        size = 0
        with gzip.GzipFile(fileobj=io.BytesIO(raw)) as gz:
            while chunk := gz.read(1024 * 1024):
                size += len(chunk)
                if size > MAX_INFLATED:
                    raise AuditError("inflated-size")
                inflated.write(chunk)
        inflated.seek(0)
        with tarfile.open(fileobj=inflated, mode="r:") as tar:
            seen = set()
            entries = []
            for m in tar:
                path = safe_path(m.name)
                if path.parts[0] != prefix or path in seen:
                    raise AuditError("archive-root-or-duplicate")
                seen.add(path)
                if len(seen) > MAX_MEMBERS:
                    raise AuditError("member-count")
                if m.sparse is not None or (not m.isfile() and not m.isdir()):
                    raise AuditError("unsupported-archive-member")
                if not m.isfile():
                    if m.size != 0:
                        raise AuditError("directory-size")
                    continue
                if len(path.parts) < 2 or not 0 <= m.size <= MAX_INFLATED:
                    raise AuditError("invalid-member")
                rel = str(path.relative_to(prefix))
                entries.append((rel, m))
                if rel == "Cargo.toml":
                    if not 0 < m.size <= MAX_METADATA:
                        raise AuditError("package-metadata-size")
                    metadata = tomllib.loads(tar.extractfile(m).read(MAX_METADATA + 1).decode("utf8")).get("package", {})
            if metadata is None or metadata.get("name") != name or metadata.get("version") != version:
                raise AuditError("archive-package-identity")
            declared = metadata.get("license")
            declared_file = metadata.get("license-file")
            if declared is not None and (not isinstance(declared, str) or len(declared) > 1024):
                raise AuditError("license-metadata")
            if declared_file is not None:
                declared_file = str(safe_path(declared_file))
            package_notice_bytes = 0
            for rel, m in entries:
                if not (rel == declared_file or PurePosixPath(rel).name.upper().startswith(NOTICE_PREFIX)):
                    continue
                if not 0 < m.size <= MAX_NOTICE:
                    raise AuditError("notice-size")
                package_notice_bytes += m.size
                if package_notice_bytes > MAX_PACKAGE_NOTICE_BYTES or len(found) >= MAX_NOTICE_REFS:
                    raise AuditError("package-notice-limit")
                data = tar.extractfile(m).read(MAX_NOTICE + 1)
                if len(data) != m.size:
                    raise AuditError("truncated-notice")
                # A notice is preserved byte-exact, including BOM and CRLF.
                # Guard against accidental code or executable binary blobs.
                try:
                    data.decode("utf8")
                except UnicodeDecodeError as exc:
                    raise AuditError("non-text-notice") from exc
                if b"\x00" in data:
                    raise AuditError("non-text-notice")
                found[rel] = data
            if declared_file is not None and declared_file not in found:
                raise AuditError("declared-license-file-missing")
    return declared, declared_file, found


def build_inventory(lock: Path, cache: Path):
    lock_bytes = read_bounded(lock, MAX_LOCK)
    caches = [cache] if isinstance(cache, Path) else cache
    if not caches or len(caches) > MAX_CACHE_DIRS:
        raise AuditError("too-many-caches")
    dirs = list(dict.fromkeys(path for item in caches for path in cache_dirs(item)))
    if len(dirs) > MAX_CACHE_DIRS:
        raise AuditError("too-many-cache-directories")
    packages, texts = [], {}
    total = refs = 0
    for name, version, checksum in lock_packages(lock_bytes):
        declared, declared_file, found = archive_notices(archive_bytes(dirs, name, version, checksum), name, version)
        notices = []
        for path, data in sorted(found.items()):
            digest = sha(data)
            if digest not in texts:
                total += len(data)
                if total > MAX_TOTAL_NOTICES:
                    raise AuditError("total-notice-size")
                texts[digest] = data
            elif texts[digest] != data:
                raise AuditError("notice-hash-collision")
            notices.append({"originalPath": path, "bytes": len(data), "sha256": digest})
            refs += 1
            if refs > MAX_NOTICE_REFS:
                raise AuditError("notice-reference-count")
        packages.append({"package": name, "version": version, "registrySource": SOURCE,
                         "archiveSha256": checksum, "declaredLicense": declared,
                         "declaredLicenseFile": declared_file, "notices": notices})
    missing = [{"package": p["package"], "version": p["version"]} for p in packages if not p["notices"]]
    manifest = {"scope": "cargo-lock-registry-source-license-notices-not-legal-clearance",
                "lockSha256": sha(lock_bytes), "licenseComplianceVerified": False,
                "missingOriginalNotices": missing, "packages": packages}
    return manifest, texts


def write_inventory(destination: Path, manifest, texts):
    # The caller supplies a fresh directory; never merge into or overwrite
    # prior evidence. Verification of all inputs precedes any output file.
    body = (json.dumps(manifest, indent=2, ensure_ascii=False) + "\n").encode("utf8")
    if len(body) > MAX_MANIFEST:
        raise AuditError("manifest-size")
    if destination.parent.resolve(strict=True) != destination.parent.absolute():
        raise AuditError("redirected-output-parent")
    destination.mkdir(mode=0o700, exist_ok=False)
    text_dir = destination / "texts"
    text_dir.mkdir(mode=0o700)
    for digest, data in sorted(texts.items()):
        with (text_dir / (digest + ".txt")).open("xb") as f:
            f.write(data)
    with (destination / "manifest.json").open("xb") as f:
        f.write(body)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lock", required=True, type=Path)
    parser.add_argument("--cache", required=True, type=Path, action="append", help="Cargo cache root; repeat to reuse multiple local caches")
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args(argv)
    try:
        if os.path.lexists(args.output):
            raise AuditError("output-exists")
        manifest, texts = build_inventory(args.lock, args.cache)
        write_inventory(args.output, manifest, texts)
    except (AuditError, OSError, EOFError, UnicodeError, tarfile.TarError, TypeError, ValueError) as exc:
        # Only fixed diagnostic codes from our own validation; never echo
        # arbitrary filesystem paths, license text, private URL, or token.
        print(json.dumps({"status": "refused", "code": str(exc) if isinstance(exc, AuditError) else "invalid-or-unavailable-input"}))
        return 1
    missing = len(manifest["missingOriginalNotices"])
    print(json.dumps({"status": "missing-notices" if missing else "source-notice-inventory-created",
                      "packages": len(manifest["packages"]), "uniqueTexts": len(texts), "missingPackages": missing,
                      "licenseComplianceVerified": False}))
    return 2 if missing else 0


if __name__ == "__main__":
    raise SystemExit(main())
