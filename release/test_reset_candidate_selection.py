"""Offline synthetic producer observations, no real GitHub artifact or crypto."""
import copy
from datetime import datetime, timezone
import json
import unittest

import reset_candidate_selection as s
import reset_candidate_policy as p
from test_reset_candidate_policy import fixture

NOW=datetime(2027,1,2,tzinfo=timezone.utc)
EXPIRES="2027-01-03T00:00:00Z"


def run(ctx,attempt):
    return {"id":int(ctx["runId"]),"run_attempt":attempt,"head_branch":"main",
            "head_sha":ctx["sourceCommit"],"event":"workflow_dispatch","name":s.WORKFLOW,
            "path":s.WORKFLOW_PATH,"status":"completed","conclusion":"failure" if attempt==1 else "success",
            "actor":{"id":s.OWNER_ID,"login":s.OWNER},
            "triggering_actor":{"id":s.OWNER_ID,"login":s.OWNER},
            "repository":{"id":s.REPO_ID,"full_name":s.REPO},
            "head_repository":{"id":s.REPO_ID,"full_name":s.REPO}}


def job(ctx,jid,name,label,steps):
    return {"id":jid,"name":name,"run_id":int(ctx["runId"]),
            "head_sha":ctx["sourceCommit"],"head_branch":"main","workflow_name":s.WORKFLOW,
            "status":"completed","conclusion":"success","labels":[label],
            "steps":[{"name":name,"number":i+1,"status":"completed","conclusion":"success"}
                     for i,name in enumerate(steps)]}


def test_context():
    ctx=p.candidate_context(*fixture())
    initial=job(ctx,100,s.VERIFY_JOB,"ubuntu-24.04",
                ("Evaluate exact owner reset candidate intent",
                 "Validate exact source and preserved old release baseline",
                 "Run release and workspace verification"))
    obs={}
    for i,target in enumerate(s.RUNNERS):
        a=2 if target=="macos-x64" else 1
        jid=110+i;aid=210+i
        j=job(ctx,jid,"Verify reset installer ("+target+")",s.RUNNERS[target][0],s.BUILD_STEPS)
        base={k:ctx[k] for k in ("sourceCommit","sourceTree","overlaySha256","runId",
                                "baselineSha256","recipientSha256","features")}
        base.update(intent=s.INTENT,version=s.VERSION,runAttempt=str(a),target=target)
        env={**base,"schema":s.ENVELOPE,"asset":f"Pixh-{s.VERSION}-{target}.{s.ARTIFACT_EXTENSIONS[target]}",
             "assetBytes":12345,"assetSha256":"a"*64,"nativeSha256":"b"*64,
             "stageReceiptSha256":"c"*64,"handoffSha256":format(i,"064x"),
             "ciphertext":target+".age","ciphertextBytes":13500,"ciphertextSha256":"d"*64,
             "ageVersion":s.AGE_VERSION,"ageSha256":s.AGE_PINS[target],"publicationAuthorized":False}
        name=f"pixh-reset-encrypted-v{s.VERSION}-{ctx['runId']}-{a}-{target}"
        record={**base,"schema":s.ARTIFACT,"artifactName":name,"artifactId":aid,
                "artifactSha256":"e"*64,"envelopeSha256":s.sha(s.canonical(env))}
        artifact={"id":aid,"name":name,"digest":"sha256:"+"e"*64,"size_in_bytes":14000,"expired":False,
                  "archive_download_url":s.API+f"/actions/artifacts/{aid}/zip","expires_at":EXPIRES,
                  "workflow_run":{"id":int(ctx["runId"]),"repository_id":s.REPO_ID,
                      "head_repository_id":s.REPO_ID,"head_branch":"main","head_sha":ctx["sourceCommit"]}}
        obs[target]={"attempt":a,"attemptRun":run(ctx,a),"attemptJobs":{"total_count":1,"jobs":[j]},
                     "jobId":jid,"envelope":env,"artifactRecord":record,"artifact":artifact}
    # Real attempt jobs contains all jobs executed in that attempt, not just the
    # selected one. Make shared complete attempt snapshots in the fixture.
    for a in (1,2):
        jobs=([initial] if a==1 else [])+[x["attemptJobs"]["jobs"][0] for x in obs.values() if x["attempt"]==a]
        for x in obs.values():
            if x["attempt"]==a:x["attemptJobs"]={"total_count":len(jobs),"jobs":copy.deepcopy(jobs)}
    return [ctx,run(ctx,1),{"total_count":4,"jobs":copy.deepcopy(obs["linux-x64"]["attemptJobs"]["jobs"])},obs,NOW]


class SelectTests(unittest.TestCase):
    def test_explicit_three_attempt1_one_attempt2(self):
        args=test_context()
        raw=s.selection(*args);result=json.loads(raw)
        self.assertEqual(raw,s.canonical(result))
        self.assertEqual(len(result["targets"]),4)
        self.assertEqual([r["runAttempt"] for r in result["targets"] if r["target"]=="macos-x64"],["2"])
        self.assertFalse(result["ciphertextBytesVerifiedHere"])
        self.assertFalse(result["publicationAuthorized"])
        self.assertEqual(raw,s.selection(*args))

    def test_foreign_run_source_attempt_owner_or_job_rejected(self):
        for key,val in (("head_sha","f"*40),("run_attempt",1),("actor",{"id":1,"login":"foreign"}),
                        ("triggering_actor",{"id":1,"login":"foreign"}),("path","foreign")):
            args=test_context();args[3]["macos-x64"]["attemptRun"][key]=val
            with self.subTest(key=key),self.assertRaises(ValueError):s.selection(*args)
        args=test_context();args[3]["macos-x64"]["jobId"]=111
        with self.assertRaises(ValueError):s.selection(*args)
        args=test_context();args[3]["macos-x64"]["attemptJobs"]["jobs"][0]["conclusion"]="failure"
        with self.assertRaises(ValueError):s.selection(*args)

    def test_wrong_envelope_digest_baseline_overlay_recipient_or_artifact(self):
        for key,val in (("sourceCommit","f"*40),("sourceTree","f"*40),("overlaySha256","f"*64),
                        ("baselineSha256","f"*64),("recipientSha256","f"*64),("ageSha256","f"*64),
                        ("publicationAuthorized",True),("runAttempt","1"),("assetBytes",0)):
            args=test_context();o=args[3]["macos-x64"];o["envelope"][key]=val
            # Rehashing an altered untrusted marker cannot pass context/shape.
            o["artifactRecord"]["envelopeSha256"]=s.sha(s.canonical(o["envelope"]))
            with self.subTest(key=key),self.assertRaises(ValueError):s.selection(*args)
        for key,val in (("digest","sha256:"+"f"*64),("id",999),("expired",True),("expires_at","2027-01-01T00:00:00Z")):
            args=test_context();args[3]["macos-x64"]["artifact"][key]=val
            with self.subTest(key=key),self.assertRaises(ValueError):s.selection(*args)

    def test_invalid_steps_initial_admission_and_duplicate_artifact(self):
        args=test_context();args[3]["macos-x64"]["attemptJobs"]["jobs"][0]["steps"][-1]["conclusion"]="failure"
        with self.assertRaises(ValueError):s.selection(*args)
        args=test_context();args[2]["jobs"][0]["conclusion"]="failure"
        with self.assertRaises(ValueError):s.selection(*args)
        args=test_context();o=args[3]["macos-x64"];same=args[3]["linux-x64"]["artifact"]["id"]
        o["artifact"]["id"]=o["artifactRecord"]["artifactId"]=same
        o["artifact"]["archive_download_url"]=s.API+f"/actions/artifacts/{same}/zip"
        with self.assertRaisesRegex(ValueError,"reset-selection-duplicate"):s.selection(*args)
        args=test_context();del args[3]["macos-x64"]
        with self.assertRaises(ValueError):s.selection(*args)


if __name__=="__main__":
    unittest.main()
