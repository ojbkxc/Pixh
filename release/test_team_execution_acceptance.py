"""Synthetic contract tests only. No native worker, external request or release."""
from copy import deepcopy
from contextlib import redirect_stdout
import io
import json
import os
from unittest.mock import patch
import private_product_build as product
import private_candidate as candidate
import export_unsigned_release as exporter
import subprocess
from pathlib import Path
import tempfile
import unittest

import team_execution_acceptance as gate
from product_build_policy import resolve_product_policy, RESET_V101_INTENT, NEW_V103_INTENT


class Tests(unittest.TestCase):
    def context(self):
        version="1.0.3";source="a"*40;tree="b"*40
        policy=resolve_product_policy(version,gate.INTENT)
        raw=(Path(__file__).resolve().parents[1]/policy.overlay).read_bytes()
        env={"GITHUB_ACTIONS":"true","CI":"true","RUNNER_ENVIRONMENT":"github-hosted",
             "GITHUB_REPOSITORY":gate.REPO,"GITHUB_REPOSITORY_ID":str(gate.REPO_ID),
             "GITHUB_ACTOR":gate.OWNER,"GITHUB_ACTOR_ID":str(gate.OWNER_ID),
             "GITHUB_TRIGGERING_ACTOR":gate.OWNER,"GITHUB_EVENT_NAME":"workflow_dispatch",
             "GITHUB_REF":"refs/heads/main","GITHUB_WORKFLOW":gate.WORKFLOW,
             "GITHUB_WORKFLOW_REF":gate.REPO+"/"+gate.WORKFLOW_PATH+"@refs/heads/main",
             "GITHUB_WORKFLOW_SHA":source,"GITHUB_SHA":source,"PIXH_EXPECTED_SOURCE":source,
             "PIXH_EXPECTED_TREE":tree,"GITHUB_JOB":"build","GITHUB_RUN_ATTEMPT":"1",
             "GITHUB_RUN_ID":"123","PIXH_TEAM_EXECUTION_ACCEPTANCE_INTENT":gate.INTENT,
             "PIXH_TARGET_PLATFORM":"linux-x64","RUNNER_OS":"Linux","RUNNER_ARCH":"X64"}
        event={"inputs":{"intent":gate.INTENT,"source_commit":source,"source_tree":tree,
                         "targets":"all","version":version,"linux_loopback":"false"}}
        checkout={"commit":source,"tree":tree,"trackedClean":True}
        ident={"version":version,"repository":gate.REPO,"product":"Pixh","appIdentifier":"com.ojbkxc.pixh",
               "artifactExtensions":dict(gate.ARTIFACT_EXTENSIONS),
               "publication":{"state":"disabled","updateEndpoint":None,"updaterPublicKey":None,"signingEnabled":False}}
        return env,event,checkout,ident,raw,raw

    def test_exact_actual_overlay_and_legacy_policy_distinct(self):
        ctx=gate.admit(*self.context())
        self.assertEqual(ctx["features"],"native-team-execution-product,tauri/custom-protocol")
        self.assertFalse(ctx["publicationAuthorized"])
        self.assertEqual(resolve_product_policy("1.0.1",RESET_V101_INTENT).features,
                         "native-team-product,tauri/custom-protocol")
        self.assertEqual(resolve_product_policy("1.0.3",NEW_V103_INTENT,"linux-x64").features,
                         "native-workspace-linux,tauri/custom-protocol")
        for key,bad in (("GITHUB_WORKFLOW","Pixh fresh reset candidate verification"),
                        ("GITHUB_RUN_ATTEMPT","2"),("GITHUB_ACTOR","other"),
                        ("RUNNER_ARCH","ARM64"),("TAURI_SIGNING_PRIVATE_KEY","synthetic"),
                        ("PIXH_PUBLICATION_WRITE_TOKEN","synthetic")):
            args=self.context();args[0][key]=bad
            with self.subTest(key=key),self.assertRaises(ValueError):gate.admit(*args)
        args=list(self.context());args[-1]+=b"\n"
        with self.assertRaises(ValueError):gate.admit(*args)

    def test_real_git_admission_exact_overlay_and_no_release_context(self):
        env,event,_,identity,raw,_=self.context()
        policy=resolve_product_policy(identity["version"],gate.INTENT)
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve();overlay=root/policy.overlay
            overlay.parent.mkdir(parents=True);overlay.write_bytes(raw)
            (root/"release").mkdir()
            (root/"release/identity.json").write_text(json.dumps(identity),encoding="utf-8")
            (root/".gitattributes").write_text(f"/{policy.overlay} -text\n")
            def git(*args):
                return subprocess.run(["git","-c","core.autocrlf=true",*args],cwd=root,check=True,
                                      stdout=subprocess.PIPE,stderr=subprocess.PIPE).stdout
            git("init");git("add","--",".gitattributes",policy.overlay,"release/identity.json")
            git("-c","user.name=Pixh Test","-c","user.email=test@example.test",
                "-c","commit.gpgsign=false","commit","-m","synthetic exact execution feature overlay")
            source=git("rev-parse","HEAD").decode().strip()
            tree=git("rev-parse","HEAD^{tree}").decode().strip()
            env.update(GITHUB_SHA=source,GITHUB_WORKFLOW_SHA=source,PIXH_EXPECTED_SOURCE=source,
                       PIXH_EXPECTED_TREE=tree,GITHUB_EVENT_PATH=str(root/"event.json"))
            event["inputs"].update(source_commit=source,source_tree=tree)
            (root/"event.json").write_text(json.dumps(event),encoding="utf-8")
            result=product.execution_product_admission(root,source,tree,env=env)
            self.assertEqual(result["sourceCommit"],source)
            self.assertEqual(result["overlaySha256"],gate.sha(raw))
            with self.assertRaises(ValueError):
                exporter.require_product_workflow_context(env,identity["version"],source,tree)
            overlay.write_bytes(raw.replace(b"\n",b"\r\n"))
            with self.assertRaisesRegex(ValueError,"product-overlay-git-blob"):
                product.execution_product_admission(root,source,tree,env=env)

    def test_exact_owner_candidate_push_only_linux_and_no_forged_dispatch(self):
        env,_,checkout,identity,raw,tracked=self.context()
        source=env["GITHUB_SHA"]
        env.update(GITHUB_EVENT_NAME="push",GITHUB_REF=gate.CANDIDATE_REF,
                   GITHUB_WORKFLOW_REF=gate.REPO+"/"+gate.WORKFLOW_PATH+"@"+gate.CANDIDATE_REF)
        event={"ref":gate.CANDIDATE_REF,"after":source,"deleted":False,"forced":False,"created":True,
               "repository":{"id":gate.REPO_ID,"full_name":gate.REPO},
               "sender":{"id":gate.OWNER_ID,"login":gate.OWNER},"head_commit":{"id":source}}
        ctx=gate.admit(env,event,checkout,identity,raw,tracked)
        self.assertEqual(ctx["entrypoint"],"candidate-push")
        self.assertTrue(ctx["linuxLoopbackRequested"])
        self.assertEqual(ctx["target"],"linux-x64")
        for k,bad in (("forced",True),("deleted",True),("after","f"*40),("ref","refs/heads/main"),
                      ("sender",{"id":1,"login":"other"}),("head_commit",{"id":"f"*40}),("inputs",{})):
            changed=deepcopy(event);changed[k]=bad
            with self.subTest(k=k),self.assertRaises(ValueError):gate.admit(env,changed,checkout,identity,raw,tracked)
        for k,bad in (("GITHUB_REF","refs/heads/main"),("GITHUB_REF","refs/heads/private-team-execution/unapproved"),
                      ("GITHUB_WORKFLOW_REF",gate.REPO+"/"+gate.WORKFLOW_PATH+"@refs/heads/main"),
                      ("GITHUB_RUN_ATTEMPT","2"),("PIXH_TARGET_PLATFORM","windows-x64"),
                      ("GITHUB_ACTOR","other"),("PIXH_EXPECTED_TREE","f"*40)):
            changed=env.copy();changed[k]=bad
            with self.subTest(k=k),self.assertRaises(ValueError):gate.admit(changed,event,checkout,identity,raw,tracked)
        manual=gate.admit(*self.context())
        self.assertEqual(manual["entrypoint"],"manual-main")
        self.assertFalse(manual["linuxLoopbackRequested"])


    def test_owner_startup_matrix_candidate_exact_four_targets_no_interaction(self):
        env,_,checkout,identity,raw,tracked=self.context()
        source=env["GITHUB_SHA"]
        env.update(GITHUB_EVENT_NAME="push",GITHUB_REF=gate.STARTUP_MATRIX_REF,
                   GITHUB_WORKFLOW_REF=gate.REPO+"/"+gate.WORKFLOW_PATH+"@"+gate.STARTUP_MATRIX_REF)
        event={"ref":gate.STARTUP_MATRIX_REF,"after":source,"deleted":False,"forced":False,"created":True,
               "repository":{"id":gate.REPO_ID,"full_name":gate.REPO},
               "sender":{"id":gate.OWNER_ID,"login":gate.OWNER},"head_commit":{"id":source}}
        for target,(host,arch,_,_) in gate.POLICY.items():
            e={**env,"PIXH_TARGET_PLATFORM":target,"RUNNER_OS":host,"RUNNER_ARCH":arch}
            ctx=gate.admit(e,event,checkout,identity,raw,tracked)
            self.assertEqual(ctx["entrypoint"],gate.STARTUP_MATRIX_ENTRYPOINT)
            self.assertEqual(ctx["target"],target)
            self.assertFalse(ctx["linuxLoopbackRequested"])
            self.assertFalse(ctx["publicationAuthorized"])
            gate._check_context(ctx)
            for key,bad in (("linuxLoopbackRequested",True),("publicationAuthorized",True)):
                with self.subTest(target=target,key=key),self.assertRaises(ValueError):gate._check_context({**ctx,key:bad})
            for key,bad in (("GITHUB_REF",gate.STARTUP_MATRIX_REF+"-other"),("GITHUB_RUN_ATTEMPT","2"),
                            ("GITHUB_ACTOR","other"),("RUNNER_ARCH","ARM64" if arch=="X64" else "X64"),
                            ("PIXH_EXPECTED_TREE","f"*40),("PIXH_RUN_INSTALLED_TEAM_LOOPBACK","1"),
                            ("PIXH_LINUX_TEAM_ATSPI_PREFLIGHT_INTENT","unexpected"),
                            ("PIXH_MAC_TEAM_AX_PREFLIGHT_INTENT","unexpected"),
                            ("PIXH_RUN_INSTALLED_TEAM_WINDOWS_PREFLIGHT","unexpected"),
                            ("PIXH_WINDOWS_TEAM_UIA_PREFLIGHT_INTENT","unexpected")):
                changed={**e,key:bad}
                with self.subTest(target=target,key=key),self.assertRaises(ValueError):gate.admit(changed,event,checkout,identity,raw,tracked)
            for key,bad in (("forced",True),("deleted",True),("after","f"*40),("inputs",{})):
                with self.subTest(target=target,key=key),self.assertRaises(ValueError):gate.admit(e,{**event,key:bad},checkout,identity,raw,tracked)
            with self.assertRaises(ValueError):
                exporter.require_product_workflow_context(e,identity["version"],source,checkout["tree"])
        workflow=(Path(__file__).resolve().parents[1]/gate.WORKFLOW_PATH).read_text()
        for title in ("Install matching Linux accessibility", "Verify isolated Linux UI environment"):
            step=workflow.split("- name: "+title,1)[1].split("- name:",1)[0]
            self.assertIn(gate.CANDIDATE_REF,step)
            self.assertNotIn(gate.STARTUP_MATRIX_REF,step)
            self.assertNotIn("github.event_name == 'push'",step)

    def test_exact_mac_ax_candidate_push_only_native_macs_no_loopback(self):
        env,_,checkout,identity,raw,tracked=self.context()
        source=env["GITHUB_SHA"]
        env.update(GITHUB_EVENT_NAME="push",GITHUB_REF=gate.MAC_AX_CANDIDATE_REF,
                   GITHUB_WORKFLOW_REF=gate.REPO+"/"+gate.WORKFLOW_PATH+"@"+gate.MAC_AX_CANDIDATE_REF)
        event={"ref":gate.MAC_AX_CANDIDATE_REF,"after":source,"deleted":False,"forced":False,"created":True,
               "repository":{"id":gate.REPO_ID,"full_name":gate.REPO},
               "sender":{"id":gate.OWNER_ID,"login":gate.OWNER},"head_commit":{"id":source}}
        for target,arch in (("macos-x64","X64"),("macos-arm64","ARM64")):
            e={**env,"PIXH_TARGET_PLATFORM":target,"RUNNER_OS":"macOS","RUNNER_ARCH":arch}
            ctx=gate.admit(e,event,checkout,identity,raw,tracked)
            self.assertEqual(ctx["entrypoint"],gate.MAC_AX_ENTRYPOINT)
            self.assertFalse(ctx["linuxLoopbackRequested"])
            self.assertFalse(ctx["publicationAuthorized"])
            gate._check_context(ctx)
            for k,bad in (("linuxLoopbackRequested",True),("target","linux-x64"),
                          ("entrypoint","candidate-push"),("publicationAuthorized",True)):
                changed={**ctx,k:bad}
                with self.subTest(k=k),self.assertRaises(ValueError):gate._check_context(changed)
            with self.assertRaises(ValueError):
                exporter.require_product_workflow_context(e,identity["version"],source,checkout["tree"])
            for k,bad in (("GITHUB_REF",gate.CANDIDATE_REF),("GITHUB_EVENT_NAME","workflow_dispatch"),
                          ("GITHUB_ACTOR","other"),("GITHUB_RUN_ATTEMPT","2"),
                          ("RUNNER_ARCH","ARM64" if arch=="X64" else "X64")):
                changed={**e,k:bad}
                with self.subTest(k=k),self.assertRaises(ValueError):
                    gate.admit(changed,event,checkout,identity,raw,tracked)
            for k,bad in (("forced",True),("ref",gate.CANDIDATE_REF),
                          ("sender",{"id":1,"login":"other"}),("inputs",{})):
                with self.subTest(k=k),self.assertRaises(ValueError):
                    gate.admit(e,{**event,k:bad},checkout,identity,raw,tracked)
        for target,host in (("linux-x64","Linux"),("windows-x64","Windows")):
            changed={**env,"PIXH_TARGET_PLATFORM":target,"RUNNER_OS":host,"RUNNER_ARCH":"X64"}
            with self.assertRaises(ValueError):gate.admit(changed,event,checkout,identity,raw,tracked)
        manual_args=self.context();manual_args[0].update(PIXH_TARGET_PLATFORM="macos-arm64",
                                                        RUNNER_OS="macOS",RUNNER_ARCH="ARM64")
        manual=gate.admit(*manual_args)
        self.assertEqual(manual["entrypoint"],"manual-main")
        self.assertFalse(manual["linuxLoopbackRequested"])

    def test_opt_in_compiler_invocation_and_receipt_are_distinct(self):
        ctx=gate.admit(*self.context())
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve();native=root/"pixh";native.write_bytes(b"baseline")
            receipt=root/resolve_product_policy(ctx["version"],gate.INTENT).receipt
            raw=self.context()[-1].decode()
            def cargo(argv,**kwargs):
                self.assertIn("--features",argv)
                self.assertIn(ctx["features"],argv)
                self.assertEqual(kwargs["env"]["TAURI_CONFIG"],raw)
                self.assertNotIn("native-smoke",argv)
                if argv[1]=="build":native.write_bytes(b"execution feature")
            with patch.object(product,"ROOT",root),patch.object(product,"source_context",return_value=ctx), \
                 patch.object(product,"native_path",return_value=native), \
                 patch.object(product,"assert_arch"),patch.object(product,"receipt_path",return_value=receipt), \
                 patch.object(product,"read_overlay",return_value=(raw,ctx["overlaySha256"])), \
                 patch.object(product.subprocess,"run",side_effect=cargo) as run, \
                 patch.dict(os.environ,{},clear=True),redirect_stdout(io.StringIO()):
                with patch("sys.argv",["program","--platform","linux-x64"]):
                    with self.assertRaises(ValueError):product.main()
                self.assertFalse(receipt.exists())
                self.assertEqual(run.call_count,0)
                with patch("sys.argv",["program","--platform","linux-x64","--team-execution-acceptance"]):
                    product.main()
                self.assertEqual(run.call_count,3)
                result=json.loads(receipt.read_text())
                self.assertEqual(result["schema"],"pixh-native-team-execution-acceptance-build-v1")
                self.assertEqual(product.verify_product_build("linux-x64",native,ctx["sourceCommit"],
                                 ctx["sourceTree"],product.file_digest(native)),result)
                self.assertFalse(product.reset_context(result))
                self.assertTrue(product.execution_context(result))
                self.assertFalse(result["publicationAuthorized"])

    def test_execution_install_requires_explicit_context_and_system_install(self):
        with patch("sys.argv",["program","--platform","linux-x64","--team-execution-acceptance",
                               "--normal-launch","--system-install"]),patch.dict(os.environ,{},clear=True):
            with self.assertRaisesRegex(ValueError,"candidate-execution-acceptance-mode"):candidate.main()
        with patch("sys.argv",["program","--platform","linux-x64","--team-execution-acceptance",
                               "--normal-launch"]),patch.dict(os.environ,
                {"PIXH_TEAM_EXECUTION_ACCEPTANCE_INTENT":gate.INTENT},clear=True):
            with self.assertRaisesRegex(ValueError,"execution-acceptance-requires-system-install"):candidate.main()

    def test_manual_workflow_has_only_read_permission_and_no_artifact_upload(self):
        src=(Path(__file__).resolve().parents[1]/gate.WORKFLOW_PATH).read_text()
        self.assertIn("workflow_dispatch:",src)
        self.assertIn("contents: read",src)
        self.assertIn("branches: ['"+gate.CANDIDATE_BRANCH+"', '"+gate.LINUX_ATSPI_BRANCH+"', '"+gate.MAC_AX_CANDIDATE_BRANCH+"', '"+gate.WIN_PREFLIGHT_BRANCH+"', '"+gate.WIN_UIA_BRANCH+"', '"+gate.WIN_UIA_DENIAL_BRANCH+"', '"+gate.STARTUP_MATRIX_BRANCH+"']",src)
        self.assertIn("if: github.event_name == 'push'",src)
        for forbidden in ("contents: write","upload-artifact","secrets.","--reset-team-product",
                          "--model-runtime-product","gh release","git push","branches: [main]"):
            self.assertNotIn(forbidden,src)
        self.assertEqual(src.count("--team-execution-acceptance"),3)
        import re
        matrix=re.search(
            r"matrix: \$\{\{ fromJSON\(github.event_name == 'push' && github.ref != '"+
            re.escape(gate.STARTUP_MATRIX_REF)+r"' && \(github.ref == '"+
            re.escape(gate.MAC_AX_CANDIDATE_REF)+r"' && '([^']+)' \|\| \(github.ref == '"+
            re.escape(gate.WIN_PREFLIGHT_REF)+r"' \|\| github.ref == '"+
            re.escape(gate.WIN_UIA_REF)+r"' \|\| github.ref == '"+
            re.escape(gate.WIN_UIA_DENIAL_REF)+r"'\) && '([^']+)' \|\| '([^']+)'\) \|\| '([^']+)'\)",src)
        self.assertIsNotNone(matrix)
        self.assertEqual(json.loads(matrix.group(1))["include"],[
            {"platform":"macos-x64","runner":"macos-26-intel"},
            {"platform":"macos-arm64","runner":"macos-26"}])
        self.assertEqual(json.loads(matrix.group(2))["include"],[{"platform":"windows-x64","runner":"windows-2025"}])
        self.assertEqual(json.loads(matrix.group(3))["include"],[{"platform":"linux-x64","runner":"ubuntu-24.04"}])
        self.assertEqual({r["platform"] for r in json.loads(matrix.group(4))["include"]},set(gate.POLICY))
        self.assertIn('if [[ "$GITHUB_REF" == '+gate.MAC_AX_CANDIDATE_REF+' ]]; then',src)
        self.assertEqual(src.count("export PIXH_MAC_TEAM_AX_PREFLIGHT_INTENT=verify-installed-team-ax-readonly-v1"),1)

    def test_windows_uia_candidate_exact_scope_no_driver(self):
        env,_,checkout,identity,raw,tracked=self.context()
        source=env["GITHUB_SHA"]
        env.update(GITHUB_EVENT_NAME="push",GITHUB_REF=gate.WIN_UIA_REF,
                   GITHUB_WORKFLOW_REF=gate.REPO+"/"+gate.WORKFLOW_PATH+"@"+gate.WIN_UIA_REF,
                   PIXH_TARGET_PLATFORM="windows-x64",RUNNER_OS="Windows")
        event={"ref":gate.WIN_UIA_REF,"after":source,"deleted":False,"forced":False,"created":True,
               "repository":{"id":gate.REPO_ID,"full_name":gate.REPO},
               "sender":{"id":gate.OWNER_ID,"login":gate.OWNER},"head_commit":{"id":source}}
        ctx=gate.admit(env,event,checkout,identity,raw,tracked)
        self.assertEqual(ctx["entrypoint"],gate.WIN_UIA_ENTRYPOINT)
        self.assertFalse(ctx["linuxLoopbackRequested"])
        gate._check_context(ctx)
        for key,value in (("target","linux-x64"),("linuxLoopbackRequested",True)):
            with self.subTest(key=key),self.assertRaises(ValueError):gate._check_context({**ctx,key:value})
        for key,value in (("GITHUB_REF",gate.WIN_UIA_REF+"-other"),("GITHUB_ACTOR","other"),
                          ("PIXH_TARGET_PLATFORM","macos-x64"),("GITHUB_RUN_ATTEMPT","2")):
            with self.subTest(key=key),self.assertRaises(ValueError):
                gate.admit({**env,key:value},event,checkout,identity,raw,tracked)
        workflow=(Path(__file__).resolve().parents[1]/gate.WORKFLOW_PATH).read_text()
        provision=workflow.split("- name: Provision exact Microsoft",1)[1].split("- name:",1)[0]
        self.assertIn(gate.WIN_PREFLIGHT_REF,provision)
        self.assertNotIn(gate.WIN_UIA_REF,provision)

    def test_windows_uia_denial_candidate_exact_scope(self):
        env,_,checkout,identity,raw,tracked=self.context()
        source=env["GITHUB_SHA"]
        env.update(GITHUB_EVENT_NAME="push",GITHUB_REF=gate.WIN_UIA_DENIAL_REF,
                   GITHUB_WORKFLOW_REF=gate.REPO+"/"+gate.WORKFLOW_PATH+"@"+gate.WIN_UIA_DENIAL_REF,
                   PIXH_TARGET_PLATFORM="windows-x64",RUNNER_OS="Windows")
        event={"ref":gate.WIN_UIA_DENIAL_REF,"after":source,"deleted":False,"forced":False,"created":True,
               "repository":{"id":gate.REPO_ID,"full_name":gate.REPO},
               "sender":{"id":gate.OWNER_ID,"login":gate.OWNER},"head_commit":{"id":source}}
        ctx=gate.admit(env,event,checkout,identity,raw,tracked)
        self.assertEqual(ctx["entrypoint"],gate.WIN_UIA_DENIAL_ENTRYPOINT)
        self.assertFalse(ctx["linuxLoopbackRequested"])
        gate._check_context(ctx)
        for key,value in (("target","linux-x64"),("linuxLoopbackRequested",True)):
            with self.subTest(key=key),self.assertRaises(ValueError):gate._check_context({**ctx,key:value})
        workflow=(Path(__file__).resolve().parents[1]/gate.WORKFLOW_PATH).read_text()
        provision=workflow.split("- name: Provision exact Microsoft",1)[1].split("- name:",1)[0]
        self.assertNotIn(gate.WIN_UIA_DENIAL_REF,provision)

    def test_windows_candidate_exact_scope(self):
        env,_,checkout,identity,raw,tracked=self.context()
        source=env["GITHUB_SHA"]
        env.update(GITHUB_EVENT_NAME="push",GITHUB_REF=gate.WIN_PREFLIGHT_REF,
                   GITHUB_WORKFLOW_REF=gate.REPO+"/"+gate.WORKFLOW_PATH+"@"+gate.WIN_PREFLIGHT_REF,
                   PIXH_TARGET_PLATFORM="windows-x64",RUNNER_OS="Windows")
        event={"ref":gate.WIN_PREFLIGHT_REF,"after":source,"deleted":False,"forced":False,"created":True,
               "repository":{"id":gate.REPO_ID,"full_name":gate.REPO},
               "sender":{"id":gate.OWNER_ID,"login":gate.OWNER},"head_commit":{"id":source}}
        ctx=gate.admit(env,event,checkout,identity,raw,tracked)
        self.assertEqual(ctx["entrypoint"],gate.WIN_PREFLIGHT_ENTRYPOINT)
        self.assertFalse(ctx["linuxLoopbackRequested"])
        self.assertFalse(ctx["publicationAuthorized"])
        gate._check_context(ctx)
        for key,value in (("target","linux-x64"),("linuxLoopbackRequested",True)):
            with self.subTest(key=key),self.assertRaises(ValueError):gate._check_context({**ctx,key:value})
        for key,value in (("GITHUB_REF",gate.WIN_PREFLIGHT_REF+"-other"),("GITHUB_ACTOR","other"),
                          ("PIXH_TARGET_PLATFORM","macos-x64"),("GITHUB_RUN_ATTEMPT","2")):
            with self.subTest(key=key),self.assertRaises(ValueError):
                gate.admit({**env,key:value},event,checkout,identity,raw,tracked)
        for key,value in (("forced",True),("deleted",True),("after","f"*40),("inputs",{})):
            with self.subTest(key=key),self.assertRaises(ValueError):
                gate.admit(env,{**event,key:value},checkout,identity,raw,tracked)

    def test_startup_snapshot_exclusive_same_byte_copy(self):
        with tempfile.TemporaryDirectory() as td:
            work=Path(td).resolve();payload=work/"pixh";payload.write_bytes(b"synthetic native bytes")
            expected=gate.digest(payload,gate.MAX_BINARY)
            snapshot=gate.snapshot_native_for_startup(work,payload,expected)
            self.assertEqual(gate.digest(snapshot,gate.MAX_BINARY),expected)
            self.assertFalse(os.path.samestat(payload.stat(),snapshot.stat()))
            with self.assertRaises(FileExistsError):gate.snapshot_native_for_startup(work,payload,expected)
            self.assertEqual(snapshot.read_bytes(),b"synthetic native bytes")
            payload.write_bytes(b"changed")
            with self.assertRaises(ValueError):gate.snapshot_native_for_startup(work,payload,expected)

    def test_startup_snapshot_rejects_hardlinked_payload(self):
        with tempfile.TemporaryDirectory() as td:
            work=Path(td).resolve();payload=work/"pixh";payload.write_bytes(b"synthetic")
            expected=gate.digest(payload,gate.MAX_BINARY)
            alias=work/"alias";os.link(payload,alias)
            from sign_verified_candidate import SigningError
            with self.assertRaises(SigningError):gate.snapshot_native_for_startup(work,alias,expected)
            self.assertFalse((work/"team-execution-native-snapshot").exists())

    def test_startup_snapshot_rejects_symlink_and_outside_source(self):
        with tempfile.TemporaryDirectory() as td:
            temp=Path(td).resolve();work=temp/"work";work.mkdir()
            outside=temp/"outside";outside.write_bytes(b"synthetic")
            expected=gate.digest(outside,gate.MAX_BINARY)
            with self.assertRaises(ValueError):gate.snapshot_native_for_startup(work,outside,expected)
            alias=work/"alias"
            try:alias.symlink_to(outside)
            except OSError:self.skipTest("symlink unavailable on host")
            from sign_verified_candidate import SigningError
            with self.assertRaises(SigningError):gate.snapshot_native_for_startup(work,alias,expected)
            self.assertFalse((work/"team-execution-native-snapshot").exists())

    def test_actual_local_bytes_install_receipt_cannot_claim_execution(self):
        ctx=gate.admit(*self.context())
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve();native=root/"pixh";native.write_bytes(b"synthetic native")
            installer=root/"Pixh-1.0.3-linux-x64.deb";installer.write_bytes(b"synthetic installer")
            build=gate.build_record(ctx,"c"*64,native)
            size,checksum=gate.digest(installer,gate.MAX_ASSET)
            record={"schemaVersion":1,"version":"1.0.3","tag":"v1.0.3","sourceCommit":ctx["sourceCommit"],
                    "target":ctx["target"],"asset":installer.name,"bytes":size,"sha256":checksum}
            flags={flag:True for flag in gate.NORMAL_FLAGS}
            extracted={"candidate":record,"status":"verified-unsigned-candidate-byte-inspection",
                "actualSystemInstallation":False,"systemInstallationPerformed":False,"signatureStatus":"not-verified",
                "scope":"private-extracted-normal-executable","sourceTree":ctx["sourceTree"],
                "runId":ctx["runId"],"runAttempt":ctx["runAttempt"],**flags,
                "nativeSha256":build["nativeSha256"],"nativeProductBuild":build,"publication":"disabled",
                "noticeResources":{"inventorySha256":"d"*64}}
            installed={"status":"disposable-runner-system-install-and-remove-verified",
                "systemInstallationPerformed":True,"publication":"disabled","signatureStatus":"not-verified","assetSha256":checksum,
                "sourceCommit":ctx["sourceCommit"],"target":ctx["target"],"noticeInventorySha256":"d"*64,
                "normalLaunch":{"scope":"system-installed-normal-executable",**flags,"nativeProductBuild":build,
                  "nativeBytes":build["nativeBytes"],"nativeSha256":build["nativeSha256"]}}
            receipt=gate.verify_installed_startup(ctx,build,extracted,installed,installer,native)
            self.assertTrue(receipt["installedStartupVerified"])
            self.assertFalse(receipt["teamExecution"])
            self.assertFalse(receipt["nativeConsentVerified"])
            self.assertFalse(receipt["controlledExecutionVerified"])
            with self.assertRaisesRegex(ValueError,"real-native-worker-proof-unavailable"):
                gate.require_full_acceptance(receipt)
            for key,bad in (("nativeSha256","f"*64),("profileReopenVerified",False),
                            ("productStartupNoProviderMetadata",False)):
                changed=deepcopy(installed);changed["normalLaunch"][key]=bad
                with self.subTest(key=key),self.assertRaises(ValueError):
                    gate.verify_installed_startup(ctx,build,extracted,changed,installer,native)
            changed=deepcopy(build);changed["features"]="native-team-product,tauri/custom-protocol"
            with self.assertRaises(ValueError):
                gate.verify_installed_startup(ctx,changed,extracted,installed,installer,native)
            installer.write_bytes(b"changed installer")
            with self.assertRaises(ValueError):
                gate.verify_installed_startup(ctx,build,extracted,installed,installer,native)


if __name__=="__main__":unittest.main()
