"""Structural tests only. The patched subprocess is NOT a crypto verifier."""
import base64
import hashlib
from pathlib import Path
import subprocess
import unittest
from unittest.mock import patch, MagicMock

import verify_detached_signature as v

KEY = b"Ed" + b"k" * 40
PUBLIC = base64.b64encode(b"untrusted comment: minisign public key\n" +
                          base64.b64encode(KEY) + b"\n")
NAME = "Pixh_1.0.1_x64-setup.exe"
COMMENT = f"timestamp:1798776000\tfile:{NAME}\tversion:1.0.1".encode()
DIGEST = "a" * 64
VERIFIER_DIGEST = "b" * 64


def envelope(comment=COMMENT, alg=b"ED"):
    return base64.b64encode(
        b"untrusted comment: signature from tauri secret key\n" +
        base64.b64encode(alg + b"s" * 72) +
        b"\ntrusted comment: " + comment + b"\n" +
        base64.b64encode(b"g" * 64) + b"\n")


class DetachedTests(unittest.TestCase):
    def call(self, signature=envelope(), public=PUBLIC, rc=0, stdout=COMMENT + b"\n",
             stderr=b"", expected_digest=DIGEST, digest_after=DIGEST,
             version_stdout=b"minisign 0.12\n", **kw):
        self.asset = Path("/owned-stage") / NAME
        self.signature = self.asset.with_name(NAME + ".sig")
        self.key = Path("/owned-stage/public")
        self.verifier = Path("/trusted/minisign")
        with patch.object(v, "_digest", side_effect=[DIGEST, VERIFIER_DIGEST,
                                                      digest_after, VERIFIER_DIGEST]), \
             patch.object(v, "_read_small", side_effect=[signature, public, signature, public]), \
             patch.object(v.tempfile, "TemporaryDirectory") as tmp, \
             patch.object(Path, "write_bytes"), \
             patch.object(v.subprocess, "run", side_effect=[subprocess.CompletedProcess(
                 [], 0, version_stdout, b""), subprocess.CompletedProcess([], rc, stdout, stderr)]) as run:
            tmp.return_value.__enter__.return_value = "/owned-scratch"
            args = dict(asset=self.asset, signature=self.signature, public_key=self.key,
                        verifier=self.verifier, expected_basename=NAME,
                        expected_asset_sha256=expected_digest,
                        expected_key_fingerprint=hashlib.sha256(KEY).hexdigest(),
                        expected_verifier_sha256=VERIFIER_DIGEST)
            args.update(kw)
            try:
                return v.verify_detached_signature(**args)
            finally:
                self.invocation = run.call_args

    def test_structural_receipt_with_mocked_crypto_only(self):
        receipt = self.call()
        self.assertTrue(receipt["detachedSignatureVerified"])
        self.assertFalse(receipt["osCodeSigningVerified"])
        self.assertFalse(receipt["automaticUpdaterVerified"])
        self.assertFalse(receipt["publicationAuthorized"])
        self.assertEqual(receipt["assetSha256"], DIGEST)
        self.assertEqual(self.invocation.args[0], ["/trusted/minisign", "-Vm",
            "/owned-stage/" + NAME, "-x", "/owned-scratch/detached.minisig",
            "-P", base64.b64encode(KEY).decode(), "-Q"])

    def test_windows_newline_supported(self):
        self.call(stdout=COMMENT + b"\r\n")

    def test_wrong_key_rejected_before_verification(self):
        with self.assertRaises(v.VerificationError):
            self.call(expected_key_fingerprint="c"*64)
        self.assertIsNone(self.invocation)

    def test_wrong_asset_digest_rejected_before_verification(self):
        with self.assertRaises(v.VerificationError):
            self.call(expected_digest="c"*64)
        self.assertIsNone(self.invocation)

    def test_wrong_verifier_digest_rejected_before_verification(self):
        with self.assertRaises(v.VerificationError):
            self.call(expected_verifier_sha256="c"*64)
        self.assertIsNone(self.invocation)

    def test_wrong_name_version_and_missing_or_duplicate_fields(self):
        for comment in [COMMENT.replace(NAME.encode(), b"Other.exe"),
                        COMMENT.replace(b"1.0.1", b"1.0.2"),
                        COMMENT + b"\tversion:1.0.1",
                        COMMENT.replace(b"\tversion:1.0.1", b""),
                        b"timestamp:0\tfile:" + NAME.encode() + b"\tversion:1.0.1"]:
            with self.subTest(comment=comment), self.assertRaises(v.VerificationError):
                self.call(signature=envelope(comment))
            self.assertIsNone(self.invocation)

    def test_malformed_or_legacy_envelope(self):
        for signature in [b"!!!", envelope() + b"\n", envelope(alg=b"Ed"),
                          base64.b64encode(base64.b64decode(envelope()) + b"junk"),
                          envelope().rstrip(b"=")]:
            if signature == envelope():
                continue
            with self.subTest(signature=signature), self.assertRaises(v.VerificationError):
                self.call(signature=signature)

    def test_wrong_verifier_version_rejected_before_crypto(self):
        with self.assertRaises(v.VerificationError):
            self.call(version_stdout=b"minisign 0.11\n")
        self.assertEqual(self.invocation.args[0], ["/trusted/minisign", "-v"])

    def test_crypto_exit_not_sufficient(self):
        for rc, stdout, stderr in [(1, COMMENT+b"\n", b""), (0,b"",b""),
                (0, COMMENT+b"\nextra\n", b""), (0, COMMENT+b"\n", b"warning"),
                (0, COMMENT.replace(b"timestamp:", b"placeholder:")+b"\n", b"")]:
            with self.subTest(rc=rc, stdout=stdout, stderr=stderr), self.assertRaises(v.VerificationError):
                self.call(rc=rc, stdout=stdout, stderr=stderr)

    def test_file_changed_after_verification(self):
        with self.assertRaises(v.VerificationError):
            self.call(digest_after="c"*64)

    def test_wrong_actual_asset_basename(self):
        with self.assertRaises(v.VerificationError):
            self.call(expected_basename="wrong.exe")
        self.assertIsNone(self.invocation)


if __name__ == "__main__":
    unittest.main()
