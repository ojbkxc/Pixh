"""Offline diagnostic/argument contracts. Never runs sudo, a GUI or a provider."""
from contextlib import redirect_stdout
import io
import os
import subprocess
import tempfile
from pathlib import Path
import unittest
from unittest.mock import patch

import team_execution_linux_launch as launcher
import team_execution_installed_linux as driver


def markers(stages,extra=b""):
    return b"".join(("PIXH_TEAM_UI_STAGE "+s+"\n").encode() for s in stages)+extra


CTX={"intent":launcher.INTENT,"linuxLoopbackRequested":True,"sourceCommit":"a"*40,
     "sourceTree":"b"*40,"target":"linux-x64","runId":"123","runAttempt":"1","entrypoint":"candidate-push"}
RECEIPT={"schema":"pixh-team-ui-environment-preflight-v1",**{k:CTX[k] for k in
         ("sourceCommit","sourceTree","target","runId","runAttempt","entrypoint")},
         "environmentVerified":True,"nativeLaunched":False,"providerListenerOpened":False,
         "publicationAuthorized":False}


class Tests(unittest.TestCase):
    def test_fixed_success_and_failed_stage_categories_never_emit_raw_stderr(self):
        self.assertEqual(launcher.stage_result(markers(launcher.STAGES,b"private arbitrary raw text\n"),0),
                         "environment-verified")
        for i in range(len(launcher.STAGES)+1):
            stage=launcher.STAGES[i-1] if i else "before-netns"
            with self.subTest(stage=stage),self.assertRaisesRegex(ValueError,
                    "^team-ui-launch-refused-"+stage+"-"+("xvfb-start-refused" if stage=="privileges-dropped" else "child-exit")+"$"):
                launcher.stage_result(markers(launcher.STAGES[:i],b"sensitive-untrusted-stderr\n"),1)
        with self.assertRaisesRegex(ValueError,"^team-ui-launch-refused-python-imports-ready-fixture-xauth$"):
            launcher.stage_result(markers(launcher.STAGES[:6],
                b"PIXH_INSTALLED_TEAM_EXECUTION_REFUSED fixture-xauth\n"),1)

    def test_refuse_bad_duplicate_missing_and_out_of_order_stage_markers(self):
        for raw,code in ((markers(launcher.STAGES[:3]),0),
                        (markers(("loopback-up","netns-entered")),1),
                        (markers(("netns-entered","netns-entered")),1),
                        (markers(("arbitrary-stage",)),1),
                        (markers(launcher.STAGES,b"PIXH_INSTALLED_TEAM_EXECUTION_REFUSED fixture-xauth\n"),0),
                        (markers(launcher.STAGES[:3],b"PIXH_INSTALLED_TEAM_EXECUTION_REFUSED arbitrary/path\n"),1),
                        (b"x"*(launcher.MAX_DIAGNOSTIC+1),1)):
            with self.subTest(code=code),self.assertRaises(ValueError):launcher.stage_result(raw,code)

    def test_namespace_argv_has_same_hard_isolation_and_no_secret_or_host_display(self):
        argv=launcher.namespace_argv({"PATH":"/usr/bin","GITHUB_TOKEN":"dummy-secret",
                  "DISPLAY":":0","DBUS_SESSION_BUS_ADDRESS":"host-bus"},
                  Path("/private/work"),1000,1000,"net:[1]",["--environment-preflight"])
        self.assertEqual(argv[:7],["sudo","-n","/usr/bin/unshare","--net","--fork","--kill-child=SIGKILL","--"])
        for expected in ("--reuid=1000","--regid=1000","--clear-groups","--no-new-privs",
                         "--bounding-set=-all","--inh-caps=-all","--ambient-caps=-all",
                         "DBUS_SYSTEM_BUS_ADDRESS=unix:path=/private/work/no-system-bus",
                         "--server-args=-screen 0 1600x1000x24 -nolisten tcp","--environment-preflight"):
            self.assertIn(expected,argv)
        self.assertFalse(any("dummy-secret" in arg or "host-bus" in arg or arg=="DISPLAY=:0" for arg in argv))
        self.assertNotIn("--installed-native",argv);self.assertNotIn("--installer",argv)

    def test_exact_xvfb_style_stderr_merge_is_restored_by_inner_fd(self):
        # Simulate the reviewed Ubuntu wrapper's exact final "$@" 2>&1,
        # no real X server, desktop, provider or privileged command.
        argv=launcher.namespace_argv({"PATH":"/usr/bin"},Path("/private/work"),1000,1000,
                                     "net:[1]",["--environment-preflight"])
        outer=next(x for x in argv if "exec 3>&2" in x)
        inner=next(x for x in argv if "PIXH_TEAM_UI_STAGE xvfb-ready" in x)
        wrapper='exec "$@" 2>&1'
        child='printf "%s\\n" "PIXH_TEAM_UI_STAGE dbus-ready" >&2; printf "%s\\n" "{\\"receipt\\":true}"'
        result=subprocess.run(["/bin/bash","-euc",outer,"--",
            "/bin/bash","-euc",wrapper,"--","/bin/bash","-euc",inner,"--",
            "/bin/bash","-euc",child],capture_output=True,check=True)
        self.assertEqual(result.stdout,b'{"receipt":true}\n')
        self.assertEqual(result.stderr.splitlines(),[
            b"PIXH_TEAM_UI_STAGE privileges-dropped",b"PIXH_TEAM_UI_STAGE xvfb-ready",
            b"PIXH_TEAM_UI_STAGE dbus-ready"])
        # Negative control: the old merge corrupts JSON and hides markers.
        old=subprocess.run(["/bin/bash","-euc",wrapper,"--",
                            "/bin/bash","-euc",child],capture_output=True,check=True)
        self.assertIn(b"PIXH_TEAM_UI_STAGE dbus-ready",old.stdout);self.assertEqual(old.stderr,b"")

    def test_xvfb_failure_categories_and_private_file_custody(self):
        prefix=markers(launcher.STAGES[:3])
        for code,raw,kind in ((1,b"Cannot establish any listening sockets","xvfb-socket-conflict"),
                              (1,b"Permission denied private/path","xvfb-permission-refused"),
                              (1,b"Could not create lock file","xvfb-lock-refused"),
                              (3,b"","xvfb-xauth-unavailable"),(6,b"","xvfb-arguments-refused"),
                              (1,b"unrecognized raw text","xvfb-start-refused")):
            with self.subTest(code=code,kind=kind),self.assertRaisesRegex(ValueError,
                    "^team-ui-launch-refused-privileges-dropped-"+kind+"$"):
                launcher.stage_result(prefix,code,raw)
        with tempfile.TemporaryDirectory() as tmp:
            work=Path(tmp).resolve()
            launcher.prepare_xvfb_files(work,os.getuid())
            self.assertEqual(launcher.read_xvfb_error(work,os.getuid()),b"")
            error=work/"xvfb-error.log";error.write_bytes(b"test")
            self.assertEqual(launcher.read_xvfb_error(work,os.getuid()),b"test")
            error.chmod(0o644)
            with self.assertRaises(ValueError):launcher.read_xvfb_error(work,os.getuid())

    def test_preflight_refuses_missing_optin_and_wrong_receipt(self):
        with patch.dict(os.environ,{},clear=True),patch.object(launcher,"source_context",return_value=CTX), \
             patch.object(launcher,"verified_namespace_process") as run:
            with self.assertRaises(ValueError):launcher.preflight()
            run.assert_not_called()
        with patch.dict(os.environ,{"PIXH_RUN_INSTALLED_TEAM_LOOPBACK":"1"},clear=True), \
             patch.object(launcher,"source_context",return_value=CTX), \
             patch.object(launcher,"verified_namespace_process",return_value=RECEIPT) as run, \
             redirect_stdout(io.StringIO()):
            self.assertEqual(launcher.preflight(),RECEIPT)
            self.assertEqual(run.call_args.args[1:],(["--environment-preflight"],90))
            for key,bad in (("nativeLaunched",True),("providerListenerOpened",True),
                            ("sourceCommit","f"*40),("publicationAuthorized",True)):
                changed=dict(RECEIPT);changed[key]=bad;run.return_value=changed
                with self.subTest(key=key),self.assertRaises(ValueError):launcher.preflight()

    def test_driver_environment_preflight_never_launches_application(self):
        with patch.object(driver,"source_context",return_value=CTX), \
             patch.object(driver,"native_environment") as checks, \
             patch.object(driver,"run_installed") as run,patch.object(driver,"serve") as serve:
            self.assertEqual(driver.environment_preflight(),RECEIPT)
            checks.assert_called_once_with(CTX);run.assert_not_called();serve.assert_not_called()


if __name__=="__main__":unittest.main()
