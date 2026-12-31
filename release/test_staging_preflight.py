import copy
import hashlib
import json
from pathlib import Path
import tempfile
import unittest

from staging_preflight import bind_candidate,bind_matrix

IDENTITY=json.loads((Path(__file__).parent/"identity.json").read_text())
SOURCE="a"*40
TREE="b"*40
RUN="123"
ATTEMPT="2"

class StageTests(unittest.TestCase):
    def setUp(self):
        self.tmp=tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root=Path(self.tmp.name)
    def fixture(self,target):
        version=IDENTITY["version"]
        asset=f"Pixh-{version}-{target}.{IDENTITY['artifactExtensions'][target]}"
        path=self.root/asset
        path.write_bytes(("synthetic "+target).encode())
        receipt={
            "status":"verified-unsigned-candidate-byte-inspection","sourceTree":TREE,
            "runId":RUN,"runAttempt":ATTEMPT,"nativeSha256":"d"*64,
            "candidate":{"schemaVersion":1,"version":version,"tag":"v"+version,
                         "sourceCommit":SOURCE,"target":target,"asset":asset,
                         "bytes":path.stat().st_size,"sha256":hashlib.sha256(path.read_bytes()).hexdigest()},
            "normalBinaryExecution":True,"normalWindowObserved":True,"normalExitVerified":True,
            "profileReopenVerified":True,"profileRemoved":True,"scope":"private-extracted-normal-executable",
            "functionalSmokeScope":"separate-feature-workflow-gate","signatureStatus":"not-verified",
            "actualSystemInstallation":False,"systemInstallationPerformed":False,"publication":"disabled",
            "noticeResources":{"scope":"actual-package-notice-resource-subset-not-linked-runtime-graph",
                               "inventorySha256":"e"*64,"projectLicenseVerified":True,"licenseComplianceVerified":False},
        }
        return receipt,path
    def binding(self,target,receipt=None,path=None,**changes):
        if receipt is None:
            receipt,path=self.fixture(target)
        args=dict(source=SOURCE,tree=TREE,run_id=RUN,attempt=ATTEMPT,notice_inventory="e"*64,target=target)
        args.update(changes)
        return bind_candidate(IDENTITY,receipt,path,**args)
    def test_positive_does_not_authorize(self):
        receipt,path=self.fixture("linux-x64")
        result=self.binding("linux-x64",receipt,path)
        self.assertEqual(result["sha256"],receipt["candidate"]["sha256"])
        self.assertFalse(result["stagingAuthorized"])
        self.assertIn("actual-system-installation-evidence-required",result["blockers"])
    def test_same_name_changed_bytes(self):
        receipt,path=self.fixture("linux-x64")
        path.write_bytes(b"changed")
        with self.assertRaises(ValueError): self.binding("linux-x64",receipt,path)
    def test_wrong_source_attempt_target(self):
        receipt,path=self.fixture("linux-x64")
        for changes in ({"source":"c"*40},{"attempt":"1"},{"tree":"c"*40},{"run_id":"124"},{"notice_inventory":"f"*64},{"target":"windows-x64"}):
            # target passed as positional to fixture, so override the expected
            # field directly at the actual API call.
            args=dict(source=SOURCE,tree=TREE,run_id=RUN,attempt=ATTEMPT,notice_inventory="e"*64,target="linux-x64")
            args.update(changes)
            with self.assertRaises(ValueError): bind_candidate(IDENTITY,receipt,path,**args)
    def test_missing_normal_evidence_or_false_labels(self):
        receipt,path=self.fixture("linux-x64")
        for key,value in (("normalWindowObserved",False),("normalExitVerified","true"),("signatureStatus","signed"),
                          ("actualSystemInstallation",True),("publication","enabled")):
            changed=dict(receipt,**{key:value})
            with self.assertRaises(ValueError): self.binding("linux-x64",changed,path)
    def test_notice_scope(self):
        receipt,path=self.fixture("linux-x64")
        receipt["noticeResources"]["licenseComplianceVerified"]=True
        with self.assertRaises(ValueError): self.binding("linux-x64",receipt,path)
    def test_matrix_no_authority(self):
        bindings=[self.binding(t) for t in IDENTITY["targets"]]
        self.assertFalse(bind_matrix(IDENTITY,bindings)["stagingAuthorized"])
        with self.assertRaises(ValueError): bind_matrix(IDENTITY,bindings[:-1])
        with self.assertRaises(ValueError): bind_matrix(IDENTITY,bindings[:-1]+bindings[:1])
        for key,value in (("runAttempt","7"),("noticeInventorySha256","f"*64),("sourceTree","c"*40)):
            copy_bindings=copy.deepcopy(bindings)
            copy_bindings[-1][key]=value
            with self.assertRaises(ValueError): bind_matrix(IDENTITY,copy_bindings)
if __name__=="__main__":
    unittest.main()
