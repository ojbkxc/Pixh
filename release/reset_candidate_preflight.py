"""Read-only exact reset source and old release preflight. No release mutator."""
from __future__ import annotations

import os
from pathlib import Path
import re
import sys
import urllib.error
import urllib.request

from private_product_build import reset_product_admission
from private_candidate import ROOT, command
from reset_candidate_policy import (REPO, REPO_ID, OWNER, OWNER_ID, WORKFLOW,
    WORKFLOW_PATH, INTENT, pinned_baseline, live_baseline, verify_source_snapshot,
    no_secret_env, canonical, matches, require, OID, ID)
from actions_ciphertext_intake import NoRedirect, strict_json
from reset_candidate_selection import (VERIFY_JOB, verify_job, require_steps, bounded_list)

API="https://api.github.com/repos/"+REPO
MAX_JSON=2*1024*1024
ADMISSION_MARKER="PIXH_RESET_ADMISSION_V1 "
BASELINE_MARKER="PIXH_RESET_BASELINE_V1 "


def allowed_paths(ctx):
    """Exact repository metadata and the two preserved release snapshots."""
    source,rid=ctx["sourceCommit"],ctx["runId"]
    require(matches(OID,source) and matches(ID,rid),"reset-read-context")
    paths={"","/git/ref/heads/main","/git/commits/"+source,
           "/actions/runs/"+rid,"/actions/runs/"+rid+"/attempts/1/jobs?per_page=100"}
    for record in pinned_baseline()["releases"]:
        tag=record["tag"];release_id=str(record["releaseId"])
        paths.update({"/git/ref/tags/"+tag,"/git/tags/"+record["tagObjectSha"],
                      "/git/commits/"+record["sourceCommit"],"/releases/tags/"+tag,
                      "/releases/"+release_id,"/releases/"+release_id+"/assets?per_page=100&page=1"})
    return paths


class ResetRead:
    """GET only, fixed GitHub API scope, bounded JSON, no redirects or proxy."""
    def __init__(self,token,ctx):
        require(type(token) is str and 1<=len(token)<=4096 and
                all(33<=ord(c)<=126 for c in token),"reset-read-token")
        self._token=token
        self._paths=allowed_paths(ctx)
        self._source=ctx["sourceCommit"]
        self._opener=urllib.request.build_opener(urllib.request.ProxyHandler({}),NoRedirect())

    def get(self,path,*,list_response=False):
        compare=(type(path) is str and re.fullmatch(r"/compare/"+self._source+r"\.\.\.[0-9a-f]{40}",path))
        require(type(path) is str and (path in self._paths or compare),"reset-read-path")
        req=urllib.request.Request(API+path,method="GET",headers={
            "Authorization":"Bearer "+self._token,"Accept":"application/vnd.github+json",
            "X-GitHub-Api-Version":"2026-03-10","User-Agent":"Pixh-reset-candidate-read",
            "Cache-Control":"no-cache, no-store","Pragma":"no-cache"})
        try:r=self._opener.open(req,timeout=30)
        except (urllib.error.URLError,TimeoutError,OSError) as err:
            if isinstance(err,urllib.error.HTTPError):err.close()
            raise ValueError("reset-read-unavailable") from None
        with r:
            require(r.status==200 and r.geturl()==API+path,"reset-read-http")
            raw=r.read(MAX_JSON+1)
            require(len(raw)<=MAX_JSON and 'rel="next"' not in r.headers.get("Link",""),
                    "reset-read-incomplete")
        value=strict_json(raw)
        require(type(value) is (list if list_response else dict),"reset-read-shape")
        return value


def observed_hosted_run(api,ctx):
    run=api.get("/actions/runs/"+ctx["runId"])
    require(type(run) is dict and type(run.get("id")) is int and run["id"]==int(ctx["runId"])
            and type(run.get("run_attempt")) is int and run["run_attempt"]==int(ctx["runAttempt"])
            and run.get("name")==WORKFLOW and run.get("path")==WORKFLOW_PATH
            and run.get("event")=="workflow_dispatch" and run.get("head_branch")=="main"
            and run.get("head_sha")==ctx["sourceCommit"] and run.get("status") in ("queued","in_progress")
            and run.get("conclusion") is None,"reset-read-run")
    for k in ("actor","triggering_actor"):
        require(run.get(k,{}).get("id")==OWNER_ID and run[k].get("login")==OWNER,"reset-read-owner")
    for k in ("repository","head_repository"):
        require(run.get(k,{}).get("id")==REPO_ID and run[k].get("full_name")==REPO,"reset-read-repo")
    if ctx["target"] is not None:
        jobs=bounded_list(api.get("/actions/runs/"+ctx["runId"]+"/attempts/1/jobs?per_page=100"),"jobs")
        found=[j for j in jobs if j.get("name")==VERIFY_JOB]
        require(len(found)==1,"reset-read-initial-verify")
        verify_job(found[0],ctx,1,VERIFY_JOB,"ubuntu-24.04")
        require_steps(found[0],("Evaluate exact owner reset candidate intent",
                               "Validate exact source and preserved old release baseline",
                               "Run release and workspace verification"))


def preflight(api,ctx):
    observed_hosted_run(api,ctx)
    base=live_baseline(api,pinned_baseline())
    require(base["baselineSha256"]==ctx["baselineSha256"],"reset-read-baseline")
    ref=api.get("/git/ref/heads/main")
    commit=api.get("/git/commits/"+ctx["sourceCommit"])
    tip=ref.get("object",{}).get("sha")
    require(matches(OID,tip),"reset-read-main")
    compare=None
    if tip!=ctx["sourceCommit"]:
        require(ctx["target"] is not None,"reset-read-initial-main-moved")
        compare=api.get("/compare/"+ctx["sourceCommit"]+"..."+tip)
    source=verify_source_snapshot(ctx,ref,commit,compare=compare,
                                 main_readback=api.get("/git/ref/heads/main"))
    # Before the later protected proof/cutover a new exact baseline check is
    # mandatory. This is a read-only candidate preflight, not a reservation.
    observed_hosted_run(api,ctx)
    return {"schema":"pixh-reset-candidate-preflight-v1","admission":ctx,
            "baseline":base,"source":source,"publicationAuthorized":False}


def local_admission(root=ROOT):
    source=command("git","rev-parse","HEAD",cwd=root).decode().strip()
    tree=command("git","rev-parse","HEAD^{tree}",cwd=root).decode().strip()
    require(not command("git","status","--porcelain","--untracked-files=no",cwd=root),
            "reset-read-dirty-source")
    return reset_product_admission(root,source,tree,command_fn=command,allow_verify=True)


def main():
    try:
        token=os.environ.pop("PIXH_RESET_READ_TOKEN","")
        no_secret_env(os.environ)
        ctx=local_admission()
        proof=preflight(ResetRead(token,ctx),ctx)
        # Initial verify marker is retrieved only from that exact step log.
        if ctx["target"] is None:print(ADMISSION_MARKER+canonical(ctx).decode("ascii").rstrip("\n"),flush=True)
        print(BASELINE_MARKER+canonical(proof).decode("ascii").rstrip("\n"),flush=True)
    except Exception:
        print("Reset candidate preflight refused.",file=sys.stderr)
        return 1
    return 0


if __name__=="__main__":
    sys.exit(main())
