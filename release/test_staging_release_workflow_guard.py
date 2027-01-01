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
REF = "refs/tags/v1.0.2"
TAG = "v1.0.2"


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
                    GITHUB_RUN_ATTEMPT="1", EXPECTED_COMMIT=C,
                    RELEASE_INTENT="verify-only", RELEASE_TAG=TAG,
                    TARGET_SELECTION="all", OLD_TAG_OBJECT="", OLD_COMMIT="",
                    OLD_RELEASE_ID="", BACKUP_MANIFEST="", BACKUP_ARCHIVE="",
                    HANDOFF_TREE="", HANDOFF_RECIPIENT_SHA256="", HANDOFF_READY="",
                    SIGN_AFTER="false", SIGNING_READY="",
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
                         ["read", "read", "read"])
        for forbidden in ("contents: write", "actions: write", "  push:", "  publish:",
                          "gh release", "unsigned-draft", "unsigned-release",
                          "actions/download-artifact", "--clobber", "GITHUB_SHA:",
                          "git push", "git tag ", "git update-ref"):
            self.assertNotIn(forbidden, source)
        self.assertIn("fetch-depth: 0", source)
        self.assertEqual(source.count("release/release_verify_only.py --verify-tag"), 2)
        self.assertIn('--tag-object "$TAG_OBJECT"', source)
        # Signer adds two independent old-release reservation checks.
        self.assertEqual(source.count("release/replacement_preflight.py --source-commit"), 5)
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
        signer = source.split("\n  sign:\n", 1)[1]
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
        unsigned, signer = source.split("\n  sign:\n", 1)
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
        self.assertLess(signer.index("name: Verify all incoming native PQ ciphertexts"),
                        signer.index("name: Decrypt only trusted ciphertext in protected custody"))
        self.assertLess(signer.index("name: Verify all four decrypted product candidates before signing"),
                        signer.index("name: Sign exact installers with independent Pixh updater key"))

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
                       {"SIGN_AFTER": ""}, {"PUBLISH_RECIPIENT_SHA256": "1" * 64},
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
                 {"UPDATER_KEY_FINGERPRINT": "2" * 64})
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
