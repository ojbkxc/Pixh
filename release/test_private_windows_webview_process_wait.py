from pathlib import Path
from types import SimpleNamespace
from unittest import TestCase
from unittest.mock import Mock, patch
import tempfile
import windows_webview_process_wait as wait


class WindowsBrowserWaitTests(TestCase):
    def test_targeted_query_and_retained_exact_handle(self):
        with tempfile.TemporaryDirectory() as td:
            work=Path(td).resolve()
            image=work/"msedgewebview2.exe"
            image.touch()
            proc=SimpleNamespace(pid=7,poll=lambda:None)
            row={"pid":9,"parent":7,"image":str(image),"created":"120"}
            k=SimpleNamespace(OpenProcess=Mock(return_value=88),CloseHandle=Mock(return_value=1),
                              WaitForSingleObject=Mock(side_effect=[258,0]))
            with patch.object(wait,"os",SimpleNamespace(name="nt")), \
                 patch.object(wait,"_kernel",return_value=k), patch.object(wait,"_rows",return_value=[row]) as rows, \
                 patch.object(wait,"owned_popen_creation",side_effect=[100,123,100]):
                browser=wait.capture_owned_browser(proc,work/"pixh.exe",work)
                browser.wait_natural_exit()
                browser.close()
            self.assertEqual(rows.call_args.args[:2],(work,7))
            k.OpenProcess.assert_called_once_with(0x00101000,False,9)
            self.assertEqual(k.WaitForSingleObject.call_args_list[-1].args,(88,15000))
            k.CloseHandle.assert_called_once_with(88)

    def test_wait_does_not_terminate_and_timeout_refuses(self):
        k=SimpleNamespace(WaitForSingleObject=Mock(return_value=258),CloseHandle=Mock(return_value=1))
        child=wait.RetainedBrowser(k,9,88)
        with self.assertRaisesRegex(ValueError,"windows-webview-child-exit-unconfirmed"):
            child.wait_natural_exit()
        child.close()
        self.assertEqual(k.WaitForSingleObject.call_args.args,(88,15000))
        self.assertFalse(hasattr(k,"TerminateProcess"))

    def test_ambiguous_or_untrusted_identity_does_not_open_any_handle(self):
        with tempfile.TemporaryDirectory() as td:
            work=Path(td).resolve()
            proc=SimpleNamespace(pid=7,poll=lambda:None)
            row={"pid":9,"parent":8,"image":"unexpected","created":"120"}
            with patch.object(wait,"os",SimpleNamespace(name="nt")), \
                 patch.object(wait,"_kernel") as kernel, patch.object(wait,"_rows",return_value=[row]), \
                 patch.object(wait,"owned_popen_creation",return_value=100):
                with self.assertRaisesRegex(ValueError,"windows-webview-child-identity"):
                    wait.capture_owned_browser(proc,work/"pixh.exe",work)
            kernel.assert_not_called()

    def test_scoped_cim_filter_no_other_process_or_commandline(self):
        self.assertIn("ParentProcessId=",wait.CIM_CHILD)
        self.assertIn("Name='msedgewebview2.exe'",wait.CIM_CHILD)
        self.assertNotIn("CommandLine",wait.CIM_CHILD)
        self.assertNotIn("Stop-Process",wait.CIM_CHILD)

    def test_cim_ambiguity_refuses_before_any_open(self):
        with tempfile.TemporaryDirectory() as td:
            work=Path(td).resolve()
            process=SimpleNamespace(returncode=0,stdout=b'[{"pid":1},{"pid":2}]')
            with patch.object(wait.subprocess,"run",return_value=process):
                with self.assertRaisesRegex(ValueError,"windows-webview-child-ambiguous"):
                    wait._rows(work,7,1)

    def test_pid_replacement_or_parent_change_closes_exact_handle(self):
        with tempfile.TemporaryDirectory() as td:
            work=Path(td).resolve()
            image=work/"msedgewebview2.exe"
            image.touch()
            proc=SimpleNamespace(pid=7,poll=lambda:None)
            row={"pid":9,"parent":7,"image":str(image),"created":"120"}
            for births in ([100,150],[100,123,101]):
                k=SimpleNamespace(OpenProcess=Mock(return_value=88),CloseHandle=Mock(return_value=1),
                                  WaitForSingleObject=Mock(return_value=258))
                with patch.object(wait,"os",SimpleNamespace(name="nt")), \
                     patch.object(wait,"_kernel",return_value=k), patch.object(wait,"_rows",return_value=[row]), \
                     patch.object(wait,"owned_popen_creation",side_effect=births):
                    with self.assertRaisesRegex(ValueError,"windows-webview-child-identity"):
                        wait.capture_owned_browser(proc,work/"pixh.exe",work)
                k.CloseHandle.assert_called_once_with(88)

    def test_missing_child_times_out_without_open(self):
        with tempfile.TemporaryDirectory() as td:
            work=Path(td).resolve()
            proc=SimpleNamespace(pid=7,poll=lambda:None)
            with patch.object(wait,"os",SimpleNamespace(name="nt")), \
                 patch.object(wait,"_kernel") as kernel, patch.object(wait,"_rows",return_value=[]), \
                 patch.object(wait,"owned_popen_creation",return_value=100), \
                 patch.object(wait.time,"monotonic",side_effect=[0,0,0,21]), patch.object(wait.time,"sleep"):
                with self.assertRaisesRegex(ValueError,"windows-webview-child-missing"):
                    wait.capture_owned_browser(proc,work/"pixh.exe",work)
            kernel.assert_not_called()
