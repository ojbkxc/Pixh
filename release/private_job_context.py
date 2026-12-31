"""Read only GitHub job identity and pair in-process private installer receipts.

No artifact retention, signing, release operations, or publication. The REST
lookup runs in its own read-only workflow step; only a minimal nonsecret job
context enters the installer step. An unavailable lookup never invents an ID.
"""
import http.client
import json
import os
from pathlib import Path
import re
import urllib.error
import urllib.request

from repo_identity import REPOSITORY, REPOSITORY_ID, same_repository
API = "https://api.github.com"
WORKFLOW = "PIXH native build"
WORKFLOW_PATH = ".github/workflows/native.yml"
TARGETS = {"linux-x64", "windows-x64", "macos-x64", "macos-arm64"}
HEX40 = re.compile(r"[0-9a-f]{40}")
POSITIVE = re.compile(r"[1-9][0-9]*")
MAX_RESPONSE = 2 * 1024 * 1024
CONTEXT_ENV = "PIXH_PRIVATE_JOB_CONTEXT"


# Only these code-generated labels may appear in an unavailable diagnostic.
# Never forward API bodies, exception messages, URLs, headers, or environment values.
REFUSAL_CODES = {
    "job-context-path", "job-context-response", "job-context-response-limit",
    "job-context-runner", "job-context-identifiers", "job-context-run-id",
    "job-context-run-source", "job-context-run-workflow", "job-context-run-status",
    "job-context-tree", "job-context-job-list", "job-context-job-ambiguous",
    "job-context-job-binding", "job-context-job-status", "job-context-job-runner",
    "job-context-output-limit", "job-context-output", "job-context-token-unavailable",
}


class JobContextRefusal(ValueError):
    def __init__(self, code):
        self.code = code
        super().__init__(code)


def require(ok, code):
    if not ok:
        raise JobContextRefusal(code)


def reason_only(error):
    if isinstance(error, JobContextRefusal):
        return error.code if type(error.code) is str and error.code in REFUSAL_CODES else "job-context-validation"
    if isinstance(error, urllib.error.HTTPError):
        code = error.code
        return f"job-context-http-{code}" if type(code) is int and 100 <= code <= 599 else "job-context-http"
    if isinstance(error, json.JSONDecodeError):
        return "job-context-invalid-json"
    if isinstance(error, (OSError, urllib.error.URLError, http.client.HTTPException)):
        return "job-context-transport"
    if isinstance(error, (ValueError, TypeError, KeyError, AttributeError)):
        return "job-context-invalid-response"
    return "job-context-unexpected"


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def read_json(path, token):
    # The caller constructs paths from validated numeric IDs and a fixed repo.
    require(path.startswith("/repos/" + REPOSITORY + "/actions/runs/"),
            "job-context-path")
    opener = urllib.request.build_opener(NoRedirect())
    request = urllib.request.Request(API + path, headers={
        "Accept": "application/vnd.github+json",
        "Authorization": "Bearer " + token,
        "X-GitHub-Api-Version": "2022-11-28",
        "User-Agent": "Pixh-private-job-context",
    })
    with opener.open(request, timeout=12) as response:
        require(response.status == 200 and response.geturl() == API + path,
                "job-context-response")
        raw = response.read(MAX_RESPONSE + 1)
    require(len(raw) <= MAX_RESPONSE, "job-context-response-limit")
    return json.loads(raw)


def exact_job_url(value, job_id):
    prefix = f"{API}/repos/"
    suffix = f"/actions/jobs/{job_id}"
    return (isinstance(value, str) and value.startswith(prefix)
            and value.endswith(suffix)
            and same_repository(value[len(prefix):-len(suffix)]))


def lookup_context(env, get_json):
    """Select an exact running job in the authenticated run-attempt response."""
    require(env.get("GITHUB_ACTIONS") == "true" and env.get("CI") == "true"
            and env.get("RUNNER_ENVIRONMENT") == "github-hosted"
            and same_repository(env.get("GITHUB_REPOSITORY"))
            and env.get("GITHUB_JOB") == "native"
            and env.get("GITHUB_WORKFLOW") == WORKFLOW
            and env.get("GITHUB_REF", "").startswith("refs/heads/release-candidate/"),
            "job-context-runner")
    source, run_id, attempt = (env.get(k, "") for k in
                               ("GITHUB_SHA", "GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT"))
    target, runner = (env.get(k, "") for k in
                      ("PIXH_TARGET_PLATFORM", "RUNNER_NAME"))
    branch = env.get("GITHUB_REF", "").removeprefix("refs/heads/")
    require(HEX40.fullmatch(source) and POSITIVE.fullmatch(run_id)
            and POSITIVE.fullmatch(attempt) and target in TARGETS
            and 0 < len(runner) <= 256 and "\n" not in runner,
            "job-context-identifiers")
    root = f"/repos/{REPOSITORY}/actions/runs/{run_id}/attempts/{attempt}"
    run = get_json(root)
    require(type(run) is dict and type(run.get("id")) is int and str(run["id"]) == run_id
            and type(run.get("run_attempt")) is int and str(run["run_attempt"]) == attempt,
            "job-context-run-id")
    require(run.get("head_sha") == source and run.get("head_branch") == branch
            and isinstance(run.get("repository"), dict)
            and same_repository(run["repository"].get("full_name"))
            and type(run["repository"].get("id")) is int
            and run["repository"]["id"] == REPOSITORY_ID,
            "job-context-run-source")
    require(run.get("name") == WORKFLOW
            and isinstance(run.get("path"), str)
            and run["path"].split("@", 1)[0] == WORKFLOW_PATH,
            "job-context-run-workflow")
    # A matrix aggregate may be queued while a leaf job is already in_progress.
    # Observed on public run 52953752511 attempt 1. Only the unique exact running
    # leaf below establishes same-job identity; a queued leaf is never accepted.
    require(run.get("status") in ("queued", "in_progress"), "job-context-run-status")
    head = run.get("head_commit")
    require(type(head) is dict and head.get("id") == source
            and isinstance(head.get("tree_id"), str) and HEX40.fullmatch(head["tree_id"]),
            "job-context-tree")
    # The fixed matrix has four jobs. Never silently take one from a truncated
    # or unbounded result; refusal is preferable to identifying the wrong job.
    result = get_json(root + "/jobs?per_page=100")
    require(type(result) is dict and type(result.get("jobs")) is list
            and type(result.get("total_count")) is int
            and 0 < result["total_count"] == len(result["jobs"]) <= 100
            and all(type(j) is dict for j in result["jobs"]), "job-context-job-list")
    matches = [j for j in result["jobs"] if j.get("name") == f"Desktop compilation ({target})"]
    require(len(matches) == 1, "job-context-job-ambiguous")
    job = matches[0]
    require(type(job.get("id")) is int and job["id"] > 0
            and type(job.get("run_id")) is int and str(job["run_id"]) == run_id
            and job.get("head_sha") == source
            and ("run_attempt" not in job or
                 (type(job["run_attempt"]) is int and str(job["run_attempt"]) == attempt))
            and exact_job_url(job.get("url"), job["id"]),
            "job-context-job-binding")
    require(job.get("status") == "in_progress" and job.get("conclusion") is None,
            "job-context-job-status")
    require(job.get("runner_name") == runner, "job-context-job-runner")
    return {"sourceCommit": source, "sourceTree": head["tree_id"],
            "runId": run_id, "runAttempt": attempt, "jobId": str(job["id"]),
            "target": target}


def pair_after_system_install(identity, candidate_receipt, system_receipt,
                              artifact, *, source, tree, run_id, attempt,
                              target, notice_inventory, context_raw):
    """Called before private_candidate's TemporaryDirectory exits."""
    if not context_raw:
        return {"status": "same-job-private-install-pair-unavailable",
                "reason": "authoritative-job-lookup-unavailable",
                "sourceCommit": source, "sourceTree": tree, "runId": run_id,
                "runAttempt": attempt, "target": target, "stagingAuthorized": False,
                "publication": "disabled"}
    require(len(context_raw) <= 4096, "job-context-output-limit")
    context = json.loads(context_raw)
    require(type(context) is dict and isinstance(context.get("jobId"), str),
            "job-context-output")
    from staging_install_preflight import bind_installed_candidate
    bound = bind_installed_candidate(identity, candidate_receipt, system_receipt,
        Path(artifact), job_context=context, source=source,
        tree=tree, run_id=run_id, attempt=attempt, job_id=context["jobId"],
        target=target, notice_inventory=notice_inventory)
    return {"status": "same-job-private-install-pair-bound-not-authenticated",
            "binding": bound, "stagingAuthorized": False, "publication": "disabled"}


def main():
    # Never print response/error details or credentials in the workflow log.
    token = os.environ.get("PIXH_JOB_LOOKUP_TOKEN", "")
    try:
        require(0 < len(token) < 4096 and "\n" not in token and "\r" not in token,
                "job-context-token-unavailable")
        context = lookup_context(os.environ, lambda p: read_json(p, token))
    except Exception as error:
        # Lookup is optional evidence; any failure remains unavailable. Expose
        # only a fixed safe reason (or a bounded numerical HTTP status), never
        # the exception's message/trace, response body, or credential.
        print("Private same-job identity unavailable; reason=" + reason_only(error)
              + "; package evidence may still run.")
        return
    raw = json.dumps(context, separators=(",", ":"))
    require(len(raw) <= 4096, "job-context-output-limit")
    with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8", newline="\n") as output:
        output.write("context=" + raw + "\n")
    print("Private same-job identity selected; no artifact custody or authority granted.")


if __name__ == "__main__":
    main()
