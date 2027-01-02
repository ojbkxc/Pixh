"""Synthetic stage and encrypted producer tests. No network, real keys or upload."""
from contextlib import redirect_stdout
import copy
import io
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import reset_encrypted_target as producer
import reset_candidate_selection as selection
import reset_candidate_policy as policy
import export_unsigned_release as exporter
import test_reset_product_wiring as fixtures
from test_reset_candidate_selection import test_context

# Reuse the actual temp-Git fixture builder without re-registering its tests.
class Tests(unittest.TestCase):
    def setUp(self):
        self.fixture=fixtures.ResetWiringTests()
        self.fixture.setUp()
        self.addCleanup(self.fixture.doCleanups)
        self.root=self.fixture.root
        self.ctx={"sourceCommit":self.fixture.source,"sourceTree":self.fixture.tree,
                  "runId":"123","runAttempt":"2","overlaySha256":policy.sha(self.fixture.raw),
                  "target":"linux-x64","intent":policy.INTENT,"version":"1.0.1",
                  "baselineSha256":self.fixture.env["PIXH_RESET_BASELINE_SHA256"],
                  "recipientSha256":policy.sha(b"synthetic recipient")}
        self.env={**self.fixture.env,"PIXH_HANDOFF_TRANSFER_READY":"true",
                  "PIXH_HANDOFF_RECIPIENT":"synthetic recipient","GITHUB_OUTPUT":str(self.root/"output")}
        self.env["PIXH_HANDOFF_RECIPIENT_SHA256"]=self.ctx["recipientSha256"]
        self.fullctx={**self.ctx,"features":"native-team-product,tauri/custom-protocol"}
        c,s=self.fixture.make_receipts("linux-x64",self.ctx)
        self.candidate,self.system=c,s
        self.asset_dir=self.root/"staged-assets";self.asset_dir.mkdir()
        self.receipt_dir=self.root/"staged-receipts";self.receipt_dir.mkdir()
        self.asset=self.asset_dir/exporter.canonical_asset_name(self.fixture.identity,"linux-x64")
        self.asset.write_bytes(b"fixture")
        self.receipt=self.receipt_dir/"linux-x64.receipt.json"
        self.write_receipt()

    def write_receipt(self,scope=exporter.RESET_PRODUCT_RECEIPT_SCOPE):
        self.receipt.write_bytes(policy.canonical({"scope":scope,"candidateReceipt":self.candidate,
                                                  "systemReceipt":self.system}))

    def fake_encrypt(self,*,files,ciphertext,recipient,recipient_sha256,age,age_sha256,limit):
        self.assertEqual(set(files),{self.asset.name,self.receipt.name,"linux-x64.handoff.json"})
        handoff=json.loads(files["linux-x64.handoff.json"].read_bytes())
        self.assertEqual(handoff["schema"],producer.HANDOFF)
        self.assertEqual(handoff["intent"],policy.INTENT)
        self.assertFalse(handoff["publicationAuthorized"])
        # Synthetic bytes only: crypto proof is not claimed by this fixture.
        ciphertext.write_bytes(b"age-encryption.org/v1\n"+b"synthetic")
        return producer.digest(ciphertext,producer.MAX_TARGET+producer.EXTRA_CIPHER)

    def test_stage_proof_and_encryption_record_bound_to_exact_context(self):
        # Test downstream structural/crypto adapter mocks independently of the closed gate.
        with patch('team_execution_acceptance.require_full_acceptance'):
            self.check_stage_proof_and_encryption_record_bound_to_exact_context()

    def check_stage_proof_and_encryption_record_bound_to_exact_context(self):
        with patch.dict(os.environ,self.env,clear=True), \
             patch.object(producer,"trusted_product_context",return_value=self.ctx), \
             patch.object(producer,"load_identity",return_value=self.fixture.identity), \
             patch.object(producer,"download_archive") as archive, \
             patch.object(producer,"extract_tools",return_value=(self.root/"age",self.root/"age-inspect")), \
             patch.object(producer,"check_age"),patch.object(producer,"inspect_ciphertext"), \
             patch.object(producer,"encrypt_files",side_effect=self.fake_encrypt) as encrypt, \
             redirect_stdout(io.StringIO()) as out:
            result=producer.encrypt(self.env)
            self.assertEqual(archive.call_count,1);self.assertEqual(encrypt.call_count,1)
            self.assertEqual(result["schema"],selection.ENVELOPE)
            self.assertEqual(result["stageReceiptSha256"],policy.sha(self.receipt.read_bytes()))
            self.assertEqual(result["nativeSha256"],"e"*64)
            self.assertEqual(result["runAttempt"],"2")
            self.assertIn(producer.TARGET_MARKER,out.getvalue())
            proof=self.root/"pixh-reset-encrypted-envelope.json"
            self.assertEqual(proof.read_bytes(),policy.canonical(result))
            env={**self.env,"PIXH_ENVELOPE_SHA256":policy.sha(proof.read_bytes()),
                 "PIXH_ARTIFACT_ID":"987","PIXH_ARTIFACT_DIGEST":"sha256:"+"f"*64,
                 "PIXH_ARTIFACT_NAME":"pixh-reset-encrypted-v1.0.1-123-2-linux-x64"}
            record=producer.record_artifact(env)
            self.assertEqual(record["schema"],selection.ARTIFACT)
            self.assertEqual(record["artifactId"],987)
            self.assertIn(producer.ARTIFACT_MARKER,out.getvalue())
            env["PIXH_ARTIFACT_NAME"]="pixh-encrypted-v1.0.1-123-2-linux-x64"
            with self.assertRaises(ValueError):producer.record_artifact(env)
            env["PIXH_ARTIFACT_NAME"]="pixh-reset-encrypted-v1.0.1-123-2-linux-x64"
            self.asset.write_bytes(b"changed")
            with self.assertRaises(ValueError):producer.record_artifact(env)

    def test_startup_only_handoff_refused_before_download_or_encryption(self):
        with patch.dict(os.environ,self.env,clear=True), \
             patch.object(producer,'trusted_product_context',return_value=self.ctx), \
             patch.object(producer,'load_identity',return_value=self.fixture.identity), \
             patch.object(producer,'download_archive') as download, \
             patch.object(producer,'encrypt_files') as encrypt:
            with self.assertRaisesRegex(ValueError,'team-execution-acceptance-'):
                producer.encrypt(self.env)
            download.assert_not_called();encrypt.assert_not_called()
            self.assertFalse((self.root/'pixh-reset-encrypted-output').exists())
            self.assertFalse((self.root/'pixh-reset-encrypted-envelope.json').exists())

    def test_wrong_receipt_mode_or_replayed_inputs_fail_before_encryption(self):
        # Preserve the existing distinct negative checks independent of the full gate.
        with patch('team_execution_acceptance.require_full_acceptance'):
            self.check_wrong_receipt_mode_or_replayed_inputs_fail_before_encryption()

    def check_wrong_receipt_mode_or_replayed_inputs_fail_before_encryption(self):
        for variant in ("legacy","source","native","asset","secret"):
            with self.subTest(variant=variant):
                old=copy.deepcopy(self.candidate)
                old_asset=self.asset.read_bytes()
                scope=exporter.RESET_PRODUCT_RECEIPT_SCOPE
                env=self.env.copy()
                if variant=="legacy":scope=exporter.PRODUCT_RECEIPT_SCOPE
                elif variant=="source":self.candidate["candidate"]["sourceCommit"]="f"*40
                elif variant=="native":self.candidate["nativeProductBuild"]["features"]="native-model-runtime,tauri/custom-protocol"
                elif variant=="asset":self.asset.write_bytes(b"other")
                else:env["TAURI_SIGNING_PRIVATE_KEY"]="synthetic"
                self.write_receipt(scope)
                with patch.dict(os.environ,env,clear=True),patch.object(producer,"trusted_product_context",return_value=self.ctx), \
                     patch.object(producer,"load_identity",return_value=self.fixture.identity), \
                     patch.object(producer,"download_archive") as net:
                    with self.assertRaises(ValueError):producer.encrypt(env)
                    net.assert_not_called()
                self.candidate=old;self.asset.write_bytes(old_asset);self.write_receipt()


if __name__=="__main__":
    unittest.main()
