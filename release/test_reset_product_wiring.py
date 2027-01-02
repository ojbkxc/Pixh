"""Offline reset team-product build/export fixtures; no actual GUI or signing."""
from contextlib import redirect_stdout
import copy
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import private_product_build as product
import private_candidate as candidate
import export_unsigned_release as exporter
import sign_verified_candidate as signer
import reset_candidate_policy as reset
from product_build_policy import resolve_product_policy
from test_export_unsigned_release import product_receipts

POLICY=resolve_product_policy("1.0.1",reset.INTENT)
ROOT=Path(__file__).resolve().parent.parent


def git(root,*args):
    return subprocess.run(["git","-c","core.autocrlf=true",*args],cwd=root,
        check=True,stdout=subprocess.PIPE,stderr=subprocess.PIPE).stdout


class ResetWiringTests(unittest.TestCase):
    def setUp(self):
        self.temp=tempfile.TemporaryDirectory();self.addCleanup(self.temp.cleanup)
        self.root=Path(self.temp.name).resolve()
        self.identity=copy.deepcopy(exporter.load_identity())
        self.identity["version"]="1.0.1"
        path=self.root/"release/identity.json";path.parent.mkdir()
        path.write_text(json.dumps(self.identity),encoding="utf-8")
        self.overlay=self.root/POLICY.overlay;self.overlay.parent.mkdir(parents=True)
        # Exact real integrated source asset list, not just synthetic policy.
        self.raw=(ROOT/POLICY.overlay).read_bytes()
        self.overlay.write_bytes(self.raw)
        (self.root/".gitattributes").write_text((ROOT/".gitattributes").read_text(),encoding="utf-8")
        git(self.root,"init");git(self.root,"add","--",".gitattributes","release/identity.json",POLICY.overlay)
        git(self.root,"-c","user.name=Fixture","-c","user.email=fixture@example.test",
            "-c","commit.gpgsign=false","commit","-m","reset product fixture")
        self.source=git(self.root,"rev-parse","HEAD").decode().strip()
        self.tree=git(self.root,"rev-parse","HEAD^{tree}").decode().strip()
        baseline=reset.sha(reset.canonical(reset.pinned_baseline()))
        self.env={"CI":"true","GITHUB_ACTIONS":"true","RUNNER_ENVIRONMENT":"github-hosted",
          "GITHUB_REPOSITORY":reset.REPO,"GITHUB_REPOSITORY_ID":str(reset.REPO_ID),
          "GITHUB_EVENT_NAME":"workflow_dispatch","GITHUB_REF":"refs/heads/main",
          "GITHUB_JOB":"build","GITHUB_WORKFLOW":reset.WORKFLOW,
          "GITHUB_WORKFLOW_REF":reset.REPO+"/"+reset.WORKFLOW_PATH+"@refs/heads/main",
          "GITHUB_WORKFLOW_SHA":self.source,"GITHUB_SHA":self.source,
          "GITHUB_RUN_ID":"123","GITHUB_RUN_ATTEMPT":"2","GITHUB_ACTOR":"ojbkxc",
          "GITHUB_ACTOR_ID":"48278853","GITHUB_TRIGGERING_ACTOR":"ojbkxc",
          "PIXH_EXPECTED_SOURCE":self.source,"PIXH_EXPECTED_TREE":self.tree,
          "PIXH_RESET_INTENT":reset.INTENT,"PIXH_RESET_BASELINE_SHA256":baseline,
          "PIXH_HANDOFF_RECIPIENT_SHA256":"1"*64,"PIXH_TARGET_PLATFORM":"linux-x64",
          "RUNNER_OS":"Linux","RUNNER_ARCH":"X64","RUNNER_TEMP":str(self.root)}
        self.event=self.root/"event.json"
        self.event.write_bytes(reset.canonical({"inputs":{"intent":reset.INTENT,
            "source_commit":self.source,"source_tree":self.tree,"tag":"v1.0.1","targets":"all",
            "baseline_sha256":baseline,"handoff_recipient_sha256":"1"*64}}))
        self.env["GITHUB_EVENT_PATH"]=str(self.event)

    def command(self,*args,cwd=None):
        if args==("rustc","-vV"):
            return b"host: x86_64-unknown-linux-gnu\n"
        return git(cwd or self.root,*args[1:])

    def contexts(self):
        ctx=product.source_context("linux-x64")
        out=exporter.trusted_product_context(self.root)
        self.assertEqual({**ctx,"overlaySha256":reset.sha(self.raw)},out)
        return ctx,out

    def test_actual_git_overlay_and_distinct_mode_context(self):
        self.assertEqual(git(self.root,"show","HEAD:"+POLICY.overlay),self.raw)
        self.assertIn(b"../markdown.mjs",self.raw)
        with patch.object(product,"ROOT",self.root),patch.object(product,"command",side_effect=self.command), \
             patch.object(exporter,"command",side_effect=self.command),patch.dict(os.environ,self.env,clear=True):
            ctx,out=self.contexts()
            self.assertEqual(ctx["intent"],reset.INTENT)
            self.assertEqual(ctx["runAttempt"],"2")
            self.assertEqual(product.receipt_path(ctx).name,POLICY.receipt)
            self.assertEqual(product.read_overlay(ctx),(self.raw.decode(),reset.sha(self.raw)))
            self.assertEqual(out["target"],"linux-x64")
            self.overlay.write_bytes(self.raw.replace(b"\n",b"\r\n"))
            with self.assertRaises(ValueError):product.read_overlay(ctx)

    def test_real_git_guard_rejects_cross_mode_wrong_event_and_secret(self):
        for key,value in (("PIXH_RESET_INTENT","encrypt-replacement-v1.0.1"),
                          ("GITHUB_JOB","sign"),("GITHUB_WORKFLOW_SHA","f"*40),
                          ("PIXH_PUBLICATION_WRITE_TOKEN","synthetic")):
            with self.subTest(key=key),patch.object(product,"ROOT",self.root), \
                 patch.object(product,"command",side_effect=self.command), \
                 patch.object(exporter,"command",side_effect=self.command), \
                 patch.dict(os.environ,{**self.env,key:value},clear=True):
                with self.assertRaises(ValueError):product.source_context("linux-x64")
                with self.assertRaises(ValueError):exporter.trusted_product_context(self.root)
        event=json.loads(self.event.read_bytes());event["inputs"]["targets"]="linux-x64"
        self.event.write_text(json.dumps(event),encoding="utf-8")
        with patch.object(product,"ROOT",self.root),patch.object(product,"command",side_effect=self.command), \
             patch.object(exporter,"command",side_effect=self.command),patch.dict(os.environ,self.env,clear=True):
            with self.assertRaises(ValueError):product.source_context("linux-x64")
            with self.assertRaises(ValueError):exporter.trusted_product_context(self.root)

    def test_mocked_cargo_build_emits_distinct_real_receipt_and_refuses_legacy_flag(self):
        native=self.root/"pixh";native.write_bytes(b"baseline")
        baseline=product.file_digest(native)[1]
        def cargo(argv,**kwargs):
            self.assertEqual(kwargs["env"]["TAURI_CONFIG"],self.raw.decode())
            self.assertIn(POLICY.features,argv)
            self.assertNotIn(product.FEATURES,argv)
            if argv[1]=="build":native.write_bytes(b"team-product")
        with patch.object(product,"ROOT",self.root),patch.object(product,"command",side_effect=self.command), \
             patch.object(product,"native_path",return_value=native),patch.object(product,"assert_arch"), \
             patch.object(product.subprocess,"run",side_effect=cargo) as run, \
             patch.dict(os.environ,self.env,clear=True),redirect_stdout(io.StringIO()):
            # Avoid intercepting real git via the mocked subprocess.run.
            # The actual git checkout/admission was exercised above; here
            # pin the already independently constructed context/overlay.
            admitted={"sourceCommit":self.source,"sourceTree":self.tree,"runId":"123","runAttempt":"2",
                      "target":"linux-x64","intent":reset.INTENT,"version":"1.0.1",
                      "baselineSha256":self.env["PIXH_RESET_BASELINE_SHA256"],"recipientSha256":"1"*64}
            with patch.object(product,"source_context",return_value=admitted), \
                 patch.object(product,"read_overlay",return_value=(self.raw.decode(),reset.sha(self.raw))):
                with patch("sys.argv",["private_product_build.py","--platform","linux-x64"]):
                    with self.assertRaisesRegex(ValueError,"reset-mode"):product.main()
                self.assertEqual(run.call_count,0)
                with patch("sys.argv",["private_product_build.py","--platform","linux-x64","--reset-team-product"]):
                    product.main()
                self.assertEqual(run.call_count,3)
                receipt=json.loads((self.root/POLICY.receipt).read_text())
                self.assertEqual(receipt["schemaVersion"],2)
                self.assertEqual(receipt["baselineNativeSha256"],baseline)
                self.assertEqual(receipt["intent"],reset.INTENT)
                self.assertEqual(receipt["features"],POLICY.features)
                self.assertFalse((self.root/product.RECEIPT).exists())
                self.assertEqual(product.verify_product_build("linux-x64",native,self.source,self.tree,
                                                              product.file_digest(native)),receipt)

    def make_receipts(self,target,context,payload=b"fixture"):
        c,system=product_receipts(target,payload)
        c["candidate"].update(version="1.0.1",tag="v1.0.1",sourceCommit=self.source,
            asset=exporter.canonical_asset_name(self.identity,target))
        c.update(sourceTree=self.tree,runId=context["runId"],runAttempt=context["runAttempt"])
        job={k:v for k,v in context.items() if k!="overlaySha256"}
        native=product.build_record(job,context["overlaySha256"],"d"*64,(123,"e"*64))
        c["nativeProductBuild"]=copy.deepcopy(native)
        system["sourceCommit"]=self.source
        system["normalLaunch"]["nativeProductBuild"]=copy.deepcopy(native)
        return c,system

    def test_reset_staged_pair_distinct_and_legacy_signer_refuses(self):
        # Downstream structural assertions only; no real acceptance evidence.
        with patch('team_execution_acceptance.require_full_acceptance'):
            self.check_reset_staged_pair_distinct_and_legacy_signer_refuses()

    def check_reset_staged_pair_distinct_and_legacy_signer_refuses(self):
        with patch.object(product,"ROOT",self.root),patch.object(product,"command",side_effect=self.command), \
             patch.object(exporter,"command",side_effect=self.command),patch.dict(os.environ,self.env,clear=True):
            _,ctx=self.contexts()
            c,system=self.make_receipts("linux-x64",ctx)
            self.assertEqual(exporter.validate_product_installed(self.identity,c,system,"linux-x64",ctx)[0],
                             "Pixh-1.0.1-linux-x64.deb")
            for field,value in (("intent","encrypt-replacement-v1.0.1"),("version","1.0.2"),
                                ("features",product.FEATURES),("baselineSha256","0"*64),
                                ("recipientSha256","0"*64),("schemaVersion",1)):
                bad=copy.deepcopy(c);bad["nativeProductBuild"][field]=value
                with self.subTest(field=field),self.assertRaises(ValueError):
                    exporter.validate_product_installed(self.identity,bad,system,"linux-x64",ctx)
            old={k:ctx[k] for k in ("sourceCommit","sourceTree","runId","runAttempt","overlaySha256")}
            with self.assertRaises(ValueError):
                exporter.validate_product_installed(self.identity,c,system,"linux-x64",old)
            bundle=self.root/"target/release/bundle/deb";bundle.mkdir(parents=True)
            (bundle/"pixh_1.0.1_amd64.deb").write_bytes(b"fixture")
            log=self.root/"candidate-receipt.json";log.write_text(json.dumps(c)+"\n"+json.dumps(system)+"\n")
            result=exporter.stage_asset("linux-x64",log,self.root/"assets",self.root/"receipts",
                          target_dir=self.root/"target",root=self.root,product_context=ctx)
            self.assertEqual(result["asset"],"Pixh-1.0.1-linux-x64.deb")
            staged=self.root/"receipts/linux-x64.receipt.json"
            self.assertEqual(json.loads(staged.read_text())["scope"],exporter.RESET_PRODUCT_RECEIPT_SCOPE)
            with patch.object(exporter,"trusted_product_context",return_value=ctx), \
                 patch.object(exporter,"load_identity",return_value=self.identity):
                with self.assertRaisesRegex(ValueError,"strict product/system receipt"):
                    signer.validate_stage(staged,"linux-x64",self.source,version="1.0.1")
            with self.assertRaisesRegex(ValueError,"reset-finalize-forbidden"):
                exporter.finalize_release("v1.0.1",self.source,self.root/"assets",self.root/"receipts",
                                          self.root/"out",root=self.root,product_context=ctx)
            self.assertFalse((self.root/"out").exists())

    def test_startup_only_reset_cannot_stage(self):
        with patch.object(product,'ROOT',self.root),patch.object(product,'command',side_effect=self.command), \
             patch.object(exporter,'command',side_effect=self.command),patch.dict(os.environ,self.env,clear=True):
            _,ctx=self.contexts()
            c,system=self.make_receipts('linux-x64',ctx)
            bundle=self.root/'target/release/bundle/deb';bundle.mkdir(parents=True)
            (bundle/'pixh_1.0.1_amd64.deb').write_bytes(b'fixture')
            log=self.root/'candidate-receipt.json';log.write_text(json.dumps(c)+'\n'+json.dumps(system)+'\n')
            for forged in (False,True):
                if forged:
                    # Even a synthetic startup-like record cannot unlock the gate.
                    system['normalLaunch'].update(schema='pixh-team-execution-installed-startup-v1',
                        installedStartupVerified=True,installedProfileReopenVerified=True,
                        nativeConsentVerified=True,controlledExecutionVerified=True,publicationAuthorized=False)
                    log.write_text(json.dumps(c)+'\n'+json.dumps(system)+'\n')
                with self.assertRaisesRegex(ValueError,'team-execution-acceptance-'):
                    exporter.stage_asset('linux-x64',log,self.root/'assets',self.root/'receipts',
                        target_dir=self.root/'target',root=self.root,product_context=ctx)
                self.assertFalse((self.root/'assets').exists())
                self.assertFalse((self.root/'receipts').exists())

    def test_candidate_and_export_cli_must_choose_reset_explicitly(self):
        with patch.dict(os.environ,self.env,clear=True):
            with patch("sys.argv",["private_candidate.py","--platform","linux-x64",
                                    "--model-runtime-product","--normal-launch"]):
                with self.assertRaisesRegex(ValueError,"reset-product-mode"):candidate.main()
            with self.assertRaisesRegex(ValueError,"reset-stage-mode"):
                exporter.main(["stage-asset","--platform","linux-x64","--receipt","x",
                     "--out-dir","x","--receipt-out","x","--require-product-installed"])
        with patch.dict(os.environ,{},clear=True):
            with patch("sys.argv",["private_candidate.py","--platform","linux-x64",
                                    "--reset-team-product","--normal-launch","--system-install"]):
                with self.assertRaisesRegex(ValueError,"reset-product-mode"):candidate.main()


if __name__=="__main__":
    unittest.main()
