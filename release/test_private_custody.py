import copy
import hashlib
import json
import os
from pathlib import Path
import stat
import tempfile
import unittest
from unittest.mock import patch

import private_custody as custody
from staging_install_preflight import bind_installed_candidate
from staging_preflight import NORMAL

IDENTITY = json.loads((Path(__file__).parent / "identity.json").read_text())
SOURCE, TREE, NOTICE = "a"*40, "b"*40, "e"*64
TARGET, RUN, ATTEMPT, JOB = "linux-x64", "123", "2", "456"
SLOT = f"pixh-custody-{TARGET}-{JOB}"


class CustodyUnsupportedTests(unittest.TestCase):
    def test_unsupported_acl_platform_fails_before_any_access(self):
        with patch("private_custody.supported", return_value=False):
            with self.assertRaisesRegex(ValueError, "custody-private-acl-unavailable"):
                custody.retain_installed_candidate(None, None, None, None, None, parent=None)


@unittest.skipUnless(custody.supported(), "validated POSIX directory primitives required")
class CustodyTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve(strict=True)
        self.root.chmod(0o700)
        self.parent = self.root / "parent"
        self.parent.mkdir(mode=0o700)
        version = IDENTITY["version"]
        asset = f"Pixh-{version}-{TARGET}.deb"
        self.path = self.root / asset
        self.path.write_bytes(b"synthetic accepted post-install candidate")
        self.original = self.path.read_bytes()
        digest = hashlib.sha256(self.original).hexdigest()
        normal = {**dict.fromkeys(NORMAL, True),
                  "scope":"private-extracted-normal-executable",
                  "systemInstallationPerformed":False}
        self.candidate = {"status":"verified-unsigned-candidate-byte-inspection",
            "sourceTree":TREE, "runId":RUN, "runAttempt":ATTEMPT, "nativeSha256":"d"*64,
            "candidate":{"schemaVersion":1,"version":version,"tag":"v"+version,
                         "sourceCommit":SOURCE,"target":TARGET,"asset":asset,
                         "bytes":len(self.original),"sha256":digest}, **normal,
            "functionalSmokeScope":"separate-feature-workflow-gate","signatureStatus":"not-verified",
            "actualSystemInstallation":False,"publication":"disabled",
            "noticeResources":{"scope":"actual-package-notice-resource-subset-not-linked-runtime-graph",
                "inventorySha256":NOTICE,"projectLicenseVerified":True,"licenseComplianceVerified":False}}
        self.installed = {"status":"disposable-runner-system-install-and-remove-verified",
            "scope":"native-package-install","sourceCommit":SOURCE,"target":TARGET,
            "assetSha256":digest,"noticeInventorySha256":NOTICE,
            "normalLaunch":dict(normal,scope="system-installed-normal-executable"),
            "systemInstallationPerformed":True,"signatureStatus":"not-verified",
            "uninstallScope":"owned-package-or-app-removed","licenseComplianceVerified":False,
            "gatekeeperOrSmartScreenVerified":False,"publication":"disabled"}
        context = {"sourceCommit":SOURCE,"sourceTree":TREE,"runId":RUN,"runAttempt":ATTEMPT,
                   "jobId":JOB,"target":TARGET}
        self.trusted = dict(job_context=context,source=SOURCE,tree=TREE,run_id=RUN,
                            attempt=ATTEMPT,job_id=JOB,target=TARGET,notice_inventory=NOTICE)
        self.binding = bind_installed_candidate(IDENTITY,self.candidate,self.installed,
                                               self.path,**self.trusted)

    def retain(self):
        return custody.retain_installed_candidate(IDENTITY,self.binding,self.candidate,
            self.installed,self.path,parent=self.parent,**self.trusted)

    def test_exact_private_copy_and_receipts_no_authority(self):
        result = self.retain()
        slot = self.parent / SLOT
        self.assertEqual(result["path"],str(slot))
        self.assertFalse(result["stagingAuthorized"])
        self.assertFalse(result["licenseComplianceVerified"])
        self.assertEqual(result["publication"],"disabled")
        self.assertEqual(stat.S_IMODE(slot.stat().st_mode),0o700)
        self.assertEqual(len(list(slot.iterdir())),4)
        for row in result["files"]:
            p = slot / row["name"]
            self.assertEqual(stat.S_IMODE(p.stat().st_mode),0o600)
            self.assertEqual(p.stat().st_nlink,1)
            self.assertEqual((p.stat().st_size, hashlib.sha256(p.read_bytes()).hexdigest()),
                             (row["bytes"],row["sha256"]))
        self.assertEqual((slot / self.path.name).read_bytes(),self.original)
        self.assertEqual(json.loads((slot/"installed-binding.json").read_text()),self.binding)
        self.assertEqual(self.path.read_bytes(),self.original)

    def test_duplicate_slot_never_overwrites(self):
        first = self.retain()
        before = {p.name:p.read_bytes() for p in (self.parent/SLOT).iterdir()}
        with self.assertRaises(FileExistsError):
            self.retain()
        self.assertEqual(first["path"],str(self.parent/SLOT))
        self.assertEqual(before,{p.name:p.read_bytes() for p in (self.parent/SLOT).iterdir()})

    def test_stale_slot_symlink_and_non_private_parent_refused(self):
        target = self.root/"unowned"
        target.mkdir()
        sentinel = target/"keep"
        sentinel.write_bytes(b"unowned")
        (self.parent/SLOT).symlink_to(target,target_is_directory=True)
        with self.assertRaises(FileExistsError):
            self.retain()
        self.assertEqual(sentinel.read_bytes(),b"unowned")
        self.assertTrue((self.parent/SLOT).is_symlink())
        (self.parent/SLOT).unlink()
        self.parent.chmod(0o755)
        with self.assertRaisesRegex(ValueError,"custody-parent-not-owner-only"):
            self.retain()
        self.assertFalse((self.parent/SLOT).exists())

    def test_linked_parent_and_source_refused(self):
        alias = self.root/"alias"
        alias.symlink_to(self.parent,target_is_directory=True)
        parent = self.parent
        self.parent = alias
        with self.assertRaisesRegex(ValueError,"custody-parent-not-canonical"):
            self.retain()
        self.parent = parent
        link = self.root/"hardlink"
        os.link(self.path,link)
        with self.assertRaises(ValueError):
            self.retain()
        self.assertFalse((self.parent/SLOT).exists())
        self.assertEqual(link.read_bytes(),self.original)

    def test_source_mutation_after_copy_rejected_and_owned_slot_cleaned(self):
        real_copy = custody.copy_asset
        def mutate(*args,**kwargs):
            real_copy(*args,**kwargs)
            self.path.write_bytes(b"source changed after copy")
        with patch("private_custody.copy_asset",side_effect=mutate):
            with self.assertRaises(ValueError):
                self.retain()
        self.assertFalse((self.parent/SLOT).exists())
        self.assertEqual(self.path.read_bytes(),b"source changed after copy")

    def test_destination_mutation_rejected_and_owned_slot_cleaned(self):
        real_write = custody.write_receipt
        def mutate(dirfd,name,created,raw):
            real_write(dirfd,name,created,raw)
            fd = os.open(self.path.name,os.O_WRONLY|os.O_TRUNC,dir_fd=dirfd)
            with os.fdopen(fd,"wb") as file:
                file.write(b"destination mutated")
        with patch("private_custody.write_receipt",side_effect=mutate):
            with self.assertRaises(ValueError):
                self.retain()
        self.assertFalse((self.parent/SLOT).exists())
        self.assertEqual(self.path.read_bytes(),self.original)

    def test_copy_io_failure_cleanup_and_unowned_preservation(self):
        real_write = custody.write_receipt
        def fail_after_own_write(*args):
            real_write(*args)
            raise OSError("synthetic write failure")
        with patch("private_custody.write_receipt",side_effect=fail_after_own_write):
            with self.assertRaises(OSError):
                self.retain()
        self.assertFalse((self.parent/SLOT).exists())
        def unexpected(dirfd,name,created,raw):
            real_write(dirfd,name,created,raw)
            fd = os.open("unowned",os.O_WRONLY|os.O_CREAT|os.O_EXCL,0o600,dir_fd=dirfd)
            with os.fdopen(fd,"wb") as file:
                file.write(b"must preserve")
            raise OSError("synthetic write failure")
        with patch("private_custody.write_receipt",side_effect=unexpected):
            with self.assertRaisesRegex(ValueError,"custody-cleanup-incomplete"):
                self.retain()
        slot = self.parent/SLOT
        self.assertEqual([p.name for p in slot.iterdir()],["unowned"])
        self.assertEqual((slot/"unowned").read_bytes(),b"must preserve")

    def test_modified_binding_or_receipts_rejected_before_directory(self):
        self.binding["stagingAuthorized"] = True
        with self.assertRaises(ValueError):
            self.retain()
        self.assertFalse((self.parent/SLOT).exists())
        self.binding["stagingAuthorized"] = False
        self.installed["licenseComplianceVerified"] = True
        with self.assertRaises(ValueError):
            self.retain()
        self.assertFalse((self.parent/SLOT).exists())


if __name__ == "__main__":
    unittest.main()
