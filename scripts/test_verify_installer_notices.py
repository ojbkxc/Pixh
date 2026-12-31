"""Synthetic extracted-candidate tree tests, never install or execute."""
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import verify_installer_notices as audit


class CandidateTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name).resolve() / "candidate"
        self.root.mkdir()
        self.notice = self.root / "resources/notices"
        (self.notice / "texts").mkdir(parents=True)
        self.rel = "resources/notices"
        self.expected = {"lock": "1" * 64}
        self.first = self.text(b"Original license\r\n")
        self.second = self.text(b"Repository license\n")
        self.archive = {"scope": "cargo-lock-registry-source-license-notices-not-legal-clearance",
            "lockSha256": self.expected["lock"], "licenseComplianceVerified": False,
            "packages": [{"package":"a","version":"1.0.0","archiveSha256":"a"*64,"notices":[self.first]},
                         {"package":"b","version":"1.0.0","archiveSha256":"b"*64,"notices":[]}],
            "missingOriginalNotices": [{"package":"b","version":"1.0.0"}]}
        self.supplement = {"scope":"pinned-official-repository-original-notices-not-package-archive-or-legal-clearance",
            "lockSha256":self.expected["lock"],"licenseComplianceVerified":False,
            "packages":[{"package":"b","version":"1.0.0","archiveSha256":"b"*64,
                         "packageArchiveNoticeAbsent":True,"licenseComplianceVerified":False,
                         "repositoryNotices":[self.second]}]}
        self.write_manifests()
        (self.root / "pixh.exe").write_bytes(b"MZfixed synthetic test not an executable")
        (self.root / "app.mjs").write_bytes(b"// synthetic frontend")

    def text(self, b):
        h = audit.sha(b)
        (self.notice / "texts" / (h+".txt")).write_bytes(b)
        return {"sha256":h,"bytes":len(b)}

    def doc(self, name, value):
        data=json.dumps(value).encode()
        (self.notice/name).write_bytes(data)
        return audit.sha(data)

    def write_manifests(self):
        self.expected["archive"]=self.doc("manifest.json",self.archive)
        self.supplement["sourceArchiveInventorySha256"]=self.expected["archive"]
        self.expected["supplement"]=self.doc("repository-supplement.json",self.supplement)

    def run_audit(self):
        return audit.audit(self.root,"windows",self.rel,self.expected)

    def test_exact_actual_resource_and_notice_bytes_with_gaps(self):
        report=self.run_audit()
        self.assertEqual(report["notices"]["archiveOriginalNoticeAbsences"],1)
        self.assertEqual(report["notices"]["registryLockUniverseCount"],2)
        self.assertEqual(report["notices"]["verifiedDistinctTextFiles"],2)
        self.assertEqual(report["resourceClasses"]["native-binary-or-library"]["files"],1)
        self.assertEqual(report["resourceClasses"]["web-or-asset-resource"]["files"],1)
        self.assertEqual(report["files"],6)
        self.assertFalse(report["licenseComplianceVerified"])
        self.assertFalse(report["actualInstallerVerified"])
        self.assertFalse(report["osLibraryLinkageVerified"])
        self.assertFalse(report["buildOnlyDependencyClassificationVerified"])
        self.assertEqual(report["inventorySha256"],self.run_audit()["inventorySha256"])

    def test_optional_project_license_exact_bytes(self):
        self.assertFalse(self.run_audit()["projectLicense"]["verified"])
        data = b"synthetic original project license"
        (self.root / "LICENSE").write_bytes(data)
        result = audit.audit(self.root, "linux", self.rel, self.expected, ("LICENSE", audit.sha(data)))
        self.assertTrue(result["projectLicense"]["verified"])
        self.assertFalse(result["licenseComplianceVerified"])
        with self.assertRaisesRegex(audit.AuditError, "project-license-byte-mismatch"):
            audit.audit(self.root, "linux", self.rel, self.expected, ("LICENSE", "f"*64))

    def test_optional_remaining_manifest_refs_and_bindings(self):
        third=self.text(b"source header")
        remaining={"scope":"six-remaining-source-attribution-evidence-strengths-not-legal-clearance",
                   "currentLockSha256":self.expected["lock"],
                   "sourceArchiveInventorySha256":self.expected["archive"],
                   "sourceRepositorySupplementSha256":self.expected["supplement"],
                   "licenseComplianceVerified":False,"archiveAbsenceCount":1,
                   "packages":[{"package":"b","version":"1.0.0","archiveSha256":"b"*64,
                                "packageArchiveNoticeAbsent":True,"licenseComplianceVerified":False,
                                "sourceHeader":{**third,"storage":"additional-evidence-text"}}]}
        self.expected["remaining"]=self.doc("remaining-source-evidence.json",remaining)
        report=self.run_audit()
        self.assertEqual(report["notices"]["remainingSourceEvidenceRows"],1)
        self.assertEqual(report["notices"]["verifiedDistinctTextFiles"],3)
        remaining["sourceRepositorySupplementSha256"]="0"*64
        self.expected["remaining"]=self.doc("remaining-source-evidence.json",remaining)
        with self.assertRaisesRegex(audit.AuditError,"remaining-source-binding"):
            self.run_audit()

    def test_tampered_hashed_text_or_manifest_refused(self):
        path=self.notice/"texts"/(self.first["sha256"]+".txt")
        path.write_bytes(b"tampered")
        with self.assertRaisesRegex(audit.AuditError,"notice-text-missing-or-mismatch"):
            self.run_audit()
        (self.notice/"manifest.json").write_bytes(b"{}")
        with self.assertRaisesRegex(audit.AuditError,"notice-manifest-hash"):
            self.run_audit()

    def test_supplement_missing_package_and_git_blob_refusal(self):
        self.supplement["packages"][0]["repositoryNotices"][0]["gitBlobSha1"]="f"*40
        self.write_manifests()
        with self.assertRaisesRegex(audit.AuditError,"notice-git-blob-mismatch"):
            self.run_audit()
        self.supplement["packages"]=[]
        self.write_manifests()
        with self.assertRaisesRegex(audit.AuditError,"supplement-gap-mismatch"):
            self.run_audit()

    def test_unbound_extra_notice_and_build_review(self):
        (self.root/"artifact.rlib").write_bytes(b"fixture")
        self.assertEqual(self.run_audit()["resourceClasses"]["review-build-or-debug-artifact"]["files"],1)
        self.text(b"unbound")
        with self.assertRaisesRegex(audit.AuditError,"unbound-notice-text"):
            self.run_audit()

    def test_path_and_case_collision_refused(self):
        (self.root/"APP.MJS").write_bytes(b"case duplicate")
        if not {"APP.MJS", "app.mjs"} <= {p.name for p in self.root.iterdir()}:
            self.skipTest("case-insensitive filesystem cannot represent the collision")
        with self.assertRaisesRegex(audit.AuditError,"portable-path-collision"):
            self.run_audit()
        with self.assertRaises(audit.AuditError):
            audit.audit(self.root,"windows","../outside",self.expected)

    def test_symlink_and_hardlink_refused(self):
        outside=Path(self.temp.name)/"outside"
        outside.write_bytes(b"never read")
        link=self.root/"link"
        try:
            link.symlink_to(outside)
        except OSError:
            self.skipTest("symlink unavailable")
        with self.assertRaisesRegex(audit.AuditError,"nonordinary-candidate-entry"):
            self.run_audit()
        link.unlink()
        os.link(outside,link)
        with self.assertRaisesRegex(audit.AuditError,"nonordinary-candidate-entry"):
            self.run_audit()

    def test_bounds_and_duplicate_json_refused(self):
        with patch.object(audit,"MAX_FILE_BYTES",2):
            with self.assertRaisesRegex(audit.AuditError,"candidate-file-size"):
                self.run_audit()
        b=b'{"scope":"one","scope":"two"}'
        (self.notice/"manifest.json").write_bytes(b)
        self.expected["archive"]=audit.sha(b)
        with self.assertRaisesRegex(audit.AuditError,"duplicate-manifest-json-key"):
            self.run_audit()


if __name__ == "__main__":
    unittest.main()
