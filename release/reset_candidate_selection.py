"""Pure reset-candidate provenance selection, not an Actions client.

Every observation must come from the authenticated *attempt-specific* API and
exact successful producer job's required step logs. The caller must separately
download/verify ZIP bytes and decrypt/revalidate all inner product/install
receipts. This module never signs, publishes, authorizes or adopts an existing
release, and does not infer an attempt from an artifact name.
"""
from datetime import datetime, timezone
import re

from reset_candidate_policy import (REPO, REPO_ID, OWNER, OWNER_ID, INTENT,
    VERSION, WORKFLOW, WORKFLOW_PATH, SCHEMA_ADMISSION, ID, SHA, OID,
    canonical, sha, matches, require, pinned_baseline)
from target_policy import RUNNERS, ARTIFACT_EXTENSIONS
from product_build_policy import resolve_product_policy

SCHEMA = "pixh-reset-candidate-selection-v1"
ENVELOPE = "pixh-reset-encrypted-target-v1"
ARTIFACT = "pixh-reset-encrypted-artifact-v1"
VERIFY_JOB = "Verify exact reset source and preserved old releases"
BUILD_STEPS = (
    "Verify native host architecture and source",
    "Compile and test exact native team product",
    "Build and verify unsigned installer",
    "Recheck exact preserved old releases after native work",
    "Encrypt verified reset installer handoff",
    "Upload encrypted target only",
    "Record reset ciphertext artifact identity",
)
# Native encryption pins, versions and envelope limits come from the
# already reviewed source helpers, not from a producer receipt.
from hosted_encrypted_target import PIN as NATIVE_AGE_PINS
from encrypted_handoff import AGE_VERSION, MAX_TARGET
from actions_ciphertext_intake import MAX_CIPHER, MAX_ARCHIVE

AGE_PINS = {target: row[4] for target,row in NATIVE_AGE_PINS.items()}
API = "https://api.github.com/repos/" + REPO
UTC_TIMESTAMP = re.compile(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ\Z")


def positive(n):
    return type(n) is int and 0 < n < 10**19


def bounded_list(obj, key):
    rows = obj.get(key) if type(obj) is dict else None
    require(type(rows) is list and type(obj.get("total_count")) is int
            and obj["total_count"] == len(rows) <= 100
            and all(type(row) is dict and positive(row.get("id")) for row in rows)
            and len({row["id"] for row in rows}) == len(rows), "reset-selection-api-list")
    return rows


def verify_run(run, ctx, attempt):
    require(type(run) is dict and type(run.get("id")) is int and run["id"] == int(ctx["runId"])
            and type(run.get("run_attempt")) is int and run["run_attempt"] == attempt
            and run.get("head_branch") == "main" and run.get("head_sha") == ctx["sourceCommit"]
            and run.get("event") == "workflow_dispatch" and run.get("name") == WORKFLOW
            and run.get("path") == WORKFLOW_PATH and run.get("status") == "completed"
            and run.get("conclusion") in ("success", "failure", "cancelled", "timed_out"),
            "reset-selection-run")
    for role in ("actor", "triggering_actor"):
        require(type(run.get(role)) is dict and run[role].get("id") == OWNER_ID
                and run[role].get("login") == OWNER, "reset-selection-actor")
    for key in ("repository", "head_repository"):
        require(type(run.get(key)) is dict and run[key].get("id") == REPO_ID
                and run[key].get("full_name") == REPO, "reset-selection-repository")


def verify_job(job, ctx, attempt, name, runner):
    require(job.get("name") == name and job.get("run_id") == int(ctx["runId"])
            and (("run_attempt" not in job) or (type(job["run_attempt"]) is int and job["run_attempt"] == attempt))
            and job.get("head_sha") == ctx["sourceCommit"] and job.get("head_branch") == "main"
            and job.get("workflow_name") == WORKFLOW and job.get("status") == "completed"
            and job.get("conclusion") == "success" and type(job.get("labels")) is list
            and runner in job["labels"] and "self-hosted" not in job["labels"],
            "reset-selection-job")


def require_steps(job, names):
    steps = job.get("steps")
    require(type(steps) is list and all(type(s) is dict and positive(s.get("number")) for s in steps)
            and len({s["number"] for s in steps}) == len(steps), "reset-selection-step-shape")
    numbers = []
    for name in names:
        found = [s for s in steps if s.get("name") == name]
        require(len(found) == 1 and found[0].get("status") == "completed"
                and found[0].get("conclusion") == "success", "reset-selection-step")
        numbers.append(found[0]["number"])
    require(numbers == sorted(set(numbers)), "reset-selection-step-order")
    return numbers


def envelope_base(ctx,target,attempt):
    base = {k: ctx[k] for k in ("sourceCommit", "sourceTree", "overlaySha256",
                               "runId", "baselineSha256", "recipientSha256", "features")}
    base.update(intent=INTENT, version=VERSION, runAttempt=str(attempt),
                target=target)
    return base


def validate_envelope(env,ctx,target,attempt):
    base=envelope_base(ctx,target,attempt)
    require(type(env) is dict and set(env) == {*base, "schema", "asset", "assetBytes",
            "assetSha256", "nativeSha256", "stageReceiptSha256", "handoffSha256",
            "ciphertext", "ciphertextBytes", "ciphertextSha256", "ageVersion",
            "ageSha256", "publicationAuthorized"}
            and all(env[k] == v for k,v in base.items()) and env["schema"] == ENVELOPE
            and env["asset"] == f"Pixh-{VERSION}-{target}.{ARTIFACT_EXTENSIONS[target]}"
            and env["ciphertext"] == target+".age"
            and all(matches(SHA,env[k]) for k in ("assetSha256","nativeSha256","stageReceiptSha256",
                                                  "handoffSha256","ciphertextSha256"))
            and positive(env["assetBytes"]) and env["assetBytes"] <= MAX_TARGET
            and positive(env["ciphertextBytes"]) and env["assetBytes"] < env["ciphertextBytes"] <= MAX_CIPHER
            and env["ageVersion"] == AGE_VERSION and env["ageSha256"] == AGE_PINS[target]
            and env["publicationAuthorized"] is False, "reset-selection-envelope")
    return base


def validate_artifact_record(record,env,ctx,target,attempt):
    base=validate_envelope(env,ctx,target,attempt)
    envelope_sha = sha(canonical(env))
    name = f"pixh-reset-encrypted-v{VERSION}-{ctx['runId']}-{attempt}-{target}"
    require(type(record) is dict and set(record) == {*base,"schema","artifactName","artifactId",
                                                     "artifactSha256","envelopeSha256"}
            and all(record[k] == v for k,v in base.items())
            and record["schema"] == ARTIFACT and record["artifactName"] == name
            and positive(record["artifactId"]) and matches(SHA,record["artifactSha256"])
            and record["envelopeSha256"] == envelope_sha, "reset-selection-log-binding")
    return envelope_sha,name


def selected_target(ctx, target, obs, now):
    """Validate one explicitly selected prior build, without network or bytes.

    obs attemptRun and attemptJobs must be the results of GET
    /actions/runs/{runId}/attempts/{attempt} and .../jobs respectively.
    Envelope/artifact markers are exact canonical successful step log objects,
    fetched by the returned exact job ID and corresponding step number.
    """
    require(type(obs) is dict and set(obs) == {
        "attempt", "attemptRun", "attemptJobs", "jobId", "envelope",
        "artifactRecord", "artifact",
    }, "reset-selection-observation")
    attempt, job_id = obs["attempt"], obs["jobId"]
    require(positive(attempt) and attempt <= 30 and positive(job_id), "reset-selection-id")
    verify_run(obs["attemptRun"], ctx, attempt)
    name = "Verify reset installer (" + target + ")"
    jobs = bounded_list(obs["attemptJobs"], "jobs")
    found = [j for j in jobs if j.get("name") == name]
    require(len(found) == 1 and found[0]["id"] == job_id, "reset-selection-attempt-membership")
    job = found[0]
    verify_job(job, ctx, attempt, name, RUNNERS[target][0])
    steps = require_steps(job, BUILD_STEPS)

    env=obs["envelope"];record=obs["artifactRecord"]
    envelope_sha,name=validate_artifact_record(record,env,ctx,target,attempt)
    a = obs["artifact"]; aid = record["artifactId"]
    require(type(a) is dict and type(a.get("id")) is int and a["id"] == aid
            and a.get("name") == name and a.get("digest") == "sha256:"+record["artifactSha256"]
            and positive(a.get("size_in_bytes")) and a["size_in_bytes"] <= MAX_ARCHIVE
            and a.get("expired") is False
            and a.get("archive_download_url") == API+f"/actions/artifacts/{aid}/zip",
            "reset-selection-artifact-api")
    run = a.get("workflow_run")
    require(type(run) is dict and type(run.get("id")) is int and run["id"] == int(ctx["runId"])
            and run.get("repository_id") == REPO_ID and run.get("head_repository_id") == REPO_ID
            and run.get("head_branch") == "main" and run.get("head_sha") == ctx["sourceCommit"],
            "reset-selection-artifact-source")
    expires = a.get("expires_at")
    require(type(expires) is str and UTC_TIMESTAMP.fullmatch(expires)
            and datetime.strptime(expires,"%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=timezone.utc) > now,
            "reset-selection-expired")
    return {"target":target,"runAttempt":str(attempt),"jobId":job_id,
            "envelopeStep":steps[-3],"recordStep":steps[-1],"artifactId":aid,
            "artifactName":name,"artifactBytes":a["size_in_bytes"],
            "artifactSha256":record["artifactSha256"],"envelopeSha256":envelope_sha,
            "handoffSha256":env["handoffSha256"],"stageReceiptSha256":env["stageReceiptSha256"],
            "assetSha256":env["assetSha256"],"assetBytes":env["assetBytes"],
            "nativeSha256":env["nativeSha256"],"ciphertextSha256":env["ciphertextSha256"],
            "ciphertextBytes":env["ciphertextBytes"],"ageSha256":env["ageSha256"],
            "expiresAt":expires}


def selection(ctx, initial_attempt, initial_jobs, observations, now):
    """Freeze canonical selected provenance for a *later* independent approval.

    No public release, download, crypto or backup proof is conferred. A live
    collector must independently re-authenticate API/log observations before &
    after byte transfers and compare this exact canonical manifest digest with
    the reviewed selection. Only these four explicit artifact IDs are selected.
    """
    policy = resolve_product_policy(VERSION, INTENT)
    require(type(ctx) is dict and ctx.get("schema") == SCHEMA_ADMISSION
            and ctx.get("target") is None and ctx.get("runAttempt") == "1"
            and ctx.get("intent") == INTENT and ctx.get("version") == VERSION
            and ctx.get("features") == policy.features
            and ctx.get("productReceipt") == policy.receipt
            and ctx.get("publicationAuthorized") is False
            and matches(ID,ctx.get("runId"))
            and all(matches(OID,ctx.get(k)) for k in ("sourceCommit","sourceTree"))
            and all(matches(SHA,ctx.get(k)) for k in ("overlaySha256","baselineSha256","recipientSha256"))
            and ctx["baselineSha256"] == sha(canonical(pinned_baseline()))
            and type(now) is datetime and now.tzinfo is timezone.utc
            and type(observations) is dict and set(observations) == set(RUNNERS),
            "reset-selection-admission")
    verify_run(initial_attempt,ctx,1)
    rows = bounded_list(initial_jobs,"jobs")
    initial = [j for j in rows if j.get("name") == VERIFY_JOB]
    require(len(initial) == 1,"reset-selection-initial-verify")
    verify_job(initial[0],ctx,1,VERIFY_JOB,"ubuntu-24.04")
    require_steps(initial[0],("Evaluate exact owner reset candidate intent",
                             "Validate exact source and preserved old release baseline",
                             "Run release and workspace verification"))
    targets = [selected_target(ctx,t,observations[t],now) for t in sorted(RUNNERS)]
    require(len({r["jobId"] for r in targets}) == len(targets)
            and initial[0]["id"] not in {r["jobId"] for r in targets}
            and len({r["artifactId"] for r in targets}) == len(targets)
            and len({r["handoffSha256"] for r in targets}) == len(targets),
            "reset-selection-duplicate")
    result={"schema":SCHEMA,"repositoryId":REPO_ID,"workflow":WORKFLOW_PATH,
            **{k:ctx[k] for k in ("sourceCommit","sourceTree","overlaySha256","runId",
                                  "baselineSha256","recipientSha256","intent","version","features")},
            "initialVerifyJobId":initial[0]["id"],"targets":targets,
            "ciphertextBytesVerifiedHere":False,"publicationAuthorized":False}
    return canonical(result)
