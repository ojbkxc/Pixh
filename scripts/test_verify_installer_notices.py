"""Synthetic extracted-candidate tree tests, never install or execute."""
import json
import os
from pathlib import Path
import tempfile
import time
from types import SimpleNamespace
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

    def test_windows_312_cross_api_ctime_semantics_only(self):
        fields = dict(st_dev=5,st_ino=19,st_mode=0o100666,st_nlink=1,st_size=12,
                      st_mtime_ns=200,st_ctime_ns=100,st_birthtime_ns=100)
        by_path = SimpleNamespace(**fields)
        by_fd = SimpleNamespace(**dict(fields,st_ctime_ns=250))
        self.assertTrue(audit.opened_state_matches(by_path,by_fd,windows=True))
        self.assertFalse(audit.opened_state_matches(by_path,by_fd,windows=False))
        for key,value in (("st_dev",6),("st_ino",20),("st_mode",0o100444),("st_nlink",2),
                          ("st_size",13),("st_mtime_ns",201),("st_birthtime_ns",101)):
            with self.subTest(key=key):
                wrong=SimpleNamespace(**dict(vars(by_fd),**{key:value}))
                self.assertFalse(audit.opened_state_matches(by_path,wrong,windows=True))
        no_birth=SimpleNamespace(**vars(by_fd))
        del no_birth.st_birthtime_ns
        self.assertFalse(audit.opened_state_matches(by_path,no_birth,windows=True))
        wrong_path=SimpleNamespace(**dict(fields,st_ctime_ns=110))
        self.assertFalse(audit.opened_state_matches(wrong_path,by_fd,windows=True))
        zero_identity=SimpleNamespace(**dict(fields,st_ino=0))
        self.assertFalse(audit.opened_state_matches(zero_identity,
                         SimpleNamespace(**dict(vars(by_fd),st_ino=0)),windows=True))
        # The same-descriptor change-time comparison is intentionally strict.
        self.assertNotEqual(audit.state(by_fd),
                            audit.state(SimpleNamespace(**dict(vars(by_fd),st_ctime_ns=251))))

    def test_windows_path_only_execute_bits_precise_suffix_and_identity(self):
        fields = dict(st_dev=5,st_ino=19,st_mode=0o100666,st_nlink=1,st_size=12,
                      st_mtime_ns=200,st_ctime_ns=250,st_birthtime_ns=100,
                      st_file_attributes=0x20)
        by_fd = SimpleNamespace(**fields)
        by_path = SimpleNamespace(**dict(fields,st_mode=0o100777,st_ctime_ns=100))
        for name in ("pixh.exe","UNINSTALL.EXE","test.bat","test.CMD","test.com"):
            with self.subTest(name=name):
                self.assertTrue(audit.opened_state_matches(by_path,by_fd,windows=True,name=name))
        for name in ("test.dll","test.txt","test","test.exe.txt"):
            with self.subTest(name=name):
                self.assertEqual(audit.opened_state_refusal(by_path,by_fd,windows=True,name=name),
                                 "candidate-file-opened-mode-mismatch")
        self.assertFalse(audit.opened_state_matches(by_path,by_fd,windows=False,name="pixh.exe"))
        wrong_mode=SimpleNamespace(**dict(vars(by_path),st_mode=0o100555))
        self.assertEqual(audit.opened_state_refusal(wrong_mode,by_fd,windows=True,name="pixh.exe"),
                         "candidate-file-opened-mode-mismatch")
        partial_execute=SimpleNamespace(**dict(vars(by_path),st_mode=0o100766))
        self.assertEqual(audit.opened_state_refusal(partial_execute,by_fd,windows=True,name="pixh.exe"),
                         "candidate-file-opened-mode-mismatch")
        cases = (
            ("st_dev", 6, "dev-mismatch"), ("st_ino", 20, "ino-mismatch"),
            ("st_nlink", 2, "nlink-mismatch"), ("st_size", 13, "size-mismatch"),
            ("st_mtime_ns", 201, "mtime-mismatch"),
            ("st_birthtime_ns", 101, "birthtime-mismatch"),
            ("st_file_attributes", 0x21, "attributes-mismatch"),
            ("st_ctime_ns", 99, "ctime-semantics-mismatch"),
        )
        for field,value,reason in cases:
            with self.subTest(field=field):
                wrong=SimpleNamespace(**dict(fields,**{field:value}))
                self.assertEqual(audit.opened_state_refusal(by_path,wrong,windows=True,name="pixh.exe"),
                                 "candidate-file-opened-"+reason)
        missing_attrs=SimpleNamespace(**fields)
        del missing_attrs.st_file_attributes
        self.assertEqual(audit.opened_state_refusal(by_path,missing_attrs,windows=True,name="pixh.exe"),
                         "candidate-file-opened-attributes-unavailable")
        path_reparse=SimpleNamespace(**dict(vars(by_path),st_file_attributes=0x420))
        fd_reparse=SimpleNamespace(**dict(fields,st_file_attributes=0x420))
        self.assertEqual(audit.opened_state_refusal(path_reparse,fd_reparse,windows=True,name="pixh.exe"),
                         "candidate-file-opened-attributes-mismatch")
        path_no_birth=SimpleNamespace(**vars(by_path))
        fd_no_birth=SimpleNamespace(**fields)
        del path_no_birth.st_birthtime_ns
        del fd_no_birth.st_birthtime_ns
        self.assertEqual(audit.opened_state_refusal(path_no_birth,fd_no_birth,
                         windows=True,name="pixh.exe"),"candidate-file-opened-birthtime-unavailable")
        # This is only a cross-view compatibility rule. Same-view mode changes
        # remain distinguishable and are not normalized out of state().
        self.assertNotEqual(audit.state(by_path),audit.state(partial_execute))

    def test_real_file_read_after_metadata_change(self):
        # Exercises the native filesystem and native CPython stat semantics.
        # On Windows 3.12, path ctime may be creation while FD ctime is change.
        # Sleep briefly so writing after creation can produce distinct times.
        path=self.root/"fresh-copy.txt"
        path.write_bytes(b"before")
        time.sleep(0.03)
        expected=b"exact original bytes after write\r\n"
        path.write_bytes(expected)
        row,_,captured=audit.read_file(path,self.root,path.lstat(),capture=True)
        self.assertEqual(captured,expected)
        self.assertEqual(row["sha256"],audit.sha(expected))
        self.assertEqual(row["bytes"],len(expected))

    def test_same_descriptor_mutation_is_refused(self):
        path=self.root/"changed.txt"
        path.write_bytes(b"exact")
        old=os.fstat
        calls=0
        def changed(fd):
            nonlocal calls
            value=old(fd)
            calls+=1
            if calls==2:
                attrs={k:getattr(value,k) for k in (
                    "st_dev","st_ino","st_mode","st_nlink","st_size","st_mtime_ns","st_ctime_ns")}
                attrs["st_ctime_ns"]+=1
                if hasattr(value,"st_birthtime_ns"):
                    attrs["st_birthtime_ns"]=value.st_birthtime_ns
                return SimpleNamespace(**attrs)
            return value
        with patch.object(audit.os,"fstat",side_effect=changed):
            with self.assertRaisesRegex(audit.AuditError,"candidate-file-changed"):
                audit.read_file(path,self.root,path.lstat())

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
