import json
import unittest
import windows_combined_acceptance as c, windows_combined_uia_probe as u, private_product_build as b, private_candidate, private_system_install, private_normal_launch
from pathlib import Path
from reset_candidate_policy import REPO,REPO_ID,OWNER,OWNER_ID
class Tests(unittest.TestCase):
 def fixture(self):
  src,tree="a"*40,"b"*40
  env={"GITHUB_ACTIONS":"true","CI":"true","RUNNER_ENVIRONMENT":"github-hosted","GITHUB_REPOSITORY":REPO,"GITHUB_REPOSITORY_ID":str(REPO_ID),"GITHUB_ACTOR":OWNER,"GITHUB_ACTOR_ID":str(OWNER_ID),"GITHUB_TRIGGERING_ACTOR":OWNER,"GITHUB_EVENT_NAME":"push","GITHUB_REF":c.REF,"GITHUB_WORKFLOW":c.WORKFLOW,"GITHUB_WORKFLOW_REF":REPO+"/"+c.WORKFLOW_PATH+"@"+c.REF,"GITHUB_JOB":"build","GITHUB_RUN_ATTEMPT":"1","RUNNER_OS":"Windows","RUNNER_ARCH":"X64","PIXH_TARGET_PLATFORM":c.TARGET,c.ENV:c.INTENT,"GITHUB_SHA":src,"PIXH_EXPECTED_TREE":tree,"PIXH_EXPECTED_SOURCE":src,"GITHUB_WORKFLOW_SHA":src,"GITHUB_RUN_ID":"123"}
  event={"ref":c.REF,"after":src,"deleted":False,"forced":False,"created":True,"repository":{"id":REPO_ID,"full_name":REPO},"sender":{"id":OWNER_ID,"login":OWNER},"head_commit":{"id":src}}
  checkout={"commit":src,"tree":tree,"trackedClean":True}
  root=Path(__file__).resolve().parent.parent
  identity=json.loads((root/"release/identity.json").read_bytes())
  overlay=(root/"apps/desktop/src-tauri/tauri.workspace-windows-overlay.json").read_bytes()
  return env,event,checkout,identity,overlay,overlay
 def test_admission(self):
  f=self.fixture();ctx=c.admit(*f);self.assertEqual(b.policy_for_context(ctx).features,"native-workspace-windows,tauri/custom-protocol")
  self.assertFalse(b.reset_context(ctx));self.assertFalse(b.execution_context(ctx));self.assertTrue(c.is_context(ctx))
  built=b.build_record(ctx,ctx["overlaySha256"],"d"*64,(20,"e"*64));self.assertEqual(built["schema"],c.BUILD_SCHEMA);self.assertFalse(built["publicationAuthorized"])
  self.assertTrue(c.is_context(built));self.assertFalse(b.reset_context(built))
  for key in f[0]:
   env=dict(f[0]);del env[key]
   with self.assertRaises(ValueError,msg=key):c.admit(env,*f[1:])
  for key in c.OLD_ENV:
   with self.assertRaises(ValueError,msg=key):c.admit(dict(f[0],**{key:"x"}),*f[1:])
  for change in ({"forced":True},{"deleted":True},{"inputs":{}},{"ref":"refs/heads/main"}):
   with self.assertRaises(ValueError):c.admit(f[0],dict(f[1],**change),*f[2:])
  with self.assertRaises(ValueError):c.admit(*f[:5],f[5]+b"x")
  with self.assertRaises(ValueError):b.build_record(ctx,ctx["overlaySha256"],"e"*64,(20,"e"*64))
 def test_parser(self):
  self.assertEqual(u.parse_observation(json.dumps(u.EXPECTED).encode(),0),u.EXPECTED)
  for key in u.EXPECTED:
   v=dict(u.EXPECTED);del v[key];self.assertEqual(u.parse_observation(json.dumps(v).encode(),0),u.blocked())
  for k in ("settingsInvoked","securityFilterInvoked","unexpectedNavigationAbsent"):
   for v in (0,1,"true",False,None):self.assertEqual(u.parse_observation(json.dumps(dict(u.EXPECTED,**{k:v})).encode(),0),u.blocked())
  self.assertEqual(u.parse_observation(b'{"status":"blocked","status":"blocked","reason":"process","phase":"settings"}',0),u.blocked())
  self.assertEqual(u.parse_observation(json.dumps(u.EXPECTED).encode(),1),u.blocked())
 def test_window_settle_diagnostics(self):
  for reason in ("main-window-missing","main-window-disabled","main-window-ambiguous",
                 "additional-owned-window","main-window-unstable","main-window-changed"):
   receipt={"status":"blocked","reason":reason,"phase":"startup"}
   self.assertEqual(u.parse_observation(json.dumps(receipt).encode(),0),receipt)
   self.assertEqual(u.parse_observation(json.dumps(dict(receipt,detail="raw")).encode(),0),u.blocked())
  receipt={"status":"blocked","reason":"some-other-window-title","phase":"startup"}
  self.assertEqual(u.parse_observation(json.dumps(receipt).encode(),0),u.blocked())
 def test_extra_owned_window_diagnostics_redacted_only(self):
  item={"class":"native-dialog","owner":"main","enabled":True,"foreground":False,"toolWindow":False,
        "noActivate":False,"appWindow":False,"popup":True,"sameProcess":True}
  observed={"status":"blocked","reason":"additional-owned-window","phase":"startup",
            "extraWindows":{"status":"observed","items":[item]}}
  enc=lambda v:json.dumps(v).encode()
  self.assertEqual(u.parse_observation(enc(observed),0),observed)
  for status in ("unavailable","over-bound"):
   value=dict(observed,extraWindows={"status":status})
   self.assertEqual(u.parse_observation(enc(value),0),value)
  for changed in (dict(item,title="raw"),dict(item,owner="123"),dict(item,**{"class":"raw"}),
                  dict(item,sameProcess=False),dict(item,toolWindow=1)):
   value=dict(observed,extraWindows={"status":"observed","items":[changed]})
   self.assertEqual(u.parse_observation(enc(value),0),u.blocked())
  for extra in ({"status":"observed","items":[]},{"status":"observed","items":[item]*5},
                {"status":"unavailable","title":"raw"},{"status":"other"}):
   self.assertEqual(u.parse_observation(enc(dict(observed,extraWindows=extra)),0),u.blocked())
  self.assertEqual(u.parse_observation(enc(dict(observed,reason="main-window-disabled")),0),u.blocked())
  self.assertEqual(u.parse_observation(enc(dict(u.EXPECTED,extraWindows=observed["extraWindows"])),0),u.blocked())
 def test_final(self):
  ctx=c.admit(*self.fixture());build=b.build_record(ctx,ctx["overlaySha256"],"d"*64,(20,"e"*64))
  asset={"schemaVersion":1,"version":ctx["version"],"tag":"v"+ctx["version"],"sourceCommit":ctx["sourceCommit"],"target":ctx["target"],"asset":f"Pixh-{ctx['version']}-windows-x64.exe","bytes":123,"sha256":"f"*64};flags={k:True for k in ("normalBinaryExecution","normalWindowObserved","normalExitVerified","profileReopenVerified","profileRemoved","productStartupNoMigration","productStartupNoProviderMetadata")}
  from reset_candidate_policy import canonical,sha
  observed={"schema":"pixh-windows-combined-uia-navigation-v1",**u.EXPECTED,**{k:ctx[k] for k in ("sourceCommit","sourceTree","target","runId","runAttempt","features","overlaySha256","entrypoint")},
   "nativeSha256":build["nativeSha256"],"assetSha256":asset["sha256"],"buildReceiptSha256":sha(canonical(build)),
   "nativeCatalogUnchanged":True,"ownedAreaAbsent":True,**{k:False for k in ("nativeConsentObserved","providerConfigured","providerRequestsMeasured","controlledExecutionVerified","projectGrantVerified","waveExecutionVerified","publicationAuthorized")}}
  cand={"nativeProductBuild":build,"candidate":asset,"sourceTree":ctx["sourceTree"],"nativeSha256":build["nativeSha256"],"noticeResources":{"inventorySha256":"c"*64},"runId":ctx["runId"],"runAttempt":ctx["runAttempt"],"status":"verified-unsigned-candidate-byte-inspection","actualSystemInstallation":False,"signatureStatus":"not-verified","publication":"disabled",**flags}
  launch={"nativeProductBuild":build,"nativeSha256":build["nativeSha256"],"windowsCombinedUiaNavigation":observed,"nativeBytes":build["nativeBytes"],**flags}
  installed={"normalLaunch":launch,"noticeInventorySha256":"c"*64,"status":"disposable-runner-system-install-and-remove-verified","systemInstallationPerformed":True,"sourceCommit":ctx["sourceCommit"],"target":ctx["target"],"assetSha256":asset["sha256"],"signatureStatus":"not-verified","publication":"disabled","licenseComplianceVerified":False,"gatekeeperOrSmartScreenVerified":False,"scope":"native-package-install","uninstallScope":"native-package-removed-installer-may-retain-preference"}
  self.assertEqual(u.verify_final(ctx,build,cand,installed,asset,"c"*64),observed)
  for k in ("nativeCatalogUnchanged","ownedAreaAbsent","publicationAuthorized","projectGrantVerified","sourceCommit","buildReceiptSha256","assetSha256"):
   original=observed[k];observed[k]=None
   with self.assertRaises(ValueError,msg=k):u.verify_final(ctx,build,cand,installed,asset,"c"*64)
   observed[k]=original
 def test_workflow_and_script(self):
  root=Path(__file__).resolve().parent.parent
  text=(root/c.WORKFLOW_PATH).read_text()
  self.assertIn("branches: [private-workspace/windows-installed-uia-v1]",text)
  self.assertIn("contents: read",text)
  self.assertIn("cancel-in-progress: false",text)
  self.assertIn("persist-credentials: false",text)
  self.assertIn("--normal-launch --system-install --windows-combined-acceptance",text)
  self.assertIn("PIXH_ALLOW_DISPOSABLE_SYSTEM_INSTALL: '1'",text)
  for token in ("workflow_dispatch","contents: write","upload-artifact","gh release","secrets.","pull_request_target","--team-execution-acceptance","--model-runtime-product"):
   self.assertNotIn(token,text)
  script=(root/"release/windows_combined_uia_probe.ps1").read_text()
  self.assertTrue(script.isascii())
  self.assertEqual(script.count("$pattern.Invoke()"),1)
  self.assertEqual(script.count("NavigateOnce $root $h $names."),2)
  # The startup loop remains observation-only and cannot accept a second
  # visible same-process window, a disabled main window, or a changed HWND.
  self.assertIn("if($owned.Count -ne 1){",script)
  self.assertIn("return @{status='additional-owned-window'}",script)
  self.assertIn("$script:extraEvidence=ExtraWindowEvidence $owned $main[0]",script)
  self.assertIn("if($extra.Count -gt 4){return @{status='over-bound'}}",script)
  self.assertIn("if($afterPid -ne $pidValue",script)
  self.assertIn("sameProcess=$true",script)
  self.assertNotIn("SetWindowLong",script)
  self.assertNotIn("ShowWindow",script)
  self.assertNotIn("title=$",script)
  self.assertIn("if(-not [PixhReadOnly]::IsWindowEnabled($main[0]))",script)
  self.assertIn("$deadline=[DateTime]::UtcNow.AddSeconds(12)",script)
  self.assertIn("$scan.handle -eq $first",script)
  self.assertIn("$first=[IntPtr]::Zero;$lastReason=$scan.status",script)
  self.assertIn("Require ($h -ne [IntPtr]::Zero) $lastReason",script)
  self.assertIn("Require ($scan.handle -eq $h) 'main-window-changed'",script)
  self.assertIn("Compare($actual,$root)",script)
  startup=script.split("# Cold startup can briefly expose",1)[1].split("$root=[System.Windows.Automation.AutomationElement]::FromHandle($h)",1)[0]
  self.assertNotIn(".Invoke(",startup)
  self.assertNotIn("NavigateOnce",startup)
  for token in ("SendKeys","SetForegroundWindow","SetValue","Invoke-WebRequest","SetFocus"):
   self.assertNotIn(token,script)
if __name__=="__main__":
 unittest.main()
