import os
import re
import shutil
import subprocess
import unittest
from pathlib import Path


WORKFLOW = Path(__file__).resolve().parents[1] / ".github/workflows/release.yml"


class ReleaseWorkflowGuardTests(unittest.TestCase):
    def test_dispatch_only_and_no_public_transfers(self):
        source = WORKFLOW.read_text(encoding="utf-8")
        events = source.split("\non:\n", 1)[1].split("\npermissions:\n", 1)[0]
        self.assertEqual(re.findall(r"^  ([a-z_]+):", events, re.MULTILINE), ["workflow_dispatch"])
        self.assertNotIn("  push:", source)
        self.assertIn("default: verify-only", events)
        self.assertNotIn("contents: write", source)
        for unsafe in ("upload-artifact@", "download-artifact@", "gh release ", "GH_TOKEN:", "  publish:"):
            self.assertNotIn(unsafe, source)
        self.assertNotIn("GITHUB_SHA:", source)
        self.assertNotIn("refs/tags/", source)

    def test_exact_sha_and_publication_disabled_before_checkout(self):
        source = WORKFLOW.read_text(encoding="utf-8")
        guard, rest = source.split("- name: Checkout exact reviewed source", 1)
        self.assertIn('test "$GITHUB_EVENT_NAME" = workflow_dispatch', guard)
        self.assertIn('if [ "$RELEASE_INTENT" != verify-only ]; then', guard)
        self.assertIn("exit 1", guard)
        self.assertIn('[[ "$EXPECTED_COMMIT" =~ ^[0-9a-f]{40}$ ]]', guard)
        self.assertIn('test "$EXPECTED_COMMIT" = "$GITHUB_SHA"', guard)
        self.assertIn('test "$EXPECTED_COMMIT" = "$HEAD_COMMIT"', rest)
        self.assertIn('test "$GITHUB_SHA" = "$HEAD_COMMIT"', rest)
        self.assertIn("private_candidate.py --platform", rest)
        self.assertNotIn("stage-asset", rest)
        self.assertNotIn("finalize", rest)


    @unittest.skipUnless(os.name != "nt" and shutil.which("bash"), "POSIX Bash required")
    def test_guard_executes_fail_closed_on_dummy_environment_only(self):
        source = WORKFLOW.read_text(encoding="utf-8")
        section = source.split("- name: Require private verification (no upload or publishing)", 1)[1]
        script = section.split("        run: |\n", 1)[1].split("      - name:", 1)[0]
        script = "\n".join(line[10:] for line in script.splitlines() if line.startswith("          "))
        commit = "a" * 40
        for event, intent, expected, actual, allowed in (
            ("workflow_dispatch", "verify-only", commit, commit, True),
            ("push", "verify-only", commit, commit, False),
            ("workflow_dispatch", "unsigned-draft", commit, commit, False),
            ("workflow_dispatch", "publish", commit, commit, False),
            ("workflow_dispatch", "verify-only", "main", commit, False),
            ("workflow_dispatch", "verify-only", commit, "b" * 40, False),
        ):
            env = os.environ.copy()
            env.pop("BASH_ENV", None)
            env.update(GITHUB_EVENT_NAME=event, RELEASE_INTENT=intent,
                       EXPECTED_COMMIT=expected, GITHUB_SHA=actual)
            with self.subTest(event=event, intent=intent, expected=expected, actual=actual):
                result = subprocess.run([shutil.which("bash"), "--noprofile", "--norc", "-c", script],
                                        env=env, capture_output=True, timeout=5)
                self.assertEqual(result.returncode == 0, allowed)


if __name__ == "__main__":
    unittest.main()
