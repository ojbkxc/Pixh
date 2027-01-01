"""Guarded Pixh v1.0.1 same-release replacement.

Only explicit, reviewed hosted publish step may construct LiveBackend.
No automatic execution, no blind retry, no release/tag creation or deletion.
Release asset/metadata multi-operation CAS is not atomic; Git tag alone uses
a real exact-object lease. Exclusive workflow maintenance is mandatory.
"""
from __future__ import annotations
import argparse
import base64
from contextlib import contextmanager
from dataclasses import dataclass, replace
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import urllib.error
import urllib.parse
import urllib.request

from replacement_preflight import ASSETS, OLD_COMMIT, OLD_RELEASE, OLD_TAG, TAG, BACKUP_ARCHIVE, BACKUP_MANIFEST
from replacement_plan import OLD_TREE, _plan_from_verified, old_preflight_expected
from actions_ciphertext_intake import canonical, strict_json, NoRedirect
from sign_verified_candidate import read_small, digest, MAX_ASSET

REPO="ojbkxc/Pixh"
REPO_ID=1519224815
OWNER_ID=48278853
API="https://api.github.com/repos/"+REPO
UPLOAD="https://uploads.github.com/repos/"+REPO
GIT_URL="https://github.com/"+REPO+".git"
TOKEN_ENV="PIXH_PUBLICATION_WRITE_TOKEN"
OID=re.compile(r"[0-9a-f]{40}\Z")
SHA=re.compile(r"[0-9a-f]{64}\Z")
NUMBER=re.compile(r"[1-9][0-9]{0,18}\Z")
META=256*1024
OLD_FIELDS=("name","body","target_commitish","draft","prerelease","immutable","tag_name","id")


class Refused(ValueError):
    pass


def check(value,reason):
    if not value:
        raise Refused(reason)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def oid(raw):
    return hashlib.sha1(b"tag "+str(len(raw)).encode("ascii")+b"\0"+raw).hexdigest()


@dataclass(frozen=True,order=True)
class Asset:
    id:int
    name:str
    bytes:int
    sha256:str
    label:str|None
    content_type:str


@dataclass(frozen=True)
class State:
    release_id:int
    name:str
    body:str
    target_commitish:str
    draft:bool
    prerelease:bool
    immutable:bool
    tag_name:str
    tag_object:str
    source:str
    tree:str
    assets:tuple[Asset,...]


def asset_row(a):
    check(type(a) is dict and type(a.get("id")) is int and a["id"]>0
          and type(a.get("size")) is int and 0<a["size"]<=MAX_ASSET
          and type(a.get("name")) is str and re.fullmatch(r"[A-Za-z0-9._-]{1,200}",a["name"])
          and isinstance(a.get("digest"),str) and re.fullmatch(r"sha256:[0-9a-f]{64}",a["digest"])
          and a.get("state")=="uploaded" and type(a.get("content_type")) is str
          and (a.get("label") is None or type(a["label"]) is str),"asset-row")
    return Asset(a["id"],a["name"],a["size"],a["digest"][7:],a.get("label"),a["content_type"])


def state_from(release,tag_object,source,tree):
    check(type(release) is dict and release.get("id")==OLD_RELEASE
          and release.get("tag_name")==TAG and release.get("immutable") is False
          and type(release.get("draft")) is bool and release.get("prerelease") is False
          and all(type(release.get(k)) is str for k in ("name","body","target_commitish"))
          and all(isinstance(x,str) and OID.fullmatch(x) for x in (tag_object,source,tree))
          and type(release.get("assets")) is list and len(release["assets"])<=14,"release-shape")
    assets=tuple(sorted(asset_row(a) for a in release["assets"]))
    check(len({a.id for a in assets})==len(assets)==len({a.name for a in assets}),"asset-duplicates")
    return State(OLD_RELEASE,release["name"],release["body"],release["target_commitish"],
                 release["draft"],release["prerelease"],False,TAG,tag_object,source,tree,assets)


def with_assets(state,assets):
    return replace(state,assets=tuple(sorted(assets)))


def get_asset(state,id):
    found=[a for a in state.assets if a.id==id]
    check(len(found)==1,"asset-id")
    return found[0]


def exact_bytes(path,record):
    check(digest(path,record["bytes"])==(record["bytes"],record["sha256"]),"local-asset")


@dataclass(frozen=True)
class Prepared:
    context:dict
    plan:dict
    old:State
    old_paths:dict
    new_paths:dict
    new_records:dict
    old_raw:bytes
    new_raw:bytes
    new_tag:str
    new_name:str
    new_body:str


def prepare(ctx,temp,plan_sha,rollback_sha,signed_sha,key_fingerprint,tagger_epoch):
    """Trusted earlier step digests plus *fresh actual local crypto/bytes*."""
    from publisher_rollback import OLD_RELEASE_METADATA_SHA256, verify_fresh_rollback, release_metadata_digest
    from signing_handoff import verify_signed_intake
    from hosted_protected_publisher import trusted_local
    from hosted_protected_signer import TAURI_EXE, MINISIGN_EXE
    check(all(isinstance(v,str) and SHA.fullmatch(v) for v in (plan_sha,rollback_sha,signed_sha,key_fingerprint)),
          "trusted-digests")
    plan_dir=temp/"pixh-publisher-plan"
    plan_raw=read_small(plan_dir/"replacement-plan.json",META)
    check(sha(plan_raw)==plan_sha,"plan-sha")
    plan=strict_json(plan_raw)
    check(plan_raw==canonical(plan),"plan-canonical")
    incoming,envelope,handoffs=trusted_local(temp,ctx)
    signed_root=temp/"pixh-publisher-verified"
    signed_raw=read_small(signed_root/"signed-set.json",META)
    check(sha(signed_raw)==signed_sha==envelope["signedSetSha256"],"signed-set-sha")
    tools=temp/"pixh-publisher-tools"
    verified=verify_signed_intake(root=signed_root/"targets",trusted_digests=handoffs,
        expected_source=ctx["sourceCommit"],signer_sha256=TAURI_EXE,
        public_key=tools/"updater-public.key",key_fingerprint=key_fingerprint,
        verifier=tools/"minisign",verifier_sha256=MINISIGN_EXE)
    rollback=temp/"pixh-publisher-rollback"
    fresh=verify_fresh_rollback(rollback,ctx["sourceCommit"],rollback_sha,OLD_RELEASE_METADATA_SHA256)
    rebuilt=_plan_from_verified(preflight=old_preflight_expected(ctx["sourceCommit"]),
        context=ctx,signed_raw=signed_raw,verified_signed=verified,
        trusted_signed_set_sha256=signed_sha,trusted_handoffs=handoffs,
        backup={"archiveSha256":BACKUP_ARCHIVE,"manifestSha256":BACKUP_MANIFEST,
                "originalExternalBackupBytesVerifiedHere":False},fresh_rollback=fresh,
        signer_sha256=TAURI_EXE,key_fingerprint=key_fingerprint,verifier_sha256=MINISIGN_EXE)
    check(rebuilt==plan and plan["publicationAuthorized"] is False,"plan-reverification")
    check(read_small(signed_root/"signed-set.json",META)==signed_raw,"signed-set-changed")
    restoration=strict_json(read_small(rollback/"release-restoration.json",META))
    check(release_metadata_digest(restoration)==OLD_RELEASE_METADATA_SHA256,"restoration-pin")
    old=state_from(restoration,OLD_TAG,OLD_COMMIT,OLD_TREE)
    check(not old.draft and {a.id:(a.name,a.bytes,a.sha256) for a in old.assets}==ASSETS,"old-release-pins")
    old_paths={a.name:rollback/"assets"/a.name for a in old.assets}
    new_records={a["name"]:a for a in plan["newAssets"]}
    check(len(new_records)==9 and len(plan["newAssets"])==9,"new-nine-assets")
    new_paths={"SHA256SUMS.txt":plan_dir/"SHA256SUMS.txt"}
    for row in verified["targets"]:
        for field in ("asset","signature"):
            new_paths[row[field]]=signed_root/"targets"/row["target"]/row[field]
    check(set(new_paths)==set(new_records),"new-asset-paths")
    for name,record in new_records.items():
        exact_bytes(new_paths[name],record)
    check(read_small(new_paths["SHA256SUMS.txt"],4096)==plan["checksumFileText"].encode("ascii"),"checksums")
    for a in old.assets:
        exact_bytes(old_paths[a.name],{"bytes":a.bytes,"sha256":a.sha256})
    old_raw=read_small(rollback/"tag-object.raw",META)
    check(oid(old_raw)==OLD_TAG,"old-tag-object")
    check(type(tagger_epoch) is int and 0<tagger_epoch<2**63,"tagger-epoch")
    new_raw=(f"object {ctx['sourceCommit']}\ntype commit\ntag {TAG}\n"
             f"tagger Pixh Release <github-actions[bot]@users.noreply.github.com> {tagger_epoch} +0000\n\n"
             f"Pixh v1.0.1 replacement\nSource: {ctx['sourceCommit']}\nRun: {ctx['runId']}/{ctx['runAttempt']}\n").encode("ascii")
    check(oid(new_raw)!=OLD_TAG,"new-tag")
    name="Pixh v1.0.1"
    body=(f"Pixh v1.0.1 same-version replacement.\n\n"
          f"- Source commit: `{ctx['sourceCommit']}`\n"
          f"- Exact tested build run: `{ctx['runId']}/{ctx['runAttempt']}`\n"
          f"- Detached updater-format signatures independently verified for all four installers.\n"
          f"- Windows Authenticode, Apple Developer ID/notarization and automatic updater are NOT verified/enabled.\n"
          f"- Manually reinstall this same version. Existing old downloads are unchanged.\n"
          f"- Public-key fingerprint: `{key_fingerprint}`\n"
          f"- Signed-set SHA-256: `{signed_sha}`\n\n"
          "Verify SHA256SUMS.txt and the detached .sig file for the selected installer.\n")
    return Prepared(ctx,plan,old,old_paths,new_paths,new_records,old_raw,new_raw,oid(new_raw),name,body)


def cdn(url):
    u=urllib.parse.urlsplit(url)
    return u.scheme=="https" and u.port in (None,443) and not u.username and not u.password and not u.fragment \
        and u.hostname in ("release-assets.githubusercontent.com","objects.githubusercontent.com") \
        and not any(ord(c)<33 or ord(c)==127 for c in url)


class LiveBackend:
    """Narrow concrete API+Git adapter; no credentials in CLI argv or logs."""
    def __init__(self,token,workspace,ctx):
        check(type(token) is str and 1<=len(token)<=4096 and
              all(33<=ord(c)<=126 for c in token),"write-token")
        self.token=token
        self.workspace=workspace
        self.ctx=ctx
        self.opener=urllib.request.build_opener(urllib.request.ProxyHandler({}),NoRedirect())

    def headers(self,auth=True,accept="application/vnd.github+json"):
        h={"Accept":accept,"X-GitHub-Api-Version":"2026-03-10","User-Agent":"Pixh-protected-publisher"}
        if auth:h["Authorization"]="Bearer "+self.token
        return h

    @contextmanager
    def request(self,method,url,*,auth=True,headers=None,data=None,allow_cdn=False,missing=False):
        u=urllib.parse.urlsplit(url)
        check(u.scheme=="https" and u.port in (None,443) and not u.username and not u.password
              and ((u.hostname=="api.github.com" or u.hostname=="uploads.github.com")
                   and (u.path.startswith("/repos/"+REPO+"/")
                        or (method=="GET" and u.path=="/repos/"+REPO))
                   or (not auth and method=="GET" and u.hostname=="github.com"
                       and u.path.startswith("/"+REPO+"/releases/download/"+TAG+"/"))),"request-scope")
        req=urllib.request.Request(url,method=method,headers=headers or self.headers(auth),data=data)
        try:
            r=self.opener.open(req,timeout=90)
        except urllib.error.HTTPError as e:
            if missing and e.code==404:
                e.close();yield None;return
            if not allow_cdn or method!="GET" or e.code not in (302,303,307,308):
                e.close();raise Refused("github-http-refused") from None
            loc=e.headers.get("Location","");e.close()
            check(cdn(loc),"cdn-refused")
            try:
                r=self.opener.open(urllib.request.Request(loc,method="GET",
                  headers={"User-Agent":"Pixh-protected-publisher"}),timeout=90)
            except urllib.error.URLError:
                raise Refused("cdn-download-refused") from None
        except urllib.error.URLError:
            raise Refused("github-network-refused") from None
        with r:
            yield r

    def json(self,path,method="GET",value=None,auth=True,missing=False):
        headers=self.headers(auth)
        data=None
        if value is not None:
            headers["Content-Type"]="application/json";data=canonical(value)
        with self.request(method,API+path,auth=auth,headers=headers,data=data,missing=missing) as r:
            if r is None:return None
            if method=="DELETE":
                check(r.status==204,"delete-status");return None
            check(r.status in (200,201),"json-status")
            raw=r.read(META+1);check(len(raw)<=META,"json-size")
        return strict_json(raw)

    def snapshot(self,public=False):
        # Public endpoint is only used after hide/publish; auth snapshot by ID.
        rel=self.json("/releases/tags/"+TAG if public else f"/releases/{OLD_RELEASE}",
                      auth=not public,missing=public)
        if rel is None:return None
        ref=self.json("/git/ref/tags/"+TAG,auth=not public)
        check(ref.get("ref")=="refs/tags/"+TAG and ref.get("object",{}).get("type")=="tag","tag-ref")
        tag=ref["object"]["sha"]
        check(OID.fullmatch(tag),"tag-oid")
        obj=self.json("/git/tags/"+tag,auth=not public)
        check(obj.get("sha")==tag and obj.get("tag")==TAG and obj.get("object",{}).get("type")=="commit","tag-object")
        source=obj["object"]["sha"];check(OID.fullmatch(source),"tag-source")
        commit=self.json("/git/commits/"+source,auth=not public)
        check(commit.get("sha")==source,"commit-scope")
        return state_from(rel,tag,source,commit["tree"]["sha"])

    def verify_repository(self,public_check=False):
        for auth in ((True,False) if public_check else (True,)):
            with self.request("GET",API,auth=auth,headers=self.headers(auth)) as r:
                check(r.status==200,"repository-status")
                raw=r.read(META+1);check(len(raw)<=META,"repository-size")
            repo=strict_json(raw);owner=repo.get("owner",{})
            check(repo.get("id")==REPO_ID and repo.get("full_name")==REPO
                  and repo.get("visibility")=="public" and repo.get("private") is False
                  and repo.get("archived") is False and owner.get("login")=="ojbkxc"
                  and owner.get("id")==OWNER_ID,"repository-visibility-owner")

    def verify_owner_run(self):
        self.verify_repository(public_check=True)
        # GITHUB_TOKEN authenticates API/App, not a human identity; owner actor
        # is verified separately against authoritative run + repo owner ID.
        r=self.json("/actions/runs/"+self.ctx["runId"])
        check(r.get("id")==int(self.ctx["runId"]) and r.get("run_attempt")==int(self.ctx["runAttempt"])
              and r.get("event")=="workflow_dispatch" and r.get("head_branch")=="main"
              and r.get("head_sha")==self.ctx["sourceCommit"] and r.get("path")==".github/workflows/release.yml"
              and r.get("name")=="Pixh release candidate verification"
              and r.get("status") in ("in_progress","queued") and r.get("conclusion") is None,
              "publisher-run")
        for k in ("actor","triggering_actor"):
            a=r.get(k,{})
            check(a.get("login")=="ojbkxc" and a.get("id")==OWNER_ID,"publisher-owner-actor")
        for k in ("repository","head_repository"):
            a=r.get(k,{})
            check(a.get("full_name")==REPO and a.get("id")==REPO_ID,"publisher-repository")
        self.main_exact()

    def main_exact(self):
        ref=self.json("/git/ref/heads/main")
        check(ref.get("ref")=="refs/heads/main" and ref.get("object",{}).get("type")=="commit"
              and ref["object"].get("sha")==self.ctx["sourceCommit"],"main-moved")

    def exact_download(self,a,public=False):
        h=hashlib.sha256();n=0
        if public:
            url="https://github.com/"+REPO+"/releases/download/"+TAG+"/"+urllib.parse.quote(a.name,safe="")
            headers={"User-Agent":"Pixh-protected-publisher"}
        else:
            url=API+f"/releases/assets/{a.id}"
            headers=self.headers(True,"application/octet-stream")
        with self.request("GET",url,auth=not public,headers=headers,allow_cdn=True) as r:
            check(r.status==200,"asset-get")
            while chunk:=r.read(65536):
                n+=len(chunk);check(n<=a.bytes,"asset-download-size");h.update(chunk)
        check((n,h.hexdigest())==(a.bytes,a.sha256),"asset-download-digest")

    def patch_release(self,**fields):
        check(set(fields)<= {"name","body","draft","prerelease"},"release-patch-fields")
        self.json(f"/releases/{OLD_RELEASE}","PATCH",fields)

    def upload(self,name,path,record,label=None,content_type="application/octet-stream"):
        exact_bytes(path,record)
        check(re.fullmatch(r"[A-Za-z0-9._-]{1,200}",name),"upload-name")
        q={"name":name}
        if label is not None:q["label"]=label
        url=UPLOAD+f"/releases/{OLD_RELEASE}/assets?"+urllib.parse.urlencode(q)
        headers=self.headers();headers.update({"Content-Type":content_type,"Content-Length":str(record["bytes"])})
        with path.open("rb") as f,self.request("POST",url,headers=headers,data=f) as r:
            check(r.status==201,"upload-status");raw=r.read(META+1);check(len(raw)<=META,"upload-response-size")
        result=asset_row(strict_json(raw))
        exact_bytes(path,record)
        check((result.name,result.bytes,result.sha256,result.label,result.content_type)==(name,record["bytes"],record["sha256"],label,content_type),
              "upload-response")
        return result

    def rename(self,id,name):
        check(type(id) is int and id>0 and re.fullmatch(r"[A-Za-z0-9._-]{1,200}",name),"rename-identity")
        self.json(f"/releases/assets/{id}","PATCH",{"name":name})

    def delete(self,id):
        check(type(id) is int and id>0,"delete-identity")
        self.json(f"/releases/assets/{id}","DELETE")

    def git(self,*argv,raw=None,auth=False):
        env={"PATH":os.environ.get("PATH",""),"GIT_CONFIG_NOSYSTEM":"1","GIT_CONFIG_GLOBAL":"/dev/null",
             "GIT_TERMINAL_PROMPT":"0","LC_ALL":"C"}
        if auth:
            # Purpose-limited Git child only. No credential in argv/URL/log.
            header="Authorization: Basic "+base64.b64encode(("x-access-token:"+self.token).encode()).decode("ascii")
            env.update({"GIT_CONFIG_COUNT":"3","GIT_CONFIG_KEY_0":"http.https://github.com/.extraHeader",
                        "GIT_CONFIG_VALUE_0":"","GIT_CONFIG_KEY_1":"http.https://github.com/.extraHeader",
                        "GIT_CONFIG_VALUE_1":header,"GIT_CONFIG_KEY_2":"credential.helper","GIT_CONFIG_VALUE_2":""})
        try:
            r=subprocess.run(["git","-c","core.fsmonitor=false","-c","http.followRedirects=false",
                "-c","core.hooksPath=/dev/null","-c","http.proxy=","-C",str(self.workspace),*argv],
                input=raw,env=env,check=True,stdout=subprocess.PIPE,stderr=subprocess.DEVNULL,timeout=90)
        except (subprocess.SubprocessError,OSError):
            raise Refused("git-operation-refused") from None
        return r.stdout

    def prepare_tags(self,p):
        check(self.git("rev-parse","HEAD","HEAD^{tree}").decode().split()==
              [self.ctx["sourceCommit"],self.ctx["sourceTree"]]
              and not self.git("status","--porcelain","--untracked-files=no"),"publisher-checkout")
        for raw,expected,commit in ((p.old_raw,OLD_TAG,OLD_COMMIT),(p.new_raw,p.new_tag,self.ctx["sourceCommit"])):
            check(self.git("cat-file","-t",commit).strip()==b"commit","tag-target-not-local")
            check(self.git("mktag",raw=raw).decode().strip()==expected
                  and self.git("cat-file","tag",expected)==raw,"local-annotated-tag")

    def cas_tag(self,old,new):
        check(OID.fullmatch(old) and OID.fullmatch(new) and old!=new,"tag-lease-shape")
        # No blind force, no deletion, no branch mutation, exactly this tag ref.
        self.git("push","--porcelain","--force-with-lease=refs/tags/"+TAG+":"+old,
                 GIT_URL,new+":refs/tags/"+TAG,auth=True)


class Engine:
    def __init__(self,b,p,progress=None):
        self.b=b;self.p=p;self.current=p.old;self.progress=progress
        self.prefix=f"pixh-v101-maint-{p.context['runId']}-{p.context['runAttempt']}-"
        self.old_names={a.id:self.prefix+"old-"+a.name for a in p.old.assets}
        self.new_names={n:self.prefix+"new-"+n for n in p.new_records}
        self.new_ids={}
        self.new_assets={}
        self.stage="PREFLIGHT"
        self.hide_attempted=False
        self.hidden_owned=False
        self.publish_attempted=False
        self.rollback_publish_attempted=False
        self.rollback_started=False
        self.pending=None

    def progress_state(self,phase,state,pending=None):
        if self.progress is None:return
        assets=[{"id":a.id,"name":a.name,"bytes":a.bytes,"sha256":a.sha256} for a in state.assets]
        # Public identifiers/digests only. Exact metadata is hashed, not raw
        # release body, labels, URLs, credentials or any installer contents.
        identity={"releaseId":state.release_id,"tagObject":state.tag_object,
                  "sourceCommit":state.source,"sourceTree":state.tree,"draft":state.draft,
                  "nameSha256":sha(state.name.encode("utf-8")),
                  "bodySha256":sha(state.body.encode("utf-8")),
                  "targetCommitish":state.target_commitish,"prerelease":state.prerelease,
                  "immutable":state.immutable,"tagName":state.tag_name,
                  "assets":[dict(r,labelSha256=sha(canonical(a.label)),contentTypeSha256=sha(a.content_type.encode("utf-8")))
                            for r,a in zip(assets,state.assets)]}
        row={"schema":"pixh-v101-maintenance-progress-v1",**self.p.context,
             "stage":self.stage,"phase":phase,"rollback":self.rollback_started,"releaseId":state.release_id,
             "tagObject":state.tag_object,"releaseSourceCommit":state.source,
             "draft":state.draft,"stateSha256":sha(canonical(identity)),"assets":assets}
        if pending is not None:
            after=pending["after"];spec=pending["upload"]
            if after is not None:
                row["expectedTagObject"]=after.tag_object
                row["expectedDraft"]=after.draft
                row["expectedAssets"]=[{"id":a.id,"name":a.name,"bytes":a.bytes,"sha256":a.sha256}
                                       for a in after.assets]
            if spec is not None:
                name,r,_,_=spec
                row["expectedUpload"]={"name":name,"bytes":r["bytes"],"sha256":r["sha256"]}
        self.progress(row)

    def state(self,expected):
        check(self.b.snapshot()==expected,"state-changed")

    def hidden(self):
        self.b.verify_repository(public_check=True)
        check(self.current.draft and self.b.snapshot(public=True) is None,"release-not-hidden")

    def transition(self,expected,call,upload_spec=None):
        self.b.verify_repository()
        self.state(self.current)
        # Persist exact expected pre/post state in memory BEFORE any call.
        # Dynamic upload result may add exactly one new expected asset only.
        check(self.pending is None,"pending-operation")
        check((upload_spec is not None)==callable(expected),"pending-operation-shape")
        self.pending={"before":self.current,
                      "after":None if upload_spec is not None else expected,
                      "upload":upload_spec,"acknowledged":False}
        self.progress_state("before-write",self.current,self.pending)
        result=call()
        self.pending["acknowledged"]=True
        after=expected(result) if upload_spec is not None else expected
        self.pending["after"]=after
        self.state(after)
        self.current=after
        self.pending=None
        self.progress_state("confirmed-write",self.current)
        return result

    def reconcile_for_rollback(self,observed):
        # Rollback is permitted only after an exact confirmed post-state or
        # an unchanged last *confirmed* state if no write is pending.
        if self.pending is None:
            check(observed==self.current,"rollback-foreign-state")
            return
        before=self.pending["before"]
        after=self.pending["after"]
        spec=self.pending["upload"]
        if after is None:
            check(spec is not None,"rollback-pending-post-state")
            name,r,label,content_type=spec
            ids={a.id for a in before.assets}
            extra=[a for a in observed.assets if a.id not in ids]
            check(len(extra)==1,"rollback-upload-ambiguous")
            a=extra[0]
            check((a.name,a.bytes,a.sha256,a.label,a.content_type)==
                  (name,r["bytes"],r["sha256"],label,content_type),"rollback-upload-identity")
            after=with_assets(before,[*before.assets,a])
        check(after!=before and observed==after,"rollback-pending-not-exact-post")
        if spec is not None:
            name,r,label,content_type=spec
            extras=[a for a in after.assets if a.id not in {x.id for x in before.assets}]
            check(len(extras)==1,"rollback-upload-extra")
            a=extras[0]
            canonical_names=[n for n,temp in self.new_names.items() if temp==name]
            check(len(canonical_names)==1 and self.stage=="STAGE_NEW"
                  and canonical_names[0] not in self.new_ids
                  and (a.name,a.bytes,a.sha256,a.label,a.content_type)==
                      (name,r["bytes"],r["sha256"],label,content_type),"rollback-upload-scope")
            n=canonical_names[0]
            self.new_ids[n]=a.id;self.new_assets[n]=a
        self.current=after
        self.pending=None
        self.progress_state("reconciled-exact-post-state",self.current)

    def patch(self,**fields):
        self.transition(replace(self.current,**fields),lambda:self.b.patch_release(**fields))

    def rename(self,a,name):
        self.transition(with_assets(self.current,[replace(x,name=name) if x.id==a.id else x for x in self.current.assets]),
                        lambda:self.b.rename(a.id,name))

    def upload(self,name,path,record,label=None,content_type="application/octet-stream"):
        def expected(a):
            check(a.id not in {x.id for x in self.current.assets} and a.name==name
                  and (a.bytes,a.sha256,a.label,a.content_type)==(record["bytes"],record["sha256"],label,content_type),"new-asset-id")
            return with_assets(self.current,[*self.current.assets,a])
        return self.transition(expected,lambda:self.b.upload(name,path,record,label,content_type),
                               upload_spec=(name,record,label,content_type))

    def delete(self,a):
        self.transition(with_assets(self.current,[x for x in self.current.assets if x.id!=a.id]),
                        lambda:self.b.delete(a.id))

    def tag(self,tag,source,tree):
        prior=self.current.tag_object
        self.transition(replace(self.current,tag_object=tag,source=source,tree=tree),
                        lambda:self.b.cas_tag(prior,tag))

    def all_download(self,assets,public=False):
        for a in assets:self.b.exact_download(a,public=public)

    def check_canonical_new(self,allow_old):
        by_name={a.name:a for a in self.current.assets}
        check(set(by_name)==set(self.p.new_records)|(set(self.old_names.values()) if allow_old else set()),
              "new-exact-asset-set")
        for name,r in self.p.new_records.items():
            a=by_name[name]
            check(a.id==self.new_ids[name] and a==replace(self.new_assets[name],name=name)
                  and (a.bytes,a.sha256)==(r["bytes"],r["sha256"]),"promoted-new-identity")
        self.all_download([by_name[n] for n in self.p.new_records])
        self.state(self.current)

    def run(self):
        try:
            self.b.verify_owner_run()
            self.b.prepare_tags(self.p)
            self.state(self.p.old)
            check(self.b.snapshot(public=True)==self.p.old,"old-public-state")
            self.all_download(self.p.old.assets)
            self.state(self.p.old)
            self.stage="HIDE"
            self.hide_attempted=True
            self.patch(draft=True)
            self.hidden()
            self.hidden_owned=True
            self.stage="STAGE_NEW"
            for name,r in self.p.new_records.items():
                new=self.upload(self.new_names[name],self.p.new_paths[name],r)
                self.new_ids[name]=new.id
                self.new_assets[name]=new
            self.all_download([get_asset(self.current,id) for id in self.new_ids.values()])
            self.state(self.current);self.hidden()
            self.stage="RENAME_OLD"
            for old in self.p.old.assets:self.rename(get_asset(self.current,old.id),self.old_names[old.id])
            self.stage="PROMOTE_NEW"
            for name,id in self.new_ids.items():self.rename(get_asset(self.current,id),name)
            self.check_canonical_new(allow_old=True)
            self.b.main_exact()
            self.stage="MOVE_TAG"
            self.tag(self.p.new_tag,self.p.context["sourceCommit"],self.p.context["sourceTree"])
            self.patch(name=self.p.new_name,body=self.p.new_body)
            # Only now: all new canonical bytes read back and exact new tag,
            # hidden draft, old backups still present and rollback bytes local.
            self.check_canonical_new(allow_old=True);self.hidden()
            self.b.main_exact()
            self.stage="REMOVE_OLD_TEMP"
            for old in self.p.old.assets:self.delete(get_asset(self.current,old.id))
            self.check_canonical_new(allow_old=False);self.hidden()
            self.b.main_exact()
            self.stage="PUBLISH"
            # Irreversible attempt fence, even if API call never acknowledges.
            # No mutation can safely follow ambiguous publication visibility.
            self.publish_attempted=True
            self.patch(draft=False)
            self.stage="PUBLIC_READBACK"
            self.public_success()
            return self.receipt("verified-replacement-published",False)
        except Exception:
            # A stale draft GET + public 404 can precede a delayed PATCH
            # publishing the release. This path is exclusively read-only.
            if self.publish_attempted:
                # If the write acknowledged or a public verification already
                # ran, any stale/failed readback is a terminal uncertainty.
                # Only an unacknowledged write gets one read-only reconciliation.
                if self.pending is None or self.pending["acknowledged"]:
                    return self.receipt("publication-state-uncertain-maintenance-required",False)
                try:
                    self.current=self.b.snapshot()
                    self.public_success()
                    return self.receipt("verified-replacement-published",False)
                except Exception:
                    return self.receipt("publication-state-uncertain-maintenance-required",False)
            if self.hide_attempted and not self.hidden_owned:
                # A latent hide may still land after stale public pre-state.
                return self.receipt("publication-state-uncertain-maintenance-required",False)
            try:
                self.b.verify_repository()
                observed=self.b.snapshot()
                if not self.hide_attempted and self.pending is None and observed==self.p.old and self.b.snapshot(public=True)==self.p.old:
                    self.current=observed
                    return self.receipt("old-release-unchanged",False)
                check(self.hidden_owned and observed.draft,"unconfirmed-hidden-rollback")
                # Accept ONLY exact positive post-state of the pending write;
                # stale pre-state, foreign removal/upload or partial state
                # might still change later. Never mutate on ambiguity.
                self.reconcile_for_rollback(observed)
                self.rollback_started=True
                self.rollback(self.current)
                return self.receipt("replacement-rolled-back",True)
            except Exception:
                return self.receipt("publication-state-uncertain-maintenance-required",self.rollback_started)

    def public_success(self):
        self.b.verify_repository(public_check=True)
        check(self.current.release_id==self.p.old.release_id and self.current.tag_name==self.p.old.tag_name
              and self.current.target_commitish==self.p.old.target_commitish
              and not self.current.prerelease and not self.current.immutable
              and not self.current.draft and self.current.tag_object==self.p.new_tag
              and self.current.source==self.p.context["sourceCommit"] and self.current.tree==self.p.context["sourceTree"]
              and self.current.name==self.p.new_name and self.current.body==self.p.new_body,"published-new-state")
        self.check_canonical_new(allow_old=False)
        check(self.b.snapshot(public=True)==self.current,"public-state")
        self.all_download(self.current.assets,public=True)
        self.state(self.current)

    def rollback(self,observed):
        p=self.p
        check(observed.draft and self.b.snapshot(public=True) is None
              and observed.release_id==p.old.release_id and observed.tag_name==p.old.tag_name
              and observed.target_commitish==p.old.target_commitish and not observed.immutable and not observed.prerelease
              and (observed.name,observed.body) in ((p.old.name,p.old.body),(p.new_name,p.new_body))
              and (observed.tag_object,observed.source,observed.tree) in
                  ((OLD_TAG,OLD_COMMIT,OLD_TREE),(p.new_tag,p.context["sourceCommit"],p.context["sourceTree"])),
              "rollback-state-outside-transaction")
        old_ids={a.id:a for a in p.old.assets}
        by_new_id={id:n for n,id in self.new_ids.items()}
        new=[];remain={}
        for a in observed.assets:
            if a.id in old_ids:
                old=old_ids[a.id]
                check(a.name in (old.name,self.old_names[old.id]) and
                      (a.bytes,a.sha256,a.label,a.content_type)==(old.bytes,old.sha256,old.label,old.content_type),
                      "rollback-old-identity")
                remain[old.name]=a
            else:
                # Unknown uploads were reconciled against exact pre/post state
                # above, so only registered, exact metadata IDs are legal here.
                check(a.id in by_new_id,"rollback-unknown-asset")
                n=by_new_id[a.id]
                check(a.name in (n,self.new_names[n]) and a==replace(self.new_assets[n],name=a.name),
                      "rollback-new-identity")
                new.append(a)
        check(set(remain)==set(p.old_paths) or self.stage in ("REMOVE_OLD_TEMP","PUBLISH","PUBLIC_READBACK"),
              "rollback-unexpected-missing-old-asset")
        check(observed==self.current and self.pending is None,"rollback-confirmed-state")
        self.b.verify_repository()
        self.hidden()
        # Preserve all local backup bytes and remove only identified new assets.
        for a in new:self.delete(a)
        for old in p.old.assets:
            if old.name in remain:
                a=get_asset(self.current,remain[old.name].id)
                if a.name!=old.name:self.rename(a,old.name)
            else:
                a=self.upload(old.name,p.old_paths[old.name],{"bytes":old.bytes,"sha256":old.sha256},old.label,old.content_type)
                check(a.content_type==old.content_type,"rollback-content-type")
        if self.current.tag_object!=OLD_TAG:self.tag(OLD_TAG,OLD_COMMIT,OLD_TREE)
        if (self.current.name,self.current.body)!=(p.old.name,p.old.body):
            self.patch(name=p.old.name,body=p.old.body)
        by_name={a.name:a for a in self.current.assets}
        check(set(by_name)==set(p.old_paths),"rollback-asset-set")
        for old in p.old.assets:
            a=by_name[old.name]
            check((a.bytes,a.sha256,a.label,a.content_type)==(old.bytes,old.sha256,old.label,old.content_type),
                  "rollback-byte-identity")
        self.all_download(self.current.assets);self.hidden()
        self.rollback_publish_attempted=True
        self.patch(draft=False)
        check(self.b.snapshot(public=True)==self.current,"rollback-public-state")
        self.all_download(self.current.assets,public=True);self.state(self.current)

    def receipt(self,status,rollback):
        public_proven=status in ("verified-replacement-published","replacement-rolled-back")
        result={"schema":"pixh-v101-publication-result-v1",**self.p.context,"status":status,
                "lastStage":self.stage,"releaseId":OLD_RELEASE,
                "oldTagObject":OLD_TAG,"newTagObject":self.p.new_tag,
                "signedSetSha256":self.p.plan.get("signedSetSha256"),
                "rollbackAttempted":rollback,
                "hideAttempted":self.hide_attempted,
                "publishAttempted":self.publish_attempted,
                "rollbackPublishAttempted":self.rollback_publish_attempted,
                "atomicReplacement":False,"oldAssetIdsGuaranteedRestored":False,
                "publicationVerified":status=="verified-replacement-published",
                "publicDownloadVerified":public_proven,
                "osCodeSigningVerified":False,"automaticUpdaterVerified":False}
        if public_proven:
            result["observedTagObject"]=self.current.tag_object
            result["observedSourceCommit"]=self.current.source
            result["observedAssets"]=[{"id":a.id,"name":a.name,"bytes":a.bytes,"sha256":a.sha256}
                                      for a in self.current.assets]
        return result


def main():
    parser=argparse.ArgumentParser()
    parser.add_argument("--execute-publication",action="store_true")
    parser.add_argument("--plan-sha256",required=True)
    parser.add_argument("--rollback-receipt-sha256",required=True)
    parser.add_argument("--signed-set-sha256",required=True)
    args=parser.parse_args()
    try:
        check(args.execute_publication,"explicit-execution-required")
        token=os.environ.pop(TOKEN_ENV,"")
        env=dict(os.environ)
        check(env.get("PIXH_EXECUTE_PUBLICATION")=="true" and env.get("PIXH_PUBLISH_READY")=="true"
              and env.get("GITHUB_RUN_ATTEMPT")=="1"
              and env.get("GITHUB_JOB")=="execute_publication"
              and env.get("PIXH_PUBLICATION_ENVIRONMENT")=="pixh-production-publishing"
              and env.get("GITHUB_ACTOR")=="ojbkxc"
              and env.get("GITHUB_TRIGGERING_ACTOR")=="ojbkxc" and env.get("GITHUB_ACTOR_ID")==str(OWNER_ID)
              and not any(k.upper().startswith("TAURI_SIGNING_") or k.upper() in
                 {"GH_TOKEN","GITHUB_TOKEN","PIXH_ACTIONS_READ_TOKEN","PIXH_PUBLISH_AGE_IDENTITY","PIXH_HANDOFF_AGE_IDENTITY"}
                 for k in env),"execution-environment")
        from hosted_protected_publisher import context as publisher_context
        ctx,temp=publisher_context(env,"setup") # exact reviewed publisher checkout/run; no key env
        event=Path(env["GITHUB_EVENT_PATH"])
        inputs=strict_json(read_small(event,256*1024)).get("inputs",{})
        check(inputs.get("execute_publication") in ("true",True),"execution-dispatch")
        workspace=Path(env["GITHUB_WORKSPACE"]).resolve(strict=True)
        backend=LiveBackend(token,workspace,ctx)
        backend.verify_owner_run()
        timestamp=backend.git("show","-s","--format=%ct",ctx["sourceCommit"]).decode().strip()
        check(NUMBER.fullmatch(timestamp),"source-timestamp")
        p=prepare(ctx,temp,args.plan_sha256,args.rollback_receipt_sha256,args.signed_set_sha256,
                  env["PIXH_UPDATER_KEY_FINGERPRINT"],int(timestamp))
        def progress(row):
            print("PIXH_V101_MAINTENANCE_PROGRESS_V1 "+canonical(row).decode("ascii").strip(),flush=True)
        result=Engine(backend,p,progress=progress).run()
        print(canonical(result).decode("ascii").strip())
        return 0 if result["publicationVerified"] else 1
    except Exception:
        print("Pixh guarded publication refused before verified completion.")
        return 1


if __name__=="__main__":
    raise SystemExit(main())
