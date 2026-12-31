import hashlib
import json
import os
from pathlib import Path
import tempfile
import unittest

import export_unsigned_release as exporter


COMMIT = "a" * 40


def make_receipt(target, asset_bytes, commit=COMMIT, **overrides):
    digest = hashlib.sha256(asset_bytes).hexdigest()
    ext = {"windows-x64": "exe", "linux-x64": "deb", "macos-x64": "dmg", "macos-arm64": "dmg"}[target]
    receipt = {
        "status": "verified-unsigned-candidate-byte-inspection",
        "candidate": {
            "schemaVersion": 1,
            "version": "1.0.1",
            "tag": "v1.0.1",
            "sourceCommit": commit,
            "target": target,
            "asset": f"Pixh-1.0.1-{target}.{ext}",
            "bytes": len(asset_bytes),
            "sha256": digest,
        },
        "noticeResources": {"projectLicenseVerified": True},
        "signatureStatus": "not-verified",
        "normalBinaryExecution": True,
        "normalWindowObserved": True,
        "normalExitVerified": True,
        "profileReopenVerified": True,
        "profileRemoved": True,
        "publication": "disabled",
    }
    receipt.update(overrides)
    return receipt


class UnsignedReleaseExporterTests(unittest.TestCase):
    def test_check_tag_and_rejections(self):
        info = exporter.check_tag("v1.0.1")
        self.assertEqual(info["tag"], "v1.0.1")
        self.assertEqual(info["version"], "1.0.1")
        self.assertEqual(info["targets"], ["windows-x64", "linux-x64", "macos-x64", "macos-arm64"])
        for bad in ("1.0.1", "v1.0.0", "v01.0.1", "v1.0.1-rc1"):
            with self.subTest(bad=bad):
                with self.assertRaises(ValueError):
                    exporter.check_tag(bad)

    def test_publication_disabled_required_for_identity_and_receipt(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "release").mkdir()
            path = root / "release/identity.json"
            for state in (None, "enabled", "draft"):
                with self.subTest(state=state):
                    identity = exporter.load_identity()
                    if state is None:
                        identity["publication"].pop("state")
                    else:
                        identity["publication"]["state"] = state
                    path.write_text(json.dumps(identity), encoding="utf-8")
                    with self.assertRaisesRegex(ValueError, "release-publication-policy"):
                        exporter.load_identity(root)
        identity = exporter.load_identity()
        for state in (None, "enabled", "draft"):
            with self.subTest(receipt_state=state):
                receipt = make_receipt("windows-x64", b"synthetic", publication=state)
                with self.assertRaisesRegex(ValueError, "release-receipt-publication-policy"):
                    exporter.validate_receipt(identity, receipt, "windows-x64")

    def test_check_tag_rejects_version_drift(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "release").mkdir()
            (root / "apps/desktop/src-tauri").mkdir(parents=True)
            ident = exporter.load_identity()
            (root / "release/identity.json").write_text(json.dumps(ident), encoding="utf-8")
            conf = json.loads((exporter.ROOT / "apps/desktop/src-tauri/tauri.conf.json").read_text(encoding="utf-8"))
            conf["version"] = "1.0.0"
            (root / "apps/desktop/src-tauri/tauri.conf.json").write_text(json.dumps(conf), encoding="utf-8")
            (root / "Cargo.toml").write_text('[workspace.package]\nversion = "1.0.1"\n', encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "release-tauri-config-mismatch"):
                exporter.check_tag("v1.0.1", root=root)

            conf["version"] = "1.0.1"
            (root / "apps/desktop/src-tauri/tauri.conf.json").write_text(json.dumps(conf), encoding="utf-8")
            (root / "Cargo.toml").write_text('[workspace.package]\nversion = "1.0.2"\n', encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "release-cargo-version-mismatch"):
                exporter.check_tag("v1.0.1", root=root)

    def test_build_matrix_selection(self):
        rows = exporter.build_matrix("all")
        self.assertEqual([r["platform"] for r in rows], ["windows-x64", "linux-x64", "macos-x64", "macos-arm64"])
        win = exporter.build_matrix("windows-x64")
        self.assertEqual(win, [{"platform": "windows-x64", "runner": "windows-2025", "arch": "X64", "host": "x86_64-pc-windows-msvc"}])
        with self.assertRaisesRegex(ValueError, "release-invalid-target-selection"):
            exporter.build_matrix("freebsd-x64")

    def test_stage_asset_happy_path_and_failures(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            target_dir = root / "target"
            nsis_dir = target_dir / "release/bundle/nsis"
            nsis_dir.mkdir(parents=True)
            payload = b"MZ-synthetic-nsis-payload"
            installer = nsis_dir / "Pixh_1.0.1_x64-setup.exe"
            installer.write_bytes(payload)

            receipt_log = root / "private.log"
            receipt_obj = make_receipt("windows-x64", payload)
            receipt_log.write_text(
                "Bundling Pixh...\n" + json.dumps(receipt_obj) + "\n",
                encoding="utf-8",
            )
            out_dir = root / "out"
            receipt_out = root / "receipts"
            staged = exporter.stage_asset("windows-x64", receipt_log, out_dir, receipt_out, target_dir=target_dir)
            self.assertEqual(staged["asset"], "Pixh-1.0.1-windows-x64.exe")
            self.assertEqual((out_dir / staged["asset"]).read_bytes(), payload)
            self.assertTrue((receipt_out / "windows-x64.receipt.json").is_file())

            # Refuses overwrite if already staged.
            with self.assertRaisesRegex(ValueError, "release-staged-asset-exists"):
                exporter.stage_asset("windows-x64", receipt_log, out_dir, receipt_out, target_dir=target_dir)

            # Refuses missing normal-launch proof.
            bad_receipt = root / "bad.log"
            bad_receipt.write_text(json.dumps(make_receipt("windows-x64", payload, normalWindowObserved=False)), encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "release-receipt-normal-launch"):
                exporter.stage_asset("windows-x64", bad_receipt, root / "out2", root / "rec2", target_dir=target_dir)

            # Refuses byte mismatch.
            installer.write_bytes(payload + b"!")
            with self.assertRaisesRegex(ValueError, "release-bundle-digest-mismatch"):
                exporter.stage_asset("windows-x64", receipt_log, root / "out3", root / "rec3", target_dir=target_dir)

            # Refuses duplicate installer in bundle directory.
            installer.write_bytes(payload)
            (nsis_dir / "extra.exe").write_bytes(payload)
            with self.assertRaisesRegex(ValueError, "release-expected-single-bundle"):
                exporter.stage_asset("windows-x64", receipt_log, root / "out4", root / "rec4", target_dir=target_dir)

    @unittest.skipUnless(os.name != "nt", "unprivileged symlink fixture")
    def test_stage_and_finalize_refuse_symlinks(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            target_dir = root / "target"
            deb_dir = target_dir / "release/bundle/deb"
            deb_dir.mkdir(parents=True)
            real = root / "real.deb"
            payload = b"deb-bytes"
            real.write_bytes(payload)
            (deb_dir / "Pixh_1.0.1_amd64.deb").symlink_to(real)
            receipt_log = root / "rec.json"
            receipt_log.write_text(json.dumps(make_receipt("linux-x64", payload)), encoding="utf-8")
            with self.assertRaises(ValueError):
                exporter.stage_asset("linux-x64", receipt_log, root / "out", root / "recout", target_dir=target_dir)

            assets = root / "assets"
            receipts = root / "receipts"
            assets.mkdir()
            receipts.mkdir()
            (assets / "Pixh-1.0.1-linux-x64.deb").symlink_to(real)
            (receipts / "linux-x64.receipt.json").write_text(json.dumps(make_receipt("linux-x64", payload)), encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "release-asset-not-regular"):
                exporter.finalize_release("v1.0.1", COMMIT, assets, receipts, root / "final")

    def test_finalize_all_four_targets_and_partial_merge(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            assets = root / "assets"
            receipts = root / "receipts"
            assets.mkdir()
            receipts.mkdir()
            expected = {}
            for target, ext in (
                ("windows-x64", "exe"),
                ("linux-x64", "deb"),
                ("macos-x64", "dmg"),
                ("macos-arm64", "dmg"),
            ):
                data = f"pixh-{target}".encode("utf-8")
                name = f"Pixh-1.0.1-{target}.{ext}"
                (assets / name).write_bytes(data)
                (receipts / f"{target}.receipt.json").write_text(json.dumps(make_receipt(target, data)), encoding="utf-8")
                expected[name] = hashlib.sha256(data).hexdigest()

            out = root / "out"
            result = exporter.finalize_release("v1.0.1", COMMIT, assets, receipts, out)
            self.assertEqual(len(result["allAssets"]), 4)
            sums_bytes = (out / "SHA256SUMS.txt").read_bytes()
            self.assertNotIn(b"\r", sums_bytes)
            lines = sums_bytes.decode("utf-8").splitlines()
            self.assertEqual(lines, [f"{expected[name]}  {name}" for name in sorted(expected)])
            notes = (out / "RELEASE_NOTES.md").read_text(encoding="utf-8")
            self.assertIn("未签名构建", notes)
            self.assertIn("SmartScreen", notes)
            self.assertNotIn("仍要运行", notes)
            self.assertIn("不证明发布者身份", notes)
            self.assertIn("不代表已完成系统安装验收", notes)
            self.assertIn("不是最终链接范围或法律合规确认", notes)
            self.assertIn("pixh-notices/", notes)
            self.assertNotIn("尚未包含的目标架构", notes)

            # Partial release merge (existing Windows + new Linux).
            win_name = "Pixh-1.0.1-windows-x64.exe"
            existing_sums = root / "existing.txt"
            existing_sums.write_text(f"{expected[win_name]}  {win_name}\n", encoding="utf-8")
            existing_assets = root / "existing-assets.json"
            existing_assets.write_text(json.dumps([win_name, "SHA256SUMS.txt"]), encoding="utf-8")
            partial_assets = root / "partial-assets"
            partial_receipts = root / "partial-receipts"
            partial_assets.mkdir()
            partial_receipts.mkdir()
            linux_name = "Pixh-1.0.1-linux-x64.deb"
            linux_data = (assets / linux_name).read_bytes()
            (partial_assets / linux_name).write_bytes(linux_data)
            (partial_receipts / "linux-x64.receipt.json").write_text(
                json.dumps(make_receipt("linux-x64", linux_data)), encoding="utf-8"
            )
            partial_out = root / "partial-out"
            merged = exporter.finalize_release(
                "v1.0.1",
                COMMIT,
                partial_assets,
                partial_receipts,
                partial_out,
                existing_sums=existing_sums,
                existing_assets_json=existing_assets,
            )
            self.assertEqual(merged["newAssets"], [linux_name])
            self.assertEqual(merged["allAssets"], sorted([win_name, linux_name]))
            partial_notes = (partial_out / "RELEASE_NOTES.md").read_text(encoding="utf-8")
            self.assertIn("尚未包含的目标架构：macos-x64、macos-arm64", partial_notes)

            # Refuses overwriting an already-published installer.
            with self.assertRaisesRegex(ValueError, "release-asset-already-exists"):
                exporter.finalize_release(
                    "v1.0.1",
                    COMMIT,
                    assets,
                    receipts,
                    root / "blocked",
                    existing_assets_json=existing_assets,
                )

            # Refuses mismatched source commit.
            with self.assertRaisesRegex(ValueError, "release-receipt-commit-mismatch"):
                exporter.finalize_release("v1.0.1", "b" * 40, partial_assets, partial_receipts, root / "bad-commit")


if __name__ == "__main__":
    unittest.main()
