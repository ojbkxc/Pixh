"""Synthetic authenticated signer metadata and local signed ciphertext ZIP."""
import copy
from datetime import datetime,timezone
import io
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import zipfile
import os

import reset_independent_proof as gate
import reset_candidate_policy as p
import reset_protected_signer as signer
from test_reset_candidate_collect import Fake
from test_reset_candidate_selection import NOW
import reset_candidate_collect as collector


class Tests(unittest.TestCase):
    def fixture(self):
        api=Fake();plan=api.plan
        selected,_=collector.inspect(api,plan,NOW)
        env={"PIXH_RESET_SIGNER_RUN_ID":"999","PIXH_RESET_SIGNER_JOB_ID":"888",
             "PIXH_RESET_SIGNED_ARTIFACT_ID":"777","PIXH_RESET_SELECTION_SHA256":p.sha(selected),
             "PIXH_RESET_COLLECT_PLAN_SHA256":p.sha(p.canonical(plan)),
             "PIXH_RESET_SIGNED_SET_SHA256":"f"*64,"PIXH_PUBLISH_RECIPIENT_SHA256":"1"*64}
        source=plan["sourceCommit"]
        run={"id":999,"run_attempt":1,"head_branch":"main","head_sha":source,"name":signer.WORKFLOW,
             "path":signer.WORKFLOW_PATH,"event":"workflow_dispatch","status":"completed","conclusion":"success",
             "actor":{"id":p.OWNER_ID,"login":p.OWNER},"triggering_actor":{"id":p.OWNER_ID,"login":p.OWNER},
             "repository":{"id":p.REPO_ID,"full_name":p.REPO},"head_repository":{"id":p.REPO_ID,"full_name":p.REPO}}
        j={"id":888,"name":gate.SIGN_JOB,"run_id":999,"head_sha":source,"head_branch":"main",
             "workflow_name":signer.WORKFLOW,"status":"completed","conclusion":"success","labels":["ubuntu-24.04"],
             "steps":[{"name":name,"number":i+1,"status":"completed","conclusion":"success"} for i,name in enumerate(gate.STEPS)]}
        api.routes["/actions/runs/999/attempts/1"]=run
        api.routes["/actions/runs/999/attempts/1/jobs?per_page=100"]={"total_count":1,"jobs":[j]}
        collection={"schema":"pixh-reset-ciphertext-collection-v1","selectionSha256":env["PIXH_RESET_SELECTION_SHA256"],
                    "planSha256":env["PIXH_RESET_COLLECT_PLAN_SHA256"],"ciphertextCount":4,
                    "ciphertextBytesVerified":True,"decrypted":False,"signed":False,"publicationAuthorized":False}
        cipher=b"age-encryption.org/v1\n"+b"synthetic signed ciphertext"
        envrec={"schema":"pixh-reset-signed-ciphertext-v1","intent":p.INTENT,"version":p.VERSION,
            "sourceCommit":source,"sourceTree":plan["sourceTree"],"candidateRunId":plan["runId"],
            "selectionSha256":env["PIXH_RESET_SELECTION_SHA256"],"collectionReceiptSha256":p.sha(p.canonical(collection)),
            "baselineSha256":plan["baselineSha256"],"signedSetSha256":env["PIXH_RESET_SIGNED_SET_SHA256"],
            "checksumSha256":"2"*64,"signerCommit":source,"signerRunId":"999","signerRunAttempt":"1",
            "recipientSha256":env["PIXH_PUBLISH_RECIPIENT_SHA256"],"ageVersion":gate.AGE_VERSION,
            "ageSha256":gate.PIN["linux-x64"][4],"ciphertext":"pixh-reset-v1.0.1-signed.age",
            "ciphertextBytes":len(cipher),"ciphertextSha256":p.sha(cipher),"publicationAuthorized":False}
        buf=io.BytesIO()
        with zipfile.ZipFile(buf,"w",compression=zipfile.ZIP_STORED) as z:z.writestr(envrec["ciphertext"],cipher)
        raw=buf.getvalue();api.archives[777]=raw
        name="pixh-reset-signed-encrypted-v1.0.1-999-1"
        rec={"schema":"pixh-reset-signed-artifact-v1","signerRunId":"999","signerRunAttempt":"1",
             "artifactId":777,"artifactName":name,"artifactSha256":p.sha(raw),
             "envelopeSha256":p.sha(p.canonical(envrec)),"signedSetSha256":envrec["signedSetSha256"],
             "selectionSha256":envrec["selectionSha256"],"publicationAuthorized":False}
        api.routes["/actions/artifacts/777"]={"id":777,"name":name,"expired":False,
             "digest":"sha256:"+p.sha(raw),"size_in_bytes":len(raw),
             "archive_download_url":f"https://api.github.com/repos/{p.REPO}/actions/artifacts/777/zip",
             "workflow_run":{"id":999,"repository_id":p.REPO_ID,"head_repository_id":p.REPO_ID,
                             "head_branch":"main","head_sha":source}}
        api.logs["/actions/jobs/888/steps/4/logs"]=signer.COLLECTION_MARKER.encode()+p.canonical(collection)
        api.logs["/actions/jobs/888/steps/8/logs"]=signer.SIGNED_MARKER.encode()+p.canonical(envrec)
        api.logs["/actions/jobs/888/steps/10/logs"]=signer.ARTIFACT_MARKER.encode()+p.canonical(rec)
        return api,env,plan,envrec

    def test_exact_signer_job_and_markers_from_control_plane(self):
        api,env,plan,expected=self.fixture()
        with patch.object(gate,"command",return_value=b"same-reviewed-workflow"):
            e,c,a=gate.signer_run(api,env,plan)
            self.assertEqual(e,expected);self.assertEqual(a["id"],777)
            self.assertEqual(c["ciphertextCount"],4)
            for k,bad in (("id",999),("expired",True),("digest","sha256:"+"0"*64)):
                correct=copy.deepcopy(api.routes["/actions/artifacts/777"])
                api.routes["/actions/artifacts/777"][k]=bad
                with self.subTest(k=k),self.assertRaises(ValueError):gate.signer_run(api,env,plan)
                api.routes["/actions/artifacts/777"]=correct
            api.routes["/actions/runs/999/attempts/1"]["conclusion"]="failure"
            with self.assertRaises(ValueError):gate.signer_run(api,env,plan)

    def test_outgoing_identity_popped_before_scope(self):
        fake="AGE-SECRET-KEY-PQ-1"+"A"*30
        def refused(env):
            self.assertNotIn("PIXH_PUBLISH_AGE_IDENTITY",env)
            raise ValueError("synthetic refusal")
        with patch.dict(os.environ,{"PIXH_PUBLISH_AGE_IDENTITY":fake},clear=True),patch.object(gate,"scope",side_effect=refused):
            with self.assertRaises(ValueError):gate.decrypt(os.environ)

    def test_independent_workflow_has_no_signing_or_publication_privilege(self):
        text=(Path(__file__).resolve().parents[1]/gate.WORKFLOW_PATH).read_text()
        self.assertIn("environment: pixh-production-publishing",text)
        self.assertIn("contents: read\n  actions: read",text)
        self.assertNotIn("contents: write",text)
        self.assertNotIn("TAURI_SIGNING_PRIVATE_KEY",text)
        self.assertNotIn("PIXH_PUBLICATION_WRITE_TOKEN",text)
        self.assertNotIn("upload-artifact",text)
        self.assertNotIn("  push:",text)
        self.assertIn("PIXH_PUBLISH_AGE_IDENTITY: ${{ secrets.PIXH_PUBLISH_AGE_IDENTITY }}",text)


if __name__=="__main__":unittest.main()
