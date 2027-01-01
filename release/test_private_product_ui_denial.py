"""Offline checks only: no actual UI, firewall, hosted identity or provider."""
from contextlib import closing
import hashlib
import json
import re
from pathlib import Path
import sqlite3
import struct
import tempfile
import unittest

import private_product_ui_denial as gate


class ProductUiDenialTests(unittest.TestCase):
    def setUp(self):
        self.tmp=tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root=Path(self.tmp.name).resolve()
        self.profile=self.root/"profile-v1"
        self.profile.mkdir()

    def catalog(self,name,version,payloads,body=None):
        previous=bytes(32)
        with closing(sqlite3.connect(self.profile/name)) as conn:
            conn.execute(f"PRAGMA application_id={gate.APP_ID}")
            conn.execute(f"PRAGMA user_version={version}")
            conn.execute("CREATE TABLE catalog_meta(singleton INTEGER,revision INTEGER,entries INTEGER,head BLOB)")
            conn.execute("CREATE TABLE request_journal(seq INTEGER,request_id TEXT,prior_revision INTEGER,committed_revision INTEGER,changed INTEGER,payload BLOB,digest BLOB)")
            for i,payload in enumerate(payloads,1):
                previous=hashlib.sha256(b"PIXH-catalog-v2\0"+previous+
                    struct.pack("<QQQQQ",i,i,i-1,i,len(payload))+b"\x01"+payload).digest()
                conn.execute("INSERT INTO request_journal VALUES (?,?,?,?,?,?,?)",
                             (i,str(i),i-1,i,1,payload,previous))
            conn.execute("INSERT INTO catalog_meta VALUES (1,?,?,?)",(len(payloads),len(payloads),previous))
            if version==3:
                conn.execute("CREATE TABLE transcript_body(request_id TEXT,body BLOB)")
                if body is not None:
                    conn.execute("INSERT INTO transcript_body VALUES ('3',?)",(body,))
            conn.commit()

    def providers(self):
        model=gate.MODEL.encode()
        endpoint=gate.ENDPOINT.encode()
        digest=hashlib.sha256(b"PIXH-provider-metadata-v1\0"+
            struct.pack("<QQQQ",3,0,1,1)+struct.pack("<QQQQQ",1,3,1,1,len(model))+
            model+b"\x01"+struct.pack("<Q",len(endpoint))+endpoint).digest()
        with closing(sqlite3.connect(self.profile/gate.PROVIDERS)) as conn:
            conn.execute(f"PRAGMA application_id={gate.PROVIDER_ID}")
            conn.execute("PRAGMA user_version=1")
            conn.execute("CREATE TABLE provider_meta(singleton INTEGER,revision INTEGER,legacy_floor INTEGER,high_water INTEGER,digest BLOB)")
            conn.execute("CREATE TABLE provider_profiles(id INTEGER,revision INTEGER,state INTEGER,mode INTEGER,destination TEXT,model TEXT)")
            conn.execute("INSERT INTO provider_meta VALUES(1,3,0,1,?)",(digest,))
            conn.execute("INSERT INTO provider_profiles VALUES(1,3,1,1,?,?)",(gate.ENDPOINT,gate.MODEL))
            conn.commit()

    def fixture(self,body=True):
        original=[b"\x01"+struct.pack("<QQQ",1,1,6)+b"Fixture",b"\x02"+struct.pack("<Q",1)]
        text=gate.PROMPT.encode()
        header=struct.pack("<QQQ",1,1,0)
        payload=(b"\x05"+header+struct.pack("<Q",len(text))+hashlib.sha256(text).digest()
                 if body else b"\x04"+header+text)
        self.catalog(gate.BACKUP,2,original)
        self.catalog(gate.DB,3,original+[payload],text if body else None)
        self.providers()

    def modify(self,name,sql,params=()):
        with closing(sqlite3.connect(self.profile/name)) as conn:
            conn.execute(sql,params)
            conn.commit()

    def test_readback_exact_denied_body(self):
        self.fixture()
        self.assertEqual(gate.verify_durable_state(self.root),{
            "migrationBackupVerified":True,"catalogRevision":3,"providerCatalogRevision":3,
            "providerProfileRevision":3,"deniedUserMessagePersisted":True,
            "modelAdmissionAbsent":True,"assistantReplyAbsent":True})

    def test_readback_exact_denied_inline(self):
        self.fixture(body=False)
        self.assertTrue(gate.verify_durable_state(self.root)["modelAdmissionAbsent"])

    def test_model_admission_or_mutated_digest_refused(self):
        self.fixture()
        self.modify(gate.DB,"UPDATE request_journal SET payload=? WHERE seq=3",(b"\x06",))
        with self.assertRaisesRegex(ValueError,"product-ui-journal-digest"):
            gate.verify_durable_state(self.root)

    def test_missing_or_extra_response_body_refused(self):
        self.fixture()
        self.modify(gate.DB,"INSERT INTO transcript_body VALUES ('4',?)",(b"fake assistant",))
        with self.assertRaisesRegex(ValueError,"product-ui-denied-user-only"):
            gate.verify_durable_state(self.root)

    def test_wrong_provider_generation_refused(self):
        self.fixture()
        self.modify(gate.PROVIDERS,"UPDATE provider_profiles SET revision=4")
        with self.assertRaisesRegex(ValueError,"product-ui-provider-metadata"):
            gate.verify_durable_state(self.root)

    def test_untrusted_host_refused_before_ops(self):
        with self.assertRaisesRegex(ValueError,"product-ui-hosted-intent"):
            gate.guard_environment({})


class ScratchReceiptTests(unittest.TestCase):
    def setUp(self):
        self.tmp=tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.log=Path(self.tmp.name).resolve()/gate.CANDIDATE_LOG
        self.build={"schemaVersion":1,"sourceCommit":"a"*40,"sourceTree":"b"*40,
                    "runId":"123","runAttempt":"1","target":gate.TARGET,
                    "nativeSha256":"c"*64,"nativeBytes":500,
                    "features":"native-model-runtime,tauri/custom-protocol",
                    "overlaySha256":"d"*64,"baselineNativeSha256":"e"*64}
        self.record={"schemaVersion":1,"version":"1.0.1","tag":"v1.0.1",
                     "sourceCommit":self.build["sourceCommit"],"target":gate.TARGET,
                     "asset":"Pixh-1.0.1-windows-x64.exe","bytes":100,"sha256":"1"*64}
        flags={key:True for key in gate.NORMAL_FLAGS}
        self.candidate={"status":"verified-unsigned-candidate-byte-inspection",
                        "candidate":self.record,"nativeProductBuild":self.build,
                        "nativeSha256":self.build["nativeSha256"],
                        "sourceTree":self.build["sourceTree"],"runId":"123","runAttempt":"1",
                        "scope":"private-extracted-normal-executable",
                        "productStartupNoMigration":True,"productStartupNoProviderMetadata":True,
                        "signatureStatus":"not-verified","publication":"disabled",
                        "functionalSmokeScope":"separate-feature-workflow-gate",
                        "actualSystemInstallation":False,"systemInstallationPerformed":False,
                        "noticeResources":{"inventorySha256":"2"*64,"projectLicenseVerified":True,
                                           "licenseComplianceVerified":False},**flags}
        self.installed={"status":"disposable-runner-system-install-and-remove-verified",
                        "scope":"native-package-install","sourceCommit":self.build["sourceCommit"],
                        "target":gate.TARGET,"assetSha256":"1"*64,"noticeInventorySha256":"2"*64,
                        "normalLaunch":{"scope":"system-installed-normal-executable",
                                        "systemInstallationPerformed":False,
                                        "nativeBytes":self.build["nativeBytes"],
                                        "nativeSha256":self.build["nativeSha256"],
                                        "nativeProductBuild":self.build,
                                        "productStartupNoMigration":True,
                                        "productStartupNoProviderMetadata":True,**flags},
                        "systemInstallationPerformed":True,"signatureStatus":"not-verified",
                        "uninstallScope":"native-package-removed-installer-may-retain-preference",
                        "licenseComplianceVerified":False,"gatekeeperOrSmartScreenVerified":False,
                        "publication":"disabled"}
        self.unavailable={"status":"same-job-private-install-pair-unavailable",
                          "reason":"authoritative-job-lookup-unavailable",
                          "sourceCommit":self.build["sourceCommit"],"sourceTree":self.build["sourceTree"],
                          "runId":"123","runAttempt":"1","target":gate.TARGET,
                          "stagingAuthorized":False,"publication":"disabled"}

    def write(self,rows=None):
        self.log.write_text("synthetic tool output\n"+"\n".join(json.dumps(x) for x in
                                (rows if rows is not None else
                                 [self.candidate,self.installed,self.unavailable]))+"\n",encoding="utf-8")

    def test_exact_local_install_receipt_binding_not_authority(self):
        self.write()
        result=gate.candidate_pair(self.log,self.build)
        self.assertTrue(result["sameInvocationInstallReceiptsBound"])
        self.assertFalse(result["authoritativeJobPairAvailable"])
        self.assertTrue(result["installedProductStartupPolicyVerified"])
        self.assertEqual(result["candidateLogSha256"],hashlib.sha256(self.log.read_bytes()).hexdigest())
        self.assertEqual(result["candidateAssetSha256"],self.record["sha256"])

    def test_mismatched_or_missing_receipts_refused(self):
        for patch in ({"nativeSha256":"0"*64},{"runId":"124"},{"productStartupNoMigration":False}):
            self.write([dict(self.candidate,**patch),self.installed,self.unavailable])
            with self.subTest(patch=patch),self.assertRaises(ValueError):
                gate.candidate_pair(self.log,self.build)
        for patch in ({"assetSha256":"0"*64},{"systemInstallationPerformed":False}):
            self.write([self.candidate,dict(self.installed,**patch),self.unavailable])
            with self.subTest(patch=patch),self.assertRaises(ValueError):
                gate.candidate_pair(self.log,self.build)
        for flag in ("productStartupNoMigration","productStartupNoProviderMetadata"):
            for value in (False,None):
                normal=dict(self.installed["normalLaunch"])
                if value is None:
                    normal.pop(flag)
                else:
                    normal[flag]=value
                self.write([self.candidate,dict(self.installed,normalLaunch=normal),self.unavailable])
                with self.subTest(flag=flag,value=value),self.assertRaisesRegex(ValueError,"product-ui-install-binding"):
                    gate.candidate_pair(self.log,self.build)
        for key, wrong in (("nativeBytes", True), ("nativeBytes", 501),
                            ("nativeSha256", "0"*64),
                            ("nativeProductBuild", dict(self.build, sourceCommit="0"*40)),
                            ("nativeProductBuild", dict(self.build, sourceTree="0"*40)),
                            ("nativeProductBuild", dict(self.build, runId="124")),
                            ("nativeProductBuild", dict(self.build, runAttempt="2"))):
            for value in (wrong, None):
                normal=dict(self.installed["normalLaunch"])
                if value is None:
                    normal.pop(key)
                else:
                    normal[key]=value
                self.write([self.candidate,dict(self.installed,normalLaunch=normal),self.unavailable])
                with self.subTest(key=key,value=value),self.assertRaisesRegex(ValueError,"product-ui-install-binding"):
                    gate.candidate_pair(self.log,self.build)
        for rows in ([self.candidate,self.installed],
                     [self.candidate,self.installed,self.unavailable,self.candidate],
                     [self.candidate,self.installed,dict(self.unavailable,status="same-job-private-install-pair-bound-not-authenticated")]):
            self.write(rows)
            with self.assertRaises(ValueError):
                gate.candidate_pair(self.log,self.build)

    def test_refusal_diagnostic_exact_allowlist_never_copies_unknown_data(self):
        prefix=gate.REFUSAL_PREFIX
        ok=prefix+"MIGRATION_DIALOG:NATIVE_DIALOG_UNAVAILABLE:MAIN_ENABLED"
        self.assertEqual(gate.fixed_refusal([gate.STAGES[1],ok]),
                         "MIGRATION_DIALOG:NATIVE_DIALOG_UNAVAILABLE:MAIN_ENABLED")
        self.assertEqual(gate.fixed_refusal([prefix+"MIGRATION_CONTROL:CONTROL_UNAVAILABLE:NONE"]),
                         "MIGRATION_CONTROL:CONTROL_UNAVAILABLE:NONE")
        for lines in ([],[ok,ok],[prefix+"MIGRATION_DIALOG:RAW_SECRET:NONE"],
                      [prefix+"C:/private/path:UNCLASSIFIED:NONE"],
                      [prefix+"MIGRATION_DIALOG:NATIVE_DIALOG_UNAVAILABLE:1234"],
                      [prefix+"MIGRATION_STATUS:STATUS_UNAVAILABLE:MAIN_ENABLED"],
                      [prefix+"MIGRATION_CONTROL:NATIVE_DIALOG_UNAVAILABLE:MAIN_ENABLED"],
                      [prefix+"MIGRATION_DIALOG:NATIVE_DIALOG_UNAVAILABLE:MAIN_ENABLED:extra"],
                      [ok,"PIXH_PRODUCT_UI_REFUSAL_V1=raw-user-data"]):
            with self.subTest(lines=lines):
                self.assertEqual(gate.fixed_refusal(lines),"UNAVAILABLE")

    def test_powershell_refusal_allowlists_match_python_contract(self):
        raw=gate.DRIVER.read_text(encoding="utf-8")
        def values(name):
            line=next(l for l in raw.splitlines() if l.strip().startswith("$"+name+"=@("))
            return frozenset(re.findall(r"'([^']+)'",line))
        self.assertEqual(values("allowedPhases"),gate.REFUSAL_PHASES-{"UNKNOWN"})
        self.assertEqual(frozenset(x.removeprefix("product-ui-").replace("-","_").upper()
                                   for x in values("allowedReasons")),
                         gate.REFUSAL_REASONS-{"UNCLASSIFIED"})
        self.assertEqual(values("allowedProbes"),gate.REFUSAL_PROBES-{"NONE"})
        self.assertIn("Write-Output ('PIXH_PRODUCT_UI_REFUSAL_V1='+$phase+':'+$reason+':'+$probe)",raw)
        self.assertNotIn("Write-Output $_",raw)

    def test_scratch_only_exact_added_files(self):
        source=self.build["sourceCommit"]
        good=b"".join(b"A\0"+p.encode()+b"\0" for p in sorted(gate.ADDED_PATHS))
        def fake_git(*args):
            if args[1]=="rev-parse":return (source+"\n").encode()
            if args[1]=="rev-list":return (source+" "+gate.BASE+"\n").encode()
            if args[1]=="status":return b""
            if args[1]=="diff":return good
            raise AssertionError("unexpected git operation")
        gate.verify_scratch_source({"GITHUB_SHA":source},fake_git)
        for wrong in (good+b"M\0apps/desktop/app.mjs\0",good.replace(b"A\0",b"M\0",1)):
            def altered(*args):
                return wrong if args[1]=="diff" else fake_git(*args)
            with self.assertRaisesRegex(ValueError,"product-ui-source-scope"):
                gate.verify_scratch_source({"GITHUB_SHA":source},altered)

    def test_workflow_is_scratch_push_only_and_preserves_explicit_install(self):
        raw=(Path(gate.__file__).resolve().parent.parent/gate.WORKFLOW_PATH).read_text()
        self.assertIn("branches: ['ui-denial-audit/windows-*']",raw)
        self.assertIn("runs-on: windows-2025",raw)
        self.assertIn("contents: read",raw)
        self.assertIn("persist-credentials: false",raw)
        self.assertIn("--normal-launch --model-runtime-product --system-install",raw)
        for forbidden in ("workflow_dispatch","upload-artifact","contents: write","gh release","tags:"):
            self.assertNotIn(forbidden,raw)


if __name__=="__main__":
    unittest.main()
