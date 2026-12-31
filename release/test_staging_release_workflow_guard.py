import os
import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path


WORKFLOW = Path(__file__).resolve().parents[1] / ".github/workflows/release.yml"


class ReleaseWorkflowGuardTests(unittest.TestCase):
    def test_permissions_and_publish_invariants(self):
        source = WORKFLOW.read_text(encoding="utf-8")
        # Top-level permissions must remain read-only; only publish job may write.
        header = source.split("\njobs:\n", 1)[0]
        self.assertIn("permissions:\n  contents: read\n", header)
        self.assertNotIn("contents: write", header)
        self.assertEqual(source.count("contents: write"), 1)
        publish = source.split("\n  publish:\n", 1)[1]
        self.assertIn("contents: write", publish)
        self.assertIn("if: needs.verify.outputs.publish == 'true'", publish)
        # Never overwrite an existing installer binary on a release.
        self.assertIn('gh release upload "$RELEASE_TAG" "$RUNNER_TEMP/assets/"*\n', publish)
        self.assertNotIn('"$RUNNER_TEMP/assets/"* --clobber', publish)
        self.assertNotIn("GITHUB_SHA:", source)

    def test_build_gates_staging_and_upload_on_publish_output(self):
        source = WORKFLOW.read_text(encoding="utf-8")
        build = source.split("\n  build:\n", 1)[1].split("\n  publish:\n", 1)[0]
        self.assertIn('private_candidate.py --platform "$PIXH_TARGET_PLATFORM" --normal-launch', build)
        self.assertIn('if [ "$SHOULD_PUBLISH" = "true" ]; then', build)
        self.assertIn("export_unsigned_release.py stage-asset", build)
        self.assertEqual(build.count("uses: actions/upload-artifact@"), 2)
        self.assertEqual(build.count("if: needs.verify.outputs.publish == 'true'"), 2)

    @unittest.skipUnless(os.name != "nt" and shutil.which("bash"), "POSIX Bash required")
    def test_guard_evaluates_triggers_and_intents_fail_closed(self):
        source = WORKFLOW.read_text(encoding="utf-8")
        section = source.split("- name: Evaluate release trigger and intent", 1)[1]
        script = section.split("        run: |\n", 1)[1].split("      - name:", 1)[0]
        script = "\n".join(line[10:] for line in script.splitlines() if line.startswith("          "))
        commit = "a" * 40
        cases = (
            ("push", "refs/tags/v1.0.1", "", "", "", True, "v1.0.1", "true", "false"),
            ("push", "refs/heads/main", "", "", "", False, None, None, None),
            ("workflow_dispatch", "refs/heads/main", "verify-only", "", "v1.0.1", True, "v1.0.1", "false", "false"),
            ("workflow_dispatch", "refs/heads/main", "verify-only", commit, "v1.0.1", True, "v1.0.1", "false", "false"),
            ("workflow_dispatch", "refs/heads/main", "unsigned-draft", commit, "v1.0.1", True, "v1.0.1", "true", "true"),
            ("workflow_dispatch", "refs/heads/main", "unsigned-release", commit, "v1.0.1", True, "v1.0.1", "true", "false"),
            ("workflow_dispatch", "refs/heads/main", "publish", commit, "v1.0.1", False, None, None, None),
            ("workflow_dispatch", "refs/heads/main", "unsigned-release", "main", "v1.0.1", False, None, None, None),
            ("workflow_dispatch", "refs/heads/main", "unsigned-release", "b" * 40, "v1.0.1", False, None, None, None),
            ("workflow_dispatch", "refs/heads/main", "unsigned-release", commit, "", False, None, None, None),
        )
        for event, ref, intent, expected, tag, allowed, out_tag, out_pub, out_draft in cases:
            with tempfile.TemporaryDirectory() as tmp:
                out_file = Path(tmp) / "github_output"
                env = os.environ.copy()
                env.pop("BASH_ENV", None)
                env.update(
                    GITHUB_EVENT_NAME=event,
                    GITHUB_REF=ref,
                    GITHUB_SHA=commit,
                    GITHUB_OUTPUT=str(out_file),
                    RELEASE_INTENT=intent,
                    EXPECTED_COMMIT=expected,
                    RELEASE_TAG=tag,
                )
                with self.subTest(event=event, ref=ref, intent=intent, expected=expected, tag=tag):
                    result = subprocess.run(
                        [shutil.which("bash"), "--noprofile", "--norc", "-c", script],
                        env=env,
                        capture_output=True,
                        timeout=5,
                    )
                    self.assertEqual(result.returncode == 0, allowed)
                    if allowed:
                        kv = dict(
                            line.split("=", 1)
                            for line in out_file.read_text(encoding="utf-8").splitlines()
                            if "=" in line
                        )
                        self.assertEqual(kv["tag"], out_tag)
                        self.assertEqual(kv["commit"], commit)
                        self.assertEqual(kv["publish"], out_pub)
                        self.assertEqual(kv["draft"], out_draft)


if __name__ == "__main__":
    unittest.main()
