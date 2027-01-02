import copy
import unittest
from pathlib import Path
from unittest.mock import patch
from types import SimpleNamespace
import team_execution_windows_preflight as p


class WindowsPreflightPolicyTests(unittest.TestCase):
    def test_w3c_launch_only_and_fixed_controls(self):
        exe=Path("C:/owned/Pixh/pixh.exe")
        body=p.session_payload(exe)
        self.assertEqual(body,{"capabilities":{"alwaysMatch":{"browserName":"webview2",
                         "ms:edgeOptions":{"binary":str(exe)}},"firstMatch":[{}]}})
        self.assertTrue(p.permitted("POST","/session",body,exe,None,None))
        bad=copy.deepcopy(body);bad["capabilities"]["alwaysMatch"]["ms:edgeOptions"]["debuggerAddress"]="localhost:1234"
        self.assertFalse(p.permitted("POST","/session",bad,exe,None,None))
        for endpoint,verb,raw in [
            ("/execute/sync","POST",{"script":"return 1","args":[]}),
            ("/url","POST",{"url":"http://127.0.0.1:4446"}),
            ("/elements","POST",{"using":"css selector","value":"#provider-create-submit"}),
            ("/element/a/value","POST",{"text":"secret"}),
            ("/element/a/click","POST",{}),
        ]:
            self.assertFalse(p.permitted(verb,"/session/s"+endpoint,raw,exe,"s",None))
        self.assertTrue(p.permitted("POST","/session/s/element/a/click",{},exe,"s","a"))
        self.assertFalse(p.permitted("POST","/session/s/element/b/click",{},exe,"s","a"))
        self.assertTrue(p.permitted("POST","/session/s/elements",{"using":"css selector","value":p.TEAM},exe,"s",None))

    def test_exact_driver_provenance_signature_version_and_digest(self):
        c={"sourceCommit":"a"*40,"sourceTree":"b"*40,"runId":"12","runAttempt":"1","target":"windows-x64"}
        version="123.0.4567.8";sha="a"*64
        d={**c,"schema":"pixh-windows-webview2-driver-provision-v1",
           "provenance":"microsoft-official-webdriver","runtimeVersion":version,"driverVersion":version,
           "driverBytes":123,"driverSha256":sha}
        auth={"valid":True,"productVersion":version,"fileVersion":version}
        self.assertEqual(p.validate_driver(c,d,sha,(123,sha),{version},auth),version)
        for bad,pin,dig,vs,proof in [
            ({**d,"runId":"13"},sha,(123,sha),{version},auth),
            (d,"b"*64,(123,sha),{version},auth),
            ({**d,"driverBytes":True},sha,(1,sha),{version},auth),
            (d,sha,(124,sha),{version},auth),
            (d,sha,(123,sha),{version,"123.0.4567.9"},auth),
            (d,sha,(123,sha),{version},{**auth,"valid":False}),
            (d,sha,(123,sha),{version},{**auth,"fileVersion":"123.0.4567.9"}),
        ]:
            with self.assertRaises(ValueError):p.validate_driver(c,bad,pin,dig,vs,proof)

    def test_owned_process_tree_and_nonloopback_listener_refusal(self):
        row=lambda pid,parent,stamp:{"pid":pid,"parent":parent,"creation":stamp,"image":"C:/owned/test.exe","runtimeVersion":None}
        d={"processes":[row(10,1,"100"),row(11,10,"101"),row(12,11,"102")],
           "listeners":[{"pid":10,"port":4444,"loopback":True}],"nonLoopbackTcp":3,"udpEndpoints":2}
        rows,tcp,udp=p.snapshot_facts(d,10,"100")
        self.assertEqual((set(rows),tcp,udp),({10,11,12},3,2))
        for bad in [
            {**d,"listeners":[{"pid":10,"port":4444,"loopback":False}]},
            {**d,"listeners":[{"pid":99,"port":4444,"loopback":True}]},
            {**d,"processes":[row(10,1,"100"),row(11,12,"101"),row(12,11,"102")]},
            {**d,"processes":[row(10,1,"100"),row(11,10,"99")]},
            {**d,"processes":[row(10,1,"100"),row(10,1,"100")]},
        ]:
            with self.assertRaises(ValueError):p.snapshot_facts(bad,10,"100")
        with self.assertRaises(ValueError):p.snapshot_facts(d,10,"99")

    def test_environment_and_exact_consent_body(self):
        env={"SYSTEMROOT":"C:/Windows","PATH":"C:/Windows","USERPROFILE":"C:/owned","LOCALAPPDATA":"C:/owned/local",
             "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS":"--remote-debugging-port=99","HTTPS_PROXY":"private",
             "GITHUB_TOKEN":"private","TAURI_CONFIG":"private"}
        result=p.safe_environment(env,Path("C:/fixture"))
        for forbidden in ("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS","HTTPS_PROXY","GITHUB_TOKEN","TAURI_CONFIG"):
            self.assertNotIn(forbidden,result)
        self.assertIn("Catalog revision: 7",p.expected_body(7))
        self.assertIn("does not enable model runtime",p.expected_body(7))
        with self.assertRaises(ValueError):p.expected_body(True)

    def test_session_timeout_75_only_for_single_start_request(self):
        import contextlib,io
        native=Path("/owned/pixh.exe")
        client=p.Client(native)
        with patch.object(p.http.client,"HTTPConnection") as connect:
            conn=connect.return_value
            conn.getresponse.side_effect=TimeoutError("private-secret")
            with contextlib.redirect_stdout(io.StringIO()) as output,self.assertRaisesRegex(ValueError,"win-team-session-http-timeout"):
                client.start("159.0.4402.78")
            self.assertEqual(connect.call_args.kwargs["timeout"],75)
            self.assertEqual(conn.request.call_count,1)
            self.assertEqual(conn.close.call_count,1)
            self.assertIn("SESSION_REFUSED=HTTP_TIMEOUT",output.getvalue())
            self.assertNotIn("private-secret",output.getvalue())
            self.assertFalse(client.ready())
            self.assertEqual(connect.call_args.kwargs["timeout"],25)

    def test_session_error_only_fixed_categories(self):
        import json
        for message,expected in (("DevToolsActivePort file doesn't exist private-secret","DEVTOOLS_ACTIVE_PORT_ABSENT"),
                                 ("failed to start private-secret","BROWSER_START_FAILED"),
                                 ("private-secret","SESSION_NOT_CREATED")):
            raw=json.dumps({"value":{"error":"session not created","message":message}}).encode()
            self.assertEqual(p.classify_session_error(raw),expected)
            self.assertNotIn("private-secret",p.classify_session_error(raw))
        self.assertEqual(p.classify_session_error(b"private-secret"),"INVALID_JSON")

    def test_failed_work_preserves_primary_refusal_without_recursive_delete(self):
        import contextlib,io,tempfile
        from pathlib import Path
        with tempfile.TemporaryDirectory() as td:
            temp=Path(td).resolve()
            identity=lambda path,target:(path.stat().st_ino,target)
            with patch("shutil.rmtree") as delete,contextlib.redirect_stdout(io.StringIO()) as output:
                with self.assertRaisesRegex(ValueError,"primary-refusal"):
                    with p.owned_work(temp,identity,delete) as work:
                        raise ValueError("primary-refusal")
                delete.assert_not_called()
            self.assertTrue(work.is_dir())
            self.assertIn("PRESERVED_AFTER_REFUSAL",output.getvalue())
            with patch("shutil.rmtree") as remove:
                with p.owned_work(temp,identity,remove) as clean:
                    observed=identity(clean,p.TARGET)
                remove.assert_called_once_with(clean,p.TARGET,observed)

    def test_reported_driver_version_failure_diagnostic_no_raw_output(self):
        import contextlib,io
        version="159.0.4402.78"
        with contextlib.redirect_stdout(io.StringIO()) as out:
            p.verify_reported_version(SimpleNamespace(returncode=0,stdout=b"MSEdgeDriver 159.0.4402.78 (fixture)",stderr=b""),version)
        self.assertEqual(out.getvalue(),"")
        with contextlib.redirect_stdout(io.StringIO()) as out:
            p.verify_reported_version(SimpleNamespace(returncode=0,stdout=b"Microsoft Edge WebDriver 159.0.4402.78 (fixture)",stderr=b""),version)
        self.assertEqual(out.getvalue(),"")
        cases=(
            (0,b"Microsoft Edge WebDriver 159.0.4402.77 private-secret",b"", "MICROSOFT_EDGE_WEBDRIVER:OTHER_VERSION"),
            (0,b"Microsoft Edge Driver 159.0.4402.78 private-secret",b"", "MICROSOFT_EDGE_DRIVER:EXACT_VERSION"),
            (0,b"Microsoft Edge WebDriverX 159.0.4402.78 private-secret",b"", "OTHER:NO_VERSION"),
            (0,b"Microsoft Edge WebDriver 159.0.4402.780 private-secret",b"", "MICROSOFT_EDGE_WEBDRIVER:OTHER_VERSION"),
            (0,b"Microsoft Edge WebDriver 159.0.4402.78.0 private-secret",b"", "MICROSOFT_EDGE_WEBDRIVER:NO_VERSION"),
            (0,b"microsoft Edge WebDriver 159.0.4402.78 private-secret",b"", "OTHER:NO_VERSION"),
            (0,b" Microsoft Edge WebDriver 159.0.4402.78 private-secret",b"", "LEADING_MICROSOFT_EDGE_WEBDRIVER:EXACT_VERSION"),
            (0,b"MSEdgeDriver 159.0.4402.77 private-secret",b"", "MSEDGEDRIVER_EXACT:OTHER_VERSION"),
            (1,b"MSEdgeDriver 159.0.4402.78 private-secret",b"", "RC_NONZERO"),
            (0,b"",b"MSEdgeDriver 159.0.4402.78 private-secret", "STDERR_BOUNDED:ASCII:MSEDGEDRIVER_EXACT:EXACT_VERSION"),
            (0,"MSEdgeDriver 159.0.4402.78 private-secret".encode("utf-8-sig"),b"", "UTF8_BOM:MSEDGEDRIVER_EXACT:EXACT_VERSION"),
            (0,"MSEdgeDriver 159.0.4402.78 private-secret".encode("utf-16"),b"", "UTF16_BOM:MSEDGEDRIVER_EXACT:EXACT_VERSION"),
            (0,b"private-secret"*1024,b"", "OVERSIZED"),
            (0,b"private-secret"+bytes([255]),b"", "INVALID"))
        for rc,stdout,stderr,label in cases:
            with self.subTest(label=label),contextlib.redirect_stdout(io.StringIO()) as out:
                with self.assertRaisesRegex(ValueError,"win-team-driver-reported-version"):
                    p.verify_reported_version(SimpleNamespace(returncode=rc,stdout=stdout,stderr=stderr),version)
                self.assertIn(label,out.getvalue())
                self.assertNotIn("private-secret",out.getvalue())
                self.assertNotIn(version,out.getvalue())

    def test_signature_probe_separate_bounded_path_and_parsing(self):
        import subprocess
        env={"SYSTEMROOT":"/owned/windows"}
        signature=p.SIGNATURE_HELPER.read_text()
        self.assertIn("Get-AuthenticodeSignature -LiteralPath $DriverPath",signature)
        self.assertIn("Microsoft Corporation",signature)
        self.assertIn("$sig.Status -eq 'Valid'",signature)
        for forbidden in ("Add-Type","Get-CimInstance","UIAutomation","SkipCertificateCheck","Get-AuthenticodeSignature"):
            if forbidden=="Get-AuthenticodeSignature":
                self.assertNotIn(forbidden,p.HELPER.read_text())
            else:
                self.assertNotIn(forbidden,signature.split("param(",1)[1])
        response=b'{"valid":true,"productVersion":"159.0.4402.78","fileVersion":"159.0.4402.78"}'
        with patch.object(p.subprocess,"run",return_value=SimpleNamespace(returncode=0,stdout=response,stderr=b"")) as run:
            self.assertTrue(p.probe("tool",env,DriverPath="/owned/msedgedriver.exe")["valid"])
            args,kwargs=run.call_args
            self.assertIn(str(p.SIGNATURE_HELPER),args[0])
            self.assertEqual(kwargs["timeout"],90)
        with patch.object(p.subprocess,"run",return_value=SimpleNamespace(returncode=0,stdout=b'{"valid":"true"}',stderr=b"")):
            with self.assertRaisesRegex(ValueError,"win-team-signature-response"):
                p.probe("runtime",env,DriverPath="/owned/msedgewebview2.exe")
        timeout=subprocess.TimeoutExpired(["private-secret"],90,stderr=b"private-secret\nPIXH_WIN_SIGNATURE_BEGIN\n")
        with patch.object(p.subprocess,"run",side_effect=timeout):
            with self.assertRaises(p.SignatureProbeTimeout) as raised:
                p.probe("tool",env,DriverPath="/owned/msedgedriver.exe")
        self.assertEqual(raised.exception.phase,"OS_TRUST")
        self.assertNotIn("private-secret",str(raised.exception))
        from team_execution_windows_provision import failure_category
        self.assertEqual(failure_category(raised.exception),"SIGNATURE_TIMEOUT_OS_TRUST")
        with patch.object(p.subprocess,"run",return_value=SimpleNamespace(returncode=0,stdout=b'{"free":true}',stderr=b"")) as run:
            self.assertTrue(p.probe("port",env)["free"])
            args,kwargs=run.call_args
            self.assertIn(str(p.HELPER),args[0])
            self.assertEqual(kwargs["timeout"],25)

    def test_native_probe_fixed_refusal_only(self):
        kwargs={"ProductPid":123,"Main":"456","Creation":"789"}
        with patch.object(p.subprocess,"run",return_value=SimpleNamespace(returncode=1,stdout=b'{"refused":"win-team-dialog-body"}',stderr=b"private")):
            with self.assertRaisesRegex(ValueError,"^win-team-dialog-body$"):p.probe("dialog",{"SYSTEMROOT":"/owned/windows"},**kwargs)
        with patch.object(p.subprocess,"run",return_value=SimpleNamespace(returncode=1,stdout=b'{"refused":"private raw output"}',stderr=b"private")):
            with self.assertRaisesRegex(ValueError,"^win-team-native-probe$"):p.probe("dialog",{"SYSTEMROOT":"/owned/windows"},**kwargs)


class ProvisionTests(unittest.TestCase):
    def test_fixed_phase_diagnostic_never_emits_exception_payload(self):
        import contextlib,io,ssl,subprocess
        from team_execution_windows_provision import main, failure_category, failure_code, check_status
        from unittest.mock import patch
        for error,category in (
                (subprocess.TimeoutExpired(["private-secret"],25),"SUBPROCESS_TIMEOUT"),
                (ssl.SSLError("private-secret"),"TLS_OTHER"),
                (PermissionError("private-secret"),"PERMISSION"),
                (ValueError("private-secret"),"VALUE_REFUSED"),
                (RuntimeError("private-secret"),"RUNTIME")):
            def refused(stage):
                stage("AUTHENTICODE")
                raise error
            with self.subTest(category=category),patch("team_execution_windows_provision.provision",side_effect=refused):
                with contextlib.redirect_stdout(io.StringIO()) as output,self.assertRaises(SystemExit):
                    main()
                raw=output.getvalue()
                self.assertIn("PIXH_WINDOWS_TEAM_DRIVER_FAILURE_PHASE=AUTHENTICODE:"+category,raw)
                self.assertNotIn("private-secret",raw)
                self.assertEqual(failure_category(error),category)
                self.assertNotIn("private-secret",failure_code(error))
        check_status(200)
        for status,code in ((302,"redirect-refused"),(404,"not-found"),(403,"forbidden"),(500,"unavailable")):
            with self.subTest(status=status),self.assertRaisesRegex(ValueError,code):check_status(status)

    def test_only_exact_vendor_version(self):
        from team_execution_windows_provision import vendor_path
        self.assertEqual(vendor_path("159.0.4402.78"),"/159.0.4402.78/edgedriver_win64.zip")
        for version in ("../latest","1.2.3","https://example.test/a","1.2.3.4?x=1",None):
            with self.subTest(version=version),self.assertRaises(ValueError):vendor_path(version)

    def test_extract_only_named_file_never_other_entries(self):
        from team_execution_windows_provision import extract_driver
        import tempfile,zipfile
        from pathlib import Path
        with tempfile.TemporaryDirectory() as td:
            d=Path(td);z=d/"archive.zip";out=d/"driver.exe"
            with zipfile.ZipFile(z,"w") as archive:
                archive.writestr("msedgedriver.exe",b"synthetic never executed")
                archive.writestr("../escape.txt",b"must not extract")
            extract_driver(z,out)
            self.assertEqual(out.read_bytes(),b"synthetic never executed")
            self.assertFalse((d.parent/"escape.txt").exists())
            with self.assertRaises(FileExistsError):extract_driver(z,out)
            with zipfile.ZipFile(z,"w") as archive:archive.writestr("untrusted.exe",b"refuse")
            with self.assertRaises(ValueError):extract_driver(z,d/"other.exe")


if __name__=="__main__":
    unittest.main()
