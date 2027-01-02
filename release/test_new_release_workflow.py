"""Static + local shell policy tests for new release only. No network/API or tool execution."""
import os
from pathlib import Path
import re
import shutil
import subprocess
import unittest

WORKFLOW = Path(__file__).resolve().parents[1] / ".github/workflows/new-release.yml"
BASH = shutil.which("bash") if os.name != "nt" else None


def job(source, name):
    marker = "\n  " + name + ":\n"
    if source.count(marker) != 1:
        raise AssertionError("missing/ambiguous job")
    return re.split(r"\n  [a-z_]+:\n", source.split(marker, 1)[1], maxsplit=1)[0]


def shell(source, step):
    marker = "      - name: " + step + "\n"
    if source.count(marker) != 1:
        raise AssertionError("missing/ambiguous step")
    body = source.split(marker, 1)[1].split("        run: |\n", 1)[1]
    lines = []
    for line in body.splitlines():
        if line.startswith("          "):
            lines.append(line[10:])
        elif not line.strip():
            lines.append("")
        else:
            break
    return "\n".join(lines) + "\n"


class NewReleaseWorkflowTests(unittest.TestCase):
    def setUp(self):
        self.source = WORKFLOW.read_text(encoding="utf-8")

    def test_exact_new_version_manual_only_not_old_mutation(self):
        s = self.source
        self.assertIn("name: Pixh protected new release\n", s)
        self.assertIn("\non:\n  workflow_dispatch:\n", s)
        for forbidden in ("\n  push:", "\n  pull_request:", "\n  schedule:",
                          "v1.0.1", "rollback", "replacement_preflight",
                          "execute_v101_publication", "git push", "gh release"):
            self.assertNotIn(forbidden, s)
        self.assertEqual(s.count("python release/publish_v103.py --execute-publication"), 1)
        self.assertIn("execute_publication:\n        description:", s)
        self.assertIn("default: false", s.split("      execute_publication:",1)[1].split("\npermissions:",1)[0])

    def test_only_final_protected_job_has_write_and_proof_dependency(self):
        s = self.source
        self.assertIn("\npermissions:\n  contents: read\n  actions: read\n", s)
        self.assertEqual(s.count("contents: write"), 1)
        final = job(s, "execute_publication")
        self.assertIn("    needs: [verify, build, sign, publish]", final)
        self.assertIn("inputs.execute_publication == true", final)
        self.assertIn("    environment: pixh-production-publishing", final)
        self.assertIn("      contents: write", final)
        self.assertIn('test "$PROOF_SIGNED_SET_SHA256" = "$CURRENT_SIGNED_SET_SHA256"', final)
        self.assertIn('test "$GITHUB_RUN_ATTEMPT" = 1', final)
        self.assertLess(final.index("Require independently reconstructed signed set"),
                        final.index("python release/publish_v103.py --execute-publication"))
        for other in ("verify", "build", "sign", "publish"):
            self.assertNotIn("contents: write", job(s, other))
            self.assertNotIn("PIXH_PUBLICATION_WRITE_TOKEN", job(s, other))
        self.assertIn("    environment: pixh-production-signing", job(s, "sign"))
        self.assertIn("    environment: pixh-production-publishing", job(s, "publish"))

    def test_only_exact_ciphertext_uploads_and_scoped_secrets(self):
        s = self.source
        self.assertEqual(s.count("uses: actions/upload-artifact@"), 2)
        self.assertEqual(s.count("uses: actions/upload-artifact@ea165f8d65b6e75b540449e92b4886f43607fa02"), 2)
        build, sign = job(s, "build"), job(s, "sign")
        self.assertIn("path: ${{ runner.temp }}/pixh-encrypted-output/${{ matrix.platform }}.age", build)
        self.assertIn("path: ${{ runner.temp }}/pixh-publishing-ciphertext/pixh-v1.0.3-signed.age", sign)
        self.assertEqual(s.count("overwrite: false"), 2)
        self.assertNotIn("secrets.", job(s, "verify"))
        self.assertNotIn("secrets.", build)
        self.assertEqual(s.count("secrets.TAURI_SIGNING_PRIVATE_KEY }}"), 1)
        self.assertEqual(s.count("secrets.TAURI_SIGNING_PRIVATE_KEY_PASSWORD }}"), 1)
        self.assertEqual(s.count("secrets.PIXH_HANDOFF_AGE_IDENTITY }}"), 1)
        self.assertEqual(s.count("secrets.PIXH_PUBLISH_AGE_IDENTITY }}"), 2)
        for name in ("publish", "execute_publication"):
            self.assertNotIn("TAURI_SIGNING_PRIVATE_KEY", job(s, name))
            self.assertNotIn("PIXH_HANDOFF_AGE_IDENTITY", job(s, name))
        self.assertNotIn("PIXH_PUBLISH_AGE_IDENTITY", sign)

    def test_native_four_platform_gate_and_fresh_absence(self):
        s = self.source
        self.assertIn('release/export_unsigned_release.py matrix --selection all', s)
        self.assertIn('{"windows-x64","linux-x64","macos-x64","macos-arm64"}', s)
        build = job(s, "build")
        for gate in ("cargo clippy --locked -p pixh-desktop", "cargo test --locked -p pixh-desktop",
                     "native_smoke_ci.py catalog", "native_smoke_ci.py transcript",
                     "private_product_build.py --platform", "--normal-launch --model-runtime-product --system-install",
                     "--require-product-installed", "Recheck exact release reservation after native work"):
            self.assertIn(gate, build)
        self.assertLess(build.index("Build and verify unsigned installer"), build.index("Encrypt verified installer handoff"))
        for name in ("verify", "build", "sign", "publish", "execute_publication"):
            self.assertIn("python release/publish_v103.py --preflight", job(s, name))
        self.assertEqual(s.count("python release/hosted_protected_publisher.py verify-new"), 2)
        self.assertIn("python release/signing_handoff.py verify-signed --version 1.0.3", s)
        self.assertIn("python release/sign_verified_candidate.py --version 1.0.3", s)

    def test_ciphertext_stage_context_matches_strict_exporter_guard(self):
        # Encrypt calls the same product receipt validator as stage-asset.
        # Explicit scope must travel to every step; workflows do not inherit
        # the env of the earlier Build and verify step.
        from export_unsigned_release import require_product_workflow_context
        source, tree = "a"*40, "b"*40
        expected = {"PIXH_SIGNING_INTENT": "publish-new-v1.0.3",
                    "PIXH_EXPECTED_SOURCE": source, "PIXH_EXPECTED_TREE": tree}
        expressions = {"needs.verify.outputs.intent": expected["PIXH_SIGNING_INTENT"],
                       "needs.verify.outputs.commit": source, "needs.verify.outputs.tree": tree}
        def validate(block, name):
            actual = {}
            for line in block.splitlines():
                match = re.fullmatch(r" +([A-Z_]+): \$\{\{ ([a-z.]+) \}\}", line)
                if match and match[1] in expected:
                    self.assertIn(match[2], expressions)
                    self.assertNotIn(match[1], actual)
                    actual[match[1]] = expressions[match[2]]
            self.assertEqual(actual, expected)
            env = dict(GITHUB_EVENT_NAME="workflow_dispatch", GITHUB_REF="refs/heads/main",
                GITHUB_REPOSITORY="ojbkxc/Pixh", GITHUB_REPOSITORY_ID="1519224815",
                GITHUB_JOB=name, GITHUB_WORKFLOW_SHA=source,
                GITHUB_WORKFLOW="Pixh protected new release",
                GITHUB_WORKFLOW_REF="ojbkxc/Pixh/.github/workflows/new-release.yml@refs/heads/main",
                GITHUB_ACTOR="ojbkxc", GITHUB_ACTOR_ID="48278853",
                GITHUB_TRIGGERING_ACTOR="ojbkxc", GITHUB_RUN_ATTEMPT="1", **actual)
            require_product_workflow_context(env, "1.0.3", source, tree)
            env.pop("PIXH_SIGNING_INTENT")
            with self.assertRaisesRegex(ValueError, "release-product-new-workflow-context"):
                require_product_workflow_context(env, "1.0.3", source, tree)
        build = job(self.source, "build")
        for step in ("Build and verify unsigned installer", "Encrypt verified installer handoff",
                     "Record ciphertext artifact identity"):
            marker = "      - name: " + step + "\n"
            self.assertEqual(build.count(marker), 1)
            block = build.split(marker, 1)[1].split("      - name: ", 1)[0]
            validate(block, "build")
        for name in ("sign", "publish", "execute_publication"):
            block = job(self.source, name).split("    steps:\n", 1)[0]
            validate(block, name)

    @unittest.skipUnless(BASH, "local POSIX Bash required; no WSL invocation")
    def test_actual_owner_guard_accepts_proof_or_execute_only_exact_inputs(self):
        script = shell(self.source, "Evaluate owner-only new-release trigger and exact intent")
        env = dict(PATH=os.defpath, GITHUB_OUTPUT=os.devnull,
            GITHUB_ACTIONS="true", CI="true", RUNNER_ENVIRONMENT="github-hosted",
            GITHUB_EVENT_NAME="workflow_dispatch", GITHUB_REPOSITORY="ojbkxc/Pixh",
            GITHUB_REPOSITORY_ID="1519224815", GITHUB_REF="refs/heads/main",
            GITHUB_ACTOR="ojbkxc", GITHUB_ACTOR_ID="48278853", GITHUB_TRIGGERING_ACTOR="ojbkxc",
            GITHUB_RUN_ATTEMPT="1", GITHUB_RUN_ID="123", RELEASE_INTENT="publish-new-v1.0.3",
            RELEASE_TAG="v1.0.3", TARGET_SELECTION="all", EXPECTED_COMMIT="a"*40, GITHUB_SHA="a"*40,
            HANDOFF_TREE="b"*40, HANDOFF_RECIPIENT_SHA256="c"*64, PUBLISH_RECIPIENT_SHA256="d"*64,
            UPDATER_KEY_FINGERPRINT="e"*64, HANDOFF_READY="true", SIGNING_READY="true",
            SIGN_AFTER="true", PREPARE_PUBLICATION="true", EXECUTE_PUBLICATION="false")
        def run(values):
            return subprocess.run([BASH, "--noprofile", "--norc", "-c", script],
                env=values, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                stderr=subprocess.PIPE, timeout=10, check=False).returncode
        self.assertEqual(run(env), 0)
        self.assertEqual(run(dict(env, EXECUTE_PUBLICATION="true")), 0)
        for key, value in (("GITHUB_ACTOR_ID","1"), ("GITHUB_TRIGGERING_ACTOR","someone"),
                ("GITHUB_RUN_ATTEMPT","2"), ("GITHUB_REF","refs/heads/review"),
                ("GITHUB_REPOSITORY_ID","1"), ("GITHUB_EVENT_NAME","push"),
                ("RUNNER_ENVIRONMENT","self-hosted"), ("RELEASE_INTENT","verify-only"),
                ("RELEASE_TAG","v1.0.1"), ("TARGET_SELECTION","linux-x64"),
                ("GITHUB_SHA","f"*40), ("HANDOFF_TREE","invalid"),
                ("PUBLISH_RECIPIENT_SHA256","c"*64), ("HANDOFF_READY","false"),
                ("SIGNING_READY","false"), ("SIGN_AFTER","false"),
                ("PREPARE_PUBLICATION","false"), ("EXECUTE_PUBLICATION","yes")):
            with self.subTest(key=key, value=value):
                self.assertNotEqual(run(dict(env, **{key:value})), 0)


if __name__ == "__main__":
    unittest.main()
