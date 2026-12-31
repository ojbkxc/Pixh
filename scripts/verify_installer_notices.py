#!/usr/bin/env python3
"""Read-only audit of an explicitly provided, quiescent extracted candidate.

Does not extract, install, execute, fetch, resolve OS linkage or grant license
clearance. Expected manifest SHA-256 values must come from trusted source/CI
evidence, not from this candidate itself. Python 3.11+.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import stat
import unicodedata

from rust_dependency_notices import (
    AuditError, HEX, MAX_MANIFEST, MAX_NOTICE, MAX_NOTICE_REFS,
    MAX_PACKAGES, MAX_TOTAL_NOTICES, safe_path, sha,
)

MAX_FILES = 100_000
MAX_DIRS = 50_000
MAX_DEPTH = 64
MAX_FILE_BYTES = 768 * 1024**2
MAX_PAYLOAD_BYTES = 4 * 1024**3
GIT_SHA1 = re.compile(r"[a-f0-9]{40}\Z")
RESERVED = {"CON", "PRN", "AUX", "NUL", *(f"COM{i}" for i in range(1, 10)),
            *(f"LPT{i}" for i in range(1, 10))}
ARCHIVE = "manifest.json"
SUPPLEMENT = "repository-supplement.json"
REMAINING = "remaining-source-evidence.json"


def require(condition, code):
    if not condition:
        raise AuditError(code)


def path_key(path):
    p = safe_path(path)
    for part in p.parts:
        require(not part.endswith((".", " ")) and part.split(".")[0].upper() not in RESERVED,
                "unsafe-portable-path")
    return unicodedata.normalize("NFC", path).casefold()


def state(st):
    return (st.st_dev, st.st_ino, st.st_mode, st.st_nlink, st.st_size,
            st.st_mtime_ns, st.st_ctime_ns)


def opened_state_matches(by_path, by_fd, *, windows):
    """Compare the same opened file across path/descriptor metadata APIs.

    CPython v3.12.10 Windows win32_xstat maps st_ctime to st_birthtime
    for compatibility, whereas _Py_fstat_noraise uses FILE_BASIC_INFO
    ChangeTime. Cross-API ctime equality is not a valid invariant there.
    Preserve every other identity/metadata field, require matching available
    birthtimes, and only recognize the proven compatibility substitution.
    Same-API snapshots below still compare full change-time state.
    """
    path_state, fd_state = state(by_path), state(by_fd)
    birth = getattr(by_path, "st_birthtime_ns", None)
    fd_birth = getattr(by_fd, "st_birthtime_ns", None)
    if path_state == fd_state:
        return not windows or birth == fd_birth
    if not windows or path_state[:-1] != fd_state[:-1]:
        return False
    return (type(birth) is int and birth > 0 and type(fd_birth) is int
            and birth == fd_birth and by_path.st_ctime_ns == birth
            and by_fd.st_ctime_ns >= birth
            and by_path.st_dev != 0 and by_path.st_ino != 0)


def ordinary(st, directory=False):
    # On Windows, junctions and other reparse entries are not ordinary files.
    reparse = getattr(st, "st_file_attributes", 0) & getattr(stat, "FILE_ATTRIBUTE_REPARSE_POINT", 0)
    require(not reparse and (stat.S_ISDIR(st.st_mode) if directory else
            stat.S_ISREG(st.st_mode) and st.st_nlink == 1), "nonordinary-candidate-entry")


def canonical_inside(path, root):
    require(path.resolve(strict=True) == path.absolute() and
            (path == root or root in path.parents), "redirected-candidate-entry")


def read_file(path, root, before, *, capture=False, limit=MAX_FILE_BYTES):
    ordinary(before)
    canonical_inside(path, root)
    require(0 <= before.st_size <= limit, "candidate-file-size")
    flags = os.O_RDONLY | getattr(os, "O_BINARY", 0) | getattr(os, "O_NOFOLLOW", 0)
    fd = os.open(path, flags)
    with os.fdopen(fd, "rb") as f:
        opened = os.fstat(f.fileno())
        ordinary(opened)
        require(opened_state_matches(before, opened, windows=os.name == "nt"),
                "candidate-file-opened-state-mismatch")
        h = hashlib.sha256()
        gh = hashlib.sha1(f"blob {before.st_size}\0".encode())
        count = 0
        prefix = b""
        captured = bytearray() if capture else None
        while chunk := f.read(1024 * 1024):
            count += len(chunk)
            require(count <= before.st_size, "candidate-file-changed")
            if len(prefix) < 16:
                prefix += chunk[:16-len(prefix)]
            h.update(chunk)
            gh.update(chunk)
            if captured is not None:
                captured.extend(chunk)
        ended = os.fstat(f.fileno())
        ordinary(ended)
        require(count == before.st_size and state(ended) == state(opened)
                and getattr(ended, "st_birthtime_ns", None) == getattr(opened, "st_birthtime_ns", None),
                "candidate-file-changed")
    named = path.lstat()
    ordinary(named)
    require(state(named) == state(before)
            and getattr(named, "st_birthtime_ns", None) == getattr(before, "st_birthtime_ns", None),
            "candidate-file-changed")
    canonical_inside(path, root)
    row = {"bytes": count, "sha256": h.hexdigest(), "gitBlobSha1": gh.hexdigest(),
           "mode": format(stat.S_IMODE(before.st_mode), "04o")}
    return row, prefix, bytes(captured) if captured is not None else None


def resource_class(path, magic, notice_dir):
    if path.startswith(notice_dir + "/"):
        return "notice-material"
    p = PurePosixPath(path)
    ext = p.suffix.lower()
    if ext in {".rlib", ".rmeta", ".pdb", ".obj", ".o", ".a", ".lib"} or any(x.endswith(".dSYM") for x in p.parts):
        return "review-build-or-debug-artifact"
    if (magic.startswith((b"MZ", b"\x7fELF", b"\xfe\xed\xfa", b"\xce\xfa\xed\xfe",
                          b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba", b"\xbe\xba\xfe\xca"))
            or ext in {".exe", ".dll", ".dylib", ".so"}) or ".so." in p.name:
        return "native-binary-or-library"
    if ext in {".html", ".htm", ".css", ".js", ".mjs", ".cjs", ".svg", ".png", ".ico",
               ".icns", ".jpg", ".jpeg", ".webp", ".woff", ".woff2", ".ttf", ".otf", ".wasm"}:
        return "web-or-asset-resource"
    if ext in {".json", ".toml", ".plist", ".desktop", ".xml", ".txt", ".md"}:
        return "metadata-or-document"
    return "unclassified-resource"


def scan(root, notice_dir):
    require(root.is_absolute(), "candidate-root-not-absolute")
    canonical_inside(root, root)
    rows, dirs, names = {}, [], set()
    total = 0
    stack = [(root, "", 0)]
    while stack:
        directory, relative, depth = stack.pop()
        require(depth <= MAX_DEPTH and len(dirs) < MAX_DIRS, "candidate-directory-limit")
        before = directory.lstat()
        ordinary(before, directory=True)
        canonical_inside(directory, root)
        dirs.append((directory, state(before), relative))
        # Limit directory enumeration before retaining entries.
        entries = []
        with os.scandir(directory) as it:
            for entry in it:
                require(len(entries) < MAX_FILES + MAX_DIRS, "candidate-entry-limit")
                entries.append(entry.name)
        for name in sorted(entries):
            rel = f"{relative}/{name}" if relative else name
            key = path_key(rel)
            require(key not in names, "portable-path-collision")
            names.add(key)
            require(len(names) <= MAX_FILES + MAX_DIRS, "candidate-entry-limit")
            path = directory / name
            st = path.lstat()
            if stat.S_ISDIR(st.st_mode):
                ordinary(st, directory=True)
                canonical_inside(path, root)
                stack.append((path, rel, depth + 1))
            else:
                require(len(rows) < MAX_FILES, "candidate-file-limit")
                ordinary(st)
                total += st.st_size
                require(0 <= total <= MAX_PAYLOAD_BYTES, "candidate-byte-limit")
                row, magic, _ = read_file(path, root, st, limit=MAX_FILE_BYTES)
                rows[rel] = {**row, "resourceClass": resource_class(rel, magic, notice_dir)}
    for path, before, _ in dirs:
        require(state(path.lstat()) == before, "candidate-directory-changed")
        canonical_inside(path, root)
    return rows, [rel for _, _, rel in dirs]


def no_duplicate_json(pairs):
    result = {}
    for k, v in pairs:
        require(k not in result, "duplicate-manifest-json-key")
        result[k] = v
    return result


def read_manifest(root, rows, rel, expected):
    require(rel in rows and rows[rel]["sha256"] == expected, "notice-manifest-hash")
    path = root / rel
    row, _, b = read_file(path, root, path.lstat(), capture=True, limit=MAX_MANIFEST)
    require(row["sha256"] == expected and row["bytes"] == rows[rel]["bytes"],
            "notice-manifest-changed")
    return json.loads(b.decode("utf8"), object_pairs_hook=no_duplicate_json)


def identity(p):
    keys = ("package", "version", "archiveSha256")
    require(isinstance(p, dict) and all(isinstance(p.get(k), str) for k in keys) and
            HEX.fullmatch(p["archiveSha256"]), "notice-package-identity")
    return tuple(p[k] for k in keys)


def verify_notices(root, files, directories, notice_dir, expected):
    archive = read_manifest(root, files, notice_dir + "/" + ARCHIVE, expected["archive"])
    supplement = read_manifest(root, files, notice_dir + "/" + SUPPLEMENT, expected["supplement"])
    require(archive.get("scope") == "cargo-lock-registry-source-license-notices-not-legal-clearance" and
            archive.get("lockSha256") == expected["lock"] and archive.get("licenseComplianceVerified") is False,
            "archive-manifest-scope")
    require(supplement.get("scope") == "pinned-official-repository-original-notices-not-package-archive-or-legal-clearance" and
            supplement.get("lockSha256") == expected["lock"] and
            supplement.get("sourceArchiveInventorySha256") == expected["archive"] and
            supplement.get("licenseComplianceVerified") is False, "repository-supplement-binding")
    refs = {}
    ref_count = 0
    total = 0
    def add_ref(ref):
        nonlocal ref_count, total
        require(isinstance(ref, dict) and isinstance(ref.get("sha256"), str) and HEX.fullmatch(ref["sha256"]) and
                type(ref.get("bytes")) is int and 0 < ref["bytes"] <= MAX_NOTICE, "notice-ref-invalid")
        h = ref["sha256"]
        rel = notice_dir + "/texts/" + h + ".txt"
        require(rel in files and files[rel]["sha256"] == h and files[rel]["bytes"] == ref["bytes"],
                "notice-text-missing-or-mismatch")
        if "gitBlobSha1" in ref:
            require(isinstance(ref["gitBlobSha1"], str) and GIT_SHA1.fullmatch(ref["gitBlobSha1"]) and
                    ref["gitBlobSha1"] == files[rel]["gitBlobSha1"], "notice-git-blob-mismatch")
        if h not in refs:
            total += ref["bytes"]
            require(total <= MAX_TOTAL_NOTICES, "notice-total-size")
        refs[h] = ref["bytes"]
        ref_count += 1
        require(ref_count <= MAX_NOTICE_REFS, "notice-ref-count")

    def package_rows(doc):
        ps = doc.get("packages")
        require(isinstance(ps, list) and len(ps) <= MAX_PACKAGES, "notice-package-count")
        ids = [identity(p) for p in ps]
        require(len(set(ids)) == len(ids), "notice-package-duplicate")
        return ps

    packages = package_rows(archive)
    gaps = set()
    for p in packages:
        notices = p.get("notices")
        require(isinstance(notices, list), "archive-notice-list")
        if not notices:
            gaps.add(identity(p))
        for ref in notices:
            add_ref(ref)
    listed = archive.get("missingOriginalNotices")
    require(isinstance(listed, list) and len(listed) == len(gaps) and
            {(p["package"], p["version"]) for p in listed} == {(p[0], p[1]) for p in gaps},
            "archive-gap-list")
    supplemental = package_rows(supplement)
    require({identity(p) for p in supplemental} == gaps, "supplement-gap-mismatch")
    for p in supplemental:
        require(p.get("packageArchiveNoticeAbsent") is True and p.get("licenseComplianceVerified") is False and
                isinstance(p.get("repositoryNotices"), list), "supplement-gap-scope")
        for ref in p["repositoryNotices"]:
            add_ref(ref)
    remaining_count = 0
    if "remaining" in expected:
        remaining = read_manifest(root, files, notice_dir + "/" + REMAINING, expected["remaining"])
        require(remaining.get("scope") == "six-remaining-source-attribution-evidence-strengths-not-legal-clearance" and
                remaining.get("currentLockSha256") == expected["lock"] and
                remaining.get("sourceArchiveInventorySha256") == expected["archive"] and
                remaining.get("sourceRepositorySupplementSha256") == expected["supplement"] and
                remaining.get("licenseComplianceVerified") is False and
                remaining.get("archiveAbsenceCount") == len(gaps), "remaining-source-binding")
        rs = package_rows(remaining)
        require({identity(p) for p in rs} <= gaps, "remaining-source-gap-mismatch")
        def walk(value, depth=0):
            require(depth <= MAX_DEPTH, "remaining-source-depth")
            if isinstance(value, dict):
                if "storage" in value:
                    require(value["storage"] in {"archive-inventory-text", "supplement-text", "additional-evidence-text"},
                            "remaining-source-storage")
                    add_ref(value)
                for v in value.values():
                    walk(v, depth + 1)
            elif isinstance(value, list):
                for v in value:
                    walk(v, depth + 1)
        for p in rs:
            require(p.get("packageArchiveNoticeAbsent") is True and p.get("licenseComplianceVerified") is False,
                    "remaining-source-gap-scope")
            walk(p)
        remaining_count = len(rs)
    wanted = {notice_dir + "/texts/" + h + ".txt" for h in refs}
    actual = {p for p in files if p.startswith(notice_dir + "/texts/")}
    require(wanted == actual and not any(p.startswith(notice_dir + "/texts/") for p in directories),
            "unbound-notice-text")
    if "remaining" not in expected:
        require(notice_dir + "/" + REMAINING not in files, "unbound-remaining-source-evidence")
    return {"registryLockUniverseCount": len(packages), "archiveOriginalNoticeAbsences": len(gaps),
            "repositorySupplementRows": len(supplemental), "remainingSourceEvidenceRows": remaining_count,
            "verifiedNoticeReferences": ref_count, "verifiedDistinctTextFiles": len(refs),
            "verifiedDistinctTextBytes": total, "licenseComplianceVerified": False}


def audit(candidate, platform, notice_dir, expected, project_license=None):
    require(platform in {"windows", "macos", "linux"}, "unsupported-platform")
    path_key(notice_dir)
    require(set(expected) in ({"lock", "archive", "supplement"}, {"lock", "archive", "supplement", "remaining"}) and
            all(isinstance(h, str) and HEX.fullmatch(h) for h in expected.values()), "invalid-expected-hashes")
    root = candidate.absolute()
    rows, directories = scan(root, notice_dir)
    notices = verify_notices(root, rows, directories, notice_dir, expected)
    own_license = {"verified": False}
    if project_license is not None:
        path, digest = project_license
        require(isinstance(path, str) and isinstance(digest, str) and HEX.fullmatch(digest),
                "invalid-project-license-expectation")
        path_key(path)
        require(path in rows and rows[path]["sha256"] == digest and 0 < rows[path]["bytes"] <= MAX_NOTICE,
                "project-license-byte-mismatch")
        own_license = {"verified": True, "path": path, "sha256": digest, "bytes": rows[path]["bytes"]}
    inventory = [{"path": path, **row} for path, row in sorted(rows.items())]
    buckets = {}
    for row in inventory:
        c = buckets.setdefault(row["resourceClass"], {"files": 0, "bytes": 0})
        c["files"] += 1
        c["bytes"] += row["bytes"]
    return {"scope": "explicit-extracted-candidate-file-inventory-not-installer-or-legal-clearance",
            "status": "candidate-notice-bytes-and-resource-inventory-verified", "platform": platform,
            "expectedHashes": expected, "notices": notices, "projectLicense": own_license, "files": len(inventory),
            "bytes": sum(r["bytes"] for r in inventory), "directories": len(directories),
            "inventorySha256": sha(json.dumps(inventory, separators=(",", ":"), ensure_ascii=False).encode()),
            "resourceClasses": buckets, "inventory": inventory,
            "osLibraryLinkageVerified": False, "buildOnlyDependencyClassificationVerified": False,
            "nativeBinaryDependencyAttributionVerified": False, "actualInstallerVerified": False,
            "installedNoticeReadbackVerified": False, "signatureVerified": False,
            "licenseComplianceVerified": False}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--candidate", type=Path, required=True)
    parser.add_argument("--platform", choices=["windows", "macos", "linux"], required=True)
    parser.add_argument("--notice-dir", required=True, help="POSIX relative path inside extracted candidate")
    for k in ("lock", "archive", "supplement", "remaining"):
        parser.add_argument("--" + k + "-sha256", required=k != "remaining")
    parser.add_argument("--project-license-path", help="Optional relative path of the project's own LICENSE")
    parser.add_argument("--project-license-sha256", help="Trusted expected SHA-256 of the project's own LICENSE")
    a = parser.parse_args(argv)
    expected = {k: getattr(a, k + "_sha256") for k in ("lock", "archive", "supplement", "remaining")
                if getattr(a, k + "_sha256") is not None}
    try:
        require((a.project_license_path is None) == (a.project_license_sha256 is None), "project-license-expectation-pair")
        own_license = ((a.project_license_path, a.project_license_sha256)
                       if a.project_license_path is not None else None)
        result = audit(a.candidate, a.platform, a.notice_dir, expected, own_license)
    except (AuditError, OSError, EOFError, UnicodeError, ValueError, TypeError, KeyError, AttributeError, RecursionError) as exc:
        print(json.dumps({"status": "refused", "code": str(exc) if isinstance(exc, AuditError) else "invalid-or-unavailable-candidate",
                          "licenseComplianceVerified": False}))
        return 1
    print(json.dumps(result, ensure_ascii=False, separators=(",", ":")))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
