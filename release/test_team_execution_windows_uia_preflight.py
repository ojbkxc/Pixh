from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch
import subprocess
import unittest
import team_execution_windows_uia_preflight as uia


class WindowsUiaPolicyTests(unittest.TestCase):
    def test_readonly_source_no_input(self):
        source=uia.SCRIPT.read_text(encoding="ascii")
        for required in ("AutomationElement]::FromHandle","::Compare","TryGetCurrentPattern","GetWindowThreadProcessId","OwnedIdentity","VersionInfo.ProductVersion"):
            self.assertIn(required,source)
        for forbidden in (".Invoke(", "SetFocus(", "SendKeys", "SetForegroundWindow", "PostMessage", "SendInput","DevTools","WebDriver","SetValue(", "Toggle("):
            self.assertNotIn(forbidden,source)

    def test_strict_observation(self):
        self.assertEqual(uia.parse_observation(b'{"status":"read-only-uia-exposure-observed","reason":"none"}',0),
            {"status":"read-only-uia-exposure-observed","reason":"none"})
        for raw,rc in ((b'{"status":"read-only-uia-exposure-observed","reason":"none"}',1),
                       (b'{"status":"read-only-uia-exposure-observed","reason":"none","action":true}',0),
                       (b'{"status":"blocked","reason":"secret"}',0),(b'{"status":"blocked","reason":"window","reason":"none"}',0)):
            self.assertEqual(uia.parse_observation(raw,rc),{"status":"blocked","reason":"probe-invalid"})
        self.assertEqual(uia.parse_observation(b'{"status":"blocked","reason":"control-owner"}',0),
            {"status":"blocked","reason":"control-owner"})

    def test_bounded_probe_no_driver_or_actions(self):
        with patch.object(uia.subprocess,"run",side_effect=subprocess.TimeoutExpired(["secret"],45)) as run:
            result=uia.run_probe(SimpleNamespace(pid=123),Path("/owned/pixh.exe"),"123456","159.0.4402.78",{"SYSTEMROOT":"/owned/windows"})
        self.assertEqual(result,{"status":"blocked","reason":"probe-timeout"})
        self.assertEqual(run.call_args.kwargs["timeout"],45)
        args=run.call_args.args[0]
        self.assertIn(str(uia.SCRIPT),args)
        self.assertNotIn("WebDriver", " ".join(args))


if __name__=="__main__":
    unittest.main()
