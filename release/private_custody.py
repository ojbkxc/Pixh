"""Optional offline Linux/POSIX custody for an already-paired private CI job.

This is deliberately not wired to packaging or workflows. It creates one new
owner-only directory beneath a caller-provided owner-only parent, retains only
the accepted candidate and its canonical receipts, and never uploads or signs.
Local filesystem custody is not CI authentication, durable across hosted job
termination, a release draft, distribution approval, or legal clearance.

Only a trusted local Linux filesystem using POSIX DAC/ACL mask semantics is in
scope (privileged access is outside this boundary). Darwin extended ACLs may
grant access independently of mode bits, so macOS is deliberately unsupported
until native ACL inspection establishes privacy on the created and reopened
objects. Windows is deliberately unsupported: mode bits on older Windows Python versions
do not prove a private ACL. A separate implementation must create and verify a
protected DACL for the actual job identity (and explicitly allowed system
principals), reject inherited broad read/write grants and reparse points, and
verify access after reopening. Never weaken permissions to make this pass.
"""
import hashlib
import json
import os
from pathlib import Path
import stat
import sys

from private_candidate import require
from staging_install_preflight import artifact_snapshot, verify_installed_binding

CHUNK = 1024 * 1024
MAX_RECEIPT = 64 * 1024


def supported():
    # dir_fd and O_NOFOLLOW are essential, not portability fallbacks.
    return (sys.platform.startswith("linux") and os.name == "posix" and hasattr(os, "getuid")
            and hasattr(os, "O_DIRECTORY") and hasattr(os, "O_NOFOLLOW")
            and {os.open, os.mkdir, os.stat, os.unlink, os.rmdir} <= os.supports_dir_fd
            and os.listdir in os.supports_fd)


def canonical_bytes(value):
    require(type(value) is dict, "custody-receipt-type")
    raw = json.dumps(value, sort_keys=True, separators=(",", ":"),
                     ensure_ascii=True, allow_nan=False).encode("ascii")
    require(0 < len(raw) <= MAX_RECEIPT, "custody-receipt-size")
    return raw


def key(meta):
    return meta.st_dev, meta.st_ino


def stamp(meta):
    return (meta.st_dev, meta.st_ino, meta.st_size,
            meta.st_mtime_ns, meta.st_ctime_ns)


def private_dir(meta):
    return (stat.S_ISDIR(meta.st_mode) and meta.st_uid == os.getuid()
            and stat.S_IMODE(meta.st_mode) == 0o700)


def private_file(meta):
    return (stat.S_ISREG(meta.st_mode) and meta.st_nlink == 1
            and meta.st_uid == os.getuid() and stat.S_IMODE(meta.st_mode) == 0o600)


def open_parent(parent):
    parent = Path(parent)
    require(parent.is_absolute() and parent.resolve(strict=True) == parent,
            "custody-parent-not-canonical")
    expected = parent.lstat()
    require(private_dir(expected), "custody-parent-not-owner-only")
    fd = os.open(parent, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        actual = os.fstat(fd)
        require(private_dir(actual) and key(actual) == key(expected),
                "custody-parent-changed")
    except BaseException:
        os.close(fd)
        raise
    return parent, fd


def create_file(dirfd, name, created):
    fd = os.open(name, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW,
                 0o600, dir_fd=dirfd)
    try:
        meta = os.fstat(fd)
        # Record our identity immediately, so write/flush failures can clean up.
        created[name] = key(meta)
        require(private_file(meta), "custody-created-file-not-private")
    except BaseException:
        os.close(fd)
        raise
    return os.fdopen(fd, "wb")


def copy_asset(artifact, dirfd, name, created, size, sha):
    artifact = Path(artifact)
    before = artifact_snapshot(artifact)
    fd = os.open(artifact, os.O_RDONLY | os.O_NOFOLLOW)
    with os.fdopen(fd, "rb") as source:
        require(stamp(os.fstat(source.fileno())) == before,
                "custody-source-identity-changed")
        digest = hashlib.sha256()
        total = 0
        with create_file(dirfd, name, created) as out:
            while True:
                data = source.read(CHUNK)
                if not data:
                    break
                total += len(data)
                require(total <= size, "custody-source-too-large")
                digest.update(data)
                out.write(data)
            out.flush()
            os.fsync(out.fileno())
        require(stamp(os.fstat(source.fileno())) == before
                and artifact_snapshot(artifact) == before,
                "custody-source-mutated-during-copy")
    require((total, digest.hexdigest()) == (size, sha),
            "custody-copied-source-digest")


def write_receipt(dirfd, name, created, raw):
    with create_file(dirfd, name, created) as out:
        out.write(raw)
        out.flush()
        os.fsync(out.fileno())


def reopen_digest(dirfd, name, expected_key, limit):
    fd = os.open(name, os.O_RDONLY | os.O_NOFOLLOW, dir_fd=dirfd)
    with os.fdopen(fd, "rb") as file:
        m = os.fstat(file.fileno())
        require(private_file(m) and key(m) == expected_key,
                "custody-reopen-file-identity")
        digest = hashlib.sha256()
        size = 0
        while True:
            data = file.read(CHUNK)
            if not data:
                break
            size += len(data)
            require(size <= limit, "custody-reopen-file-limit")
            digest.update(data)
        after = os.fstat(file.fileno())
        named = os.stat(name, dir_fd=dirfd, follow_symlinks=False)
        require(stamp(m) == stamp(after) == stamp(named) and private_file(named),
                "custody-reopen-file-mutated")
    return size, digest.hexdigest()


def cleanup(parentfd, slot, dirfd, owned_key, created):
    """Unlink only files created by us, never recurse through unknown entries."""
    complete = True
    if dirfd is not None:
        for name, expected in created.items():
            try:
                m = os.stat(name, dir_fd=dirfd, follow_symlinks=False)
                if not (stat.S_ISREG(m.st_mode) and m.st_nlink == 1
                        and m.st_uid == os.getuid() and key(m) == expected):
                    complete = False
                    continue
                os.unlink(name, dir_fd=dirfd)
            except FileNotFoundError:
                pass
            except OSError:
                complete = False
    try:
        named = os.stat(slot, dir_fd=parentfd, follow_symlinks=False)
        if owned_key is None or key(named) != owned_key or not stat.S_ISDIR(named.st_mode):
            return False
        # rmdir is deliberately nonrecursive: unexpected files remain untouched.
        os.rmdir(slot, dir_fd=parentfd)
    except OSError:
        complete = False
    return complete


def retain_installed_candidate(identity, binding, candidate_receipt,
                               system_receipt, artifact, *, parent, **trusted):
    """Rebind exact candidate and retain a verified, exclusive, local copy.

    Call only after owner-authorized local custody, in the same successful job.
    parent must already be a canonical, current-UID 0700 directory. Never pass
    a public, shared, remote, or untrusted filesystem location. No upload or GH/API call is performed; the
    caller must not interpret the return value as permission to distribute.
    """
    require(supported(), "custody-private-acl-unavailable")
    verified = verify_installed_binding(binding, identity, candidate_receipt,
                                        system_receipt, artifact, **trusted)
    slot = f"pixh-custody-{verified['target']}-{verified['jobId']}"
    asset = verified["asset"]
    require(not any("/" in name or "\\" in name or name in ("", ".", "..")
                    for name in (slot, asset)), "custody-unsafe-name")
    payloads = {
        "candidate-receipt.json": canonical_bytes(candidate_receipt),
        "system-install-receipt.json": canonical_bytes(system_receipt),
        "installed-binding.json": canonical_bytes(verified),
    }
    expected = {asset: (verified["bytes"], verified["sha256"])}
    for name, raw in payloads.items():
        expected[name] = (len(raw), hashlib.sha256(raw).hexdigest())
    require(expected["candidate-receipt.json"][1] == verified["candidateReceiptSha256"]
            and expected["system-install-receipt.json"][1] == verified["systemReceiptSha256"],
            "custody-receipt-digest")
    parent, parentfd = open_parent(parent)
    dirfd = None
    made = False
    owned_key = None
    created = {}
    try:
        # EEXIST, linked aliases, or any pre-existing name must never be reused.
        os.mkdir(slot, 0o700, dir_fd=parentfd)
        made = True
        named = os.stat(slot, dir_fd=parentfd, follow_symlinks=False)
        owned_key = key(named)
        require(private_dir(named), "custody-created-directory-not-private")
        dirfd = os.open(slot, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=parentfd)
        require(private_dir(os.fstat(dirfd)) and key(os.fstat(dirfd)) == owned_key,
                "custody-created-directory-changed")
        copy_asset(artifact, dirfd, asset, created, *expected[asset])
        for name, raw in payloads.items():
            write_receipt(dirfd, name, created, raw)
        require(set(os.listdir(dirfd)) == set(expected) == set(created),
                "custody-unexpected-directory-entry")
        for name, (size, sha) in expected.items():
            require(reopen_digest(dirfd, name, created[name], size) == (size, sha),
                    "custody-reopen-digest")
        require(private_dir(os.fstat(parentfd))
                and key(parent.lstat()) == key(os.fstat(parentfd))
                and private_dir(os.fstat(dirfd))
                and key(os.stat(slot, dir_fd=parentfd, follow_symlinks=False)) == owned_key
                and set(os.listdir(dirfd)) == set(expected),
                "custody-directory-changed")
        # The source and both input receipts must still bind at the end.
        verify_installed_binding(verified, identity, candidate_receipt,
                                 system_receipt, artifact, **trusted)
        return {
            "status": "owner-only-local-candidate-copy-verified-not-authenticated",
            "path": str(parent / slot),
            "sourceCommit": verified["sourceCommit"], "sourceTree": verified["sourceTree"],
            "runId": verified["runId"], "runAttempt": verified["runAttempt"],
            "jobId": verified["jobId"], "target": verified["target"],
            "noticeInventorySha256": verified["noticeInventorySha256"],
            "files": [{"name": name, "bytes": pair[0], "sha256": pair[1]}
                      for name, pair in sorted(expected.items())],
            "signatureStatus": "not-verified", "licenseComplianceVerified": False,
            "stagingAuthorized": False, "publication": "disabled",
        }
    except BaseException as error:
        if made and not cleanup(parentfd, slot, dirfd, owned_key, created):
            raise ValueError("custody-cleanup-incomplete-unowned-entry-preserved") from error
        raise
    finally:
        if dirfd is not None:
            os.close(dirfd)
        os.close(parentfd)
