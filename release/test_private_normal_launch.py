import os
from pathlib import Path
import sqlite3
import tempfile
import unittest
from unittest.mock import patch

import private_normal_launch as normal


class NormalLaunchBoundaryTests(unittest.TestCase):
    def test_linux_profile_uses_fresh_xdg_paths(self):
        with tempfile.TemporaryDirectory() as tmp:
            work=Path(tmp)
            env={}
            root=normal.fresh_profile("linux-x64",work,"com.ojbkxc.pixh",env)
            self.assertEqual(root,Path(env["XDG_DATA_HOME"])/"com.ojbkxc.pixh")
            self.assertFalse(root.exists())
            self.assertTrue(all(Path(v).is_dir() for v in env.values()))

    def test_macos_existing_profile_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            home=Path(tmp)
            root=home/"Library"/"Application Support"/"com.ojbkxc.pixh"
            root.mkdir(parents=True)
            sentinel=root/"keep"
            sentinel.write_text("untouched")
            with patch.object(Path,"home",return_value=home):
                with self.assertRaises(ValueError):
                    normal.fresh_profile("macos-arm64",home,"com.ojbkxc.pixh",{})
            self.assertEqual(sentinel.read_text(),"untouched")

    def test_profile_identity_reads_only_exact_private_catalog(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp)/"pixh"
            profile=root/"profile-v1"
            profile.mkdir(parents=True)
            (profile/"host.lock").touch()
            with sqlite3.connect(profile/"catalog-v2.sqlite3") as conn:
                conn.execute("CREATE TABLE catalog_meta(singleton INTEGER,revision INTEGER,entries INTEGER)")
                conn.execute("INSERT INTO catalog_meta VALUES(1,0,0)")
            identity=normal.profile_identity(root)
            self.assertEqual(identity[-1],(0,0))
            self.assertEqual(normal.profile_identity(root),identity)
            with sqlite3.connect(profile/"catalog-v2.sqlite3") as conn:
                conn.execute("UPDATE catalog_meta SET revision=1")
            self.assertNotEqual(normal.profile_identity(root),identity)

    @unittest.skipUnless(os.name != "nt", "unprivileged symlink fixture")
    def test_profile_lock_symlink_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp)/"pixh"
            profile=root/"profile-v1"
            profile.mkdir(parents=True)
            target=Path(tmp)/"untouched"
            target.write_text("keep")
            (profile/"host.lock").symlink_to(target)
            with self.assertRaises(ValueError):
                normal.profile_identity(root)
            self.assertEqual(target.read_text(),"keep")


if __name__ == "__main__":
    unittest.main()
