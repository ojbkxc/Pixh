"""Candidate-only workspace matrix guard; no native app or release is run."""
from pathlib import Path
import re
import tomllib
import unittest

from product_build_policy import _POLICIES, WINDOWS_COMBINED_ACCEPTANCE_INTENT

ROOT = Path(__file__).resolve().parents[1]
WORKFLOW = ROOT / ".github/workflows/native-workspace-checks.yml"


class NativeWorkspaceMatrixPolicy(unittest.TestCase):
    def test_exact_private_candidate_scope_and_platform_matrix(self):
        source = WORKFLOW.read_text(encoding="utf-8")
        self.assertIn("branches: [release-candidate/core-parity-20270102-0051]", source)
        self.assertIn("github.event_name == 'push' && github.ref == 'refs/heads/release-candidate/core-parity-20270102-0051'", source)
        self.assertIn("permissions:\n  contents: read", source)
        self.assertIn("cancel-in-progress: false", source)
        self.assertIn("persist-credentials: false", source)
        self.assertIn("max-parallel: 6", source)
        for forbidden in ("workflow_dispatch", "pull_request_target", "contents: write",
                          "upload-artifact", "gh release", "cargo run", "--release",
                          "private_candidate", "private_product_build", "publish-release"):
            self.assertNotIn(forbidden, source)
        rows = re.findall(
            r"^          - platform: ([^\n]+)\n"
            r"            runner: ([^\n]+)\n"
            r"            arch: ([^\n]+)\n"
            r"            host: ([^\n]+)\n"
            r"            feature: ([^\n]+)\n"
            r"            overlay: ([^\n]+)$", source, re.M,
        )
        self.assertEqual(rows, [
            ("linux-x64", "ubuntu-24.04", "X64", "x86_64-unknown-linux-gnu", "native-workspace-linux", "tauri.workspace-linux-overlay.json"),
            ("windows-x64", "windows-2025", "X64", "x86_64-pc-windows-msvc", "native-workspace-windows", "tauri.workspace-windows-overlay.json"),
            ("macos-x64", "macos-26-intel", "X64", "x86_64-apple-darwin", "native-workspace-macos", "tauri.workspace-macos-overlay.json"),
            ("macos-arm64", "macos-26", "ARM64", "aarch64-apple-darwin", "native-workspace-macos", "tauri.workspace-macos-overlay.json"),
        ])
        self.assertIn('test "$(git rev-parse HEAD)" = "$GITHUB_SHA" || exit 1', source)
        self.assertIn('test -z "${TAURI_CONFIG+x}" || exit 1', source)
        for command in ("cargo clippy --locked -p pixh-desktop", "-D warnings",
                        "cargo test --locked -p pixh-desktop", "cargo build --locked -p pixh-desktop"):
            self.assertIn(command, source)
        for name in (
            "exact_workspace_selectors_and_all_single_field_mutations_fail_closed",
            "native_models_probe_uses_persisted_worker_and_one_exact_reviewed_get",
            "native_models_probe_refuses_credentialed_profiles_before_prompt",
            "actual_native_worker_wave_six_posts_before_any_response_one_cancel_and_review",
            "actual_native_wave_lost_receipt_ack_never_polls_provider",
            "private_existing_app_local_area_retains_chain_and_never_provisions",
            "metadata_session_actual_grant_denial_stale_replacement_revoke_close",
            "actual_linux_list_read_and_scope_cas",
        ):
            self.assertIn(name, source)

    def test_no_default_or_current_release_policy_expansion(self):
        desktop = ROOT / "apps/desktop/src-tauri"
        features = tomllib.loads((desktop / "Cargo.toml").read_text(encoding="utf-8"))["features"]
        self.assertEqual(features["native-workspace-combined"], [])
        self.assertEqual(features["native-workspace-linux"], [
            "native-workspace-combined", "native-model-discovery", "native-plugin-management",
            "native-team-wave-product", "native-project-product",
        ])
        self.assertEqual(features["native-workspace-windows"], [
            "native-workspace-combined", "native-model-discovery",
            "native-team-wave-product", "native-windows-project-product",
        ])
        self.assertEqual(features["native-workspace-macos"], [
            "native-workspace-combined", "native-model-discovery",
            "native-team-wave-product", "native-macos-project-metadata",
        ])
        self.assertFalse(any(f.startswith("native-workspace-") for f in features.get("default", [])))
        private_combined = []
        for policy in _POLICIES.values():
            if policy.intent == WINDOWS_COMBINED_ACCEPTANCE_INTENT:
                private_combined.append(policy.version)
                self.assertEqual(policy.features, "native-workspace-windows,tauri/custom-protocol")
                self.assertEqual(policy.overlay, "apps/desktop/src-tauri/tauri.workspace-windows-overlay.json")
                self.assertEqual(policy.receipt, "pixh-native-windows-combined-acceptance-build-v1.json")
            else:
                self.assertNotIn("native-workspace-", policy.features)
                self.assertNotIn("tauri.workspace-", policy.overlay)
        self.assertEqual(sorted(private_combined), ["1.0.1", "1.0.2"])
        builder = (ROOT / "release/private_product_build.py").read_text(encoding="utf-8")
        self.assertNotIn("native-workspace-", builder)
        self.assertIn("combined.checked(context)", builder)
        self.assertIn('require(args.windows_combined_acceptance is combined.is_context(context)', builder)
        installed = (ROOT / ".github/workflows/windows-combined-installed.yml").read_text(encoding="utf-8")
        self.assertIn("branches: [private-workspace/windows-installed-uia-v1]", installed)
        self.assertIn("verify-installed-combined-windows-navigation-v1", installed)
        self.assertNotIn("contents: write", installed)
        self.assertNotIn("workflow_dispatch", installed)


if __name__ == "__main__":
    unittest.main()
