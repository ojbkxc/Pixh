"""Private Linux project compile/test gate contract; never starts Pixh.

Only the explicitly selected disposable core-parity branch runs the extra
native feature. Subprocess tests substitute a local Cargo recorder, not
the real compiler, local profile, native chooser, package or publisher.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import tomllib
import unittest


ROOT = Path(__file__).resolve().parents[1]
WORKFLOW = ROOT / ".github/workflows/native.yml"
DESKTOP = ROOT / "apps/desktop/src-tauri"
CANDIDATE = "refs/heads/release-candidate/core-parity-20270102-0051"
CONDITION = f"if: runner.os == 'Linux' && github.ref == '{CANDIDATE}'"
FIXTURE = "Verify private Linux project grant fixture"
PRODUCT = "Compile and test Linux project candidate without activation or publishing"
PRODUCT_FEATURES = "native-project-product,tauri/custom-protocol"
OBSERVATION = "Verify private Linux live project grant observation without activation"
OBSERVATION_FEATURES = "native-project-live-grant-observation,tauri/custom-protocol"
LOCAL_BOUNDARY_FEATURES = "native-project-local-tool-boundary,tauri/custom-protocol"
BASH = shutil.which("bash") if os.name != "nt" else None


def step(name):
    source = WORKFLOW.read_text(encoding="utf-8")
    anchor = f"      - name: {name}\n"
    if source.count(anchor) != 1:
        raise AssertionError("exact project gate missing or ambiguous")
    section = source.split(anchor, 1)[1].split("\n      - ", 1)[0]
    header, body = section.split("        run: |\n", 1)
    lines = []
    for line in body.splitlines():
        if not line.startswith("          "):
            raise AssertionError("unexpected project gate shell indentation")
        lines.append(line[10:])
    return header, "\n".join(lines) + "\n"


class PrivateProjectCandidateGateTests(unittest.TestCase):
    def test_exact_candidate_scope_and_feature_overlay(self):
        for name in (FIXTURE, PRODUCT, OBSERVATION):
            header, script = step(name)
            self.assertEqual(header, f"        {CONDITION}\n        shell: bash\n")
            self.assertTrue(
                script.startswith(
                    'set -euo pipefail\n'
                    'test "$RUNNER_OS" = Linux || exit 1\n'
                    f"test \"$GITHUB_REF\" = '{CANDIDATE}' || exit 1\n"
                )
            )
            self.assertNotIn("cargo run", script)
            self.assertNotIn("upload", script)
            self.assertNotIn("publish", script)
            self.assertNotIn("private_candidate", script)

        cargo = tomllib.loads((DESKTOP / "Cargo.toml").read_text(encoding="utf-8"))
        self.assertEqual(
            cargo["features"]["native-project-product"],
            ["native-team-execution-product", "dep:pixh-project"],
        )
        self.assertEqual(
            cargo["features"]["native-project-grant-rehearsal"], ["dep:pixh-project"]
        )
        self.assertNotIn("native-project-product", cargo["features"].get("default", []))
        self.assertEqual(
            cargo["features"]["native-project-live-grant-observation"],
            ["native-project-product", "pixh-project/live-grant-observation"],
        )
        self.assertNotIn(
            "native-project-live-grant-observation", cargo["features"].get("default", [])
        )
        self.assertEqual(
            cargo["features"]["native-project-local-tool-boundary"],
            ["native-project-live-grant-observation", "dep:pixh-tool-broker",
             "pixh-tool-broker/project-tool-protocol", "pixh-provider/project-tool-response"],
        )
        self.assertNotIn("native-project-local-tool-boundary", cargo["features"].get("default", []))
        self.assertEqual(
            [target for target in cargo["test"] if target["name"] == "native_project_grant"],
            [{
                "name": "native_project_grant",
                "path": "tests/native_project_grant.rs",
                "required-features": ["native-project-grant-rehearsal"],
            }],
        )
        overlay = json.loads(
            (DESKTOP / "tauri.project-product-overlay.json").read_text(encoding="utf-8")
        )
        old = json.loads(
            (DESKTOP / "tauri.team-execution-product-overlay.json").read_text(encoding="utf-8")
        )
        self.assertEqual(overlay["build"], old["build"])
        self.assertEqual(
            overlay["app"]["security"]["capabilities"],
            old["app"]["security"]["capabilities"] + ["pixh-project-product"],
        )
        cap = json.loads(
            (DESKTOP / "capabilities/pixh-project-product.json").read_text(encoding="utf-8")
        )
        self.assertEqual(cap["windows"], ["main"])
        self.assertEqual(
            cap["permissions"],
            [
                "allow-choose-project-root",
                "allow-get-project-grant",
                "allow-list-project-directory",
                "allow-read-project-text",
                "allow-revoke-project-grant",
            ],
        )
        self.assertNotIn("remote", cap)

    @unittest.skipUnless(BASH, "local POSIX Bash only; never use WSL")
    def test_actual_shell_arguments_and_exact_overlay_custody(self):
        expected = {
            FIXTURE: [
                ["clippy", "--locked", "-p", "pixh-desktop", "--features",
                 "native-project-grant-rehearsal", "--test", "native_project_grant", "--", "-D", "warnings"],
                ["test", "--locked", "-p", "pixh-desktop", "--features",
                 "native-project-grant-rehearsal", "--test", "native_project_grant"],
            ],
            OBSERVATION: [
                ["clippy", "--locked", "-p", "pixh-project", "--features",
                 "live-grant-observation", "--all-targets", "--", "-D", "warnings"],
                ["test", "--locked", "-p", "pixh-project", "--features",
                 "live-grant-observation", "--all-targets"],
                ["clippy", "--locked", "-p", "pixh-desktop", "--features",
                 OBSERVATION_FEATURES, "--all-targets", "--", "-D", "warnings"],
                ["test", "--locked", "-p", "pixh-desktop", "--features",
                 OBSERVATION_FEATURES, "--all-targets"],
                ["clippy", "--locked", "-p", "pixh-desktop", "--features",
                 LOCAL_BOUNDARY_FEATURES, "--all-targets", "--", "-D", "warnings"],
                ["test", "--locked", "-p", "pixh-desktop", "--features",
                 LOCAL_BOUNDARY_FEATURES, "--all-targets"],
            ],
            PRODUCT: [
                ["clippy", "--locked", "-p", "pixh-desktop", "--features",
                 PRODUCT_FEATURES, "--all-targets", "--", "-D", "warnings"],
                ["test", "--locked", "-p", "pixh-desktop", "--features",
                 PRODUCT_FEATURES, "--all-targets"],
                ["build", "--locked", "-p", "pixh-desktop", "--features",
                 PRODUCT_FEATURES, "--bin", "pixh"],
            ],
        }
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            recorder = directory / "cargo"
            record = directory / "record.jsonl"
            recorder.write_text(
                f"#!{sys.executable}\n"
                "import json, os, sys\n"
                "with open(os.environ['PIXH_PROJECT_GATE_RECORD'], 'a', encoding='utf-8') as out:\n"
                "    out.write(json.dumps({'args':sys.argv[1:], 'overlay':os.environ.get('TAURI_CONFIG')})+'\\n')\n",
                encoding="utf-8",
            )
            recorder.chmod(0o700)
            for name in (FIXTURE, PRODUCT, OBSERVATION):
                _, script = step(name)
                for runner, ref, allowed in (
                    ("Linux", CANDIDATE, True),
                    ("Windows", CANDIDATE, False),
                    ("macOS", CANDIDATE, False),
                    ("Linux", "refs/heads/main", False),
                    ("Linux", CANDIDATE + "-lookalike", False),
                    ("Linux", "refs/heads/release-candidate/other", False),
                    ("Linux", CANDIDATE.replace("refs/heads/", "refs/tags/"), False),
                ):
                    with self.subTest(name=name, runner=runner, ref=ref):
                        record.unlink(missing_ok=True)
                        env = os.environ.copy()
                        for key in ("BASH_ENV", "ENV"):
                            env.pop(key, None)
                        env.update(
                            PATH=str(directory) + os.pathsep + env.get("PATH", os.defpath),
                            PIXH_PROJECT_GATE_RECORD=str(record),
                            GITHUB_REF=ref,
                            RUNNER_OS=runner,
                            TAURI_CONFIG="untrusted inherited overlay",
                        )
                        result = subprocess.run(
                            [BASH, "--noprofile", "--norc", "-c", script],
                            cwd=ROOT, env=env, capture_output=True, timeout=10,
                        )
                        if not allowed:
                            self.assertNotEqual(result.returncode, 0)
                            self.assertFalse(record.exists())
                            # Fail closed even on shells whose errexit does
                            # not terminate a failed compound conditional.
                            without_errexit = script.replace(
                                "set -euo pipefail\n", "set +e\nset -uo pipefail\n", 1
                            )
                            self.assertNotEqual(without_errexit, script)
                            result = subprocess.run(
                                [BASH, "--noprofile", "--norc", "-c", without_errexit],
                                cwd=ROOT, env=env, capture_output=True, timeout=10,
                            )
                            self.assertNotEqual(result.returncode, 0)
                            self.assertFalse(record.exists())
                            continue
                        self.assertEqual(result.returncode, 0, result.stderr)
                        rows = [json.loads(line) for line in record.read_text(encoding="utf-8").splitlines()]
                        overlay = (
                            (DESKTOP / "tauri.project-product-overlay.json")
                            .read_text(encoding="utf-8").rstrip("\n")
                            if name in (PRODUCT, OBSERVATION) else None
                        )
                        self.assertEqual(rows, [
                            {"args": args, "overlay": overlay} for args in expected[name]
                        ])


if __name__ == "__main__":
    unittest.main()
