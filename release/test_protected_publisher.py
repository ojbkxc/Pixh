"""Offline synthetic publisher checks. No actual signing, network or key."""
import hashlib
import io
from pathlib import Path
import unittest
from unittest.mock import patch
import urllib.error

import actions_ciphertext_intake as actions
import publisher_actions_intake as collector
import publisher_intake as gate
import publisher_rollback as rollback
from signing_handoff import canonical


CTX={"sourceCommit":"a"*40,"sourceTree":"b"*40,"runId":"11","runAttempt":"1","overlaySha256":"c"*64}
RECIPIENT="d"*64
AGE="e"*64


def envelope():
    return {"schema":"pixh-age-custody-v1","phase":"signed-set",**CTX,
            "signedSetSha256":"1"*64,"ciphertext":gate.SIGNED_CIPHER,
            "ciphertextBytes":123,"ciphertextSha256":"2"*64,
            "recipientSha256":RECIPIENT,"ageVersion":"v1.4.0","ageSha256":AGE,
            "publicationAuthorized":False}


def marker(e):
    return {"schema":"pixh-signed-encrypted-actions-artifact-v1",
            **{k:CTX[k] for k in ("sourceCommit","sourceTree","runId","runAttempt")},
            "artifactName":"pixh-signed-encrypted-v1.0.1-11-1","artifactId":99,
            "artifactSha256":"3"*64,"envelopeSha256":hashlib.sha256(canonical(e)).hexdigest(),
            "publicationAuthorized":False}


def signer():
    names=("Verify exact main and old replacement reservation",
           "Prepare independently pinned Linux signer tools and public policy",
           "Collect exact authenticated ciphertext artifacts",
           "Verify all incoming native PQ ciphertexts",
           "Decrypt only trusted ciphertext in protected custody",
           "Verify all four decrypted product candidates before signing",
           "Sign exact installers with independent Pixh updater key",
           "Verify complete signed set without private keys",collector.ENC,
           "Recheck exact old reservation before ciphertext transfer",
           collector.UPLOAD,collector.RECORD)
    return {"id":7,"name":collector.SIGN_JOB,"run_id":11,"head_sha":CTX["sourceCommit"],
            "head_branch":"main","workflow_name":actions.WORKFLOW,"status":"completed",
            "conclusion":"success","labels":["ubuntu-24.04"],
            "steps":[{"name":n,"number":i,"status":"completed","conclusion":"success"}
                     for i,n in enumerate(names,1)]}


class PublisherTests(unittest.TestCase):
    def test_signed_envelope_and_artifact_marker_exact(self):
        e=envelope();m=marker(e)
        self.assertEqual(gate.validate_signed_envelope(e,CTX,recipient_sha256=RECIPIENT,encrypt_age_sha256=AGE),e)
        self.assertEqual(gate.validate_artifact_marker(m,e,CTX),m)
        for change in ({"runAttempt":"2"},{"recipientSha256":"0"*64},{"phase":"unsigned-target"},
                       {"publicationAuthorized":True},{"ciphertext":"another.age"}):
            with self.subTest(change=change),self.assertRaises(ValueError):
                gate.validate_signed_envelope({**e,**change},CTX,recipient_sha256=RECIPIENT,encrypt_age_sha256=AGE)
        for change in ({"artifactId":True},{"envelopeSha256":"0"*64},{"artifactName":"other"},
                       {"publicationAuthorized":True}):
            with self.subTest(change=change),self.assertRaises(ValueError):
                gate.validate_artifact_marker({**m,**change},e,CTX)
        self.assertEqual(len(gate.expected_members()),21)
        self.assertIn("signed-set.json",gate.expected_members())

    def test_signer_exact_success_steps_and_source(self):
        j=signer()
        self.assertEqual(collector.signer_job({"total_count":1,"jobs":[j]},CTX),(7,9,12))
        for change in ({"status":"in_progress"},{"head_sha":"0"*40},{"run_id":12},
                       {"labels":["self-hosted","ubuntu-24.04"]}):
            with self.subTest(change=change),self.assertRaises(ValueError):
                collector.signer_job({"total_count":1,"jobs":[{**j,**change}]},CTX)
        j["steps"][8]["conclusion"]="failure"
        with self.assertRaises(ValueError):
            collector.signer_job({"total_count":1,"jobs":[j]},CTX)

    def test_exact_signed_artifact_and_original_four(self):
        e=envelope();m=marker(e)
        records={t:{"artifactName":actions.expected_name(CTX,t),"artifactId":i,"artifactSha256":"4"*64}
                 for i,t in enumerate(actions.TARGETS,1)}
        run={"id":11,"repository_id":actions.REPOSITORY_ID,"head_repository_id":actions.REPOSITORY_ID,
             "head_branch":"main","head_sha":CTX["sourceCommit"]}
        rows=[{"id":r["artifactId"],"name":r["artifactName"],"digest":"sha256:"+r["artifactSha256"],
               "size_in_bytes":256,"expired":False,"archive_download_url":actions.API+f"/actions/artifacts/{r['artifactId']}/zip",
               "workflow_run":run} for r in [*records.values(),m]]
        self.assertEqual(collector.artifact_bindings({"total_count":5,"artifacts":rows},CTX,records,m)[1],
                         (99,256,"3"*64))
        rows[-1]["workflow_run"]={**run,"head_sha":"0"*40}
        with self.assertRaises(ValueError):
            collector.artifact_bindings({"total_count":5,"artifacts":rows},CTX,records,m)

    def test_rollback_redirect_confined_and_no_bearer_forward(self):
        allowed="https://release-assets.githubusercontent.com/fixture?signature=synthetic"
        self.assertEqual(rollback.approved_redirect(allowed),allowed)
        for url in ("http://release-assets.githubusercontent.com/fixture",
                    "https://release-assets.githubusercontent.com.evil.invalid/fixture",
                    "https://user@release-assets.githubusercontent.com/fixture",
                    "https://release-assets.githubusercontent.com:444/fixture",
                    "https://objects.githubusercontent.com/fixture#fragment"):
            with self.subTest(url=url),self.assertRaises(ValueError):
                rollback.approved_redirect(url)
        requests=[]
        class FakeResponse:
            status=200
            def __enter__(self):return self
            def __exit__(self,*args):pass
        class Opener:
            def open(self,request,timeout):
                requests.append(request)
                if len(requests)==1:
                    raise urllib.error.HTTPError(request.full_url,302,"redirect",{"Location":allowed},io.BytesIO(b""))
                return FakeResponse()
        aid=next(iter(rollback.ASSETS))
        name=rollback.ASSETS[aid][0]
        with patch.object(rollback.os.path,"lexists",return_value=False),patch.object(rollback,"_stream_response"):
            rollback.download_old_asset(aid,Path("/synthetic/"+name),"synthetic-not-a-real-token",Opener())
        self.assertEqual(len(requests),2)
        self.assertIn(f"/releases/assets/{aid}",requests[0].full_url)
        self.assertEqual(requests[0].get_method(),"GET")
        self.assertIsNotNone(requests[0].get_header("Authorization"))
        self.assertIsNone(requests[1].get_header("Authorization"))

    def test_rollback_checksum_exact_coverage(self):
        raw="".join(f"{sha}  {name}\n" for name,_,sha in rollback.ASSETS.values()
                    if name!="SHA256SUMS.txt").encode("ascii")
        rollback.verify_checksums(raw)
        with self.assertRaises(ValueError):
            rollback.verify_checksums(raw+b"0"*64+b"  foreign.exe\n")
        with self.assertRaises(ValueError):
            rollback.verify_checksums(raw+raw)


if __name__=="__main__":
    unittest.main()
