import copy
import hashlib
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import export_unsigned_release as exporter


COMMIT = "a" * 40
VERSION = exporter.load_identity()["version"]
TAG = "v" + VERSION


def workspace_fixture(root):
    from product_build_policy import resolve_product_policy, NEW_V103_INTENT, workspace_overlays
    for target in ("linux-x64", "windows-x64", "macos-x64"):
        policy = resolve_product_policy("1.0.3", NEW_V103_INTENT, target)
        path = root / policy.overlay
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes((json.dumps(policy.expected_overlay(), indent=2) + "\n").encode())
    blobs = []
    def tracked(name):
        blobs.append((root / name).read_bytes())
        return blobs[-1]
    _, digest = workspace_overlays(root, tracked)
    return blobs, digest


def hosted_product_env(source, tree, **overrides):
    return {"CI":"true", "GITHUB_ACTIONS":"true", "RUNNER_ENVIRONMENT":"github-hosted",
            "GITHUB_REPOSITORY":"ojbkxc/Pixh", "GITHUB_REPOSITORY_ID":"1519224815",
            "GITHUB_EVENT_NAME":"workflow_dispatch", "GITHUB_REF":"refs/heads/main",
            "GITHUB_JOB":"build", "GITHUB_WORKFLOW":"Pixh protected new release",
            "GITHUB_WORKFLOW_REF":"ojbkxc/Pixh/.github/workflows/new-release.yml@refs/heads/main",
            "GITHUB_WORKFLOW_SHA":source, "GITHUB_SHA":source, "GITHUB_RUN_ID":"123",
            "GITHUB_RUN_ATTEMPT":"1", "GITHUB_ACTOR":"ojbkxc", "GITHUB_ACTOR_ID":"48278853",
            "GITHUB_TRIGGERING_ACTOR":"ojbkxc", "PIXH_SIGNING_INTENT":"publish-new-v1.0.3",
            "PIXH_EXPECTED_SOURCE":source, "PIXH_EXPECTED_TREE":tree, **overrides}


def make_receipt(target, asset_bytes, commit=COMMIT, **overrides):
    digest = hashlib.sha256(asset_bytes).hexdigest()
    ext = {"windows-x64": "exe", "linux-x64": "deb", "macos-x64": "dmg", "macos-arm64": "dmg"}[target]
    receipt = {
        "status": "verified-unsigned-candidate-byte-inspection",
        "candidate": {
            "schemaVersion": 1,
            "version": VERSION,
            "tag": TAG,
            "sourceCommit": commit,
            "target": target,
            "asset": f"Pixh-{VERSION}-{target}.{ext}",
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


PRODUCT_CONTEXT = {
    "sourceCommit": COMMIT, "sourceTree": "b"*40, "runId": "123",
    "runAttempt": "1", "overlaySha256": "c"*64,
}


def product_receipts(target, payload):
    context = {k: PRODUCT_CONTEXT[k] for k in ("sourceCommit","sourceTree","runId","runAttempt")}
    context["target"] = target
    context["workspaceVersion"] = VERSION
    product = exporter.build_record(context, PRODUCT_CONTEXT["overlaySha256"],
                                    "d"*64, (123,"e"*64))
    flags = {k:True for k in exporter.PRODUCT_FLAGS}
    candidate = make_receipt(target,payload,**flags,sourceTree=PRODUCT_CONTEXT["sourceTree"],
        runId=PRODUCT_CONTEXT["runId"],runAttempt=PRODUCT_CONTEXT["runAttempt"],
        nativeSha256="e"*64,nativeProductBuild=product,scope="private-extracted-normal-executable",
        actualSystemInstallation=False,systemInstallationPerformed=False,
        functionalSmokeScope="separate-feature-workflow-gate",
        noticeResources={"projectLicenseVerified":True,"inventorySha256":"f"*64,
                         "licenseComplianceVerified":False})
    system={"status":"disposable-runner-system-install-and-remove-verified",
        "scope":"user-app-copy" if target.startswith("macos-") else "native-package-install",
        "sourceCommit":COMMIT,"target":target,"assetSha256":candidate["candidate"]["sha256"],
        "noticeInventorySha256":"f"*64,
        "normalLaunch":{"scope":"system-installed-normal-executable",
            "systemInstallationPerformed":False,**{k:True for k in exporter.NORMAL_FLAGS},**flags,
            "nativeSha256":"e"*64,"nativeBytes":123,"nativeProductBuild":copy.deepcopy(product)},
        "systemInstallationPerformed":True,"signatureStatus":"not-verified",
        "uninstallScope":"native-package-removed-installer-may-retain-preference" if target=="windows-x64" else "owned-package-or-app-removed",
        "licenseComplianceVerified":False,"gatekeeperOrSmartScreenVerified":False,
        "publication":"disabled"}
    return candidate,system


class ProductReleaseProofTests(unittest.TestCase):
    def test_trusted_context_is_independent_of_receipt_and_requires_exact_checkout(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()
            blobs, digest = workspace_fixture(root)
            env=hosted_product_env(COMMIT, PRODUCT_CONTEXT["sourceTree"])
            (root/"release").mkdir()
            (root/"release/identity.json").write_text(json.dumps({**exporter.load_identity(),"version":"1.0.3"}),encoding="utf-8")
            responses=[(PRODUCT_CONTEXT["sourceTree"]+"\n").encode(),(COMMIT+"\n").encode(),b"",*blobs]
            with patch.object(exporter.os,"environ",env),patch.object(exporter,"command",side_effect=responses):
                actual=exporter.trusted_product_context(root)
                self.assertEqual(actual,{**PRODUCT_CONTEXT,
                    "overlaySha256":digest})
            for changed in ({"RUNNER_ENVIRONMENT":"self-hosted"},{"GITHUB_SHA":"b"*40},
                            {"GITHUB_RUN_ATTEMPT":"0"},{"GITHUB_REPOSITORY":"other/project"}):
                with patch.object(exporter.os,"environ",{**env,**changed}), \
                     patch.object(exporter,"command",side_effect=responses):
                    with self.assertRaises(ValueError):exporter.trusted_product_context(root)

    def test_current_workflow_requires_explicit_new_version_intent_and_exact_scope(self):
        source,tree=COMMIT,PRODUCT_CONTEXT["sourceTree"]
        env=hosted_product_env(source,tree)
        for job in ("build","sign","publish","execute_publication"):
            exporter.require_product_workflow_context({**env,"GITHUB_JOB":job},"1.0.3",source,tree)
        for key,value in {
            "GITHUB_EVENT_NAME":"push", "GITHUB_REF":"refs/heads/other", "GITHUB_JOB":"verify",
            "GITHUB_REPOSITORY":"ojbkxc/PIXH", "GITHUB_REPOSITORY_ID":"1",
            "GITHUB_WORKFLOW":"Pixh release candidate verification",
            "GITHUB_WORKFLOW_REF":"ojbkxc/Pixh/.github/workflows/new-release.yml@refs/heads/other",
            "GITHUB_WORKFLOW_SHA":"b"*40, "GITHUB_ACTOR":"other", "GITHUB_ACTOR_ID":"1",
            "GITHUB_TRIGGERING_ACTOR":"other", "GITHUB_RUN_ATTEMPT":"2",
            "PIXH_SIGNING_INTENT":"encrypt-replacement-v1.0.1", "PIXH_EXPECTED_SOURCE":"b"*40,
            "PIXH_EXPECTED_TREE":"a"*40,
        }.items():
            with self.subTest(key=key), self.assertRaises(ValueError):
                exporter.require_product_workflow_context({**env,key:value},"1.0.3",source,tree)
        for key in ("PIXH_SIGNING_INTENT","PIXH_EXPECTED_SOURCE","PIXH_EXPECTED_TREE"):
            missing={k:v for k,v in env.items() if k!=key}
            with self.subTest(missing=key), self.assertRaises(ValueError):
                exporter.require_product_workflow_context(missing,"1.0.3",source,tree)
        historical={**env,"GITHUB_WORKFLOW":"Pixh release candidate verification",
            "GITHUB_WORKFLOW_REF":"ojbkxc/Pixh/.github/workflows/release.yml@refs/heads/main"}
        exporter.require_product_workflow_context(historical,"1.0.1",source,tree)
        for scope,version in ((env,"1.0.1"),(historical,"1.0.3"),(env,"1.0.4")):
            with self.assertRaises(ValueError):
                exporter.require_product_workflow_context(scope,version,source,tree)

    def test_all_target_product_and_installed_proof_binding(self):
        identity=exporter.load_identity()
        for target in identity["targets"]:
            candidate,system=product_receipts(target,b"synthetic payload")
            self.assertEqual(exporter.validate_product_installed(identity,candidate,system,target,PRODUCT_CONTEXT),
                             (candidate["candidate"]["asset"],candidate["candidate"]["bytes"],candidate["candidate"]["sha256"]))

    def test_negative_build_source_native_and_install_mismatches(self):
        identity=exporter.load_identity()
        target="windows-x64"
        candidate,system=product_receipts(target,b"synthetic payload")
        cases=[
            (("candidate","sourceCommit"),"b"*40),
            (("nativeProductBuild","sourceCommit"),"b"*40),
            (("nativeProductBuild","sourceTree"),"a"*40),
            (("nativeProductBuild","runId"),"124"),
            (("nativeProductBuild","runAttempt"),"2"),
            (("nativeProductBuild","target"),"linux-x64"),
            (("nativeProductBuild","features"),"tauri/custom-protocol"),
            (("nativeProductBuild","overlaySha256"),"a"*64),
            (("nativeProductBuild","nativeSha256"),"a"*64),
            (("nativeSha256",),"a"*64),
            (("sourceTree",),"a"*40),
            (("nativeProductBuild","nativeBytes"),True),
            (("nativeProductBuild","baselineNativeSha256"),"e"*64),
            (("productStartupNoMigration",),False),
            (("productStartupNoProviderMetadata",),False),
            (("runAttempt",),"2"),
            (("signatureStatus",),"verified"),
            (("publication",),"enabled"),
        ]
        def changed(obj,path,value):
            obj=copy.deepcopy(obj)
            target=obj
            for key in path[:-1]:target=target[key]
            target[path[-1]]=value
            return obj
        for path,value in cases:
            with self.subTest(candidate=path),self.assertRaises(ValueError):
                exporter.validate_product_installed(identity,changed(candidate,path,value),system,target,PRODUCT_CONTEXT)
        for path,value in [
            (("assetSha256",),"a"*64),
            (("sourceCommit",),"b"*40),
            (("target",),"linux-x64"),
            (("noticeInventorySha256",),"a"*64),
            (("systemInstallationPerformed",),False),
            (("uninstallScope",),"anything"),
            (("signatureStatus",),"verified"),
            (("licenseComplianceVerified",),True),
            (("publication",),"enabled"),
            (("normalLaunch","productStartupNoMigration"),False),
            (("normalLaunch","productStartupNoProviderMetadata"),False),
            (("normalLaunch","nativeSha256"),"a"*64),
            (("normalLaunch","nativeBytes"),124),
            (("normalLaunch","nativeProductBuild","runAttempt"),"2"),
        ]:
            with self.subTest(system=path),self.assertRaises(ValueError):
                exporter.validate_product_installed(identity,candidate,changed(system,path,value),target,PRODUCT_CONTEXT)
        for key in ("productStartupNoMigration","nativeProductBuild"):
            bad=copy.deepcopy(system);del bad["normalLaunch"][key]
            with self.assertRaises(ValueError):
                exporter.validate_product_installed(identity,candidate,bad,target,PRODUCT_CONTEXT)

    def test_stage_finalize_strict_pair_and_no_legacy_fallthrough(self):
        target="windows-x64";payload=b"synthetic fixture payload"
        candidate,system=product_receipts(target,payload)
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp);target_dir=root/"target";bundle=target_dir/"release/bundle/nsis";bundle.mkdir(parents=True)
            (bundle/"fixture.exe").write_bytes(payload)
            log=root/"receipt.log"
            def write(*records):log.write_text("\n".join(json.dumps(r) for r in records)+"\n")
            unavailable={"status":"same-job-private-install-pair-unavailable","stagingAuthorized":False}
            for i,records in enumerate(((candidate,), (candidate,unavailable),
                                        (candidate,system,system),(candidate,candidate,system))):
                write(*records)
                with self.assertRaises(ValueError):
                    exporter.stage_asset(target,log,root/f"a{i}",root/f"r{i}",target_dir=target_dir,
                                         product_context=PRODUCT_CONTEXT)
                self.assertFalse((root/f"a{i}").exists())
            write(candidate,system,unavailable)
            with self.assertRaisesRegex(ValueError,"release-product-proof-required"):
                exporter.stage_asset(target,log,root/"legacy",root/"legacy-r",target_dir=target_dir)
            assets=root/"assets";receipts=root/"receipts"
            exporter.stage_asset(target,log,assets,receipts,target_dir=target_dir,product_context=PRODUCT_CONTEXT)
            staged_path=receipts/f"{target}.receipt.json"
            staged=json.loads(staged_path.read_text())
            self.assertEqual(staged,{"scope":exporter.PRODUCT_RECEIPT_SCOPE,
                             "candidateReceipt":candidate,"systemReceipt":system})
            result=exporter.finalize_release(TAG,COMMIT,assets,receipts,root/"final",
                                             product_context=PRODUCT_CONTEXT)
            self.assertEqual(result["newAssets"],[candidate["candidate"]["asset"]])
            self.assertIn("本次新增资产通过隔离 GitHub",Path(result["notesPath"]).read_text())
            with self.assertRaises(ValueError):
                exporter.finalize_release(TAG,COMMIT,assets,receipts,root/"legacy-final")
            for i,change in enumerate(("missing-system","wrong-native","wrong-run")):
                altered=copy.deepcopy(staged)
                if change=="missing-system":del altered["systemReceipt"]
                elif change=="wrong-native":altered["systemReceipt"]["normalLaunch"]["nativeSha256"]="a"*64
                else:altered["candidateReceipt"]["nativeProductBuild"]["runId"]="124"
                staged_path.write_text(json.dumps(altered))
                with self.assertRaises(ValueError):
                    exporter.finalize_release(TAG,COMMIT,assets,receipts,root/f"bad{i}",
                                             product_context=PRODUCT_CONTEXT)
                self.assertFalse((root/f"bad{i}").exists())


class UnsignedReleaseExporterTests(unittest.TestCase):
    def test_check_tag_and_rejections(self):
        info = exporter.check_tag(TAG)
        self.assertEqual(info["tag"], TAG)
        self.assertEqual(info["version"], VERSION)
        self.assertEqual(info["targets"], ["windows-x64", "linux-x64", "macos-x64", "macos-arm64"])
        for bad in (VERSION, "v1.0.0", "v01.0.1", TAG + "-rc1"):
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
            (root / "Cargo.toml").write_text(f'[workspace.package]\nversion = "{VERSION}"\n', encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "release-tauri-config-mismatch"):
                exporter.check_tag(TAG, root=root)

            conf["version"] = VERSION
            (root / "apps/desktop/src-tauri/tauri.conf.json").write_text(json.dumps(conf), encoding="utf-8")
            (root / "Cargo.toml").write_text('[workspace.package]\nversion = "0.0.1"\n', encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "release-cargo-version-mismatch"):
                exporter.check_tag(TAG, root=root)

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
            installer = nsis_dir / f"Pixh_{VERSION}_x64-setup.exe"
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
            self.assertEqual(staged["asset"], f"Pixh-{VERSION}-windows-x64.exe")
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
            (deb_dir / f"Pixh_{VERSION}_amd64.deb").symlink_to(real)
            receipt_log = root / "rec.json"
            receipt_log.write_text(json.dumps(make_receipt("linux-x64", payload)), encoding="utf-8")
            with self.assertRaises(ValueError):
                exporter.stage_asset("linux-x64", receipt_log, root / "out", root / "recout", target_dir=target_dir)

            assets = root / "assets"
            receipts = root / "receipts"
            assets.mkdir()
            receipts.mkdir()
            (assets / f"Pixh-{VERSION}-linux-x64.deb").symlink_to(real)
            (receipts / "linux-x64.receipt.json").write_text(json.dumps(make_receipt("linux-x64", payload)), encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "release-asset-not-regular"):
                exporter.finalize_release(TAG, COMMIT, assets, receipts, root / "final")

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
                name = f"Pixh-{VERSION}-{target}.{ext}"
                (assets / name).write_bytes(data)
                (receipts / f"{target}.receipt.json").write_text(json.dumps(make_receipt(target, data)), encoding="utf-8")
                expected[name] = hashlib.sha256(data).hexdigest()

            out = root / "out"
            result = exporter.finalize_release(TAG, COMMIT, assets, receipts, out)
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
            win_name = f"Pixh-{VERSION}-windows-x64.exe"
            existing_sums = root / "existing.txt"
            existing_sums.write_text(f"{expected[win_name]}  {win_name}\n", encoding="utf-8")
            existing_assets = root / "existing-assets.json"
            existing_assets.write_text(json.dumps([win_name, "SHA256SUMS.txt"]), encoding="utf-8")
            partial_assets = root / "partial-assets"
            partial_receipts = root / "partial-receipts"
            partial_assets.mkdir()
            partial_receipts.mkdir()
            linux_name = f"Pixh-{VERSION}-linux-x64.deb"
            linux_data = (assets / linux_name).read_bytes()
            (partial_assets / linux_name).write_bytes(linux_data)
            (partial_receipts / "linux-x64.receipt.json").write_text(
                json.dumps(make_receipt("linux-x64", linux_data)), encoding="utf-8"
            )
            partial_out = root / "partial-out"
            merged = exporter.finalize_release(
                TAG,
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
                    TAG,
                    COMMIT,
                    assets,
                    receipts,
                    root / "blocked",
                    existing_assets_json=existing_assets,
                )

            # Refuses mismatched source commit.
            with self.assertRaisesRegex(ValueError, "release-receipt-commit-mismatch"):
                exporter.finalize_release(TAG, "b" * 40, partial_assets, partial_receipts, root / "bad-commit")


if __name__ == "__main__":
    unittest.main()
