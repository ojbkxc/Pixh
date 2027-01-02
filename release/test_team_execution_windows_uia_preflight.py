from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch
import subprocess
import unittest
import team_execution_windows_uia_preflight as uia


class WindowsUiaPolicyTests(unittest.TestCase):
    def test_filetime_epoch_and_native_words(self):
        import datetime
        unix=uia.FILETIME_UNIX_EPOCH
        self.assertEqual(uia.unix_time_ns(unix),0)
        self.assertEqual(uia.unix_time_ns(unix+1),100)
        self.assertEqual(uia.datetime_ticks(0),504911232000000000)
        self.assertEqual(uia.datetime_ticks(unix),621355968000000000)
        self.assertEqual(uia.filetime_ticks(unix>>32,unix&0xffffffff),unix)
        delta=datetime.datetime(1601,1,1)-datetime.datetime(1,1,1)
        self.assertEqual(delta.days*86400*10_000_000,uia.FILETIME_DATETIME_EPOCH)
        for high,low in ((True,0),(-1,0),(0,1<<32)):
            with self.assertRaises(ValueError):uia.filetime_ticks(high,low)
        source=uia.SCRIPT.read_text(encoding="ascii")+uia.SCRIPT.with_name("team_execution_windows_uia_common.ps1").read_text(encoding="ascii")
        self.assertIn("ProcessCreation([uint32]$ProductPid) -eq $expected",source)
        self.assertIn("exact/10==(ulong)cim/10",source)
        self.assertIn(".ToFileTimeUtc()",source)

    def test_retained_popen_handle_queried_not_pid_reopened(self):
        import tempfile
        from unittest.mock import Mock
        with tempfile.TemporaryDirectory() as td:
            native=Path(td).resolve()/"pixh.exe";native.write_bytes(b"synthetic")
            process=SimpleNamespace(pid=123,_handle=456,poll=lambda:None)
            created=uia.FILETIME_UNIX_EPOCH+1234567
            def image(handle,flags,buf,size):
                self.assertEqual(handle.value,456);buf.value=str(native);return 1
            def times(handle,c,e,k,u):
                self.assertEqual(handle.value,456)
                c._obj.dwHighDateTime=created>>32;c._obj.dwLowDateTime=created&0xffffffff
                return 1
            kernel=SimpleNamespace(GetProcessId=Mock(return_value=123),
                WaitForSingleObject=Mock(return_value=258),
                QueryFullProcessImageNameW=Mock(side_effect=image),GetProcessTimes=Mock(side_effect=times))
            with patch.object(uia.ctypes,"WinDLL",return_value=kernel,create=True):
                self.assertEqual(uia.owned_popen_creation(process,native),created)
                self.assertEqual(kernel.GetProcessId.call_args.args[0].value,456)
                kernel.GetProcessId.return_value=124
                with self.assertRaisesRegex(ValueError,"popen-identity"):uia.owned_popen_creation(process,native)
            self.assertFalse(hasattr(kernel,"OpenProcess"))
            self.assertFalse(hasattr(kernel,"CloseHandle"))

    def test_readonly_source_no_input(self):
        source=uia.SCRIPT.read_text(encoding="ascii")+uia.SCRIPT.with_name("team_execution_windows_uia_common.ps1").read_text(encoding="ascii")
        for required in ("AutomationElement]::FromHandle","::Compare","TryGetCurrentPattern","GetWindowThreadProcessId","OwnedIdentity","VersionInfo.ProductVersion"):
            self.assertIn(required,source)
        for forbidden in (".Invoke(", "SetFocus(", "SendKeys", "SetForegroundWindow", "PostMessage", "SendInput","DevTools","WebDriver","SetValue(", "Toggle("):
            self.assertNotIn(forbidden,source)

    def test_ps51_no_leading_binary_continuation_in_uia_scripts(self):
        import re
        for path in (uia.SCRIPT,uia.SCRIPT.with_name("team_execution_windows_uia_common.ps1"),uia.DENIAL_SCRIPT):
            source=path.read_text(encoding="ascii")
            self.assertIsNone(re.search(r"(?m)^\s*-(?:and|or|eq|ne|ceq|cne|gt|ge|lt|le|match|cmatch|in|notin|contains|band|bor)\b",source))
        source=uia.DENIAL_SCRIPT.read_text(encoding="ascii")
        self.assertIn("$d.ToInt64() -and\n          -not $uia.Current.IsOffscreen",source)

    def test_denial_source_only_fixed_owner_bound_actions(self):
        source=uia.DENIAL_SCRIPT.read_text(encoding="ascii")
        common=uia.SCRIPT.with_name("team_execution_windows_uia_common.ps1").read_text(encoding="ascii")
        for required in ("ExactDialog $h","$again.buttons[7].el","$first.buttons[7].h","$ExpectedBody","GetWindow($h,4)","WaitInvocation $enableTask","denialReadback=$true"):
            self.assertIn(required,source)
        self.assertEqual(source.count("[PixhFixedInvoke]::Start("),4)
        self.assertEqual(source.count("pattern.Invoke()"),1)
        for forbidden in ("buttons[6].el.TryGetCurrentPattern","buttons[2].el.TryGetCurrentPattern","SendKeys","SetForegroundWindow","SendInput","PostMessage","WebDriver","DevTools","SetValue("):
            self.assertNotIn(forbidden,source+common)

    def test_denial_subprocess_diagnostics_fixed_only(self):
        value=uia.denial_subprocess_observation(1,b"private-secret",b"PIXH_UIA_DENIAL_PHASE=compile-helper\nAdd-Type private-secret")
        self.assertEqual(value,"RC_NONZERO:STDOUT_JSON_INVALID:STDERR_BOUNDED_UTF8:PHASE_COMPILE_HELPER:ERROR_ADD_TYPE")
        self.assertNotIn("private-secret",value)
        self.assertEqual(uia.denial_subprocess_observation(0,b'{"secret":"private"}',b""),"RC_ZERO:STDOUT_JSON_OBJECT:STDERR_EMPTY:PHASE_NONE:ERROR_NONE")
        self.assertIn("ERROR_PARSER",uia.denial_subprocess_observation(1,b"",b"ParserError private-secret"))
        self.assertIn("RC_UNKNOWN",uia.denial_subprocess_observation(None,None,None))

    def test_compile_guard_exact_parser_and_literal_only(self):
        from team_execution_windows_uia_compile_guard import compiled_result,PHASES,SCRIPT
        complete="\n".join(["PIXH_UIA_COMPILE_PHASE="+p for p in PHASES]+["PIXH_UIA_COMPILE_READY"])+"\n"
        self.assertEqual(compiled_result(0,complete.encode()),"READY")
        self.assertEqual(compiled_result(0,b"PIXH_UIA_COMPILE_READY"),"INVALID")
        failure=b"PIXH_UIA_COMPILE_PHASE=PARSE_COMMON\nPIXH_UIA_COMPILE_PARSE_ERROR=COMMON:UnexpectedToken:L97:C12\nPIXH_UIA_COMPILE_BLOCKED=PARSE_COMMON\n"
        self.assertEqual(compiled_result(1,failure),"PARSE_COMMON:UnexpectedToken:L97:C12")
        self.assertEqual(compiled_result(1,failure.replace(b"L97:C12",b"L10001:C12")),"PARSE_COMMON")
        self.assertEqual(compiled_result(1,failure.replace(b"L97:C12",b"L0:C12")),"PARSE_COMMON")
        self.assertEqual(compiled_result(1,failure.replace(b"L97:C12",b"L0:C0")),"PARSE_COMMON:UnexpectedToken:L0:C0")
        self.assertEqual(compiled_result(1,b"private-secret"),"INVALID")
        source=SCRIPT.read_text(encoding="ascii")
        for required in ("Parser]::ParseFile","StringConstantExpressionAst","-TypeDefinition $sources","COMPILE_COMMON","COMPILE_DENIAL"):
            self.assertIn(required,source)
        for forbidden in ("Invoke-Expression","Start-Process","PixhFixedInvoke]::Start",".Invoke(","SendInput","SetForegroundWindow","PostMessage"):
            self.assertNotIn(forbidden,source)

    def test_refresh_marker_diagnostic_is_fixed_and_never_action_fallback(self):
        import json
        markers={key:"MISSING" for key in uia.REFRESH_MARKERS}
        markers["TEAM_HEADING"]="VISIBLE"
        value={"status":"blocked","phase":"team-refresh","reason":"control-offscreen","markers":markers}
        self.assertEqual(uia.parse_denial_observation(json.dumps(value).encode(),0),value)
        for wrong in ({**markers,"ARBITRARY":"VISIBLE"},{**markers,"TEAM_HEADING":"private-content"},
                      {key:v for key,v in markers.items() if key!="TEAM_HEADING"}):
            self.assertEqual(uia.parse_denial_observation(json.dumps({**value,"markers":wrong}).encode(),0)["reason"],"probe-invalid")
        self.assertEqual(uia.parse_denial_observation(json.dumps({**value,"phase":"modal"}).encode(),0)["reason"],"probe-invalid")
        self.assertEqual(uia.refresh_target_hint(b"PIXH_UIA_REFRESH_TARGET=control-offscreen"),"control-offscreen")
        self.assertIsNone(uia.refresh_target_hint(b"PIXH_UIA_REFRESH_TARGET=private-content"))
        self.assertIsNone(uia.refresh_target_hint(b"PIXH_UIA_REFRESH_TARGET=control-offscreen\nPIXH_UIA_REFRESH_TARGET=control-missing"))
        source=uia.DENIAL_SCRIPT.read_text(encoding="ascii")
        self.assertEqual(source.count("[PixhFixedInvoke]::Start("),4)
        self.assertIn("$refreshFacts=ReadRefreshMarkers $root $h\n throw $original",source)
        self.assertIn("WaitInvocation ([PixhFixedInvoke]::Start($refreshPattern))",source)

    def test_refresh_scroll_is_single_owned_target_and_never_an_invoke(self):
        import json
        source=uia.DENIAL_SCRIPT.read_text(encoding="ascii")
        refresh=source.split("function VerifiedRefreshPattern(",1)[1].split("# Read-only failure diagnostics",1)[0]
        self.assertIn("if($_.Exception.Message -cne 'control-offscreen'){throw}",refresh)
        self.assertEqual(refresh.count("ExactControl $root $h $name $type $true $true"),2)
        self.assertEqual(source.count("ExactControl $root $h $name $type $true $true"),2)
        self.assertIn("SameControl $first $second",refresh)
        self.assertIn("if($second.offscreen)",refresh)
        self.assertIn("ScrollItemPattern]::Pattern",refresh)
        self.assertIn("scrollTask.Wait(10000)",refresh)
        self.assertEqual(source.count("[PixhFixedInvoke]::StartScroll("),1)
        self.assertEqual(source.count("pattern.ScrollIntoView()"),1)
        self.assertNotIn("[PixhFixedInvoke]::Start(",refresh)
        self.assertIn("$visible=WaitControl $root $h $name $type $true",refresh)
        self.assertIn("SameControl $first $visible",refresh)
        self.assertIn("$final=ExactControl $root $h $name $type $true",refresh)
        self.assertIn("SameControl $visible $final",refresh)
        self.assertIn("try{$refreshPattern=VerifiedRefreshPattern $root $h $refresh}",source)
        for reason in ("control-scroll-pattern","control-scroll-action"):
            blocked={"status":"blocked","phase":"team-refresh","reason":reason}
            self.assertEqual(uia.parse_denial_observation(json.dumps(blocked).encode(),0),blocked)
            self.assertEqual(uia.refresh_target_hint(("PIXH_UIA_REFRESH_TARGET="+reason).encode()),reason)
        self.assertIsNone(uia.refresh_target_hint(b"PIXH_UIA_REFRESH_TARGET=control-scroll-arbitrary"))

    def test_denial_receipt_false_or_unknown_is_not_success(self):
        import json
        good={"status":"native-modal-denial-observed","reason":"none","phase":"complete",
              "modalObserved":True,"noInvoked":True,"denialReadback":True}
        self.assertEqual(uia.parse_denial_observation(json.dumps(good).encode(),0),good)
        for key,value in (("modalObserved",False),("noInvoked",1),("denialReadback",False),("phase","deny"),("status","blocked")):
            self.assertEqual(uia.parse_denial_observation(json.dumps({**good,key:value}).encode(),0)["status"],"blocked")
        self.assertEqual(uia.parse_denial_observation(b'{"status":"blocked","reason":"dialog-body","phase":"modal"}',0),
            {"status":"blocked","reason":"dialog-body","phase":"modal"})
        self.assertEqual(uia.parse_denial_observation(b'{"status":"blocked","reason":"private","phase":"modal"}',0)["reason"],"probe-invalid")
        with patch.object(uia.subprocess,"run",side_effect=subprocess.TimeoutExpired(["private"],150)) as run:
            result=uia.run_denial_probe(SimpleNamespace(pid=123),Path("/owned/pixh.exe"),"123456","159.0.4402.78",{"SYSTEMROOT":"/owned/windows"},"fixed body")
        self.assertEqual(result,{"status":"blocked","reason":"probe-timeout","phase":"startup"})
        self.assertEqual(run.call_count,1)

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
