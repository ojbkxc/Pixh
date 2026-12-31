"""Regression: Windows-style checkout must preserve notice source bytes exactly.

Uses only raw tracked Git blobs and a small local synthetic repository. No
network, actual installer, credentials or modification of the source checkout.
"""
import hashlib
import os
from pathlib import Path
import subprocess
import shutil
import stat
import tempfile
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parent.parent
NOTICE_ROOT = "third-party-notices/rust"
ATTRS = ".gitattributes"
INPUTS = ("LICENSE", "Cargo.lock", NOTICE_ROOT)


def git(root, *args, data=None, timeout=None):
    env = dict(os.environ)
    for name in ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY",
                 "GIT_ALTERNATE_OBJECT_DIRECTORIES", "GIT_CONFIG_COUNT", "GIT_CONFIG_PARAMETERS"):
        env.pop(name, None)
    env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull, GIT_TERMINAL_PROMPT="0",
               LC_ALL="C")
    return subprocess.run(["git", "-C", str(root), *args], input=data, env=env,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=True, timeout=timeout).stdout


# Only fixed categories may escape the synthetic clone subprocess, never
# raw stderr (which can include runner paths, Git config, or environment).
def local_clone_failure_category(stderr):
    if not isinstance(stderr, bytes) or len(stderr) > 65536:
        return "stderr-unavailable-or-over-limit"
    value = stderr.lower()
    # Fixed English message fragments from Git v2.55.0 builtin/clone.c,
    # transport.c, setup.c, copy.c and object-file.c; specificity before
    # generic copy/index/checkout classes. LC_ALL=C stabilizes Git's output.
    categories = (
        (b"transport 'file' not allowed", "file-transport-denied"),
        (b"detected dubious ownership", "ownership-refused"),
        (b"permission denied", "permission-denied"),
        (b"no space left on device", "disk-space"),
        (b"operation not permitted", "operation-not-permitted"),
        (b"operation not supported", "operation-not-supported"),
        (b"invalid argument", "invalid-argument"),
        (b"too many open files", "file-descriptor-limit"),
        (b"file name too long", "path-length"),
        (b"read-only file system", "read-only-filesystem"),
        (b"resource temporarily unavailable", "resource-unavailable"),
        (b"file exists", "already-exists"),
        (b"no such file or directory", "missing-path"),
        (b"refusing to clone with --local", "local-symlink-refused"),
        (b"failed to copy file to", "local-object-copy"),
        (b"copy-fd:", "local-object-copy"),
        (b"failed to start iterator over", "local-object-iterator"),
        (b"failed to iterate over", "local-object-iterator"),
        (b"failed to stat", "local-object-stat"),
        (b"failed to unlink", "local-object-unlink"),
        (b"failed to create link", "local-object-link"),
        (b"hardlink different from source", "local-object-link"),
        (b"hardlink cannot be checked", "local-object-link"),
        (b"could not create leading directories", "create-directory"),
        (b"could not create work tree dir", "create-directory"),
        (b"failed to create directory", "create-directory"),
        (b"unable to write new index file", "index-write"),
        (b"unable to update head", "head-update"),
        (b"head not found below refs/heads", "head-not-found"),
        (b"unable to parse commit", "commit-parse"),
        (b"unable to write parameters to config file", "config-write"),
        (b"remote did not send all necessary objects", "object-missing"),
        (b"corrupt loose object", "object-corrupt"),
        (b"hash mismatch for", "object-corrupt"),
        (b"source repository is shallow", "shallow-source-refused"),
        (b"remote transport reported error", "transport-error"),
        (b"not a git repository", "repository-not-recognized"),
        (b"does not exist", "repository-or-path-missing"),
        (b"index-pack failed", "index-pack-failed"),
        (b"unable to checkout", "checkout-failed"),
        (b"invalid path", "invalid-path"),
    )
    for fragment, category in categories:
        if fragment in value:
            return category
    # Even an unexpected message yields a useful fixed shape, without raw
    # stderr, path, object ID, or configuration detail.
    for prefix, shape in (
        (b"fatal:", "unclassified-fatal"),
        (b"error:", "unclassified-error"),
        (b"warning:", "unclassified-warning"),
        (b"usage:", "unclassified-usage"),
    ):
        if any(line.startswith(prefix) for line in value.splitlines()):
            return shape
    return "unclassified" if value.strip() else "stderr-empty"


def path_kind(path):
    try:
        meta = path.lstat()
    except FileNotFoundError:
        return "missing"
    except OSError:
        return "unavailable"
    if stat.S_ISLNK(meta.st_mode) or getattr(meta, "st_file_attributes", 0) & 0x400:
        return "link-or-reparse"
    if stat.S_ISDIR(meta.st_mode):
        return "directory"
    if stat.S_ISREG(meta.st_mode):
        return "regular-file"
    return "other"


def git_probe(root, *args):
    # Read-only diagnostic, bounded even if the failed Git fixture has an
    # underlying filesystem or process problem. Never report command output.
    try:
        git(root, *args, timeout=10)
        return "ok"
    except subprocess.TimeoutExpired:
        return "timeout"
    except subprocess.CalledProcessError:
        return "error"
    except OSError:
        return "unavailable"


def clone_failure_state(base, fixture, checkout, target_before):
    base_kind, source_kind = path_kind(base), path_kind(fixture)
    source_git = path_kind(fixture / ".git")
    safe_scope = (base_kind == source_kind == source_git == "directory"
                  and fixture.parent == base and checkout.parent == base)
    if safe_scope:
        head = git_probe(fixture, "rev-parse", "--verify", "HEAD^{commit}")
        tree = git_probe(fixture, "cat-file", "-e", "HEAD^{tree}")
        integrity = git_probe(fixture, "fsck", "--full", "--no-dangling", "--no-progress")
    else:
        head = tree = integrity = "not-probed"
    try:
        free = shutil.disk_usage(base).free
        disk = "under-64mib" if free < 64 * 1024**2 else (
            "under-512mib" if free < 512 * 1024**2 else "at-least-512mib")
    except OSError:
        disk = "unavailable"
    # Names only from this fixed list; no environment values ever exposed.
    possible_flags = ("GIT_ALLOW_PROTOCOL", "GIT_PROTOCOL_FROM_USER",
                      "GIT_TEST_ASSUME_DIFFERENT_OWNER", "GIT_TEMPLATE_DIR",
                      "GIT_CONFIG", "GIT_CONFIG_SYSTEM", "GIT_CONFIG_GLOBAL",
                      "GIT_CONFIG_NOSYSTEM", "GIT_TEST_DEFAULT_HASH")
    flags = ",".join(key for key in possible_flags if key in os.environ) or "none"
    return (
        f"base={base_kind}; source={source_kind}; git-dir={source_git}; "
        f"target-before={target_before}; target-after={path_kind(checkout)}; "
        f"head={head}; tree={tree}; fsck={integrity}; disk={disk}; env-present={flags}"
    )


def clone_fixture(base, fixture, checkout):
    target_before = path_kind(checkout)
    try:
        # The fixture tests checkout attributes, not Git's local object-copy
        # optimization. Use the regular Git transport with this same private
        # local repository so platform-specific filesystem copying cannot
        # prevent the real autocrlf checkout. No policy override or retry.
        git(base, "clone", "--quiet", "--no-local", "-c", "core.autocrlf=true",
            "--", str(fixture), str(checkout))
    except subprocess.CalledProcessError as exc:
        # Preserve fail-closed behavior: no fallback, policy override, retry,
        # or weakened byte-preservation assertion.
        category = local_clone_failure_category(exc.stderr or b"")
        state = clone_failure_state(base, fixture, checkout, target_before)
        raise AssertionError(
            f"notice-checkout-local-clone-failed: exit={exc.returncode}; category={category}; {state}"
        ) from None


def raw_tracked_inputs(root):
    listing = git(root,"ls-tree","-r","-z","HEAD","--",ATTRS,*INPUTS)
    records = []
    for item in listing.split(b"\0"):
        if not item:
            continue
        meta, raw_path = item.split(b"\t",1)
        mode, kind, oid = meta.split()
        if mode not in (b"100644",b"100755") or kind != b"blob":
            raise ValueError("notice-checkout-input-not-ordinary-blob")
        path = raw_path.decode("utf-8")
        records.append((path,oid))
    if not records:
        raise ValueError("notice-checkout-no-inputs")
    stream = git(root,"cat-file","--batch",
                 data=b"".join(oid+b"\n" for _,oid in records))
    blobs = {}
    offset = 0
    for path, oid in records:
        end = stream.index(b"\n",offset)
        got_oid, kind, length = stream[offset:end].split()
        if got_oid != oid or kind != b"blob" or not length.isdigit():
            raise ValueError("notice-checkout-blob-mismatch")
        size = int(length)
        start = end + 1
        value = stream[start:start+size]
        if len(value) != size or stream[start+size:start+size+1] != b"\n":
            raise ValueError("notice-checkout-blob-truncated")
        blobs[path] = value
        offset = start + size + 1
    if offset != len(stream) or len(blobs) != len(records):
        raise ValueError("notice-checkout-blob-stream-mismatch")
    return blobs


class NoticeCheckoutTests(unittest.TestCase):
    def test_local_clone_failure_categories_are_fixed(self):
        self.assertEqual(local_clone_failure_category(
            b"fatal: transport 'file' not allowed; private path token marker"), "file-transport-denied")
        self.assertEqual(local_clone_failure_category(
            b"fatal: cannot create work tree: Permission denied"), "permission-denied")
        self.assertEqual(local_clone_failure_category(
            b"unknown secret or runner path"), "unclassified")
        self.assertEqual(local_clone_failure_category(b"x" * 65537), "stderr-unavailable-or-over-limit")
        self.assertEqual(local_clone_failure_category(b"fatal: failed to copy file to '/private'"),
                         "local-object-copy")
        self.assertEqual(local_clone_failure_category(b"fatal: failed to iterate over '/private'"),
                         "local-object-iterator")
        self.assertEqual(local_clone_failure_category(b"fatal: unknown private path"), "unclassified-fatal")
        self.assertEqual(local_clone_failure_category(b""), "stderr-empty")
        with mock.patch(__name__ + ".git", side_effect=subprocess.CalledProcessError(
            128, ["git"], stderr=b"fatal: transport 'file' not allowed; private path token marker"
        )), mock.patch(__name__ + ".clone_failure_state", return_value="fixed-state"):
            with self.assertRaisesRegex(AssertionError,
                    r"^notice-checkout-local-clone-failed: exit=128; category=file-transport-denied; fixed-state$"):
                clone_fixture(Path("."), Path("source"), Path("checkout"))

    def test_clone_uses_regular_git_transport_once_without_policy_override(self):
        base = Path(".")
        source, target = base / "source", base / "target"
        with mock.patch(__name__ + ".git", return_value=b"") as invoke:
            clone_fixture(base, source, target)
            invoke.assert_called_once_with(base, "clone", "--quiet", "--no-local",
                                           "-c", "core.autocrlf=true", "--",
                                           str(source), str(target))
        with mock.patch(__name__ + ".git", side_effect=subprocess.CalledProcessError(
            128, ["git"], stderr=b"fatal: transport 'file' not allowed"
        )) as invoke, mock.patch(__name__ + ".clone_failure_state", return_value="fixed-state"):
            with self.assertRaisesRegex(AssertionError, r"category=file-transport-denied"):
                clone_fixture(base, source, target)
            invoke.assert_called_once_with(base, "clone", "--quiet", "--no-local",
                                           "-c", "core.autocrlf=true", "--",
                                           str(source), str(target))

    def test_normal_transport_respects_existing_file_protocol_policy(self):
        with tempfile.TemporaryDirectory(prefix="pixh-notice-policy-") as temporary:
            base = Path(temporary).resolve()
            fixture, checkout = base / "source", base / "target"
            fixture.mkdir()
            git(fixture, "init", "-q")
            git(fixture, "config", "user.name", "Synthetic policy")
            git(fixture, "config", "user.email", "policy@example.invalid")
            git(fixture, "config", "commit.gpgsign", "false")
            (fixture / "file").write_bytes(b"synthetic")
            git(fixture, "add", "--", "file")
            git(fixture, "commit", "-qm", "Synthetic policy")
            # Deliberately deny file transport at the existing Git policy
            # boundary. The fixture must not bypass it or retry a local copy.
            with mock.patch.dict(os.environ, {"GIT_ALLOW_PROTOCOL": "https"}):
                with self.assertRaisesRegex(AssertionError, r"category=file-transport-denied"):
                    clone_fixture(base, fixture, checkout)

    def test_failure_state_only_fixed_categories_from_real_source_repo(self):
        with tempfile.TemporaryDirectory(prefix="pixh-notice-diagnostic-") as temporary:
            base = Path(temporary).resolve()
            fixture, checkout = base / "source", base / "target"
            fixture.mkdir()
            git(fixture, "init", "-q")
            git(fixture, "config", "user.name", "Synthetic diagnostic")
            git(fixture, "config", "user.email", "diagnostic@example.invalid")
            git(fixture, "config", "commit.gpgsign", "false")
            (fixture / "file").write_bytes(b"synthetic")
            git(fixture, "add", "--", "file")
            git(fixture, "commit", "-qm", "Synthetic diagnostic")
            with mock.patch.dict(os.environ, {"GIT_ALLOW_PROTOCOL": "SYNTHETIC-DO-NOT-LOG"}):
                state = clone_failure_state(base, fixture, checkout, path_kind(checkout))
            self.assertIn("base=directory; source=directory; git-dir=directory", state)
            self.assertIn("target-before=missing; target-after=missing", state)
            self.assertIn("head=ok; tree=ok; fsck=ok", state)
            self.assertIn("GIT_ALLOW_PROTOCOL", state)
            self.assertNotIn("SYNTHETIC-DO-NOT-LOG", state)
            self.assertNotIn(str(base), state)

    def test_core_autocrlf_true_keeps_all_notice_inputs_and_original_crlf(self):
        raw = raw_tracked_inputs(ROOT)
        for name in (ATTRS, "LICENSE", "Cargo.lock",
                     NOTICE_ROOT+"/manifest.json", NOTICE_ROOT+"/repository-supplement.json",
                     NOTICE_ROOT+"/remaining-source-evidence.json"):
            self.assertIn(name,raw)
        actual_inputs = {path: value for path,value in raw.items() if path != ATTRS}
        self.assertTrue(any(p.startswith(NOTICE_ROOT+"/texts/") for p in actual_inputs))
        # Explicit synthetic CRLF/mixed original text witnesses remain correct
        # even if a future upstream dependency graph no longer contains CRLF.
        fixture_witnesses = {}
        for original in (b"Original terms\r\nSecond line\r\n",
                         b"Original header\r\nNext line\n"):
            name = NOTICE_ROOT+"/texts/"+hashlib.sha256(original).hexdigest()+".txt"
            self.assertNotIn(name,raw)
            fixture_witnesses[name] = original
        ordinary = "ordinary-unprotected-checkout-witness.txt"
        ordinary_bytes = b"ordinary LF lines\nsecond line\n"
        with tempfile.TemporaryDirectory(prefix="pixh-notice-checkout-") as temp:
            base = Path(temp).resolve()
            fixture = base/"source"
            fixture.mkdir()
            git(fixture,"init","-q")
            git(fixture,"config","core.autocrlf","false")
            git(fixture,"config","user.name","Pixh isolated test")
            git(fixture,"config","user.email","pixh-test@example.invalid")
            git(fixture,"config","commit.gpgsign","false")
            for name, value in {**raw,**fixture_witnesses,ordinary:ordinary_bytes}.items():
                p=fixture/name
                p.parent.mkdir(parents=True,exist_ok=True)
                p.write_bytes(value)
            git(fixture,"add","--",ATTRS,*INPUTS,ordinary)
            git(fixture,"commit","-qm","Synthetic checkout byte-preservation fixture")
            checkout = base/"windows-style"
            clone_fixture(base, fixture, checkout)
            self.assertEqual(git(checkout,"config","--get","core.autocrlf").strip(),b"true")
            # Normal transport must copy the exact source commit/tree and
            # own its objects, never borrow the source via alternates.
            for ref in ("HEAD^{commit}", "HEAD^{tree}"):
                self.assertEqual(git(checkout,"rev-parse","--verify",ref),
                                 git(fixture,"rev-parse","--verify",ref))
            self.assertEqual(path_kind(checkout/".git"/"objects"/"info"/"alternates"),"missing")
            git(checkout,"fsck","--full","--no-dangling","--no-progress")
            # Negative-control witness proves the clone really applied CRLF.
            self.assertEqual((checkout/ordinary).read_bytes(),ordinary_bytes.replace(b"\n",b"\r\n"))
            all_inputs = {**actual_inputs,**fixture_witnesses}
            for path,value in all_inputs.items():
                with self.subTest(path=path):
                    self.assertEqual((checkout/path).read_bytes(),value)
            # Batch attribute queries; avoid hundreds of Git process startups
            # on the native Windows runner.
            names = [path.encode("utf-8") for path in all_inputs]
            actual_attrs = git(checkout,"check-attr","-z","--stdin","text",
                               data=b"\0".join(names)+b"\0")
            expected_attrs = b"".join(name+b"\0text\0unset\0" for name in names)
            self.assertEqual(actual_attrs,expected_attrs)
            # The exact current 274 notice resources + Cargo.lock were all
            # compared; do not hard-code the count against future graph growth.


if __name__ == "__main__":
    unittest.main()
