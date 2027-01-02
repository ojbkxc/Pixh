"""Offline read-only AT-SPI contract tests; no native product, action or network."""
from copy import deepcopy
from pathlib import Path
from types import SimpleNamespace
import time
import unittest
from unittest.mock import patch,Mock

import team_execution_linux_atspi_preflight as ax
import team_execution_acceptance as gate
import team_execution_linux_launch as launcher
import private_system_install as install
import test_team_execution_acceptance as admission


class Node:
    def __init__(self,name,role,pid,box=(0,0,20,20),enabled=True,actions=("click",)):
        self.name=name;self.role=role;self.pid=pid;self.box=box
        self.enabled=enabled;self.actions=actions;self.children=[];self.parent=None;self.app=self
    def add(self,node):
        self.children.append(node);node.parent=self;node.app=self.app
        return node
    def get_name(self):return self.name
    def get_role_name(self):return self.role
    def get_process_id(self):return self.pid
    def get_application(self):return self.app
    def get_parent(self):return self.parent
    def get_child_count(self):return len(self.children)
    def get_child_at_index(self,i):return self.children[i]
    def get_state_set(self):
        return SimpleNamespace(contains=lambda n:n in ("SHOWING","VISIBLE") or
                               (self.enabled and n in ("ENABLED","SENSITIVE")))
    def get_component_iface(self):return self
    def get_action_iface(self):return self


def fixture():
    desktop=Node("desktop","desktop",12)
    app=desktop.add(Node("Pixh","application",100));app.app=app
    frame=app.add(Node("Pixh","frame",100,(10,20,800,600)))
    team=frame.add(Node("团队任务","push button",101,(30,40,100,30)))
    settings=frame.add(Node("设置","push button",100,(30,90,100,30)))
    state=SimpleNamespace(**{n:n for n in ("DEFUNCT","STALE","SHOWING","VISIBLE","ENABLED","SENSITIVE")})
    api=SimpleNamespace(get_desktop=lambda i:desktop,StateType=state,CoordType=SimpleNamespace(SCREEN=1),
        Component=SimpleNamespace(get_extents=lambda node,coord:SimpleNamespace(
            x=node.box[0],y=node.box[1],width=node.box[2],height=node.box[3])),
        Action=SimpleNamespace(get_n_actions=lambda node:len(node.actions),
            get_action_name=lambda node,i:node.actions[i],
            do_action=Mock(side_effect=AssertionError("no action permitted"))))
    def owner(node):
        ax.require(node.pid in (100,101) and node.app.pid==100,"team-atspi-accessible-owner")
        return "native-host" if node.pid==100 else "verified-webkit-renderer"
    return api,frame,team,settings,owner


def context():
    env,_,checkout,identity,raw,tracked=admission.Tests().context()
    source=env["GITHUB_SHA"]
    env.update(GITHUB_EVENT_NAME="push",GITHUB_REF=gate.LINUX_ATSPI_REF,
        GITHUB_WORKFLOW_REF=gate.REPO+"/"+gate.WORKFLOW_PATH+"@"+gate.LINUX_ATSPI_REF)
    event={"ref":gate.LINUX_ATSPI_REF,"after":source,"deleted":False,"forced":False,"created":True,
        "repository":{"id":gate.REPO_ID,"full_name":gate.REPO},
        "sender":{"id":gate.OWNER_ID,"login":gate.OWNER},"head_commit":{"id":source}}
    return env,event,checkout,identity,raw,tracked


class Tests(unittest.TestCase):
    def test_exact_new_route_not_loopback_or_publication(self):
        args=context();ctx=gate.admit(*args);gate._check_context(ctx)
        self.assertEqual(ctx["entrypoint"],gate.LINUX_ATSPI_ENTRYPOINT)
        self.assertFalse(ctx["linuxLoopbackRequested"]);self.assertFalse(ctx["publicationAuthorized"])
        for key,bad in (("GITHUB_ACTOR","other"),("GITHUB_RUN_ATTEMPT","2"),
                        ("PIXH_TARGET_PLATFORM","windows-x64"),("GITHUB_REF",gate.CANDIDATE_REF)):
            env={**args[0],key:bad}
            with self.subTest(key=key),self.assertRaises(ValueError):gate.admit(env,*args[1:])
        for key,bad in (("linuxLoopbackRequested",True),("target","windows-x64"),("publicationAuthorized",True)):
            with self.assertRaises(ValueError):gate._check_context({**ctx,key:bad})
        ax.scoped(ctx,{**args[0],ax.ENV:ax.INTENT})
        with self.assertRaises(ValueError):ax.scoped(ctx,{**args[0],ax.ENV:ax.INTENT,"PIXH_RUN_INSTALLED_TEAM_LOOPBACK":"1"})
        with self.assertRaises(ValueError):ax.scoped(ctx,args[0])

    def test_read_only_unique_control_exposure(self):
        api,frame,team,settings,owner=fixture()
        self.assertEqual(ax.read_controls(api,100,frame.box,owner,time.monotonic()+5),
                         {"team":"verified-webkit-renderer","settings":"native-host"})
        api.Action.do_action.assert_not_called()
        for case in ("foreign","parent","ambiguous","geometry","action","window"):
            api,frame,team,settings,owner=fixture()
            if case=="foreign":team.pid=999
            elif case=="parent":team.parent=settings
            elif case=="ambiguous":frame.add(Node("团队任务","push button",101,(60,50,80,20)))
            elif case=="geometry":team.box=(1000,1000,70,20)
            elif case=="action":team.actions=("click","press")
            elif case=="window":frame.box=(0,0,100,100)
            with self.subTest(case=case),self.assertRaises(ValueError):
                ax.read_controls(api,100,(10,20,800,600),owner,time.monotonic()+5)
            api.Action.do_action.assert_not_called()
        api,frame,team,settings,owner=fixture();team.enabled=False
        self.assertIsNone(ax.read_controls(api,100,frame.box,owner,time.monotonic()+5))
        api.Action.do_action.assert_not_called()

    def test_tree_refusals_report_exact_subcondition_without_reading_foreign_nodes(self):
        for case,expected in (
            ("null","team-atspi-tree-null-item"),
            ("parent-null","team-atspi-tree-parent-null"),
            ("parent-mismatch","team-atspi-tree-parent-mismatch"),
            ("child-count","team-atspi-tree-child-count"),
            ("node-count","team-atspi-tree-node-count"),
            ("depth","team-atspi-tree-depth"),
        ):
            api,frame,team,settings,owner=fixture()
            if case=="null":frame.children.insert(0,None)
            elif case=="parent-null":team.parent=None
            elif case=="parent-mismatch":team.parent=settings
            elif case=="child-count":frame.get_child_count=lambda:2049
            elif case=="node-count":frame.get_child_count=lambda:2048
            elif case=="depth":
                cursor=frame
                for _ in range(33):cursor=cursor.add(Node("filler","filler",100))
            with self.subTest(case=case),self.assertRaisesRegex(ValueError,"^"+expected+"$"):
                ax.read_controls(api,100,frame.box,owner,time.monotonic()+5)
            api.Action.do_action.assert_not_called()

    def test_renderer_requires_actual_owned_kernel_ancestry(self):
        renderer=Path("/usr/lib/WebKitWebProcess")
        facts={101:(102,100,12),102:(100,100,11),100:(99,100,10)}
        with patch.object(ax.Path,"resolve",return_value=renderer), \
             patch.object(ax,"process_stamp",side_effect=lambda pid:facts[pid]), \
             patch.object(ax,"process_isolated") as isolated:
            mode,chain=ax.ancestry(101,100,facts[100],"net:[2]",renderer)
            self.assertEqual(mode,"verified-webkit-renderer")
            self.assertEqual(chain,((101,facts[101]),(102,facts[102]),(100,facts[100])))
            self.assertEqual(isolated.call_count,3)
            facts[102]=(100,999,11)
            with self.assertRaisesRegex(ValueError,"team-atspi-renderer-group"):
                ax.ancestry(101,100,facts[100],"net:[2]",renderer)
        with patch.object(ax.Path,"resolve",return_value=Path("/other")):
            with self.assertRaisesRegex(ValueError,"team-atspi-renderer-pid"):
                ax.ancestry(101,100,(99,100,10),"net:[2]",renderer)

    def test_bus_address_and_window_geometry_refuse_unknown_owner(self):
        with patch.object(ax,"command",return_value=b"('tcp:host=example.test',)\n"), \
             patch.object(ax,"process_isolated") as owner:
            with self.assertRaisesRegex(ValueError,"team-atspi-bus-address"):
                ax.bus_identity("net:[2]")
            owner.assert_not_called()
        raw="""xwininfo: Window id: 0x123 "Pixh"

  Absolute upper-left X:  12
  Absolute upper-left Y:  44
  Width: 800
  Height: 600
  Border width: 0
  Map State: IsViewable
"""
        props="_NET_WM_PID(CARDINAL) = 100\n_NET_FRAME_EXTENTS(CARDINAL) = 2, 2, 24, 2\n"
        self.assertEqual(ax.window_frame(raw,props,0x123,100),(10,20,804,626))
        with self.assertRaises(ValueError):ax.window_frame(raw,props,0x123,101)
        with self.assertRaises(ValueError):ax.window_frame(raw.replace("IsViewable","IsUnMapped"),props,0x123,100)

    def test_receipt_cannot_claim_invocation_consent_or_release(self):
        ctx=gate.admit(*context());build={"nativeSha256":"a"*64};asset=(15,"b"*64)
        receipt=ax.expected_receipt(ctx,build,asset,{"team":"native-host","settings":"verified-webkit-renderer"})
        self.assertEqual(ax.validate_final_preflight(receipt,ctx,build,asset),receipt)
        for key,bad in (("nativeSha256","c"*64),("teamExecution",True),("controlActionInvoked",True),
                        ("providerListenerOpened",True),("nativeConsentVerified",True),
                        ("publicationAuthorized",True),("ownedWindowVerified",1)):
            with self.subTest(key=key),self.assertRaises(ValueError):
                ax.validate_final_preflight({**receipt,key:bad},ctx,build,asset)
        changed=deepcopy(receipt);changed["controls"]["team"]["owner"]="arbitrary"
        with self.assertRaises(ValueError):ax.validate_final_preflight(changed,ctx,build,asset)
        with self.assertRaises(ValueError):gate.require_full_acceptance(receipt)

    def test_no_webdriver_child_route_and_wrong_platform_refuses_install(self):
        rust=(Path("/toolchains/1.90.0-x86_64-unknown-linux-gnu/bin/rustc"),"a"*64)
        argv=launcher.namespace_argv({"PATH":"/usr/bin",ax.ENV:ax.INTENT,"GITHUB_TOKEN":"synthetic"},
            Path("/owned"),1000,1000,"net:[1]",["--installed-native","/usr/bin/pixh","--installer","/owned/pixh.deb"],
            rust,atspi_readonly=True)
        self.assertIn(str(launcher.ROOT/"release/team_execution_linux_atspi_preflight.py"),argv)
        self.assertNotIn(str(launcher.ROOT/"release/team_execution_installed_linux.py"),argv)
        self.assertIn(ax.ENV+"="+ax.INTENT,argv);self.assertFalse(any("synthetic" in p for p in argv))
        workflow=(Path(__file__).resolve().parents[1]/gate.WORKFLOW_PATH).read_text()
        # Generic interactive Linux tools/preflight are positively scoped;
        # neither read-only AT-SPI nor the four-host startup-only matrix
        # can match this exact workflow condition on a candidate push.
        interactive=("runner.os == 'Linux' && (github.ref == '"+gate.CANDIDATE_REF+
                     "' || (github.event_name == 'workflow_dispatch' && inputs.linux_loopback))")
        for title in ("Install matching Linux accessibility and WebDriver tools",
                      "Verify isolated Linux UI environment before compilation"):
            step=workflow.split("- name: "+title+"\n",1)[1].split("- name:",1)[0]
            self.assertEqual([line.strip() for line in step.splitlines() if line.strip().startswith("if:")],
                             ["if: "+interactive])
            self.assertNotIn(gate.LINUX_ATSPI_REF,step)
            self.assertNotIn(gate.STARTUP_MATRIX_REF,step)
        atspi=workflow.split("- name: Install only standard Linux AT-SPI read-only tools\n",1)[1].split("- name:",1)[0]
        self.assertIn("if: github.ref == '"+gate.LINUX_ATSPI_REF+"' && runner.os == 'Linux'",atspi)
        self.assertNotIn("tauri-driver",atspi)
        self.assertIn("export "+ax.ENV+"="+ax.INTENT,workflow)
        self.assertNotIn("upload-artifact",workflow)
        with patch.object(install,"guard") as guard:
            with self.assertRaisesRegex(ValueError,"team-linux-atspi-preflight-install-mode"):
                install.verify_system_install(Path("/tmp/pkg"),{},{},"windows-x64",Path("/tmp/work"),
                    (1,"0"*64),None,Path("/tmp/native"),{},product_runtime=True,team_linux_atspi_preflight=True)
            guard.assert_not_called()


if __name__=="__main__":unittest.main()
