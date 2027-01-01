import io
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
    def test_verify_only_no_public_custody_or_mutation(self):
        source = WORKFLOW.read_text(encoding="utf-8")
        self.assertIn("permissions:\n  contents: read\n", source)
        for forbidden in ("contents: write", "  push:", "  publish:",
                          "gh release", "unsigned-draft", "unsigned-release",
                          "actions/upload-artifact", "actions/download-artifact",
                          "--clobber", "GITHUB_SHA:"):
            self.assertNotIn(forbidden, source)
        self.assertIn("fetch-depth: 0", source)
        self.assertEqual(source.count("release/release_verify_only.py --verify-tag"), 2)
        self.assertIn('--tag-object "$TAG_OBJECT"', source)
        self.assertEqual(source.count("release/replacement_preflight.py --source-commit"), 3)
        self.assertIn('test "$TARGET_SELECTION" = all', source)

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
        source = WORKFLOW.read_text(encoding="utf-8")
        section = source.split("- name: Evaluate release trigger and intent", 1)[1]
        script = section.split("        run: |\n", 1)[1].split("      - name:", 1)[0]
        script = "\n".join(line[10:] for line in script.splitlines() if line.startswith("          "))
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
            with tempfile.TemporaryDirectory() as tmp:
                out_file = Path(tmp) / "github_output"
                env = os.environ.copy()
                env.pop("BASH_ENV", None)
                env.update(GITHUB_EVENT_NAME=event, GITHUB_SHA=C,
                           GITHUB_OUTPUT=str(out_file), RELEASE_INTENT=intent,
                           EXPECTED_COMMIT=expected, RELEASE_TAG=tag,
                           OLD_TAG_OBJECT="", OLD_COMMIT="", OLD_RELEASE_ID="",
                           BACKUP_MANIFEST="", BACKUP_ARCHIVE="", TARGET_SELECTION="all")
                with self.subTest(event=event, intent=intent, expected=expected, tag=tag):
                    result = subprocess.run(
                        [shutil.which("bash"), "--noprofile", "--norc", "-c", script],
                        env=env, capture_output=True, timeout=5)
                    self.assertEqual(result.returncode == 0, allowed)
                    if allowed:
                        self.assertEqual(out_file.read_text().splitlines(),
                                         ["intent=verify-only", f"tag={TAG}", f"commit={C}"])

    @unittest.skipUnless(os.name != "nt" and shutil.which("bash"), "POSIX Bash required")
    def test_replacement_requires_four_targets_exact_source_and_exclusive_inputs(self):
        source = WORKFLOW.read_text(encoding="utf-8")
        section = source.split("- name: Evaluate release trigger and intent", 1)[1]
        script = section.split("        run: |\n", 1)[1].split("      - name:", 1)[0]
        script = "\n".join(line[10:] for line in script.splitlines() if line.startswith("          "))
        base = dict(GITHUB_EVENT_NAME="workflow_dispatch", GITHUB_SHA=C,
                    EXPECTED_COMMIT=C, RELEASE_INTENT="verify-replacement-v1.0.1",
                    RELEASE_TAG="v1.0.1", TARGET_SELECTION="all", OLD_TAG_OBJECT=T,
                    OLD_COMMIT=T, OLD_RELEASE_ID="505612377",
                    BACKUP_MANIFEST="d" * 64, BACKUP_ARCHIVE="e" * 64)
        cases = ({}, {"TARGET_SELECTION": "windows-x64"}, {"RELEASE_TAG": TAG},
                 {"OLD_COMMIT": C}, {"OLD_TAG_OBJECT": ""},
                 {"OLD_RELEASE_ID": "0"}, {"BACKUP_MANIFEST": ""},
                 {"BACKUP_ARCHIVE": ""}, {"RELEASE_INTENT": "verify-only"})
        for mutations in cases:
            with tempfile.TemporaryDirectory() as tmp, self.subTest(mutations=mutations):
                env = os.environ.copy()
                env.pop("BASH_ENV", None)
                env.update(base | mutations | {"GITHUB_OUTPUT": str(Path(tmp) / "output")})
                result = subprocess.run(
                    [shutil.which("bash"), "--noprofile", "--norc", "-c", script],
                    env=env, capture_output=True, timeout=5)
                self.assertEqual(result.returncode == 0, not mutations)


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
