import hashlib
import json
import os
from pathlib import Path
import stat
import subprocess
import tempfile
import unittest
import warnings
import zipfile
from unittest.mock import patch

import encrypted_handoff as gate

C = "a"*40
CONTEXT = {"sourceCommit":C, "sourceTree":"b"*40,"runId":"12","runAttempt":"1",
           "overlaySha256":"c"*64}
RECIPIENT = "age1pq1" + "q"*200
IDENTITY = "AGE-SECRET-KEY-PQ-1" + "Q"*40
INTRO = b"age-encryption.org/v1\n"


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


class CustodyTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name).resolve()
        self.target = "linux-x64"
        self.asset = self.root / "Pixh-1.0.1-linux-x64.deb"
        self.receipt = self.root / "linux-x64.receipt.json"
        self.handoff = self.root / "linux-x64.handoff.json"
        self.asset.write_bytes(b"synthetic asset")
        self.receipt.write_bytes(b"synthetic stage wrapper")
        self.record = {"schema":"pixh-private-signing-handoff-v1", **CONTEXT,
                       "target":self.target,"version":"1.0.1","asset":self.asset.name,
                       "assetBytes":self.asset.stat().st_size,"assetSha256":sha(self.asset.read_bytes()),
                       "stageReceipt":self.receipt.name,"stageReceiptSha256":sha(self.receipt.read_bytes()),
                       "handoffAuthorization":False,"publicationAuthorized":False}
        self.handoff.write_bytes(gate.canonical(self.record))
        self.age = self.root / "age"
        self.age.write_bytes(b"synthetic pinned age executable")
        self.age_sha = sha(self.age.read_bytes())
        self.cipher = self.root / "linux-x64.age"
        self.dest = self.root / self.target
        self.pub_sha = sha(RECIPIENT.encode("ascii"))

    def handoff_mock(self, *, platform, asset, receipt, expected_source, version="1.0.1"):
        self.assertEqual(version,"1.0.1")
        self.assertNotIn(gate.IDENTITY_ENV,os.environ)
        self.assertEqual(platform,self.target)
        self.assertEqual(expected_source,C)
        if sha(asset.read_bytes()) != self.record["assetSha256"] or sha(receipt.read_bytes()) != self.record["stageReceiptSha256"]:
            raise ValueError("synthetic stage mismatch")
        return self.record

    def child(self,argv,**kwargs):
        # Synthetic test framing only; NOT production encryption/crypto proof.
        self.assertNotIn(IDENTITY,argv)
        self.assertNotIn(gate.IDENTITY_ENV,kwargs["env"])
        self.assertNotIn("GH_TOKEN",kwargs["env"])
        self.assertEqual(kwargs["env"]["AGE_PQC_REQUIRED"],"YES")
        if argv[1] == "--version":
            return subprocess.CompletedProcess(argv,0,b"v1.4.0\n",b"")
        self.assertEqual(kwargs["stdout"],subprocess.DEVNULL)
        self.assertEqual(kwargs["stderr"],subprocess.DEVNULL)
        output = Path(argv[argv.index("-o")+1])
        data = Path(argv[-1]).read_bytes()
        if argv[1] == "-r":
            self.assertEqual(argv[2],RECIPIENT)
            self.assertEqual(kwargs["stdin"],subprocess.DEVNULL)
            output.write_bytes(INTRO+data)
        elif argv[1] == "-d":
            self.assertEqual(argv[2:4],["-i","-"])
            self.assertEqual(kwargs["input"],(IDENTITY+"\n").encode())
            self.assertTrue(data.startswith(INTRO))
            output.write_bytes(data[len(INTRO):])
        else:
            self.fail("unexpected child mode")
        return subprocess.CompletedProcess(argv,0)

    def encrypt(self, env=None, **overrides):
        args = dict(platform=self.target,asset=self.asset,receipt=self.receipt,
                    handoff=self.handoff,ciphertext=self.cipher,expected_source=C,
                    recipient=RECIPIENT,recipient_sha256=self.pub_sha,age=self.age,age_sha256=self.age_sha)
        with patch.dict(os.environ,env or {},clear=True), \
                patch.object(gate,"make_handoff",side_effect=self.handoff_mock), \
                patch.object(gate.subprocess,"run",side_effect=self.child):
            return gate.encrypt_target(**(args | overrides))

    def decrypt(self,envelope, child=None, **overrides):
        args = dict(envelope=envelope,ciphertext=self.cipher,destination=self.dest,
            expected_source=C,trusted_recipient_sha256=self.pub_sha,
            trusted_encrypt_age_sha256=self.age_sha,age=self.age,age_sha256=self.age_sha)
        with patch.dict(os.environ,{gate.IDENTITY_ENV:IDENTITY,"GH_TOKEN":"synthetic"},clear=True), \
                patch.object(gate,"make_handoff",side_effect=self.handoff_mock), \
                patch.object(gate.subprocess,"run",side_effect=child or self.child):
            return gate.decrypt_target(**(args | overrides))

    def test_exact_target_roundtrip_synthetic_only(self):
        env = self.encrypt()
        self.assertEqual(env["ciphertextSha256"],sha(self.cipher.read_bytes()))
        result = self.decrypt(env)
        self.assertEqual((self.dest/self.asset.name).read_bytes(),self.asset.read_bytes())
        self.assertEqual((self.dest/self.receipt.name).read_bytes(),self.receipt.read_bytes())
        self.assertIs(result["trustedEnvelopeOriginVerifiedHere"],False)
        self.assertIs(result["publicationAuthorized"],False)

    def test_wrong_key_policy_tool_or_signing_env_fail(self):
        for kwargs in ({"recipient":"age1legacy"},{"recipient_sha256":"0"*64},
                       {"age_sha256":"0"*64}):
            with self.subTest(kwargs=kwargs),self.assertRaises(ValueError):
                self.encrypt(**kwargs)
        for env in ({gate.IDENTITY_ENV:IDENTITY},{"TAURI_SIGNING_PRIVATE_KEY":"synthetic"}):
            with self.assertRaises(ValueError):
                self.encrypt(env=env)
        self.assertFalse(self.cipher.exists())

    def test_tampered_ciphertext_or_envelope_never_reveals_output(self):
        env = self.encrypt()
        for changed in (env|{"recipientSha256":"0"*64},env|{"ciphertextSha256":"0"*64},
                        env|{"runAttempt":"2"},env|{"handoffSha256":"0"*64},
                        env|{"asset":"../secret"},env|{"ageSha256":"0"*64}):
            with self.assertRaises(ValueError):
                self.decrypt(changed)
            self.assertFalse(self.dest.exists())

    def test_partial_age_failure_never_extracts(self):
        env = self.encrypt()
        def partial(argv,**kwargs):
            if argv[1]=="--version":
                return self.child(argv,**kwargs)
            Path(argv[argv.index("-o")+1]).write_bytes(b"partial")
            return subprocess.CompletedProcess(argv,1)
        with self.assertRaises(ValueError):
            self.decrypt(env,child=partial)
        self.assertFalse(self.dest.exists())

    def test_strict_zip_path_types_and_duplicate_rejection(self):
        archive = self.root/"bad.zip"
        out = self.root/"extract"
        out.mkdir()
        for entries in ([("a",False),("../secret",False)],[("a",False),("a",False)],
                        [("a",True)],[("a",False),("extra",False)]):
            with warnings.catch_warnings():
                warnings.simplefilter("ignore",UserWarning)
                with zipfile.ZipFile(archive,"w") as z:
                    for name,link in entries:
                        info=zipfile.ZipInfo(name)
                        info.create_system=3
                        info.external_attr=((stat.S_IFLNK if link else stat.S_IFREG)|0o600)<<16
                        z.writestr(info,b"x")
            with self.assertRaises(ValueError):
                gate.unpack_exact(archive,{"a"},out,gate.MAX_TARGET)
            self.assertFalse(any(out.iterdir()))

    def test_signed_set_requires_distinct_owner_recipient(self):
        with self.assertRaises(ValueError):
            gate.encrypt_signed_set(root=self.root,trusted_digests={},expected_source=C,
                signer_sha256="0"*64,public_key=self.asset,key_fingerprint="0"*64,
                verifier=self.age,verifier_sha256=self.age_sha,owner_recipient=RECIPIENT,
                owner_recipient_sha256=self.pub_sha,intake_recipient_sha256=self.pub_sha,
                ciphertext=self.root/"pixh-v1.0.1-signed.age",signed_manifest=self.root/"signed-set.json",
                age=self.age,age_sha256=self.age_sha)

    def test_signed_set_packs_only_verified_all_target_files(self):
        signed_root=self.root/"signed"
        signed_root.mkdir()
        records=[]
        for platform in gate.TARGETS:
            d=signed_root/platform
            d.mkdir()
            name="Pixh-1.0.1-"+platform+".pkg"
            for member in (name,name+".sig",platform+".receipt.json",
                           platform+".handoff.json",platform+".signed.json"):
                (d/member).write_bytes(("synthetic "+member).encode())
            records.append({"target":platform,"asset":name})
        verified={"schema":"pixh-private-signed-set-v1",**CONTEXT,"targets":records,
                  "detachedSignaturesVerified":True,"publicationAuthorized":False}
        manifest=self.root/"signed-set.json"
        manifest.write_bytes(gate.canonical(verified))
        owner_recipient="age1pq1"+"p"*200
        owner_hash=sha(owner_recipient.encode())
        def child(argv,**kwargs):
            if argv[1]=="--version":
                return self.child(argv,**kwargs)
            self.assertEqual(argv[1:3],["-r",owner_recipient])
            archive=Path(argv[-1])
            with zipfile.ZipFile(archive) as z:
                self.assertEqual(len(z.infolist()),21)
                self.assertIn("signed-set.json",z.namelist())
                self.assertNotIn(self.asset.name,z.namelist())
            Path(argv[argv.index("-o")+1]).write_bytes(INTRO+archive.read_bytes())
            return subprocess.CompletedProcess(argv,0)
        with patch.dict(os.environ,{},clear=True), \
                patch.object(gate,"verify_signed_intake",return_value=verified) as check, \
                patch.object(gate.subprocess,"run",side_effect=child):
            result=gate.encrypt_signed_set(root=signed_root,trusted_digests={},expected_source=C,
                signer_sha256="0"*64,public_key=self.asset,key_fingerprint="0"*64,
                verifier=self.age,verifier_sha256=self.age_sha,owner_recipient=owner_recipient,
                owner_recipient_sha256=owner_hash,intake_recipient_sha256=self.pub_sha,
                ciphertext=self.root/"pixh-v1.0.1-signed.age",signed_manifest=manifest,
                age=self.age,age_sha256=self.age_sha)
            self.assertEqual(check.call_count,2)
        self.assertEqual(result["phase"],"signed-set")
        self.assertIs(result["publicationAuthorized"],False)
        self.assertEqual(result["recipientSha256"],owner_hash)

    def test_duplicate_json_keys_rejected(self):
        with self.assertRaises(ValueError):
            gate.strict_json(b'{"x":1,"x":2}')


if __name__ == "__main__":
    unittest.main()
