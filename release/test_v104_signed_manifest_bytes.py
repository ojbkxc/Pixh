"""Exact new signed-set CLI and custody bytes; synthetic crypto only."""
import hashlib
import io
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

import actions_ciphertext_intake as actions
import encrypted_handoff as custody
import publisher_intake as publisher
import signing_handoff as handoff
from release_mode import installer_name


CONTEXT={"sourceCommit":"a"*40,"sourceTree":"b"*40,"runId":"12",
         "runAttempt":"1","overlaySha256":"c"*64}
DIGEST="d"*64
RECIPIENT="age1pq1"+"q"*200


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def manifest(version):
    return {"schema":"pixh-private-signed-set-v1",**CONTEXT,"version":version,
            "targets":[{"target":target,"asset":installer_name(version,target)}
                       for target in handoff.TARGETS],
            "detachedSignaturesVerified":True,"osCodeSigningVerified":False,
            "automaticUpdaterVerified":False,"publicationAuthorized":False}


def old_cli_bytes(value):
    return (json.dumps(value,sort_keys=True)+"\n").encode("ascii")


class SignedManifestByteTests(unittest.TestCase):
    def setUp(self):
        self.temp=tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root=Path(self.temp.name).resolve()
        self.targets=self.root/"targets"
        self.targets.mkdir()
        self.path=self.root/"signed-set.json"
        self.handoffs=self.root/"trusted-handoff-digests.json"
        self.handoffs.write_bytes(b"{}")
        self.crypto_args=dict(expected_source=CONTEXT["sourceCommit"],
                              signer_sha256=DIGEST,public_key=self.root/"public.key",
                              key_fingerprint=DIGEST,verifier=self.root/"minisign",
                              verifier_sha256=DIGEST)

    def invoke_cli(self,version,verified,*,newline="\n"):
        """Execute real argparse/main; mock only the underlying crypto proof."""
        args=["signing_handoff.py","verify-signed","--version",version,
              "--root",str(self.targets),"--trusted-digests-json",str(self.handoffs),
              "--expected-source",CONTEXT["sourceCommit"],"--signer-sha256",DIGEST,
              "--public-key",str(self.crypto_args["public_key"]),"--key-fingerprint",DIGEST,
              "--verifier",str(self.crypto_args["verifier"]),"--verifier-sha256",DIGEST]
        stream=io.BytesIO()
        output=io.TextIOWrapper(stream,encoding="ascii",newline=newline)
        with patch.object(sys,"argv",args),patch.object(sys,"stdout",output), \
                patch.object(handoff,"verify_signed_intake",return_value=verified) as check:
            self.assertEqual(handoff.main(),0)
            self.assertEqual(check.call_count,1)
            self.assertEqual(check.call_args.kwargs["version"],version)
            output.flush()
            raw=stream.getvalue()
        output.detach()
        return raw

    def encrypt(self,version,verified):
        args=dict(root=self.targets,trusted_digests={},**self.crypto_args,
                  owner_recipient=RECIPIENT,owner_recipient_sha256=sha(RECIPIENT.encode("ascii")),
                  intake_recipient_sha256="e"*64,
                  ciphertext=self.root/f"pixh-v{version}-signed.age",
                  signed_manifest=self.path,age=self.root/"age",age_sha256=DIGEST,
                  version=version)
        return custody.encrypt_signed_set(**args)

    def verify(self,version,verified,raw):
        return publisher._verify_plaintext(self.targets,self.path,{"signedSetSha256":sha(raw)},
            CONTEXT,{},self.crypto_args["signer_sha256"],self.crypto_args["public_key"],
            self.crypto_args["key_fingerprint"],self.crypto_args["verifier"],
            self.crypto_args["verifier_sha256"],version=version)

    def test_real_new_cli_emits_identical_lf_bytes_even_with_crlf_text_stdout(self):
        value=manifest("1.0.4")
        for newline in ("\n","\r\n"):
            raw=self.invoke_cli("1.0.4",value,newline=newline)
            self.assertEqual(raw,handoff.canonical(value))
            self.assertEqual(raw,actions.canonical(value))
            self.assertEqual(sha(raw),sha(actions.canonical(value)))
            self.assertNotEqual(raw,old_cli_bytes(value))
            self.assertTrue(raw.endswith(b"\n"))
            self.assertNotIn(b"\r",raw)
        old=manifest("1.0.1")
        self.assertEqual(self.invoke_cli("1.0.1",old),old_cli_bytes(old))

    def test_cli_bytes_survive_new_encrypt_and_publisher_hash_without_reserialization(self):
        value=manifest("1.0.4")
        raw=self.invoke_cli("1.0.4",value)
        self.path.write_bytes(raw)
        with patch.dict(os.environ,{},clear=True), \
                patch.object(custody,"verify_signed_intake",return_value=value), \
                patch.object(custody,"encrypt_files",return_value=(123,DIGEST)) as encrypt:
            envelope=self.encrypt("1.0.4",value)
            self.assertEqual(envelope["signedSetSha256"],sha(raw))
            self.assertEqual(encrypt.call_args.kwargs["files"]["signed-set.json"],self.path)
            self.assertEqual(envelope["signedSetSha256"],sha(actions.canonical(value)))
        with patch.object(publisher,"verify_signed_intake",return_value=value):
            self.assertEqual(self.verify("1.0.4",value,raw),value)

    def test_new_noncanonical_and_malformed_bytes_refuse_before_encrypt_or_signature_replay(self):
        value=manifest("1.0.4")
        canonical=handoff.canonical(value)
        # All but duplicate and broken JSON can be semantically identical.
        for raw in (old_cli_bytes(value),canonical.replace(b"\n",b"\r\n"),
                    canonical.rstrip(b"\n"),b" "+canonical,canonical+b"\n",
                    b'{"schema":"duplicate",'+canonical[1:],b"not json"):
            self.path.write_bytes(raw)
            with self.subTest(raw=raw[:24]),patch.dict(os.environ,{},clear=True), \
                    patch.object(custody,"verify_signed_intake",return_value=value), \
                    patch.object(custody,"encrypt_files") as encrypt:
                with self.assertRaises(ValueError):
                    self.encrypt("1.0.4",value)
                encrypt.assert_not_called()
            with patch.object(publisher,"verify_signed_intake",return_value=value) as crypto:
                with self.assertRaises(ValueError):
                    self.verify("1.0.4",value,raw)
                crypto.assert_not_called()

    def test_old_semantically_equal_spaced_manifest_still_uses_exact_raw_hash(self):
        value=manifest("1.0.1")
        raw=self.invoke_cli("1.0.1",value)
        self.path.write_bytes(raw)
        with patch.dict(os.environ,{},clear=True), \
                patch.object(custody,"verify_signed_intake",return_value=value), \
                patch.object(custody,"encrypt_files",return_value=(123,DIGEST)):
            envelope=self.encrypt("1.0.1",value)
            self.assertEqual(envelope["signedSetSha256"],sha(raw))
            self.assertNotEqual(envelope["signedSetSha256"],sha(actions.canonical(value)))
        with patch.object(publisher,"verify_signed_intake",return_value=value):
            self.assertEqual(self.verify("1.0.1",value,raw),value)


if __name__=="__main__":
    unittest.main()
