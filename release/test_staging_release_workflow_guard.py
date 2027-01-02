import hashlib
import io
import re
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch
from urllib.error import HTTPError, URLError

import release_verify_only as guard

WORKFLOW = Path(__file__).resolve().parents[1] / ".github/workflows/release.yml"
C = "a" * 40
T = "b" * 40
REF = "refs/tags/v1.0.3"
TAG = "v1.0.3"


class ReleaseWorkflowGuardTests(unittest.TestCase):
    @staticmethod
    def _workflow_step(source, name):
        """Exact named step; no broad substring match across another job."""
        marker = f"      - name: {name}\n"
        if source.count(marker) != 1:
            raise AssertionError(f"missing or duplicate workflow step: {name}")
        tail = source.split(marker, 1)[1]
        return re.split(r"(?m)^(?:      - name: |  [a-z_]+:\n)", tail, 1)[0]

    @classmethod
    def _workflow_script(cls, source, name):
        step = cls._workflow_step(source, name)
        block = step.split("        run: |\n", 1)[1]
        return "\n".join(line[10:] for line in block.splitlines()
                         if line.startswith("          "))

    @staticmethod
    def _dispatch_env():
        # Supply every input explicitly, including empty defaults. Do not
        # inherit any credentials or runner environment from the real process.
        return dict(PATH=os.environ.get("PATH", os.defpath),
                    GITHUB_EVENT_NAME="workflow_dispatch", GITHUB_SHA=C,
                    GITHUB_REF="refs/heads/main", GITHUB_REPOSITORY="ojbkxc/Pixh",
                    GITHUB_REPOSITORY_ID="1519224815", GITHUB_RUN_ID="1234",
                    GITHUB_RUN_ATTEMPT="1", GITHUB_ACTOR="ojbkxc",
                    GITHUB_ACTOR_ID="48278853", GITHUB_TRIGGERING_ACTOR="ojbkxc",
                    EXPECTED_COMMIT=C,
                    RELEASE_INTENT="verify-only", RELEASE_TAG=TAG,
                    TARGET_SELECTION="all", OLD_TAG_OBJECT="", OLD_COMMIT="",
                    OLD_RELEASE_ID="", BACKUP_MANIFEST="", BACKUP_ARCHIVE="",
                    HANDOFF_TREE="", HANDOFF_RECIPIENT_SHA256="", HANDOFF_READY="",
                    SIGN_AFTER="false", SIGNING_READY="",
                    PREPARE_PUBLICATION="false", EXECUTE_PUBLICATION="false",
                    PUBLISH_RECIPIENT_SHA256="", UPDATER_KEY_FINGERPRINT="")

    @classmethod
    def _replacement_env(cls):
        return cls._dispatch_env() | dict(
            RELEASE_INTENT="verify-replacement-v1.0.1", RELEASE_TAG="v1.0.1",
            OLD_TAG_OBJECT=T, OLD_COMMIT=T, OLD_RELEASE_ID="505612377",
            BACKUP_MANIFEST="d" * 64, BACKUP_ARCHIVE="e" * 64)

    @classmethod
    def _encrypted_env(cls):
        return cls._replacement_env() | dict(
            RELEASE_INTENT="encrypt-replacement-v1.0.1", HANDOFF_TREE="c" * 40,
            HANDOFF_RECIPIENT_SHA256="f" * 64, HANDOFF_READY="true")

    def _assert_dispatch(self, script, env, allowed):
        with tempfile.TemporaryDirectory() as tmp:
            output = Path(tmp) / "github_output"
            result = subprocess.run(
                [shutil.which("bash"), "--noprofile", "--norc", "-c", script],
                env=env | {"GITHUB_OUTPUT": str(output)},
                capture_output=True, timeout=5)
            self.assertEqual(result.returncode == 0, allowed)
            if allowed:
                self.assertEqual(output.read_text().splitlines(), [
                    f"intent={env['RELEASE_INTENT']}",
                    f"tag={env['RELEASE_TAG']}",
                    f"commit={env['EXPECTED_COMMIT']}"])
            else:
                self.assertFalse(output.exists())

    def test_verify_only_no_public_custody_or_mutation(self):
        source = WORKFLOW.read_text(encoding="utf-8")
        self.assertIn("permissions:\n  contents: read\n", source)
        self.assertEqual(re.findall(r"(?m)^\s+(?:contents|actions): (\S+)$", source),
                         ["read", "read", "read", "read", "read", "write", "read"])
        for forbidden in ("actions: write", "  push:",
                          "gh release", "unsigned-draft", "unsigned-release",
                          "actions/download-artifact", "--clobber", "GITHUB_SHA:",
                          "git push", "git tag ", "git update-ref"):
            self.assertNotIn(forbidden, source)
        self.assertIn("fetch-depth: 0", source)
        self.assertEqual(source.count("release/release_verify_only.py --verify-tag"), 2)
        self.assertIn('--tag-object "$TAG_OBJECT"', source)
        # Signer and read-only publisher add independent old-release reservation checks.
        self.assertEqual(source.count("release/replacement_preflight.py --source-commit"), 7)
        self.assertEqual(source.count("\n  execute_publication:\n"), 1)
        proof_side, executor = source.split("\n  execute_publication:\n", 1)
        self.assertNotIn("contents: write", proof_side)
        self.assertEqual(executor.count("contents: write"), 1)
        self.assertIn("group: pixh-release-${{ inputs.tag }}", source)
        self.assertIn("cancel-in-progress: false", source)
        self.assertNotIn("cancel-in-progress: true", source)
        self.assertEqual(source.count("\n  publish:\n"), 1)
        self.assertIn('test "$TARGET_SELECTION" = all', source)

    def test_only_approved_ciphertext_can_leave_the_runner(self):
        source = WORKFLOW.read_text(encoding="utf-8")
        # There are exactly two allowlisted upload action invocations, both
        # pinned to a commit and carrying one exact .age file, never a glob,
        # raw installer, receipt, directory, key, or unencrypted archive.
        pinned = "actions/upload-artifact@ea165f8d65b6e75b540449e92b4886f43607fa02"
        self.assertEqual(source.count("actions/upload-artifact"), 2)
        self.assertEqual(source.count(pinned), 2)
        target = self._workflow_step(source, "Upload encrypted target only")
        final = self._workflow_step(source, "Upload signed ciphertext only")
        self.assertIn("if: needs.verify.outputs.intent == 'encrypt-replacement-v1.0.1'",
                      target)
        self.assertIn("name: pixh-encrypted-v1.0.1-${{ github.run_id }}-${{ github.run_attempt }}-${{ matrix.platform }}",
                      target)
        self.assertIn("name: pixh-signed-encrypted-v1.0.1-${{ github.run_id }}-${{ github.run_attempt }}",
                      final)
        for step, path in (
            (target, "${{ runner.temp }}/pixh-encrypted-output/${{ matrix.platform }}.age"),
            (final, "${{ runner.temp }}/pixh-publishing-ciphertext/pixh-v1.0.1-signed.age"),
        ):
            self.assertEqual(re.findall(r"(?m)^          path: (.+)$", step), [path])
            self.assertIn("uses: " + pinned, step)
            self.assertIn("if-no-files-found: error", step)
            self.assertIn("retention-days: 1", step)
            self.assertIn("overwrite: false", step)
            self.assertIn("compression-level: 0", step)
        self.assertIn("include-hidden-files: false", target)
        # No signer or target upload is reachable from either verify-only
        # intent; final upload is inside the protected, opt-in sign job.
        signer = source.split("\n  sign:\n", 1)[1].split("\n  publish:\n", 1)[0]
        self.assertIn("if: needs.verify.outputs.intent == 'encrypt-replacement-v1.0.1' && inputs.sign_after_encryption == true",
                      signer.split("    steps:\n", 1)[0])
        self.assertIn("environment: pixh-production-signing", signer)
        self.assertIn("needs: [verify, build]", signer)
        self.assertIn("      - name: Upload signed ciphertext only\n", signer)
        self.assertNotIn("      - name: Upload signed ciphertext only\n",
                         source.split("\n  sign:\n", 1)[0])
        self.assertIn("      sign_after_encryption:\n", source)
        sign_input = source.split("      sign_after_encryption:\n", 1)[1].split(
            "      publish_recipient_sha256:", 1)[0]
        self.assertIn("type: boolean", sign_input)
        self.assertIn("default: false", sign_input)
        self.assertLess(source.index("name: Encrypt verified installer handoff"),
                        source.index("name: Upload encrypted target only"))
        self.assertLess(signer.index("name: Verify complete signed set without private keys"),
                        signer.index("name: Encrypt complete signed set to distinct publishing recipient only"))
        self.assertLess(signer.index("name: Recheck exact old reservation before ciphertext transfer"),
                        signer.index("name: Upload signed ciphertext only"))

    def test_private_keys_only_in_protected_signer_steps(self):
        source = WORKFLOW.read_text(encoding="utf-8")
        unsigned, signed_and_publisher = source.split("\n  sign:\n", 1)
        signer, publisher_and_executor = signed_and_publisher.split("\n  publish:\n", 1)
        publisher, executor = publisher_and_executor.split("\n  execute_publication:\n", 1)
        self.assertNotIn("secrets.", unsigned)
        self.assertEqual(re.findall(r"secrets\.([A-Z_]+)", signer), [
            "PIXH_HANDOFF_AGE_IDENTITY", "TAURI_SIGNING_PRIVATE_KEY",
            "TAURI_SIGNING_PRIVATE_KEY_PASSWORD"])
        decrypt = self._workflow_step(signer, "Decrypt only trusted ciphertext in protected custody")
        sign = self._workflow_step(signer, "Sign exact installers with independent Pixh updater key")
        self.assertEqual(re.findall(r"secrets\.([A-Z_]+)", decrypt),
                         ["PIXH_HANDOFF_AGE_IDENTITY"])
        self.assertEqual(re.findall(r"secrets\.([A-Z_]+)", sign),
                         ["TAURI_SIGNING_PRIVATE_KEY", "TAURI_SIGNING_PRIVATE_KEY_PASSWORD"])
        self.assertNotIn("secrets.", signer.split("    steps:\n", 1)[0])
        self.assertEqual(re.findall(r"secrets\.([A-Z_]+)", publisher),
                         ["PIXH_PUBLISH_AGE_IDENTITY"])
        publisher_decrypt = self._workflow_step(
            publisher, "Decrypt and independently verify signed set in protected publisher custody")
        self.assertEqual(re.findall(r"secrets\.([A-Z_]+)", publisher_decrypt),
                         ["PIXH_PUBLISH_AGE_IDENTITY"])
        self.assertNotIn("secrets.", publisher.split("    steps:\n", 1)[0])
        self.assertEqual(re.findall(r"secrets\.([A-Z_]+)", executor),
                         ["PIXH_PUBLISH_AGE_IDENTITY"])
        executor_decrypt = self._workflow_step(
            executor, "Decrypt and independently verify signed set in protected publisher custody")
        self.assertEqual(re.findall(r"secrets\.([A-Z_]+)", executor_decrypt),
                         ["PIXH_PUBLISH_AGE_IDENTITY"])
        self.assertNotIn("secrets.", executor.split("    steps:\n", 1)[0])
        self.assertLess(signer.index("name: Verify all incoming native PQ ciphertexts"),
                        signer.index("name: Decrypt only trusted ciphertext in protected custody"))
        self.assertLess(signer.index("name: Verify all four decrypted product candidates before signing"),
                        signer.index("name: Sign exact installers with independent Pixh updater key"))

    def test_protected_publisher_prepares_read_only_plan_without_mutation(self):
        source = WORKFLOW.read_text(encoding="utf-8")
        publisher = source.split("\n  publish:\n", 1)[1].split("\n  execute_publication:\n", 1)[0]
        header = publisher.split("    steps:\n", 1)[0]
        self.assertIn("needs: [verify, build, sign]", header)
        self.assertIn("if: needs.verify.outputs.intent == 'encrypt-replacement-v1.0.1' && inputs.sign_after_encryption == true && inputs.prepare_publication == true",
                      header)
        self.assertIn("environment: pixh-production-publishing", header)
        self.assertIn("permissions:\n      contents: read\n      actions: read", header)
        self.assertNotIn("actions/upload-artifact", publisher)
        self.assertNotIn("actions/download-artifact", publisher)
        self.assertNotIn("TAURI_SIGNING_PRIVATE_KEY", publisher)
        self.assertNotIn("PIXH_HANDOFF_AGE_IDENTITY", publisher)
        self.assertNotIn("git push", publisher)
        self.assertNotIn("gh release", publisher)
        self.assertNotIn("--execute", publisher)
        prepare_input = source.split("      prepare_publication:\n", 1)[1].split(
            "      publish_recipient_sha256:", 1)[0]
        self.assertIn("type: boolean", prepare_input)
        self.assertIn("default: false", prepare_input)
        # This stage has a closed, read-only step set. A later mutation stage
        # must be explicitly added and tested separately, not inferred here.
        self.assertEqual(re.findall(r"(?m)^      - name: (.+)$", publisher), [
            "Checkout exact reviewed main for publisher",
            "Verify exact main and old replacement reservation",
            "Prepare independently pinned publisher tools and public policy",
            "Collect only exact authenticated signed ciphertext and original handoff digests",
            "Verify incoming signed native PQ ciphertext",
            "Decrypt and independently verify signed set in protected publisher custody",
            "Verify fresh exact old rollback bytes and read-only final replacement plan",
        ])
        self.assertEqual(re.findall(
            r"(?m)^\s*(?:run: )?python release/hosted_protected_publisher\.py (\S+)$",
            publisher), ["setup", "collect", "inspect", "decrypt", "rollback-plan"])
        checkout = self._workflow_step(publisher, "Checkout exact reviewed main for publisher")
        self.assertIn("persist-credentials: false", checkout)
        self.assertIn("ref: ${{ needs.verify.outputs.commit }}", checkout)
        check = self._workflow_step(publisher, "Verify exact main and old replacement reservation")
        self.assertIn('test "$GITHUB_REF" = refs/heads/main', check)
        self.assertIn('test "$(git rev-parse HEAD)" = "$PIXH_EXPECTED_SOURCE"', check)
        self.assertIn('test "$(git rev-parse HEAD^{tree})" = "$PIXH_EXPECTED_TREE"', check)
        self.assertIn("release/replacement_preflight.py --source-commit", check)
        self.assertEqual(publisher.count(
            "git ls-remote --exit-code https://github.com/ojbkxc/Pixh.git refs/heads/main"), 2)
        self.assertLess(publisher.index("name: Verify incoming signed native PQ ciphertext"),
                        publisher.index("name: Decrypt and independently verify signed set in protected publisher custody"))
        self.assertLess(publisher.index("name: Decrypt and independently verify signed set in protected publisher custody"),
                        publisher.index("name: Verify fresh exact old rollback bytes and read-only final replacement plan"))

    def test_execution_is_separate_owner_approved_write_job(self):
        source = WORKFLOW.read_text(encoding="utf-8")
        readonly, executor = source.split("\n  execute_publication:\n", 1)
        header = executor.split("    steps:\n", 1)[0]
        self.assertIn("needs: [verify, build, sign, publish]", header)
        self.assertIn("if: needs.verify.outputs.intent == 'encrypt-replacement-v1.0.1' && inputs.sign_after_encryption == true && inputs.prepare_publication == true && inputs.execute_publication == true",
                      header)
        self.assertIn("environment: pixh-production-publishing", header)
        self.assertIn("permissions:\n      contents: write\n      actions: read", header)
        self.assertIn("PIXH_PUBLISH_READY: ${{ vars.PIXH_PUBLISH_READY }}", header)
        self.assertNotIn("contents: write", readonly)
        self.assertNotIn("PIXH_PUBLICATION_WRITE_TOKEN", readonly)
        self.assertNotIn("execute_v101_publication.py", readonly)
        self.assertNotIn("actions/upload-artifact", executor)
        self.assertNotIn("actions/download-artifact", executor)
        self.assertNotIn("TAURI_SIGNING_PRIVATE_KEY", executor)
        self.assertNotIn("PIXH_HANDOFF_AGE_IDENTITY", executor)
        execute_input = source.split("      execute_publication:\n", 1)[1].split(
            "      publish_recipient_sha256:", 1)[0]
        self.assertIn("type: boolean", execute_input)
        self.assertIn("default: false", execute_input)
        checkout = self._workflow_step(executor, "Checkout exact reviewed main for publisher")
        self.assertIn("persist-credentials: false", checkout)
        self.assertIn("ref: ${{ needs.verify.outputs.commit }}", checkout)
        self.assertEqual(re.findall(r"(?m)^      - name: (.+)$", executor), [
            "Require separately approved owner maintenance and verified proof digests",
            "Checkout exact reviewed main for publisher",
            "Verify exact main and old replacement reservation",
            "Prepare independently pinned publisher tools and public policy",
            "Collect only exact authenticated signed ciphertext and original handoff digests",
            "Verify incoming signed native PQ ciphertext",
            "Decrypt and independently verify signed set in protected publisher custody",
            "Verify fresh exact old rollback bytes and read-only final replacement plan",
            "Require independently reconstructed plan equal to prior protected proof",
            "Execute explicitly authorized maintenance against exact verified plan",
        ])
        self.assertEqual(re.findall(
            r"(?m)^\s*(?:run: )?python release/hosted_protected_publisher\.py (\S+)$",
            executor), ["setup", "collect", "inspect", "decrypt", "rollback-plan"])
        final = self._workflow_step(
            executor, "Execute explicitly authorized maintenance against exact verified plan")
        self.assertEqual(executor.count("PIXH_PUBLICATION_WRITE_TOKEN"), 1)
        self.assertIn("PIXH_PUBLICATION_WRITE_TOKEN: ${{ github.token }}", final)
        self.assertIn("PIXH_PUBLICATION_ENVIRONMENT: pixh-production-publishing", final)
        self.assertIn("release/execute_v101_publication.py --execute-publication", final)
        for arg, value in (("plan-sha256", "PROOF_PLAN_SHA256"),
                           ("rollback-receipt-sha256", "PROOF_ROLLBACK_SHA256"),
                           ("signed-set-sha256", "PROOF_SIGNED_SET_SHA256")):
            self.assertIn(f'--{arg} "${value}"', final)
        self.assertEqual(executor.count("release/execute_v101_publication.py"), 1)
        # GitHub's token is job-scoped: every alias in this execution job is
        # write-capable, despite its name. The independent proof job is read
        # only. Here require exact earlier read-only helpers, no credential
        # persistence, and the named executor alias only in the final step;
        # never pretend these names create narrower step-level token scopes.
        self.assertEqual(re.findall(r"(?m)^          ([A-Z_]+): \$\{\{ github.token \}\}$",
                                    executor),
                         ["GH_TOKEN", "PIXH_ACTIONS_READ_TOKEN", "GH_TOKEN",
                          "PIXH_PUBLICATION_WRITE_TOKEN"])
        self.assertIn("GH_TOKEN: ${{ github.token }}",
                      self._workflow_step(executor, "Verify exact main and old replacement reservation"))
        self.assertIn("PIXH_ACTIONS_READ_TOKEN: ${{ github.token }}",
                      self._workflow_step(executor, "Collect only exact authenticated signed ciphertext and original handoff digests"))
        self.assertIn("GH_TOKEN: ${{ github.token }}",
                      self._workflow_step(executor, "Verify fresh exact old rollback bytes and read-only final replacement plan"))
        proof = readonly.split("\n  publish:\n", 1)[1]
        for key in ("plan_sha256", "rollback_receipt_sha256", "signed_set_sha256"):
            self.assertIn(f"{key}: ${{{{ steps.publisher_plan.outputs.{key} }}}}", proof)
            self.assertIn(f"${{{{ needs.publish.outputs.{key} }}}}", final)

    @unittest.skipUnless(os.name != "nt" and shutil.which("bash"), "POSIX Bash required")
    def test_execution_maintenance_and_independent_proof_digests_fail_closed(self):
        source = WORKFLOW.read_text(encoding="utf-8")
        executor = source.split("\n  execute_publication:\n", 1)[1]
        maintenance = self._workflow_script(
            executor, "Require separately approved owner maintenance and verified proof digests")
        match = self._workflow_script(
            executor, "Require independently reconstructed plan equal to prior protected proof")
        base = self._encrypted_env() | dict(
            PIXH_PUBLISH_READY="true", PIXH_EXECUTE_PUBLICATION="true",
            PROOF_PLAN_SHA256="1" * 64, PROOF_ROLLBACK_SHA256="2" * 64,
            PROOF_SIGNED_SET_SHA256="3" * 64, CURRENT_PLAN_SHA256="1" * 64,
            CURRENT_ROLLBACK_SHA256="2" * 64, CURRENT_SIGNED_SET_SHA256="3" * 64)
        for script, changes in (
            (maintenance, ({"PIXH_PUBLISH_READY": "false"}, {"PIXH_PUBLISH_READY": ""},
                           {"PIXH_EXECUTE_PUBLICATION": "false"}, {"GITHUB_ACTOR": "other"},
                           {"GITHUB_ACTOR_ID": "48278854"}, {"GITHUB_TRIGGERING_ACTOR": "other"},
                           {"GITHUB_RUN_ATTEMPT": "2"}, {"PROOF_PLAN_SHA256": ""},
                           {"PROOF_ROLLBACK_SHA256": "A" * 64},
                           {"PROOF_SIGNED_SET_SHA256": "0" * 63})),
            (match, ({"CURRENT_PLAN_SHA256": "0" * 64}, {"CURRENT_ROLLBACK_SHA256": "0" * 64},
                     {"CURRENT_SIGNED_SET_SHA256": "0" * 64}, {"PROOF_PLAN_SHA256": ""},
                     {"PROOF_ROLLBACK_SHA256": "A" * 64}, {"PROOF_SIGNED_SET_SHA256": "0" * 63})),
        ):
            for change in ({}, *changes):
                with self.subTest(change=change):
                    result = subprocess.run(
                        [shutil.which("bash"), "--noprofile", "--norc", "-c", script],
                        env=base | change, capture_output=True, timeout=5)
                    self.assertEqual(result.returncode == 0, not change)

    def test_product_install_and_strict_local_receipts_preserved(self):
        source = WORKFLOW.read_text(encoding="utf-8")
        self.assertIn("private_product_build.py", source)
        self.assertIn("PIXH_ALLOW_DISPOSABLE_SYSTEM_INSTALL=1", source)
        self.assertEqual(source.count("--normal-launch --model-runtime-product --system-install"), 2)
        self.assertIn("export_unsigned_release.py stage-asset", source)
        self.assertIn("--require-product-installed", source)
        self.assertIn("native_smoke_ci.py catalog", source)
        self.assertIn("native_smoke_ci.py transcript", source)

    @unittest.skipUnless(os.name != "nt" and shutil.which("bash"), "POSIX Bash required")
    def test_guard_evaluates_exact_dispatch_fail_closed(self):
        script = self._workflow_script(
            WORKFLOW.read_text(encoding="utf-8"), "Evaluate release trigger and intent")
        cases = (
            ("workflow_dispatch", "verify-only", C, TAG, True),
            ("workflow_dispatch", "verify-only", "", TAG, False),
            ("workflow_dispatch", "verify-only", T, TAG, False),
            ("workflow_dispatch", "verify-only", C, "v01.0.0", False),
            ("workflow_dispatch", "verify-only", C, "", False),
            ("workflow_dispatch", "unsigned-release", C, TAG, False),
            ("workflow_dispatch", "unsigned-draft", C, TAG, False),
            ("push", "verify-only", C, TAG, False),
        )
        for event, intent, expected, tag, allowed in cases:
            with self.subTest(event=event, intent=intent, expected=expected, tag=tag):
                self._assert_dispatch(script, self._dispatch_env() | dict(
                    GITHUB_EVENT_NAME=event, RELEASE_INTENT=intent,
                    EXPECTED_COMMIT=expected, RELEASE_TAG=tag), allowed)
        # Old intents must remain exclusive and must never sign.
        for change in ({"HANDOFF_TREE": "c" * 40}, {"HANDOFF_RECIPIENT_SHA256": "f" * 64},
                       {"SIGN_AFTER": "true", "SIGNING_READY": "true",
                        "PUBLISH_RECIPIENT_SHA256": "1" * 64,
                        "UPDATER_KEY_FINGERPRINT": "2" * 64},
                       {"SIGN_AFTER": ""}, {"PREPARE_PUBLICATION": "true"},
                       {"PREPARE_PUBLICATION": ""}, {"EXECUTE_PUBLICATION": "true"},
                       {"EXECUTE_PUBLICATION": ""}, {"PUBLISH_RECIPIENT_SHA256": "1" * 64},
                       {"UPDATER_KEY_FINGERPRINT": "2" * 64}):
            with self.subTest(change=change):
                self._assert_dispatch(script, self._dispatch_env() | change, False)

    @unittest.skipUnless(os.name != "nt" and shutil.which("bash"), "POSIX Bash required")
    def test_replacement_requires_four_targets_exact_source_and_exclusive_inputs(self):
        script = self._workflow_script(
            WORKFLOW.read_text(encoding="utf-8"), "Evaluate release trigger and intent")
        base = self._replacement_env()
        cases = ({}, {"TARGET_SELECTION": "windows-x64"}, {"RELEASE_TAG": TAG},
                 {"OLD_COMMIT": C}, {"OLD_TAG_OBJECT": ""},
                 {"OLD_RELEASE_ID": "0"}, {"BACKUP_MANIFEST": ""},
                 {"BACKUP_ARCHIVE": ""}, {"RELEASE_INTENT": "verify-only"},
                 {"HANDOFF_TREE": "c" * 40}, {"HANDOFF_RECIPIENT_SHA256": "f" * 64},
                 {"SIGN_AFTER": "true", "SIGNING_READY": "true",
                  "PUBLISH_RECIPIENT_SHA256": "1" * 64, "UPDATER_KEY_FINGERPRINT": "2" * 64},
                 {"UPDATER_KEY_FINGERPRINT": "2" * 64},
                 {"PREPARE_PUBLICATION": "true"}, {"PREPARE_PUBLICATION": ""},
                 {"EXECUTE_PUBLICATION": "true"}, {"EXECUTE_PUBLICATION": ""})
        for mutations in cases:
            with self.subTest(mutations=mutations):
                self._assert_dispatch(script, base | mutations, not mutations)

    @unittest.skipUnless(os.name != "nt" and shutil.which("bash"), "POSIX Bash required")
    def test_ciphertext_intent_requires_exact_main_repository_run_and_approval(self):
        script = self._workflow_script(
            WORKFLOW.read_text(encoding="utf-8"), "Evaluate release trigger and intent")
        base = self._encrypted_env()
        self._assert_dispatch(script, base, True)
        for change in (
            {"GITHUB_EVENT_NAME": "push"}, {"GITHUB_REF": "refs/heads/review"},
            {"GITHUB_REPOSITORY": "other/Pixh"}, {"GITHUB_REPOSITORY_ID": "1519224816"},
            {"EXPECTED_COMMIT": T}, {"GITHUB_SHA": T}, {"RELEASE_TAG": TAG},
            {"TARGET_SELECTION": "linux-x64"}, {"OLD_COMMIT": C},
            {"OLD_RELEASE_ID": "0"}, {"BACKUP_MANIFEST": "x" * 64},
            {"BACKUP_ARCHIVE": ""}, {"HANDOFF_READY": "false"}, {"HANDOFF_READY": ""},
            {"HANDOFF_TREE": ""}, {"HANDOFF_TREE": "A" * 40},
            {"HANDOFF_RECIPIENT_SHA256": ""}, {"HANDOFF_RECIPIENT_SHA256": "A" * 64},
            {"GITHUB_RUN_ID": "0"}, {"GITHUB_RUN_ID": "01"},
            {"GITHUB_RUN_ATTEMPT": ""}, {"GITHUB_RUN_ATTEMPT": "0"},
            {"SIGN_AFTER": ""}, {"SIGN_AFTER": "True"},
            {"PREPARE_PUBLICATION": "true"}, {"PREPARE_PUBLICATION": ""},
            {"PREPARE_PUBLICATION": "True"}, {"EXECUTE_PUBLICATION": "true"},
            {"EXECUTE_PUBLICATION": ""}, {"EXECUTE_PUBLICATION": "True"},
            {"PUBLISH_RECIPIENT_SHA256": "1" * 64}, {"UPDATER_KEY_FINGERPRINT": "2" * 64},
        ):
            with self.subTest(change=change):
                self._assert_dispatch(script, base | change, False)
        # Explicit opt-in with independent readiness and distinct verified
        # public fingerprints is the only additional valid branch.
        signed = base | dict(SIGN_AFTER="true", SIGNING_READY="true",
                             PUBLISH_RECIPIENT_SHA256="1" * 64,
                             UPDATER_KEY_FINGERPRINT="2" * 64)
        self._assert_dispatch(script, signed, True)
        self._assert_dispatch(script, signed | {"PREPARE_PUBLICATION": "true"}, True)
        self._assert_dispatch(script, signed | {"EXECUTE_PUBLICATION": "true"}, False)
        execute = signed | {"PREPARE_PUBLICATION": "true", "EXECUTE_PUBLICATION": "true"}
        self._assert_dispatch(script, execute, True)
        for change in ({"EXECUTE_PUBLICATION": ""}, {"EXECUTE_PUBLICATION": "True"},
                       {"PREPARE_PUBLICATION": "false"}, {"SIGN_AFTER": "false"},
                       {"GITHUB_ACTOR": "other"}, {"GITHUB_ACTOR_ID": "48278854"},
                       {"GITHUB_TRIGGERING_ACTOR": "other"}, {"GITHUB_RUN_ATTEMPT": "2"},
                       {"GITHUB_REF": "refs/heads/review"}):
            with self.subTest(executor_change=change):
                self._assert_dispatch(script, execute | change, False)
        for change in ({"PREPARE_PUBLICATION": ""}, {"PREPARE_PUBLICATION": "True"},
                       {"PREPARE_PUBLICATION": "true", "SIGN_AFTER": "false"},
                       {"PREPARE_PUBLICATION": "true", "SIGNING_READY": "false"}):
            with self.subTest(publisher_change=change):
                self._assert_dispatch(script, signed | change, False)
        for change in ({"SIGNING_READY": "false"}, {"SIGNING_READY": ""},
                       {"PUBLISH_RECIPIENT_SHA256": "f" * 64},
                       {"PUBLISH_RECIPIENT_SHA256": ""},
                       {"UPDATER_KEY_FINGERPRINT": ""},
                       {"UPDATER_KEY_FINGERPRINT": "A" * 64}):
            with self.subTest(change=change):
                self._assert_dispatch(script, signed | change, False)

    @unittest.skipUnless(os.name != "nt" and shutil.which("bash") and shutil.which("python3"),
                         "POSIX Bash and Python required")
    def test_ciphertext_checkout_rechecks_tree_main_and_recipient_bytes(self):
        # Evaluate the actual checkout identity prelude, through its single
        # encrypted branch. Substitute only git with an isolated deterministic
        # function; no network, credentials, or actual release lookup.
        script = self._workflow_script(
            WORKFLOW.read_text(encoding="utf-8"), "Validate tag, identity, and build matrix")
        first, separator, _ = script.partition("\nfi\n")
        self.assertTrue(separator)
        self.assertIn('test "$SOURCE_TREE" = "$HANDOFF_TREE"', first)
        self.assertIn("hashlib.sha256", first)
        git = """git() {
    case "$*" in
        'rev-parse HEAD') printf '%s\\n' "$FIXTURE_HEAD" ;;
        'rev-parse HEAD^{tree}') printf '%s\\n' "$FIXTURE_TREE" ;;
        'ls-remote --exit-code https://github.com/ojbkxc/Pixh.git refs/heads/main')
            printf '%s\\trefs/heads/main\\n' "$FIXTURE_REMOTE" ;;
        *) return 2 ;;
    esac
}
"""
        recipient = "age1pq1" + "a" * 100
        base = self._encrypted_env() | dict(
            FIXTURE_HEAD=C, FIXTURE_TREE="c" * 40, FIXTURE_REMOTE=C,
            HANDOFF_RECIPIENT=recipient,
            HANDOFF_RECIPIENT_SHA256=hashlib.sha256(recipient.encode("ascii")).hexdigest())
        for change, allowed in (
            ({}, True), ({"FIXTURE_HEAD": T}, False), ({"FIXTURE_TREE": T}, False),
            ({"FIXTURE_REMOTE": T}, False), ({"HANDOFF_TREE": T}, False),
            ({"HANDOFF_RECIPIENT_SHA256": "0" * 64}, False),
            ({"HANDOFF_RECIPIENT": "age1traditional"}, False),
            ({"HANDOFF_RECIPIENT": recipient + "!"}, False),
        ):
            with self.subTest(change=change):
                result = subprocess.run(
                    [shutil.which("bash"), "--noprofile", "--norc", "-c",
                     git + first + "\nfi\n"],
                    env=base | change, capture_output=True, timeout=5)
                self.assertEqual(result.returncode == 0, allowed)


class TagProofTests(unittest.TestCase):
    def test_exact_lightweight_and_annotated(self):
        self.assertEqual(guard.parse_remote_tag(C + "\t" + REF, TAG, C, C), C)
        self.assertEqual(guard.parse_remote_tag(T + "\t" + REF + "\n" +
                                              C + "\t" + REF + "^{}", TAG, C, T), T)

    def test_remote_missing_mismatch_ambiguity(self):
        for raw, obj in (("", C), (T + "\t" + REF, C),
                         (T + "\t" + REF, T),
                         (T + "\t" + REF + "\n" + T + "\t" + REF + "^{}", T),
                         (C + "\t" + REF + "\n" + C + "\t" + REF, C),
                         (C + "\t" + REF + "\n" + C + "\t" + REF + "^{}", C),
                         (C + "\trefs/heads/main", C)):
            with self.subTest(raw=raw, obj=obj), self.assertRaises(ValueError):
                guard.parse_remote_tag(raw, TAG, C, obj)

    @unittest.skipUnless(shutil.which("git"), "Git required")
    def test_real_local_git_lightweight_and_annotated_dereference(self):
        # Local temporary repository only, no network or real tags.
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            def git(*args):
                return subprocess.run(["git", *args], cwd=root, check=True,
                                      capture_output=True, text=True).stdout.strip()
            git("init")
            git("-c", "user.name=Synthetic Test", "-c", "user.email=test@example.invalid",
                "commit", "--allow-empty", "-m", "fixture")
            commit = git("rev-parse", "HEAD")
            for name, annotated in (("v8.0.1", False), ("v8.0.2", True)):
                if annotated:
                    git("-c", "user.name=Synthetic Test", "-c", "user.email=test@example.invalid",
                        "tag", "-a", name, "-m", "fixture")
                else:
                    git("tag", name)
                ref = "refs/tags/" + name
                oid = git("rev-parse", "--verify", ref)
                remote = git("ls-remote", "--exit-code", str(root), ref, ref + "^{}")
                self.assertEqual(guard.parse_remote_tag(remote, name, commit, oid), oid)

    def test_only_http_404_absence_allowed(self):
        opener = Mock()
        for status in (404, 301, 401, 403, 429, 500):
            opener.open.side_effect = HTTPError(
                "https://api.github.com/", status, "test", {}, io.BytesIO())
            if status == 404:
                guard.require_absent_release(TAG, "synthetic-test-token", opener)
                request = opener.open.call_args.args[0]
                self.assertEqual(request.get_method(), "GET")
                self.assertTrue(request.full_url.endswith("/releases/tags/" + TAG))
                self.assertEqual(request.host, "api.github.com")
            else:
                with self.assertRaises(ValueError):
                    guard.require_absent_release(TAG, "synthetic-test-token", opener)
        opener.open.side_effect = URLError("test")
        with self.assertRaises(ValueError):
            guard.require_absent_release(TAG, "synthetic-test-token", opener)
        opener.open.side_effect = None
        from unittest.mock import MagicMock
        opener.open.return_value = MagicMock()
        with self.assertRaisesRegex(ValueError, "release-already-exists"):
            guard.require_absent_release(TAG, "synthetic-test-token", opener)
        opener.reset_mock()
        with self.assertRaises(ValueError):
            guard.require_absent_release(TAG, "", opener)
        opener.open.assert_not_called()

    def test_exact_hosted_source_and_tag_object_recheck(self):
        env = dict(GITHUB_EVENT_NAME="workflow_dispatch", GITHUB_ACTIONS="true",
                   RUNNER_ENVIRONMENT="github-hosted", GITHUB_REPOSITORY="ojbkxc/Pixh",
                   GITHUB_SHA=C, GH_TOKEN="synthetic-test-token")
        with patch.dict(os.environ, env, clear=True), \
                patch.object(guard, "git", side_effect=[C, T, C,
                     T + "\t" + REF + "\n" + C + "\t" + REF + "^{}"]) as git, \
                patch.object(guard, "require_absent_release") as absence:
            self.assertEqual(guard.verify(TAG, C, T), T)
            self.assertEqual(git.call_count, 4)
            absence.assert_called_once()
        for bad_env in ({"GITHUB_SHA": T}, {"GITHUB_EVENT_NAME": "push"},
                        {"GITHUB_REPOSITORY": "other/Pixh"},
                        {"RUNNER_ENVIRONMENT": "self-hosted"}):
            with patch.dict(os.environ, env | bad_env, clear=True), \
                    patch.object(guard, "git") as git:
                with self.assertRaises(ValueError):
                    guard.verify(TAG, C)
                git.assert_not_called()
        with patch.dict(os.environ, env, clear=True), \
                patch.object(guard, "git", side_effect=[C, T, C]) as git, \
                patch.object(guard, "require_absent_release") as absence:
            with self.assertRaises(ValueError):
                guard.verify(TAG, C, C)
            absence.assert_not_called()
            self.assertEqual(git.call_count, 3)


if __name__ == "__main__":
    unittest.main()
