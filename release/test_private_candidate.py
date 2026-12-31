import hashlib
import os
from pathlib import Path
import shutil
import tempfile
import unittest

import private_candidate as candidate


class CandidateTests(unittest.TestCase):
    def test_actual_stream_hash_and_wrong_architecture(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "binary"
            path.write_bytes(b"abc")
            self.assertEqual(candidate.file_digest(path), (3, hashlib.sha256(b"abc").hexdigest()))
            with self.assertRaises(ValueError):
                candidate.assert_arch(path, "linux-x64")

    @unittest.skipUnless(os.name != "nt", "symlink test requires native unprivileged symlink")
    def test_symlink_is_not_a_candidate(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "target"
            path.write_bytes(b"abc")
            link = Path(tmp) / "link"
            link.symlink_to(path)
            with self.assertRaises(ValueError):
                candidate.file_digest(link)

    @unittest.skipUnless(shutil.which("dpkg-deb") and Path("/bin/true").is_file(), "native Debian fixture")
    def test_real_deb_archive_readback(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            source = root / "source"
            (source / "DEBIAN").mkdir(parents=True)
            (source / "usr/bin").mkdir(parents=True)
            (source / "DEBIAN/control").write_text(
                "Package: pixh-fixture\nVersion: 1.0.1\nArchitecture: amd64\nMaintainer: Fixture <fixture@example.invalid>\nDescription: synthetic packaging test\n",
                encoding="utf-8")
            native = source / "usr/bin/pixh"
            shutil.copyfile("/bin/true", native)
            native.chmod(0o755)
            artifact = root / "fixture.deb"
            candidate.command("dpkg-deb", "--build", "--root-owner-group", str(source), str(artifact))
            work = root / "work"
            work.mkdir()
            payload = candidate.inspect_deb(artifact, work, "1.0.1")
            self.assertEqual(candidate.file_digest(payload), candidate.file_digest(native))
            candidate.assert_arch(payload, "linux-x64")
            with self.assertRaises(ValueError):
                candidate.inspect_deb(artifact, work, "1.0.0")


if __name__ == "__main__":
    unittest.main()
