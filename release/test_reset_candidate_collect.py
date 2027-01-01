"""Synthetic Actions control-plane and byte transfer; no GitHub request."""
import copy
from datetime import datetime, timezone
import io
import json
from pathlib import Path
import tempfile
import unittest
import zipfile

import reset_candidate_collect as collect
import reset_candidate_selection as select
import reset_candidate_policy as policy
from test_reset_candidate_selection import test_context, NOW


class Fake:
    def __init__(self):
        self.ctx,initial,initial_jobs,obs,_=test_context()
        self.plan={"schema":collect.PLAN_SCHEMA,"targets":{},
                   **{k:self.ctx[k] for k in ("intent","version","runId","sourceCommit",
                       "sourceTree","overlaySha256","baselineSha256","recipientSha256")}}
        prefix="/actions/runs/"+self.ctx["runId"]
        self.routes={prefix:obs["macos-x64"]["attemptRun"],prefix+"/attempts/1":initial,
                     prefix+"/attempts/1/jobs?per_page=100":initial_jobs}
        self.logs={};self.archives={};self.transfers=[]
        self.logs[f"/actions/jobs/{initial_jobs['jobs'][0]['id']}/steps/2/logs"]=(
            collect.ADMISSION_MARKER.encode()+policy.canonical(self.ctx))
        for t,o in obs.items():
            a,jid=o["attempt"],o["jobId"];aid=o["artifact"]["id"]
            self.plan["targets"][t]={"attempt":a,"jobId":jid,"artifactId":aid}
            self.routes[prefix+f"/attempts/{a}"]=o["attemptRun"]
            self.routes[prefix+f"/attempts/{a}/jobs?per_page=100"]=o["attemptJobs"]
            cipher=b"age-encryption.org/v1\n"+(t.encode()*3000)
            env=o["envelope"];env["ciphertextBytes"]=len(cipher);env["ciphertextSha256"]=policy.sha(cipher)
            buf=io.BytesIO()
            with zipfile.ZipFile(buf,"w",compression=zipfile.ZIP_STORED) as z:
                z.writestr(t+".age",cipher)
            archive=buf.getvalue();self.archives[aid]=archive
            rec=o["artifactRecord"];rec["envelopeSha256"]=policy.sha(policy.canonical(env));rec["artifactSha256"]=policy.sha(archive)
            row=o["artifact"];row["digest"]="sha256:"+rec["artifactSha256"];row["size_in_bytes"]=len(archive)
            self.routes[f"/actions/artifacts/{aid}"]=row
            self.logs[f"/actions/jobs/{jid}/steps/5/logs"]=collect.TARGET_MARKER.encode()+policy.canonical(env)
            self.logs[f"/actions/jobs/{jid}/steps/7/logs"]=collect.ARTIFACT_MARKER.encode()+policy.canonical(rec)
        self.change_after_transfer=False
    def json(self,path):
        value=copy.deepcopy(self.routes[path])
        if self.change_after_transfer and self.transfers and path.startswith("/actions/artifacts/"):
            value["expired"]=True
        return value
    def read(self,path,*,blob=False):
        assert blob
        return self.logs[path]
    def archive(self,aid,dest,size,digest):
        raw=self.archives[aid]
        assert (len(raw),policy.sha(raw))==(size,digest)
        dest.write_bytes(raw)
        self.transfers.append(aid)


class Tests(unittest.TestCase):
    def test_explicit_selection_and_actual_synthetic_zip_transfer(self):
        c=Fake();raw=policy.canonical(c.plan)
        plan=collect.validate_plan(raw,policy.sha(raw))
        selected,envelopes=collect.inspect(c,plan,NOW)
        manifest=json.loads(selected)
        self.assertEqual(len(manifest["targets"]),4)
        self.assertEqual([r["runAttempt"] for r in manifest["targets"] if r["target"]=="macos-x64"],["2"])
        self.assertEqual(len(c.transfers),0)
        with tempfile.TemporaryDirectory() as tmp:
            out=Path(tmp).resolve()/"collected"
            receipt=collect.collect(c,plan,policy.sha(selected),out,now=lambda:NOW)
            self.assertEqual(receipt["ciphertextCount"],4)
            self.assertTrue(receipt["ciphertextBytesVerified"])
            self.assertFalse(receipt["decrypted"]);self.assertFalse(receipt["signed"])
            self.assertFalse(receipt["publicationAuthorized"])
            self.assertEqual(len(c.transfers),4)
            self.assertEqual((out/"trusted/selection.json").read_bytes(),selected)
            for target,env in envelopes.items():
                self.assertEqual(policy.sha((out/"ciphertext"/(target+".age")).read_bytes()),
                                 env["ciphertextSha256"])

    def test_rehashed_wrong_choice_or_post_transfer_change_refused(self):
        c=Fake();plan=copy.deepcopy(c.plan);plan["targets"]["macos-x64"]["attempt"]=1
        with self.assertRaises(ValueError):collect.inspect(c,plan,NOW)
        c=Fake();selected,_=collect.inspect(c,c.plan,NOW)
        c.change_after_transfer=True
        with tempfile.TemporaryDirectory() as tmp:
            out=Path(tmp).resolve()/"collected"
            with self.assertRaises(ValueError):
                collect.collect(c,c.plan,policy.sha(selected),out,now=lambda:NOW)
            self.assertFalse(out.exists())
        c=Fake();selected,_=collect.inspect(c,c.plan,NOW)
        with tempfile.TemporaryDirectory() as tmp:
            out=Path(tmp).resolve()/"collected"
            with self.assertRaisesRegex(ValueError,"selection-digest"):
                collect.collect(c,c.plan,"f"*64,out,now=lambda:NOW)
            self.assertEqual(c.transfers,[])
            self.assertFalse(out.exists())


if __name__=="__main__":
    unittest.main()
