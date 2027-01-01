"""Pure, fail-closed policy for a fresh v1.0.1 reset *candidate* only.

This module has no network client, credentials, subprocess, filesystem write,
release mutation or signing. Callers must independently authenticate the API
observations and checked-out Git bytes. Backup digests identify separately
verified archives; a matching digest input alone is NOT backup-byte proof.
"""
from __future__ import annotations

import hashlib
import json
import re

from audit_v102_public import OLD, old_expected, metadata_digest, asset_rows
from product_build_policy import resolve_product_policy, verified_overlay
from target_policy import ARTIFACT_EXTENSIONS, RUNNERS

REPO = "ojbkxc/Pixh"
REPO_ID = 1519224815
OWNER = "ojbkxc"
OWNER_ID = 48278853
INTENT = "new-reset-v1.0.1"
VERSION = "1.0.1"
TAG = "v" + VERSION
WORKFLOW = "Pixh fresh reset candidate verification"
WORKFLOW_PATH = ".github/workflows/reset-v101-candidate.yml"
SCHEMA_BASELINE = "pixh-reset-old-baseline-v1"
SCHEMA_ADMISSION = "pixh-reset-candidate-admission-v1"
OID = re.compile(r"[0-9a-f]{40}\Z")
SHA = re.compile(r"[0-9a-f]{64}\Z")
ID = re.compile(r"[1-9][0-9]{0,18}\Z")
MAX_PLAN = 32 * 1024
_TARGETS = tuple(ARTIFACT_EXTENSIONS)
# Independent public readback of release v1.0.2, run 53161433419.
_V102_ROWS = [["Pixh-1.0.2-linux-x64.deb",984683511,8931396,"1a4ea2c41e14ba5d5ae3c11538a81d078042c23b5a554108247ec2f077930497"],["Pixh-1.0.2-linux-x64.deb.sig",984683938,432,"0b43e828b68c17b9f7085051ac4cd016418959b06906514f38e532fca7ddc4c0"],["Pixh-1.0.2-macos-arm64.dmg",984684323,11099651,"a374b87443cf835c48d1e0c11783a2b8606cbbfe73c0529be8ecad2762daa6fa"],["Pixh-1.0.2-macos-arm64.dmg.sig",984684701,436,"1b22726b5491a67b9efdd3cb29b9f3fafc3137893e901ba406a72954fa978165"],["Pixh-1.0.2-macos-x64.dmg",984685013,11314261,"d3c3a54f61b162126ffab7a7cdb12d0a8c8e94e9465d812bfe5ace79694e7604"],["Pixh-1.0.2-macos-x64.dmg.sig",984685460,432,"49ba070e3e58a19c23d9ed72e8a9f225632fcf34b434ebe1566a00923906e7ec"],["Pixh-1.0.2-windows-x64.exe",984685770,4414273,"fdddb5cf35829ec03e6921c349359477f0bc417c193ccffc58f693b36ea04189"],["Pixh-1.0.2-windows-x64.exe.sig",984686168,436,"359e9c77a0ca1913025f1ed00cad5514999569afc5466535ccc3fe0a03e6383d"],["SHA256SUMS.txt",984686543,752,"33a0b63b83faac4e183dc356d59a06712d34d761030c38d476f9818736ff7f3a"]]
_OLD_V101 = {
    "tag": OLD["tag"], "releaseId": OLD["releaseId"],
    "tagObjectSha": OLD["tagObjectSha"], "sourceCommit": OLD["sourceCommit"],
    "sourceTree": OLD["sourceTree"], "targetCommitish": OLD["targetCommitish"],
    "publishedAt": OLD["publishedAt"],
    # Exact restored public raw metadata later independently read again.
    "metadataSha256": "9c3cdf58cbf02e70c1ed7f91bafe2ffb61c21b842a51fb61f6aff968996d7665",
    "assets": old_expected(),
    "backupArchiveSha256": "815b9ee182c5288aaf8cce3562d7691311a0033568f0e9e8b0fe8713ac9daa88",
    "backupManifestSha256": "df264bfcc7752ef110930bc6a0ee6ef6d374b160b0f9a4b04c645ad448d34dbf",
}
_OLD_V102 = {
    "tag": "v1.0.2", "releaseId": 506660190,
    "tagObjectSha": "4d3396b4ed1b313bd1240617239693f0220728a7",
    "sourceCommit": "fb41d22539c6903c8b63abaeedffe212bdd9d257",
    "sourceTree": "eacee6e6711f8f1704ad0ab458bfb6fda39be8c4",
    "targetCommitish": "fb41d22539c6903c8b63abaeedffe212bdd9d257",
    "publishedAt": "2027-01-01T16:25:58Z",
    "metadataSha256": "ad98d91f4f4267a4734b99eb2e10a75f1146d8cd707c1921aa8dcce23da7be64",
    "assets": {name: {"id": aid, "bytes": size, "sha256": digest}
               for name, aid, size, digest in _V102_ROWS},
    "backupArchiveSha256": "13bbafb1d5cf3ed8e37790047bac5fee0554d32b543ed3811930186df0f62a7c",
    "backupManifestSha256": "373691cdca73391b0c8187e9e8157a56afb5aed50cf6b3c033ec3372f2a70d8a",
}


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def canonical(row):
    return (json.dumps(row, sort_keys=True, separators=(",", ":"),
                       ensure_ascii=True, allow_nan=False) + "\n").encode("ascii")


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def unique(pairs):
    out = {}
    for key, value in pairs:
        require(key not in out, "reset-duplicate-key")
        out[key] = value
    return out


def strict_plan(raw):
    require(type(raw) is bytes and 0 < len(raw) <= MAX_PLAN, "reset-plan-size")
    try:
        row = json.loads(raw.decode("utf-8"), object_pairs_hook=unique)
    except (UnicodeError, RecursionError) as exc:
        raise ValueError("reset-plan-json") from exc
    require(type(row) is dict and raw == canonical(row), "reset-plan-canonical")
    return row


def pinned_baseline():
    # Fresh independent records; callers cannot mutate module-level policy.
    return json.loads(canonical({
        "schema": SCHEMA_BASELINE, "repository": REPO, "repositoryId": REPO_ID,
        "releases": [_OLD_V101, _OLD_V102],
    }))


def validate_baseline(raw, expected_sha):
    require(type(expected_sha) is str and SHA.fullmatch(expected_sha)
            and type(raw) is bytes and len(raw) <= MAX_PLAN
            and sha(raw) == expected_sha, "reset-baseline-digest")
    plan = strict_plan(raw)
    require(raw == canonical(pinned_baseline()), "reset-baseline-pin")
    return plan


def matches(pattern, value):
    return type(value) is str and pattern.fullmatch(value) is not None


def no_secret_env(env):
    forbidden = {"PIXH_PUBLICATION_WRITE_TOKEN", "PIXH_ACTIONS_READ_TOKEN",
                 "PIXH_HANDOFF_AGE_IDENTITY", "PIXH_PUBLISH_AGE_IDENTITY",
                 "PIXH_RESET_READ_TOKEN", "PIXH_RESET_COLLECT_READ_TOKEN",
                 "GITHUB_TOKEN", "GH_TOKEN", "ACTIONS_ID_TOKEN_REQUEST_TOKEN",
                 "WINDOWS_CERTIFICATE", "WINDOWS_CERTIFICATE_PASSWORD"}
    require(not any(k.upper() in forbidden or k.upper().startswith(("TAURI_SIGNING_", "APPLE_"))
                    for k in env), "reset-candidate-secret-scope")


def candidate_context(env, event, checkout, identity, overlay_raw, overlay_git,
                      baseline_raw):
    """Pure post-checkout admission for verify/build; no approval is issued.

    checkout is independently measured HEAD/tree/clean-tracked state. Event is
    the real workflow_dispatch file. The caller strips all credential env
    before invoking this pure guard; API read token lives only in adapter.
    """
    no_secret_env(env)
    source, tree = env.get("PIXH_EXPECTED_SOURCE"), env.get("PIXH_EXPECTED_TREE")
    rid, attempt = env.get("GITHUB_RUN_ID"), env.get("GITHUB_RUN_ATTEMPT")
    require(env.get("GITHUB_ACTIONS") == "true" and env.get("CI") == "true"
            and env.get("RUNNER_ENVIRONMENT") == "github-hosted"
            and env.get("GITHUB_REPOSITORY") == REPO
            and env.get("GITHUB_REPOSITORY_ID") == str(REPO_ID)
            and env.get("GITHUB_EVENT_NAME") == "workflow_dispatch"
            and env.get("GITHUB_REF") == "refs/heads/main"
            and env.get("GITHUB_WORKFLOW") == WORKFLOW
            and env.get("GITHUB_WORKFLOW_REF") == REPO + "/" + WORKFLOW_PATH + "@refs/heads/main"
            and env.get("GITHUB_JOB") in ("verify", "build")
            and env.get("GITHUB_ACTOR") == OWNER and env.get("GITHUB_ACTOR_ID") == str(OWNER_ID)
            and env.get("GITHUB_TRIGGERING_ACTOR") == OWNER
            and env.get("PIXH_RESET_INTENT") == INTENT
            and matches(OID, source) and matches(OID, tree)
            and env.get("GITHUB_SHA") == env.get("GITHUB_WORKFLOW_SHA") == source
            and matches(ID, rid) and matches(ID, attempt)
            and (env["GITHUB_JOB"] != "verify" or attempt == "1"),
            "reset-candidate-hosted-context")
    inputs = event.get("inputs") if type(event) is dict else None
    require(type(inputs) is dict and set(inputs) == {
        "intent", "source_commit", "source_tree", "tag", "targets",
        "baseline_sha256", "handoff_recipient_sha256",
    }, "reset-candidate-dispatch-shape")
    require(inputs["intent"] == INTENT and inputs["source_commit"] == source
            and inputs["source_tree"] == tree and inputs["tag"] == TAG
            and inputs["targets"] == "all" and matches(SHA, inputs["handoff_recipient_sha256"])
            and inputs["baseline_sha256"] == env.get("PIXH_RESET_BASELINE_SHA256")
            and inputs["handoff_recipient_sha256"] == env.get("PIXH_HANDOFF_RECIPIENT_SHA256"),
            "reset-candidate-dispatch")
    baseline = validate_baseline(baseline_raw, inputs["baseline_sha256"])
    require(type(checkout) is dict and checkout == {"commit": source, "tree": tree, "trackedClean": True}
            and checkout["trackedClean"] is True,
            "reset-candidate-checkout")
    require(source not in {r["sourceCommit"] for r in baseline["releases"]},
            "reset-candidate-reuses-old-source")
    require(type(identity) is dict and identity.get("repository") == REPO
            and identity.get("version") == VERSION and identity.get("product") == "Pixh"
            and identity.get("appIdentifier") == "com.ojbkxc.pixh"
            and identity.get("publication") == {
                "state": "disabled", "updateEndpoint": None,
                "updaterPublicKey": None, "signingEnabled": False,
            } and identity.get("artifactExtensions") == dict(ARTIFACT_EXTENSIONS),
            "reset-candidate-product-identity")
    policy = resolve_product_policy(VERSION, INTENT)
    _, overlay_sha = verified_overlay(policy, overlay_raw, overlay_git)
    target = env.get("PIXH_TARGET_PLATFORM")
    if env["GITHUB_JOB"] == "verify":
        require(target is None and (env.get("RUNNER_OS"), env.get("RUNNER_ARCH")) ==
                ("Linux", "X64"), "reset-candidate-verify-host")
    else:
        require(target in RUNNERS and env.get("RUNNER_OS") == {
                    "linux-x64": "Linux", "windows-x64": "Windows",
                    "macos-x64": "macOS", "macos-arm64": "macOS",
                }[target] and env.get("RUNNER_ARCH") == RUNNERS[target][1],
                "reset-candidate-build-host")
    return {"schema": SCHEMA_ADMISSION, "intent": INTENT, "version": VERSION,
            "sourceCommit": source, "sourceTree": tree, "overlaySha256": overlay_sha,
            "runId": rid, "runAttempt": attempt, "target": target,
            "baselineSha256": inputs["baseline_sha256"],
            "recipientSha256": inputs["handoff_recipient_sha256"],
            "features": policy.features, "productReceipt": policy.receipt,
            "publicationAuthorized": False, "backupBytesVerifiedHere": False}


def live_baseline(api, baseline):
    """Read exact old releases through an independently authenticated GET adapter.

    The adapter must use bounded no-redirect API GETs and validate pagination.
    A caller-provided synthetic response is not proof of a real remote read.
    """
    require(baseline == pinned_baseline(), "reset-baseline-pin")
    repo = api.get("")
    require(type(repo) is dict and type(repo.get("id")) is int and repo["id"] == REPO_ID
            and repo.get("full_name") == REPO and repo.get("private") is False
            and repo.get("visibility") == "public" and repo.get("archived") is False
            and repo.get("owner", {}).get("id") == OWNER_ID
            and repo["owner"].get("login") == OWNER, "reset-baseline-repository")
    observed = []
    for record in baseline["releases"]:
        tag = record["tag"]
        ref = api.get("/git/ref/tags/" + tag)
        require(ref.get("ref") == "refs/tags/" + tag
                and ref.get("object", {}).get("type") == "tag"
                and ref["object"].get("sha") == record["tagObjectSha"], "reset-baseline-tag-ref")
        annotated = api.get("/git/tags/" + record["tagObjectSha"])
        require(annotated.get("sha") == record["tagObjectSha"] and annotated.get("tag") == tag
                and annotated.get("object", {}).get("type") == "commit"
                and annotated["object"].get("sha") == record["sourceCommit"],
                "reset-baseline-tag-object")
        commit = api.get("/git/commits/" + record["sourceCommit"])
        require(commit.get("sha") == record["sourceCommit"]
                and commit.get("tree", {}).get("sha") == record["sourceTree"],
                "reset-baseline-commit-tree")
        views = (api.get("/releases/tags/" + tag),
                 api.get("/releases/" + str(record["releaseId"])))
        for view in views:
            require(type(view) is dict and type(view.get("id")) is int
                    and view["id"] == record["releaseId"] and view.get("tag_name") == tag
                    and view.get("target_commitish") == record["targetCommitish"]
                    and view.get("draft") is False and view.get("prerelease") is False
                    and view.get("immutable") is False
                    and view.get("published_at") == record["publishedAt"]
                    and metadata_digest(view) == record["metadataSha256"],
                    "reset-baseline-release-metadata")
            asset_rows(view.get("assets"), record["assets"], tag)
        separate_rows = api.get("/releases/" + str(record["releaseId"]) +
                                "/assets?per_page=100&page=1", list_response=True)
        asset_rows(separate_rows, record["assets"], tag)
        observed.append({"tag": tag, "releaseId": record["releaseId"],
                         "tagObjectSha": record["tagObjectSha"],
                         "metadataSha256": record["metadataSha256"],
                         "assetCount": len(record["assets"])})
    return {"schema": "pixh-reset-old-baseline-observation-v1",
            "baselineSha256": sha(canonical(baseline)), "releases": observed,
            "backupBytesVerifiedHere": False, "publicationAuthorized": False}


def verify_source_snapshot(context, repo_main, source_commit, *, compare=None,
                           main_readback=None):
    """Initial verify requires exact main; later build permits proved descendant.

    Compare must come from GET /compare/{source}...{observed-main-oid};
    main_readback must be a fresh observation of the same exact ref.
    This does not prove there has never been a force-push in history.
    """
    source, tree = context["sourceCommit"], context["sourceTree"]
    require(source_commit.get("sha") == source and source_commit.get("tree", {}).get("sha") == tree,
            "reset-candidate-remote-tree")
    def main_oid(ref):
        require(ref.get("ref") == "refs/heads/main"
                and ref.get("object", {}).get("type") == "commit"
                and matches(OID, ref["object"].get("sha")), "reset-candidate-main-ref")
        return ref["object"]["sha"]
    tip = main_oid(repo_main)
    if tip == source:
        require(compare is None, "reset-candidate-unexpected-compare")
    else:
        require(context["target"] is not None and type(compare) is dict
                and compare.get("base_commit", {}).get("sha") == source
                and compare.get("merge_base_commit", {}).get("sha") == source
                and compare.get("status") == "ahead"
                and type(compare.get("behind_by")) is int and compare["behind_by"] == 0
                and type(compare.get("ahead_by")) is int and compare["ahead_by"] > 0,
                "reset-candidate-main-not-descendant")
        # A trusted compare adapter must pin the requested head OID as well.
        require(type(compare.get("commits")) is list and bool(compare["commits"])
                and compare["commits"][-1].get("sha") == tip
                and type(compare.get("total_commits")) is int
                and compare["total_commits"] == compare["ahead_by"] == len(compare["commits"]),
                "reset-candidate-compare-incomplete")
    require(main_readback is not None and main_oid(main_readback) == tip,
            "reset-candidate-main-moved-during-read")
    return {"sourceCommit": source, "sourceTree": tree, "observedMain": tip,
            "publicationAuthorized": False}
