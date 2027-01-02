"""Offline diagnostic/argument contracts. Never runs sudo, a GUI or a provider."""
from contextlib import redirect_stdout
import io
import http.client
import os
import subprocess
import tempfile
from pathlib import Path
import unittest
from unittest.mock import patch,Mock

import team_execution_linux_launch as launcher
import team_execution_installed_linux as driver


def markers(stages,extra=b""):
    return b"".join(("PIXH_TEAM_UI_STAGE "+s+"\n").encode() for s in stages)+extra


RUSTC=(Path("/toolchains/1.90.0-x86_64-unknown-linux-gnu/bin/rustc"),"a"*64)


CTX={"intent":launcher.INTENT,"linuxLoopbackRequested":True,"sourceCommit":"a"*40,
     "sourceTree":"b"*40,"target":"linux-x64","runId":"123","runAttempt":"1","entrypoint":"candidate-push"}
RECEIPT={"schema":"pixh-team-ui-environment-preflight-v2",**{k:CTX[k] for k in
         ("sourceCommit","sourceTree","target","runId","runAttempt","entrypoint")},
         "environmentVerified":True,"ownedWindowManagerVerified":True,
         "ownedDriverStatusVerified":True,"driverCleanupVerified":True,
         "nativeLaunched":False,"sessionCreated":False,"providerListenerOpened":False,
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
        argv=launcher.namespace_argv({"PATH":"/usr/bin","GITHUB_TOKEN":"dummy-secret","RUSTUP_HOME":"/host/rustup","CARGO_HOME":"/host/cargo",
                  "DISPLAY":":0","DBUS_SESSION_BUS_ADDRESS":"host-bus"},
                  Path("/private/work"),1000,1000,"net:[1]",["--environment-preflight"],RUSTC)
        self.assertEqual(argv[:7],["sudo","-n","/usr/bin/unshare","--net","--fork","--kill-child=SIGKILL","--"])
        for expected in ("--reuid=1000","--regid=1000","--clear-groups","--no-new-privs",
                         "--bounding-set=-all","--inh-caps=-all","--ambient-caps=-all",
                         "DBUS_SYSTEM_BUS_ADDRESS=unix:path=/private/work/no-system-bus",
                         "--server-args=-screen 0 1600x1000x24 -nolisten tcp","--environment-preflight",
                         "RUSTUP_AUTO_INSTALL=0",launcher.RUSTC_PATH+"="+str(RUSTC[0]),launcher.RUSTC_SHA+"="+RUSTC[1]):
            self.assertIn(expected,argv)
        self.assertFalse(any("dummy-secret" in arg or "host-bus" in arg or "/host/" in arg or arg=="DISPLAY=:0" for arg in argv))
        self.assertNotIn("--installed-native",argv);self.assertNotIn("--installer",argv)

    def test_exact_xvfb_style_stderr_merge_is_restored_by_inner_fd(self):
        # Simulate the reviewed Ubuntu wrapper's exact final "$@" 2>&1,
        # no real X server, desktop, provider or privileged command.
        argv=launcher.namespace_argv({"PATH":"/usr/bin"},Path("/private/work"),1000,1000,
                                     "net:[1]",["--environment-preflight"],RUSTC)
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
            for key,bad in (("nativeLaunched",True),("sessionCreated",True),("providerListenerOpened",True),
                            ("ownedDriverStatusVerified",False),("driverCleanupVerified",False),
                            ("sourceCommit","f"*40),("publicationAuthorized",True)):
                changed=dict(RECEIPT);changed[key]=bad;run.return_value=changed
                with self.subTest(key=key),self.assertRaises(ValueError):launcher.preflight()

    def test_parent_resolves_only_already_installed_pinned_toolchain(self):
        response=lambda stdout: subprocess.CompletedProcess([],0,stdout=stdout,stderr=b"")
        with patch.object(launcher.subprocess,"run",side_effect=[
                response(b"stable-x86_64-unknown-linux-gnu\n"),
        ]) as run:
            with self.assertRaisesRegex(ValueError,"team-ui-rustc-toolchain-unavailable"):
                launcher.resolve_installed_rustc({})
            self.assertEqual(run.call_count,1)
            self.assertEqual(run.call_args.kwargs["env"]["RUSTUP_AUTO_INSTALL"],"0")
        listed=b"1.90.0-x86_64-unknown-linux-gnu (active, default)\n"
        with patch.object(launcher.subprocess,"run",side_effect=[response(listed),
                response((str(RUSTC[0])+"\n").encode())]) as run, \
             patch.object(launcher,"rustc_identity",return_value=RUSTC[1]) as identity:
            self.assertEqual(launcher.resolve_installed_rustc({}),RUSTC)
            self.assertEqual(run.call_args.args[0],("rustup","which","--toolchain","1.90.0","rustc"))
            identity.assert_called_once()
        with patch.object(launcher.subprocess,"run",side_effect=[response(listed),
                response(b"/wrong/bin/rustc\n")]),patch.object(launcher,"rustc_identity") as identity:
            with self.assertRaisesRegex(ValueError,"team-ui-rustc-toolchain-path"):
                launcher.resolve_installed_rustc({})
            identity.assert_not_called()

    def test_child_rustc_requires_same_exact_path_hash_version(self):
        with tempfile.TemporaryDirectory() as tmp:
            work=Path(tmp).resolve()
            path=work/"1.90.0-x86_64-unknown-linux-gnu"/"bin"/"rustc"
            path.parent.mkdir(parents=True)
            path.write_bytes(b"synthetic compiler-probe fixture only")
            path.chmod(0o700)
            digest=launcher.file_digest(path)[1]
            env={launcher.RUSTC_PATH:str(path),launcher.RUSTC_SHA:digest,
                 "PATH":str(path.parent)+":/usr/bin","RUSTUP_AUTO_INSTALL":"0"}
            valid=b"release: 1.90.0\nhost: x86_64-unknown-linux-gnu\n"
            # No synthetic executable is ever launched. Only the reporter's
            # stdout is mocked; path and byte digests are real local files.
            with patch.object(launcher.subprocess,"run",return_value=subprocess.CompletedProcess([],0,stdout=valid)):
                self.assertEqual(launcher.verify_isolated_rustc(env),path)
                for changed in (dict(env,PIXH_PRIVATE_RUSTC_SHA256="f"*64),
                                dict(env,PATH="/usr/bin"),
                                dict(env,RUSTUP_HOME="/not-in-sandbox"),
                                dict(env,PIXH_PRIVATE_RUSTC_PATH="/usr/bin/rustc")):
                    with self.assertRaises(ValueError):launcher.verify_isolated_rustc(changed)
                path.write_bytes(b"changed fixture")
                with self.assertRaisesRegex(ValueError,"team-ui-rustc-digest"):
                    launcher.verify_isolated_rustc(env)
            with patch.object(launcher.subprocess,"run",return_value=subprocess.CompletedProcess([],0,
                    stdout=b"release: 1.91.0\nhost: x86_64-unknown-linux-gnu\n")):
                with self.assertRaisesRegex(ValueError,"team-ui-rustc-identity"):
                    launcher.verify_isolated_rustc(env)

    def test_fixed_environment_failure_categories_and_source_command(self):
        for stage,exc,expected in (
            ("source-context",subprocess.CalledProcessError(1,("rustc","private-arg"),output=b"sensitive"),"team-ui-check-source-context-command-rustc"),
            ("source-context",ValueError("product-build-rust-host"),"product-build-rust-host"),
            ("namespace",subprocess.CalledProcessError(2,["ip","private-path"]),"team-ui-check-namespace-command-ip"),
            ("display",FileNotFoundError("private-path"),"team-ui-check-display-missing-file"),
            ("tools",PermissionError("private-path"),"team-ui-check-tools-permission"),
            ("gi",ImportError("private-name"),"team-ui-check-gi-import"),
            ("listeners",ValueError("webdriver-listener-set"),"webdriver-listener-set"),
            ("listeners",ValueError("private-content"),"team-ui-check-listeners-invalid-value"),
            ("namespace",KeyError("private-name"),"team-ui-check-namespace-missing-field"),
            ("tools",subprocess.TimeoutExpired(["private-command"],1),"team-ui-check-tools-timeout"),
            ("tools",subprocess.CalledProcessError(2,["private-command"]),"team-ui-check-tools-command"),
        ):
            with self.subTest(stage=stage),self.assertRaises(ValueError) as cm:
                with driver.environment_check(stage):
                    raise exc
            self.assertEqual(str(cm.exception),expected)
            self.assertEqual(driver.refusal_code(cm.exception),expected)
        with patch.object(driver,"verify_isolated_rustc"),patch.object(driver,"source_context",side_effect=subprocess.CalledProcessError(1,("rustc","-vV"))), \
             patch.object(driver,"native_environment") as check:
            with self.assertRaisesRegex(ValueError,"^team-ui-check-source-context-command-rustc$"):
                driver.environment_preflight()
            check.assert_not_called()

    def test_post_environment_errors_preserve_nearest_fixed_scope(self):
        for stage,exc,expected in (
            ("native-driver-owner",FileNotFoundError("private pid/path"),"team-ui-check-native-driver-owner-missing-file"),
            ("webdriver-session",http.client.RemoteDisconnected("raw private body"),"team-ui-check-webdriver-session-webdriver-http"),
            ("native-dialog-owner",subprocess.CalledProcessError(1,["wmctrl","raw private window"],output=b"secret"),"team-ui-check-native-dialog-owner-command-wmctrl"),
            ("product-owner",PermissionError("private process"),"team-ui-check-product-owner-permission"),
            ("atspi-bus",TypeError("private type"),"team-ui-check-atspi-bus-type"),
            ("ui-click",ValueError("webdriver-click-visible-nav-team-hidden"),"webdriver-click-visible-nav-team-hidden"),
            ("normal-exit",subprocess.TimeoutExpired(["private-command"],1),"team-ui-check-normal-exit-timeout"),
            ("process-cleanup",ProcessLookupError("private pid"),"team-ui-check-process-cleanup-os"),
        ):
            with self.subTest(stage=stage),self.assertRaises(ValueError) as cm:
                with driver.environment_check("fixture-start"):
                    with driver.environment_check(stage):
                        raise exc
            self.assertEqual(str(cm.exception),expected)
            self.assertEqual(driver.refusal_code(cm.exception),expected)
            with self.assertRaisesRegex(ValueError,"^team-ui-launch-refused-environment-verified-"+expected+"$"):
                launcher.stage_result(markers(launcher.STAGES,
                    ("PIXH_INSTALLED_TEAM_EXECUTION_REFUSED "+expected+"\n").encode()),1)

    def test_real_exercise_early_focus_and_click_failure_are_separate(self):
        client=Mock();dialogs=Mock();fixture=Mock();fixture.counts.return_value=(0,0)
        dialogs.focus.side_effect=subprocess.CalledProcessError(1,["xdotool","private-id"])
        with self.assertRaisesRegex(ValueError,"^team-ui-check-ui-focus-command-xdotool$"):
            driver.exercise(client,dialogs,fixture,Path("/not-used"),Mock(),"window")
        client.click.assert_not_called()
        dialogs.focus.side_effect=None
        client.click.side_effect=http.client.RemoteDisconnected("private remote body")
        with self.assertRaisesRegex(ValueError,"^team-ui-check-ui-click-webdriver-http$"):
            driver.exercise(client,dialogs,fixture,Path("/not-used"),Mock(),"window")
        client.click.assert_called_once()
        fixture.authorize_once.assert_not_called()

    def test_exercise_only_creates_execution_observation_after_catalog_and_refresh(self):
        for failed in ("catalog-readback","refresh-click",None):
            client=Mock();client.session="session"
            dialogs=Mock();fixture=Mock();fixture.counts.return_value=(0,0)
            order=[];permits=[]
            def click(selector,recheck,**kwargs):
                order.append(("click",selector))
                if selector=="#team-execution-refresh" and failed=="refresh-click":
                    raise ValueError("team-ui-fixture-refresh-refused")
                if selector=="#team-execution-enable":
                    permits.append(kwargs["enabled_observation"])
                    raise ValueError("team-ui-fixture-stop-at-enable")
                self.assertEqual(kwargs,{})
            client.click.side_effect=click
            dialogs.decision.side_effect=lambda title,*args:order.append(("modal",title))
            def readback(*args):
                order.append(("readback",args[3]))
                if failed=="catalog-readback":raise ValueError("team-ui-fixture-readback-refused")
            with self.subTest(failed=failed),patch.object(driver,"revision",return_value=3), \
                 patch.object(driver,"wait_ui_readback",side_effect=readback):
                with self.assertRaises(ValueError):
                    driver.exercise(client,dialogs,fixture,Path("/not-used"),Mock(),"window")
            if failed is None:
                self.assertEqual(order,[("click",driver.TEAM),("click","#team-setup-refresh"),
                    ("click","#team-setup-enable"),("modal",driver.TEAM_TITLE),
                    ("readback","team-enabled"),("click","#team-execution-refresh"),("click","#team-execution-enable")])
                self.assertEqual(len(permits),1)
                self.assertIs(type(permits[0]),driver.ExecutionEnableObservation)
                self.assertEqual((permits[0].session,permits[0].window),("session","window"))
            else:
                self.assertEqual(permits,[])
                self.assertNotIn(("click","#team-execution-enable"),order)
            fixture.authorize_once.assert_not_called()

    def test_idle_preflight_uses_only_status_and_exact_owned_listener_set(self):
        proc=Mock(pid=102);proc.poll.return_value=None
        app_env={"PATH":"/usr/bin"}
        native=Path("/usr/bin/pixh");webkit=Path("/usr/bin/WebKitWebDriver")
        with patch.object(driver,"owned_child",return_value=(103,(102,102,55))) as owner, \
             patch.object(driver,"process_isolated") as isolated,patch.object(driver,"listeners") as listeners, \
             patch.object(driver.WebDriver,"request",return_value={"ready":True}) as request:
            client,pid,stamp=driver.owned_webdriver_ready(proc,webkit,native,Path("/owned"),"net:[2]",app_env,{})
            self.assertIsNone(client.session);self.assertEqual((pid,stamp),(103,(102,102,55)))
            request.assert_called_once_with("GET","/status")
            self.assertEqual(owner.call_count,2);self.assertEqual(isolated.call_count,2)
            listeners.assert_called_once_with({driver.DRIVER_PORT:102,driver.NATIVE_PORT:103})
        with patch.object(driver,"owned_child",side_effect=[(103,(102,102,55)),(103,(102,102,56))]), \
             patch.object(driver,"process_isolated") as isolated,patch.object(driver,"listeners") as listeners, \
             patch.object(driver.WebDriver,"request",return_value={"ready":True}):
            with self.assertRaisesRegex(ValueError,"team-ui-driver-owner-changed"):
                driver.owned_webdriver_ready(proc,webkit,native,Path("/owned"),"net:[2]",app_env,{})
            isolated.assert_not_called();listeners.assert_not_called()

    def test_idle_preflight_cleanup_never_creates_session_or_provider(self):
        wm=Mock(pid=101);wm.poll.return_value=None
        proc=Mock(pid=102);proc.poll.return_value=None
        driver_bin=Path("/verified/tauri-driver");webkit=Path("/usr/bin/WebKitWebDriver")
        client=Mock();client.session=None
        with tempfile.TemporaryDirectory() as tmp,patch.dict(os.environ,{"RUNNER_TEMP":tmp},clear=True), \
             patch.object(driver,"enable_linux_subreaper") as subreaper, \
             patch.object(driver,"start_window_manager",return_value=wm), \
             patch.object(driver,"verify_window_manager") as verify_wm, \
             patch.object(driver,"start_webdriver",return_value=proc), \
             patch.object(driver,"owned_webdriver_ready",return_value=(client,103,(102,102,55))) as ready, \
             patch.object(driver,"serve") as serve,patch.object(driver,"launch_once") as launch, \
             patch.object(driver.os,"killpg") as kill, \
             patch.object(driver,"wait_linux_group_quiescent",return_value=(True,True)) as quiescent, \
             patch.object(driver,"listeners") as listeners:
            driver.idle_driver_preflight("net:[2]",driver_bin,webkit)
            subreaper.assert_called_once();verify_wm.assert_called_once()
            self.assertEqual(ready.call_args.args[-1],{})
            kill.assert_called_once_with(102,driver.signal.SIGKILL)
            quiescent.assert_called_once_with(102);wm.terminate.assert_called_once()
            listeners.assert_called_once_with({})
            serve.assert_not_called();launch.assert_not_called();client.start.assert_not_called()
            quiescent.return_value=(False,True)
            with self.assertRaisesRegex(ValueError,"team-ui-idle-preflight-driver-cleanup"):
                driver.idle_driver_preflight("net:[2]",driver_bin,webkit)
            # Even cleanup failure must still reap the WM, and may not report success.
            self.assertEqual(wm.terminate.call_count,2)

    def test_driver_environment_preflight_never_launches_application(self):
        scope=("net:[2]",91,Path("/verified/tauri-driver"),Path("/usr/bin/WebKitWebDriver"),{},None)
        with patch.object(driver,"verify_isolated_rustc") as compiler,patch.object(driver,"source_context",return_value=CTX), \
             patch.object(driver,"native_environment",return_value=scope) as checks, \
             patch.object(driver,"idle_driver_preflight") as idle, \
             patch.object(driver,"run_installed") as run,patch.object(driver,"serve") as serve:
            self.assertEqual(driver.environment_preflight(),RECEIPT)
            compiler.assert_called_once_with(os.environ);checks.assert_called_once_with(CTX)
            idle.assert_called_once_with(scope[0],scope[2],scope[3])
            run.assert_not_called();serve.assert_not_called()
            idle.side_effect=ValueError("team-ui-idle-preflight-driver-cleanup")
            with self.assertRaisesRegex(ValueError,"team-ui-idle-preflight-driver-cleanup"):
                driver.environment_preflight()


if __name__=="__main__":unittest.main()
