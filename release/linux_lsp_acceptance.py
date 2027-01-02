"""Private Linux installed LSP status acceptance; no launch/consent or publication."""
from product_build_policy import LINUX_LSP_ACCEPTANCE_INTENT as INTENT
import private_installed_product_context as shared
from reset_candidate_policy import require,canonical,sha,matches,SHA

_POLICY=shared.LINUX_LSP
WORKFLOW,WORKFLOW_PATH,REF,ENV,ENTRYPOINT,TARGET,SCHEMA,BUILD_SCHEMA=(
    _POLICY.workflow,_POLICY.path,_POLICY.ref,_POLICY.env,_POLICY.entrypoint,
    _POLICY.target,_POLICY.schema,_POLICY.build_schema)
STATUS_SCHEMA="pixh-installed-linux-lsp-status-v1"
MAX_ASSET=128*1024*1024
CONTEXT_FIELDS=("sourceCommit","sourceTree","target","runId","runAttempt","features","overlaySha256","entrypoint")

def requested(env):return shared.requested(env,_POLICY)
def is_context(value):return shared.is_context(value,_POLICY)
def checked(context):return shared.checked(context,_POLICY)
def admit(env,event,checkout,identity,overlay_raw,overlay_git):
    return shared.admit(env,event,checkout,identity,overlay_raw,overlay_git,_POLICY)
def build_record(context,baseline,native):return shared.build_record(context,baseline,native,_POLICY)
def expected_status(context,build,asset,owners):
    checked(context)
    require(type(owners) is dict and set(owners)=={"settings","security","navigation","read","initialStatus","idleStatus","start"}
            and all(owner in ("native-host","verified-webkit-renderer") for owner in owners.values()),"lsp-installed-status-owners")
    require(build==build_record(context,build["baselineNativeSha256"],(build["nativeBytes"],build["nativeSha256"])),"lsp-installed-status-build")
    require(type(asset) in (tuple,list) and len(asset)==2 and type(asset[0]) is int and 0<asset[0]<=MAX_ASSET
            and shared.matches(shared.SHA,asset[1]),"lsp-installed-status-asset")
    return {"schema":STATUS_SCHEMA,"status":"actual-installed-lsp-idle-observed",
            **{key:context[key] for key in CONTEXT_FIELDS},
            "jobKey":"build","buildReceiptSha256":sha(canonical(build)),"nativeSha256":build["nativeSha256"],"nativeBytes":build["nativeBytes"],
            "assetSha256":asset[1],"assetBytes":asset[0],
            "ownedWindowVerified":True,"accessibilityBusVerified":True,"controls":owners,
            "navigationActions":3,"readStatusActions":1,"actualStatusIdleVerified":True,
            "startInitiallyDisabled":True,"startEnabledAfterIdle":True,
            "profileUnchanged":True,"normalExitVerified":True,"processGroupReaped":True,"noProviderMetadataOrMigration":True,
            "languageServerLaunchInvoked":False,"fixtureLaunched":False,"nativeConsentVerified":False,
            "documentDisclosureVerified":False,"hoverVerified":False,"publicationAuthorized":False}
def verify_status(value,context,build,asset):
    require(type(value) is dict and type(value.get("controls")) is dict,"lsp-installed-status-shape")
    require(canonical(value)==canonical(expected_status(context,build,asset,value["controls"])),"lsp-installed-status-binding")
    return value


def verify_final(context,build,candidate,installed,asset,expected_notice):
    """After actual system install, read-only UI observation and owned uninstall."""
    checked(context)
    require(type(asset) is dict and set(asset)=={"schemaVersion","version","tag","sourceCommit","target","asset","bytes","sha256"}
            and type(asset["schemaVersion"]) is int and asset["schemaVersion"]==1
            and asset["sourceCommit"]==context["sourceCommit"] and asset["version"]==context["version"]
            and asset["target"]==TARGET and asset["tag"]=="v"+context["version"]
            and asset["asset"]==f"Pixh-{context['version']}-linux-x64.deb"
            and type(asset["bytes"]) is int and 0<asset["bytes"]<=MAX_ASSET and matches(SHA,asset["sha256"])
            and matches(SHA,expected_notice),"lsp-installed-final-asset")
    launch=installed["normalLaunch"]
    require(build==build_record(context,build["baselineNativeSha256"],(build["nativeBytes"],build["nativeSha256"]))
            and candidate["nativeProductBuild"]==build and launch["nativeProductBuild"]==build
            and candidate["candidate"]==asset and candidate["sourceTree"]==context["sourceTree"]
            and candidate["runId"]==context["runId"] and candidate["runAttempt"]==context["runAttempt"]
            and candidate["status"]=="verified-unsigned-candidate-byte-inspection"
            and candidate["actualSystemInstallation"] is False
            and candidate["signatureStatus"]==installed["signatureStatus"]=="not-verified"
            and candidate["publication"]==installed["publication"]=="disabled"
            and installed["licenseComplianceVerified"] is False and installed["gatekeeperOrSmartScreenVerified"] is False
            and installed["scope"]=="native-package-install" and installed["uninstallScope"]=="owned-package-or-app-removed"
            and launch["scope"]=="system-installed-normal-executable" and candidate["scope"]=="private-extracted-normal-executable"
            and type(launch["nativeBytes"]) is int and launch["nativeBytes"]==build["nativeBytes"]
            and candidate["nativeSha256"]==launch["nativeSha256"]==build["nativeSha256"]
            and candidate["noticeResources"]["inventorySha256"]==installed["noticeInventorySha256"]==expected_notice
            and installed["status"]=="disposable-runner-system-install-and-remove-verified"
            and installed["systemInstallationPerformed"] is True
            and installed["sourceCommit"]==context["sourceCommit"] and installed["target"]==TARGET
            and installed["assetSha256"]==asset["sha256"],"lsp-installed-final-install")
    require(all(launch.get(k) is True and candidate.get(k) is True for k in
              ("normalBinaryExecution","normalWindowObserved","normalExitVerified","profileReopenVerified",
               "profileRemoved","productStartupNoMigration","productStartupNoProviderMetadata")),
            "lsp-installed-final-launch")
    observed=verify_status(launch["linuxLspStatus"],context,build,(asset["bytes"],asset["sha256"]))
    return {**observed,"systemInstallationVerified":True,"normalProfileReopenVerified":True,
            "ownedPackageRemovedVerified":True,"noticeInventorySha256":expected_notice,"publicationAuthorized":False}
