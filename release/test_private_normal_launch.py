from contextlib import closing, nullcontext
import errno
import os
from pathlib import Path
import sqlite3
import tempfile
import traceback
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
                     patch("windows_webview_process_wait.capture_owned_browser") as capture, \
                     patch.object(normal.subprocess,"run",return_value=Mock(stdout=b"native-window-close-requested")) as run:
                    normal.launch_once(work/"pixh",platform,work,{},"Pixh")
                    argv=run.call_args.args[0]
                    self.assertEqual(argv[0],tool)
                    self.assertEqual(argv[-2:],["7","Pixh"])
                    self.assertIn(expected_code,(work/script_name).read_text())
                    if platform=="windows-x64":
                        capture.assert_called_once_with(proc,work/"pixh",work)
                        capture.return_value.wait_natural_exit.assert_called_once_with()
                        capture.return_value.close.assert_called_once_with()
                    else:
                        capture.assert_not_called()
    def test_windows_browser_timeout_after_app_exit_refuses_launch(self):
        with tempfile.TemporaryDirectory() as tmp:
            work=Path(tmp)
            proc=Mock(pid=7)
            proc.wait.return_value=0
            proc.poll.return_value=0
            with patch.object(normal.subprocess,"Popen",return_value=proc), \
                 patch("windows_webview_process_wait.capture_owned_browser") as capture, \
                 patch.object(normal.subprocess,"run",return_value=Mock(stdout=b"native-window-close-requested")):
                capture.return_value.wait_natural_exit.side_effect=ValueError("windows-webview-child-exit-unconfirmed")
                with self.assertRaisesRegex(ValueError,"windows-webview-child-exit-unconfirmed"):
                    normal.launch_once(work/"pixh","windows-x64",work,{},"Pixh")
                proc.wait.assert_called_once_with(timeout=20)
                proc.kill.assert_not_called()
                capture.return_value.close.assert_called_once_with()

    def test_windows_cleanup_sharing_violation_then_success(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            root.mkdir()
            observed=normal.cleanup_identity(root,"windows-x64")
            original=normal.shutil.rmtree
            error=PermissionError("synthetic sharing violation")
            error.winerror=32
            def remove_then_release(path, **kwargs):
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
            def replace_root(path, **kwargs):
                root.rename(displaced)
                root.mkdir()
                (root/"untouched").write_text("keep")
                raise error
            with patch.object(normal.shutil,"rmtree",side_effect=replace_root) as remove, \
                 patch.object(normal.time,"sleep"):
                with self.assertRaisesRegex(ValueError,"profile-cleanup-identity"):
                    normal.remove_owned_profile(root,"windows-x64",observed)
                self.assertEqual(remove.call_count,1)
            self.assertEqual(remove.call_args.args,(root,))
            self.assertTrue(callable(remove.call_args.kwargs["onerror"]))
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
                    self.assertEqual(remove.call_count,1)
                    self.assertEqual(remove.call_args.args,(root,))
                    if platform=="windows-x64":
                        self.assertTrue(callable(remove.call_args.kwargs["onerror"]))
                    else:
                        self.assertEqual(remove.call_args.kwargs,{})
                    sleep.assert_not_called()
                self.assertTrue(root.exists())

    def network_temp(self,root):
        network=root/"EBWebView"/"Default"/"Network"
        network.mkdir(parents=True)
        return network/"4a29be64-e066-4e6e-a39b-a76563257b93.tmp"

    def cache_snapshot(self,root):
        cache=root/"EBWebView"/"Default"/"Cache"/"No_Vary_Search"
        cache.mkdir(parents=True)
        return cache/"snapshot-new.baf"

    def vanished(self,path,code=2):
        err=FileNotFoundError(errno.ENOENT,"synthetic vanished leaf",str(path))
        err.winerror=code
        return err

    def test_windows_cleanup_observed_network_uuid_unlink_race(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            leaf=self.network_temp(root)
            leaf.write_bytes(b"temporary")
            observed=normal.cleanup_identity(root,"windows-x64")
            original=normal.shutil.rmtree
            def raced(path,*,onerror):
                if attempt.call_count==1:
                    leaf.unlink()
                    err=self.vanished(leaf)
                    onerror(os.unlink,str(leaf),(type(err),err,None))
                    self.fail("missing link callback should return a retry marker, not ignore")
                original(path)
            with patch.object(normal.shutil,"rmtree",side_effect=raced) as attempt, \
                 patch.object(normal.time,"sleep") as sleep:
                normal.remove_owned_profile(root,"windows-x64",observed)
                self.assertEqual(attempt.call_count,2)
                sleep.assert_called_once_with(0.2)
            self.assertFalse(root.exists())

    def test_windows_cleanup_observed_sdch_dictionary_unlink_race(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            leaf=self.network_temp(root).with_name(
                "Sdch Dictionaries17b2cdfc-5957-42dd-996a-e7c334447830.tmp")
            leaf.write_bytes(b"temporary")
            observed=normal.cleanup_identity(root,"windows-x64")
            original=normal.shutil.rmtree
            def raced(path,*,onerror):
                if attempt.call_count==1:
                    leaf.unlink()
                    err=self.vanished(leaf)
                    onerror(os.unlink,str(leaf),(type(err),err,None))
                    self.fail("callback must raise bounded retry marker, not swallow")
                original(path)
            with patch.object(normal.shutil,"rmtree",side_effect=raced) as attempt, \
                 patch.object(normal.time,"sleep") as sleep:
                normal.remove_owned_profile(root,"windows-x64",observed)
                self.assertEqual(attempt.call_count,2)
                sleep.assert_called_once_with(0.2)
            self.assertFalse(root.exists())

    def test_windows_cleanup_sdch_prefix_exact_network_leaf_only(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            root.mkdir()
            uuid="17b2cdfc-5957-42dd-996a-e7c334447830"
            leaf="Sdch Dictionaries"+uuid+".tmp"
            default=root/"EBWebView"/"Default"
            network=default/"Network"
            forbidden=(
                root/leaf,
                default/leaf,
                default/"Cache"/leaf,
                default/"IndexedDB"/leaf,
                network/"nested"/leaf,
                root/"EBWebView"/"Profile 1"/"Network"/leaf,
                network/("Other Dictionaries"+uuid+".tmp"),
                network/("Sdch Dictionaries "+uuid+".tmp"),
                network/"Sdch Dictionariesbad.tmp",
                network/("Sdch Dictionaries"+uuid+".db"),
                network/("Sdch Dictionaries"+uuid+".tmp-wal"),
            )
            for wrong in forbidden:
                wrong.parent.mkdir(parents=True,exist_ok=True)
            observed=normal.cleanup_identity(root,"windows-x64")
            for wrong in forbidden:
                with self.subTest(path=str(wrong.relative_to(root))):
                    err=self.vanished(wrong)
                    def raced(_,*,onerror):
                        onerror(os.unlink,str(wrong),(type(err),err,None))
                    with patch.object(normal.shutil,"rmtree",side_effect=raced) as remove, \
                         patch.object(normal.time,"sleep") as sleep:
                        with self.assertRaises(FileNotFoundError):
                            normal.remove_owned_profile(root,"windows-x64",observed)
                        self.assertEqual(remove.call_count,1)
                        sleep.assert_not_called()
                    self.assertTrue(root.exists())

    def test_windows_cleanup_reappeared_sdch_dictionary_not_removed(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            leaf=self.network_temp(root).with_name(
                "Sdch Dictionaries17b2cdfc-5957-42dd-996a-e7c334447830.tmp")
            observed=normal.cleanup_identity(root,"windows-x64")
            err=self.vanished(leaf)
            def raced(_,*,onerror):
                onerror(os.unlink,str(leaf),(type(err),err,None))
            with patch.object(normal.shutil,"rmtree",side_effect=raced) as remove, \
                 patch.object(normal.time,"sleep",side_effect=lambda _:leaf.write_bytes(b"replacement")):
                with self.assertRaisesRegex(ValueError,"profile-cleanup-descendant-changed"):
                    normal.remove_owned_profile(root,"windows-x64",observed)
                self.assertEqual(remove.call_count,1)
            self.assertEqual(leaf.read_bytes(),b"replacement")

    def test_windows_cleanup_observed_snapshot_unlink_race(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            leaf=self.cache_snapshot(root)
            leaf.write_bytes(b"temporary snapshot")
            observed=normal.cleanup_identity(root,"windows-x64")
            original=normal.shutil.rmtree
            def raced(path,*,onerror):
                if attempt.call_count==1:
                    leaf.unlink()
                    err=self.vanished(leaf)
                    onerror(os.unlink,str(leaf),(type(err),err,None))
                    self.fail("callback must raise bounded retry marker, not swallow")
                original(path)
            with patch.object(normal.shutil,"rmtree",side_effect=raced) as attempt, \
                 patch.object(normal.time,"sleep") as sleep:
                normal.remove_owned_profile(root,"windows-x64",observed)
                self.assertEqual(attempt.call_count,2)
                sleep.assert_called_once_with(0.2)
            self.assertFalse(root.exists())

    def test_windows_cleanup_snapshot_parent_replaced_not_retried(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            leaf=self.cache_snapshot(root)
            observed=normal.cleanup_identity(root,"windows-x64")
            err=self.vanished(leaf)
            displaced=leaf.parent.with_name("displaced")
            def raced(_,*,onerror):
                onerror(os.unlink,str(leaf),(type(err),err,None))
            def replace(_):
                leaf.parent.rename(displaced)
                leaf.parent.mkdir()
                (leaf.parent/"untouched").write_bytes(b"new directory")
            with patch.object(normal.shutil,"rmtree",side_effect=raced) as remove, \
                 patch.object(normal.time,"sleep",side_effect=replace):
                with self.assertRaisesRegex(ValueError,"profile-cleanup-descendant-changed"):
                    normal.remove_owned_profile(root,"windows-x64",observed)
                self.assertEqual(remove.call_count,1)
            self.assertEqual((leaf.parent/"untouched").read_bytes(),b"new directory")
            self.assertTrue(displaced.is_dir())

    def test_windows_cleanup_reappeared_snapshot_not_removed(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            leaf=self.cache_snapshot(root)
            observed=normal.cleanup_identity(root,"windows-x64")
            err=self.vanished(leaf)
            def raced(_,*,onerror):
                onerror(os.unlink,str(leaf),(type(err),err,None))
            with patch.object(normal.shutil,"rmtree",side_effect=raced) as remove, \
                 patch.object(normal.time,"sleep",side_effect=lambda _:leaf.write_bytes(b"replacement")):
                with self.assertRaisesRegex(ValueError,"profile-cleanup-descendant-changed"):
                    normal.remove_owned_profile(root,"windows-x64",observed)
                self.assertEqual(remove.call_count,1)
            self.assertEqual(leaf.read_bytes(),b"replacement")

    def no_vary_rmdir_error(self,path,code=145):
        error=OSError(errno.ENOTEMPTY,"synthetic nonempty directory",str(path))
        error.winerror=code
        return error

    def windows_creation_identity_fixture(self):
        # Linux ctime changes as children are removed. Simulate Windows
        # immutable creation time without hiding real dev/inode replacements.
        original=normal.cleanup_identity
        births={}
        def identity(path,platform):
            result=original(path,platform)
            if os.name!="nt" and platform=="windows-x64":
                return result[:2]+(births.setdefault(result[:2],result[2]),)
            return result
        return patch.object(normal,"cleanup_identity",side_effect=identity)

    def test_windows_cleanup_no_vary_rmdir_waits_only_for_known_leaf_to_vanish(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            leaf=self.cache_snapshot(root)
            child=leaf.parent
            leaf.write_bytes(b"temporary")
            error=self.no_vary_rmdir_error(child)
            original=normal.shutil.rmtree
            def raced(path,*,onerror):
                # Actual rmtree's rmdir callback, still in the one traversal.
                onerror(os.rmdir,str(child),(type(error),error,None))
                self.assertFalse(child.exists())
                original(path)
            with self.windows_creation_identity_fixture(), \
                 patch.object(normal.shutil,"rmtree",side_effect=raced) as remove, \
                 patch.object(normal.time,"sleep",side_effect=lambda _:leaf.unlink()) as sleep:
                observed=normal.cleanup_identity(root,"windows-x64")
                normal.remove_owned_profile(root,"windows-x64",observed)
                self.assertEqual(remove.call_count,1)
                sleep.assert_called_once_with(0.2)
            self.assertFalse(root.exists())

    def test_windows_cleanup_default_rmdir_waits_only_for_observed_temp_to_vanish(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            child=root/"EBWebView"/"Default"
            child.mkdir(parents=True)
            leaf=child/"Preferences12345678-1234-1234-1234-123456789abc.tmp"
            leaf.write_bytes(b"temporary")
            error=self.no_vary_rmdir_error(child)
            original=normal.shutil.rmtree
            def raced(path,*,onerror):
                onerror(os.rmdir,str(child),(type(error),error,None))
                self.assertFalse(child.exists())
                original(path)
            with self.windows_creation_identity_fixture(), \
                 patch.object(normal.shutil,"rmtree",side_effect=raced) as remove, \
                 patch.object(normal.time,"sleep",side_effect=lambda _:leaf.unlink()) as sleep:
                observed=normal.cleanup_identity(root,"windows-x64")
                normal.remove_owned_profile(root,"windows-x64",observed)
                self.assertEqual(remove.call_count,1)
                sleep.assert_called_once_with(0.2)
            self.assertFalse(root.exists())

    def test_windows_cleanup_default_unknown_or_changed_content_never_removed(self):
        for mode in ("unknown","new-leaf","replaced-dir","replaced-parent","persistent"):
            with self.subTest(mode=mode), tempfile.TemporaryDirectory() as tmp:
                root=Path(tmp).resolve()/"owned"
                child=root/"EBWebView"/"Default"
                child.mkdir(parents=True)
                leaf=child/("Preferences" if mode=="unknown" else "12345678-1234-1234-1234-123456789abc.tmp")
                leaf.write_bytes(b"keep")
                error=self.no_vary_rmdir_error(child)
                def raced(_,*,onerror):
                    onerror(os.rmdir,str(child),(type(error),error,None))
                def mutate(_):
                    if mode=="new-leaf":
                        (child/"22345678-1234-1234-1234-123456789abc.tmp").write_bytes(b"new")
                    elif mode in ("replaced-dir","replaced-parent"):
                        replaced=child if mode=="replaced-dir" else child.parent
                        replaced.rename(replaced.with_name("displaced"))
                        child.mkdir(parents=True)
                        leaf.write_bytes(b"foreign")
                with self.windows_creation_identity_fixture(), \
                     patch.object(normal.shutil,"rmtree",side_effect=raced) as remove, \
                     patch.object(normal.time,"sleep",side_effect=mutate) as sleep, \
                     patch.object(normal.time,"monotonic",side_effect=[0,0,0.1,0.2,0.3,5.1]):
                    observed=normal.cleanup_identity(root,"windows-x64")
                    with self.assertRaises((OSError,ValueError)):
                        normal.remove_owned_profile(root,"windows-x64",observed)
                    self.assertEqual(remove.call_count,1)
                    if mode=="unknown":sleep.assert_called_once_with(0.2)
                self.assertTrue(leaf.exists())

    def test_windows_cleanup_default_observes_unknown_ordinary_leaf_until_absent(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            child=root/"EBWebView"/"Default"
            child.mkdir(parents=True)
            leaf=child/"private-unknown.db"
            leaf.write_bytes(b"producer-owned; cleanup must not unlink")
            error=self.no_vary_rmdir_error(child)
            original_remove=normal.shutil.rmtree
            original_unlink=Path.unlink
            def raced(path,*,onerror):
                onerror(os.rmdir,str(child),(type(error),error,None))
                self.assertFalse(child.exists())
                original_remove(path)
            with self.windows_creation_identity_fixture(), \
                 patch.object(normal.shutil,"rmtree",side_effect=raced) as remove, \
                 patch.object(Path,"unlink",autospec=True,side_effect=original_unlink) as unlink, \
                 patch.object(normal.time,"sleep",side_effect=lambda _:leaf.unlink()) as sleep, \
                 patch("builtins.print") as diagnostic:
                observed=normal.cleanup_identity(root,"windows-x64")
                normal.remove_owned_profile(root,"windows-x64",observed)
                self.assertEqual(remove.call_count,1)
                sleep.assert_called_once_with(0.2)
                unlink.assert_called_once_with(leaf)  # only producer fixture
                self.assertEqual([c.args for c in diagnostic.call_args_list],[
                    ("profile-cleanup-default-unknown-ordinary-observed",),
                    ("profile-cleanup-default-unknown-ordinary-disappeared",)])
            self.assertFalse(root.exists())

    def test_windows_cleanup_default_unknown_replacement_and_nonregular_refused(self):
        for mode in ("replace","directory","hardlink","reparse","reappear","unobserved","inaccessible"):
            with self.subTest(mode=mode), tempfile.TemporaryDirectory() as tmp:
                root=Path(tmp).resolve()/"owned"
                child=root/"EBWebView"/"Default"
                child.mkdir(parents=True)
                leaf=child/"private-unknown.db"
                other=child/"another-unknown.db"
                if mode=="directory":
                    leaf.mkdir()
                else:
                    leaf.write_bytes(b"keep")
                if mode=="hardlink":
                    os.link(leaf,other)
                if mode=="reappear":
                    other.write_bytes(b"other")
                error=self.no_vary_rmdir_error(child)
                original_scan=normal.os.scandir
                original_lstat=Path.lstat
                ticks=0
                def raced(_,*,onerror):
                    onerror(os.rmdir,str(child),(type(error),error,None))
                def mutate(_):
                    nonlocal ticks
                    ticks+=1
                    if mode=="replace":
                        leaf.rename(root/"preserved")
                        leaf.write_bytes(b"replacement")
                    elif mode=="reappear":
                        if ticks==1:
                            leaf.rename(root/"preserved")
                        else:
                            (root/"preserved").rename(leaf)
                def scan(path):
                    if mode=="unobserved" and Path(path)==child:
                        with original_scan(path) as entries:
                            snapshot=list(entries)
                        leaf.unlink()
                        return nullcontext(iter(snapshot))
                    return original_scan(path)
                def lstat(path,*args,**kwargs):
                    if path==leaf and mode=="inaccessible":
                        raise PermissionError(errno.EACCES,"synthetic denied",str(leaf))
                    meta=original_lstat(path,*args,**kwargs)
                    if path==leaf and mode=="reparse":
                        result=Mock(wraps=meta)
                        result.st_mode=meta.st_mode
                        result.st_file_attributes=0x400
                        return result
                    return meta
                with self.windows_creation_identity_fixture(), \
                     patch.object(normal.shutil,"rmtree",side_effect=raced) as remove, \
                     patch.object(normal.os,"scandir",side_effect=scan), \
                     patch.object(Path,"lstat",lstat), \
                     patch.object(normal.os,"rmdir") as rmdir, \
                     patch.object(normal.time,"sleep",side_effect=mutate) as sleep, \
                     patch("builtins.print") as diagnostic:
                    observed=normal.cleanup_identity(root,"windows-x64")
                    expected=("profile-cleanup-default-unknown-identity-unavailable" if mode in ("unobserved","inaccessible") else
                              "profile-cleanup-cache-content-unknown-nonregular" if mode in ("directory","hardlink","reparse") else
                              "profile-cleanup-cache-content-changed")
                    try:
                        normal.remove_owned_profile(root,"windows-x64",observed)
                    except ValueError as failure:
                        self.assertIn(expected,str(failure))
                        self.assertNotIn(str(leaf),"".join(traceback.format_exception(failure)))
                    else:
                        self.fail("unknown content must not be removed")
                    self.assertEqual(remove.call_count,1)
                    rmdir.assert_not_called()
                    self.assertNotIn(str(leaf),str(diagnostic.call_args_list))
                    if mode in ("directory","hardlink","reparse","unobserved","inaccessible"):
                        sleep.assert_not_called()
                if mode!="unobserved":
                    self.assertTrue(leaf.exists())
                if mode=="replace":
                    self.assertEqual((root/"preserved").read_bytes(),b"keep")

    def test_windows_cleanup_default_rmdir_no_late_recursive_retry(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            child=root/"EBWebView"/"Default"
            child.mkdir(parents=True)
            original_error=self.no_vary_rmdir_error(child)
            later=PermissionError(errno.EACCES,"synthetic sharing violation",str(root))
            later.winerror=32
            def raced(_,*,onerror):
                onerror(os.rmdir,str(child),(type(original_error),original_error,None))
                child.mkdir()
                (child/"foreign.db").write_bytes(b"keep")
                onerror(os.rmdir,str(root),(type(later),later,None))
            with self.windows_creation_identity_fixture(), \
                 patch.object(normal.shutil,"rmtree",side_effect=raced) as remove:
                observed=normal.cleanup_identity(root,"windows-x64")
                with self.assertRaisesRegex(ValueError,"profile-cleanup-cache-rewalk-refused"):
                    normal.remove_owned_profile(root,"windows-x64",observed)
                self.assertEqual(remove.call_count,1)
            self.assertEqual((child/"foreign.db").read_bytes(),b"keep")

    def test_windows_cleanup_no_vary_rmdir_success_late_retry_refused(self):
        # A later sharing violation or vanished sibling must not rewalk the
        # tree after the narrow rmdir succeeded, even if it is still absent
        # when the first traversal fails. Absence cannot bind a later walk.
        for late in ("sharing","missing"):
            for replacement in ("none","directory","ancestor"):
                with self.subTest(late=late,replacement=replacement), tempfile.TemporaryDirectory() as tmp:
                    root=Path(tmp).resolve()/"owned"
                    child=self.cache_snapshot(root).parent
                    sibling=child.parent/"12345678-1234-1234-1234-123456789abc.tmp"
                    error=self.no_vary_rmdir_error(child)
                    if late=="sharing":
                        later=PermissionError(errno.EACCES,"synthetic sharing violation",str(root))
                        later.winerror=32
                        func,path=os.rmdir,root
                    else:
                        later=self.vanished(sibling)
                        func,path=os.unlink,sibling
                    original=normal.shutil.rmtree
                    def raced(path_root,*,onerror):
                        if remove.call_count>1:
                            original(path_root)
                            return
                        onerror(os.rmdir,str(child),(type(error),error,None))
                        self.assertFalse(child.exists())
                        if replacement=="directory":
                            child.mkdir()
                            (child/"foreign.db").write_bytes(b"keep")
                        elif replacement=="ancestor":
                            cache=child.parent
                            cache.rename(cache.with_name("displaced-cache"))
                            cache.mkdir()
                            child.mkdir()
                            (child/"foreign.db").write_bytes(b"keep")
                        onerror(func,str(path),(type(later),later,None))
                    with self.windows_creation_identity_fixture(), \
                         patch.object(normal.shutil,"rmtree",side_effect=raced) as remove, \
                         patch.object(normal.time,"sleep") as sleep:
                        observed=normal.cleanup_identity(root,"windows-x64")
                        with self.assertRaisesRegex(ValueError,"profile-cleanup-cache-rewalk-refused") as refused:
                            normal.remove_owned_profile(root,"windows-x64",observed)
                        self.assertIs(refused.exception.__cause__,later)
                        self.assertEqual(remove.call_count,1)
                        sleep.assert_not_called()
                    self.assertTrue(root.exists())
                    if replacement!="none":
                        self.assertEqual((child/"foreign.db").read_bytes(),b"keep")

    def test_windows_cleanup_no_vary_rmdir_unknown_content_never_removed(self):
        for name,directory in (("unexpected.db",False),("unknown-subdir",True)):
            with self.subTest(name=name), tempfile.TemporaryDirectory() as tmp:
                root=Path(tmp).resolve()/"owned"
                child=self.cache_snapshot(root).parent
                unexpected=child/name
                if directory:
                    unexpected.mkdir()
                else:
                    unexpected.write_bytes(b"keep")
                error=self.no_vary_rmdir_error(child)
                def raced(_,*,onerror):
                    onerror(os.rmdir,str(child),(type(error),error,None))
                with self.windows_creation_identity_fixture(), \
                     patch.object(normal.shutil,"rmtree",side_effect=raced) as remove, \
                     patch.object(normal.time,"monotonic",side_effect=[0,0,0.1,0.2,5.1]), \
                     patch.object(normal.time,"sleep") as sleep:
                    observed=normal.cleanup_identity(root,"windows-x64")
                    with self.assertRaisesRegex(ValueError,"profile-cleanup-cache-content"):
                        normal.remove_owned_profile(root,"windows-x64",observed)
                    self.assertEqual(remove.call_count,1)
                    if directory:
                        sleep.assert_not_called()
                    else:
                        sleep.assert_called_once_with(0.2)
                self.assertTrue(unexpected.exists())

    def test_windows_cleanup_no_vary_rmdir_observes_unknown_ordinary_leaf_until_absent(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            child=self.cache_snapshot(root).parent
            leaf=child/"unexpected-transient.baf"
            leaf.write_bytes(b"producer-owned, never unlinked by cleanup")
            error=self.no_vary_rmdir_error(child)
            original=normal.shutil.rmtree
            def raced(path,*,onerror):
                onerror(os.rmdir,str(child),(type(error),error,None))
                self.assertFalse(child.exists())
                original(path)
            with self.windows_creation_identity_fixture(), \
                 patch.object(normal.shutil,"rmtree",side_effect=raced) as remove, \
                 patch.object(normal.time,"sleep",side_effect=lambda _:leaf.unlink()) as sleep:
                observed=normal.cleanup_identity(root,"windows-x64")
                normal.remove_owned_profile(root,"windows-x64",observed)
                self.assertEqual(remove.call_count,1)
                sleep.assert_called_once_with(0.2)
            self.assertFalse(root.exists())

    def test_windows_cleanup_no_vary_rmdir_enumerated_unknown_leaf_vanished(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            child=self.cache_snapshot(root).parent
            leaf=child/"unexpected-transient.baf"
            leaf.write_bytes(b"producer removes this, not cleanup")
            error=self.no_vary_rmdir_error(child)
            original_scan=normal.os.scandir
            original_remove=normal.shutil.rmtree
            original_rmdir=normal.os.rmdir
            def scan(path):
                if isinstance(path,(str,Path)) and Path(path)==child:
                    # Real DirEntry snapshot; producer exits and its file
                    # vanishes between enumeration and the no-follow probe.
                    with original_scan(path) as entries:
                        snapshot=list(entries)
                    self.assertEqual([entry.name for entry in snapshot],[leaf.name])
                    leaf.unlink()
                    return nullcontext(iter(snapshot))
                return original_scan(path)
            def raced(path,*,onerror):
                onerror(os.rmdir,str(child),(type(error),error,None))
                self.assertFalse(child.exists())
                original_remove(path)
            with self.windows_creation_identity_fixture(), \
                 patch.object(normal.os,"scandir",side_effect=scan), \
                 patch.object(normal.shutil,"rmtree",side_effect=raced) as remove, \
                 patch.object(normal.os,"rmdir",wraps=original_rmdir) as rmdir, \
                 patch.object(normal.time,"sleep") as sleep:
                observed=normal.cleanup_identity(root,"windows-x64")
                normal.remove_owned_profile(root,"windows-x64",observed)
                self.assertEqual(remove.call_count,1)
                self.assertIn(((child,),{}),[(call.args,call.kwargs) for call in rmdir.call_args_list])
                sleep.assert_not_called()
            self.assertFalse(root.exists())

    def test_windows_cleanup_no_vary_rmdir_enumerated_unknown_leaf_reappeared_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            child=self.cache_snapshot(root).parent
            leaf=child/"unexpected-transient.baf"
            leaf.write_bytes(b"producer removes this, not cleanup")
            error=self.no_vary_rmdir_error(child)
            original_scan=normal.os.scandir
            original_lstat=Path.lstat
            probes=0
            def scan(path):
                self.assertEqual(Path(path),child)
                with original_scan(path) as entries:
                    snapshot=list(entries)
                leaf.unlink()
                return nullcontext(iter(snapshot))
            def lstat(path,*args,**kwargs):
                nonlocal probes
                if path==leaf:
                    probes+=1
                    if probes==2:
                        leaf.write_bytes(b"replacement must remain")
                return original_lstat(path,*args,**kwargs)
            def raced(_,*,onerror):
                onerror(os.rmdir,str(child),(type(error),error,None))
            with self.windows_creation_identity_fixture(), \
                 patch.object(normal.os,"scandir",side_effect=scan), \
                 patch.object(Path,"lstat",lstat), \
                 patch.object(normal.shutil,"rmtree",side_effect=raced) as remove, \
                 patch.object(normal.os,"rmdir") as rmdir, \
                 patch.object(normal.time,"sleep") as sleep:
                observed=normal.cleanup_identity(root,"windows-x64")
                with self.assertRaisesRegex(ValueError,"profile-cleanup-cache-content-absence-unproven"):
                    normal.remove_owned_profile(root,"windows-x64",observed)
                self.assertEqual(remove.call_count,1)
                rmdir.assert_not_called()
                sleep.assert_not_called()
            self.assertEqual(leaf.read_bytes(),b"replacement must remain")

    def test_windows_cleanup_no_vary_rmdir_persistent_known_leaf_deadline(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            leaf=self.cache_snapshot(root)
            leaf.write_bytes(b"keep until producer exits")
            child=leaf.parent
            error=self.no_vary_rmdir_error(child)
            def raced(_,*,onerror):
                onerror(os.rmdir,str(child),(type(error),error,None))
            with self.windows_creation_identity_fixture(), \
                 patch.object(normal.shutil,"rmtree",side_effect=raced) as remove, \
                 patch.object(normal.time,"monotonic",side_effect=[0,0,0.1,0.2,5.1]), \
                 patch.object(normal.time,"sleep") as sleep:
                observed=normal.cleanup_identity(root,"windows-x64")
                with self.assertRaises(OSError) as raised:
                    normal.remove_owned_profile(root,"windows-x64",observed)
                self.assertIs(raised.exception,error)
                self.assertEqual(remove.call_count,1)
                sleep.assert_called_once_with(0.2)
            self.assertEqual(leaf.read_bytes(),b"keep until producer exits")

    def test_windows_cleanup_no_vary_rmdir_reappearing_known_leaf_never_removed(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            leaf=self.cache_snapshot(root)
            child=leaf.parent
            leaf.write_bytes(b"temporary")
            error=self.no_vary_rmdir_error(child)
            def raced(_,*,onerror):
                onerror(os.rmdir,str(child),(type(error),error,None))
            def rmdir(path):
                self.assertEqual(path,child)
                # Atomic empty check lost a race: the known entry reappeared.
                leaf.write_bytes(b"replacement")
                raise self.no_vary_rmdir_error(path)
            def wait(_):
                if sleep.call_count==1:
                    leaf.unlink()
            with self.windows_creation_identity_fixture(), \
                 patch.object(normal.shutil,"rmtree",side_effect=raced) as remove, \
                 patch.object(normal.os,"rmdir",side_effect=rmdir) as retry, \
                 patch.object(normal.time,"sleep",side_effect=wait) as sleep:
                observed=normal.cleanup_identity(root,"windows-x64")
                with self.assertRaisesRegex(ValueError,"profile-cleanup-cache-content-changed"):
                    normal.remove_owned_profile(root,"windows-x64",observed)
                self.assertEqual(remove.call_count,1)
                retry.assert_called_once_with(child)
            self.assertEqual(leaf.read_bytes(),b"replacement")

    def test_windows_cleanup_no_vary_rmdir_directory_and_parent_identity_changed(self):
        for parent_only in (False,True):
            with self.subTest(parent_only=parent_only), tempfile.TemporaryDirectory() as tmp:
                root=Path(tmp).resolve()/"owned"
                leaf=self.cache_snapshot(root)
                child=leaf.parent
                leaf.write_bytes(b"temporary")
                error=self.no_vary_rmdir_error(child)
                def raced(_,*,onerror):
                    onerror(os.rmdir,str(child),(type(error),error,None))
                def replace(_):
                    if parent_only:
                        cache=child.parent
                        displaced=cache.with_name("displaced-cache")
                        cache.rename(displaced)
                        cache.mkdir()
                        # Same target inode, but parent identity changed.
                        (displaced/child.name).rename(child)
                    else:
                        child.rename(child.with_name("displaced"))
                        child.mkdir()
                        leaf.write_bytes(b"replacement")
                with self.windows_creation_identity_fixture(), \
                     patch.object(normal.shutil,"rmtree",side_effect=raced) as remove, \
                     patch.object(normal.os,"rmdir") as retry, \
                     patch.object(normal.time,"sleep",side_effect=replace):
                    observed=normal.cleanup_identity(root,"windows-x64")
                    with self.assertRaisesRegex(ValueError,"profile-cleanup-cache-directory-changed"):
                        normal.remove_owned_profile(root,"windows-x64",observed)
                    self.assertEqual(remove.call_count,1)
                    retry.assert_not_called()
                self.assertEqual(leaf.read_bytes(),b"temporary" if parent_only else b"replacement")

    def test_windows_cleanup_no_vary_rmdir_wrong_callback_unobserved_or_path_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            child=self.cache_snapshot(root).parent
            wrong=child.parent/"other"
            wrong.mkdir()
            cases=((os.unlink,child,child,145),
                   (os.rmdir,wrong,wrong,145),
                   (os.rmdir,child,wrong,145),
                   (os.rmdir,child,child,3))
            with self.windows_creation_identity_fixture():
                observed=normal.cleanup_identity(root,"windows-x64")
                for func,path,filename,code in cases:
                    with self.subTest(func=func.__name__,path=str(path),code=code):
                        error=self.no_vary_rmdir_error(filename,code)
                        def raced(_,*,onerror):
                            onerror(func,str(path),(type(error),error,None))
                        with patch.object(normal.shutil,"rmtree",side_effect=raced) as remove, \
                             patch.object(normal.time,"sleep") as sleep:
                            with self.assertRaises(OSError) as raised:
                                normal.remove_owned_profile(root,"windows-x64",observed)
                            self.assertIs(raised.exception,error)
                            self.assertEqual(remove.call_count,1)
                            sleep.assert_not_called()
                # Directory absent at pre-traversal observation, then created.
                child.rmdir()
                error=self.no_vary_rmdir_error(child)
                def appeared(_,*,onerror):
                    child.mkdir()
                    onerror(os.rmdir,str(child),(type(error),error,None))
                with patch.object(normal.shutil,"rmtree",side_effect=appeared) as remove, \
                     patch.object(normal.time,"sleep") as sleep:
                    with self.assertRaises(OSError):
                        normal.remove_owned_profile(root,"windows-x64",observed)
                    self.assertEqual(remove.call_count,1)
                    sleep.assert_not_called()
                self.assertTrue(child.exists())

    def test_windows_cleanup_no_vary_rmdir_other_retry_error_does_not_rewalk(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            child=self.cache_snapshot(root).parent
            error=self.no_vary_rmdir_error(child)
            sharing=PermissionError(errno.EACCES,"synthetic sharing violation",str(child))
            sharing.winerror=32
            def raced(_,*,onerror):
                onerror(os.rmdir,str(child),(type(error),error,None))
            with self.windows_creation_identity_fixture(), \
                 patch.object(normal.shutil,"rmtree",side_effect=raced) as remove, \
                 patch.object(normal.os,"rmdir",side_effect=sharing) as retry, \
                 patch.object(normal.time,"sleep") as sleep:
                observed=normal.cleanup_identity(root,"windows-x64")
                with self.assertRaisesRegex(ValueError,"profile-cleanup-cache-rmdir-refused"):
                    normal.remove_owned_profile(root,"windows-x64",observed)
                self.assertEqual(remove.call_count,1)
                retry.assert_called_once_with(child)
                sleep.assert_not_called()
            self.assertTrue(child.is_dir())

    @unittest.skipUnless(os.name != "nt", "unprivileged symlink fixture")
    def test_windows_cleanup_no_vary_rmdir_known_name_symlink_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            leaf=self.cache_snapshot(root)
            child=leaf.parent
            foreign=Path(tmp).resolve()/"unrelated"
            foreign.write_bytes(b"keep")
            leaf.symlink_to(foreign)
            error=self.no_vary_rmdir_error(child)
            def raced(_,*,onerror):
                onerror(os.rmdir,str(child),(type(error),error,None))
            with self.windows_creation_identity_fixture(), \
                 patch.object(normal.shutil,"rmtree",side_effect=raced) as remove, \
                 patch.object(normal.time,"sleep") as sleep:
                observed=normal.cleanup_identity(root,"windows-x64")
                with self.assertRaisesRegex(ValueError,"profile-cleanup-cache-content"):
                    normal.remove_owned_profile(root,"windows-x64",observed)
                self.assertEqual(remove.call_count,1)
                sleep.assert_not_called()
            self.assertTrue(leaf.is_symlink())
            self.assertEqual(foreign.read_bytes(),b"keep")

    def test_windows_cleanup_other_snapshot_cache_paths_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            leaf=self.cache_snapshot(root)
            observed=normal.cleanup_identity(root,"windows-x64")
            wrong_paths=(leaf.with_name("snapshot.baf"),leaf.with_suffix(".tmp"),
                         leaf.with_name("arbitrary.baf"),leaf.parent.parent/leaf.name,
                         root/leaf.name,
                         root/"EBWebView"/"Other"/"Cache"/"No_Vary_Search"/leaf.name)
            for wrong in wrong_paths:
                with self.subTest(path=wrong.name):
                    err=self.vanished(wrong)
                    def raced(_,*,onerror):
                        onerror(os.unlink,str(wrong),(type(err),err,None))
                    with patch.object(normal.shutil,"rmtree",side_effect=raced) as remove, \
                         patch.object(normal.time,"sleep") as sleep:
                        with self.assertRaises(FileNotFoundError):
                            normal.remove_owned_profile(root,"windows-x64",observed)
                        self.assertEqual(remove.call_count,1)
                        sleep.assert_not_called()
                    self.assertTrue(root.exists())

    def test_windows_cleanup_default_and_nested_cache_uuid_unlink_races(self):
        bases=(("EBWebView","Default"),
               ("EBWebView","Default","Network","owned-cache-subdir"),
               ("EBWebView","Default","Cache","nested","subdirectory"))
        for parts in bases:
            with self.subTest(parts=parts), tempfile.TemporaryDirectory() as tmp:
                root=Path(tmp).resolve()/"owned"
                parent=root.joinpath(*parts)
                parent.mkdir(parents=True)
                leaf=parent/"654C64E0-B770-4A56-A2DA-3BCF75EF1C04.TMP"
                leaf.write_bytes(b"temporary")
                observed=normal.cleanup_identity(root,"windows-x64")
                original=normal.shutil.rmtree
                def raced(path,*,onerror):
                    if attempt.call_count==1:
                        leaf.unlink()
                        err=self.vanished(leaf)
                        onerror(os.unlink,str(leaf),(type(err),err,None))
                        self.fail("callback must trigger bounded retry")
                    original(path)
                with patch.object(normal.shutil,"rmtree",side_effect=raced) as attempt, \
                     patch.object(normal.time,"sleep") as sleep:
                    normal.remove_owned_profile(root,"windows-x64",observed)
                    self.assertEqual(attempt.call_count,2)
                    sleep.assert_called_once_with(0.2)
                self.assertFalse(root.exists())

    def test_windows_cleanup_preferences_uuid_unlink_race(self):
        for name in ("Preferences4bb2d939-ac7d-4559-9c20-2e98926399c5.tmp",
                     "Preferences.bak70b0548f-f501-45af-a1b6-5481d7ef3823.tmp",
                     "Secure Preferences.bak12345678-1234-1234-1234-123456789abc.tmp"):
            with self.subTest(name=name):
                with tempfile.TemporaryDirectory() as tmp:
                    root=Path(tmp).resolve()/"owned"
                    parent=root/"EBWebView"/"Default"
                    parent.mkdir(parents=True)
                    leaf=parent/name
                    leaf.write_bytes(b"temporary")
                    observed=normal.cleanup_identity(root,"windows-x64")
                    original=normal.shutil.rmtree
                    def raced(path,*,onerror):
                        if attempt.call_count==1:
                            leaf.unlink()
                            err=self.vanished(leaf)
                            onerror(os.unlink,str(leaf),(type(err),err,None))
                            self.fail("callback must trigger bounded retry")
                        original(path)
                    with patch.object(normal.shutil,"rmtree",side_effect=raced) as attempt, \
                         patch.object(normal.time,"sleep") as sleep:
                        normal.remove_owned_profile(root,"windows-x64",observed)
                        self.assertEqual(attempt.call_count,2)
                        sleep.assert_called_once_with(0.2)
                    self.assertFalse(root.exists())

    def test_windows_cleanup_preferences_backup_uuid_foreign_and_changed_root_refused(self):
        name="Preferences.bak70b0548f-f501-45af-a1b6-5481d7ef3823.tmp"
        with tempfile.TemporaryDirectory() as tmp:
            base=Path(tmp).resolve()
            root=base/"owned"
            leaf=root/"EBWebView"/"Default"/name
            leaf.parent.mkdir(parents=True)
            observed=normal.cleanup_identity(root,"windows-x64")
            foreign=base/"foreign"/"EBWebView"/"Default"/name
            foreign.parent.mkdir(parents=True)
            sentinel=foreign.parent/"untouched"
            sentinel.write_bytes(b"keep")
            error=self.vanished(foreign)
            def foreign_race(_,*,onerror):
                onerror(os.unlink,str(foreign),(type(error),error,None))
            with patch.object(normal.shutil,"rmtree",side_effect=foreign_race) as remove, \
                 patch.object(normal.time,"sleep") as sleep:
                with self.assertRaises(FileNotFoundError):
                    normal.remove_owned_profile(root,"windows-x64",observed)
                self.assertEqual(remove.call_count,1)
                sleep.assert_not_called()
            self.assertEqual(sentinel.read_bytes(),b"keep")

            error=self.vanished(leaf)
            def owned_race(_,*,onerror):
                onerror(os.unlink,str(leaf),(type(error),error,None))
            old=base/"original-owned"
            replacement=root/"untouched"
            def replace_root(_):
                root.rename(old)
                root.mkdir()
                replacement.write_bytes(b"keep replacement")
            with patch.object(normal.shutil,"rmtree",side_effect=owned_race) as remove, \
                 patch.object(normal.time,"sleep",side_effect=replace_root) as sleep:
                with self.assertRaisesRegex(ValueError,"profile-cleanup-identity"):
                    normal.remove_owned_profile(root,"windows-x64",observed)
                self.assertEqual(remove.call_count,1)
                sleep.assert_called_once_with(0.2)
            self.assertEqual(replacement.read_bytes(),b"keep replacement")
            self.assertTrue(old.is_dir())
            self.assertEqual(sentinel.read_bytes(),b"keep")

    def test_windows_cleanup_secure_preferences_backup_identity_and_reappearance_refused(self):
        name="Secure Preferences.bak12345678-1234-1234-1234-123456789abc.tmp"
        for mode in ("present","foreign","mismatched","wrong-error","reappeared","replaced-parent","replaced-root"):
            with self.subTest(mode=mode), tempfile.TemporaryDirectory() as tmp:
                base=Path(tmp).resolve()
                root=base/"owned"
                leaf=root/"EBWebView"/"Default"/name
                leaf.parent.mkdir(parents=True)
                foreign=base/"foreign"/"EBWebView"/"Default"/name
                foreign.parent.mkdir(parents=True)
                sentinel=foreign.parent/"untouched"
                sentinel.write_bytes(b"foreign")
                if mode=="present":
                    leaf.write_bytes(b"present")
                observed=normal.cleanup_identity(root,"windows-x64")
                error=self.vanished(foreign if mode in ("foreign","mismatched") else leaf,
                                    code=3 if mode=="wrong-error" else 2)
                def raced(_,*,onerror):
                    path=foreign if mode=="foreign" else leaf
                    onerror(os.unlink,str(path),(type(error),error,None))
                def mutate(_):
                    if mode=="reappeared":
                        leaf.write_bytes(b"replacement")
                    elif mode in ("replaced-parent","replaced-root"):
                        replaced=leaf.parent if mode=="replaced-parent" else root
                        replaced.rename(replaced.with_name("displaced"))
                        leaf.parent.mkdir(parents=True)
                        leaf.write_bytes(b"replacement")
                with self.windows_creation_identity_fixture(), \
                     patch.object(normal.shutil,"rmtree",side_effect=raced) as remove, \
                     patch.object(normal.time,"sleep",side_effect=mutate) as sleep:
                    if mode in ("reappeared","replaced-parent","replaced-root"):
                        with self.assertRaisesRegex(ValueError,"profile-cleanup-(descendant-changed|identity)"):
                            normal.remove_owned_profile(root,"windows-x64",observed)
                        sleep.assert_called_once_with(0.2)
                        self.assertEqual(leaf.read_bytes(),b"replacement")
                    else:
                        with self.assertRaises(FileNotFoundError):
                            normal.remove_owned_profile(root,"windows-x64",observed)
                        sleep.assert_not_called()
                        if mode=="present":
                            self.assertEqual(leaf.read_bytes(),b"present")
                    self.assertEqual(remove.call_count,1)
                self.assertEqual(sentinel.read_bytes(),b"foreign")
                self.assertTrue(root.exists())

    def test_windows_cleanup_local_state_uuid_unlink_race(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            parent=root/"EBWebView"
            parent.mkdir(parents=True)
            leaf=parent/"Local State7776a50f-9af4-49a9-83ea-4ac41dc5975e.tmp"
            leaf.write_bytes(b"temporary")
            observed=normal.cleanup_identity(root,"windows-x64")
            original=normal.shutil.rmtree
            def raced(path,*,onerror):
                if attempt.call_count==1:
                    leaf.unlink()
                    err=self.vanished(leaf)
                    onerror(os.unlink,str(leaf),(type(err),err,None))
                    self.fail("callback must trigger bounded retry")
                original(path)
            with patch.object(normal.shutil,"rmtree",side_effect=raced) as attempt, \
                 patch.object(normal.time,"sleep") as sleep:
                normal.remove_owned_profile(root,"windows-x64",observed)
                self.assertEqual(attempt.call_count,2)
                sleep.assert_called_once_with(0.2)
            self.assertFalse(root.exists())

    def test_windows_cleanup_bookmark_ordering_uuid_unlink_race(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            parent=root/"EBWebView"/"Default"
            parent.mkdir(parents=True)
            leaf=parent/"BookmarkMergedSurfaceOrderinga69ce66e-02e8-4b3f-85b3-5c55c205718d.tmp"
            leaf.write_bytes(b"temporary")
            observed=normal.cleanup_identity(root,"windows-x64")
            original=normal.shutil.rmtree
            def raced(path,*,onerror):
                if attempt.call_count==1:
                    leaf.unlink()
                    err=self.vanished(leaf)
                    onerror(os.unlink,str(leaf),(type(err),err,None))
                    self.fail("callback must trigger bounded retry")
                original(path)
            with patch.object(normal.shutil,"rmtree",side_effect=raced) as attempt, \
                 patch.object(normal.time,"sleep") as sleep:
                normal.remove_owned_profile(root,"windows-x64",observed)
                self.assertEqual(attempt.call_count,2)
                sleep.assert_called_once_with(0.2)
            self.assertFalse(root.exists())

    def test_windows_cleanup_lockfile_unlink_race(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            parent=root/"EBWebView"
            parent.mkdir(parents=True)
            leaf=parent/"lockfile"
            leaf.write_bytes(b"temporary")
            observed=normal.cleanup_identity(root,"windows-x64")
            original=normal.shutil.rmtree
            def raced(path,*,onerror):
                if attempt.call_count==1:
                    leaf.unlink()
                    err=self.vanished(leaf)
                    onerror(os.unlink,str(leaf),(type(err),err,None))
                    self.fail("callback must trigger bounded retry")
                original(path)
            with patch.object(normal.shutil,"rmtree",side_effect=raced) as attempt, \
                 patch.object(normal.time,"sleep") as sleep:
                normal.remove_owned_profile(root,"windows-x64",observed)
                self.assertEqual(attempt.call_count,2)
                sleep.assert_called_once_with(0.2)
            self.assertFalse(root.exists())

    def test_windows_cleanup_uuid_temp_forbidden_siblings_and_non_temp_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            root.mkdir()
            uuid="654c64e0-b770-4a56-a2da-3bcf75ef1c04"
            forbidden=(
                root/"EBWebView"/"Default"/"IndexedDB"/(uuid+".tmp"),
                root/"EBWebView"/"Default"/"Local Storage"/(uuid+".tmp"),
                root/"EBWebView"/"Profile 1"/"Network"/(uuid+".tmp"),
                root/"foreign"/"Default"/"Cache"/(uuid+".tmp"),
                root/"EBWebView"/(uuid+".tmp"),
                root/"EBWebView"/"Default"/"arbitrary.tmp",
                root/"EBWebView"/"Default"/"Preferences",
                root/"EBWebView"/"Local State",
                root/"EBWebView"/"Local State.tmp",
                root/"EBWebView"/("Local State-"+uuid+".tmp"),
                root/"EBWebView"/("Local State"+uuid+".tmp-wal"),
                root/"EBWebView"/("Other State"+uuid+".tmp"),
                root/"EBWebView"/"Default"/("Local State"+uuid+".tmp"),
                root/"foreign"/("Local State"+uuid+".tmp"),
                root/("Local State"+uuid+".tmp"),
                root/"EBWebView"/"Local Statenot-a-uuid.tmp",
                root/"EBWebView"/"Default"/"lockfile",
                root/"EBWebView"/"lockfile.tmp",
                root/"foreign"/"lockfile",
                root/"lockfile",
                root/"EBWebView"/"Default"/"Preferences.tmp",
                root/"EBWebView"/"Default"/("Preferences-"+uuid+".tmp"),
                root/"EBWebView"/"Default"/"Preferences.bak",
                root/"EBWebView"/"Default"/"Preferences.bak.tmp",
                root/"EBWebView"/"Default"/"Preferences.baknot-a-uuid.tmp",
                root/"EBWebView"/"Default"/("Preferences.bak-"+uuid+".tmp"),
                root/"EBWebView"/"Default"/("Preferences.bak"+uuid+".tmp-wal"),
                root/"EBWebView"/"Default"/"Cache"/("Preferences.bak"+uuid+".tmp"),
                root/"EBWebView"/"Default"/"Network"/("Preferences.bak"+uuid+".tmp"),
                root/"EBWebView"/"Profile 1"/("Preferences.bak"+uuid+".tmp"),
                root/"EBWebView"/("Preferences.bak"+uuid+".tmp"),
                root/"EBWebView"/"Default"/"Secure Preferences",
                root/"EBWebView"/"Default"/"Secure Preferences.bak",
                root/"EBWebView"/"Default"/"Secure Preferences.bak.tmp",
                root/"EBWebView"/"Default"/("Secure Preferences"+uuid+".tmp"),
                root/"EBWebView"/"Default"/("Secure Preferences.bak-"+uuid+".tmp"),
                root/"EBWebView"/"Default"/("Secure Preferences.bak"+uuid+".tmp-wal"),
                root/"EBWebView"/"Default"/("Secure Preferences.bak"+uuid+".db"),
                root/"EBWebView"/"Default"/"Secure Preferences.baknot-a-uuid.tmp",
                root/"EBWebView"/"Default"/("Insecure Preferences.bak"+uuid+".tmp"),
                root/"EBWebView"/"Default"/("SecurePreferences.bak"+uuid+".tmp"),
                root/"EBWebView"/"Default"/"Cache"/("Secure Preferences.bak"+uuid+".tmp"),
                root/"EBWebView"/"Default"/"Network"/("Secure Preferences.bak"+uuid+".tmp"),
                root/"EBWebView"/"Default"/"IndexedDB"/("Secure Preferences.bak"+uuid+".tmp"),
                root/"EBWebView"/"Profile 1"/("Secure Preferences.bak"+uuid+".tmp"),
                root/"EBWebView"/("Secure Preferences.bak"+uuid+".tmp"),
                root/"EBWebView"/"Default"/("Other"+uuid+".tmp"),
                root/"EBWebView"/"Default"/("Preferences"+uuid+".tmp-wal"),
                root/"EBWebView"/"Default"/("bookmarkmergedsurfaceordering"+uuid+".tmp-wal"),
                root/"EBWebView"/"Default"/("bookmarkmergedsurfaceordering"+uuid+".db"),
                root/"EBWebView"/"Default"/"BookmarkMergedSurfaceOrderingnot-a-uuid.tmp",
                root/"EBWebView"/"Default"/("OtherOrdering"+uuid+".tmp"),
                root/"EBWebView"/("BookmarkMergedSurfaceOrdering"+uuid+".tmp"),
                root/"EBWebView"/"Default"/"Cache"/("bookmarkmergedsurfaceordering"+uuid+".tmp"),
                root/"EBWebView"/"Default"/"Cache"/("Preferences"+uuid+".tmp"),
                root/"EBWebView"/"Profile 1"/("Preferences"+uuid+".tmp"),
                root/"EBWebView"/"Default"/"Cache"/"arbitrary.tmp",
                root/"EBWebView"/"Default"/"Cache"/(uuid+".sqlite"),
                root/"EBWebView"/"Default"/"Network"/(uuid+".tmp-wal"),
                root/"EBWebView"/"Default"/"Cache"/"not-a-uuid.tmp",
                root/"EBWebView"/"Default"/"Cache"/"No_Vary_Search"/"snapshot-old.baf",
            )
            for leaf in forbidden:
                leaf.parent.mkdir(parents=True,exist_ok=True)
            observed=normal.cleanup_identity(root,"windows-x64")
            for leaf in forbidden:
                with self.subTest(path=str(leaf.relative_to(root))):
                    err=self.vanished(leaf)
                    def raced(_,*,onerror):
                        onerror(os.unlink,str(leaf),(type(err),err,None))
                    with patch.object(normal.shutil,"rmtree",side_effect=raced) as remove, \
                         patch.object(normal.time,"sleep") as sleep:
                        with self.assertRaises(FileNotFoundError):
                            normal.remove_owned_profile(root,"windows-x64",observed)
                        self.assertEqual(remove.call_count,1)
                        sleep.assert_not_called()

    def test_windows_cleanup_different_uuid_cache_churn_bounded(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            network=self.network_temp(root)
            direct=root/"EBWebView"/"Default"/"654c64e0-b770-4a56-a2da-3bcf75ef1c04.tmp"
            observed=normal.cleanup_identity(root,"windows-x64")
            errors=[self.vanished(direct),self.vanished(network)]
            def raced(_,*,onerror):
                err=errors[remove.call_count-1]
                onerror(os.unlink,err.filename,(type(err),err,None))
            with patch.object(normal.shutil,"rmtree",side_effect=raced) as remove, \
                 patch.object(normal.time,"monotonic",side_effect=[0,0,0.2,5.1]), \
                 patch.object(normal.time,"sleep") as sleep:
                with self.assertRaises(FileNotFoundError):
                    normal.remove_owned_profile(root,"windows-x64",observed)
                self.assertEqual(remove.call_count,2)
                sleep.assert_called_once_with(0.2)
            self.assertTrue(root.exists())

    def test_windows_cleanup_persistent_network_unlink_race_bounded(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            leaf=self.network_temp(root)
            observed=normal.cleanup_identity(root,"windows-x64")
            err=self.vanished(leaf)
            def raced(path,*,onerror):
                onerror(os.unlink,str(leaf),(type(err),err,None))
            with patch.object(normal.shutil,"rmtree",side_effect=raced) as attempt, \
                 patch.object(normal.time,"monotonic",side_effect=[0,0,0.2,5.1]), \
                 patch.object(normal.time,"sleep") as sleep:
                with self.assertRaises(FileNotFoundError):
                    normal.remove_owned_profile(root,"windows-x64",observed)
                self.assertEqual(attempt.call_count,2)
                sleep.assert_called_once_with(0.2)
            self.assertTrue(root.exists())

    def test_windows_cleanup_missing_other_path_or_operation_not_retried(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            leaf=self.network_temp(root)
            observed=normal.cleanup_identity(root,"windows-x64")
            cases=[
                (os.unlink,root/"ordinary.db",root/"ordinary.db",2),
                (os.unlink,root/"4a29be64-e066-4e6e-a39b-a76563257b93.tmp",
                 root/"4a29be64-e066-4e6e-a39b-a76563257b93.tmp",2),
                (os.unlink,leaf.with_name("not-a-uuid.tmp"),leaf.with_name("not-a-uuid.tmp"),2),
                (os.unlink,leaf,leaf,3),
                (os.unlink,leaf,leaf.with_suffix(".db"),2),
                (os.unlink,leaf.name,leaf.name,2),
                (os.unlink,root,root,2),
                (os.unlink,root.parent/"foreign.tmp",root.parent/"foreign.tmp",2),
                (os.unlink,root/".."/"owned"/"EBWebView"/"Default"/"Network"/leaf.name,
                 root/".."/"owned"/"EBWebView"/"Default"/"Network"/leaf.name,2),
                (os.scandir,leaf,leaf,2),
                (os.rmdir,leaf,leaf,2),
            ]
            for func,path,filename,code in cases:
                with self.subTest(func=func.__name__,code=code,path=Path(path).name):
                    err=self.vanished(filename,code)
                    def raced(_,*,onerror):
                        onerror(func,str(path),(type(err),err,None))
                    with patch.object(normal.shutil,"rmtree",side_effect=raced) as remove, \
                         patch.object(normal.time,"sleep") as sleep:
                        with self.assertRaises(FileNotFoundError):
                            normal.remove_owned_profile(root,"windows-x64",observed)
                        self.assertEqual(remove.call_count,1)
                        sleep.assert_not_called()
                    self.assertTrue(root.exists())
            # A generic outer missing-file exception with no actual callback
            # is not evidence of an unlink race, even with the same filename.
            with patch.object(normal.shutil,"rmtree",side_effect=self.vanished(leaf)) as remove, \
                 patch.object(normal.time,"sleep") as sleep:
                with self.assertRaises(FileNotFoundError):
                    normal.remove_owned_profile(root,"windows-x64",observed)
                self.assertEqual(remove.call_count,1)
                sleep.assert_not_called()

    def test_windows_cleanup_missing_ancestor_and_present_leaf_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            leaf=self.network_temp(root)
            observed=normal.cleanup_identity(root,"windows-x64")
            err=self.vanished(leaf)
            def raced(_,*,onerror):
                onerror(os.unlink,str(leaf),(type(err),err,None))
            leaf.write_bytes(b"present")
            with patch.object(normal.shutil,"rmtree",side_effect=raced) as remove, \
                 patch.object(normal.time,"sleep") as sleep:
                with self.assertRaises(FileNotFoundError):
                    normal.remove_owned_profile(root,"windows-x64",observed)
                self.assertEqual(remove.call_count,1)
                sleep.assert_not_called()
            self.assertEqual(leaf.read_bytes(),b"present")
            leaf.unlink()
            leaf.parent.rmdir()
            with patch.object(normal.shutil,"rmtree",side_effect=raced) as remove, \
                 patch.object(normal.time,"sleep") as sleep:
                with self.assertRaises(FileNotFoundError):
                    normal.remove_owned_profile(root,"windows-x64",observed)
                self.assertEqual(remove.call_count,1)
                sleep.assert_not_called()

    def test_windows_cleanup_reappeared_leaf_not_removed_after_wait(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            leaf=self.network_temp(root)
            observed=normal.cleanup_identity(root,"windows-x64")
            err=self.vanished(leaf)
            def raced(_,*,onerror):
                onerror(os.unlink,str(leaf),(type(err),err,None))
            with patch.object(normal.shutil,"rmtree",side_effect=raced) as remove, \
                 patch.object(normal.time,"sleep",side_effect=lambda _:leaf.write_bytes(b"replacement")):
                with self.assertRaisesRegex(ValueError,"profile-cleanup-descendant-changed"):
                    normal.remove_owned_profile(root,"windows-x64",observed)
                self.assertEqual(remove.call_count,1)
            self.assertEqual(leaf.read_bytes(),b"replacement")

    @unittest.skipUnless(os.name != "nt", "unprivileged symlink fixture")
    def test_windows_cleanup_redirected_network_parent_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()/"owned"
            leaf=self.network_temp(root)
            observed=normal.cleanup_identity(root,"windows-x64")
            foreign=Path(tmp).resolve()/"foreign"
            foreign.mkdir()
            (foreign/"untouched").write_bytes(b"keep")
            leaf.parent.rmdir()
            leaf.parent.symlink_to(foreign,target_is_directory=True)
            err=self.vanished(leaf)
            def raced(_,*,onerror):
                onerror(os.unlink,str(leaf),(type(err),err,None))
            with patch.object(normal.shutil,"rmtree",side_effect=raced) as remove, \
                 patch.object(normal.time,"sleep") as sleep:
                with self.assertRaises(FileNotFoundError):
                    normal.remove_owned_profile(root,"windows-x64",observed)
                self.assertEqual(remove.call_count,1)
                sleep.assert_not_called()
            self.assertEqual((foreign/"untouched").read_bytes(),b"keep")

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
