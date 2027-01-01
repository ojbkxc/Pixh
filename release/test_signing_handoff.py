import hashlib
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import signing_handoff as handoff

C = "a" * 40
CTX = {"sourceCommit":C, "sourceTree":"b"*40, "runId":"123", "runAttempt":"1",
       "overlaySha256":"c"*64}
EXT = dict(zip(handoff.TARGETS, ("exe","deb","dmg","dmg")))


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


class HandoffTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name).resolve()
        self.digests = {}
        self.records = {}
        for target in handoff.TARGETS:
            directory = self.root / target
            directory.mkdir()
            name = f"Pixh-1.0.1-{target}.{EXT[target]}"
            asset = directory / name
            receipt = directory / (target + ".receipt.json")
            asset.write_bytes(("synthetic asset " + target).encode())
            receipt.write_bytes(("synthetic product-system receipt " + target).encode())
            self.records[target] = (CTX, name, (asset.stat().st_size,sha(asset.read_bytes())),
                                    sha(receipt.read_bytes()))
            with patch.object(handoff, "validate_stage", side_effect=self.stage):
                result = handoff.write_handoff(platform=target, asset=asset, receipt=receipt,
                    out=directory / (target + ".handoff.json"), expected_source=C)
            self.digests[target] = result["handoffSha256"]
            self.assertIs(result["publicationAuthorized"], False)

    def stage(self, receipt, platform, expected_source, version="1.0.1"):
        self.assertEqual(version,"1.0.1")
        self.assertEqual(receipt.name, platform + ".receipt.json")
        self.assertEqual(expected_source, C)
        return self.records[platform]

    def verify(self):
        with patch.object(handoff, "validate_stage", side_effect=self.stage):
            return handoff.verify_unsigned_intake(root=self.root, trusted_digests=self.digests,
                                                 expected_source=C)

    def test_all_four_only_not_attested_or_published(self):
        result = self.verify()
        self.assertEqual([x["target"] for x in result["targets"]], list(handoff.TARGETS))
        for flag in ("trustedDigestOriginVerifiedHere","signaturesVerifiedHere","publicationAuthorized"):
            self.assertIs(result[flag], False)

    def test_missing_extra_or_duplicate_trusted_targets(self):
        original = self.digests.copy()
        self.digests.pop(handoff.TARGETS[0])
        with self.assertRaises(ValueError):
            self.verify()
        self.digests = original | {"new-target":"1"*64}
        with self.assertRaises(ValueError):
            self.verify()
        self.digests = original | {handoff.TARGETS[0]: original[handoff.TARGETS[1]]}
        with self.assertRaises(ValueError):
            self.verify()

    def test_mutated_manifest_cannot_supply_own_digest(self):
        target = handoff.TARGETS[0]
        file = self.root / target / (target + ".handoff.json")
        record = json.loads(file.read_bytes())
        record["assetSha256"] = "0"*64
        raw = handoff.canonical(record)
        file.write_bytes(raw)
        with self.assertRaises(ValueError):
            self.verify()
        self.digests[target] = sha(raw)
        # Even substituting digest, strict stage independently rejects changed fields.
        with self.assertRaises(ValueError):
            self.verify()

    def test_modified_asset_or_receipt_fails_despite_manifest(self):
        target = handoff.TARGETS[0]
        file = self.root / target / self.records[target][1]
        original = file.read_bytes()
        file.write_bytes(b"changed")
        with self.assertRaises(ValueError):
            self.verify()
        file.write_bytes(original)
        receipt = self.root / target / (target + ".receipt.json")
        receipt.write_bytes(b"changed")
        with self.assertRaises(ValueError):
            self.verify()

    def test_extra_file_or_stale_handoff_output(self):
        target = handoff.TARGETS[0]
        directory = self.root / target
        extra = directory / "unknown.bin"
        extra.write_bytes(b"extra")
        with self.assertRaises(ValueError):
            self.verify()
        extra.unlink()
        with patch.object(handoff, "validate_stage", side_effect=self.stage), self.assertRaises(OSError):
            handoff.write_handoff(platform=target, asset=directory / self.records[target][1],
                receipt=directory / (target + ".receipt.json"),
                out=directory / (target + ".handoff.json"), expected_source=C)

    def test_cross_run_cannot_mix_even_valid_local_stage(self):
        target = handoff.TARGETS[0]
        context, name, expected, receipt = self.records[target]
        self.records[target] = (context | {"runAttempt":"2"}, name, expected, receipt)
        directory = self.root / target
        file = directory / (target + ".handoff.json")
        record = json.loads(file.read_bytes())
        file.write_bytes(handoff.canonical(record | {"runAttempt":"2"}))
        self.digests[target] = sha(file.read_bytes())
        with self.assertRaisesRegex(ValueError, "cross-run"):
            self.verify()

    def signed_fixture(self):
        self.signer_sha, self.key_fp, self.verifier_sha = "d"*64, "e"*64, "f"*64
        self.proofs = {}
        for target in handoff.TARGETS:
            directory = self.root / target
            record = json.loads((directory / (target + ".handoff.json")).read_bytes())
            name = record["asset"]
            sig = ("synthetic fixture signature " + target).encode()
            (directory / (name + ".sig")).write_bytes(sig)
            proof = {"schema":"pixh-tauri-detached-signature-v1", "version":"1.0.1",
                "asset":name, "assetSha256":record["assetSha256"], "signatureSha256":sha(sig),
                "publicKeyFingerprint":self.key_fp, "verifierSha256":self.verifier_sha,
                "detachedSignatureVerified":True, "osCodeSigningVerified":False,
                "automaticUpdaterVerified":False, "publicationAuthorized":False}
            self.proofs[name] = proof
            receipt = {"schema":"pixh-private-detached-signing-v1", **CTX, "version":"1.0.1",
                "target":target, "stageReceiptSha256":record["stageReceiptSha256"],
                "asset":name, "assetBytes":record["assetBytes"], "assetSha256":record["assetSha256"],
                "signature":name+".sig", "signatureBytes":len(sig), "signatureSha256":sha(sig),
                "signerVersion":"2.12.1", "signerSha256":self.signer_sha,
                "verification":proof, "osCodeSigningVerified":False,
                "automaticUpdaterVerified":False,"publicationAuthorized":False}
            (directory / (target + ".signed.json")).write_bytes(handoff.canonical(receipt))

    def verify_signed(self, effect=None):
        import os
        def default(**kwargs):
            return self.proofs[kwargs["expected_basename"]]
        with patch.object(handoff, "validate_stage", side_effect=self.stage), \
                patch.object(handoff, "verify_detached_signature", side_effect=effect or default) as crypto, \
                patch.dict(os.environ, {}, clear=True):
            result = handoff.verify_signed_intake(root=self.root,
                trusted_digests=self.digests, expected_source=C, signer_sha256=self.signer_sha,
                public_key=self.root.parent / "synthetic-key", key_fingerprint=self.key_fp,
                verifier=self.root.parent / "synthetic-verifier", verifier_sha256=self.verifier_sha)
            self.assertEqual(crypto.call_count, 4)
            return result

    def test_signed_all_four_cryptographic_recheck_and_manifest(self):
        self.signed_fixture()
        result = self.verify_signed()
        self.assertEqual(result["schema"], "pixh-private-signed-set-v1")
        self.assertEqual(len(result["targets"]), 4)
        self.assertIs(result["detachedSignaturesVerified"], True)
        for flag in ("trustedDigestOriginVerifiedHere","publicationAuthorized",
                     "automaticUpdaterVerified","osCodeSigningVerified"):
            self.assertIs(result[flag], False)

    def test_signed_missing_receipt_signature_or_wrong_proof_fails(self):
        self.signed_fixture()
        target = handoff.TARGETS[0]
        directory = self.root / target
        receipt = directory / (target + ".signed.json")
        raw = receipt.read_bytes()
        receipt.unlink()
        with self.assertRaises(ValueError):
            self.verify_signed()
        receipt.write_bytes(raw)
        sig = directory / (self.records[target][1] + ".sig")
        sig_bytes = sig.read_bytes()
        sig.write_bytes(b"wrong")
        with self.assertRaises(ValueError):
            self.verify_signed()
        sig.write_bytes(sig_bytes)
        def reject(**kwargs):
            return self.proofs[kwargs["expected_basename"]] | {"assetSha256":"0"*64}
        with self.assertRaises(ValueError):
            self.verify_signed(effect=reject)

    def test_signed_aggregate_rejects_mutation_after_prior_verification(self):
        self.signed_fixture()
        count = 0
        def mutate(**kwargs):
            nonlocal count
            count += 1
            if count == 4:
                target = handoff.TARGETS[0]
                sig = self.root / target / (self.records[target][1] + ".sig")
                sig.write_bytes(b"changed after verification")
            return self.proofs[kwargs["expected_basename"]]
        with self.assertRaises(ValueError):
            self.verify_signed(effect=mutate)

    def test_aggregate_forbids_signing_environment(self):
        import os
        self.signed_fixture()
        with patch.dict(os.environ, {"TAURI_SIGNING_PRIVATE_KEY":"placeholder"}, clear=True), \
                self.assertRaises(ValueError):
            handoff.verify_signed_intake(root=self.root, trusted_digests=self.digests,
                expected_source=C, signer_sha256=self.signer_sha,
                public_key=self.root.parent / "synthetic-key", key_fingerprint=self.key_fp,
                verifier=self.root.parent / "synthetic-verifier", verifier_sha256=self.verifier_sha)


if __name__ == "__main__":
    unittest.main()
