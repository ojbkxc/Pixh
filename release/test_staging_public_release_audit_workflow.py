"""The public install audit never publishes or mutates the released assets."""
from pathlib import Path
import re
import unittest


WORKFLOW = Path(__file__).resolve().parents[1] / ".github/workflows/public-release-audit.yml"


class PublicReleaseAuditWorkflowTest(unittest.TestCase):
    def test_manual_only_read_only_no_artifact_outputs(self):
        source = WORKFLOW.read_text(encoding="utf-8")
        events = source.split("\non:\n", 1)[1].split("\npermissions:\n", 1)[0]
        self.assertEqual(re.findall(r"^  ([a-z_]+):", events, re.MULTILINE), ["workflow_dispatch"])
        self.assertIn("permissions:\n  contents: read\n  actions: read\n", source)
        for forbidden in ("contents: write", "actions: write", "upload-artifact@", "gh release ", "gh api ", "git push", "GITHUB_SHA:", "cargo build"):
            self.assertNotIn(forbidden, source)
        self.assertEqual(set(re.findall(r"^          - platform: ([a-z0-9-]+)$", source, re.MULTILINE)), {"linux-x64", "windows-x64", "macos-x64", "macos-arm64"})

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


if __name__ == "__main__":
    unittest.main()
