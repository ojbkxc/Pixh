"""Regression: Windows-style checkout must preserve notice source bytes exactly.

Uses only raw tracked Git blobs and a small local synthetic repository. No
network, actual installer, credentials or modification of the source checkout.
"""
import hashlib
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parent.parent
NOTICE_ROOT = "third-party-notices/rust"
ATTRS = ".gitattributes"
INPUTS = ("LICENSE", "Cargo.lock", NOTICE_ROOT)


def git(root, *args, data=None):
    env = dict(os.environ)
    for name in ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY",
                 "GIT_ALTERNATE_OBJECT_DIRECTORIES", "GIT_CONFIG_COUNT", "GIT_CONFIG_PARAMETERS"):
        env.pop(name, None)
    env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull, GIT_TERMINAL_PROMPT="0")
    return subprocess.run(["git", "-C", str(root), *args], input=data, env=env,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=True).stdout


# Only fixed categories may escape the synthetic clone subprocess, never
# raw stderr (which can include runner paths, Git config, or environment).
def local_clone_failure_category(stderr):
    if not isinstance(stderr, bytes) or len(stderr) > 65536:
        return "stderr-unavailable-or-over-limit"
    value = stderr.lower()
    categories = (
        (b"transport 'file' not allowed", "file-transport-denied"),
        (b"detected dubious ownership", "ownership-refused"),
        (b"permission denied", "permission-denied"),
        (b"no space left on device", "disk-space"),
        (b"operation not permitted", "operation-not-permitted"),
        (b"not a git repository", "repository-not-recognized"),
        (b"does not exist", "repository-or-path-missing"),
        (b"index-pack failed", "index-pack-failed"),
        (b"unable to checkout", "checkout-failed"),
        (b"invalid path", "invalid-path"),
    )
    for fragment, category in categories:
        if fragment in value:
            return category
    return "unclassified"


def clone_fixture(base, fixture, checkout):
    try:
        git(base, "clone", "--quiet", "--no-hardlinks", "-c", "core.autocrlf=true",
            "--", str(fixture), str(checkout))
    except subprocess.CalledProcessError as exc:
        # Preserve fail-closed behavior and the exact clone command. No
        # policy override, retry, or weakened byte-preservation assertion.
        category = local_clone_failure_category(exc.stderr or b"")
        raise AssertionError(
            f"notice-checkout-local-clone-failed: exit={exc.returncode}; category={category}"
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
        with mock.patch(__name__ + ".git", side_effect=subprocess.CalledProcessError(
            128, ["git"], stderr=b"fatal: transport 'file' not allowed; private path token marker"
        )):
            with self.assertRaisesRegex(AssertionError,
                    r"^notice-checkout-local-clone-failed: exit=128; category=file-transport-denied$"):
                clone_fixture(Path("."), Path("source"), Path("checkout"))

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
