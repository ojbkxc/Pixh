"""Regression coverage for shared target metadata (no hosted I/O)."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock

import export_unsigned_release as exporter
import private_candidate as candidate
import public_release_audit_context as audit_context
from target_policy import ARTIFACT_EXTENSIONS, HOSTS, POLICY, RUNNERS
from test_private_public_audit_install import fake_env


class TargetPolicyTests(unittest.TestCase):
    def test_exact_existing_target_tuples_and_matrix(self):
        # Independent fixture intentionally retains the accepted historical
        # tuple contract. A modified source policy cannot update itself here.
        expected = [
            ("windows-x64", "Windows", "X64", "x86_64-pc-windows-msvc", "nsis", "windows-2025", "exe"),
            ("linux-x64", "Linux", "X64", "x86_64-unknown-linux-gnu", "deb", "ubuntu-24.04", "deb"),
            ("macos-x64", "macOS", "X64", "x86_64-apple-darwin", "dmg", "macos-26-intel", "dmg"),
            ("macos-arm64", "macOS", "ARM64", "aarch64-apple-darwin", "dmg", "macos-26", "dmg"),
        ]
        self.assertIs(candidate.POLICY, POLICY)
        self.assertIs(exporter.POLICY, POLICY)
        self.assertIs(exporter.RUNNERS, RUNNERS)
        self.assertIs(audit_context.HOSTS, HOSTS)
        self.assertEqual(list(POLICY), [row[0] for row in expected])
        self.assertEqual(set(HOSTS), set(RUNNERS))
        self.assertEqual(len(POLICY), 4)
        matrix = []
        for target, host, arch, triple, bundle, runner, extension in expected:
            self.assertEqual(POLICY[target], (host, arch, triple, bundle))
            self.assertEqual(HOSTS[target], (host, arch))
            self.assertEqual(RUNNERS[target], (runner, arch, triple))
            self.assertEqual(ARTIFACT_EXTENSIONS[target], extension)
            matrix.append({"platform":target, "runner":runner, "arch":arch, "host":triple})
        self.assertEqual(exporter.build_matrix("all"), matrix)
        self.assertEqual(exporter.load_identity()["artifactExtensions"], ARTIFACT_EXTENSIONS)

    def test_derived_views_cannot_be_overwritten(self):
        for view in (POLICY, HOSTS, RUNNERS, ARTIFACT_EXTENSIONS):
            with self.subTest(view=view), self.assertRaises(TypeError):
                view["linux-x64"] = ("invalid",)

    def test_bad_host_or_arch_never_queries_authoritative_job_identity(self):
        for target, (host, arch) in HOSTS.items():
            env = dict(fake_env(), PIXH_TARGET_PLATFORM=target, RUNNER_OS=host, RUNNER_ARCH=arch)
            self.assertEqual(audit_context.audit_environment(env, target),
                             ("a"*40, "main", "456789", "1"))
            for k, v in (("RUNNER_OS", "Windows" if host != "Windows" else "Linux"),
                         ("RUNNER_ARCH", "ARM64" if arch == "X64" else "X64"),
                         ("PIXH_TARGET_PLATFORM", "unknown-arch")):
                reader = Mock()
                with self.subTest(target=target, key=k), self.assertRaises(audit_context.PublicAuditContextError):
                    audit_context.resolve_context(dict(env, **{k:v}), reader)
                reader.assert_not_called()

    def test_identity_wrong_target_order_or_extension_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp)/"release"/"identity.json"
            path.parent.mkdir()
            for case in ("target-order", "unknown-target", "extension", "extension-extra"):
                identity = exporter.load_identity()
                if case == "target-order":
                    identity["targets"].reverse()
                elif case == "unknown-target":
                    identity["targets"][0] = "windows-arm64"
                elif case == "extension":
                    identity["artifactExtensions"]["windows-x64"] = "dmg"
                else:
                    identity["artifactExtensions"]["unknown-arch"] = "exe"
                path.write_text(json.dumps(identity), encoding="utf-8")
                with self.subTest(case=case), self.assertRaisesRegex(ValueError, "release-(targets|extensions)"):
                    exporter.load_identity(tmp)


if __name__ == "__main__":
    unittest.main()
