"""Protected signer source contracts, synthetic subprocess/proofs only."""
import base64
import copy
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from contextlib import redirect_stdout
import io

import reset_protected_signer as gate
import reset_candidate_policy as policy
import reset_candidate_collect as collector
import reset_signing_proof as proof
from encrypted_handoff import pack_exact,unpack_exact
import test_reset_product_wiring as build_fixture
import test_reset_signing_proof as proof_fixture

ROOT=Path(__file__).resolve().parent.parent


def env_fixture(signer_source="c"*40):
    return {"GITHUB_ACTIONS":"true","CI":"true","RUNNER_ENVIRONMENT":"github-hosted",
       "RUNNER_OS":"Linux","RUNNER_ARCH":"X64","GITHUB_REPOSITORY":policy.REPO,
       "GITHUB_REPOSITORY_ID":str(policy.REPO_ID),"GITHUB_EVENT_NAME":"workflow_dispatch",
       "GITHUB_REF":"refs/heads/main","GITHUB_WORKFLOW":gate.WORKFLOW,
       "GITHUB_WORKFLOW_REF":policy.REPO+"/"+gate.WORKFLOW_PATH+"@refs/heads/main",
       "GITHUB_JOB":"sign","GITHUB_RUN_ATTEMPT":"1","GITHUB_RUN_ID":"999",
       "GITHUB_ACTOR":"ojbkxc","GITHUB_ACTOR_ID":"48278853","GITHUB_TRIGGERING_ACTOR":"ojbkxc",
       "PIXH_RESET_SIGNING_INTENT":policy.INTENT,"PIXH_SIGNING_READY":"true",
       "PIXH_RESET_SIGN_AFTER_APPROVAL":"true","PIXH_RESET_SIGNING_ENVIRONMENT":"pixh-production-signing",
       "PIXH_RESET_SIGNER_COMMIT":signer_source,"GITHUB_SHA":signer_source,"GITHUB_WORKFLOW_SHA":signer_source,
       "PIXH_RESET_COLLECT_PLAN_SHA256":"d"*64,"PIXH_RESET_SELECTION_SHA256":"e"*64,
       "PIXH_PUBLISH_RECIPIENT_SHA256":"f"*64,"PIXH_UPDATER_KEY_FINGERPRINT":"a"*64}


class Tests(unittest.TestCase):
    def test_exact_protected_scope_and_separate_credential_modes(self):
        env=env_fixture();gate.scoped_env(env,"setup")
        for k,v in (("GITHUB_TRIGGERING_ACTOR","foreign"),("GITHUB_RUN_ATTEMPT","2"),
                    ("GITHUB_JOB","publish"),("GITHUB_WORKFLOW_SHA","d"*40),
                    ("PIXH_RESET_SIGN_AFTER_APPROVAL","false"),("PIXH_RESET_SIGNING_ENVIRONMENT","pixh-production-publishing"),
                    ("PIXH_PUBLICATION_WRITE_TOKEN","synthetic")):
            with self.subTest(k=k),self.assertRaises(ValueError):gate.scoped_env(dict(env,**{k:v}),"setup")
        for mode,key in (("sign",gate.KEY),("decrypt",gate.IDENTITY_ENV),("collect","PIXH_RESET_COLLECT_READ_TOKEN")):
            scoped=dict(env,**{key:"synthetic"})
            gate.scoped_env(scoped,mode)
            with self.assertRaises(ValueError):gate.scoped_env(scoped,"setup")

    def test_private_key_and_identity_removed_before_any_scope(self):
        env=env_fixture();env[gate.KEY]="synthetic";env[gate.PASSWORD]="synthetic pass"
        captured=[]
        def owned(actual,target,secret):
            self.assertNotIn(gate.KEY,actual);self.assertNotIn(gate.PASSWORD,actual)
            captured.append(secret)
            self.assertEqual(secret,{gate.KEY:"synthetic",gate.PASSWORD:"synthetic pass"})
        with patch.dict(os.environ,env,clear=True),patch.object(gate,"_sign_one_owned",side_effect=owned):
            gate.sign_one(os.environ,"linux-x64")
            self.assertEqual(captured,[{}])
        fake="AGE-SECRET-KEY-PQ-1"+"A"*30
        def refusal(actual,mode):
            self.assertNotIn(gate.IDENTITY_ENV,actual)
            raise ValueError("safe synthetic refusal")
        with patch.dict(os.environ,{**env_fixture(),gate.IDENTITY_ENV:fake},clear=True), \
             patch.object(gate,"scope",side_effect=refusal):
            with self.assertRaises(ValueError):gate.decrypt(os.environ,"linux-x64")

    def test_actual_git_candidate_ancestor_and_workflow_blob(self):
        f=build_fixture.ResetWiringTests();f.setUp();self.addCleanup(f.doCleanups)
        root=f.root;git=build_fixture.git
        path=root/gate.WORKFLOW_PATH;path.parent.mkdir(parents=True)
        path.write_bytes((ROOT/gate.WORKFLOW_PATH).read_bytes())
        attr=root/".gitattributes"
        attr.write_text(attr.read_text()+"/"+gate.WORKFLOW_PATH+" -text\n",encoding="utf-8")
        git(root,"add","--",gate.WORKFLOW_PATH,".gitattributes")
        git(root,"-c","user.name=Fixture","-c","user.email=fixture@example.test",
            "-c","commit.gpgsign=false","commit","-m","candidate workflow")
        source=git(root,"rev-parse","HEAD").decode().strip()
        tree=git(root,"rev-parse","HEAD^{tree}").decode().strip()
        (root/"new-note").write_text("later reviewed changes")
        git(root,"add","--","new-note")
        git(root,"-c","user.name=Fixture","-c","user.email=fixture@example.test",
            "-c","commit.gpgsign=false","commit","-m","later signer")
        signer=git(root,"rev-parse","HEAD").decode().strip()
        git(root,"checkout","--detach",source)
        plan={"schema":collector.PLAN_SCHEMA,"intent":policy.INTENT,"version":"1.0.1","runId":"123",
              "sourceCommit":source,"sourceTree":tree,"overlaySha256":policy.sha(f.raw),
              "baselineSha256":policy.sha(policy.canonical(policy.pinned_baseline())),
              "recipientSha256":"1"*64,"targets":{t:{"attempt":1,"jobId":100+i,"artifactId":200+i}
                                      for i,t in enumerate(gate.RUNNERS)}}
        raw=policy.canonical(plan)
        env=env_fixture(signer);env["RUNNER_TEMP"]=str(root)
        env["PIXH_RESET_COLLECT_PLAN_SHA256"]=policy.sha(raw)
        plan_path=root/"pixh-reset-collect-plan.json";plan_path.write_bytes(raw)
        event=root/"sign-event.json";event.write_bytes(policy.canonical({"inputs":{
           "intent":policy.INTENT,"plan_b64":base64.b64encode(raw).decode(),"plan_sha256":policy.sha(raw),
           "selection_sha256":env["PIXH_RESET_SELECTION_SHA256"],"signer_commit":signer,
           "publish_recipient_sha256":env["PIXH_PUBLISH_RECIPIENT_SHA256"],
           "updater_key_fingerprint":env["PIXH_UPDATER_KEY_FINGERPRINT"],"approve_sign":"true"}}))
        env["GITHUB_EVENT_PATH"]=str(event)
        self.assertEqual(gate.scope(env,"setup",root=root)[1],plan)
        # Different workflow blob at the later reviewed commit is not allowed.
        git(root,"checkout","--detach",signer);path.write_text("foreign workflow")
        git(root,"add","--",gate.WORKFLOW_PATH)
        git(root,"-c","user.name=Fixture","-c","user.email=fixture@example.test",
            "-c","commit.gpgsign=false","commit","-m","changed workflow")
        bad=git(root,"rev-parse","HEAD").decode().strip();git(root,"checkout","--detach",source)
        env.update(PIXH_RESET_SIGNER_COMMIT=bad,GITHUB_SHA=bad,GITHUB_WORKFLOW_SHA=bad)
        obj=json.loads(event.read_bytes());obj["inputs"]["signer_commit"]=bad;event.write_bytes(policy.canonical(obj))
        with self.assertRaisesRegex(ValueError,"workflow-blob"):gate.scope(env,"setup",root=root)

    def test_explicit_22_member_archive_and_historical_limit(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve();files={}
            for i in range(22):
                path=root/f"f{i}";path.write_bytes(b"synthetic");files[path.name]=path
            archive=root/"payload.zip"
            with self.assertRaises(ValueError):pack_exact(files,archive,1024*1024)
            pack_exact(files,archive,1024*1024,max_members=22)
            out=root/"out";out.mkdir()
            with self.assertRaises(ValueError):unpack_exact(archive,set(files),out,1024*1024)
            unpack_exact(archive,set(files),out,1024*1024,max_members=22)
            self.assertEqual(len(list(out.iterdir())),22)

    def test_synthetic_signer_callback_all_stages_and_sorted_prefix(self):
        # This checks synthetic downstream callbacks, not installed acceptance.
        self.enterContext(patch("team_execution_acceptance.require_full_acceptance"))
        f=proof_fixture.Tests();f.setUp();self.addCleanup(f.doCleanups)
        p={"temp":f.root,"intake":f.intake,"tools":f.root/"tools"}
        selected=f.selected;plan={"sourceCommit":selected["sourceCommit"]}
        proof_raw=policy.canonical(proof.verify_unsigned_intake(**f.kw))
        (f.root/"pixh-reset-unsigned-proof.json").write_bytes(proof_raw)
        env={**env_fixture(),"PIXH_UPDATER_KEY_FINGERPRINT":proof_fixture.KEY}
        seen=[];proofs={}
        def fake_verify(**kw):
            self.assertNotIn(gate.KEY,os.environ)
            return copy.deepcopy(proofs[kw["expected_basename"]])
        def fake_sign(**kw):
            self.assertNotIn(gate.KEY,os.environ);self.assertNotIn(gate.PASSWORD,os.environ)
            self.assertEqual(kw["signer_secrets"],{gate.KEY:"synthetic",gate.PASSWORD:"synthetic pass"})
            ctx,name,expected,stage_sha=kw["stage_validator"](kw["receipt_path"],kw["platform"],kw["expected_source"],kw["version"])
            self.assertEqual(ctx["intent"],policy.INTENT)
            sig=b"synthetic:"+name.encode();kw["asset"].with_name(name+".sig").write_bytes(sig)
            verified={"schema":"pixh-tauri-detached-signature-v1","asset":name,"version":"1.0.1",
                    "assetSha256":expected[1],"signatureSha256":policy.sha(sig),
                    "publicKeyFingerprint":proof_fixture.KEY,"verifierVersion":"0.12","verifierSha256":gate.MINISIGN_EXE,
                    "trustedComment":"timestamp:123\tfile:"+name+"\tversion:1.0.1",
                    "detachedSignatureVerified":True,"osCodeSigningVerified":False,
                    "automaticUpdaterVerified":False,"publicationAuthorized":False}
            proofs[name]=verified
            seen.append(kw["platform"])
            return {"signatureBytes":len(sig),"signatureSha256":policy.sha(sig),"verification":verified}
        with patch.object(gate,"ROOT",f.root),patch.object(gate,"scope",return_value=(p,plan)), \
             patch.object(gate,"authority",return_value=f.kw),patch.object(gate,"_sign_validated_candidate",side_effect=fake_sign), \
             patch.object(gate,"verify_detached_signature",side_effect=fake_verify),redirect_stdout(io.StringIO()):
            for target in ("linux-x64","macos-arm64"):
                with patch.dict(os.environ,{**env,gate.KEY:"synthetic",gate.PASSWORD:"synthetic pass"},clear=True):
                    gate.sign_one(os.environ,target)
                    self.assertFalse(gate.KEY in os.environ)
            self.assertEqual(seen,["linux-x64","macos-arm64"])
            # Replaying already signed target is rejected before fake signature.
            with patch.dict(os.environ,{**env,gate.KEY:"synthetic",gate.PASSWORD:"synthetic pass"},clear=True):
                with self.assertRaises(ValueError):gate.sign_one(os.environ,"linux-x64")
            self.assertEqual(seen,["linux-x64","macos-arm64"])

    def test_workflow_exact_protected_no_release_write(self):
        text=(ROOT/gate.WORKFLOW_PATH).read_text()
        self.assertIn("workflow_dispatch:",text)
        self.assertNotIn("  push:",text)
        self.assertIn("contents: read\n  actions: read",text)
        self.assertIn("environment: pixh-production-signing",text)
        self.assertNotIn("contents: write",text)
        self.assertNotIn("gh release",text)
        self.assertEqual(text.count("uses: actions/upload-artifact@"),1)
        self.assertIn("path: ${{ runner.temp }}/pixh-reset-signed-ciphertext/pixh-reset-v1.0.1-signed.age",text)
        self.assertEqual(text.count("secrets.TAURI_SIGNING_PRIVATE_KEY }}"),1)
        self.assertEqual(text.count("secrets.PIXH_HANDOFF_AGE_IDENTITY"),1)


if __name__=="__main__":unittest.main()
