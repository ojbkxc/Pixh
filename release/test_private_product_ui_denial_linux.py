"""Offline synthetic contracts for the Linux product UI acceptance driver."""
import hashlib
import json
from pathlib import Path
import tempfile
import unittest
from unittest import mock
from types import SimpleNamespace

import private_product_ui_denial_linux as linux


def namespace():
    return {
        "uid": 1001, "namespace": "net:[222]", "parent_namespace": "net:[111]",
        "caps_effective": 0, "caps_permitted": 0, "no_new_privs": "1",
        "interfaces": [(1, "lo")], "routes4": [], "routes6": [],
        "addresses": [{"ifname": "lo", "addr_info": [], "flags": ["LOOPBACK"]}],
    }


class Node:
    def __init__(self, name="", role="frame", visible=True, owner=True, children=()):
        self.name, self.role, self.visible, self.owner = name, role, visible, owner
        self.children = children

    def get_name(self):
        return self.name

    def get_role_name(self):
        return self.role

    def get_child_count(self):
        return len(self.children)

    def get_child_at_index(self, index):
        return self.children[index]


class LinuxProductUiContracts(unittest.TestCase):
    def test_network_namespace_refuses_any_root_caps_route_or_address(self):
        self.assertEqual(linux.verify_namespace(namespace()), "net:[222]")
        for changed in (
            {"uid": 0}, {"namespace": "net:[111]"}, {"caps_effective": 1},
            {"caps_permitted": 1}, {"no_new_privs": "0"},
            {"interfaces": [(1, "lo"), (2, "eth0")]}, {"routes4": [{"dst": "default"}]},
            {"routes6": [{"dst": "default"}]},
            {"addresses": [{"ifname": "lo", "addr_info": [], "flags": ["LOOPBACK", "UP"]}]},
            {"addresses": [{"ifname": "lo", "addr_info": [{"local": "127.0.0.1"}], "flags": []}]},
        ):
            with self.subTest(changed=changed), self.assertRaises(ValueError):
                linux.verify_namespace(dict(namespace(), **changed))

    def test_window_parser_exact_owned_title_and_ambiguity(self):
        rows = linux.window_rows("0x001a 0 123 runner Pixh\n0x001b 0 123 runner Pixh - Confirm provider request\n")
        self.assertEqual(rows, [(26, 123, "Pixh"), (27, 123, linux.SEND)])
        for raw in ("arbitrary output", "0x001a 0 invalid runner Pixh"):
            with self.subTest(raw=raw), self.assertRaises(ValueError):
                linux.window_rows(raw)
        with self.assertRaises(ValueError):
            linux.one([26, 27], "ambiguous")

    def test_exact_accessible_control_never_selects_hidden_foreign_or_duplicate(self):
        visible = lambda node: node.visible
        owner = lambda node: node.owner
        exact = Node("设置", "push button")
        hidden = Node("设置", "push button", visible=False)
        other = Node("设置", "text")
        self.assertIs(linux.unique_visible(Node(children=(exact, hidden, other)), "设置",
                                          ("push button",), visible, owner), exact)
        self.assertIsNone(linux.unique_visible(Node(children=(hidden, other)), "设置",
                                               ("push button",), visible, owner))
        for sibling in (Node("设置", "push button"), Node("设置", "push button", owner=False)):
            with self.subTest(owner=sibling.owner), self.assertRaises(ValueError):
                linux.unique_visible(Node(children=(exact, sibling)), "设置",
                                     ("push button",), visible, owner)

    def test_action_exact_semantic_only_no_ambiguous_invocation(self):
        action = object()
        item = mock.Mock(spec_set=["get_action_iface"])
        item.get_action_iface.return_value = action
        api = SimpleNamespace(Action=mock.Mock(spec_set=["get_n_actions", "get_action_name", "do_action"]))
        api.Action.get_n_actions.return_value = 2
        api.Action.get_action_name.side_effect = lambda obj, i: ("click", "expand")[i]
        api.Action.do_action.return_value = True
        linux.exact_action(api, item)
        api.Action.do_action.assert_called_once_with(action, 0)
        for actions in (("expand", "collapse"), ("click", "press")):
            api.Action.do_action.reset_mock()
            api.Action.get_action_name.side_effect = lambda obj, i: actions[i]
            with self.subTest(actions=actions), self.assertRaises(ValueError):
                linux.exact_action(api, item)
            api.Action.do_action.assert_not_called()

    def test_gi_preflight_requires_exact_renamed_action_api(self):
        def methods(*names):
            return SimpleNamespace(**{name: (lambda *args: None) for name in names})
        api = SimpleNamespace(
            Accessible=methods("get_action_iface", "get_application", "get_process_id",
                               "get_child_count", "get_child_at_index", "get_name",
                               "get_role_name", "get_state_set", "get_component_iface",
                               "get_selection_iface", "get_text_iface"),
            Action=methods("get_n_actions", "get_action_name", "do_action"),
            Component=methods("get_extents", "grab_focus"),
            Selection=methods("select_child", "get_selected_child", "get_n_selected_children"),
            Text=methods("get_text"), StateSet=methods("contains"),
            init=lambda: None, get_desktop=lambda *_: None,
        )
        linux.verify_atspi_api(api)
        # A deprecated get_name alone must not be accepted or used as fallback.
        api.Action = methods("get_n_actions", "get_name", "do_action")
        with self.assertRaisesRegex(ValueError, "linux-product-ui-atspi-interfaces"):
            linux.verify_atspi_api(api)
        api.Action = methods("get_n_actions", "get_action_name", "do_action")
        del api.Accessible.get_action_iface
        with self.assertRaisesRegex(ValueError, "linux-product-ui-atspi-interfaces"):
            linux.verify_atspi_api(api)

    def test_send_dialog_cannot_choose_affirmative_button(self):
        self.assertEqual(set(linux.POLICY), {linux.ENABLE, linux.SETUP, linux.SEND})
        self.assertEqual(linux.POLICY[linux.ENABLE][0], "Enable for this session")
        self.assertEqual(linux.POLICY[linux.SETUP][0], "Confirm setup")
        self.assertEqual(linux.POLICY[linux.SEND][0], "Cancel")
        self.assertNotEqual(linux.POLICY[linux.SEND][0], "Send once")
        self.assertIn("No automatic resend.", linux.POLICY[linux.SEND][1])
        self.assertEqual(linux.ENDPOINT, "https://example.test/v1/chat/completions")


class ScratchReceiptTests(unittest.TestCase):
    def setUp(self):
        self.tmp=tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.log=Path(self.tmp.name).resolve()/linux.CANDIDATE_LOG
        self.build={"schemaVersion":1,"sourceCommit":"a"*40,"sourceTree":"b"*40,
                    "runId":"123","runAttempt":"1","target":linux.TARGET,
                    "nativeSha256":"c"*64,"nativeBytes":500,
                    "features":"native-model-runtime,tauri/custom-protocol",
                    "overlaySha256":"d"*64,"baselineNativeSha256":"e"*64}
        self.record={"schemaVersion":1,"version":"1.0.1","tag":"v1.0.1",
                     "sourceCommit":self.build["sourceCommit"],"target":linux.TARGET,
                     "asset":"Pixh-1.0.1-linux-x64.deb","bytes":100,"sha256":"1"*64}
        flags={key:True for key in linux.NORMAL_FLAGS}
        self.candidate={"status":"verified-unsigned-candidate-byte-inspection",
                        "candidate":self.record,"nativeProductBuild":self.build,
                        "nativeSha256":self.build["nativeSha256"],
                        "sourceTree":self.build["sourceTree"],"runId":"123","runAttempt":"1",
                        "scope":"private-extracted-normal-executable",
                        "productStartupNoMigration":True,"productStartupNoProviderMetadata":True,
                        "signatureStatus":"not-verified","publication":"disabled",
                        "functionalSmokeScope":"separate-feature-workflow-gate",
                        "actualSystemInstallation":False,"systemInstallationPerformed":False,
                        "noticeResources":{"inventorySha256":"2"*64,"projectLicenseVerified":True,
                                           "licenseComplianceVerified":False},**flags}
        self.installed={"status":"disposable-runner-system-install-and-remove-verified",
                        "scope":"native-package-install","sourceCommit":self.build["sourceCommit"],
                        "target":linux.TARGET,"assetSha256":"1"*64,"noticeInventorySha256":"2"*64,
                        "normalLaunch":{"scope":"system-installed-normal-executable",
                                        "systemInstallationPerformed":False,
                                        "nativeBytes":self.build["nativeBytes"],
                                        "nativeSha256":self.build["nativeSha256"],
                                        "nativeProductBuild":self.build,
                                        "productStartupNoMigration":True,
                                        "productStartupNoProviderMetadata":True,**flags},
                        "systemInstallationPerformed":True,"signatureStatus":"not-verified",
                        "uninstallScope":"owned-package-or-app-removed",
                        "licenseComplianceVerified":False,"gatekeeperOrSmartScreenVerified":False,
                        "publication":"disabled"}
        self.unavailable={"status":"same-job-private-install-pair-unavailable",
                          "reason":"authoritative-job-lookup-unavailable",
                          "sourceCommit":self.build["sourceCommit"],"sourceTree":self.build["sourceTree"],
                          "runId":"123","runAttempt":"1","target":linux.TARGET,
                          "stagingAuthorized":False,"publication":"disabled"}

    def write(self,rows=None):
        self.log.write_text("synthetic tool output\n"+"\n".join(json.dumps(x) for x in
                                (rows if rows is not None else
                                 [self.candidate,self.installed,self.unavailable]))+"\n",encoding="utf-8")

    def test_exact_local_install_receipt_binding_not_authority(self):
        self.write()
        result=linux.candidate_pair(self.log,self.build)
        self.assertTrue(result["sameInvocationInstallReceiptsBound"])
        self.assertFalse(result["authoritativeJobPairAvailable"])
        self.assertTrue(result["installedProductStartupPolicyVerified"])
        self.assertTrue(result["installedNativeProductBuildBound"])
        self.assertEqual(result["candidateLogSha256"],hashlib.sha256(self.log.read_bytes()).hexdigest())
        self.assertEqual(result["candidateAssetSha256"],self.record["sha256"])

    def test_mismatched_or_missing_receipts_refused(self):
        for patch in ({"nativeSha256":"0"*64},{"runId":"124"},{"productStartupNoMigration":False}):
            self.write([dict(self.candidate,**patch),self.installed,self.unavailable])
            with self.subTest(patch=patch),self.assertRaises(ValueError):
                linux.candidate_pair(self.log,self.build)
        for patch in ({"assetSha256":"0"*64},{"systemInstallationPerformed":False}):
            self.write([self.candidate,dict(self.installed,**patch),self.unavailable])
            with self.subTest(patch=patch),self.assertRaises(ValueError):
                linux.candidate_pair(self.log,self.build)
        for flag in ("productStartupNoMigration","productStartupNoProviderMetadata"):
            for value in (False,None):
                normal=dict(self.installed["normalLaunch"])
                if value is None:
                    normal.pop(flag)
                else:
                    normal[flag]=value
                self.write([self.candidate,dict(self.installed,normalLaunch=normal),self.unavailable])
                with self.subTest(flag=flag,value=value),self.assertRaisesRegex(ValueError,"product-ui-install-binding"):
                    linux.candidate_pair(self.log,self.build)
        for field in ("nativeBytes", "nativeSha256", "nativeProductBuild"):
            normal=dict(self.installed["normalLaunch"])
            normal.pop(field)
            self.write([self.candidate,dict(self.installed,normalLaunch=normal),self.unavailable])
            with self.subTest(field=field),self.assertRaisesRegex(ValueError,"product-ui-install-binding"):
                linux.candidate_pair(self.log,self.build)
        for patch in ({"nativeBytes":True},{"nativeBytes":501},{"nativeSha256":"9"*64},
                      *({"nativeProductBuild":dict(self.build,**{field:replacement})}
                        for field,replacement in (("sourceCommit","9"*40),("sourceTree","9"*40),
                                                  ("runId","124"),("runAttempt","2")))):
            normal=dict(self.installed["normalLaunch"],**patch)
            self.write([self.candidate,dict(self.installed,normalLaunch=normal),self.unavailable])
            with self.subTest(patch=patch),self.assertRaisesRegex(ValueError,"product-ui-install-binding"):
                linux.candidate_pair(self.log,self.build)
        for rows in ([self.candidate,self.installed],
                     [self.candidate,self.installed,self.unavailable,self.candidate],
                     [self.candidate,self.installed,dict(self.unavailable,status="same-job-private-install-pair-bound-not-authenticated")]):
            self.write(rows)
            with self.assertRaises(ValueError):
                linux.candidate_pair(self.log,self.build)

    def test_scratch_only_exact_added_files(self):
        source=self.build["sourceCommit"]
        good=b"".join(b"A\0"+p.encode()+b"\0" for p in sorted(linux.ADDED_PATHS))
        def fake_git(*args):
            if args[1]=="rev-parse":
                return ((linux.SHARED_VERIFIER_BLOB if args[2].startswith("HEAD:") else source)+"\n").encode()
            if args[1]=="rev-list":return (source+" "+linux.BASE+"\n").encode()
            if args[1]=="status":return b""
            if args[1]=="diff":return good
            raise AssertionError("unexpected git operation")
        linux.verify_scratch_source({"GITHUB_SHA":source},fake_git)
        def wrong_blob(*args):
            return b"0"*40 if args[1]=="rev-parse" and args[2].startswith("HEAD:") else fake_git(*args)
        with self.assertRaisesRegex(ValueError,"linux-product-ui-shared-verifier"):
            linux.verify_scratch_source({"GITHUB_SHA":source},wrong_blob)
        for wrong in (good+b"M\0apps/desktop/app.mjs\0",good.replace(b"A\0",b"M\0",1)):
            def altered(*args):
                return wrong if args[1]=="diff" else fake_git(*args)
            with self.assertRaisesRegex(ValueError,"linux-product-ui-source-scope"):
                linux.verify_scratch_source({"GITHUB_SHA":source},altered)

    def test_workflow_is_scratch_push_only_and_preserves_explicit_install(self):
        raw=(Path(linux.__file__).resolve().parent.parent/linux.WORKFLOW_PATH).read_text()
        self.assertIn("branches: ['ui-denial-audit/linux-*']",raw)
        self.assertIn("runs-on: ubuntu-24.04",raw)
        self.assertIn("contents: read",raw)
        self.assertIn("persist-credentials: false",raw)
        self.assertIn("--normal-launch --model-runtime-product --system-install",raw)
        for expected in ("--net --", "--no-new-privs", "--bounding-set=-all", "/usr/bin/env -i",
                         "/usr/bin/xvfb-run --auto-servernum", "/usr/bin/dbus-run-session --",
                         "PIXH_PRODUCT_UI_PARENT_NETNS=$ns", "--clear-groups"):
            self.assertIn(expected, raw)
        self.assertLess(raw.index("verify_atspi_api(Atspi)"), raw.index("Compile normal baseline"))
        self.assertLess(raw.index("/usr/bin/xvfb-run --auto-servernum"), raw.index("/usr/bin/dbus-run-session --"))
        for forbidden in ("workflow_dispatch","upload-artifact","contents: write","gh release","tags:"):
            self.assertNotIn(forbidden,raw)


class HostedGuardTests(unittest.TestCase):
    def test_exact_branch_and_session_no_credentials(self):
        env = {"GITHUB_ACTIONS":"true", "CI":"true", "RUNNER_ENVIRONMENT":"github-hosted",
               "RUNNER_OS":"Linux", "RUNNER_ARCH":"X64", "GITHUB_REPOSITORY":"ojbkxc/Pixh",
               "GITHUB_REPOSITORY_ID":"1519224815", "GITHUB_EVENT_NAME":"push",
               "GITHUB_JOB":"ui_denial", "GITHUB_WORKFLOW":"Pixh private Linux product UI denial",
               "GITHUB_REF":"refs/heads/ui-denial-audit/linux-test", "GITHUB_WORKFLOW_SHA":"a"*40,
               "GITHUB_SHA":"a"*40, "PIXH_PRODUCT_UI_AUDIT_INTENT":linux.INTENT,
               "DISPLAY":":100", "DBUS_SESSION_BUS_ADDRESS":"unix:path=/tmp/synthetic",
               "PIXH_PRODUCT_UI_PARENT_NETNS":"net:[111]"}
        with mock.patch.object(linux.sys,"platform","linux"):
            linux.guard_environment(env)
            for patch in ({"GITHUB_REF":"refs/heads/main"}, {"GITHUB_EVENT_NAME":"pull_request"},
                          {"RUNNER_ENVIRONMENT":"self-hosted"}, {"GITHUB_WORKFLOW_SHA":"b"*40},
                          {"ACTIONS_RUNTIME_TOKEN":"synthetic"}, {"GITHUB_TOKEN":"synthetic"},
                          {"CARGO_TARGET_DIR":"unreviewed"}, {"DISPLAY":""}):
                with self.subTest(patch=patch), self.assertRaises(ValueError):
                    linux.guard_environment(dict(env, **patch))

class FixedDiagnosticTests(unittest.TestCase):
    def test_known_label_only_and_no_raw_exception_message(self):
        with mock.patch.object(linux,"diagnostic_phase","MAIN_ROOT"):
            self.assertEqual(linux.diagnostic(ValueError("linux-product-ui-top-owner")),
                             linux.DIAGNOSTIC_PREFIX+"MAIN_ROOT:linux-product-ui-top-owner")
            self.assertEqual(linux.diagnostic(ValueError("private path /fixture/token")),
                             linux.DIAGNOSTIC_PREFIX+"MAIN_ROOT:VALUE")
            self.assertEqual(linux.diagnostic(AttributeError("private value")),
                             linux.DIAGNOSTIC_PREFIX+"MAIN_ROOT:ATTRIBUTE")

    def test_child_stderr_is_allowlisted_and_ambiguity_refused(self):
        valid = linux.DIAGNOSTIC_PREFIX+"CONTROL:linux-product-ui-control-unavailable"
        fake = linux.DIAGNOSTIC_PREFIX+"CONTROL:secret"
        self.assertEqual(linux.child_diagnostic(("private warning\n"+valid+"\n"+fake).encode()),valid)
        self.assertIsNone(linux.child_diagnostic((valid+"\n"+valid).encode()))
        self.assertIsNone(linux.child_diagnostic(fake.encode()))


class GtkModalIdentityTests(unittest.TestCase):
    def test_exact_frame_from_client_and_ewmh_properties(self):
        raw = (
            'xwininfo: Window id: 0x2a "Pixh - Enable model runtime"\n'
            "  Absolute upper-left X:  201\n"
            "  Absolute upper-left Y:  222\n"
            "  Width: 500\n  Height: 300\n  Border width: 0\n"
            "  Map State: IsViewable\n"
        )
        properties = (
            "WM_TRANSIENT_FOR(WINDOW): window id # 0x1a\n"
            "_NET_WM_PID(CARDINAL) = 123\n"
            "_NET_WM_STATE(ATOM) = _NET_WM_STATE_MODAL, _NET_WM_STATE_SKIP_TASKBAR\n"
            "_NET_FRAME_EXTENTS(CARDINAL) = 1, 2, 22, 3\n"
        )
        self.assertEqual(linux.x11_modal_frame(raw, properties, 42, 26, 123),
                         (200, 200, 503, 325))
        for changed in (raw.replace("0x2a", "0x2b"), raw.replace("IsViewable", "IsUnMapped"),
                        raw.replace("Border width: 0", "Border width: 1"),
                        raw+"  Width: 501\n", raw.replace("Width: 500", "Width: 0")):
            with self.subTest(changed=changed), self.assertRaises(ValueError):
                linux.x11_modal_frame(changed, properties, 42, 26, 123)
        for changed in (properties.replace("0x1a", "0x1b"),
                        properties.replace("= 123", "= 124"),
                        properties.replace("_NET_WM_STATE_MODAL, ", ""),
                        properties.replace("1, 2, 22, 3", "1, 2, 513, 3"),
                        properties.replace("_NET_FRAME_EXTENTS(CARDINAL)", "_OTHER(CARDINAL)"),
                        properties+"_NET_WM_PID(CARDINAL) = 123\n"):
            with self.subTest(changed=changed), self.assertRaises(ValueError):
                linux.x11_modal_frame(raw, changed, 42, 26, 123)

    def test_older_gtk_warning_only_exact_alert_bound_to_owned_modal_frame(self):
        title = linux.ENABLE
        frame = (200, 200, 503, 325)
        def node(name, role, *, visible=True, modal=True, owner=True, extents=frame):
            item = Node(name, role, visible=visible, owner=owner)
            item.modal, item.extents = modal, extents
            return item
        def select(*nodes):
            return linux.unique_native_dialog(nodes, title,
                lambda item: item.visible, lambda item: item.modal,
                lambda item: item.owner, lambda item: item.extents, frame)
        warning = node("Warning", "alert")
        titled = node(title, "dialog")
        self.assertIs(select(warning), warning)
        self.assertIs(select(titled), titled)
        self.assertIsNone(select(node("Warning", "dialog"), node("Other", "alert"),
                                 node("Warning", "alert", visible=False)))
        for wrong in (node("Warning", "alert", owner=False),
                      node("Warning", "alert", modal=False),
                      node("Warning", "alert", extents=(200, 200, 504, 325))):
            with self.subTest(wrong=wrong), self.assertRaises(ValueError):
                select(wrong)
        for second in (titled, node("Warning", "alert"),
                       node("Warning", "alert", extents=(0, 0, 90, 90))):
            with self.subTest(second=second), self.assertRaises(ValueError):
                select(warning, second)

    def test_modal_frame_check_precedes_every_native_semantic_action(self):
        # Guard the integration ordering, not a substitute for an actual GUI.
        import inspect
        source = inspect.getsource(linux.Driver.decision)
        first = source.index("frame = self.modal_frame(title, dialog)")
        body = source.index("linux-product-ui-dialog-content")
        button = source.index("self.control(root, button")
        repeat = source.index("self.modal_frame(title, dialog) == frame")
        action = source.index("exact_action(self.a, target)")
        self.assertLess(first, body)
        self.assertLess(body, button)
        self.assertLess(button, repeat)
        self.assertLess(repeat, action)


class OwnerRelationDiagnosticTests(unittest.TestCase):
    class Access:
        def __init__(self, pid, parent=None, app=None, index=0):
            self.pid, self.parent, self.app, self.index = pid, parent, app, index
            self.children = []
        def get_process_id(self):
            return self.pid
        def get_application(self):
            return self.app
        def get_parent(self):
            return self.parent
        def get_index_in_parent(self):
            return self.index
        def get_child_count(self):
            return len(self.children)
        def get_child_at_index(self, index):
            return self.children[index]

    def test_fixed_enums_record_root_app_node_and_parent_without_ids(self):
        root = self.Access(123)
        remote = self.Access(456, parent=root)
        root.children = [remote]
        self.assertEqual(linux.owner_relation(remote, root, None, None, 123),
            linux.OWNER_RELATION_PREFIX+"ROOT_SAME:APP_ABSENT:NODE_OTHER:PARENT_RECIPROCAL")
        remote.index = -1
        self.assertEqual(linux.owner_relation(remote, root, self.Access(456), 456, 123),
            linux.OWNER_RELATION_PREFIX+"ROOT_SAME:APP_OTHER:NODE_OTHER:PARENT_ROOT_UNVERIFIED")
        remote.parent = None
        self.assertEqual(linux.observed_parent_chain(remote, root), "ABSENT")
        remote.parent = remote
        self.assertEqual(linux.observed_parent_chain(remote, root), "CYCLE")
        current = root
        for _ in range(41):
            current = self.Access(456, parent=current)
        self.assertEqual(linux.observed_parent_chain(current, root), "BOUND")
        inaccessible = mock.Mock(spec_set=["get_process_id", "get_parent"])
        inaccessible.get_process_id.side_effect = RuntimeError("private")
        inaccessible.get_parent.side_effect = RuntimeError("private")
        self.assertEqual(linux.owner_relation(inaccessible, root, self.Access(0), 0, 123),
            linux.OWNER_RELATION_PREFIX+"ROOT_SAME:APP_UNKNOWN:NODE_UNKNOWN:PARENT_UNKNOWN")

    def test_edit_owner_diagnostic_never_changes_authorization(self):
        import io
        driver = object.__new__(linux.Driver)
        driver.pid = 123
        root = self.Access(123)
        remote = self.Access(456, parent=root, app=self.Access(456))
        root.children = [remote]
        stream = io.StringIO()
        with mock.patch.object(linux, "diagnostic_phase", "EDIT"), mock.patch.object(linux.sys, "stderr", stream):
            self.assertFalse(driver.same_application(remote, diagnostic_root=root))
            self.assertIn("ROOT_SAME:APP_OTHER:NODE_OTHER:PARENT_RECIPROCAL", stream.getvalue())
            self.assertNotIn("456", stream.getvalue())
            self.assertNotIn("123", stream.getvalue())
            stream.seek(0); stream.truncate(0)
            remote.app = root
            self.assertTrue(driver.same_application(remote, diagnostic_root=root))
            self.assertEqual(stream.getvalue(), "")
        with mock.patch.object(linux, "diagnostic_phase", "DIALOG"), mock.patch.object(linux.sys, "stderr", stream):
            remote.app = self.Access(456)
            self.assertFalse(driver.same_application(remote, diagnostic_root=root))
            self.assertEqual(stream.getvalue(), "")

    def test_parent_wrapper_only_relays_single_fixed_relation_on_exact_owner_denial(self):
        fixed = linux.DIAGNOSTIC_PREFIX+"EDIT:linux-product-ui-accessible-owner"
        marker = linux.OWNER_RELATION_PREFIX+"ROOT_SAME:APP_OTHER:NODE_OTHER:PARENT_ABSENT"
        private = linux.OWNER_RELATION_PREFIX+"ROOT_123:APP_OTHER:NODE_OTHER:PARENT_ABSENT"
        self.assertEqual(linux.child_owner_relation(("private warning\n"+private+"\n"+marker).encode(), fixed), marker)
        self.assertIsNone(linux.child_owner_relation((marker+"\n"+marker).encode(), fixed))
        self.assertIsNone(linux.child_owner_relation(private.encode(), fixed))
        self.assertIsNone(linux.child_owner_relation(marker.encode(), linux.DIAGNOSTIC_PREFIX+"DIALOG:linux-product-ui-accessible-owner"))
        self.assertIsNone(linux.child_owner_relation(marker.encode(), None))


if __name__ == "__main__":
    unittest.main()
