"""The public install audit never publishes or mutates the released assets."""
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import unittest
from unittest import mock

import public_release_audit_context as job
from test_private_public_audit_install import api_fixture, fake_context, fake_env

WORKFLOW = Path(__file__).resolve().parents[1] / job.WORKFLOW_PATH
BASH = shutil.which("bash") if os.name != "nt" else None
EXPECTED_ROWS = [
    {"platform": "linux-x64", "runner": "ubuntu-24.04", "arch": "X64"},
    {"platform": "windows-x64", "runner": "windows-2025", "arch": "X64"},
    {"platform": "macos-x64", "runner": "macos-26-intel", "arch": "X64"},
    {"platform": "macos-arm64", "runner": "macos-26", "arch": "ARM64"},
]



class PublicReleaseAuditWorkflowTest(unittest.TestCase):
    def test_manual_only_read_only_no_artifact_outputs(self):
        source = WORKFLOW.read_text(encoding="utf-8")
        events = source.split("\non:\n", 1)[1].split("\npermissions:\n", 1)[0]
        self.assertEqual(re.findall(r"^  ([a-z_]+):", events, re.MULTILINE), ["workflow_dispatch"])
        self.assertIn("permissions:\n  contents: read\n  actions: read\n", source)
        for forbidden in ("contents: write", "actions: write", "upload-artifact@", "gh release ", "gh api ", "git push", "GITHUB_SHA:", "cargo build"):
            self.assertNotIn(forbidden, source)

    def test_exact_source_and_separate_token_step(self):
        source = WORKFLOW.read_text(encoding="utf-8")
        self.assertIn('test "$PIXH_PUBLIC_AUDIT_EXPECTED_WORKFLOW_SHA" = "$GITHUB_SHA"', source)
        self.assertIn('test "$GITHUB_WORKFLOW_SHA" = "$GITHUB_SHA"', source)
        self.assertIn('path: audit-harness', source)
        self.assertIn('ref: 3f89d5fad4ee2b003a7e363e16b02aaf2c4e933d\n          path: published-source', source)
        self.assertEqual(source.count('persist-credentials: false'), 2)
        before, install = source.split('- name: Verify public asset bytes, install, relaunch, and remove', 1)
        self.assertIn('PIXH_PUBLIC_AUDIT_LOOKUP_TOKEN: ${{ github.token }}', before)
        self.assertNotIn('github.token', install)
        self.assertIn('unset ACTIONS_RUNTIME_TOKEN ACTIONS_ID_TOKEN_REQUEST_TOKEN PIXH_PUBLIC_AUDIT_LOOKUP_TOKEN', install)
        self.assertIn('PIXH_PUBLIC_AUDIT_JOB_CONTEXT: ${{ steps.audit_context.outputs.context }}', install)
        self.assertIn('--source-root "$GITHUB_WORKSPACE/published-source"', install)


class PublicAuditSelectionTests(unittest.TestCase):
    def setUp(self):
        self.source = WORKFLOW.read_text(encoding="utf-8")

    def test_exact_choices_nonempty_default_and_windows_matrix(self):
        block = self.source.split("      audit_platform:\n", 1)[1].split("\npermissions:", 1)[0]
        self.assertIn("        required: true\n        default: all\n        type: choice\n"
                      "        options:\n          - all\n          - windows-x64\n", block)
        matrix = re.search(
            r"include: >-\n\s*\$\{\{ fromJSON\(inputs\.audit_platform == 'windows-x64'\n"
            r"\s*&& '(\[[^']+\])'\n\s*\|\| '(\[[^']+\])'\) \}\}", self.source)
        self.assertIsNotNone(matrix)
        self.assertEqual(json.loads(matrix.group(1)), [EXPECTED_ROWS[1]])
        self.assertEqual(json.loads(matrix.group(2)), EXPECTED_ROWS)
        self.assertEqual(self.source.count("    name: Audit public installer (${{ matrix.platform }})"), 1)
        self.assertIn("    runs-on: ${{ matrix.runner }}", self.source)
        self.assertIn("      PIXH_TARGET_PLATFORM: ${{ matrix.platform }}", self.source)
        self.assertIn("          EXPECTED_ARCH: ${{ matrix.arch }}", self.source)
        self.assertIn("  contents: read\n  actions: read", self.source)
        self.assertIn("          ref: 3f89d5fad4ee2b003a7e363e16b02aaf2c4e933d", self.source)

    @unittest.skipUnless(BASH, "local POSIX Bash required; no WSL invocation")
    def test_executed_first_guard_refuses_wrong_or_invalid_selection(self):
        step = self.source.split("      - name: Require matching reviewed manual workflow and hosted runner\n", 1)[1]
        script = step.split("        run: |\n", 1)[1].split("      - name:", 1)[0]
        script = "\n".join(line[10:] for line in script.splitlines()) + "\n"
        for row in EXPECTED_ROWS:
            for selection in ("all", "windows-x64", "", "linux-x64", "WINDOWS-X64", "all "):
                with self.subTest(target=row["platform"], selection=selection):
                    env = fake_env()
                    env.update(AUDIT_SELECTION=selection, EXPECTED_ARCH=row["arch"],
                               RUNNER_ARCH=row["arch"], PIXH_TARGET_PLATFORM=row["platform"])
                    result = subprocess.run([BASH, "--noprofile", "--norc", "-c", script],
                                            env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                            timeout=5)
                    allowed = selection == "all" or (
                        selection == "windows-x64" and row["platform"] == "windows-x64")
                    self.assertEqual(result.returncode == 0, allowed)

    def test_single_windows_live_leaf_context_still_exact(self):
        env = fake_env()
        env.update(PIXH_TARGET_PLATFORM="windows-x64", RUNNER_OS="Windows")
        run, leaf = api_fixture()
        leaf["name"] = "Audit public installer (windows-x64)"
        def read(path):
            return {"total_count": 1, "jobs": [leaf]} if path.endswith("/jobs?per_page=100") else run
        expected = dict(fake_context(), target="windows-x64")
        self.assertEqual(job.resolve_context(env, read), expected)
        # Other platform's hosted identity is not sufficient, even with
        # matching manual selection and workflow SHA.
        env["RUNNER_OS"] = "Linux"
        never = mock.Mock()
        with self.assertRaises(job.PublicAuditContextError):
            job.resolve_context(env, never)
        never.assert_not_called()


if __name__ == "__main__":
    unittest.main()
