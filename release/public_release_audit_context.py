"""Authoritative read-only current job identity for a separate public asset audit.

The release build and this audit are different runs and may be different source
commits. Only fixed nonsecret IDs enter the installer step; lookup failure
fails closed and never invents staging/publication authority.
"""
import json
import os
import re
from private_job_context import read_json, exact_job_url
from repo_identity import REPOSITORY, REPOSITORY_ID, same_repository

WORKFLOW = "Pixh public v1.0.1 install audit"
WORKFLOW_PATH = ".github/workflows/public-release-audit.yml"
INTENT = "verify-public-byte-install"
CONTEXT_ENV = "PIXH_PUBLIC_AUDIT_JOB_CONTEXT"
TOKEN_ENV = "PIXH_PUBLIC_AUDIT_LOOKUP_TOKEN"
HEX40 = re.compile(r"[0-9a-f]{40}")
POSITIVE = re.compile(r"[1-9][0-9]*")
HOSTS = {
    "linux-x64": ("Linux", "X64"),
    "windows-x64": ("Windows", "X64"),
    "macos-x64": ("macOS", "X64"),
    "macos-arm64": ("macOS", "ARM64"),
}


class PublicAuditContextError(ValueError):
    pass


def require(condition, code):
    if not condition:
        raise PublicAuditContextError(code)


def audit_environment(env, target):
    """Only the exact explicitly reviewed manual workflow on a hosted leaf."""
    require(target in HOSTS, "public-audit-target")
    host, arch = HOSTS[target]
    require(env.get("GITHUB_ACTIONS") == "true" and env.get("CI") == "true"
            and env.get("RUNNER_ENVIRONMENT") == "github-hosted"
            and same_repository(env.get("GITHUB_REPOSITORY"))
            and env.get("GITHUB_REPOSITORY_ID") == str(REPOSITORY_ID)
            and env.get("GITHUB_EVENT_NAME") == "workflow_dispatch"
            and env.get("GITHUB_JOB") == "audit"
            and env.get("GITHUB_WORKFLOW") == WORKFLOW
            and env.get("PIXH_PUBLIC_AUDIT_INTENT") == INTENT
            and env.get("PIXH_ALLOW_DISPOSABLE_SYSTEM_INSTALL") == "1"
            and env.get("PIXH_TARGET_PLATFORM") == target
            and env.get("RUNNER_OS") == host and env.get("RUNNER_ARCH") == arch,
            "public-audit-hosted-intent")
    commit = env.get("GITHUB_SHA", "")
    ref = env.get("GITHUB_REF", "")
    workflow_ref = env.get("GITHUB_WORKFLOW_REF", "")
    workflow_suffix = "/" + WORKFLOW_PATH + "@" + ref
    require(HEX40.fullmatch(commit)
            and env.get("PIXH_PUBLIC_AUDIT_EXPECTED_WORKFLOW_SHA") == commit
            and env.get("GITHUB_WORKFLOW_SHA") == commit
            and ref.startswith("refs/heads/") and len(ref) > len("refs/heads/")
            and workflow_ref.endswith(workflow_suffix)
            and same_repository(workflow_ref[:-len(workflow_suffix)]),
            "public-audit-reviewed-workflow")
    run_id, attempt = (env.get(k, "") for k in ("GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT"))
    require(POSITIVE.fullmatch(run_id) and POSITIVE.fullmatch(attempt), "public-audit-run-id")
    return commit, ref.removeprefix("refs/heads/"), run_id, attempt


def resolve_context(env, get_json):
    target = env.get("PIXH_TARGET_PLATFORM", "")
    commit, branch, run_id, attempt = audit_environment(env, target)
    runner = env.get("RUNNER_NAME", "")
    require(0 < len(runner) <= 256 and "\n" not in runner and "\r" not in runner,
            "public-audit-runner")
    root = f"/repos/{REPOSITORY}/actions/runs/{run_id}/attempts/{attempt}"
    run = get_json(root)
    require(type(run) is dict and type(run.get("id")) is int and str(run["id"]) == run_id
            and type(run.get("run_attempt")) is int and str(run["run_attempt"]) == attempt
            and run.get("head_sha") == commit and run.get("head_branch") == branch
            and run.get("event") == "workflow_dispatch"
            and run.get("name") == WORKFLOW and isinstance(run.get("path"), str)
            and run["path"].split("@", 1)[0] == WORKFLOW_PATH
            and run.get("status") in ("queued", "in_progress")
            and type(run.get("repository")) is dict
            and same_repository(run["repository"].get("full_name"))
            and type(run["repository"].get("id")) is int
            and run["repository"]["id"] == REPOSITORY_ID,
            "public-audit-run-binding")
    head = run.get("head_commit")
    require(type(head) is dict and head.get("id") == commit
            and isinstance(head.get("tree_id"), str) and HEX40.fullmatch(head["tree_id"]),
            "public-audit-run-tree")
    jobs = get_json(root + "/jobs?per_page=100")
    require(type(jobs) is dict and type(jobs.get("jobs")) is list
            and type(jobs.get("total_count")) is int
            and 0 < jobs["total_count"] == len(jobs["jobs"]) <= 100
            and all(type(j) is dict for j in jobs["jobs"]), "public-audit-job-list")
    matches = [j for j in jobs["jobs"] if j.get("name") == f"Audit public installer ({target})"]
    require(len(matches) == 1, "public-audit-job-ambiguous")
    job = matches[0]
    require(type(job.get("id")) is int and job["id"] > 0
            and type(job.get("run_id")) is int and str(job["run_id"]) == run_id
            and job.get("head_sha") == commit
            and ("run_attempt" not in job or
                 (type(job["run_attempt"]) is int and str(job["run_attempt"]) == attempt))
            and exact_job_url(job.get("url"), job["id"])
            and job.get("status") == "in_progress" and job.get("conclusion") is None
            and job.get("runner_name") == runner, "public-audit-job-binding")
    return {"auditCommit": commit, "auditTree": head["tree_id"], "runId": run_id,
            "runAttempt": attempt, "jobId": str(job["id"]), "target": target,
            "workflowPath": WORKFLOW_PATH}


def read_context(env, target):
    commit, _, run_id, attempt = audit_environment(env, target)
    raw = env.get(CONTEXT_ENV, "")
    require(isinstance(raw, str) and 0 < len(raw) <= 4096, "public-audit-context-missing")
    try:
        context = json.loads(raw)
    except (ValueError, UnicodeError, RecursionError):
        raise PublicAuditContextError("public-audit-context-invalid") from None
    require(type(context) is dict
            and set(context) == {"auditCommit", "auditTree", "runId", "runAttempt",
                                 "jobId", "target", "workflowPath"}
            and all(type(v) is str for v in context.values())
            and context["auditCommit"] == commit and HEX40.fullmatch(context["auditTree"])
            and context["runId"] == run_id and context["runAttempt"] == attempt
            and POSITIVE.fullmatch(context["jobId"]) and context["target"] == target
            and context["workflowPath"] == WORKFLOW_PATH, "public-audit-context-binding")
    return context


def main():
    # Run in a separate read-only step. No token enters the installer step.
    token = os.environ.get(TOKEN_ENV, "")
    try:
        require(0 < len(token) < 4096 and "\n" not in token and "\r" not in token,
                "public-audit-token-unavailable")
        context = resolve_context(os.environ, lambda path: read_json(path, token))
        raw = json.dumps(context, separators=(",", ":"))
        require(len(raw) <= 4096, "public-audit-context-limit")
        with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8", newline="\n") as f:
            f.write("context=" + raw + "\n")
    except PublicAuditContextError as exc:
        # Only fixed internal refusal labels, never token/API output.
        raise SystemExit(str(exc)) from None
    except Exception:
        raise SystemExit("public-audit-context-unavailable") from None
    print("Public asset audit job identity selected; no publication authority granted.")


if __name__ == "__main__":
    main()
