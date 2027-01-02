"""Hosted wrapper unit tests. No network, upload, installer or crypto execution."""
from contextlib import redirect_stdout, redirect_stderr
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import unittest
from unittest.mock import MagicMock, patch

import hosted_encrypted_target as target
from export_unsigned_release import require_product_workflow_context

SOURCE, TREE, RECIPIENT, DIGEST = "a"*40, "b"*40, "c"*64, "d"*64


def env(platform="linux-x64"):
    system, arch = target.PIN[platform][:2]
    return dict(GITHUB_ACTIONS="true", CI="true", RUNNER_ENVIRONMENT="github-hosted",
        GITHUB_REPOSITORY="ojbkxc/Pixh", GITHUB_REPOSITORY_ID="1519224815",
        GITHUB_EVENT_NAME="workflow_dispatch", GITHUB_REF="refs/heads/main",
        GITHUB_WORKFLOW="Pixh release candidate verification", GITHUB_JOB="build",
        GITHUB_SHA=SOURCE, GITHUB_RUN_ID="123", GITHUB_RUN_ATTEMPT="2",
        PIXH_TARGET_PLATFORM=platform, RUNNER_OS=system, RUNNER_ARCH=arch,
        PIXH_EXPECTED_SOURCE=SOURCE, PIXH_EXPECTED_TREE=TREE,
        PIXH_HANDOFF_INTENT=target.INTENT, PIXH_HANDOFF_TRANSFER_READY="true",
        PIXH_HANDOFF_RECIPIENT_SHA256=RECIPIENT, RUNNER_TEMP="/tmp")


def envelope(e):
    context = target.scope(e)
    return {"schema":"pixh-age-custody-v1", "phase":"unsigned-target", **context,
            "ageVersion":"v1.4.0", "ageSha256":target.PIN[context["target"]][4],
            "recipientSha256":RECIPIENT, "ciphertext":context["target"]+".age",
            "handoffSha256":"e"*64, "asset":target.installer_name(target.version_for_intent(e["PIXH_HANDOFF_INTENT"]),context["target"]),
            "ciphertextBytes":1234, "ciphertextSha256":DIGEST,
            "publicationAuthorized":False}


class HostedEncryptedTests(unittest.TestCase):
    def setUp(self):
        environment = patch.dict(os.environ, {}, clear=True)
        environment.start()
        self.addCleanup(environment.stop)

    def test_all_exact_runner_platforms(self):
        for platform in target.PIN:
            e = env(platform)
            self.assertEqual(target.scope(e), dict(sourceCommit=SOURCE,sourceTree=TREE,
                runId="123",runAttempt="2",target=platform))

    def test_wrong_scope_and_old_intents(self):
        e = env()
        for key, value in (("GITHUB_REPOSITORY_ID","1"), ("GITHUB_REPOSITORY","other/Pixh"),
            ("GITHUB_REF","refs/heads/review"), ("GITHUB_EVENT_NAME","push"),
            ("GITHUB_WORKFLOW","other"), ("GITHUB_JOB","sign"), ("GITHUB_SHA","c"*40),
            ("PIXH_EXPECTED_TREE","wrong"), ("GITHUB_RUN_ID","0"),
            ("GITHUB_RUN_ATTEMPT","01"), ("RUNNER_ARCH","ARM64"),
            ("RUNNER_ENVIRONMENT","self-hosted"), ("PIXH_HANDOFF_TRANSFER_READY",""),
            ("PIXH_HANDOFF_INTENT","verify-only"),
            ("PIXH_HANDOFF_INTENT","verify-replacement-v1.0.1")):
            with self.subTest(key=key, value=value), self.assertRaises(ValueError):
                target.scope(dict(e, **{key:value}))

    def test_signing_and_identity_env_forbidden(self):
        for key in ("TAURI_SIGNING_PRIVATE_KEY","PIXH_HANDOFF_AGE_IDENTITY"):
            with patch.dict(os.environ,{key:"synthetic-placeholder"}), self.assertRaises(ValueError):
                target.scope(env())

    def test_only_official_https_redirects(self):
        for host in target.HOSTS:
            target.check_url(f"https://{host}/file")
        for url in ("http://github.com/file", "https://example.invalid/file",
                    "https://github.com.evil/file", "https://abc@github.com/file",
                    "https://github.com:444/file", "https://github.com/file#x"):
            with self.subTest(url=url), self.assertRaises(ValueError):
                target.check_url(url)

    def test_archive_pin_mismatch_before_extract(self):
        with patch.object(target,"digest",return_value=(100,DIGEST)), \
             patch.object(target.tarfile,"open") as tar, self.assertRaises(ValueError):
            target.extract_tools("linux-x64",Path("/tmp/archive"),Path("/tmp/tools"))
        tar.assert_not_called()

    def test_inspector_requires_actual_version_and_single_hybrid_stanza(self):
        tool=Path("/tmp/age-inspect"); cipher=Path("/tmp/linux-x64.age"); sha="f"*64
        good = dict(version="age-encryption.org/v1",postquantum="yes",armor=False,
                    stanza_types=["mlkem768x25519"])
        version=subprocess.CompletedProcess([],0,b"v1.4.0\n",b"")
        for info, valid in [(good,True),(dict(good,postquantum="no"),False),
                (dict(good,armor=True),False),(dict(good,stanza_types=["X25519"]),False),
                (dict(good,stanza_types=["mlkem768x25519","mlkem768x25519"]),False)]:
            result=subprocess.CompletedProcess([],0,json.dumps(info).encode(),b"")
            with patch.object(target,"digest",return_value=(100,sha)), \
                 patch.object(target.subprocess,"run",side_effect=[version,result]):
                if valid:
                    target.inspect_ciphertext(tool,sha,cipher)
                else:
                    with self.assertRaises(ValueError):
                        target.inspect_ciphertext(tool,sha,cipher)
        with patch.object(target,"digest",return_value=(100,sha)), \
             patch.object(target.subprocess,"run",return_value=subprocess.CompletedProcess([],0,b"v1.3.0\n",b"")) as call, \
             self.assertRaises(ValueError):
            target.inspect_ciphertext(tool,sha,cipher)
        self.assertEqual(call.call_count,1)

    def test_binding_rejects_wrong_scope_digest_or_extra_file(self):
        e=env(); expected=target.scope(e); good=envelope(e)
        path=Path("/tmp/pixh-encrypted-output/linux-x64.age")
        with patch.object(target,"digest",return_value=(1234,DIGEST)), \
             patch.object(Path,"iterdir",return_value=iter([path])):
            target.bind_envelope(e,expected,path,good)
        for key,value in (("runAttempt","3"),("sourceTree","e"*40),
                          ("recipientSha256","f"*64),("ageSha256","f"*64),
                          ("ciphertextSha256","f"*64),("publicationAuthorized",True)):
            with patch.object(target,"digest",return_value=(1234,DIGEST)), \
                 patch.object(Path,"iterdir",return_value=iter([path])), \
                 self.assertRaises(ValueError):
                target.bind_envelope(e,expected,path,dict(good,**{key:value}))
        with patch.object(target,"digest",return_value=(1234,DIGEST)), \
             patch.object(Path,"iterdir",return_value=iter([path,path.with_suffix(".exe")])), \
             self.assertRaises(ValueError):
            target.bind_envelope(e,expected,path,good)

    def test_record_exact_artifact_identity_marker(self):
        e=env(); proof=target.canonical(envelope(e)); sha=hashlib.sha256(proof).hexdigest()
        e.update(PIXH_ENVELOPE_SHA256=sha,PIXH_ARTIFACT_ID="42",
                 PIXH_ARTIFACT_DIGEST="sha256:"+DIGEST,
                 PIXH_ARTIFACT_NAME="pixh-encrypted-v1.0.1-123-2-linux-x64")
        cipher=Path("/tmp/pixh-encrypted-output/linux-x64.age")
        with patch.object(target,"read_small",return_value=proof), \
             patch.object(target,"digest",return_value=(1234,DIGEST)), \
             patch.object(Path,"iterdir",return_value=iter([cipher])), redirect_stdout(io.StringIO()) as out:
            target.record_artifact(e)
        line=out.getvalue()
        self.assertTrue(line.startswith("PIXH_ENCRYPTED_ARTIFACT_V1 "))
        marker=json.loads(line.split(" ",1)[1])
        self.assertEqual(marker,dict(schema="pixh-encrypted-actions-artifact-v1",**target.scope(e),
            artifactName=e["PIXH_ARTIFACT_NAME"],artifactId=42,artifactSha256=DIGEST,envelopeSha256=sha))

    def test_record_rejects_untrusted_marker(self):
        e=env(); proof=target.canonical(envelope(e)); sha=hashlib.sha256(proof).hexdigest()
        e.update(PIXH_ENVELOPE_SHA256=sha,PIXH_ARTIFACT_ID="42",
                 PIXH_ARTIFACT_DIGEST=DIGEST,
                 PIXH_ARTIFACT_NAME="pixh-encrypted-v1.0.1-123-2-linux-x64")
        for k,v in (("PIXH_ENVELOPE_SHA256","f"*64),("PIXH_ARTIFACT_ID","0"),
                    ("PIXH_ARTIFACT_DIGEST","bad"),("PIXH_ARTIFACT_NAME","raw-installer")):
            cipher=Path("/tmp/pixh-encrypted-output/linux-x64.age")
            with patch.object(target,"read_small",return_value=proof), \
                 patch.object(target,"digest",return_value=(1234,DIGEST)), \
                 patch.object(Path,"iterdir",return_value=iter([cipher])), \
                 redirect_stdout(io.StringIO()) as out, self.assertRaises(ValueError):
                target.record_artifact(dict(e,**{k:v}))
            self.assertEqual(out.getvalue(),"")

    def test_new_encrypt_scope_calls_real_stage_context_guard(self):
        # Exact env shape from hosted build; signing intent must be present in
        # this step, not only the preceding staging/preflight shell.
        setup=dict(env(),GITHUB_WORKFLOW="Pixh protected new release",
                   GITHUB_WORKFLOW_REF="ojbkxc/Pixh/.github/workflows/new-release.yml@refs/heads/main",
                   GITHUB_WORKFLOW_SHA=SOURCE,GITHUB_ACTOR="ojbkxc",GITHUB_ACTOR_ID="48278853",
                   GITHUB_TRIGGERING_ACTOR="ojbkxc",GITHUB_RUN_ATTEMPT="1",
                   PIXH_HANDOFF_INTENT="publish-new-v1.0.3")
        asset=Path("/tmp/staged-assets/Pixh-1.0.3-linux-x64.deb")
        receipt=Path("/tmp/staged-receipts/linux-x64.receipt.json")
        def iterdir(path):
            return iter([asset] if path.name=="staged-assets" else [receipt])
        def actual_context(**kwargs):
            require_product_workflow_context(os.environ,"1.0.3",SOURCE,TREE)
            return target.scope(os.environ)
        for supplied,phase in (({}, "handoff-verification"),
                               ({"PIXH_SIGNING_INTENT":"encrypt-replacement-v1.0.1"},"handoff-verification"),
                               ({"PIXH_SIGNING_INTENT":"publish-new-v1.0.3"},"recipient-policy")):
            with self.subTest(phase=phase),patch.dict(os.environ,dict(setup,**supplied),clear=True), \
                 patch.object(target,"owned_directory"),patch.object(Path,"iterdir",iterdir), \
                 patch.object(target,"make_handoff",side_effect=actual_context), \
                 patch.object(target,"download_archive") as download, \
                 patch("sys.argv",["hosted_encrypted_target.py","encrypt"]),redirect_stderr(io.StringIO()) as err:
                self.assertEqual(target.main(),1)
                self.assertEqual(err.getvalue(),"Hosted ciphertext handoff refused. phase="+phase+"\n")
                download.assert_not_called()

    def test_diagnostic_never_echoes_original_exception_or_unknown_phase(self):
        for error,expected in ((ValueError("private value fixture"),"unknown"),
                               (target.HandoffRefusal("unauthorized phase fixture"),"unknown"),
                               (target.HandoffRefusal("pinned-tool-download"),"pinned-tool-download")):
            with patch.object(target,"encrypt",side_effect=error), \
                 patch("sys.argv",["hosted_encrypted_target.py","encrypt"]),redirect_stderr(io.StringIO()) as err:
                self.assertEqual(target.main(),1)
                self.assertEqual(err.getvalue(),"Hosted ciphertext handoff refused. phase="+expected+"\n")


if __name__ == "__main__":
    unittest.main()
