"""Protected, create-only Pixh v1.0.4 publisher. Never touches v1.0.1, v1.0.2 or v1.0.3.

The only writes are creating the absent new tag, creating its new draft,
uploading exactly nine approved bytes to that draft, and one publish PATCH.
Unknown outcomes stop; no automatic retry, deletion, overwrite or rollback.
"""
from __future__ import annotations
import argparse
from dataclasses import dataclass
import hashlib
import os
from pathlib import Path
import re
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

from actions_ciphertext_intake import canonical, strict_json, NoRedirect, exact_list
from sign_verified_candidate import read_small, digest, MAX_ASSET

REPO="ojbkxc/Pixh"
REPO_ID=1519224815
OWNER_ID=48278853
TAG="v1.0.4"
VERSION="1.0.4"
INTENT="publish-new-v1.0.4"
WORKFLOW="Pixh protected new release"
WORKFLOW_PATH=".github/workflows/new-release.yml"
INITIAL_VERIFY_JOB="Verify absent new release and exact source"
INITIAL_VERIFY_STEPS=("Evaluate owner-only new-release trigger and exact intent",
                      "Verify exact new tag and release absence",
                      "Validate identity, exact source tree, and four-platform build matrix")
OLD_RELEASE_ID=505612377
PROTECTED_IDS=(OLD_RELEASE_ID,506660190,507608039)
API="https://api.github.com/repos/"+REPO
UPLOAD="https://uploads.github.com/repos/"+REPO
OID=re.compile(r"[0-9a-f]{40}\Z")
SHA=re.compile(r"[0-9a-f]{64}\Z")
ID=re.compile(r"[1-9][0-9]{0,18}\Z")
TARGETS={"linux-x64":"deb","windows-x64":"exe","macos-arm64":"dmg","macos-x64":"dmg"}
NAMES={target:f"Pixh-{VERSION}-{target}.{ext}" for target,ext in TARGETS.items()}
CHECKSUM="SHA256SUMS.txt"
BODY=("Pixh v1.0.4\n\n"
      "Four desktop installers and detached Tauri updater-format signatures are provided. "
      "SHA256SUMS.txt contains installer and signature hashes. "
      "OS code signing, macOS notarization and automatic updater operation have not been verified.\n")
CONTENT_TYPE="application/octet-stream"
MAX_META=2*1024*1024
MAX_PAGES=10
POLL_COUNT=8
POLL_SECONDS=45
POLL_INTERVAL=5


class Refused(ValueError):pass


def require(ok,reason):
    if not ok:raise Refused(reason)


def sha(raw):return hashlib.sha256(raw).hexdigest()


def emit(row):
    print("PIXH_V104_PUBLICATION_V1 "+canonical(row).decode("ascii").strip(),flush=True)


@dataclass(frozen=True)
class Record:
    name:str
    path:Path
    bytes:int
    sha256:str


@dataclass(frozen=True)
class Asset:
    id:int
    name:str
    bytes:int
    sha256:str|None


def verify_bytes(r):
    require(digest(r.path,MAX_ASSET)==(r.bytes,r.sha256),"LOCAL_BYTES_MISMATCH")


def known_asset(value,record,expected_id=None,allow_pending=False):
    # A caller-supplied fixed label removes null/empty ambiguity without
    # relaxing the identity contract. Only missing digest after acknowledged
    # 201 is eligible for read-only settlement of this one exact ID.
    require(type(value) is dict and type(value.get("id")) is int and value["id"]>0
            and (expected_id is None or value["id"]==expected_id)
            and value.get("name")==record.name and value.get("label")==record.name
            and value.get("content_type")==CONTENT_TYPE
            and type(value.get("size")) is int and value["size"]==record.bytes
            and value.get("state")=="uploaded","ASSET_IDENTITY_MISMATCH")
    d=value.get("digest")
    if d is None and allow_pending:return Asset(value["id"],record.name,record.bytes,None)
    require(d=="sha256:"+record.sha256,"ASSET_DIGEST_MISMATCH")
    return Asset(value["id"],record.name,record.bytes,record.sha256)


def prepare_records(temp,context,verified,signed_set_sha256):
    require(type(verified) is dict and verified.get("schema")=="pixh-private-signed-set-v1"
            and verified.get("version")==VERSION
            and all(verified.get(k)==v for k,v in context.items())
            and verified.get("detachedSignaturesVerified") is True
            and all(verified.get(k) is False for k in
                    ("osCodeSigningVerified","automaticUpdaterVerified","publicationAuthorized")),"SIGNED_SET_SCOPE")
    require(SHA.fullmatch(signed_set_sha256)
            and sha(canonical(verified))==signed_set_sha256,"SIGNED_SET_DIGEST")
    targets=verified.get("targets")
    require(type(targets) is list and len(targets)==4,"SIGNED_TARGETS")
    records={}
    seen=set()
    for row in targets:
        require(type(row) is dict and row.get("target") in TARGETS and row["target"] not in seen,"SIGNED_TARGET")
        target=row["target"];seen.add(target)
        name=NAMES[target]
        require(row.get("asset")==name and row.get("signature")==name+".sig","SIGNED_ASSET_NAME")
        directory=temp/"pixh-publisher-verified"/"targets"/target
        for n,bytes_key,digest_key in ((name,"assetBytes","assetSha256"),(name+".sig","signatureBytes","signatureSha256")):
            size=row.get(bytes_key);checksum=row.get(digest_key)
            require(type(size) is int and 0<size<=MAX_ASSET and isinstance(checksum,str)
                    and SHA.fullmatch(checksum),"SIGNED_ASSET_DIGEST")
            r=Record(n,directory/n,size,checksum);verify_bytes(r);records[n]=r
    require(seen==set(TARGETS),"SIGNED_TARGET_SET")
    # Deterministic checksum contains exactly the eight signed installer/sidecar digests.
    raw="".join(f"{records[n].sha256}  {n}\n" for n in sorted(records)).encode("ascii")
    directory=temp/"pixh-v104-publication"
    directory.mkdir(mode=0o700)
    path=directory/CHECKSUM
    with path.open("xb") as f:f.write(raw)
    records[CHECKSUM]=Record(CHECKSUM,path,len(raw),sha(raw))
    verify_bytes(records[CHECKSUM])
    return records


def cdn(url):
    u=urllib.parse.urlsplit(url)
    return (u.scheme=="https" and u.hostname in ("release-assets.githubusercontent.com","objects.githubusercontent.com")
            and u.port in (None,443) and not u.username and not u.password and bool(u.path))


def endpoint_category(method,u):
    """Fixed endpoint class only (no raw path, query, id, URL or header)."""
    if u.hostname=="uploads.github.com":return "UPLOAD_ASSET"
    if u.hostname=="github.com":return "PUBLIC_ASSET_DOWNLOAD"
    path=u.path.removeprefix("/repos/"+REPO)
    if path=="":return "REPOSITORY"
    if path=="/git/ref/heads/main":return "MAIN_REF"
    if path=="/git/ref/tags/"+TAG:return "NEW_TAG_REF"
    if path=="/git/refs":return "CREATE_TAG_REF"
    if path=="/git/tags":return "CREATE_TAG_OBJECT"
    if re.fullmatch(r"/git/tags/[0-9a-f]{40}",path):return "ANNOTATED_TAG"
    if re.fullmatch(r"/git/commits/[0-9a-f]{40}",path):return "SOURCE_COMMIT"
    if re.fullmatch(r"/actions/runs/[1-9][0-9]*",path):return "OWNER_RUN"
    if re.fullmatch(r"/actions/runs/[1-9][0-9]*/attempts/1/jobs",path):return "INITIAL_VERIFY_JOBS"
    if re.fullmatch(r"/compare/[0-9a-f]{40}\.\.\.[0-9a-f]{40}",path):return "MAIN_ANCESTRY_COMPARE"
    if path=="/releases/tags/"+TAG:return "NEW_RELEASE_BY_TAG"
    if path=="/releases":return "CREATE_DRAFT" if method=="POST" else "RELEASE_LIST"
    if re.fullmatch(r"/releases/assets/[1-9][0-9]*",path):return "ASSET_BY_ID"
    if re.fullmatch(r"/releases/[1-9][0-9]*",path):return "PUBLISH_RELEASE" if method=="PATCH" else "RELEASE_BY_ID"
    return "OTHER_SCOPED_API"


def rate_indicators(headers):
    # Numeric metadata or unknown only; Retry-After date/other strings never
    # logged or interpreted as authority. HTTP403/429 remains terminal.
    result={}
    for key,header in (("rateRemaining","X-RateLimit-Remaining"),
                       ("rateResetEpoch","X-RateLimit-Reset"),
                       ("retryAfterSeconds","Retry-After")):
        raw=headers.get(header,"")
        result[key]=int(raw) if isinstance(raw,str) and re.fullmatch(r"[0-9]{1,10}",raw) else None
    result["retryAfterPresent"]=bool(headers.get("Retry-After"))
    return result


class LiveBackend:
    """Scoped GET and narrowly listed create/publish operations only."""
    def __init__(self,token,context,progress=emit,now=time.monotonic,sleep=time.sleep,release_body=BODY,
                 allow_descendant=False):
        require(type(token) is str and 1<=len(token)<=4096 and all(33<=ord(c)<=126 for c in token),"TOKEN_SCOPE")
        self.token=token;self.context=context;self.progress=progress;self.now=now;self.sleep=sleep
        self.opener=urllib.request.build_opener(urllib.request.ProxyHandler({}),NoRedirect())
        self.release_id=None;self.tag_object=None;self.last_write=None;self.sequence=0
        self.release_body=release_body;self.target_commitish=None
        require(type(allow_descendant) is bool,"SNAPSHOT_POLICY")
        self.allow_descendant=allow_descendant;self.snapshot_approved=False
        self.last_main_head=None

    def log(self,category,**fields):
        self.progress({"category":category,**self.context,**fields})

    def request(self,method,url,*,auth=True,data=None,headers=None,missing=False,allow_cdn=False,deadline=None):
        u=urllib.parse.urlsplit(url)
        require(u.scheme=="https" and u.port in (None,443) and not u.username and not u.password
                and (u.hostname=="api.github.com" and (u.path=="/repos/"+REPO or u.path.startswith("/repos/"+REPO+"/"))
                     or u.hostname=="uploads.github.com" and method=="POST" and auth
                         and self.release_id is not None and self.release_id not in PROTECTED_IDS and u.path==f"/repos/{REPO}/releases/{self.release_id}/assets"
                     or u.hostname=="github.com" and method=="GET" and not auth
                         and u.path.startswith(f"/{REPO}/releases/download/{TAG}/")),"REQUEST_SCOPE")
        if method!="GET":
            require(auth and deadline is None,"WRITE_SCOPE")
            if u.hostname=="uploads.github.com":
                q=urllib.parse.parse_qs(u.query,strict_parsing=True)
                require(method=="POST" and self.release_id not in (None,*PROTECTED_IDS)
                        and set(q)=={"name","label"} and len(q["name"])==1 and q["label"]==q["name"]
                        and q["name"][0] in {*NAMES.values(),*(n+".sig" for n in NAMES.values()),CHECKSUM},"UPLOAD_SCOPE")
            else:
                require(u.hostname=="api.github.com" and not u.query and isinstance(data,bytes),"WRITE_SCOPE")
                value=strict_json(data)
                if method=="POST" and u.path==f"/repos/{REPO}/git/tags":
                    require(value.get("tag")==TAG and value.get("type")=="commit"
                            and value.get("object")==self.context["sourceCommit"],"TAG_OBJECT_SCOPE")
                elif method=="POST" and u.path==f"/repos/{REPO}/git/refs":
                    require(self.tag_object is not None and value=={"ref":"refs/tags/"+TAG,"sha":self.tag_object},"TAG_REF_SCOPE")
                elif method=="POST" and u.path==f"/repos/{REPO}/releases":
                    require(value=={"tag_name":TAG,"target_commitish":self.context["sourceCommit"],"name":"Pixh "+TAG,
                        "body":self.release_body,"draft":True,"prerelease":False,"make_latest":"false"},"DRAFT_SCOPE")
                elif method=="PATCH" and self.release_id not in (None,*PROTECTED_IDS) and u.path==f"/repos/{REPO}/releases/{self.release_id}":
                    require(value=={"draft":False,"make_latest":"true"},"PUBLISH_SCOPE")
                else:raise Refused("WRITE_SCOPE")
        h={"Accept":"application/vnd.github+json","X-GitHub-Api-Version":"2026-03-10",
           "User-Agent":"Pixh-v104-protected-publisher","Cache-Control":"no-cache, no-store","Pragma":"no-cache"}
        if auth:h["Authorization"]="Bearer "+self.token
        if headers:h.update(headers)
        if method=="GET" and u.hostname=="api.github.com" and deadline is not None:
            self.sequence+=1
            url+=("&" if "?" in url else "?")+urllib.parse.urlencode({"pixh_readback":self.sequence})
        timeout=90 if deadline is None else min(6,deadline-self.now())
        require(timeout>0,"READ_DEADLINE")
        req=urllib.request.Request(url,method=method,data=data,headers=h)
        try:r=self.opener.open(req,timeout=timeout)
        except urllib.error.HTTPError as e:
            status=e.code;loc=e.headers.get("Location","");rate=rate_indicators(e.headers);e.close()
            if missing and status==404:return None
            if allow_cdn and method=="GET" and status in (302,303,307,308):
                require(cdn(loc),"CDN_SCOPE")
                # Never forward authorization to CDN.
                try:return self.opener.open(urllib.request.Request(loc,method="GET",
                          headers={"User-Agent":"Pixh-v104-protected-publisher"}),timeout=timeout)
                except Exception:raise Refused("CDN_GET_REFUSED") from None
            self.log("HTTP_REFUSED",method=method,httpStatus=status if 100<=status<=599 else 0,
                     endpoint=endpoint_category(method,u),authenticated=auth,**rate)
            raise Refused("HTTP_REFUSED") from None
        except (urllib.error.URLError,TimeoutError,OSError):
            self.log("NETWORK_REFUSED",method=method,endpoint=endpoint_category(method,u),authenticated=auth)
            raise Refused("NETWORK_REFUSED") from None
        return r

    def json(self,path,method="GET",value=None,auth=True,missing=False,deadline=None):
        h=None;data=None
        if value is not None:h={"Content-Type":"application/json"};data=canonical(value)
        r=self.request(method,API+path,auth=auth,data=data,headers=h,missing=missing,deadline=deadline)
        if r is None:return None
        with r:
            wanted=201 if method=="POST" else 200
            require(r.status==wanted,"JSON_HTTP_STATUS")
            raw=r.read(MAX_META+1);require(len(raw)<=MAX_META,"JSON_RESPONSE_SIZE")
        return strict_json(raw)

    def verify_repo(self,public=False):
        r=self.json("",auth=not public)
        require(r.get("id")==REPO_ID and r.get("full_name")==REPO and r.get("visibility")=="public"
                and r.get("private") is False and r.get("archived") is False
                and r.get("owner",{}).get("id")==OWNER_ID and r["owner"].get("login")=="ojbkxc","REPOSITORY_IDENTITY")

    def main_head(self):
        ref=self.json("/git/ref/heads/main")
        require(type(ref) is dict and ref.get("ref")=="refs/heads/main"
                and ref.get("object",{}).get("type")=="commit"
                and isinstance(ref["object"].get("sha"),str)
                and OID.fullmatch(ref["object"]["sha"]),"MAIN_REF_IDENTITY")
        return ref["object"]["sha"]

    def verify_ancestry(self,source,head):
        # Exact object IDs, never mutable branch names. GitHub's documented
        # unpaginated Compare response limits commits to 250 but keeps its last
        # commit as the latest of the entire comparison. Prove that exact head
        # and merge base, not just a status string or an HTTP 200.
        result=self.json("/compare/"+source+"..."+head)
        require(type(result) is dict and result.get("base_commit",{}).get("sha")==source
                and result.get("merge_base_commit",{}).get("sha")==source
                and result.get("status")=="ahead" and type(result.get("behind_by")) is int
                and result["behind_by"]==0 and type(result.get("ahead_by")) is int
                and result["ahead_by"]>0 and type(result.get("total_commits")) is int
                and result["total_commits"]==result["ahead_by"],"MAIN_NOT_DESCENDANT")
        commits=result.get("commits")
        require(type(commits) is list and len(commits)==min(250,result["total_commits"])
                and all(type(c) is dict and isinstance(c.get("sha"),str)
                        and OID.fullmatch(c["sha"]) for c in commits)
                and len({c["sha"] for c in commits})==len(commits)
                and source not in {c["sha"] for c in commits}
                and commits[-1]["sha"]==head,"MAIN_ANCESTRY_COMMIT_LIST")

    def verify_initial_snapshot_job(self):
        # Later jobs may retain a reviewed immutable source only after the
        # exact initial owner-only verification job succeeded in this attempt.
        path="/actions/runs/"+self.context["runId"]+"/attempts/"+self.context["runAttempt"]+"/jobs?per_page=100"
        try:rows=exact_list(self.json(path),"jobs")
        except Refused:raise
        except Exception:raise Refused("INITIAL_VERIFY_JOB_LIST") from None
        matches=[job for job in rows if job.get("name")==INITIAL_VERIFY_JOB]
        require(len(matches)==1,"INITIAL_VERIFY_JOB")
        job=matches[0]
        require(job.get("run_id")==int(self.context["runId"])
                and job.get("head_sha")==self.context["sourceCommit"]
                and job.get("head_branch")=="main" and job.get("workflow_name")==WORKFLOW
                and job.get("status")=="completed" and job.get("conclusion")=="success",
                "INITIAL_VERIFY_JOB")
        steps=job.get("steps")
        require(type(steps) is list and all(type(step) is dict and type(step.get("number")) is int
                    and step["number"]>0 for step in steps)
                and len({step["number"] for step in steps})==len(steps),"INITIAL_VERIFY_STEP_LIST")
        numbers=[]
        for name in INITIAL_VERIFY_STEPS:
            match=[step for step in steps if step.get("name")==name]
            require(len(match)==1 and match[0].get("status")=="completed"
                    and match[0].get("conclusion")=="success","INITIAL_VERIFY_STEP")
            numbers.append(match[0]["number"])
        require(numbers==sorted(set(numbers)),"INITIAL_VERIFY_STEP_ORDER")
        self.snapshot_approved=True

    def verify_main(self):
        self.verify_repo()
        source=self.context["sourceCommit"]
        head=self.main_head()
        if not self.allow_descendant:
            require(head==source,"MAIN_MOVED")
        else:
            require(self.snapshot_approved,"INITIAL_VERIFY_JOB")
            if head!=source:
                self.verify_ancestry(source,head)
            # Detect non-fast-forward branch movement between checks in this
            # invocation too, even if both heads still contain the source.
            if self.last_main_head not in (None,source,head):
                self.verify_ancestry(self.last_main_head,head)
        obj=self.json("/git/commits/"+source)
        require(obj.get("sha")==source and obj.get("tree",{}).get("sha")==self.context["sourceTree"],
                "SOURCE_TREE")
        if self.allow_descendant:
            require(self.main_head()==head,"MAIN_MOVED_DURING_CHECK")
        if self.allow_descendant and head!=source and head!=self.last_main_head:
            self.log("SOURCE_SNAPSHOT_PROVEN",currentMainCommit=head,ancestry="fast-forward-descendant")
        self.last_main_head=head
        return obj

    def verify_owner_run(self):
        run=self.json("/actions/runs/"+self.context["runId"])
        require(run.get("id")==int(self.context["runId"]) and run.get("run_attempt")==1
                and run.get("event")=="workflow_dispatch" and run.get("head_branch")=="main"
                and run.get("head_sha")==self.context["sourceCommit"]
                and run.get("name")==WORKFLOW and run.get("path")==WORKFLOW_PATH
                and run.get("status") in ("in_progress","queued") and run.get("conclusion") is None,
                "OWNER_RUN")
        for k in ("actor","triggering_actor"):
            require(run.get(k,{}).get("id")==OWNER_ID and run[k].get("login")=="ojbkxc","OWNER_ACTOR")
        for k in ("repository","head_repository"):
            require(run.get(k,{}).get("id")==REPO_ID and run[k].get("full_name")==REPO,"OWNER_REPOSITORY")
        if self.allow_descendant:self.verify_initial_snapshot_job()
        self.verify_main()

    def new_tag(self,public=False,deadline=None):
        return self.json("/git/ref/tags/"+TAG,auth=not public,missing=True,deadline=deadline)

    def verify_tag(self,public=False,deadline=None):
        ref=self.new_tag(public,deadline)
        require(type(ref) is dict and ref.get("ref")=="refs/tags/"+TAG
                and ref.get("object",{}).get("type")=="tag"
                and self.tag_object is not None
                and ref["object"].get("sha")==self.tag_object,"NEW_TAG_IDENTITY")
        annotated=self.json("/git/tags/"+self.tag_object,auth=not public,deadline=deadline)
        require(annotated.get("sha")==self.tag_object and annotated.get("tag")==TAG
                and annotated.get("object",{}).get("type")=="commit"
                and annotated["object"].get("sha")==self.context["sourceCommit"],"ANNOTATED_TAG_IDENTITY")
        obj=self.json("/git/commits/"+self.context["sourceCommit"],auth=not public,deadline=deadline)
        require(obj.get("sha")==self.context["sourceCommit"] and
                obj.get("tree",{}).get("sha")==self.context["sourceTree"],"NEW_TAG_TREE")

    def absent_release(self,*,public_check=True):
        require(self.json("/releases/tags/"+TAG,missing=True) is None,"NEW_RELEASE_EXISTS")
        if public_check:
            require(self.json("/releases/tags/"+TAG,auth=False,missing=True) is None,"NEW_RELEASE_EXISTS")
        # Authenticated list includes drafts for a contents-authorized owner
        # token. No reliance on tag endpoint alone for hidden draft absence.
        for page in range(1,MAX_PAGES+1):
            rows=self.json(f"/releases?per_page=100&page={page}")
            require(type(rows) is list and len(rows)<=100 and
                    all(type(r) is dict and type(r.get("tag_name")) is str for r in rows),"RELEASE_LIST")
            require(all(r["tag_name"]!=TAG for r in rows),"NEW_RELEASE_EXISTS")
            if len(rows)<100:return
        raise Refused("RELEASE_LIST_BOUND")

    def preflight(self,*,public_check=True):
        self.verify_main()
        require(self.new_tag() is None,"NEW_TAG_EXISTS")
        if public_check:
            self.verify_repo(public=True)
            require(self.new_tag(public=True) is None,"NEW_TAG_EXISTS")
        self.absent_release(public_check=public_check)

    def mutation_ready(self):
        if self.last_write is not None:
            delay=1-(self.now()-self.last_write)
            if delay>0:self.sleep(delay)
        self.verify_main();self.last_write=self.now()

    def create_tag(self):
        self.mutation_ready()
        require(self.new_tag() is None,"NEW_TAG_EXISTS")
        self.absent_release()
        # Create the annotated object separately; only the create-only ref
        # becomes visible, never an existing tag update.
        commit=self.verify_main()
        date=commit.get("committer",{}).get("date")
        require(type(date) is str and re.fullmatch(r"[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z",date),"TAGGER_DATE")
        message=f"Pixh {TAG}\nSource: {self.context['sourceCommit']}\nRun: {self.context['runId']}/{self.context['runAttempt']}\n"
        self.log("BEFORE_CREATE_TAG_OBJECT")
        tag=self.json("/git/tags","POST",{"tag":TAG,"message":message,"object":self.context["sourceCommit"],
             "type":"commit","tagger":{"name":"Pixh Release","email":"github-actions[bot]@users.noreply.github.com","date":date}})
        require(type(tag) is dict and isinstance(tag.get("sha"),str) and OID.fullmatch(tag["sha"])
                and tag.get("tag")==TAG and tag.get("object",{}).get("type")=="commit"
                and tag["object"].get("sha")==self.context["sourceCommit"],"TAG_OBJECT_RESPONSE")
        self.tag_object=tag["sha"]
        self.log("TAG_OBJECT_CONFIRMED",tagObjectSha=self.tag_object)
        self.mutation_ready()
        require(self.new_tag() is None,"NEW_TAG_EXISTS");self.absent_release()
        self.log("BEFORE_CREATE_TAG",tagObjectSha=self.tag_object)
        self.json("/git/refs","POST",{"ref":"refs/tags/"+TAG,"sha":self.tag_object})
        self.verify_tag()
        self.log("TAG_CONFIRMED",tagObjectSha=self.tag_object)

    def create_draft(self):
        self.mutation_ready();self.verify_tag();self.absent_release()
        self.log("BEFORE_CREATE_DRAFT")
        r=self.json("/releases","POST",{"tag_name":TAG,"target_commitish":self.context["sourceCommit"],
            "name":"Pixh "+TAG,"body":self.release_body,"draft":True,"prerelease":False,"make_latest":"false"})
        require(type(r) is dict and type(r.get("id")) is int and r["id"]>0 and r["id"] not in PROTECTED_IDS
                and r.get("tag_name")==TAG and r.get("draft") is True
                and r.get("target_commitish") in (self.context["sourceCommit"],"main"),"NEW_DRAFT_RESPONSE")
        self.release_id=r["id"];self.target_commitish=r["target_commitish"]
        self.verify_release({},True)
        self.log("DRAFT_CONFIRMED",releaseId=self.release_id)

    def release(self,public=False,by_tag=False,deadline=None):
        require(type(self.release_id) is int and self.release_id>0 and self.release_id not in PROTECTED_IDS,"NEW_RELEASE_ID")
        return self.json("/releases/tags/"+TAG if by_tag else "/releases/"+str(self.release_id),
                         auth=not public,missing=public,deadline=deadline)

    def release_metadata(self,r,draft,records,assets,pending_id=None):
        require(type(r) is dict,"NEW_RELEASE_RESPONSE_SHAPE")
        require(type(r.get("id")) is int and r["id"]==self.release_id,"NEW_RELEASE_IDENTITY")
        require(r.get("tag_name")==TAG,"NEW_RELEASE_TAG")
        require(self.target_commitish in (self.context["sourceCommit"],"main")
                and r.get("target_commitish")==self.target_commitish,"NEW_RELEASE_TARGET")
        require(r.get("name")=="Pixh "+TAG,"NEW_RELEASE_NAME")
        require(r.get("body")==self.release_body,"NEW_RELEASE_BODY")
        require(type(draft) is bool and r.get("draft") is draft,"NEW_RELEASE_DRAFT_STATE")
        require(r.get("prerelease") is False,"NEW_RELEASE_PRERELEASE_STATE")
        require(type(r.get("assets")) is list,"NEW_RELEASE_ASSET_SHAPE")
        require(len(r["assets"])==len(assets),"NEW_RELEASE_ASSET_COUNT")
        names=set();pending=False
        for row in r["assets"]:
            require(type(row) is dict and row.get("name") in assets and row["name"] not in names,"FOREIGN_ASSET")
            n=row["name"];names.add(n)
            observed=known_asset(row,records[n],assets[n].id,allow_pending=assets[n].id==pending_id)
            if observed.sha256 is None:pending=True
            else:require(observed==assets[n],"ASSET_STATE")
        require(names==set(assets),"ASSET_SET")
        return not pending

    def verify_release(self,assets,draft,records=None,public=False,deadline=None):
        self.release_metadata(self.release(public=public,deadline=deadline),draft,records or {},assets)
        self.verify_tag(public,deadline)

    def upload(self,r,assets,records):
        self.mutation_ready();self.verify_release(assets,True,records)
        verify_bytes(r)
        self.log("BEFORE_UPLOAD",name=r.name,bytes=r.bytes,sha256=r.sha256,releaseId=self.release_id)
        q=urllib.parse.urlencode({"name":r.name,"label":r.name})
        url=UPLOAD+f"/releases/{self.release_id}/assets?"+q
        with r.path.open("rb") as f:
            response=self.request("POST",url,data=f,headers={"Content-Type":CONTENT_TYPE,"Content-Length":str(r.bytes)})
            with response:
                self.log("UPLOAD_HTTP_RECEIVED",httpStatus=response.status)
                require(response.status==201,"UPLOAD_HTTP_STATUS")
                raw=response.read(MAX_META+1);require(len(raw)<=MAX_META,"UPLOAD_RESPONSE_SIZE")
        a=known_asset(strict_json(raw),r,allow_pending=True)
        if a.sha256 is None:
            # A verified 201 and exact non-digest fields bind this new ID.
            # Missing digest is the sole transient accepted state. Never POST again.
            deadline=self.now()+POLL_SECONDS
            for index in range(POLL_COUNT):
                require(self.now()<deadline,"ASSET_SETTLEMENT_TIMEOUT")
                self.log("ASSET_DIGEST_PENDING",assetId=a.id,observation=index+1)
                value=self.json(f"/releases/assets/{a.id}",deadline=deadline)
                a=known_asset(value,r,a.id,allow_pending=True)
                if a.sha256 is not None:break
                if index+1<POLL_COUNT:self.sleep(min(POLL_INTERVAL,max(0,deadline-self.now())))
            require(a.sha256==r.sha256,"ASSET_SETTLEMENT_TIMEOUT")
        verify_bytes(r)
        self.exact_download(a)
        next_assets={**assets,r.name:a}
        deadline=self.now()+POLL_SECONDS
        for index in range(POLL_COUNT):
            require(self.now()<deadline,"RELEASE_ASSET_SETTLEMENT_TIMEOUT")
            # The release list can lag its individual asset endpoint. Permit
            # only that exact acknowledged new ID with missing digest; every
            # other field and already verified asset must stay exact.
            if self.release_metadata(self.release(deadline=deadline),True,records,next_assets,pending_id=a.id):
                self.verify_tag(deadline=deadline);break
            self.log("RELEASE_ASSET_DIGEST_PENDING",assetId=a.id,observation=index+1)
            if index+1<POLL_COUNT:self.sleep(min(POLL_INTERVAL,max(0,deadline-self.now())))
        else:raise Refused("RELEASE_ASSET_SETTLEMENT_TIMEOUT")
        self.log("UPLOAD_CONFIRMED",assetId=a.id,name=a.name,bytes=a.bytes,sha256=a.sha256)
        return a

    def exact_download(self,a,public=False):
        url=("https://github.com/"+REPO+"/releases/download/"+TAG+"/"+urllib.parse.quote(a.name,safe="")
                if public else API+f"/releases/assets/{a.id}")
        response=self.request("GET",url,auth=not public,headers={"Accept":"application/octet-stream"},allow_cdn=True)
        n=0;h=hashlib.sha256()
        with response:
            require(response.status==200,"ASSET_DOWNLOAD_HTTP")
            while chunk:=response.read(65536):
                n+=len(chunk);require(n<=a.bytes,"ASSET_DOWNLOAD_SIZE");h.update(chunk)
        require((n,h.hexdigest())==(a.bytes,a.sha256),"ASSET_DOWNLOAD_DIGEST")

    def prepare_publish(self,assets,records):
        self.mutation_ready();self.verify_release(assets,True,records)
        for a in assets.values():self.exact_download(a)
        self.verify_release(assets,True,records)
        require(self.release(public=True) is None and self.release(public=True,by_tag=True) is None,"DRAFT_PUBLICLY_VISIBLE")

    def publish(self):
        self.log("BEFORE_PUBLISH",releaseId=self.release_id)
        # Irreversible fence: caller must only read after this attempt.
        self.json("/releases/"+str(self.release_id),"PATCH",{"draft":False,"make_latest":"true"})

    def observe_public_metadata(self,r,view,records,assets,*,settling):
        # The only tolerated propagation state after the one publish attempt
        # is an absent anonymous view or a fully exact release still marked
        # draft. No different metadata, missing asset, digest or other state
        # is accepted, including during settlement.
        require(view in ("authenticated-by-id","anonymous-by-id","anonymous-by-tag"),
                "PUBLIC_VIEW_SCOPE")
        try:
            if settling and view!="authenticated-by-id" and r is None:return False
            self.release_metadata(r,r.get("draft") if settling and type(r) is dict else False,records,assets)
            return r["draft"] is False
        except Refused as e:
            # Only fixed classifications from release_metadata/known_asset.
            # Never log remote fields, body text, headers or credentials.
            self.log("PUBLIC_RELEASE_METADATA_REFUSED",view=view,reason=str(e))
            raise

    def public_verify(self,assets,records):
        deadline=self.now()+POLL_SECONDS
        for index in range(POLL_COUNT):
            require(self.now()<deadline,"PUBLIC_VISIBILITY_TIMEOUT")
            auth=self.observe_public_metadata(self.release(deadline=deadline),
                    "authenticated-by-id",records,assets,settling=True)
            self.verify_tag(deadline=deadline)
            by_id=self.observe_public_metadata(self.release(public=True,deadline=deadline),
                    "anonymous-by-id",records,assets,settling=True)
            by_tag=self.observe_public_metadata(self.release(public=True,by_tag=True,deadline=deadline),
                    "anonymous-by-tag",records,assets,settling=True)
            if auth and by_id and by_tag:
                self.verify_tag(public=True,deadline=deadline)
                break
            self.log("PUBLIC_VISIBILITY_PENDING",observation=index+1,
                     authenticatedPublished=auth,anonymousIdPublished=by_id,anonymousTagPublished=by_tag)
            if index+1<POLL_COUNT:self.sleep(min(POLL_INTERVAL,max(0,deadline-self.now())))
        else:raise Refused("PUBLIC_VISIBILITY_TIMEOUT")
        self.verify_repo(public=True)
        for a in assets.values():self.exact_download(a,public=True)
        # Strict final checks after downloads. No pending states accepted here.
        self.observe_public_metadata(self.release(public=True),"anonymous-by-id",records,assets,settling=False)
        self.verify_tag(public=True)
        self.observe_public_metadata(self.release(public=True,by_tag=True),"anonymous-by-tag",records,assets,settling=False)


def execute(backend,records,signed_set_sha256):
    expected={*NAMES.values(),*(n+".sig" for n in NAMES.values()),CHECKSUM}
    require(set(records)==expected,"NEW_ASSET_SET")
    attempted=False;stage="PREFLIGHT";assets={}
    try:
        backend.verify_owner_run();backend.preflight()
        for r in records.values():verify_bytes(r)
        stage="CREATE_TAG";backend.create_tag()
        stage="CREATE_DRAFT";backend.create_draft()
        stage="UPLOAD"
        for n in sorted(records):
            a=backend.upload(records[n],assets,records)
            require(a.id not in {q.id for q in assets.values()},"ASSET_ID_DUPLICATE")
            assets[n]=a
        stage="PUBLISH"
        # Catch unknown publication write, then a single bounded read-only proof.
        backend.prepare_publish(assets,records)
        attempted=True
        try:backend.publish()
        except Exception:backend.log("PUBLISH_RESULT_UNCERTAIN")
        stage="PUBLIC_READBACK";backend.public_verify(assets,records)
        result={"status":"verified-new-release-published","publicationVerified":True,
                "publicDownloadVerified":True,"assetCount":9}
    except Exception as e:
        # Never retry or mutate to repair an ambiguous new tag/draft/asset.
        # Only fixed internally selected classifications from Refused are safe.
        backend.log("NEW_RELEASE_STOP",stage=stage,reason=(str(e) if isinstance(e,Refused) else "UNCLASSIFIED_REFUSAL"))
        result={"status":"new-release-not-verified","publicationVerified":False,
                "publicDownloadVerified":False,"assetCount":len(assets)}
    return {"schema":"pixh-v104-publication-result-v1",**backend.context,**result,
            "version":VERSION,"tag":TAG,"tagObjectSha":backend.tag_object,"releaseId":backend.release_id,"lastStage":stage,
            "publishAttempted":attempted,"signedSetSha256":signed_set_sha256,
            "osCodeSigningVerified":False,"automaticUpdaterVerified":False,
            "oldReleaseMutationAttempted":False,
            "releaseBodySha256":sha(backend.release_body.encode("utf-8")),"targetCommitish":backend.target_commitish,
            "assets":[{"id":a.id,"name":a.name,"bytes":a.bytes,"sha256":a.sha256} for a in assets.values()]}


def preflight_context(env):
    source=env.get("PIXH_EXPECTED_SOURCE","");tree=env.get("PIXH_EXPECTED_TREE","")
    rid=env.get("GITHUB_RUN_ID","");attempt=env.get("GITHUB_RUN_ATTEMPT","")
    require(env.get("GITHUB_ACTIONS")=="true" and env.get("CI")=="true"
            and env.get("RUNNER_ENVIRONMENT")=="github-hosted"
            and env.get("GITHUB_REPOSITORY")==REPO and env.get("GITHUB_REPOSITORY_ID")==str(REPO_ID)
            and env.get("GITHUB_EVENT_NAME")=="workflow_dispatch" and env.get("GITHUB_REF")=="refs/heads/main"
            and env.get("GITHUB_WORKFLOW")==WORKFLOW
            and env.get("GITHUB_WORKFLOW_REF")==REPO+"/"+WORKFLOW_PATH+"@refs/heads/main"
            and env.get("GITHUB_JOB") in ("verify","build","sign","publish","execute_publication")
            and env.get("GITHUB_ACTOR")=="ojbkxc" and env.get("GITHUB_ACTOR_ID")==str(OWNER_ID)
            and env.get("GITHUB_TRIGGERING_ACTOR")=="ojbkxc"
            and env.get("PIXH_SIGNING_INTENT")==INTENT
            and OID.fullmatch(source) and OID.fullmatch(tree)
            and source==env.get("GITHUB_SHA")==env.get("GITHUB_WORKFLOW_SHA")
            and ID.fullmatch(rid) and attempt=="1","HOSTED_PREFLIGHT_SCOPE")
    event=strict_json(read_small(Path(env["GITHUB_EVENT_PATH"]),256*1024))
    inputs=event.get("inputs",{})
    require(type(inputs) is dict and inputs.get("intent")==INTENT and inputs.get("tag")==TAG
            and inputs.get("targets")=="all" and inputs.get("source_commit")==source
            and inputs.get("handoff_source_tree")==tree and
            inputs.get("sign_after_encryption") in ("true",True) and
            inputs.get("prepare_publication") in ("true",True),"HOSTED_PREFLIGHT_DISPATCH")
    return {"sourceCommit":source,"sourceTree":tree,"runId":rid,"runAttempt":attempt}


def main():
    p=argparse.ArgumentParser(description=__doc__)
    modes=p.add_mutually_exclusive_group(required=True)
    modes.add_argument("--preflight",action="store_true")
    modes.add_argument("--execute-publication",action="store_true")
    p.add_argument("--signed-set-sha256")
    args=p.parse_args()
    try:
        env=os.environ
        context=preflight_context(env)
        if args.preflight:
            require(not args.signed_set_sha256 and not any(k.upper().startswith("TAURI_SIGNING_") or k.upper() in
                {"PIXH_PUBLICATION_WRITE_TOKEN","GITHUB_TOKEN","PIXH_ACTIONS_READ_TOKEN","PIXH_PUBLISH_AGE_IDENTITY",
                 "PIXH_HANDOFF_AGE_IDENTITY"} for k in env),"PREFLIGHT_TOKEN_SCOPE")
            token=env.pop("GH_TOKEN","")
            backend=LiveBackend(token,context,allow_descendant=env["GITHUB_JOB"]!="verify")
            backend.verify_owner_run()
            # Read-only build/sign/proof workers do not spend a shared
            # anonymous IP quota repeatedly. Initial verify and final protected
            # executor (including execute() itself) keep both visibility scopes.
            public_check=env["GITHUB_JOB"] in ("verify","execute_publication")
            backend.preflight(public_check=public_check)
            emit({"category":"NEW_VERSION_ABSENT",**context,"version":VERSION,
                  "authenticatedChecked":True,"anonymousChecked":public_check})
            return 0
        token=env.pop("PIXH_PUBLICATION_WRITE_TOKEN","")
        require(args.signed_set_sha256 and SHA.fullmatch(args.signed_set_sha256)
                and env.get("RUNNER_OS")=="Linux" and env.get("RUNNER_ARCH")=="X64"
                and env.get("GITHUB_JOB")=="execute_publication"
                and env.get("PIXH_EXECUTE_PUBLICATION")=="true" and env.get("PIXH_PUBLISH_READY")=="true"
                and env.get("PIXH_PUBLICATION_ENVIRONMENT")=="pixh-production-publishing"
                and env.get("GITHUB_ACTOR")=="ojbkxc" and env.get("GITHUB_TRIGGERING_ACTOR")=="ojbkxc"
                and env.get("GITHUB_ACTOR_ID")==str(OWNER_ID)
                and not any(k.upper().startswith("TAURI_SIGNING_") or k.upper() in
                 {"GH_TOKEN","GITHUB_TOKEN","PIXH_ACTIONS_READ_TOKEN","PIXH_PUBLISH_AGE_IDENTITY",
                  "PIXH_HANDOFF_AGE_IDENTITY"} for k in env),"EXECUTION_CONTEXT")
        event=strict_json(read_small(Path(env["GITHUB_EVENT_PATH"]),256*1024))
        inputs=event.get("inputs",{})
        require(inputs.get("intent")==INTENT and inputs.get("tag")==TAG and inputs.get("targets")=="all"
                and inputs.get("source_commit")==context["sourceCommit"] and
                inputs.get("execute_publication") in ("true",True),"EXECUTION_DISPATCH")
        from hosted_protected_publisher import context as publisher_context,verify_new_signed_set
        ctx,temp=publisher_context(env,"setup")
        require(all(ctx.get(k)==v for k,v in context.items()),"PUBLISHER_CONTEXT")
        verified=verify_new_signed_set(temp,ctx,env,expected_signed_set_sha256=args.signed_set_sha256)
        records=prepare_records(temp,ctx,verified,args.signed_set_sha256)
        body=BODY+f"\nSource commit: `{ctx['sourceCommit']}`\n"
        body+=f"Source tree: `{ctx['sourceTree']}`\nBuild run: `{ctx['runId']}/{ctx['runAttempt']}`\n"
        body+=f"Public key fingerprint: `{verified['publicKeyFingerprint']}`\nSigned set SHA-256: `{args.signed_set_sha256}`\n"
        result=execute(LiveBackend(token,ctx,release_body=body,allow_descendant=True),records,args.signed_set_sha256)
        print(canonical(result).decode("ascii").strip(),flush=True)
        return 0 if result["publicationVerified"] else 1
    except Exception as error:
        # Only fixed, local preflight refusal categories. No exception text,
        # environment, response/body/header, path or URL from any other source.
        allowed={"HOSTED_PREFLIGHT_SCOPE","HOSTED_PREFLIGHT_DISPATCH","PREFLIGHT_TOKEN_SCOPE",
                 "TOKEN_SCOPE","SNAPSHOT_POLICY","OWNER_RUN","OWNER_ACTOR","OWNER_REPOSITORY",
                 "INITIAL_VERIFY_JOB_LIST","INITIAL_VERIFY_JOB","INITIAL_VERIFY_STEP_LIST",
                 "INITIAL_VERIFY_STEP","INITIAL_VERIFY_STEP_ORDER","REPOSITORY_IDENTITY",
                 "MAIN_REF_IDENTITY","MAIN_MOVED","MAIN_NOT_DESCENDANT","MAIN_ANCESTRY_COMMIT_LIST",
                 "MAIN_MOVED_DURING_CHECK","SOURCE_TREE","NEW_TAG_EXISTS","NEW_RELEASE_EXISTS",
                 "RELEASE_LIST","RELEASE_LIST_BOUND","HTTP_REFUSED","NETWORK_REFUSED",
                 "JSON_HTTP_STATUS","JSON_RESPONSE_SIZE","EXECUTION_CONTEXT","EXECUTION_DISPATCH",
                 "PUBLISHER_CONTEXT"}
        reason=str(error) if type(error) is Refused and str(error) in allowed else "UNCLASSIFIED_REFUSAL"
        emit({"category":"NEW_RELEASE_PREPARATION_REFUSED","version":VERSION,"reason":reason})
        return 1


if __name__=="__main__":
    sys.exit(main())
