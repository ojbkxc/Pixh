"""Candidate Windows product UI acceptance: real settings, NO provider dispatch.

Only on explicitly opted-in disposable hosted jobs, after exact same-job native
product build verification. No patched executable, test IPC or model response.
"""
from contextlib import closing
import argparse
import hashlib
import json
import os
import re
from pathlib import Path
import sqlite3
import stat
import struct
import subprocess
import tempfile
import uuid

from private_candidate import command, file_digest, require
from private_normal_launch import fresh_profile, cleanup_identity, remove_owned_profile
from repo_identity import REPOSITORY_ID, same_repository

TARGET = "windows-x64"
INTENT = "verify-product-ui-setup-denied-send"
DRIVER = Path(__file__).with_name("private_product_ui_denial_windows.ps1")
ENDPOINT = "https://example.test/v1/chat/completions"
MODEL = "fixture-model"
PROMPT = "Pixh denial fixture"
DB = "catalog-v2.sqlite3"
BACKUP = "catalog-v2.pre-runtime-backup.sqlite3"
PROVIDERS = "provider-profiles-v1.sqlite3"
APP_ID = 0x50495848
PROVIDER_ID = 0x50495850
BASE = "be5021347005d7cf0f7f8a01bcf8835e25607209"
WORKFLOW_PATH = ".github/workflows/ui-denial-windows-private.yml"
CANDIDATE_LOG = "pixh-windows-ui-denial-candidate.jsonl"
ADDED_PATHS = frozenset({
    WORKFLOW_PATH, "release/private_product_ui_denial.py",
    "release/private_product_ui_denial_windows.ps1", "release/test_private_product_ui_denial.py",
})
NORMAL_FLAGS = ("normalBinaryExecution","normalWindowObserved","normalExitVerified",
                "profileReopenVerified","profileRemoved")
STAGES = tuple("PIXH_PRODUCT_UI_STAGE_"+x for x in
              ("MAIN","SETTINGS","MIGRATION","PROFILE","CHAT","DENIED","CLOSED"))
SUCCESS = "PIXH_PRODUCT_UI_SETTINGS_DENIAL_OBSERVED_V1"


REFUSAL_PREFIX = "PIXH_PRODUCT_UI_REFUSAL_V1="
REFUSAL_PHASES = frozenset(("MAIN_WINDOW","OPEN_SETTINGS","MIGRATION_CONTROL","MIGRATION_DIALOG","MIGRATION_STATUS","PROFILE_ENDPOINT","PROFILE_MODEL","PROFILE_AUTH","PROFILE_CREATE","PROFILE_DIALOG","PROFILE_STATUS","OPEN_CHAT","CHAT_REFRESH","CHAT_STATUS","CHAT_INPUT","SEND_CONTROL","SEND_DIALOG","SEND_STATUS","SEND_TEXT","CLOSE","UNKNOWN"))
REFUSAL_REASONS = frozenset(("PROCESS_IDENTITY","MAIN_WINDOW","MAIN_MODAL","NO_FOCUS","AMBIGUOUS_CONTROL","CONTROL_UNAVAILABLE","STATUS_AMBIGUOUS","STATUS_UNAVAILABLE","CLICK_POINT","CURSOR","CLICK_POINT_CHANGED","EDIT_FOCUS","EDIT_READBACK","OPTION_SCOPE","OPTION_READBACK","DECISION_POLICY","DIALOG_CONTENT","NATIVE_BUTTON","NATIVE_BUTTON_REFUSED","DIALOG_NOT_DISMISSED","NATIVE_DIALOG_UNAVAILABLE","NORMAL_CLOSE_REFUSED","UNCLASSIFIED"))
REFUSAL_PROBES = frozenset(("NO_OWNED_POPUP","OWNED_NOT_VISIBLE","MAIN_ENABLED","OWNER_MISMATCH","CLASS_OR_TITLE_MISMATCH","MATCHED","NONE"))
DIALOG_PHASES = frozenset(("MIGRATION_DIALOG","PROFILE_DIALOG","SEND_DIALOG"))


def fixed_refusal(seen):
    """Only a unique fully enumerated diagnostic; never echo stdout/stderr."""
    markers=[line for line in seen if line.startswith(REFUSAL_PREFIX)]
    if len(markers)!=1:
        return "UNAVAILABLE"
    fields=markers[0][len(REFUSAL_PREFIX):].split(":")
    if len(fields)!=3:
        return "UNAVAILABLE"
    phase,reason,probe=fields
    if phase not in REFUSAL_PHASES or reason not in REFUSAL_REASONS or probe not in REFUSAL_PROBES:
        return "UNAVAILABLE"
    if probe!="NONE" and (reason!="NATIVE_DIALOG_UNAVAILABLE" or phase not in DIALOG_PHASES):
        return "UNAVAILABLE"
    return ":".join(fields)


def guard_environment(env):
    require(os.name == "nt" and env.get("GITHUB_ACTIONS") == "true"
            and env.get("CI") == "true" and env.get("RUNNER_ENVIRONMENT") == "github-hosted"
            and env.get("RUNNER_OS") == "Windows" and env.get("RUNNER_ARCH") == "X64"
            and same_repository(env.get("GITHUB_REPOSITORY"))
            and env.get("GITHUB_REPOSITORY_ID") == str(REPOSITORY_ID)
            and env.get("GITHUB_EVENT_NAME") == "push"
            and env.get("GITHUB_JOB") == "ui_denial"
            and env.get("GITHUB_WORKFLOW") == "Pixh private Windows product UI denial"
            and re.fullmatch(r"refs/heads/ui-denial-audit/windows-[A-Za-z0-9._-]+",env.get("GITHUB_REF",""))
            and env.get("GITHUB_WORKFLOW_SHA") == env.get("GITHUB_SHA")
            and env.get("PIXH_PRODUCT_UI_AUDIT_INTENT") == INTENT, "product-ui-hosted-intent")
    require("TAURI_CONFIG" not in env and not any(k.startswith("PIXH_NATIVE_SMOKE") for k in env),
            "product-ui-unexpected-overlay")



def verify_scratch_source(env, git=command):
    """Only a direct child of the reviewed product commit, with four added files."""
    source=env.get("GITHUB_SHA","")
    require(re.fullmatch(r"[0-9a-f]{40}",source or ""), "product-ui-source-shape")
    require(git("git","rev-parse","HEAD").decode().strip()==source
            and git("git","rev-list","--parents","-n","1","HEAD").decode().split()==[source,BASE]
            and not git("git","status","--porcelain","--untracked-files=no"), "product-ui-source")
    raw=git("git","diff","--name-status","--no-renames","-z",BASE,"HEAD").split(b"\0")
    require(len(raw)==2*len(ADDED_PATHS)+1 and raw[-1]==b"","product-ui-source-scope")
    pairs=list(zip(raw[0:-1:2],raw[1:-1:2]))
    require(all(status==b"A" for status,_ in pairs)
            and {path.decode("ascii") for _,path in pairs}==ADDED_PATHS,"product-ui-source-scope")


def unique_json(pairs):
    result={}
    for key,value in pairs:
        require(key not in result,"product-ui-receipt-duplicate-key")
        result[key]=value
    return result


def candidate_pair(path,build):
    """Bind the previous same-invocation local receipts; not authentication."""
    checked_file(path)
    size, log_sha=file_digest(path)
    require(size <= 8*1024*1024,"product-ui-candidate-log-size")
    raw=path.read_bytes()
    require(hashlib.sha256(raw).hexdigest()==log_sha,"product-ui-candidate-log-changed")
    receipts={}
    wanted={"verified-unsigned-candidate-byte-inspection",
            "disposable-runner-system-install-and-remove-verified",
            "same-job-private-install-pair-unavailable"}
    for line in raw.splitlines():
        if not line.lstrip().startswith(b"{"):
            continue
        try:
            obj=json.loads(line,object_pairs_hook=unique_json)
        except json.JSONDecodeError:
            continue
        if type(obj) is dict and obj.get("status") in wanted:
            status=obj["status"]
            require(status not in receipts,"product-ui-candidate-log-ambiguous")
            receipts[status]=obj
    require(set(receipts)==wanted,"product-ui-candidate-log-missing")
    candidate=receipts["verified-unsigned-candidate-byte-inspection"]
    installed=receipts["disposable-runner-system-install-and-remove-verified"]
    unavailable=receipts["same-job-private-install-pair-unavailable"]
    record=candidate.get("candidate")
    notices=candidate.get("noticeResources")
    require(type(record) is dict and record.get("schemaVersion")==1
            and record.get("version")=="1.0.1" and record.get("tag")=="v1.0.1"
            and record.get("target")==TARGET and record.get("sourceCommit")==build["sourceCommit"]
            and record.get("asset")=="Pixh-1.0.1-windows-x64.exe"
            and type(record.get("bytes")) is int and record["bytes"]>0
            and isinstance(record.get("sha256"),str) and re.fullmatch(r"[0-9a-f]{64}",record["sha256"]),
            "product-ui-candidate-record")
    require(candidate.get("sourceTree")==build["sourceTree"]
            and candidate.get("runId")==build["runId"] and candidate.get("runAttempt")==build["runAttempt"]
            and candidate.get("nativeProductBuild")==build
            and candidate.get("nativeSha256")==build["nativeSha256"]
            and candidate.get("scope")=="private-extracted-normal-executable"
            and all(candidate.get(flag) is True for flag in (*NORMAL_FLAGS,
                "productStartupNoMigration","productStartupNoProviderMetadata"))
            and candidate.get("systemInstallationPerformed") is False
            and candidate.get("actualSystemInstallation") is False
            and candidate.get("signatureStatus")=="not-verified" and candidate.get("publication")=="disabled"
            and candidate.get("functionalSmokeScope")=="separate-feature-workflow-gate"
            and type(notices) is dict and notices.get("projectLicenseVerified") is True
            and notices.get("licenseComplianceVerified") is False
            and isinstance(notices.get("inventorySha256"),str) and re.fullmatch(r"[0-9a-f]{64}",notices["inventorySha256"]),
            "product-ui-candidate-normal-binding")
    normal=installed.get("normalLaunch")
    require(installed.get("scope")=="native-package-install"
            and installed.get("sourceCommit")==build["sourceCommit"] and installed.get("target")==TARGET
            and installed.get("assetSha256")==record["sha256"]
            and installed.get("noticeInventorySha256")==notices["inventorySha256"]
            and installed.get("systemInstallationPerformed") is True
            and installed.get("uninstallScope")=="native-package-removed-installer-may-retain-preference"
            and installed.get("signatureStatus")=="not-verified"
            and installed.get("licenseComplianceVerified") is False
            and installed.get("gatekeeperOrSmartScreenVerified") is False
            and installed.get("publication")=="disabled" and type(normal) is dict
            and normal.get("scope")=="system-installed-normal-executable"
            and normal.get("systemInstallationPerformed") is False
            and type(normal.get("nativeBytes")) is int
            and normal["nativeBytes"]==build["nativeBytes"]
            and normal.get("nativeSha256")==build["nativeSha256"]
            and normal.get("nativeProductBuild")==build
            and all(normal.get(flag) is True for flag in (*NORMAL_FLAGS,
                "productStartupNoMigration","productStartupNoProviderMetadata")),
            "product-ui-install-binding")
    # This isolated workflow does not satisfy the older native workflow's
    # authoritative job-ID guard. Never invent a same-job authenticated pair.
    require(unavailable=={"status":"same-job-private-install-pair-unavailable",
                          "reason":"authoritative-job-lookup-unavailable",
                          "sourceCommit":build["sourceCommit"],"sourceTree":build["sourceTree"],
                          "runId":build["runId"],"runAttempt":build["runAttempt"],"target":TARGET,
                          "stagingAuthorized":False,"publication":"disabled"},
            "product-ui-pair-scope")
    from staging_install_preflight import receipt_digest
    return {"candidateReceiptSha256":receipt_digest(candidate),
            "systemReceiptSha256":receipt_digest(installed),"candidateLogSha256":log_sha,
            "candidateAssetSha256":record["sha256"],"candidateAssetBytes":record["bytes"],
            "sameInvocationInstallReceiptsBound":True,"authoritativeJobPairAvailable":False,
            "installedProductStartupPolicyVerified":True}


def checked_file(path):
    meta = path.lstat()
    require(path.is_absolute() and path.resolve(strict=True) == path and stat.S_ISREG(meta.st_mode)
            and meta.st_nlink == 1 and not getattr(meta, "st_file_attributes", 0) & 0x400,
            "product-ui-ordinary-db")


def check_database(conn, app, version):
    require(conn.execute("PRAGMA application_id").fetchone() == (app,)
            and conn.execute("PRAGMA user_version").fetchone() == (version,)
            and conn.execute("PRAGMA integrity_check").fetchall() == [("ok",)],
            "product-ui-db-integrity")


def journal(conn, revision):
    meta=conn.execute("SELECT revision,entries,head FROM catalog_meta WHERE singleton=1").fetchall()
    require(len(meta)==1 and meta[0][:2] == (revision,revision), "product-ui-revision")
    rows = conn.execute("SELECT seq,request_id,prior_revision,committed_revision,changed,payload,digest "
                        "FROM request_journal ORDER BY seq").fetchall()
    require(len(rows) == revision and all(
        row[:5] == (i,str(i),i-1,i,1) and type(row[5]) is bytes and len(row[5]) > 0
        and type(row[6]) is bytes and len(row[6]) == 32
        for i,row in enumerate(rows,1)), "product-ui-journal-shape")
    previous=bytes(32)
    for i,row in enumerate(rows,1):
        payload=row[5]
        previous=hashlib.sha256(b"PIXH-catalog-v2\0"+previous+
                                struct.pack("<QQQQQ",i,i,i-1,i,len(payload))+
                                b"\x01"+payload).digest()
        require(row[6]==previous,"product-ui-journal-digest")
    require(meta[0][2]==previous,"product-ui-journal-head")
    return rows


def verify_durable_state(root):
    """Inspect only an owned fresh synthetic profile after its app exits."""
    profile = root / "profile-v1"
    require(profile.is_dir() and not profile.is_symlink()
            and profile.resolve(strict=True) == profile, "product-ui-profile")
    for name in (DB,BACKUP,PROVIDERS):
        checked_file(profile/name)
        require(all(not (profile/(name+suffix)).exists() and not (profile/(name+suffix)).is_symlink()
                    for suffix in ("-wal","-shm","-journal")), "product-ui-db-sidecars")
    with closing(sqlite3.connect((profile/BACKUP).as_uri()+"?mode=ro", uri=True)) as conn:
        check_database(conn,APP_ID,2)
        original = journal(conn,2)
    with closing(sqlite3.connect((profile/DB).as_uri()+"?mode=ro", uri=True)) as conn:
        check_database(conn,APP_ID,3)
        rows = journal(conn,3)
        require(rows[:2] == original and rows[0][5][0] == 1 and rows[1][5][0] == 2,
                "product-ui-original-journal")
        raw = rows[2][5]
        text = PROMPT.encode("utf-8")
        # Actual pinned v2/v3 journal encodings: tag4 inline, tag5 body-backed
        # user transcript. No model admission/end/result or other extra record.
        header = struct.pack("<QQQ",1,1,0)
        bodies = conn.execute("SELECT request_id,body FROM transcript_body").fetchall()
        require((raw == b"\x04"+header+text and bodies == []) or
                (raw == b"\x05"+header+struct.pack("<Q",len(text))+hashlib.sha256(text).digest()
                 and bodies == [("3",text)]), "product-ui-denied-user-only")
    with closing(sqlite3.connect((profile/PROVIDERS).as_uri()+"?mode=ro", uri=True)) as conn:
        check_database(conn,PROVIDER_ID,1)
        provider_hash=hashlib.sha256(b"PIXH-provider-metadata-v1\0"+
                    struct.pack("<QQQQ",3,0,1,1)+
                    struct.pack("<QQQQQ",1,3,1,1,len(MODEL))+MODEL.encode()+
                    b"\x01"+struct.pack("<Q",len(ENDPOINT))+ENDPOINT.encode()).digest()
        require(conn.execute("SELECT revision,legacy_floor,high_water,digest FROM provider_meta WHERE singleton=1").fetchall()
                == [(3,0,1,provider_hash)], "product-ui-provider-generation")
        require(conn.execute("SELECT id,revision,state,mode,destination,model FROM provider_profiles").fetchall()
                == [(1,3,1,1,ENDPOINT,MODEL)], "product-ui-provider-metadata")
    return {"migrationBackupVerified": True, "catalogRevision": 3, "providerCatalogRevision": 3,
            "providerProfileRevision": 3, "deniedUserMessagePersisted": True,
            "modelAdmissionAbsent": True, "assistantReplyAbsent": True}


FIREWALL_SCRIPT = r"""
param([string]$Action,[string]$Program,[string]$Rule)
$ErrorActionPreference='Stop'
if ($env:GITHUB_ACTIONS -cne 'true' -or $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or
    $env:PIXH_PRODUCT_UI_AUDIT_INTENT -cne 'verify-product-ui-setup-denied-send' -or
    $Rule -cnotmatch '^PixhUiDenial-[0-9a-f]{32}$') { throw 'firewall-intent' }
function Verify-ExactRule {
    $profiles=@(Get-NetFirewallProfile -PolicyStore ActiveStore)
    if ($profiles.Count -ne 3 -or @($profiles | Where-Object Enabled -ne 'True').Count -ne 0) {
        throw 'firewall-not-active'
    }
    $r=@(Get-NetFirewallRule -PolicyStore ActiveStore -Name $Rule -ErrorAction Stop)
    if ($r.Count -ne 1 -or $r[0].Enabled -ne 'True' -or $r[0].Direction -ne 'Outbound' -or
        $r[0].Action -ne 'Block' -or $r[0].Profile -ne 'Any') { throw 'firewall-rule' }
    $f=@($r[0] | Get-NetFirewallApplicationFilter)
    if ($f.Count -ne 1 -or $f[0].Program -ine $Program) { throw 'firewall-program' }
    $a=@($r[0] | Get-NetFirewallAddressFilter)
    $p=@($r[0] | Get-NetFirewallPortFilter)
    if ($a.Count -ne 1 -or @($a[0].LocalAddress).Count -ne 1 -or $a[0].LocalAddress -ne 'Any' -or
        @($a[0].RemoteAddress).Count -ne 1 -or $a[0].RemoteAddress -ne 'Any' -or
        $p.Count -ne 1 -or $p[0].Protocol -ne 'Any' -or $p[0].LocalPort -ne 'Any' -or
        $p[0].RemotePort -ne 'Any') { throw 'firewall-filter-scope' }
}
if ($Action -ceq 'add') {
    $profiles=@(Get-NetFirewallProfile -PolicyStore ActiveStore)
    if ($profiles.Count -ne 3 -or @($profiles | Where-Object Enabled -ne 'True').Count -ne 0) {
        throw 'firewall-not-active'
    }
    if (@(Get-NetFirewallRule -Name $Rule -ErrorAction SilentlyContinue).Count -ne 0) { throw 'firewall-existing' }
    $created=New-NetFirewallRule -Name $Rule -DisplayName $Rule -Direction Outbound -Action Block -Enabled True -Profile Any -Program $Program
    try { Verify-ExactRule }
    catch {
        # Roll back only the exact object returned by our creation.
        if ($created.Name -ceq $Rule) { Remove-NetFirewallRule -InputObject $created -ErrorAction Stop }
        throw
    }
} elseif ($Action -ceq 'verify') {
    Verify-ExactRule
} elseif ($Action -ceq 'remove') {
    Verify-ExactRule
    Remove-NetFirewallRule -Name $Rule -ErrorAction Stop
    if (@(Get-NetFirewallRule -Name $Rule -ErrorAction SilentlyContinue).Count -ne 0) { throw 'firewall-not-removed' }
} else { throw 'firewall-action' }
Write-Output ('PIXH_PRODUCT_UI_FIREWALL_'+$Action.ToUpperInvariant())
"""


def firewall(action, native, rule, work, env):
    # Scoped exact executable outbound block, no change to default policy.
    script = work / ("firewall-"+action+".ps1")
    script.write_text(FIREWALL_SCRIPT,encoding="utf-8-sig")
    result = subprocess.run(["powershell.exe","-NoProfile","-NonInteractive","-File",str(script),
                             action,str(native),rule],stdout=subprocess.PIPE,stderr=subprocess.PIPE,
                            env=env,timeout=30,check=True)
    require(result.stdout.strip() == ("PIXH_PRODUCT_UI_FIREWALL_"+action.upper()).encode(),
            "product-ui-firewall-proof")


def run():
    env = os.environ.copy()
    guard_environment(env)
    verify_scratch_source(env)
    from private_product_build import native_path, source_context, verify_product_build
    context = source_context(TARGET)
    native = native_path(TARGET)
    require(native.is_absolute() and native.resolve(strict=True)==native, "product-ui-native-path")
    digest = file_digest(native)
    build = verify_product_build(TARGET,native,context["sourceCommit"],context["sourceTree"],digest)
    # The app gets only Windows execution/profile environment; the driver
    # gets those plus fixed nonsecret hosted identity/intent. Nothing else.
    app_names={"systemroot","windir","systemdrive","comspec","path","pathext",
               "temp","tmp","userprofile","localappdata","appdata","homedrive",
               "homepath","programfiles","programfiles(x86)","programdata",
               "username","userdomain","number_of_processors","processor_architecture",
               "commonprogramfiles","commonprogramfiles(x86)","public"}
    app_env={k:v for k,v in env.items() if k.lower() in app_names}
    driver_names={"GITHUB_ACTIONS","CI","RUNNER_ENVIRONMENT","RUNNER_OS","RUNNER_ARCH",
                  "GITHUB_REPOSITORY_ID","PIXH_PRODUCT_UI_AUDIT_INTENT"}
    driver_env={**app_env,**{k:env[k] for k in driver_names}}
    runner_temp = Path(env["RUNNER_TEMP"]).resolve(strict=True)
    receipt_log=runner_temp/CANDIDATE_LOG
    bound=candidate_pair(receipt_log,build)
    rule = "PixhUiDenial-"+uuid.uuid4().hex
    with tempfile.TemporaryDirectory(prefix="pixh-product-ui-denial-",dir=runner_temp) as temp:
        work=Path(temp).resolve(strict=True)
        root=fresh_profile(TARGET,work,"com.ojbkxc.pixh",app_env)
        # Windows PowerShell 5.1 requires UTF-8 BOM for exact Chinese labels.
        raw=DRIVER.read_bytes()
        require(len(raw)<=32*1024,"product-ui-driver-size")
        driver=work/"ui-driver.ps1"
        driver.write_text(raw.decode("utf-8"),encoding="utf-8-sig")
        require(not root.exists() and not root.is_symlink(), "product-ui-existing-profile")
        firewall("add",native,rule,work,driver_env)
        proc=None
        try:
            proc=subprocess.Popen([str(native)],cwd=work,env=app_env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
            result=subprocess.run(["powershell.exe","-NoProfile","-NonInteractive","-STA","-File",
                                   str(driver),str(proc.pid),str(native)],cwd=work,env=driver_env,
                                  stdout=subprocess.PIPE,stderr=subprocess.PIPE,timeout=150,check=False)
            seen=result.stdout.decode("ascii",errors="replace").splitlines()
            if result.returncode or tuple(seen)!=(*STAGES,SUCCESS):
                prior=[stage for stage in STAGES if stage in seen]
                print("PIXH_PRODUCT_UI_REFUSAL_LAST_STAGE="+(prior[-1] if prior else "NONE"))
                print("PIXH_PRODUCT_UI_REFUSAL_DIAGNOSTIC="+fixed_refusal(seen))
                raise ValueError("product-ui-native-controls")
            require(proc.wait(timeout=25)==0,"product-ui-normal-exit")
            firewall("verify",native,rule,work,driver_env)
            profile_id=cleanup_identity(root,TARGET)
            durable=verify_durable_state(root)
            require(cleanup_identity(root,TARGET)==profile_id,"product-ui-profile-identity")
            remove_owned_profile(root,TARGET,profile_id)
            require(not root.exists() and not root.is_symlink(),"product-ui-cleanup")
        finally:
            if proc is not None and proc.poll() is None:
                proc.kill()  # Exact child only; no global process kills.
                proc.wait(timeout=10)
            firewall("remove",native,rule,work,driver_env)
        require(verify_product_build(TARGET,native,context["sourceCommit"],context["sourceTree"],digest)==build
                and candidate_pair(receipt_log,build)==bound,"product-ui-build-or-receipt-changed")
        verify_scratch_source(env)
    print(json.dumps({"status":"verified-native-product-ui-setup-denied-send",
                      "scope":"disposable-hosted-product-ui-denial-not-model-response",
                      "nativeProductBuild":build,"actualNativeWindow":True,
                      "actualOsDialogs":True,"nativeSendDenied":True,
                      "outboundProgramBlockVerified":True,"normalExitVerified":True,
                      "profileRemoved":True,"externalModelResponseVerified":False,
                      "publication":"disabled",**bound,**durable},separators=(",",":")))


if __name__ == "__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("--preflight",action="store_true")
    args=parser.parse_args()
    try:
        if args.preflight:
            guard_environment(os.environ)
            verify_scratch_source(os.environ)
            print("PIXH_PRODUCT_UI_REVIEWED_SCRATCH_READY")
        else:
            run()
    except Exception:
        raise SystemExit("product-ui-denial-audit-refused") from None
