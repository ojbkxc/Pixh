"""Actual isolated Git tests: source mutation never becomes a passing bundle."""
from contextlib import redirect_stderr
import io
import json
from pathlib import Path
import subprocess
import tempfile
import unittest

from private_candidate import assert_bundle_source_clean

class SourceGuard(unittest.TestCase):
    def setUp(self):
        self.tmp=tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root=Path(self.tmp.name).resolve()
        self.manifest=self.root/"apps/desktop/src-tauri/Cargo.toml"
        self.manifest.parent.mkdir(parents=True)
        self.manifest.write_bytes(b'tauri-build = "=2.7.1"\n')
        self.git("init","--quiet")
        self.git("add","apps/desktop/src-tauri/Cargo.toml")
        self.git("-c","user.name=Fixture","-c","user.email=fixture@example.invalid","commit","--quiet","-m","synthetic fixture")
    def git(self,*args):
        return subprocess.check_output(["git",*args],cwd=self.root,stderr=subprocess.DEVNULL).decode().strip()
    def test_clean_and_untracked_allowed(self):
        assert_bundle_source_clean(self.root)
        (self.root/"untracked.tmp").write_bytes(b"not source")
        assert_bundle_source_clean(self.root)
    def test_changed_tracked_file_diagnostic_and_rejection(self):
        self.manifest.write_bytes(b'tauri-build = { version = "=2.7.1", features = [] }\n')
        original=self.git("rev-parse","HEAD:apps/desktop/src-tauri/Cargo.toml")
        current=self.git("hash-object","--no-filters","--","apps/desktop/src-tauri/Cargo.toml")
        output=io.StringIO()
        with redirect_stderr(output), self.assertRaisesRegex(ValueError,"bundle-mutated-source"):
            assert_bundle_source_clean(self.root)
        diagnostic=json.loads(output.getvalue())
        self.assertEqual(diagnostic["trackedChanges"],[{
            "path":"apps/desktop/src-tauri/Cargo.toml","headBlob":original,"workingBlobRaw":current}])
        self.assertNotEqual(original,current)
        self.assertIn("features = []",self.manifest.read_text())
    def test_deleted_source_never_restored(self):
        self.manifest.unlink()
        output=io.StringIO()
        with redirect_stderr(output),self.assertRaisesRegex(ValueError,"bundle-mutated-source"):
            assert_bundle_source_clean(self.root)
        self.assertIsNone(json.loads(output.getvalue())["trackedChanges"][0]["workingBlobRaw"])
        self.assertFalse(self.manifest.exists())
if __name__=="__main__":
    unittest.main()
