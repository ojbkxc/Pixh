"""Offline synthetic publisher checks. No actual signing, network or key."""
import hashlib
from contextlib import ExitStack
import io
import os
import tempfile
from pathlib import Path
import unittest
from unittest.mock import patch
import urllib.error

import actions_ciphertext_intake as actions
import publisher_actions_intake as collector
import publisher_intake as gate
import publisher_rollback as rollback
import hosted_protected_publisher as driver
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

    def test_new_signed_ciphertext_and_artifacts_are_version_bound(self):
        intent="publish-new-v1.0.4"
        version="1.0.4"
        e={**envelope(),"ciphertext":gate.signed_cipher(version)}
        m={**marker(e),"artifactName":"pixh-signed-encrypted-v1.0.4-11-1"}
        self.assertEqual(gate.validate_signed_envelope(e,CTX,recipient_sha256=RECIPIENT,
            encrypt_age_sha256=AGE,version=version),e)
        self.assertEqual(gate.validate_artifact_marker(m,e,CTX,version=version),m)
        for rejected in ("1.0.1","1.0.5","../1.0.4"):
            with self.subTest(version=rejected),self.assertRaises(ValueError):
                gate.validate_signed_envelope(e,CTX,recipient_sha256=RECIPIENT,
                    encrypt_age_sha256=AGE,version=rejected)
        with self.assertRaises(ValueError):
            gate.validate_artifact_marker(m,e,CTX)
        names=gate.expected_members(version)
        self.assertEqual(len(names),21)
        self.assertIn("windows-x64/Pixh-1.0.4-windows-x64.exe",names)
        self.assertIn("macos-arm64/Pixh-1.0.4-macos-arm64.dmg.sig",names)
        self.assertFalse(any("1.0.1" in name for name in names))
        records={t:{"artifactName":actions.expected_name(CTX,t,intent=intent),
                    "artifactId":i,"artifactSha256":"4"*64}
                 for i,t in enumerate(actions.TARGETS,1)}
        run={"id":11,"repository_id":actions.REPOSITORY_ID,"head_repository_id":actions.REPOSITORY_ID,
             "head_branch":"main","head_sha":CTX["sourceCommit"]}
        rows=[{"id":r["artifactId"],"name":r["artifactName"],"digest":"sha256:"+r["artifactSha256"],
               "size_in_bytes":256,"expired":False,"archive_download_url":actions.API+f"/actions/artifacts/{r['artifactId']}/zip",
               "workflow_run":run} for r in [*records.values(),m]]
        self.assertEqual(collector.artifact_bindings({"total_count":5,"artifacts":rows},CTX,records,m,
            intent=intent)[1],(99,256,"3"*64))
        with self.assertRaises(ValueError):
            collector.artifact_bindings({"total_count":5,"artifacts":rows},CTX,records,m)

    def test_new_signer_exact_workflow_and_absence_reservation(self):
        intent="publish-new-v1.0.4"
        j=signer()
        j.update(name="Verify and sign encrypted new release candidate",
                 workflow_name="Pixh protected new release")
        j["steps"][0]["name"]="Verify exact main and absent new release reservation"
        j["steps"][9]["name"]="Recheck exact new reservation before ciphertext transfer"
        self.assertEqual(collector.signer_job({"total_count":1,"jobs":[j]},CTX,intent=intent),(7,9,12))
        with self.assertRaises(ValueError):
            collector.signer_job({"total_count":1,"jobs":[j]},CTX)
        j["steps"][0]["name"]="Verify exact main and old replacement reservation"
        with self.assertRaises(ValueError):
            collector.signer_job({"total_count":1,"jobs":[j]},CTX,intent=intent)

    def test_new_verify_entrypoint_rechecks_manifest_and_ciphertext_no_old_rollback(self):
        with tempfile.TemporaryDirectory() as tmp:
            temp=Path(tmp).resolve()
            incoming=temp/"pixh-publisher-intake"
            dest=temp/"pixh-publisher-verified"
            tools=temp/"pixh-publisher-tools"
            for path in (incoming,dest,tools,dest/"targets"):
                path.mkdir()
            manifest={"schema":"pixh-private-signed-set-v1",**CTX,"version":"1.0.4",
                      "targets":[{"target":t} for t in actions.TARGETS],
                      "detachedSignaturesVerified":True,"osCodeSigningVerified":False,
                      "automaticUpdaterVerified":False,"publicationAuthorized":False}
            raw=canonical(manifest)
            signed_sha=hashlib.sha256(raw).hexdigest()
            (dest/"signed-set.json").write_bytes(raw)
            cipher=incoming/gate.signed_cipher("1.0.4")
            cipher.write_bytes(b"synthetic encrypted bytes")
            e={**envelope(),"ciphertext":cipher.name,"signedSetSha256":signed_sha,
               "ciphertextBytes":cipher.stat().st_size,"ciphertextSha256":hashlib.sha256(cipher.read_bytes()).hexdigest(),
               "ageSha256":driver.PIN["linux-x64"][4]}
            handoffs={t:"3"*64 for t in actions.TARGETS}
            hraw=canonical(handoffs)
            (incoming/"signed-envelope.json").write_bytes(canonical(e))
            (incoming/"handoff-digests.json").write_bytes(hraw)
            receipt={"schema":"pixh-publisher-actions-intake-v1",**CTX,
                     "signerJobId":7,"artifactId":99,"artifactSha256":"6"*64,"artifactBytes":256,
                     "envelopeSha256":hashlib.sha256(canonical(e)).hexdigest(),
                     "signedSetSha256":e["signedSetSha256"],"ciphertextSha256":e["ciphertextSha256"],
                     "handoffDigestsSha256":hashlib.sha256(hraw).hexdigest(),"publicationAuthorized":False}
            (incoming/"intake.json").write_bytes(canonical(receipt))
            output=temp/"github_output"
            env={"PIXH_SIGNING_INTENT":"publish-new-v1.0.4","PIXH_CI_RECIPIENT_SHA256":"4"*64,
                 "PIXH_PUBLISH_RECIPIENT_SHA256":RECIPIENT,"PIXH_UPDATER_KEY_FINGERPRINT":"5"*64,
                 "GITHUB_OUTPUT":str(output),"GITHUB_WORKSPACE":str(temp)}
            # Test the actual entrypoint, real file hashes and manifest identity.
            # Only the cryptographic verifier and authoritative hosted context
            # are stubbed; this fixture has no real keys/signatures/credentials.
            with patch.dict(os.environ,{},clear=True),patch.object(driver,"context",return_value=(CTX,temp)), \
                    patch.object(gate,"verify_signed_intake",return_value=manifest) as crypto, \
                    patch.object(driver,"capture_fresh_rollback") as old, \
                    patch.object(driver,"verify_new_notices") as notices:
                driver.run("verify-new",env)
                self.assertEqual(output.read_text(),f"signed_set_sha256={signed_sha}\n")
                self.assertEqual(crypto.call_args.kwargs["version"],"1.0.4")
                old.assert_not_called()
                notices.assert_called_once_with(temp,temp,manifest)
                self.assertEqual(driver.verify_new_signed_set(temp,CTX,env,
                    expected_signed_set_sha256=signed_sha),manifest)
                with self.assertRaises(ValueError):
                    driver.verify_new_signed_set(temp,CTX,env,expected_signed_set_sha256="0"*64)
                with self.assertRaises(ValueError):
                    driver.verify_new_signed_set(temp,CTX,{**env,"PIXH_PUBLICATION_WRITE_TOKEN":"synthetic"})
                cipher.write_bytes(b"changed")
                with self.assertRaises(ValueError):
                    driver.verify_new_signed_set(temp,CTX,env)
                self.assertFalse((temp/"pixh-publisher-rollback").exists())

    def test_new_four_target_notice_receipts_match_exact_source_plan(self):
        import private_notice_resources as resources
        source=Path(__file__).resolve().parent.parent
        with tempfile.TemporaryDirectory() as tmp:
            temp=Path(tmp).resolve()
            # Use the real tracked notice files/lock and actual verifier CLI.
            # This catches platform argument drift, unlike a mocked plan.
            stage=temp/"expected-source"
            plan=resources.prepare_notice_resources(source,stage,"linux")
            notice_result=resources.verify_notice_readback(stage,plan,"linux")
            self.assertEqual(notice_result["inventorySha256"],plan.inventory_sha256)
            self.assertTrue(notice_result["projectLicenseVerified"])
            self.assertFalse(notice_result["licenseComplianceVerified"])
            targets=[]
            for target in actions.TARGETS:
                directory=temp/"pixh-publisher-verified"/"targets"/target
                directory.mkdir(parents=True)
                asset_sha=hashlib.sha256(target.encode()).hexdigest()
                # Synthetic package receipts are bound to the exact real
                # independently read back source notice inventory.
                candidate={"candidate":{"sha256":asset_sha},"noticeResources":dict(notice_result)}
                wrapper={"scope":"fixture","candidateReceipt":candidate,
                         "systemReceipt":{"assetSha256":asset_sha,"noticeInventorySha256":plan.inventory_sha256,
                                          "licenseComplianceVerified":False}}
                path=directory/(target+".receipt.json")
                raw=canonical(wrapper)
                path.write_bytes(raw)
                targets.append({"target":target,"assetSha256":asset_sha,
                                "stageReceiptSha256":hashlib.sha256(raw).hexdigest()})
            verified={"targets":targets}
            driver.verify_new_notices(temp,source,verified)
            row=targets[-1]
            path=temp/"pixh-publisher-verified"/"targets"/row["target"]/(row["target"]+".receipt.json")
            good=path.read_bytes()
            tampered=gate.strict_json(good)
            tampered["systemReceipt"]["noticeInventorySha256"]="0"*64
            raw=canonical(tampered)
            path.write_bytes(raw)
            with self.assertRaises(ValueError):  # receipt digest changed
                driver.verify_new_notices(temp,source,verified)
            row["stageReceiptSha256"]=hashlib.sha256(raw).hexdigest()
            with self.assertRaises(ValueError):  # even a re-bound receipt differs from source proof
                driver.verify_new_notices(temp,source,verified)
            tampered=gate.strict_json(good)
            tampered["candidateReceipt"]["noticeResources"]["inventorySha256"]="0"*64
            tampered["systemReceipt"]["noticeInventorySha256"]="0"*64
            raw=canonical(tampered)
            path.write_bytes(raw)
            row["stageReceiptSha256"]=hashlib.sha256(raw).hexdigest()
            with self.assertRaises(ValueError):  # mutually consistent receipts cannot fake actual source plan
                driver.verify_new_notices(temp,source,verified)

    def test_new_mode_rejects_old_rollback_and_old_mode_rejects_new_proof(self):
        for intent,mode in (("publish-new-v1.0.4","rollback-plan"),
                            (actions.INTENT,"verify-new")):
            with self.subTest(intent=intent,mode=mode),self.assertRaisesRegex(ValueError,"publisher-mode-version"):
                driver.context({"PIXH_SIGNING_INTENT":intent},mode)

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

    def test_reconstructed_rollback_metadata_is_deterministic_not_lossy(self):
        release={"id":rollback.OLD_RELEASE,"tag_name":rollback.TAG,"draft":False,
                 "prerelease":False,"immutable":False,"name":"fixture","body":"body",
                 "target_commitish":"main","published_at":"one",
                 "assets":[{"id":aid,"name":name,"size":size,"digest":"sha256:"+sha,
                            "state":"uploaded","label":None,"content_type":"application/octet-stream",
                            "download_count":1,"updated_at":"one"}
                          for aid,(name,size,sha) in rollback.ASSETS.items()]}
        first=rollback.restoration_record(release)
        release["published_at"]="irrelevant"
        release["assets"].reverse()
        for row in release["assets"]:
            row["download_count"]+=1
            row["updated_at"]="irrelevant"
        self.assertEqual(first,rollback.restoration_record(release))
        release["assets"][0]["label"]="meaningful"
        self.assertNotEqual(first,rollback.restoration_record(release))
        self.assertEqual(first["assets"][0]["content_type"],"application/octet-stream")
        release["assets"][0].pop("content_type")
        with self.assertRaises(ValueError):
            rollback.restoration_record(release)

    def test_only_exact_pinned_crlf_restoration_maps_to_original_metadata(self):
        original={"id":rollback.OLD_RELEASE,"tag_name":rollback.TAG,"draft":False,
                  "prerelease":False,"immutable":False,"name":"fixture","body":"one\n二\nthree\n",
                  "target_commitish":"main",
                  "assets":[{"id":aid,"name":name,"size":size,"digest":"sha256:"+sha,
                             "state":"uploaded","label":None,"content_type":"application/octet-stream"}
                            for aid,(name,size,sha) in rollback.ASSETS.items()]}
        restored={**original,"body":original["body"].replace("\n","\r\n")}
        def metadata(row):
            return hashlib.sha256(canonical({k:row[k] for k in rollback.META_FIELDS})).hexdigest()
        def body(row):
            return row["body"].encode("utf-8")
        pins={"OLD_RELEASE_METADATA_SHA256":metadata(original),
              "RESTORED_CRLF_METADATA_SHA256":metadata(restored),
              "ORIGINAL_LF_BODY_SHA256":hashlib.sha256(body(original)).hexdigest(),
              "RESTORED_CRLF_BODY_SHA256":hashlib.sha256(body(restored)).hexdigest(),
              "ORIGINAL_LF_BODY_BYTES":len(body(original)),"RESTORED_CRLF_BODY_BYTES":len(body(restored)),
              "RESTORED_CRLF_PAIRS":3}
        with ExitStack() as stack:
            for key,value in pins.items():
                stack.enter_context(patch.object(rollback,key,value))
            self.assertEqual(rollback.release_metadata_digest(original),metadata(original))
            self.assertEqual(rollback.release_metadata_digest(restored),metadata(original))
            for changed in ({**restored,"body":restored["body"]+"x"},
                            {**restored,"body":restored["body"].replace("\r\n","\n",1)},
                            {**restored,"body":restored["body"]+"\r"},
                            {**restored,"name":"changed"}):
                self.assertNotEqual(rollback.release_metadata_digest(changed),metadata(original))
            raw_original=canonical(rollback.restoration_record(original))
            raw_restored=canonical(rollback.restoration_record(restored))
            self.assertEqual(rollback.restoration_record(restored)["body"],restored["body"])
            self.assertNotEqual(hashlib.sha256(raw_original).digest(),hashlib.sha256(raw_restored).digest())
            for key,value in (("RESTORED_CRLF_PAIRS",2),("RESTORED_CRLF_BODY_BYTES",999),
                              ("RESTORED_CRLF_BODY_SHA256","0"*64),("ORIGINAL_LF_BODY_SHA256","0"*64),
                              ("ORIGINAL_LF_BODY_BYTES",999),("OLD_RELEASE_METADATA_SHA256","0"*64)):
                with patch.object(rollback,key,value),self.assertRaises(ValueError):
                    rollback.release_metadata_digest(restored)

    def test_execution_job_distinct_owner_readiness_and_dispatch_gate(self):
        owner={"GITHUB_JOB":"execute_publication","PIXH_EXECUTE_PUBLICATION":"true",
               "PIXH_PUBLISH_READY":"true","GITHUB_ACTOR":"ojbkxc",
               "GITHUB_ACTOR_ID":"48278853","GITHUB_TRIGGERING_ACTOR":"ojbkxc",
               "GITHUB_RUN_ATTEMPT":"1"}
        driver.require_publication_job(owner,{"execute_publication":"true"})
        driver.require_publication_job({"GITHUB_JOB":"publish"},{"execute_publication":"true"})
        for key in owner:
            with self.subTest(key=key),self.assertRaises(ValueError):
                driver.require_publication_job({**owner,key:"wrong"},{"execute_publication":"true"})
        for value in (False,"false",None):
            with self.assertRaises(ValueError):
                driver.require_publication_job(owner,{"execute_publication":value})
        with self.assertRaises(ValueError):
            driver.require_publication_job({"GITHUB_JOB":"publish","PIXH_EXECUTE_PUBLICATION":"true"},
                                           {"execute_publication":"true"})


if __name__=="__main__":
    unittest.main()
