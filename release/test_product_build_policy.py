"""Regression tests for fixed product build policy. No I/O, workflow or release actions."""
import hashlib
import json
import unittest
from product_build_policy import (
    OLD_REPLACEMENT_INTENT, NEW_V103_INTENT, RESET_V101_INTENT,
    resolve_product_policy, verified_overlay,
)


def encoded(policy):
    return (json.dumps(policy.expected_overlay(), indent=2) + "\n").encode()


class ProductBuildPolicyTests(unittest.TestCase):
    def test_existing_modes_preserve_exact_model_contract(self):
        for version, intent in (("1.0.1", OLD_REPLACEMENT_INTENT),):
            with self.subTest(version=version):
                policy = resolve_product_policy(version, intent)
                self.assertEqual(policy.features, "native-model-runtime,tauri/custom-protocol")
                self.assertEqual(policy.overlay, "apps/desktop/src-tauri/tauri.model-runtime-overlay.json")
                self.assertEqual(policy.receipt, "pixh-native-model-build-v1.json")
                self.assertEqual(policy.expected_overlay(), {"app": {"security": {
                    "capabilities": ["pixh-main", "pixh-transcript", "pixh-model"]}}})
                raw = encoded(policy)
                self.assertEqual(verified_overlay(policy, raw, raw),
                                 (raw.decode(), hashlib.sha256(raw).hexdigest()))

    def test_new_release_binds_exact_target_features_and_tracked_overlays(self):
        from pathlib import Path
        from product_build_policy import workspace_overlays
        root = Path(__file__).resolve().parents[1]
        tracked = lambda path: (root / path).read_bytes()
        texts, digest = workspace_overlays(root, tracked)
        self.assertEqual(len(digest), 64)
        self.assertEqual(sorted(texts), ["linux-x64", "macos-arm64", "macos-x64", "windows-x64"])
        for target in texts:
            policy = resolve_product_policy("1.0.3", NEW_V103_INTENT, target)
            self.assertEqual(policy.features, "native-workspace-" + target.split("-")[0] + ",tauri/custom-protocol")
            self.assertEqual(json.loads(texts[target]), policy.expected_overlay())
            self.assertEqual("pixh-plugin-management" in policy.capabilities, target == "linux-x64")
            self.assertEqual("pixh-macos-project-metadata" in policy.capabilities, target.startswith("macos-"))
            with self.assertRaisesRegex(ValueError, "git-blob"):
                workspace_overlays(root, lambda path: tracked(path) + (b" " if path == policy.overlay else b""))
        for target in (None, "linux", "windows-arm64", "macos-x64 ", []):
            with self.assertRaises(ValueError):
                resolve_product_policy("1.0.3", NEW_V103_INTENT, target)

    def test_reset_is_distinct_despite_same_version(self):
        old = resolve_product_policy("1.0.1", OLD_REPLACEMENT_INTENT)
        reset = resolve_product_policy("1.0.1", RESET_V101_INTENT)
        self.assertEqual(reset.features, "native-team-product,tauri/custom-protocol")
        self.assertEqual(reset.overlay, "apps/desktop/src-tauri/tauri.team-product-overlay.json")
        self.assertEqual(reset.receipt, "pixh-native-team-reset-build-v1.json")
        self.assertNotEqual(reset, old)
        self.assertEqual(reset.expected_overlay(), {
            "app": {"security": {"capabilities": ["pixh-main", "pixh-transcript",
                                                  "pixh-model", "pixh-team-product"]}},
            "build": {"frontendDist": ["../index.html", "../styles.css", "../pixh.png",
                                      "../app.mjs", "../bridge.mjs", "../state.mjs",
                                      "../team-manual-lifecycle.mjs", "../markdown.mjs"]},
        })
        raw = encoded(reset)
        self.assertEqual(verified_overlay(reset, raw, raw),
                         (raw.decode(), hashlib.sha256(raw).hexdigest()))

    def test_no_inferred_or_unknown_release_scope(self):
        for version, intent in (("1.0.1", ""), ("1.0.1", NEW_V103_INTENT),
                                ("1.0.3", OLD_REPLACEMENT_INTENT),
                                ("1.0.3", RESET_V101_INTENT),
                                ("1.0.4", RESET_V101_INTENT),
                                ("v1.0.1", RESET_V101_INTENT),
                                ("1.0.1", "new-reset-v1.0.1 "),
                                (None, RESET_V101_INTENT), ("1.0.1", None),
                                (1, RESET_V101_INTENT), ("1.0.1", [])):
            with self.subTest(version=version, intent=intent):
                with self.assertRaisesRegex(ValueError, "^product-policy-scope$"):
                    resolve_product_policy(version, intent)

    def test_cross_mode_overlays_and_modified_git_bytes_refused(self):
        old = resolve_product_policy("1.0.1", OLD_REPLACEMENT_INTENT)
        reset = resolve_product_policy("1.0.1", RESET_V101_INTENT)
        for policy, other in ((old, reset), (reset, old)):
            raw = encoded(other)
            with self.assertRaisesRegex(ValueError, "^product-overlay-invalid$"):
                verified_overlay(policy, raw, raw)
        raw = encoded(reset)
        # Same semantic JSON, different tracked bytes.
        with self.assertRaisesRegex(ValueError, "^product-overlay-git-blob$"):
            verified_overlay(reset, raw, raw + b"\n")

    def test_reset_asset_and_capability_exactness(self):
        reset = resolve_product_policy("1.0.1", RESET_V101_INTENT)
        for mutate in (
            lambda o: o["build"]["frontendDist"].remove("../pixh.png"),
            lambda o: o["build"]["frontendDist"].remove("../team-manual-lifecycle.mjs"),
            lambda o: o["build"]["frontendDist"].remove("../markdown.mjs"),
            lambda o: o["build"]["frontendDist"].append("../unexpected.mjs"),
            lambda o: o["build"]["frontendDist"].reverse(),
            lambda o: o["app"]["security"]["capabilities"].append("pixh-native-smoke"),
            lambda o: o["app"]["security"]["capabilities"].remove("pixh-team-product"),
            lambda o: o["app"].update({"windows": []}),
        ):
            value = reset.expected_overlay()
            mutate(value)
            raw = json.dumps(value).encode()
            with self.assertRaisesRegex(ValueError, "^product-overlay-invalid$"):
                verified_overlay(reset, raw, raw)

    def test_duplicate_key_invalid_utf8_bounded_shape_and_forged_policy(self):
        from dataclasses import replace
        reset = resolve_product_policy("1.0.1", RESET_V101_INTENT)
        raw = encoded(reset)
        duplicate = raw.replace(b'"app":', b'"app": {}, "app":', 1)
        for malformed in (duplicate, b"\xff", b"[]", b"{}", b"null", b'{"app":NaN}'):
            with self.assertRaisesRegex(ValueError, "^product-overlay-invalid$"):
                verified_overlay(reset, malformed, malformed)
        for invalid in (b"", b" " * 4097, bytearray(raw), "bad"):
            with self.assertRaisesRegex(ValueError, "^product-overlay-size$"):
                verified_overlay(reset, invalid, invalid)
        with self.assertRaisesRegex(ValueError, "^product-policy-scope$"):
            verified_overlay(replace(reset, features="tauri/custom-protocol"), raw, raw)


if __name__ == "__main__":
    unittest.main()
