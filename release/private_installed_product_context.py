"""Shared exact admission for fixed, private installed-product UI checks.

The two caller modules own separate fixed policies and context/receipt schemas.
This helper never grants publication, selects a release, or accepts an arbitrary
feature, workflow, branch, runner or intent from JSON.
"""
from dataclasses import dataclass
from reset_candidate_policy import REPO,REPO_ID,OWNER,OWNER_ID,OID,SHA,ID,matches,require,no_secret_env
from target_policy import ARTIFACT_EXTENSIONS
from product_build_policy import (resolve_product_policy,verified_overlay,WINDOWS_COMBINED_ACCEPTANCE_INTENT,LINUX_LSP_ACCEPTANCE_INTENT)

BASE = {"schema","intent","version","sourceCommit","sourceTree","target","runId","runAttempt","features","overlaySha256","entrypoint","publicationAuthorized"}
OLD_ENV=("PIXH_RESET_INTENT","PIXH_SIGNING_INTENT","PIXH_TEAM_EXECUTION_ACCEPTANCE_INTENT",
         "PIXH_RUN_INSTALLED_TEAM_LOOPBACK","PIXH_LINUX_TEAM_ATSPI_PREFLIGHT_INTENT",
         "PIXH_MAC_TEAM_AX_PREFLIGHT_INTENT","PIXH_RUN_INSTALLED_TEAM_WINDOWS_PREFLIGHT",
         "PIXH_WINDOWS_TEAM_UIA_PREFLIGHT_INTENT","PIXH_WINDOWS_COMBINED_ACCEPTANCE_INTENT",
         "PIXH_LINUX_LSP_ACCEPTANCE_INTENT")

@dataclass(frozen=True)
class InstalledPolicy:
    workflow:str
    path:str
    ref:str
    env:str
    intent:str
    entrypoint:str
    target:str
    runner_os:str
    schema:str
    build_schema:str
    diagnostic:str

WINDOWS=InstalledPolicy(
    "Pixh private installed combined Windows navigation",".github/workflows/windows-combined-installed.yml",
    "refs/heads/private-workspace/windows-installed-uia-v1","PIXH_WINDOWS_COMBINED_ACCEPTANCE_INTENT",
    WINDOWS_COMBINED_ACCEPTANCE_INTENT,"private-combined-windows-installed-uia-push","windows-x64","Windows",
    "pixh-windows-combined-acceptance-context-v1","pixh-native-windows-combined-acceptance-build-v1","combined-installed")
LINUX_LSP=InstalledPolicy(
    "Pixh private installed Linux LSP status",".github/workflows/linux-lsp-installed-status.yml",
    "refs/heads/private-lsp/linux-installed-status-v1","PIXH_LINUX_LSP_ACCEPTANCE_INTENT",
    LINUX_LSP_ACCEPTANCE_INTENT,"private-linux-installed-lsp-status-push","linux-x64","Linux",
    "pixh-linux-lsp-acceptance-context-v1","pixh-native-linux-lsp-acceptance-build-v1","lsp-installed")

def fixed(policy):
    require(policy is WINDOWS or policy is LINUX_LSP,"private-installed-fixed-policy")

def requested(env,policy):
    fixed(policy)
    return (policy.env in env or env.get("GITHUB_WORKFLOW")==policy.workflow
            or policy.path in env.get("GITHUB_WORKFLOW_REF",""))

def is_context(value,policy):
    fixed(policy)
    return type(value) is dict and (value.get("intent")==policy.intent
            or value.get("schema") in (policy.schema,policy.build_schema))

def checked(context,policy):
    fixed(policy)
    require(type(context) is dict and set(context)==BASE
            and context["schema"]==policy.schema and context["intent"]==policy.intent
            and context["target"]==policy.target and context["entrypoint"]==policy.entrypoint
            and context["publicationAuthorized"] is False
            and context["runAttempt"]=="1" and matches(ID,context["runId"])
            and matches(SHA,context["overlaySha256"])
            and all(matches(OID,context[k]) for k in ("sourceCommit","sourceTree"))
            and context["features"]==resolve_product_policy(context["version"],policy.intent).features,
            policy.diagnostic+"-context")

def admit(env,event,checkout,identity,overlay_raw,overlay_git,policy):
    fixed(policy)
    no_secret_env(env)
    source,tree=env.get("GITHUB_SHA"),env.get("PIXH_EXPECTED_TREE")
    exact={"GITHUB_ACTIONS":"true","CI":"true","RUNNER_ENVIRONMENT":"github-hosted",
           "GITHUB_REPOSITORY":REPO,"GITHUB_REPOSITORY_ID":str(REPO_ID),
           "GITHUB_ACTOR":OWNER,"GITHUB_ACTOR_ID":str(OWNER_ID),"GITHUB_TRIGGERING_ACTOR":OWNER,
           "GITHUB_EVENT_NAME":"push","GITHUB_REF":policy.ref,"GITHUB_WORKFLOW":policy.workflow,
           "GITHUB_WORKFLOW_REF":REPO+"/"+policy.path+"@"+policy.ref,
           "GITHUB_JOB":"build","GITHUB_RUN_ATTEMPT":"1","RUNNER_OS":policy.runner_os,
           "RUNNER_ARCH":"X64","PIXH_TARGET_PLATFORM":policy.target,policy.env:policy.intent}
    require(all(env.get(k)==v for k,v in exact.items())
            and all(k not in env for k in OLD_ENV if k!=policy.env)
            and all(matches(OID,x) for x in (source,tree))
            and matches(ID,env.get("GITHUB_RUN_ID"))
            and env.get("PIXH_EXPECTED_SOURCE")==source==env.get("GITHUB_WORKFLOW_SHA"),
            policy.diagnostic+"-scope")
    require(type(event) is dict and event.get("ref")==policy.ref and event.get("after")==source
            and event.get("deleted") is False and event.get("forced") is False
            and type(event.get("created")) is bool and "inputs" not in event
            and event.get("repository",{}).get("id")==REPO_ID and event["repository"].get("full_name")==REPO
            and event.get("sender",{}).get("id")==OWNER_ID and event["sender"].get("login")==OWNER
            and event.get("head_commit",{}).get("id")==source,
            policy.diagnostic+"-push")
    require(checkout=={"commit":source,"tree":tree,"trackedClean":True} and checkout["trackedClean"] is True
            and identity.get("repository")==REPO and identity.get("product")=="Pixh"
            and identity.get("appIdentifier")=="com.ojbkxc.pixh"
            and identity.get("artifactExtensions")==dict(ARTIFACT_EXTENSIONS)
            and identity.get("publication")=={"state":"disabled","updateEndpoint":None,"updaterPublicKey":None,"signingEnabled":False},
            policy.diagnostic+"-source")
    product=resolve_product_policy(identity.get("version"),policy.intent)
    _,overlay_sha=verified_overlay(product,overlay_raw,overlay_git)
    result={"schema":policy.schema,"intent":policy.intent,"version":identity["version"],"sourceCommit":source,
            "sourceTree":tree,"target":policy.target,"runId":env["GITHUB_RUN_ID"],"runAttempt":"1",
            "features":product.features,"overlaySha256":overlay_sha,"entrypoint":policy.entrypoint,
            "publicationAuthorized":False}
    checked(result,policy)
    return result

def build_record(context,baseline,native,policy):
    checked(context,policy)
    size,checksum=native
    require(type(size) is int and 0<size<=128*1024*1024 and matches(SHA,checksum)
            and matches(SHA,baseline) and baseline!=checksum,policy.diagnostic+"-build")
    return {**context,"schema":policy.build_schema,"baselineNativeSha256":baseline,
            "nativeBytes":size,"nativeSha256":checksum}
