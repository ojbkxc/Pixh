"""Regression coverage for ordinary versus release-candidate shell arguments.

Never run real package tooling or installers: the behavior test substitutes
two local argument-recording executables and does not use WSL on Windows.
"""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


WORKFLOW = Path(__file__).resolve().parents[1] / ".github/workflows/native.yml"
STEP = "      - name: Build and inspect unsigned candidate and launch normal executable\n"
RUN = "        run: |\n"
BASH = shutil.which("bash") if os.name != "nt" else None


def candidate_script():
    source = WORKFLOW.read_text(encoding="utf-8")
    if source.count(STEP) != 1:
        raise AssertionError("exact native candidate step missing or ambiguous")
    body = source.split(STEP, 1)[1].split(RUN, 1)[1]
    lines = []
    for line in body.splitlines():
        if line.startswith("          "):
            lines.append(line[10:])
        elif not line.strip():
            lines.append("")
        else:
            break
    if not lines:
        raise AssertionError("native candidate shell body missing")
    return "\n".join(lines) + "\n"


class NativeCandidateArgumentTests(unittest.TestCase):
    def test_fail_closed_branch_and_empty_positional_expansion(self):
        script = candidate_script()
        self.assertIn("set -euo pipefail\nset --\n", script)
        self.assertIn(
            'if [[ "$GITHUB_REF" == refs/heads/release-candidate/* || ( "$GITHUB_REF" == refs/heads/main && "${GITHUB_EVENT_NAME:-}" == workflow_dispatch && "${PIXH_MAIN_INSTALL:-}" == yes ) ]]; then\n'
            '  export PIXH_ALLOW_DISPOSABLE_SYSTEM_INSTALL=1\n'
            '  set -- --system-install\n'
            'fi\n',
            script,
        )
        self.assertEqual(script.count("set -- --system-install"), 1)
        self.assertEqual(script.count('"$@"'), 2)
        self.assertNotIn("install_args[@]", script)

    @unittest.skipUnless(BASH, "local POSIX Bash required; no WSL invocation")
    def test_exact_native_argv_and_install_opt_in(self):
        with tempfile.TemporaryDirectory() as temporary:
            tmp = Path(temporary)
            script = tmp / "candidate.sh"
            script.write_text(candidate_script(), encoding="utf-8")
            # POSIX shell stubs serialize exact argv as NUL-separated bytes.
            # Both executable names shadow the real tooling only in this
            # subprocess; neither ever runs the candidate or an installer.
            for name in ("python", "xvfb-run"):
                stub = tmp / name
                stub.write_text(
                    '#!/bin/sh\nprintf \'%s\\000\' "${PIXH_ALLOW_DISPOSABLE_SYSTEM_INSTALL-}" "$0" "$@"\n',
                    encoding="utf-8",
                )
                stub.chmod(0o700)
            for runner, platform in (
                ("Linux", "linux-x64"),
                ("Windows", "windows-x64"),
                ("macOS", "macos-x64"),
                ("macOS", "macos-arm64"),
            ):
                for ref, event, flag, is_candidate in (
                    ("refs/heads/main", "push", "no", False),
                    ("refs/heads/release-candidate/exact", "push", "no", True),
                    ("refs/heads/release-candidate", "push", "no", False),
                    ("refs/heads/release-candidate-lookalike/exact", "push", "no", False),
                    ("refs/tags/release-candidate/exact", "push", "no", False),
                    ("refs/heads/main", "workflow_dispatch", "yes", True),
                    ("refs/heads/main", "workflow_dispatch", "no", False),
                    ("refs/heads/main", "push", "yes", False),
                    ("refs/heads/other", "workflow_dispatch", "yes", False),
                ):
                    with self.subTest(runner=runner, platform=platform, ref=ref):
                        env = os.environ.copy()
                        for key in ("PIXH_ALLOW_DISPOSABLE_SYSTEM_INSTALL", "BASH_ENV", "ENV"):
                            env.pop(key, None)
                        env.update(
                            PATH=str(tmp) + os.pathsep + env.get("PATH", os.defpath),
                            RUNNER_OS=runner,
                            PIXH_TARGET_PLATFORM=platform,
                            GITHUB_REF=ref, GITHUB_EVENT_NAME=event, PIXH_MAIN_INSTALL=flag,
                        )
                        observed = subprocess.run(
                            [BASH, "--noprofile", "--norc", str(script), "--system-install", "untrusted inherited argument"],
                            env=env,
                            stdout=subprocess.PIPE,
                            stderr=subprocess.PIPE,
                            timeout=10,
                            check=True,
                        ).stdout
                        parts = observed.split(b"\0")
                        self.assertEqual(parts[-1], b"")
                        mode, executable, *args = parts[:-1]
                        self.assertEqual(mode, b"1" if is_candidate else b"")
                        expected = [
                            b"release/private_candidate.py",
                            b"--platform",
                            platform.encode("ascii"),
                            b"--normal-launch",
                            b"--model-runtime-product",
                        ]
                        if is_candidate:
                            expected.append(b"--system-install")
                        if runner == "Linux":
                            self.assertEqual(Path(os.fsdecode(executable)).name, "xvfb-run")
                            expected = [
                                b"--auto-servernum",
                                b"--server-args=-screen 0 1600x1000x24",
                                b"dbus-run-session",
                                b"--",
                                b"python",
                            ] + expected
                        else:
                            self.assertEqual(Path(os.fsdecode(executable)).name, "python")
                        self.assertEqual(args, expected)


if __name__ == "__main__":
    unittest.main()
