import base64
import hashlib
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import hosted_protected_signer as gate

C="a"*40
T="b"*40
R="age1pq1"+"q"*200
PUB=base64.b64encode(b"untrusted comment: fixture\n"+base64.b64encode(b"Ed"+b"x"*40)+b"\n").decode()
def sha(raw): return hashlib.sha256(raw).hexdigest()
BASE=dict(GITHUB_ACTIONS="true",CI="true",RUNNER_ENVIRONMENT="github-hosted",RUNNER_OS="Linux",RUNNER_ARCH="X64",
    GITHUB_REPOSITORY="ojbkxc/Pixh",GITHUB_REPOSITORY_ID="1519224815",GITHUB_EVENT_NAME="workflow_dispatch",
    GITHUB_REF="refs/heads/main",GITHUB_WORKFLOW="Pixh release candidate verification",
    GITHUB_WORKFLOW_REF="ojbkxc/Pixh/.github/workflows/release.yml@refs/heads/main",GITHUB_JOB="sign",
    PIXH_SIGNING_READY="true",PIXH_SIGN_AFTER_ENCRYPTION="true",PIXH_SIGNING_INTENT="encrypt-replacement-v1.0.1",
    GITHUB_SHA=C,PIXH_EXPECTED_SOURCE=C,PIXH_EXPECTED_TREE=T,GITHUB_RUN_ID="12",GITHUB_RUN_ATTEMPT="1",
    PIXH_CI_RECIPIENT_SHA256="c"*64,PIXH_PUBLISH_RECIPIENT=R,PIXH_PUBLISH_RECIPIENT_SHA256=sha(R.encode()),
    PIXH_UPDATER_PUBLIC_KEY=PUB,PIXH_UPDATER_KEY_FINGERPRINT=sha(b"Ed"+b"x"*40))


class ProtectedSignerTests(unittest.TestCase):
    def setUp(self):
        self.temp=tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root=Path(self.temp.name).resolve()
        self.env=BASE|{"RUNNER_TEMP":str(self.root)}

    def test_scope_exact_no_credentials(self):
        with patch.dict(os.environ,self.env,clear=True):
            self.assertEqual(gate.scope(self.env)["sourceTree"],T)
        for bad in ({"GITHUB_REF":"refs/heads/other"},{"GITHUB_JOB":"build"},
                    {"PIXH_SIGN_AFTER_ENCRYPTION":"false"},{"PIXH_SIGNING_READY":"false"},
                    {"RUNNER_ARCH":"ARM64"},{"GITHUB_WORKFLOW_REF":"wrong"},{"GH_TOKEN":"fixture"},{"PIXH_ACTIONS_READ_TOKEN":"fixture"},
                    {"PIXH_PUBLISH_AGE_IDENTITY":"fixture"},{"TAURI_SIGNING_PRIVATE_KEY":"fixture"},
                    {"PIXH_HANDOFF_AGE_IDENTITY":"fixture"}):
            with self.subTest(bad=tuple(bad)),patch.dict(os.environ,self.env|bad,clear=True),self.assertRaises(ValueError):
                gate.scope(os.environ)

    def test_exact_public_policy_and_distinct_recipients(self):
        d=self.root/"tools";d.mkdir()
        gate.prepare_public_policy(self.env,d)
        self.assertEqual((d/"updater-public.key").read_bytes(),PUB.encode())
        self.assertEqual((d/"publish-recipient").read_text().strip(),R)
        for bad in ({"PIXH_CI_RECIPIENT_SHA256":self.env["PIXH_PUBLISH_RECIPIENT_SHA256"]},
                    {"PIXH_UPDATER_KEY_FINGERPRINT":"0"*64},
                    {"PIXH_PUBLISH_RECIPIENT_SHA256":"0"*64}):
            with self.assertRaises(ValueError):
                gate.prepare_public_policy(self.env|bad,d)

    def test_incoming_all_four_pinned_pq(self):
        tools=self.root/"pixh-signing-tools";tools.mkdir()
        intake=self.root/"pixh-ciphertext-intake";intake.mkdir()
        (intake/"trusted").mkdir();(intake/"ciphertext").mkdir()
        for target,pins in gate.PIN.items():
            body=b"synthetic ciphertext "+target.encode()
            (intake/"ciphertext"/(target+".age")).write_bytes(body)
            envelope={"sourceCommit":C,"sourceTree":T,"runId":"12","runAttempt":"1",
                      "target":target,"asset":gate.installer_name("1.0.1",target),"recipientSha256":self.env["PIXH_CI_RECIPIENT_SHA256"],
                      "ageSha256":pins[4],"ciphertext":target+".age",
                      "ciphertextBytes":len(body),"ciphertextSha256":sha(body)}
            (intake/"trusted"/(target+".envelope.json")).write_bytes(gate.canonical(envelope))
        with patch.dict(os.environ,self.env,clear=True),patch.object(gate,"inspect_ciphertext") as inspect:
            gate.incoming(os.environ)
            self.assertEqual(inspect.call_count,4)
        (intake/"ciphertext"/"linux-x64.age").write_bytes(b"changed")
        with patch.dict(os.environ,self.env,clear=True),patch.object(gate,"inspect_ciphertext"),self.assertRaises(ValueError):
            gate.incoming(os.environ)

    def test_protected_job_has_no_raw_upload_or_job_level_secret(self):
        text=(Path(__file__).resolve().parents[1]/".github/workflows/release.yml").read_text()
        build,sign=text.split("\n  sign:\n",1)
        sign=sign.split("\n  publish:\n",1)[0]
        self.assertNotIn("secrets.TAURI_SIGNING_PRIVATE_KEY",build)
        self.assertNotIn("secrets.PIXH_HANDOFF_AGE_IDENTITY",build)
        self.assertIn("environment: pixh-production-signing",sign)
        self.assertNotIn("contents: write",sign)
        self.assertNotIn("secrets.PIXH_PUBLISH_AGE_IDENTITY",sign)
        self.assertEqual(sign.count("secrets.PIXH_HANDOFF_AGE_IDENTITY"),1)
        self.assertEqual(sign.count("secrets.TAURI_SIGNING_PRIVATE_KEY }}"),1)
        self.assertEqual(sign.count("secrets.TAURI_SIGNING_PRIVATE_KEY_PASSWORD"),1)
        self.assertEqual(sign.count("actions/upload-artifact@"),1)
        self.assertIn("path: ${{ runner.temp }}/pixh-publishing-ciphertext/pixh-v1.0.1-signed.age",sign)
        self.assertNotIn("gh release",sign)


if __name__=="__main__": unittest.main()
