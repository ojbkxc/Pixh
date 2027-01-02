"""Synthetic exact reset stage/signature proofs; no real cryptography or key."""
import copy
import json
import os
from pathlib import Path
import unittest
from unittest.mock import patch

import reset_signing_proof as gate
import reset_candidate_policy as p
import reset_candidate_selection as select
import reset_encrypted_target as producer
import export_unsigned_release as exporter
import test_reset_product_wiring as fixture

SIGNER="1"*64
KEY="2"*64
VERIFIER="3"*64


class Tests(unittest.TestCase):
    def setUp(self):
        self.f=fixture.ResetWiringTests();self.f.setUp();self.addCleanup(self.f.doCleanups)
        self.root=self.f.root;self.intake=self.root/"intake";self.intake.mkdir()
        self.selection=self.root/"selection.json";self.baseline=self.root/"baseline.json"
        self.baseline.write_bytes(p.canonical(p.pinned_baseline()))
        self.selected={"schema":select.SCHEMA,"repositoryId":p.REPO_ID,"workflow":p.WORKFLOW_PATH,
            "sourceCommit":self.f.source,"sourceTree":self.f.tree,"overlaySha256":p.sha(self.f.raw),
            "runId":"123","baselineSha256":p.sha(self.baseline.read_bytes()),"recipientSha256":"d"*64,
            "intent":p.INTENT,"version":p.VERSION,"features":"native-team-product,tauri/custom-protocol",
            "initialVerifyJobId":100,"targets":[],"ciphertextBytesVerifiedHere":False,"publicationAuthorized":False}
        self.verifications={}
        for i,target in enumerate(sorted(select.RUNNERS)):
            attempt="2" if target=="macos-x64" else "1"
            ctx={k:self.selected[k] for k in ("sourceCommit","sourceTree","runId","overlaySha256","intent",
                     "version","baselineSha256","recipientSha256")}
            ctx.update(runAttempt=attempt,target=target)
            d=self.intake/target;d.mkdir()
            payload=b"fixture:"+target.encode()
            asset=d/exporter.canonical_asset_name(self.f.identity,target);asset.write_bytes(payload)
            c,s=self.f.make_receipts(target,ctx,payload)
            receipt=d/(target+".receipt.json")
            receipt.write_bytes(p.canonical({"scope":exporter.RESET_PRODUCT_RECEIPT_SCOPE,
                 "candidateReceipt":c,"systemReceipt":s}))
            # Construct synthetic downstream fixtures only; never a production receipt.
            with patch("team_execution_acceptance.require_full_acceptance"):
                h=producer.make_handoff({**ctx,"features":self.selected["features"]},asset,receipt,identity=self.f.identity)
            raw=p.canonical(h);(d/(target+".handoff.json")).write_bytes(raw)
            self.selected["targets"].append({"target":target,"runAttempt":attempt,"jobId":110+i,
                 "envelopeStep":5,"recordStep":7,"artifactId":210+i,
                 "artifactName":f"pixh-reset-encrypted-v1.0.1-123-{attempt}-{target}",
                 "artifactBytes":2000,"artifactSha256":"a"*64,"envelopeSha256":"b"*64,
                 "handoffSha256":p.sha(raw),"stageReceiptSha256":h["stageReceiptSha256"],
                 "assetSha256":h["assetSha256"],"assetBytes":h["assetBytes"],"nativeSha256":h["nativeSha256"],
                 "ciphertextSha256":"c"*64,"ciphertextBytes":1500,"ageSha256":select.AGE_PINS[target],
                 "expiresAt":"2027-01-03T00:00:00Z"})
        self.write_selection()

    def write_selection(self):
        raw=p.canonical(self.selected);self.selection.write_bytes(raw)
        collection=self.root/"collection.json"
        collection.write_bytes(p.canonical({"schema":"pixh-reset-ciphertext-collection-v1",
                 "selectionSha256":p.sha(raw),"planSha256":"f"*64,"ciphertextCount":4,
                 "ciphertextBytesVerified":True,"decrypted":False,"signed":False,"publicationAuthorized":False}))
        self.kw={"intake":self.intake,"selection_path":self.selection,"expected_selection_sha":p.sha(raw),
                 "baseline_path":self.baseline,"expected_baseline_sha":p.sha(self.baseline.read_bytes()),
                 "collection_receipt_path":collection,"expected_collection_sha":p.sha(collection.read_bytes()),
                 "source_root":self.root}

    def stage_synthetic_signatures(self):
        for row in self.selected["targets"]:
            target=row["target"];d=self.intake/target
            h=json.loads((d/(target+".handoff.json")).read_bytes());name=h["asset"]
            raw=b"synthetic signature:"+target.encode();(d/(name+".sig")).write_bytes(raw)
            proof={"schema":"pixh-tauri-detached-signature-v1","asset":name,"version":"1.0.1",
                "assetSha256":h["assetSha256"],"signatureSha256":p.sha(raw),"publicKeyFingerprint":KEY,
                "verifierVersion":"0.12","verifierSha256":VERIFIER,
                "trustedComment":"timestamp:123\tfile:"+name+"\tversion:1.0.1",
                "detachedSignatureVerified":True,"osCodeSigningVerified":False,
                "automaticUpdaterVerified":False,"publicationAuthorized":False}
            self.verifications[name]=proof
            rec=gate.expected_signed_receipt(selected=self.selected,row=row,handoff=h,
                selection_sha=self.kw["expected_selection_sha"],collection_sha=self.kw["expected_collection_sha"],signer_sha=SIGNER,key_fingerprint=KEY,
                verifier_sha=VERIFIER,signature_bytes=len(raw),signature_sha=p.sha(raw),proof=proof)
            (d/(target+".signed.json")).write_bytes(p.canonical(rec))
        self.signed_kw={**self.kw,"signer_sha256":SIGNER,"public_key":self.root/"synthetic-pub",
                        "key_fingerprint":KEY,"verifier":self.root/"synthetic-verifier",
                        "verifier_sha256":VERIFIER}

    def synthetic_verify(self,**kwargs):
        self.assertEqual(kwargs["version"],"1.0.1")
        self.assertNotIn("TAURI_SIGNING_PRIVATE_KEY",os.environ)
        self.assertEqual(kwargs["expected_key_fingerprint"],KEY)
        return copy.deepcopy(self.verifications[kwargs["expected_basename"]])

    def test_startup_only_intake_refused_before_signature_verification(self):
        with self.assertRaisesRegex(ValueError,'team-execution-acceptance-'):
            gate.verify_unsigned_intake(**self.kw)
        self.stage_synthetic_signatures()
        with patch.object(gate,'verify_detached_signature') as verify:
            with self.assertRaisesRegex(ValueError,'team-execution-acceptance-'):
                gate.verify_signed_intake(**self.signed_kw)
            verify.assert_not_called()

    def test_unsigned_intake_binds_mixed_attempts_and_both_backups(self):
        # Structural proof fixture only; full native acceptance remains unavailable.
        with patch("team_execution_acceptance.require_full_acceptance"):
            self.check_unsigned_intake_binds_mixed_attempts_and_both_backups()

    def check_unsigned_intake_binds_mixed_attempts_and_both_backups(self):
        r=gate.verify_unsigned_intake(**self.kw)
        self.assertEqual(len(r["targets"]),4)
        self.assertEqual([h["runAttempt"] for h in r["targets"] if h["target"]=="macos-x64"],["2"])
        self.assertEqual([b["releaseId"] for b in r["backupBindings"]],[505612377,506660190])
        self.assertFalse(r["backupBytesVerifiedHere"])
        self.assertEqual(r["collectionReceiptSha256"],self.kw["expected_collection_sha"])
        self.assertFalse(r["signatureVerificationPerformedHere"])
        self.assertFalse(r["publicationAuthorized"])
        self.assertTrue(r["installedReceiptsBound"])

    def test_wrong_stage_source_receipt_or_backup_refused(self):
        # Structural proof fixture only; full native acceptance remains unavailable.
        with patch("team_execution_acceptance.require_full_acceptance"):
            self.check_wrong_stage_source_receipt_or_backup_refused()

    def check_wrong_stage_source_receipt_or_backup_refused(self):
        d=self.intake/"linux-x64";stage=d/"linux-x64.receipt.json";raw=stage.read_bytes()
        obj=json.loads(raw);obj["scope"]=exporter.PRODUCT_RECEIPT_SCOPE
        stage.write_bytes(p.canonical(obj))
        with self.assertRaises(ValueError):gate.verify_unsigned_intake(**self.kw)
        stage.write_bytes(raw)
        backup=self.baseline.read_bytes();b=json.loads(backup);b["releases"][0]["backupArchiveSha256"]="f"*64
        self.baseline.write_bytes(p.canonical(b))
        with self.assertRaises(ValueError):gate.verify_unsigned_intake(**{**self.kw,"expected_baseline_sha":p.sha(self.baseline.read_bytes())})
        self.baseline.write_bytes(backup)
        collection=self.kw["collection_receipt_path"];craw=collection.read_bytes();c=json.loads(craw)
        c["selectionSha256"]="f"*64;collection.write_bytes(p.canonical(c))
        with self.assertRaises(ValueError):gate.verify_unsigned_intake(**{**self.kw,"expected_collection_sha":p.sha(collection.read_bytes())})
        collection.write_bytes(craw)
        self.selected["targets"][0]["runAttempt"]="3";self.write_selection()
        with self.assertRaises(ValueError):gate.verify_unsigned_intake(**self.kw)

    def test_signed_set_exact_local_bytes_and_independent_readback(self):
        # Structural proof fixture only; full native acceptance remains unavailable.
        with patch("team_execution_acceptance.require_full_acceptance"):
            self.check_signed_set_exact_local_bytes_and_independent_readback()

    def check_signed_set_exact_local_bytes_and_independent_readback(self):
        self.stage_synthetic_signatures()
        with patch.object(gate,"verify_detached_signature",side_effect=self.synthetic_verify) as verify:
            manifest,checksum=gate.verify_signed_intake(**self.signed_kw);m=json.loads(manifest)
            self.assertEqual(verify.call_count,4);self.assertEqual(len(checksum.splitlines()),8)
            self.assertEqual(m["checksum"]["sha256"],p.sha(checksum))
            self.assertEqual(len(m["targets"]),4);self.assertEqual(len(m["backupBindings"]),2)
            self.assertTrue(m["detachedSignaturesVerified"]);self.assertFalse(m["publicationAuthorized"])
            approved=self.root/"signed-approved.json";approved.write_bytes(manifest)
            sums=self.root/"SHA256SUMS.txt";sums.write_bytes(checksum)
            result=gate.verify_final_set(approved_signed_set=approved,expected_signed_set_sha=p.sha(manifest),
                       checksum_file=sums,**self.signed_kw)
            self.assertEqual(verify.call_count,8);self.assertEqual(result["assetCount"],9)
            self.assertFalse(result["publicationAuthorized"])
            sums.write_bytes(b"changed")
            with self.assertRaisesRegex(ValueError,"final-set-readback"):
                gate.verify_final_set(approved_signed_set=approved,expected_signed_set_sha=p.sha(manifest),
                                      checksum_file=sums,**self.signed_kw)

    def test_signed_wrong_receipt_signature_or_key_never_positive(self):
        # Structural proof fixture only; full native acceptance remains unavailable.
        with patch("team_execution_acceptance.require_full_acceptance"):
            self.check_signed_wrong_receipt_signature_or_key_never_positive()

    def check_signed_wrong_receipt_signature_or_key_never_positive(self):
        self.stage_synthetic_signatures()
        d=self.intake/"macos-x64";receipt=d/"macos-x64.signed.json";raw=receipt.read_bytes()
        with patch.object(gate,"verify_detached_signature",side_effect=self.synthetic_verify):
            for k,v in (("runAttempt","1"),("baselineSha256","0"*64),("selectionSha256","0"*64),
                        ("nativeSha256","0"*64),("signerSha256","0"*64),("publicationAuthorized",True)):
                obj=json.loads(raw);obj[k]=v;receipt.write_bytes(p.canonical(obj))
                with self.subTest(k=k),self.assertRaises(ValueError):gate.verify_signed_intake(**self.signed_kw)
            receipt.write_bytes(raw)
            with patch.dict(os.environ,{"TAURI_SIGNING_PRIVATE_KEY":"synthetic"}):
                with self.assertRaises(ValueError):gate.verify_signed_intake(**self.signed_kw)


if __name__=="__main__":unittest.main()
