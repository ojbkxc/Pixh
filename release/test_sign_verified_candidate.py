import base64
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import Mock, patch

import sign_verified_candidate as signer


def sha(data):
    return hashlib.sha256(data).hexdigest()


class SignerTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        root = Path(self.tmp.name).resolve()
        self.asset = root / "Pixh-1.0.1-linux-x64.deb"
        self.asset.write_bytes(b"synthetic installer")
        self.receipt = root / "linux-x64.receipt.json"
        self.receipt.write_bytes(b"synthetic strict receipt fixture")
        self.cli = root / "cargo-tauri"
        self.cli.write_bytes(b"synthetic signer executable")
        self.verifier = root / "minisign"
        self.verifier.write_bytes(b"synthetic verifier executable")
        self.public = root / "public.key"
        pub = b"Ed" + b"x" * 40
        self.public.write_bytes(base64.b64encode(
            b"untrusted comment: synthetic key\n" + base64.b64encode(pub) + b"\n"))
        self.context = {"sourceCommit": "a" * 40, "sourceTree": "b" * 40,
                        "runId": "12", "runAttempt": "1", "overlaySha256": "c" * 64}
        self.expected = (self.asset.stat().st_size, sha(self.asset.read_bytes()))
        self.receipt_hash = sha(self.receipt.read_bytes())
        self.args = dict(asset=self.asset, receipt_path=self.receipt,
                         platform="linux-x64", expected_source=self.context["sourceCommit"],
                         signer=self.cli, signer_sha256=sha(self.cli.read_bytes()),
                         public_key=self.public, key_fingerprint=sha(pub),
                         verifier=self.verifier, verifier_sha256=sha(self.verifier.read_bytes()))
        self.sig_bytes = b"synthetic detached signature; not cryptographic evidence"
        self.dest = self.asset.with_name(self.asset.name + ".sig")
        self.env = {signer.KEY: "synthetic-private-key-placeholder",
                    signer.PASSWORD: "synthetic-password-placeholder",
                    "GH_TOKEN": "synthetic-unrelated-token", "OTHER_SECRET": "synthetic-other-secret"}
        self.proof = {"schema":"pixh-tauri-detached-signature-v1", "asset":self.asset.name,
                      "version":"1.0.1", "assetSha256":self.expected[1],
                      "signatureSha256":sha(self.sig_bytes),
                      "publicKeyFingerprint":self.args["key_fingerprint"],
                      "verifierSha256":self.args["verifier_sha256"],
                      "verifierVersion":"0.12",
                      "trustedComment":"timestamp:123\tfile:" + self.asset.name + "\tversion:1.0.1",
                      "detachedSignatureVerified":True, "osCodeSigningVerified":False,
                      "automaticUpdaterVerified":False, "publicationAuthorized":False}

    def stage(self, *args, **kwargs):
        self.assertNotIn(signer.KEY, os.environ)
        self.assertNotIn(signer.PASSWORD, os.environ)
        return self.context, self.asset.name, self.expected, self.receipt_hash

    def child(self, argv, **kwargs):
        self.assertNotIn(signer.KEY, os.environ)
        self.assertNotIn(signer.PASSWORD, os.environ)
        self.assertEqual(kwargs["stdin"], subprocess.DEVNULL)
        for secret in self.env.values():
            self.assertNotIn(secret, argv)
        env = kwargs["env"]
        self.assertNotIn("GH_TOKEN", env)
        self.assertNotIn("OTHER_SECRET", env)
        if argv[-1] == "--version":
            self.assertEqual(argv, [str(self.cli), "tauri", "--version"])
            self.assertNotIn(signer.KEY, env)
            return subprocess.CompletedProcess(argv, 0, b"tauri-cli 2.12.1\n", b"")
        self.assertEqual(argv[1:6], ["tauri", "signer", "sign", "--app-version", "1.0.1"])
        self.assertEqual(env[signer.KEY], self.env[signer.KEY])
        self.assertEqual(env[signer.PASSWORD], self.env[signer.PASSWORD])
        self.assertEqual(kwargs["stdout"], subprocess.DEVNULL)
        self.assertEqual(kwargs["stderr"], subprocess.DEVNULL)
        staged = Path(argv[-1])
        self.assertNotEqual(staged, self.asset)
        self.assertEqual(staged.read_bytes(), self.asset.read_bytes())
        staged.with_name(staged.name + ".sig").write_bytes(self.sig_bytes)
        return subprocess.CompletedProcess(argv, 0)

    def verify(self, **kwargs):
        for key in self.env:
            self.assertNotIn(key, os.environ)
        self.assertEqual(kwargs["expected_asset_sha256"], self.expected[1])
        self.assertEqual(kwargs["expected_key_fingerprint"], self.args["key_fingerprint"])
        self.assertEqual(kwargs["expected_verifier_sha256"], self.args["verifier_sha256"])
        self.assertEqual(kwargs["signature"].read_bytes(), self.sig_bytes)
        return self.proof

    def perform(self, *, env=None, args=None, child=None, verify=None, stage=None):
        with patch.dict(os.environ, self.env if env is None else env, clear=True), \
                patch.object(signer, "validate_stage", side_effect=stage or self.stage), \
                patch.object(signer.subprocess, "run", side_effect=child or self.child), \
                patch.object(signer, "verify_detached_signature", side_effect=verify or self.verify):
            return signer.sign_verified_candidate(**(args or self.args))

    def test_exact_detached_local_sidecar_only(self):
        result = self.perform()
        self.assertEqual(self.dest.read_bytes(), self.sig_bytes)
        self.assertEqual(sha(self.asset.read_bytes()), self.expected[1])
        self.assertEqual(result["assetSha256"], self.expected[1])
        self.assertEqual(result["signatureSha256"], sha(self.sig_bytes))
        self.assertEqual(result["stageReceiptSha256"], self.receipt_hash)
        for flag in ("publicationAuthorized", "osCodeSigningVerified", "automaticUpdaterVerified"):
            self.assertIs(result[flag], False)
        for secret in self.env.values():
            self.assertNotIn(secret, json.dumps(result))

    def test_missing_key_or_path_mode_fails_without_child(self):
        for env in ({}, {signer.KEY: "fixture"}, self.env | {"TAURI_SIGNING_PRIVATE_KEY_PATH": "fixture"},
                    self.env | {"tauri_signing_private_key": "fixture"}):
            with self.subTest(env=tuple(env)), patch.dict(os.environ, env, clear=True), \
                    patch.object(signer.subprocess, "run") as child:
                with self.assertRaises(ValueError):
                    signer.sign_verified_candidate(**self.args)
                child.assert_not_called()
        self.assertFalse(self.dest.exists())

    def test_invalid_stage_and_wrong_tool_key_or_asset_fail_before_children(self):
        def fail_stage(*args):
            raise ValueError("synthetic invalid stage")
        with self.assertRaises(ValueError):
            self.perform(stage=fail_stage)
        for changes in ({"signer_sha256": "0"*64}, {"verifier_sha256":"0"*64},
                        {"key_fingerprint":"0"*64}, {"asset": self.receipt}):
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                self.perform(args=self.args | changes)
        self.assertFalse(self.dest.exists())

    def test_existing_output_not_overwritten(self):
        self.dest.write_bytes(b"already here")
        with self.assertRaises(ValueError):
            self.perform()
        self.assertEqual(self.dest.read_bytes(), b"already here")

    def test_signer_failure_or_mutation_never_writes_sidecar(self):
        def fail(argv, **kwargs):
            if argv[-1] == "--version":
                return self.child(argv, **kwargs)
            return subprocess.CompletedProcess(argv, 1)
        with self.assertRaises(ValueError):
            self.perform(child=fail)
        def mutate(argv, **kwargs):
            result = self.child(argv, **kwargs)
            if argv[-1] != "--version":
                Path(argv[-1]).write_bytes(b"corrupted copy")
            return result
        with self.assertRaises(ValueError):
            self.perform(child=mutate)
        self.assertFalse(self.dest.exists())
        self.assertEqual(sha(self.asset.read_bytes()), self.expected[1])

    def test_verifier_failure_wrong_receipt_or_changed_stage_no_output(self):
        def wrong(**kwargs):
            return self.proof | {"signatureSha256": "0"*64}
        with self.assertRaises(ValueError):
            self.perform(verify=wrong)
        def reject(**kwargs):
            raise ValueError("synthetic cryptographic rejection")
        with self.assertRaises(ValueError):
            self.perform(verify=reject)
        def stale(**kwargs):
            self.receipt.write_bytes(b"changed receipt")
            return self.proof
        with self.assertRaises(ValueError):
            self.perform(verify=stale)
        self.assertFalse(self.dest.exists())

    def test_cli_failure_message_does_not_echo_exception(self):
        with patch.object(signer, "sign_verified_candidate",
                          side_effect=RuntimeError("synthetic sensitive child diagnostics")), \
                patch("sys.argv", ["signer"] + [x for k,v in self.args.items()
                          for x in ("--" + k.replace("_", "-"), str(v))]), \
                patch("sys.stderr", new_callable=__import__("io").StringIO) as err:
            self.assertEqual(signer.main(), 1)
            self.assertNotIn("sensitive", err.getvalue())

    def test_stage_requires_exact_product_system_wrapper_and_context(self):
        # Directly exercise the helper's integration contract; existing
        # exporter validator has its own real tests.
        from types import SimpleNamespace
        from unittest.mock import Mock
        fake = SimpleNamespace(
            PRODUCT_RECEIPT_SCOPE="same-workflow-product-installed-receipts-not-attestation",
            load_identity=Mock(return_value={"version":"1.0.1"}),
            trusted_product_context=Mock(return_value=self.context),
            validate_product_installed=Mock(return_value=(self.asset.name,*self.expected)))
        valid = {"scope":fake.PRODUCT_RECEIPT_SCOPE, "candidateReceipt":{"candidate":"fixture"},
                 "systemReceipt":{"system":"fixture"}}
        with patch.dict(__import__("sys").modules, {"export_unsigned_release":fake}):
            self.receipt.write_text(json.dumps(valid))
            self.assertEqual(signer.validate_stage(self.receipt,"linux-x64",self.context["sourceCommit"])[2], self.expected)
            fake.validate_product_installed.assert_called_once_with(
                {"version":"1.0.1"}, valid["candidateReceipt"], valid["systemReceipt"],
                "linux-x64", self.context)
            for obj in ({"candidateReceipt":{}}, valid | {"extra":True}, valid | {"scope":"legacy"}):
                self.receipt.write_text(json.dumps(obj))
                with self.assertRaises(ValueError):
                    signer.validate_stage(self.receipt,"linux-x64",self.context["sourceCommit"])
            self.receipt.write_text(json.dumps(valid))
            with self.assertRaises(ValueError):
                signer.validate_stage(self.receipt,"linux-x64","9"*40)


if __name__ == "__main__":
    unittest.main()
