"""Tagless private Windows combined-workspace acceptance admission."""
import json
from reset_candidate_policy import REPO, REPO_ID, OWNER, OWNER_ID, OID, SHA, ID, matches, require, canonical, sha, no_secret_env
from target_policy import ARTIFACT_EXTENSIONS
from product_build_policy import resolve_product_policy, verified_overlay, WINDOWS_COMBINED_ACCEPTANCE_INTENT as INTENT

WORKFLOW = "Pixh private installed combined Windows navigation"
WORKFLOW_PATH = ".github/workflows/windows-combined-installed.yml"
REF = "refs/heads/private-workspace/windows-installed-uia-v1"
ENV = "PIXH_WINDOWS_COMBINED_ACCEPTANCE_INTENT"
ENTRYPOINT = "private-combined-windows-installed-uia-push"
TARGET = "windows-x64"
SCHEMA = "pixh-windows-combined-acceptance-context-v1"
BUILD_SCHEMA = "pixh-native-windows-combined-acceptance-build-v1"
BASE = {"schema","intent","version","sourceCommit","sourceTree","target","runId","runAttempt","features","overlaySha256","entrypoint","publicationAuthorized"}
OLD_ENV = ("PIXH_RESET_INTENT","PIXH_SIGNING_INTENT","PIXH_TEAM_EXECUTION_ACCEPTANCE_INTENT","PIXH_RUN_INSTALLED_TEAM_LOOPBACK","PIXH_LINUX_TEAM_ATSPI_PREFLIGHT_INTENT","PIXH_MAC_TEAM_AX_PREFLIGHT_INTENT","PIXH_RUN_INSTALLED_TEAM_WINDOWS_PREFLIGHT","PIXH_WINDOWS_TEAM_UIA_PREFLIGHT_INTENT")


def requested(env):
    return ENV in env or env.get("GITHUB_WORKFLOW")==WORKFLOW or WORKFLOW_PATH in env.get("GITHUB_WORKFLOW_REF","")


def is_context(value):
    return type(value) is dict and (value.get("intent")==INTENT or value.get("schema") in (SCHEMA,BUILD_SCHEMA))


def checked(context):
    require(type(context) is dict and set(context)==BASE
            and context["schema"]==SCHEMA and context["intent"]==INTENT
            and context["target"]==TARGET and context["entrypoint"]==ENTRYPOINT
            and context["publicationAuthorized"] is False
            and context["runAttempt"]=="1" and matches(ID,context["runId"])
            and matches(SHA,context["overlaySha256"])
            and all(matches(OID,context[k]) for k in ("sourceCommit","sourceTree"))
            and context["features"]==resolve_product_policy(context["version"],INTENT).features,
            "combined-installed-context")


def admit(env,event,checkout,identity,overlay_raw,overlay_git):
    no_secret_env(env)
    source,tree=env.get("GITHUB_SHA"),env.get("PIXH_EXPECTED_TREE")
    exact={"GITHUB_ACTIONS":"true","CI":"true","RUNNER_ENVIRONMENT":"github-hosted",
           "GITHUB_REPOSITORY":REPO,"GITHUB_REPOSITORY_ID":str(REPO_ID),
           "GITHUB_ACTOR":OWNER,"GITHUB_ACTOR_ID":str(OWNER_ID),"GITHUB_TRIGGERING_ACTOR":OWNER,
           "GITHUB_EVENT_NAME":"push","GITHUB_REF":REF,"GITHUB_WORKFLOW":WORKFLOW,
           "GITHUB_WORKFLOW_REF":REPO+"/"+WORKFLOW_PATH+"@"+REF,
           "GITHUB_JOB":"build","GITHUB_RUN_ATTEMPT":"1","RUNNER_OS":"Windows",
           "RUNNER_ARCH":"X64","PIXH_TARGET_PLATFORM":TARGET,ENV:INTENT}
    require(all(env.get(k)==v for k,v in exact.items())
            and all(k not in env for k in OLD_ENV)
            and all(matches(OID,x) for x in (source,tree))
            and matches(ID,env.get("GITHUB_RUN_ID"))
            and env.get("PIXH_EXPECTED_SOURCE")==source==env.get("GITHUB_WORKFLOW_SHA"),
            "combined-installed-scope")
    require(type(event) is dict and event.get("ref")==REF and event.get("after")==source
            and event.get("deleted") is False and event.get("forced") is False
            and type(event.get("created")) is bool and "inputs" not in event
            and event.get("repository",{}).get("id")==REPO_ID and event["repository"].get("full_name")==REPO
            and event.get("sender",{}).get("id")==OWNER_ID and event["sender"].get("login")==OWNER
            and event.get("head_commit",{}).get("id")==source,
            "combined-installed-push")
    require(checkout=={"commit":source,"tree":tree,"trackedClean":True} and checkout["trackedClean"] is True
            and identity.get("repository")==REPO and identity.get("product")=="Pixh"
            and identity.get("appIdentifier")=="com.ojbkxc.pixh"
            and identity.get("artifactExtensions")==dict(ARTIFACT_EXTENSIONS)
            and identity.get("publication")=={"state":"disabled","updateEndpoint":None,"updaterPublicKey":None,"signingEnabled":False},
            "combined-installed-source")
    policy=resolve_product_policy(identity.get("version"),INTENT)
    _,overlay_sha=verified_overlay(policy,overlay_raw,overlay_git)
    result={"schema":SCHEMA,"intent":INTENT,"version":identity["version"],"sourceCommit":source,
            "sourceTree":tree,"target":TARGET,"runId":env["GITHUB_RUN_ID"],"runAttempt":"1",
            "features":policy.features,"overlaySha256":overlay_sha,"entrypoint":ENTRYPOINT,"publicationAuthorized":False}
    checked(result)
    return result


def build_record(context,baseline,native):
    checked(context)
    size,checksum=native
    require(type(size) is int and 0<size<=128*1024*1024 and matches(SHA,checksum)
            and matches(SHA,baseline) and baseline!=checksum,"combined-installed-build")
    return {**context,"schema":BUILD_SCHEMA,"baselineNativeSha256":baseline,"nativeBytes":size,"nativeSha256":checksum}
