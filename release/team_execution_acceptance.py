"""Private team-execution acceptance contract (not a release/signer entrypoint).

Actual native team execution is separately enabled by this opt-in packaging
policy. Installed startup is not interaction acceptance. A reviewed same-byte
runner must prove real native OS dialogs, local provider effects and durable
readback before final proof. Synthetic receipts test only the predicates.
"""
from __future__ import annotations

import hashlib
import os
from pathlib import Path
import stat


from product_build_policy import (
    TEAM_EXECUTION_ACCEPTANCE_INTENT as INTENT,
    resolve_product_policy, verified_overlay,
)
from reset_candidate_policy import (
    REPO, REPO_ID, OWNER, OWNER_ID, OID, SHA, ID, matches, require, canonical, sha,
    no_secret_env,
)
from sign_verified_candidate import digest, regular
from target_policy import POLICY, ARTIFACT_EXTENSIONS

WORKFLOW = "Pixh private native team execution acceptance"
WORKFLOW_PATH = ".github/workflows/team-execution-acceptance.yml"
CANDIDATE_BRANCH = "private-team-execution/linux-installed-acceptance-v1"
CANDIDATE_REF = "refs/heads/" + CANDIDATE_BRANCH
STARTUP_MATRIX_BRANCH = "private-team-execution/installed-startup-matrix-v1"
STARTUP_MATRIX_REF = "refs/heads/" + STARTUP_MATRIX_BRANCH
STARTUP_MATRIX_ENTRYPOINT = "installed-startup-matrix-push"
LINUX_ATSPI_BRANCH = "private-team-execution/linux-atspi-readonly-preflight-v1"
LINUX_ATSPI_REF = "refs/heads/" + LINUX_ATSPI_BRANCH
LINUX_ATSPI_ENTRYPOINT = "linux-atspi-readonly-preflight-push"
MAC_AX_CANDIDATE_BRANCH = "private-team-execution/macos-ax-preflight-v1"
MAC_AX_CANDIDATE_REF = "refs/heads/" + MAC_AX_CANDIDATE_BRANCH
MAC_AX_ENTRYPOINT = "macos-ax-preflight-push"
WIN_PREFLIGHT_BRANCH = "private-team-execution/windows-modal-preflight-v1"
WIN_PREFLIGHT_REF = "refs/heads/" + WIN_PREFLIGHT_BRANCH
WIN_PREFLIGHT_ENTRYPOINT = "windows-modal-preflight-push"
WIN_UIA_BRANCH = "private-team-execution/windows-uia-preflight-v1"
WIN_UIA_REF = "refs/heads/" + WIN_UIA_BRANCH
WIN_UIA_ENTRYPOINT = "windows-uia-readonly-preflight-push"
WIN_UIA_DENIAL_BRANCH = "private-team-execution/windows-uia-denial-v1"
WIN_UIA_DENIAL_REF = "refs/heads/" + WIN_UIA_DENIAL_BRANCH
WIN_UIA_DENIAL_ENTRYPOINT = "windows-uia-denial-push"
MAX_BINARY=128*1024*1024
MAX_ASSET=128*1024*1024
NORMAL_FLAGS=("normalBinaryExecution","normalWindowObserved","normalExitVerified",
              "profileReopenVerified","profileRemoved","productStartupNoMigration",
              "productStartupNoProviderMetadata")


def admit(env,event,checkout,identity,overlay_raw,overlay_git):
    """Pure permission-neutral policy; authenticated exact Git reads required."""
    no_secret_env(env)
    source,tree=env.get("GITHUB_SHA"),env.get("PIXH_EXPECTED_TREE")
    target=env.get("PIXH_TARGET_PLATFORM")
    push=env.get("GITHUB_EVENT_NAME")=="push"
    matrix_push=push and env.get("GITHUB_REF")==STARTUP_MATRIX_REF
    linux_atspi_push=push and env.get("GITHUB_REF")==LINUX_ATSPI_REF
    mac_push=push and env.get("GITHUB_REF")==MAC_AX_CANDIDATE_REF
    win_push=push and env.get("GITHUB_REF")==WIN_PREFLIGHT_REF
    uia_push=push and env.get("GITHUB_REF")==WIN_UIA_REF
    denial_push=push and env.get("GITHUB_REF")==WIN_UIA_DENIAL_REF
    ref=(STARTUP_MATRIX_REF if matrix_push else LINUX_ATSPI_REF if linux_atspi_push else MAC_AX_CANDIDATE_REF if mac_push else WIN_PREFLIGHT_REF if win_push else WIN_UIA_REF if uia_push else WIN_UIA_DENIAL_REF if denial_push else CANDIDATE_REF) if push else "refs/heads/main"
    require(target in POLICY and all(matches(OID,x) for x in (source,tree))
            and env.get("GITHUB_ACTIONS")=="true" and env.get("CI")=="true"
            and env.get("RUNNER_ENVIRONMENT")=="github-hosted"
            and env.get("GITHUB_REPOSITORY")==REPO and env.get("GITHUB_REPOSITORY_ID")==str(REPO_ID)
            and env.get("GITHUB_ACTOR")==OWNER and env.get("GITHUB_ACTOR_ID")==str(OWNER_ID)
            and env.get("GITHUB_TRIGGERING_ACTOR")==OWNER
            and env.get("GITHUB_EVENT_NAME") in ("workflow_dispatch","push") and env.get("GITHUB_REF")==ref
            and (not push or matrix_push or (mac_push and target in ("macos-x64","macos-arm64"))
                 or ((win_push or uia_push or denial_push) and target=="windows-x64")
                 or (not mac_push and not win_push and not uia_push and not denial_push and target=="linux-x64"))
            and env.get("GITHUB_WORKFLOW")==WORKFLOW
            and env.get("GITHUB_WORKFLOW_REF")==REPO+"/"+WORKFLOW_PATH+"@"+ref
            and env.get("GITHUB_WORKFLOW_SHA")==source==env.get("PIXH_EXPECTED_SOURCE")
            and env.get("GITHUB_JOB")=="build" and env.get("GITHUB_RUN_ATTEMPT")=="1"
            and matches(ID,env.get("GITHUB_RUN_ID"))
            and env.get("PIXH_TEAM_EXECUTION_ACCEPTANCE_INTENT")==INTENT
            and (env.get("RUNNER_OS"),env.get("RUNNER_ARCH"))==POLICY[target][:2],
            "team-execution-acceptance-scope")
    if matrix_push:
        require(not any(key in env for key in (
            "PIXH_RUN_INSTALLED_TEAM_LOOPBACK", "PIXH_LINUX_TEAM_ATSPI_PREFLIGHT_INTENT",
            "PIXH_MAC_TEAM_AX_PREFLIGHT_INTENT", "PIXH_RUN_INSTALLED_TEAM_WINDOWS_PREFLIGHT",
            "PIXH_WINDOWS_TEAM_UIA_PREFLIGHT_INTENT")), "team-execution-startup-only")
    version=identity.get("version")
    policy=resolve_product_policy(version,INTENT)
    if push:
        # Authenticated GitHub push only; do not invent workflow_dispatch
        # inputs. Exact source is GITHUB_SHA + checked-out HEAD; tree is
        # independently measured by the runner's Git on that checkout.
        require(type(event) is dict and event.get("ref")==ref and event.get("after")==source
                and event.get("deleted") is False and event.get("forced") is False
                and type(event.get("created")) is bool
                and event.get("repository",{}).get("id")==REPO_ID
                and event["repository"].get("full_name")==REPO
                and event.get("sender",{}).get("id")==OWNER_ID
                and event["sender"].get("login")==OWNER
                and event.get("head_commit",{}).get("id")==source
                and "inputs" not in event,"team-execution-acceptance-candidate-push")
        loopback=not matrix_push and not linux_atspi_push and not mac_push and not win_push and not uia_push and not denial_push
    else:
        inputs=event.get("inputs",{})
        require(type(inputs) is dict and set(inputs)=={"intent","source_commit","source_tree",
                "targets","version","linux_loopback"} and (type(inputs["linux_loopback"]) is bool or
                     type(inputs["linux_loopback"]) is str and inputs["linux_loopback"] in ("true","false")),
                "team-execution-acceptance-dispatch")
        loopback=inputs["linux_loopback"] in (True,"true")
        require(all(inputs[k]==v for k,v in {"intent":INTENT,"source_commit":source,"source_tree":tree,
                                             "targets":"all","version":version}.items()),
                "team-execution-acceptance-dispatch")
    require(checkout=={"commit":source,"tree":tree,"trackedClean":True}
            and checkout["trackedClean"] is True
            and identity.get("repository")==REPO and identity.get("product")=="Pixh"
            and identity.get("appIdentifier")=="com.ojbkxc.pixh"
            and identity.get("artifactExtensions")==dict(ARTIFACT_EXTENSIONS)
            and identity.get("publication")=={"state":"disabled","updateEndpoint":None,
                                             "updaterPublicKey":None,"signingEnabled":False},
            "team-execution-acceptance-source")
    _,overlay_sha=verified_overlay(policy,overlay_raw,overlay_git)
    return {"schema":"pixh-team-execution-acceptance-context-v1","intent":INTENT,"version":version,
            "sourceCommit":source,"sourceTree":tree,"target":target,"runId":env["GITHUB_RUN_ID"],
            "runAttempt":"1","features":policy.features,"overlaySha256":overlay_sha,
            "linuxLoopbackRequested":loopback,"entrypoint":(STARTUP_MATRIX_ENTRYPOINT if matrix_push else LINUX_ATSPI_ENTRYPOINT if linux_atspi_push else MAC_AX_ENTRYPOINT if mac_push else
                (WIN_PREFLIGHT_ENTRYPOINT if win_push else WIN_UIA_ENTRYPOINT if uia_push else WIN_UIA_DENIAL_ENTRYPOINT if denial_push else "candidate-push" if push else "manual-main")),
            "publicationAuthorized":False}


def _check_context(context):
    require(type(context) is dict and set(context)=={"schema","intent","version","sourceCommit",
            "sourceTree","target","runId","runAttempt","features","overlaySha256","linuxLoopbackRequested","entrypoint","publicationAuthorized"}
            and context["schema"]=="pixh-team-execution-acceptance-context-v1" and context["intent"]==INTENT
            and context["publicationAuthorized"] is False and context["target"] in POLICY
            and type(context["linuxLoopbackRequested"]) is bool
            and context["entrypoint"] in ("manual-main","candidate-push",STARTUP_MATRIX_ENTRYPOINT,LINUX_ATSPI_ENTRYPOINT,MAC_AX_ENTRYPOINT,WIN_PREFLIGHT_ENTRYPOINT,WIN_UIA_ENTRYPOINT,WIN_UIA_DENIAL_ENTRYPOINT)
            and (context["entrypoint"]!="candidate-push" or (context["target"]=="linux-x64"
                         and context["linuxLoopbackRequested"] is True))
            and (context["entrypoint"]!=STARTUP_MATRIX_ENTRYPOINT or
                 context["linuxLoopbackRequested"] is False)
            and (context["entrypoint"]!=LINUX_ATSPI_ENTRYPOINT or
                 (context["target"]=="linux-x64" and context["linuxLoopbackRequested"] is False))
            and (context["entrypoint"]!=MAC_AX_ENTRYPOINT or
                 (context["target"] in ("macos-x64","macos-arm64") and context["linuxLoopbackRequested"] is False))
            and (context["entrypoint"] not in (WIN_PREFLIGHT_ENTRYPOINT,WIN_UIA_ENTRYPOINT,WIN_UIA_DENIAL_ENTRYPOINT) or
                 (context["target"]=="windows-x64" and context["linuxLoopbackRequested"] is False))
            and matches(ID,context["runId"]) and context["runAttempt"]=="1"
            and all(matches(OID,context[k]) for k in ("sourceCommit","sourceTree"))
            and matches(SHA,context["overlaySha256"])
            and context["features"]==resolve_product_policy(context["version"],INTENT).features,
            "team-execution-acceptance-context")


def build_record_from_digest(context,baseline_native_sha,observed):
    _check_context(context)
    size,checksum=observed
    require(type(size) is int and 0<size<=MAX_BINARY and matches(SHA,checksum)
            and matches(SHA,baseline_native_sha) and baseline_native_sha!=checksum,
            "team-execution-acceptance-distinct-binary")
    return {"schema":"pixh-native-team-execution-acceptance-build-v1",
            **{k:context[k] for k in ("intent","version","sourceCommit","sourceTree","target",
                 "runId","runAttempt","features","overlaySha256","linuxLoopbackRequested","entrypoint")},
            "baselineNativeSha256":baseline_native_sha,"nativeBytes":size,"nativeSha256":checksum,
            "publicationAuthorized":False}


def build_record(context,baseline_native_sha,native):
    return build_record_from_digest(context,baseline_native_sha,digest(native,MAX_BINARY))


def snapshot_native_for_startup(work,payload,expected):
    """Exclusive, never-executed independent copy of the inspected payload.

    The Cargo output may be a legitimate hardlink. It is NOT used as the
    aggregate's owned regular artifact: the existing source build gate binds
    its exact digest, and this extracted payload must independently satisfy
    the signer's unchanged single-link custody predicate before copying.
    """
    work,payload=Path(work),Path(payload)
    meta=work.lstat()
    require(work.is_absolute() and work.resolve(strict=True)==work and stat.S_ISDIR(meta.st_mode)
            and not getattr(meta,"st_file_attributes",0)&0x400
            and payload.is_relative_to(work) and payload!=work,
            "team-execution-acceptance-snapshot-root")
    dest=work/"team-execution-native-snapshot"
    require(type(expected) is tuple and len(expected)==2 and type(expected[0]) is int
            and 0<expected[0]<=MAX_BINARY and matches(SHA,expected[1]),
            "team-execution-acceptance-snapshot-digest")
    require(digest(payload,MAX_BINARY)==expected,"team-execution-acceptance-snapshot-source")
    before=regular(payload)
    require(not getattr(before,"st_file_attributes",0)&0x400,"team-execution-acceptance-snapshot-source")
    measured=hashlib.sha256();total=0
    with payload.open("rb") as source,dest.open("xb") as target:
        opened=os.fstat(source.fileno())
        require(os.path.samestat(before,opened) and opened.st_nlink==1,
                "team-execution-acceptance-snapshot-source")
        while chunk:=source.read(1024*1024):
            total+=len(chunk);require(total<=expected[0],"team-execution-acceptance-snapshot-size")
            measured.update(chunk);target.write(chunk)
        after=os.fstat(source.fileno())
    require(os.path.samestat(after,regular(payload)) and
            (opened.st_size,opened.st_mtime_ns,opened.st_ctime_ns)==
            (after.st_size,after.st_mtime_ns,after.st_ctime_ns) and
            (total,measured.hexdigest())==expected and digest(payload,MAX_BINARY)==expected
            and digest(dest,MAX_BINARY)==expected and not os.path.samestat(before,regular(dest)),
            "team-execution-acceptance-snapshot-readback")
    return dest


def verify_installed_startup(context,build,extracted,installed,installer,native):
    """Bind actual package bytes and installed binary observation to private
    compile/start/reopen/remove receipts from one exact native hosted job.
    This deliberately does NOT prove team execution, setup migration or consent.
    """
    require(build==build_record(context,build["baselineNativeSha256"],native)
            and type(build["nativeBytes"]) is int,"team-execution-acceptance-build")
    name=f"Pixh-{context['version']}-{context['target']}.{ARTIFACT_EXTENSIONS[context['target']]}"
    size,checksum=digest(installer,MAX_ASSET)
    expected={"schemaVersion":1,"version":context["version"],"tag":"v"+context["version"],
              "sourceCommit":context["sourceCommit"],"target":context["target"],
              "asset":name,"bytes":size,"sha256":checksum}
    require(installer.name==name and extracted.get("candidate")==expected
            and type(extracted["candidate"]["bytes"]) is int
            and extracted.get("status")=="verified-unsigned-candidate-byte-inspection"
            and extracted.get("actualSystemInstallation") is False
            and extracted.get("systemInstallationPerformed") is False
            and extracted.get("scope")=="private-extracted-normal-executable"
            and extracted.get("signatureStatus")=="not-verified"
            and all(extracted.get(k)==context[k] for k in ("sourceTree","runId","runAttempt"))
            and all(extracted.get(flag) is True for flag in NORMAL_FLAGS)
            and extracted.get("nativeSha256")==build["nativeSha256"]
            and extracted.get("nativeProductBuild")==build and extracted.get("publication")=="disabled",
            "team-execution-acceptance-extracted")
    launch=installed.get("normalLaunch",{})
    require(installed.get("status")=="disposable-runner-system-install-and-remove-verified"
            and installed.get("systemInstallationPerformed") is True
            and installed.get("publication")=="disabled" and installed.get("signatureStatus")=="not-verified"
            and installed.get("assetSha256")==checksum
            and all(installed.get(k)==context[k] for k in ("sourceCommit","target"))
            and launch.get("scope")=="system-installed-normal-executable"
            and all(launch.get(flag) is True for flag in NORMAL_FLAGS)
            and launch.get("nativeProductBuild")==build and type(launch.get("nativeBytes")) is int
            and (launch["nativeBytes"],launch.get("nativeSha256"))==(build["nativeBytes"],build["nativeSha256"])
            and digest(installer,MAX_ASSET)==(size,checksum)
            and digest(native,MAX_BINARY)==(build["nativeBytes"],build["nativeSha256"]),
            "team-execution-acceptance-installed")
    notices=extracted.get("noticeResources",{})
    require(matches(SHA,notices.get("inventorySha256"))
            and installed.get("noticeInventorySha256")==notices["inventorySha256"],
            "team-execution-acceptance-notices")
    return {"schema":"pixh-team-execution-installed-startup-v1",**{k:context[k] for k in
            ("sourceCommit","sourceTree","target","runId","runAttempt","features","overlaySha256","linuxLoopbackRequested","entrypoint")},
            "buildReceiptSha256":sha(canonical(build)),"assetSha256":checksum,
            "nativeSha256":build["nativeSha256"],"installedStartupVerified":True,
            "installedProfileReopenVerified":True,"nativeConsentVerified":False,
            "controlledExecutionVerified":False,"teamExecution":False,"publicationAuthorized":False}


def require_full_acceptance(startup_receipt):
    """Fail closed while the real native worker and OS-dialog fixture are absent.

    Do not replace this with a boolean or static source check. A reviewed
    same-installed-binary native acceptance driver must prove denial has zero
    request, explicit approval has one exact local POST, correct task/run and
    assistant durable completion, clean close/reopen and no replay. The
    production local transport must be explicitly opted-in, literal loopback,
    anonymous, and safe by policy; a separate debug/fixture binary cannot
    masquerade as installed production bytes.
    """
    require(startup_receipt.get("schema")=="pixh-team-execution-installed-startup-v1"
            and startup_receipt.get("installedStartupVerified") is True
            and startup_receipt.get("installedProfileReopenVerified") is True
            and startup_receipt.get("publicationAuthorized") is False,
            "team-execution-acceptance-startup-required")
    raise ValueError("team-execution-acceptance-real-native-worker-proof-unavailable")
