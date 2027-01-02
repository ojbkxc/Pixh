"""Checks isolation of candidate-only native feature gates, not native runtime."""
from pathlib import Path
import re
import unittest


ROOT = Path(__file__).resolve().parents[1]
WORKFLOW = ROOT / ".github" / "workflows" / "native-feature-checks.yml"


class NativeFeatureMatrixPolicy(unittest.TestCase):
    def setUp(self):
        self.source = WORKFLOW.read_text(encoding="utf-8")

    def test_exact_candidate_only_feature_matrix(self):
        self.assertIn("branches: [release-candidate/core-parity-20270102-0051]", self.source)
        self.assertIn("github.event_name == 'push' && github.ref == 'refs/heads/release-candidate/core-parity-20270102-0051'", self.source)
        self.assertNotIn("workflow_dispatch", self.source)
        self.assertNotIn("pull_request_target", self.source)
        self.assertNotIn("contents: write", self.source)
        self.assertIn("cancel-in-progress: false", self.source)
        self.assertIn("max-parallel: 6", self.source)
        rows = re.findall(
            r"^          - platform: ([^\n]+)\n"
            r"            runner: ([^\n]+)\n"
            r"            arch: ([^\n]+)\n"
            r"            host: ([^\n]+)\n"
            r"            feature: ([^\n]+)\n"
            r"            overlay: ([^\n]+)\n"
            r"            proof: ([^\n]+)$", self.source, re.M
        )
        platforms = {"linux-x64", "windows-x64", "macos-x64", "macos-arm64"}
        expected = {(p, "native-model-discovery", "tauri.model-discovery-overlay.json", "discovery") for p in platforms}
        expected |= {(p, "native-team-wave-product", "tauri.team-wave-product-overlay.json", "wave") for p in platforms}
        expected |= {(p, "native-anthropic-model-runtime", "tauri.model-protocol-overlay.json", "anthropic") for p in platforms}
        expected |= {("linux-x64", "native-plugin-management", "tauri.plugin-management-overlay.json", "plugin"),
                     ("windows-x64", "native-windows-project-product", "tauri.project-product-overlay.json", "windows-area"),
                     ("linux-x64", "native-team-wave-product,native-compatible-v7-startup", "tauri.team-wave-product-overlay.json", "v7-wave"),
                     ("linux-x64", "native-compatible-v7-project-startup", "tauri.project-worker-product-overlay.json", "c5"),
                     ("linux-x64", "native-lsp-reviewed-host", "tauri.lsp-reviewed-host-overlay.json", "lsp"),
                     ("linux-x64", "native-project-recovery", "tauri.project-worker-product-overlay.json", "project-recovery")}
        self.assertEqual(len(rows), len(expected))
        self.assertEqual({(p, f, o, proof) for p, _, _, _, f, o, proof in rows}, expected)

    def test_no_package_publication_or_default_activation(self):
        for forbidden in ("upload-artifact", "gh release", "release.yml", "--release", "publish-release"):
            self.assertNotIn(forbidden, self.source)
        self.assertIn('test "$(git rev-parse HEAD)" = "$GITHUB_SHA"', self.source)
        self.assertIn('test -z "${TAURI_CONFIG+x}"', self.source)
        self.assertIn('export TAURI_CONFIG="$(cat "apps/desktop/src-tauri/$PIXH_OVERLAY")"', self.source)
        for command in ("cargo clippy --locked -p pixh-desktop", "-D warnings",
                        "cargo test --locked -p pixh-desktop", "cargo build --locked -p pixh-desktop"):
            self.assertIn(command, self.source)
        # Exact named tests must emit a real successful test result, not zero tests.
        self.assertIn('grep -Fx "test $name ... ok"', self.source)
        self.assertIn("1 passed; 0 failed; 0 ignored;", self.source)
        self.assertIn("actual_native_worker_wave_six_posts_before_any_response_one_cancel_and_review", self.source)
        self.assertIn("actual_native_wave_lost_receipt_ack_never_polls_provider", self.source)
        self.assertIn("private_existing_app_local_area_retains_chain_and_never_provisions", self.source)
        self.assertIn("native_models_probe_refuses_credentialed_profiles_before_prompt", self.source)

if __name__ == "__main__":
    unittest.main()
