"""Version-pair separation and hosted new release wiring; synthetic, no secrets/network."""
import base64
import hashlib
import unittest
from unittest.mock import patch

import actions_ciphertext_intake as actions
import hosted_encrypted_target as target
import hosted_protected_signer as signer
import release_mode as modes
import verify_detached_signature as verifier
from test_actions_ciphertext_intake import FakeApi, CTX, PINS, RECIPIENT
from test_hosted_encrypted_target import env as target_env, envelope as target_envelope
from test_hosted_protected_signer import BASE as SIGNER_ENV


class NewReleaseHandoffTests(unittest.TestCase):
    def test_only_explicit_reviewed_versions_and_intents(self):
        self.assertEqual(modes.version_for_intent(modes.OLD_INTENT),"1.0.1")
        self.assertEqual(modes.version_for_intent(modes.NEW_INTENT),"1.0.4")
        self.assertEqual(modes.workflow_for_intent(modes.NEW_INTENT),
                         ("Pixh protected new release",".github/workflows/new-release.yml"))
        for v in (None,"",True,"1.0.5","v1.0.4","1.0.4/../"):
            with self.subTest(version=v),self.assertRaises(ValueError):
                modes.require_version(v)
        for value in (None,"","verify-only","publish-new-v1.0.1","publish-new-v1.0.2","publish-new-v1.0.3","publish-new-v1.0.5"):
            with self.assertRaises(ValueError):
                modes.version_for_intent(value)

    def test_authenticated_new_run_jobs_and_artifacts_refuse_old_namespace(self):
        api=FakeApi()
        new=modes.NEW_INTENT
        name,path=modes.workflow_for_intent(new)
        api.run.update(name=name,path=path)
        for row in api.jobs:
            row["workflow_name"]=name
        for j,row in api.envelopes.items():
            t=row["target"]
            row["asset"]=modes.installer_name("1.0.4",t)
            a=api.records[j]
            a["artifactName"]=actions.expected_name(CTX,t,intent=new)
            a["envelopeSha256"]=hashlib.sha256(actions.canonical(row)).hexdigest()
            next(x for x in api.artifacts if x["id"]==a["artifactId"])["name"]=a["artifactName"]
        actions.verify_run(api.run,CTX,intent=new)
        jobs=actions.build_jobs({"total_count":4,"jobs":api.jobs},CTX,intent=new)
        records={}
        for t,(j,_,_) in jobs.items():
            row=api.envelopes[j];record=api.records[j]
            actions.check_envelope(row,CTX,t,PINS,RECIPIENT,intent=new)
            actions.check_record(record,row,CTX,t,intent=new)
            records[t]=record
            with self.assertRaises(ValueError):
                actions.check_envelope(row,CTX,t,PINS,RECIPIENT)
            with self.assertRaises(ValueError):
                actions.check_record(record,row,CTX,t)
        artifacts={"total_count":4,"artifacts":api.artifacts}
        self.assertEqual(len(actions.exact_artifacts(artifacts,CTX,records,intent=new)),4)
        with self.assertRaises(ValueError):
            actions.exact_artifacts(artifacts,CTX,records)
        with self.assertRaises(ValueError):
            actions.verify_run(api.run,CTX)
        with self.assertRaises(ValueError):
            actions.build_jobs({"total_count":4,"jobs":api.jobs},CTX)

    def test_native_build_and_signer_require_new_exact_workflow_and_attempt_one(self):
        name,path=modes.workflow_for_intent(modes.NEW_INTENT)
        for env,scope,key,source in ((target_env(),target.scope,"PIXH_HANDOFF_INTENT",target_env()["GITHUB_SHA"]),
                                     (SIGNER_ENV,signer.scope,"PIXH_SIGNING_INTENT",SIGNER_ENV["GITHUB_SHA"])):
            fresh={**env,key:modes.NEW_INTENT,"GITHUB_WORKFLOW":name,
                   "GITHUB_WORKFLOW_REF":"ojbkxc/Pixh/"+path+"@refs/heads/main",
                   "GITHUB_WORKFLOW_SHA":source,"GITHUB_RUN_ATTEMPT":"1"}
            with patch.dict("os.environ",fresh,clear=True):
                self.assertEqual(scope(fresh)["runAttempt"],"1")
            for delta in ({"GITHUB_WORKFLOW_REF":"ojbkxc/Pixh/.github/workflows/release.yml@refs/heads/main"},
                          {"GITHUB_WORKFLOW":"Pixh release candidate verification"},
                          {"GITHUB_WORKFLOW_SHA":"0"*40},{"GITHUB_RUN_ATTEMPT":"2"},
                          {key:modes.OLD_INTENT}):
                broken={**fresh,**delta}
                with patch.dict("os.environ",broken,clear=True),self.assertRaises(ValueError):
                    scope(broken)

    def test_signature_trusted_comment_exact_version_not_relabelled(self):
        name=modes.installer_name("1.0.4","linux-x64")
        comment=b"timestamp:123\tfile:"+name.encode()+b"\tversion:1.0.4"
        outer=base64.b64encode(b"untrusted comment: signature from tauri secret key\n"
                    +base64.b64encode(b"ED"+b"x"*72)+b"\ntrusted comment: "+comment+b"\n"
                    +base64.b64encode(b"y"*64)+b"\n")
        self.assertEqual(verifier._signature(outer,name,"1.0.4")[1],comment)
        for wrong_name,wrong_version in ((name,"1.0.1"),(modes.installer_name("1.0.1","linux-x64"),"1.0.4"),
                                        (name,"1.0.5")):
            with self.assertRaises(ValueError):
                verifier._signature(outer,wrong_name,wrong_version)


if __name__=="__main__":
    unittest.main()
