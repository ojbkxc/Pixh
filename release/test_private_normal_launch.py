from contextlib import closing
import os
from pathlib import Path
import sqlite3
import tempfile
import unittest
from unittest.mock import patch, Mock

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
            with closing(sqlite3.connect(profile/"catalog-v2.sqlite3")) as conn, conn:
                conn.execute("CREATE TABLE catalog_meta(singleton INTEGER,revision INTEGER,entries INTEGER)")
                conn.execute("INSERT INTO catalog_meta VALUES(1,0,0)")
            with self.assertRaises(sqlite3.ProgrammingError):
                conn.execute("SELECT 1")
            identity=normal.profile_identity(root)
            self.assertEqual(identity[-1],(0,0))
            self.assertEqual(normal.profile_identity(root),identity)
            with closing(sqlite3.connect(profile/"catalog-v2.sqlite3")) as conn, conn:
                conn.execute("UPDATE catalog_meta SET revision=1")
            with self.assertRaises(sqlite3.ProgrammingError):
                conn.execute("SELECT 1")
            self.assertNotEqual(normal.profile_identity(root),identity)

    def test_linux_visible_brand_is_exact(self):
        with patch.object(normal,"command",side_effect=[b"42\n",b"7\n",b"Pixh\n",b""]) as call:
            normal.linux_close(7,"Pixh")
            call.assert_called_with("wmctrl","-ic","0x2a")
        for title in (b"PIXH\n",b"Pixh \n"):
            with patch.object(normal,"command",side_effect=[b"42\n",b"7\n",title]) as call, \
                 patch.object(normal.time,"monotonic",side_effect=[0,0,26]), \
                 patch.object(normal.time,"sleep"):
                with self.assertRaisesRegex(ValueError,"normal-window-not-observed"):
                    normal.linux_close(7,"Pixh")
                self.assertEqual(call.call_count,3)

    def test_windows_and_macos_title_arg_is_exact(self):
        for platform,tool,script_name,expected_code in (
            ("windows-x64","pwsh","close-window.ps1","-ceq $ExpectedTitle"),
            ("macos-arm64","swift","close-window.swift",'$0 == expectedTitle'),
        ):
            with tempfile.TemporaryDirectory() as tmp:
                work=Path(tmp)
                proc=Mock(pid=7)
                proc.wait.return_value=0
                proc.poll.return_value=0
                with patch.object(normal.subprocess,"Popen",return_value=proc), \
                     patch.object(normal.subprocess,"run",return_value=Mock(stdout=b"native-window-close-requested")) as run:
                    normal.launch_once(work/"pixh",platform,work,{},"Pixh")
                    argv=run.call_args.args[0]
                    self.assertEqual(argv[0],tool)
                    self.assertEqual(argv[-2:],["7","Pixh"])
                    self.assertIn(expected_code,(work/script_name).read_text())
    def test_windows_cleanup_sharing_violation_then_success(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            root.mkdir()
            observed=normal.cleanup_identity(root,"windows-x64")
            original=normal.shutil.rmtree
            error=PermissionError("synthetic sharing violation")
            error.winerror=32
            def remove_then_release(path):
                if attempt.call_count==1:
                    raise error
                original(path)
            with patch.object(normal.shutil,"rmtree",side_effect=remove_then_release) as attempt, \
                 patch.object(normal.time,"sleep") as sleep:
                normal.remove_owned_profile(root,"windows-x64",observed)
                self.assertEqual(attempt.call_count,2)
                sleep.assert_called_once_with(0.2)
            self.assertFalse(root.exists())

    def test_windows_cleanup_persistent_sharing_violation_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            root.mkdir()
            observed=normal.cleanup_identity(root,"windows-x64")
            error=PermissionError("synthetic sharing violation")
            error.winerror=32
            with patch.object(normal.shutil,"rmtree",side_effect=error) as remove, \
                 patch.object(normal.time,"monotonic",side_effect=[0,0,0.2,5.1]), \
                 patch.object(normal.time,"sleep") as sleep:
                with self.assertRaises(PermissionError):
                    normal.remove_owned_profile(root,"windows-x64",observed)
                self.assertEqual(remove.call_count,2)
                sleep.assert_called_once_with(0.2)
            self.assertTrue(root.exists())

    def test_windows_cleanup_replaced_root_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            root.mkdir()
            observed=normal.cleanup_identity(root,"windows-x64")
            displaced=root.with_name("displaced")
            error=PermissionError("synthetic sharing violation")
            error.winerror=32
            def replace_root(path):
                root.rename(displaced)
                root.mkdir()
                (root/"untouched").write_text("keep")
                raise error
            with patch.object(normal.shutil,"rmtree",side_effect=replace_root) as remove, \
                 patch.object(normal.time,"sleep"):
                with self.assertRaisesRegex(ValueError,"profile-cleanup-identity"):
                    normal.remove_owned_profile(root,"windows-x64",observed)
                remove.assert_called_once_with(root)
            self.assertEqual((root/"untouched").read_text(),"keep")

    def test_windows_cleanup_creation_time_mismatch_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            root.mkdir()
            observed=normal.cleanup_identity(root,"windows-x64")
            meta=root.lstat()
            self.assertEqual(observed[2],getattr(meta,"st_birthtime_ns",meta.st_ctime_ns))
            with patch.object(normal,"cleanup_identity",return_value=observed[:2]+(observed[2]+1,)), \
                 patch.object(normal.shutil,"rmtree") as remove:
                with self.assertRaisesRegex(ValueError,"profile-cleanup-identity"):
                    normal.remove_owned_profile(root,"windows-x64",observed)
                remove.assert_not_called()
            self.assertTrue(root.exists())

    def test_cleanup_other_errors_and_non_windows_not_retried(self):
        for platform,code in (("windows-x64",5),("linux-x64",32),("macos-x64",32)):
            with tempfile.TemporaryDirectory() as tmp:
                root=Path(tmp).resolve()/"owned"
                root.mkdir()
                observed=normal.cleanup_identity(root,platform)
                error=PermissionError("synthetic denied")
                error.winerror=code
                with patch.object(normal.shutil,"rmtree",side_effect=error) as remove, \
                     patch.object(normal.time,"sleep") as sleep:
                    with self.assertRaises(PermissionError):
                        normal.remove_owned_profile(root,platform,observed)
                    remove.assert_called_once_with(root)
                    sleep.assert_not_called()
                self.assertTrue(root.exists())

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
