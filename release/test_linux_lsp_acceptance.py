"""Offline policy/receipt/owned-action models, not hosted UI or actual install."""
from copy import deepcopy
from pathlib import Path
import json
import os
import time
import unittest
from unittest.mock import Mock,patch
import linux_lsp_acceptance as lsp
import windows_combined_acceptance as combined
import private_product_build as build
import private_system_install as install
import team_execution_linux_atspi_preflight as ax
import team_execution_linux_launch as launcher
from reset_candidate_policy import REPO,REPO_ID,OWNER,OWNER_ID
from test_team_execution_linux_atspi_preflight import Node,fixture

ROOT=Path(__file__).resolve().parents[1]

def admission_fixture():
    src,tree="a"*40,"b"*40
    env={"GITHUB_ACTIONS":"true","CI":"true","RUNNER_ENVIRONMENT":"github-hosted",
         "GITHUB_REPOSITORY":REPO,"GITHUB_REPOSITORY_ID":str(REPO_ID),
         "GITHUB_ACTOR":OWNER,"GITHUB_ACTOR_ID":str(OWNER_ID),"GITHUB_TRIGGERING_ACTOR":OWNER,
         "GITHUB_EVENT_NAME":"push","GITHUB_REF":lsp.REF,"GITHUB_WORKFLOW":lsp.WORKFLOW,
         "GITHUB_WORKFLOW_REF":REPO+"/"+lsp.WORKFLOW_PATH+"@"+lsp.REF,
         "GITHUB_JOB":"build","GITHUB_RUN_ATTEMPT":"1","RUNNER_OS":"Linux","RUNNER_ARCH":"X64",
         "PIXH_TARGET_PLATFORM":lsp.TARGET,lsp.ENV:lsp.INTENT,"GITHUB_SHA":src,
         "PIXH_EXPECTED_TREE":tree,"PIXH_EXPECTED_SOURCE":src,"GITHUB_WORKFLOW_SHA":src,
         "GITHUB_RUN_ID":"123"}
    event={"ref":lsp.REF,"after":src,"deleted":False,"forced":False,"created":True,
           "repository":{"id":REPO_ID,"full_name":REPO},"sender":{"id":OWNER_ID,"login":OWNER},
           "head_commit":{"id":src}}
    checkout={"commit":src,"tree":tree,"trackedClean":True}
    identity=json.loads((ROOT/"release/identity.json").read_bytes())
    overlay=(ROOT/"apps/desktop/src-tauri/tauri.lsp-reviewed-host-overlay.json").read_bytes()
    return env,event,checkout,identity,overlay,overlay

def status_fixture():
    ctx=lsp.admit(*admission_fixture())
    receipt=build.build_record(ctx,ctx["overlaySha256"],"d"*64,(20,"e"*64))
    asset={"schemaVersion":1,"version":ctx["version"],"tag":"v"+ctx["version"],"sourceCommit":ctx["sourceCommit"],
           "target":ctx["target"],"asset":f"Pixh-{ctx['version']}-linux-x64.deb","bytes":123,"sha256":"f"*64}
    owners={key:"verified-webkit-renderer" for key in ("settings","security","navigation","read","initialStatus","idleStatus","start")}
    observed=lsp.expected_status(ctx,receipt,(asset["bytes"],asset["sha256"]),owners)
    flags={k:True for k in ("normalBinaryExecution","normalWindowObserved","normalExitVerified","profileReopenVerified",
                            "profileRemoved","productStartupNoMigration","productStartupNoProviderMetadata")}
    cand={"nativeProductBuild":receipt,"candidate":asset,"sourceTree":ctx["sourceTree"],"nativeSha256":receipt["nativeSha256"],
          "noticeResources":{"inventorySha256":"c"*64},"runId":ctx["runId"],"runAttempt":ctx["runAttempt"],
          "status":"verified-unsigned-candidate-byte-inspection","actualSystemInstallation":False,
          "signatureStatus":"not-verified","publication":"disabled","scope":"private-extracted-normal-executable",**flags}
    launch={"nativeProductBuild":receipt,"nativeSha256":receipt["nativeSha256"],"nativeBytes":receipt["nativeBytes"],
            "linuxLspStatus":observed,"scope":"system-installed-normal-executable",**flags}
    installed={"normalLaunch":launch,"noticeInventorySha256":"c"*64,
               "status":"disposable-runner-system-install-and-remove-verified","systemInstallationPerformed":True,
               "sourceCommit":ctx["sourceCommit"],"target":ctx["target"],"assetSha256":asset["sha256"],
               "signatureStatus":"not-verified","publication":"disabled","licenseComplianceVerified":False,
               "gatekeeperOrSmartScreenVerified":False,"scope":"native-package-install","uninstallScope":"owned-package-or-app-removed"}
    return ctx,receipt,cand,installed,asset,observed

class Tests(unittest.TestCase):
    def test_exact_separate_intent_and_mixed_context_refusal(self):
        args=admission_fixture();ctx=lsp.admit(*args)
        self.assertEqual(build.policy_for_context(ctx).features,"native-lsp-reviewed-host,tauri/custom-protocol")
        self.assertFalse(build.reset_context(ctx));self.assertFalse(build.execution_context(ctx));self.assertFalse(combined.is_context(ctx))
        for key in args[0]:
            env=dict(args[0]);del env[key]
            with self.subTest(key=key),self.assertRaises(ValueError):lsp.admit(env,*args[1:])
        for key in (combined.ENV,"PIXH_RESET_INTENT","PIXH_TEAM_EXECUTION_ACCEPTANCE_INTENT","GH_TOKEN"):
            with self.subTest(key=key),self.assertRaises(ValueError):lsp.admit(dict(args[0],**{key:"synthetic"}),*args[1:])
        for change in ({"forced":True},{"deleted":True},{"inputs":{}},{"ref":"refs/heads/main"}):
            with self.assertRaises(ValueError):lsp.admit(args[0],dict(args[1],**change),*args[2:])
        with self.assertRaises(ValueError):lsp.admit(*args[:5],args[5]+b"x")
        with self.assertRaises(ValueError):build.build_record(ctx,ctx["overlaySha256"],"e"*64,(20,"e"*64))
        with self.assertRaises(ValueError):combined.checked(ctx)
        # A caller cannot supply a freshly constructed workflow policy even
        # if its values resemble the fixed LSP/Windows admissions.
        from dataclasses import replace
        import private_installed_product_context as shared
        with self.assertRaises(ValueError):shared.admit(*args,replace(shared.LINUX_LSP,ref=shared.LINUX_LSP.ref))


    def test_actual_receipt_shape_cannot_claim_lsp_launch_or_publication(self):
        ctx,receipt,cand,installed,asset,observed=status_fixture()
        final=lsp.verify_final(ctx,receipt,cand,installed,asset,"c"*64)
        self.assertTrue(final["systemInstallationVerified"]);self.assertFalse(final["languageServerLaunchInvoked"])
        self.assertFalse(final["nativeConsentVerified"]);self.assertFalse(final["publicationAuthorized"])
        for key,bad in (("startInitiallyDisabled",False),("navigationActions",4),("readStatusActions",2),
                        ("languageServerLaunchInvoked",True),("fixtureLaunched",True),("hoverVerified",True),
                        ("nativeConsentVerified",True),("publicationAuthorized",True),("ownedWindowVerified",1),
                        ("nativeSha256","x"*64),("jobKey","other"),("assetBytes",1)):
            with self.subTest(key=key),self.assertRaises(ValueError):
                lsp.verify_status(dict(observed,**{key:bad}),ctx,receipt,(123,"f"*64))
        wrong=deepcopy(installed);wrong["normalLaunch"]["profileReopenVerified"]=False
        with self.assertRaises(ValueError):lsp.verify_final(ctx,receipt,cand,wrong,asset,"c"*64)
        wrong=deepcopy(cand);wrong["noticeResources"]["inventorySha256"]="d"*64
        with self.assertRaises(ValueError):lsp.verify_final(ctx,receipt,wrong,installed,asset,"c"*64)

    def test_fixed_owned_navigation_and_read_never_invokes_start(self):
        api,frame,team,settings,owner=fixture()
        frame.children.remove(team)
        actions=[]
        def do_action(node,index):
            self.assertEqual(index,0)
            actions.append(node.name)
            if node.name=="设置":
                security=frame.add(Node("凭据与权限","push button",101,(30,140,140,30)))
                # An otherwise owned parent changes for one read after the
                # confirmed navigation action. The complete fresh tree must
                # settle; Settings must not be invoked twice.
                first=[True]
                def parent_once():
                    if first:
                        first.pop()
                        return settings
                    return frame
                security.get_parent=Mock(side_effect=parent_once)
            elif node.name=="凭据与权限":
                frame.add(Node("打开本机语言服务","push button",101,(30,190,180,30)))
            elif node.name=="打开本机语言服务":
                frame.add(Node(ax.LSP_READ,"push button",101,(30,240,230,30)))
                frame.add(Node(ax.LSP_INITIAL,"status bar",101,(30,290,300,30),actions=()))
                frame.add(Node(ax.LSP_START,"push button",101,(30,340,230,30),enabled=False))
            elif node.name==ax.LSP_READ:
                for child in frame.children:
                    if child.name==ax.LSP_INITIAL:child.name=ax.LSP_IDLE
                    if child.name==ax.LSP_START:child.enabled=True
            else:self.fail("unexpected business action")
            return True
        api.Action.do_action=Mock(side_effect=do_action)
        found=ax.lsp_read_idle(api,100,frame.box,owner,lambda:None,lambda:None,time.monotonic()+5)
        self.assertEqual(actions,["设置","凭据与权限","打开本机语言服务",ax.LSP_READ])
        self.assertEqual(set(found),{"settings","security","navigation","read","initialStatus","idleStatus","start"})
        self.assertEqual(api.Action.do_action.call_count,4)

    def test_parent_settle_is_owned_read_only_bounded_and_never_accepts_persistent(self):
        for foreign in (False,True):
            api,frame,team,settings,owner=fixture()
            team.parent=settings
            if foreign:settings.pid=999
            recheck=Mock();window=Mock()
            with self.subTest(foreign=foreign),self.assertRaisesRegex(ValueError,
                    "team-atspi-accessible-owner" if foreign else
                    "team-atspi-owned-parent-mismatch-renderer-host-host"):
                ax.lsp_read_idle(api,100,frame.box,owner,recheck,window,time.monotonic()+5)
            api.Action.do_action.assert_not_called()
            self.assertEqual(recheck.call_count,1 if foreign else 2)
            self.assertEqual(window.call_count,recheck.call_count)

    def test_parent_settle_budget_is_single_across_navigation(self):
        api,frame,team,settings,owner=fixture()
        first=[True]
        def parent_once():
            if first:
                first.pop()
                return settings
            return frame
        team.get_parent=parent_once
        def do_action(node,index):
            self.assertIs(node,settings)
            security=frame.add(Node("凭据与权限","push button",101,(30,140,140,30)))
            security.parent=settings
            return True
        api.Action.do_action=Mock(side_effect=do_action)
        check=Mock()
        with self.assertRaisesRegex(ValueError,"team-atspi-owned-parent-mismatch-renderer-host-host"):
            ax.lsp_read_idle(api,100,frame.box,owner,check,check,time.monotonic()+5)
        api.Action.do_action.assert_called_once_with(settings,0)

    def test_initial_start_enabled_is_refused_without_status_read_or_launch(self):
        api,frame,team,settings,owner=fixture()
        frame.children.remove(team)
        actions=[]
        def do_action(node,index):
            actions.append(node.name)
            if node.name=="设置":
                frame.add(Node("凭据与权限","push button",101,(30,140,140,30)))
            elif node.name=="凭据与权限":
                frame.add(Node("打开本机语言服务","push button",101,(30,190,180,30)))
            elif node.name=="打开本机语言服务":
                frame.add(Node(ax.LSP_READ,"push button",101,(30,240,230,30)))
                frame.add(Node(ax.LSP_INITIAL,"status bar",101,(30,290,300,30),actions=()))
                # Incorrect native/UI state must not silently proceed.
                frame.add(Node(ax.LSP_START,"push button",101,(30,340,230,30),enabled=True))
            else:self.fail("unexpected read or launch")
            return True
        api.Action.do_action=Mock(side_effect=do_action)
        with self.assertRaisesRegex(ValueError,"team-atspi-lsp-control-unavailable"):
            ax.lsp_read_idle(api,100,frame.box,owner,lambda:None,lambda:None,time.monotonic()+.03)
        self.assertEqual(actions,["设置","凭据与权限","打开本机语言服务"])

    def test_wrong_owner_or_unacknowledged_action_stops_no_retry(self):
        api,frame,team,settings,owner=fixture()
        settings.pid=999
        with self.assertRaises(ValueError):ax.lsp_read_idle(api,100,frame.box,owner,lambda:None,lambda:None,time.monotonic()+1)
        api.Action.do_action.assert_not_called()
        api,frame,team,settings,owner=fixture()
        api.Action.do_action=Mock(return_value=False)
        with self.assertRaisesRegex(ValueError,"team-atspi-lsp-action-refused"):
            ax.lsp_read_idle(api,100,frame.box,owner,lambda:None,lambda:None,time.monotonic()+1)
        api.Action.do_action.assert_called_once()

    def test_exact_namespace_and_install_guard(self):
        rust=(Path("/toolchains/1.90.0-x86_64-unknown-linux-gnu/bin/rustc"),"a"*64)
        argv=launcher.namespace_argv({"PATH":"/usr/bin",lsp.ENV:lsp.INTENT,"GITHUB_TOKEN":"synthetic"},
            Path("/owned"),1000,1000,"net:[1]",["--lsp-status","--installed-native","/usr/bin/pixh","--installer","/owned/pixh.deb"],
            rust,atspi_readonly=True)
        self.assertIn(str(launcher.ROOT/"release/team_execution_linux_atspi_preflight.py"),argv)
        self.assertIn("--lsp-status",argv);self.assertIn(lsp.ENV+"="+lsp.INTENT,argv)
        self.assertFalse(any("synthetic" in part for part in argv))
        with patch.dict(os.environ,{lsp.ENV:lsp.INTENT,"GITHUB_REF":lsp.REF},clear=True),patch.object(install,"guard") as guard:
            with self.assertRaisesRegex(ValueError,"linux-lsp-install-mode"):
                install.verify_system_install(Path("/tmp/pkg"),{},{},"windows-x64",Path("/tmp/work"),
                     (1,"0"*64),None,Path("/tmp/native"),{},product_runtime=True,linux_lsp_acceptance=True)
            guard.assert_not_called()
        workflow=(ROOT/lsp.WORKFLOW_PATH).read_text()
        for exact in ("branches: [private-lsp/linux-installed-status-v1]","contents: read","cancel-in-progress: false",
                      "persist-credentials: false","--normal-launch --system-install --linux-lsp-acceptance",
                      "PIXH_ALLOW_DISPOSABLE_SYSTEM_INSTALL: '1'"):
            self.assertIn(exact,workflow)
        for prohibited in ("workflow_dispatch","contents: write","upload-artifact","gh release","secrets.",
                           "pull_request_target","--team-execution-acceptance","--model-runtime-product","tauri-driver"):
            self.assertNotIn(prohibited,workflow)

if __name__=="__main__":unittest.main()
