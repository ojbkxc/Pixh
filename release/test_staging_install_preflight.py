import copy
import hashlib
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from staging_install_preflight import (
    bind_installed_candidate, bind_installed_matrix, verify_installed_binding,
    receipt_digest, PAIR_SCOPE,
)
from staging_preflight import NORMAL
from private_candidate import file_digest

IDENTITY = json.loads((Path(__file__).parent / "identity.json").read_text())
SOURCE = "a" * 40
TREE = "b" * 40
RUN = "123"
ATTEMPT = "2"
NOTICE = "e" * 64
JOBS = {target: str(456 + i) for i, target in enumerate(IDENTITY["targets"])}


class InstalledStageTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve(strict=True)

    def fixture(self, target="linux-x64"):
        version = IDENTITY["version"]
        asset = f"Pixh-{version}-{target}.{IDENTITY['artifactExtensions'][target]}"
        path = self.root / asset
        path.write_bytes(("synthetic installation evidence " + target).encode())
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        extracted_normal = dict.fromkeys(NORMAL, True)
        extracted_normal.update(scope="private-extracted-normal-executable",
                                systemInstallationPerformed=False)
        receipt = {
            "status": "verified-unsigned-candidate-byte-inspection",
            "sourceTree": TREE, "runId": RUN, "runAttempt": ATTEMPT,
            "nativeSha256": "d" * 64,
            "candidate": {"schemaVersion": 1, "version": version,
                          "tag": "v" + version, "sourceCommit": SOURCE,
                          "target": target, "asset": asset,
                          "bytes": path.stat().st_size, "sha256": digest},
            **extracted_normal,
            "functionalSmokeScope": "separate-feature-workflow-gate",
            "signatureStatus": "not-verified", "actualSystemInstallation": False,
            "publication": "disabled",
            "noticeResources": {
                "scope": "actual-package-notice-resource-subset-not-linked-runtime-graph",
                "inventorySha256": NOTICE, "projectLicenseVerified": True,
                "licenseComplianceVerified": False,
            },
        }
        installed = {
            "status": "disposable-runner-system-install-and-remove-verified",
            "scope": "user-app-copy" if target.startswith("macos-") else "native-package-install",
            "sourceCommit": SOURCE, "target": target, "assetSha256": digest,
            "noticeInventorySha256": NOTICE,
            "normalLaunch": dict(extracted_normal, scope="system-installed-normal-executable"),
            "systemInstallationPerformed": True, "signatureStatus": "not-verified",
            "uninstallScope": ("native-package-removed-installer-may-retain-preference"
                               if target == "windows-x64" else "owned-package-or-app-removed"),
            "licenseComplianceVerified": False, "gatekeeperOrSmartScreenVerified": False,
            "publication": "disabled",
        }
        context = {"sourceCommit": SOURCE, "sourceTree": TREE, "runId": RUN,
                   "runAttempt": ATTEMPT, "jobId": JOBS[target], "target": target}
        trusted = dict(job_context=context, source=SOURCE, tree=TREE,
                       run_id=RUN, attempt=ATTEMPT, job_id=JOBS[target],
                       target=target, notice_inventory=NOTICE)
        return receipt, installed, path, trusted

    def bind(self, fixture):
        receipt, installed, path, trusted = fixture
        return bind_installed_candidate(IDENTITY, receipt, installed, path, **trusted)

    def test_all_target_scopes_positive_never_authority(self):
        for target in IDENTITY["targets"]:
            fixture = self.fixture(target)
            bound = self.bind(fixture)
            self.assertEqual(bound["scope"], PAIR_SCOPE)
            self.assertEqual(bound["systemReceiptSha256"], receipt_digest(fixture[1]))
            self.assertEqual(bound["candidateReceiptSha256"], receipt_digest(fixture[0]))
            self.assertEqual(bound["jobId"], JOBS[target])
            self.assertEqual(bound["installScope"], fixture[1]["scope"])
            self.assertTrue(bound["systemInstallationPerformed"])
            self.assertFalse(bound["stagingAuthorized"])
            self.assertFalse(bound["licenseComplianceVerified"])
            self.assertEqual(bound["signatureStatus"], "not-verified")

    def test_independently_expected_job_or_run_does_not_match_envelope(self):
        for key, value in (("job_id", "999"), ("source", "c" * 40), ("tree", "c" * 40),
                           ("run_id", "999"), ("attempt", "3"), ("target", "windows-x64")):
            with self.subTest(key=key):
                fix = self.fixture()
                fix[3][key] = value
                with self.assertRaises(ValueError):
                    self.bind(fix)
        fix = self.fixture()
        fix[3]["job_context"]["jobId"] = "999"
        with self.assertRaises(ValueError):
            self.bind(fix)

    def test_cross_candidate_or_installed_record_rejected(self):
        for key, value in (("sourceCommit", "c" * 40), ("target", "macos-arm64"),
                           ("assetSha256", "f" * 64), ("noticeInventorySha256", "f" * 64)):
            with self.subTest(key=key):
                fix = self.fixture()
                fix[1][key] = value
                with self.assertRaises(ValueError):
                    self.bind(fix)
        fix = self.fixture()
        fix[3]["notice_inventory"] = "f" * 64
        with self.assertRaises(ValueError):
            self.bind(fix)

    def test_system_install_cleanup_and_claims_fail_closed(self):
        for key, value in (
            ("status", "failed"), ("scope", "user-app-copy"),
            ("uninstallScope", "not-removed"), ("systemInstallationPerformed", 1),
            ("signatureStatus", "signed"), ("licenseComplianceVerified", True),
            ("gatekeeperOrSmartScreenVerified", True), ("publication", "enabled"),
        ):
            with self.subTest(key=key):
                fix = self.fixture()
                fix[1][key] = value
                with self.assertRaises(ValueError):
                    self.bind(fix)
        for key in NORMAL:
            with self.subTest(key=key):
                fix = self.fixture()
                fix[1]["normalLaunch"][key] = False
                with self.assertRaises(ValueError):
                    self.bind(fix)

    def test_extract_proof_cannot_replace_installed_proof(self):
        fix = self.fixture()
        fix[1]["normalLaunch"]["scope"] = "private-extracted-normal-executable"
        with self.assertRaises(ValueError):
            self.bind(fix)

    def test_file_mutation_before_and_during_recheck_rejected(self):
        fix = self.fixture()
        fix[2].write_bytes(b"replaced")
        with self.assertRaises(ValueError):
            self.bind(fix)
        fix = self.fixture()
        def mutate_after_digest(path):
            result = file_digest(path)
            path.write_bytes(b"mutated after second digest")
            return result
        with patch("staging_install_preflight.file_digest", side_effect=mutate_after_digest):
            with self.assertRaises(ValueError):
                self.bind(fix)

    def test_noncanonical_alias_and_hardlink_rejected(self):
        fix = self.fixture()
        sub = self.root / "alias"
        sub.mkdir()
        hardlink = sub / fix[2].name
        os.link(fix[2], hardlink)
        with self.assertRaises(ValueError):
            self.bind(fix)
        hardlink.unlink()
        with self.assertRaises(ValueError):
            self.bind((fix[0], fix[1], sub / ".." / fix[2].name, fix[3]))

    def test_rebinding_rejects_changed_pair_and_claims(self):
        fix = self.fixture()
        binding = self.bind(fix)
        self.assertEqual(verify_installed_binding(binding, IDENTITY, *fix[:3], **fix[3]), binding)
        modified = copy.deepcopy(binding)
        modified["stagingAuthorized"] = True
        with self.assertRaises(ValueError):
            verify_installed_binding(modified, IDENTITY, *fix[:3], **fix[3])
        # The candidate helper may accept an extra informational field, but
        # this changes the canonical digest and must not reuse the binding.
        fix[0]["extraInfo"] = "different"
        with self.assertRaises(ValueError):
            verify_installed_binding(binding, IDENTITY, *fix[:3], **fix[3])

    def test_matrix_rejects_duplicates_wrong_jobs_or_mixed_run(self):
        bindings = [self.bind(self.fixture(target)) for target in IDENTITY["targets"]]
        summary = bind_installed_matrix(IDENTITY, bindings, job_ids=JOBS)
        self.assertFalse(summary["stagingAuthorized"])
        self.assertEqual(summary["targets"], sorted(IDENTITY["targets"]))
        with self.assertRaises(ValueError):
            bind_installed_matrix(IDENTITY, bindings[:-1], job_ids=JOBS)
        with self.assertRaises(ValueError):
            bind_installed_matrix(IDENTITY, bindings[:-1] + bindings[:1], job_ids=JOBS)
        duplicated_jobs = dict.fromkeys(JOBS, "456")
        with self.assertRaises(ValueError):
            bind_installed_matrix(IDENTITY, bindings, job_ids=duplicated_jobs)
        for field, value in (("jobId", "999"), ("sourceCommit", "c" * 40),
                             ("sourceTree", "c" * 40), ("runId", "999"),
                             ("runAttempt", "3"), ("noticeInventorySha256", "f" * 64),
                             ("sha256", bindings[0]["sha256"]),
                             ("candidateReceiptSha256", bindings[0]["candidateReceiptSha256"]),
                             ("systemReceiptSha256", bindings[0]["systemReceiptSha256"])):
            with self.subTest(field=field):
                changed = copy.deepcopy(bindings)
                changed[-1][field] = value
                with self.assertRaises(ValueError):
                    bind_installed_matrix(IDENTITY, changed, job_ids=JOBS)


if __name__ == "__main__":
    unittest.main()
