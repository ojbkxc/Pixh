"""Main-only workspace matrix guard; no native app or release is run."""
from pathlib import Path
import re
import tomllib
import unittest


ROOT = Path(__file__).resolve().parents[1]
WORKFLOW = ROOT / ".github/workflows/native-workspace-checks.yml"


class NativeWorkspaceMatrixPolicy(unittest.TestCase):
    def test_exact_main_scope_and_platform_matrix(self):
        source = WORKFLOW.read_text(encoding="utf-8")
        self.assertIn("branches: [main]", source)
        self.assertIn("github.event_name == 'push' && github.ref == 'refs/heads/main'", source)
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
        for command in ("cargo clippy --message-format=short --locked -p pixh-desktop", "-D warnings",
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

    def test_explicit_workspace_features_only(self):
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


if __name__ == "__main__":
    unittest.main()
