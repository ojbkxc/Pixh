"""Synthetic exact GitHub transport tests for create-only publisher. No live requests."""
import hashlib
import io
import json
import os
import sys
from types import SimpleNamespace
from pathlib import Path
import tempfile
import unittest
import urllib.error
import urllib.parse
from unittest.mock import patch

import publish_v104 as p


class Response(io.BytesIO):
    def __init__(self,raw,status=200):
        super().__init__(raw);self.status=status


class Server:
    def __init__(self,test):
        self.t=test;self.ctx=test.ctx;self.ref=False;self.tag_created=False;self.release=None;self.assets=[]
        self.blobs={};self.next=100;self.writes=[];self.events=[];self.fail=None
        self.digest_delay=0;self.uploaded=None;self.clock=0;self.public_delay=0;self.list_delay=0
        self.old_id=p.OLD_RELEASE_ID;self.expected_body=p.BODY
        self.main_sha=self.ctx["sourceCommit"];self.main_sequence=[];self.compare_override=None
        self.verify_job_override=None;self.compare_calls=[]
        self.post_publish_view=None
    def now(self):return self.clock
    def sleep(self,s):self.clock+=s
    def out(self,v,status=200):return Response(p.canonical(v),status)
    def missing(self,url):raise urllib.error.HTTPError(url,404,"synthetic",{},None)
    def fault(self,url,status):raise urllib.error.HTTPError(url,status,"not logged",{},io.BytesIO(b"synthetic private response"))
    def open(self,req,timeout):
        u=urllib.parse.urlsplit(req.full_url);path=u.path;method=req.get_method();auth=bool(req.get_header("Authorization"))
        self.events.append((method,path,auth))
        if u.hostname=="github.com":
            self.t.assertFalse(auth);self.t.assertFalse(self.release["draft"])
            name=path.rsplit("/",1)[-1]
            return Response(self.blobs[next(a["id"] for a in self.assets if a["name"]==name)])
        self.t.assertIn(u.hostname,("api.github.com","uploads.github.com"))
        rel=path.removeprefix("/repos/"+p.REPO)
        if method!="GET":
            self.t.assertTrue(auth);self.writes.append((method,rel))
            self.t.assertNotIn("v1.0.1",rel);self.t.assertNotIn(str(self.old_id),rel)
        if rel=="":return self.out({"id":p.REPO_ID,"full_name":p.REPO,"visibility":"public","private":False,"archived":False,
                                      "owner":{"login":"ojbkxc","id":p.OWNER_ID}})
        if rel=="/actions/runs/"+self.ctx["runId"]:
            return self.out({"id":int(self.ctx["runId"]),"run_attempt":1,"event":"workflow_dispatch","head_branch":"main",
                "head_sha":self.ctx["sourceCommit"],"name":p.WORKFLOW,"path":p.WORKFLOW_PATH,"status":"in_progress","conclusion":None,
                "actor":{"login":"ojbkxc","id":p.OWNER_ID},"triggering_actor":{"login":"ojbkxc","id":p.OWNER_ID},
                "repository":{"id":p.REPO_ID,"full_name":p.REPO},"head_repository":{"id":p.REPO_ID,"full_name":p.REPO}})
        if rel=="/actions/runs/"+self.ctx["runId"]+"/attempts/1/jobs":
            self.t.assertTrue(auth)
            job={"id":1234,"name":p.INITIAL_VERIFY_JOB,"run_id":int(self.ctx["runId"]),
                 "head_sha":self.ctx["sourceCommit"],"head_branch":"main","workflow_name":p.WORKFLOW,
                 "status":"completed","conclusion":"success",
                 "steps":[{"name":name,"number":i+1,"status":"completed","conclusion":"success"}
                           for i,name in enumerate(p.INITIAL_VERIFY_STEPS)]}
            if self.verify_job_override is not None:return self.out(self.verify_job_override(job))
            return self.out({"total_count":1,"jobs":[job]})
        if rel=="/git/ref/heads/main":
            sha=self.main_sequence.pop(0) if self.main_sequence else self.main_sha
            return self.out({"ref":"refs/heads/main","object":{"type":"commit","sha":sha}})
        if rel.startswith("/compare/"):
            self.t.assertTrue(auth)
            source,head=rel.removeprefix("/compare/").split("...")
            self.compare_calls.append((source,head));self.t.assertFalse(u.query)
            base={"base_commit":{"sha":source},"merge_base_commit":{"sha":source},
                  "status":"ahead","behind_by":0,"ahead_by":1,"total_commits":1,
                  "commits":[{"sha":head}]}
            if self.compare_override is not None:base=self.compare_override(source,head,base)
            return self.out(base)
        if rel=="/git/commits/"+self.ctx["sourceCommit"]:
            return self.out({"sha":self.ctx["sourceCommit"],"tree":{"sha":self.ctx["sourceTree"]},
                             "committer":{"date":"2027-01-01T00:00:00Z"}})
        if rel=="/git/ref/tags/"+p.TAG:
            if not self.ref:self.missing(req.full_url)
            return self.out({"ref":"refs/tags/"+p.TAG,"object":{"type":"tag","sha":"d"*40}})
        if rel=="/git/tags" and method=="POST":
            value=json.loads(req.data);self.t.assertEqual(value["tag"],p.TAG)
            self.t.assertEqual(value["object"],self.ctx["sourceCommit"])
            self.tag_created=True
            return self.out({"sha":"d"*40,"tag":p.TAG,"object":{"type":"commit","sha":self.ctx["sourceCommit"]}},201)
        if rel=="/git/tags/"+"d"*40:
            return self.out({"sha":"d"*40,"tag":p.TAG,"object":{"type":"commit","sha":self.ctx["sourceCommit"]}})
        if rel=="/git/refs" and method=="POST":
            self.t.assertTrue(self.tag_created);self.t.assertFalse(self.ref)
            self.t.assertEqual(json.loads(req.data),{"ref":"refs/tags/"+p.TAG,"sha":"d"*40})
            self.ref=True
            if self.fail=="tag-unknown":self.fault(req.full_url,502)
            return self.out({},201)
        if rel=="/releases" and method=="GET":
            rows=[{"tag_name":"v1.0.1"}]
            if self.fail=="draft-conflict":rows.append({"tag_name":p.TAG})
            if self.release:rows.append(self.release)
            return self.out(rows)
        if rel=="/releases" and method=="POST":
            value=json.loads(req.data);self.t.assertTrue(value["draft"]);self.t.assertEqual(value["tag_name"],p.TAG)
            self.t.assertTrue(self.ref);self.t.assertIsNone(self.release)
            # GitHub REST explicitly forbids setting a draft as latest. The
            # synthetic server rejects such a request before creating it.
            if value.get("draft") is True and value.get("make_latest") != "false":
                self.fault(req.full_url,422)
            self.t.assertEqual(value,{"tag_name":p.TAG,"target_commitish":self.ctx["sourceCommit"],
                "name":"Pixh "+p.TAG,"body":self.expected_body,"draft":True,"prerelease":False,"make_latest":"false"})
            self.release={**value,"id":333,"assets":self.assets}
            if self.fail=="draft-unknown":self.fault(req.full_url,502)
            return self.out(self.release,201)
        if rel in ("/releases/tags/"+p.TAG,"/releases/333") and method=="GET":
            if not self.release or self.release["draft"] and not auth:self.missing(req.full_url)
            if not auth and self.public_delay>0:
                self.public_delay-=1;self.missing(req.full_url)
            if auth and self.list_delay and self.uploaded is not None:
                self.list_delay-=1
                return self.out(dict(self.release,assets=[dict(a,digest=None) if a["id"]==self.uploaded["id"] else a for a in self.assets]))
            if self.post_publish_view is not None and not self.release["draft"]:
                value=self.post_publish_view(auth,rel=="/releases/tags/"+p.TAG,dict(self.release))
                return self.out(value)
            return self.out(self.release)
        if rel=="/releases/333/assets" and method=="POST":
            self.t.assertTrue(self.release["draft"])
            q=urllib.parse.parse_qs(u.query);name=q["name"][0];label=q["label"][0]
            self.t.assertEqual(name,label);self.t.assertIn(name,self.t.records)
            raw=req.data.read()
            self.t.assertEqual(int(req.get_header("Content-length")),len(raw))
            self.t.assertEqual(hashlib.sha256(raw).hexdigest(),self.t.records[name].sha256)
            self.next+=1
            a={"id":self.next,"name":name,"label":label,"size":len(raw),"state":"uploaded",
               "content_type":p.CONTENT_TYPE,"digest":"sha256:"+hashlib.sha256(raw).hexdigest()}
            self.assets.append(a);self.blobs[a["id"]]=raw;self.uploaded=a
            if self.fail=="list-delay" and len(self.assets)==1:self.list_delay=2
            if self.fail=="upload-502":
                a.update(state="starter",size=0,digest=None);self.fault(req.full_url,502)
            if self.fail=="empty-label":a["label"]=""
            if self.fail=="foreign":a["id"]=-1
            if self.digest_delay:return self.out(dict(a,digest=None),201)
            return self.out(a,201)
        if rel.startswith("/releases/assets/") and method=="GET":
            aid=int(rel.rsplit("/",1)[-1]);a=next(a for a in self.assets if a["id"]==aid)
            if req.get_header("Accept")=="application/octet-stream":return Response(self.blobs[aid])
            if self.digest_delay:
                self.digest_delay-=1
                if self.fail=="digest-foreign":return self.out(dict(a,id=aid+1,digest=None))
                if self.fail=="digest-timeout":self.digest_delay=99
                return self.out(dict(a,digest=None))
            return self.out(a)
        if rel=="/releases/333" and method=="PATCH":
            self.t.assertEqual(json.loads(req.data),{"draft":False,"make_latest":"true"})
            self.t.assertEqual(len(self.assets),9);self.t.assertTrue(self.release["draft"])
            self.release["draft"]=False
            if self.fail=="publish-unknown":self.fault(req.full_url,502)
            return self.out(self.release)
        self.t.fail(f"unexpected mock route {method} {rel}")


class PublisherTests(unittest.TestCase):
    def setUp(self):
        self.tmp=tempfile.TemporaryDirectory();self.addCleanup(self.tmp.cleanup)
        temp=Path(self.tmp.name);self.temp=temp
        self.ctx={"sourceCommit":"a"*40,"sourceTree":"b"*40,"runId":"123","runAttempt":"1","overlaySha256":"c"*64}
        rows=[]
        for target,n in p.NAMES.items():
            d=temp/"pixh-publisher-verified"/"targets"/target;d.mkdir(parents=True)
            asset=b"asset:"+n.encode();sig=b"sig:"+n.encode()
            (d/n).write_bytes(asset);(d/(n+".sig")).write_bytes(sig)
            rows.append({"target":target,"asset":n,"signature":n+".sig","assetBytes":len(asset),
                         "assetSha256":p.sha(asset),"signatureBytes":len(sig),"signatureSha256":p.sha(sig)})
        self.manifest={"schema":"pixh-private-signed-set-v1","version":p.VERSION,**self.ctx,
                       "detachedSignaturesVerified":True,"osCodeSigningVerified":False,
                       "automaticUpdaterVerified":False,"publicationAuthorized":False,"targets":rows}
        self.manifest_sha=p.sha(p.canonical(self.manifest))
        self.records=p.prepare_records(temp,self.ctx,self.manifest,self.manifest_sha)
    def run_case(self,fail=None,delay=0,public_delay=0,post_publish_view=None):
        server=Server(self);server.fail=fail;server.digest_delay=delay;server.public_delay=public_delay
        server.post_publish_view=post_publish_view
        diagnostics=[]
        backend=p.LiveBackend("synthetic-token",self.ctx,progress=diagnostics.append,now=server.now,sleep=server.sleep)
        with patch.object(backend.opener,"open",side_effect=server.open):
            result=p.execute(backend,self.records,self.manifest_sha)
        self.assertNotIn("synthetic-token",repr(diagnostics))
        return result,server,diagnostics
    def test_success_builds_new_tag_and_only_new_draft(self):
        r,s,d=self.run_case()
        self.assertTrue(r["publicationVerified"]);self.assertTrue(r["publicDownloadVerified"])
        self.assertEqual(r["tagObjectSha"],"d"*40);self.assertEqual(r["releaseId"],333)
        self.assertFalse(r["oldReleaseMutationAttempted"])
        self.assertEqual(len(r["assets"]),9)
        self.assertEqual(s.writes[:3],[("POST","/git/tags"),("POST","/git/refs"),("POST","/releases")])
        self.assertEqual(s.writes[3:12],[("POST","/releases/333/assets")]*9)
        self.assertEqual(s.writes[12:],[("PATCH","/releases/333")])
        self.assertEqual(len([x for x in s.events if "/releases/download/" in x[1]]),9)
    def test_digest_delay_same_id_then_exact(self):
        r,s,d=self.run_case(delay=2)
        self.assertTrue(r["publicationVerified"])
        self.assertEqual(sum(x["category"]=="ASSET_DIGEST_PENDING" for x in d),3)
        self.assertEqual(s.writes.count(("POST","/releases/333/assets")),9)
    def test_release_list_digest_delay_requires_same_asset(self):
        r,s,d=self.run_case("list-delay")
        self.assertTrue(r["publicationVerified"])
        self.assertEqual(sum(x["category"]=="RELEASE_ASSET_DIGEST_PENDING" for x in d),2)
        self.assertEqual(s.writes.count(("POST","/releases/333/assets")),9)
    def test_conflict_and_unknown_fail_closed(self):
        for fail,expected in (("draft-conflict",0),("tag-unknown",2),("draft-unknown",3),
                              ("upload-502",4),("empty-label",4),("foreign",4)):
            with self.subTest(fail=fail):
                r,s,d=self.run_case(fail)
                self.assertFalse(r["publicationVerified"]);self.assertFalse(r["publishAttempted"])
                self.assertEqual(len(s.writes),expected)
    def test_digest_timeout_and_foreign_stop_no_retry(self):
        for fail in ("digest-timeout","digest-foreign"):
            with self.subTest(fail=fail):
                r,s,d=self.run_case(fail,delay=2)
                self.assertFalse(r["publicationVerified"]);self.assertFalse(r["publishAttempted"])
                self.assertEqual(len(s.writes),4)
    def test_publish_unknown_one_patch_readback(self):
        r,s,d=self.run_case("publish-unknown",public_delay=2)
        self.assertTrue(r["publicationVerified"])
        self.assertEqual(s.writes.count(("PATCH","/releases/333")),1)
    def test_public_readback_waits_for_exact_stale_draft_without_replay(self):
        for auth_expected,by_tag_expected in ((True,False),(False,False),(False,True)):
            with self.subTest(auth=auth_expected,by_tag=by_tag_expected):
                stale=[True]
                def view(auth,by_tag,value):
                    if stale[0] and (auth,by_tag)==(auth_expected,by_tag_expected):
                        stale[0]=False
                        value["draft"]=True
                    return value
                r,s,d=self.run_case(post_publish_view=view)
                self.assertTrue(r["publicationVerified"])
                self.assertEqual(s.writes.count(("PATCH","/releases/333")),1)
                self.assertEqual(sum(x["category"]=="PUBLIC_VISIBILITY_PENDING" for x in d),1)
                self.assertEqual(len([x for x in s.events if "/releases/download/" in x[1]]),9)

    def test_public_readback_exact_stale_draft_timeout_never_replays(self):
        def stale(auth,by_tag,value):
            if not auth:value["draft"]=True
            return value
        r,s,d=self.run_case(post_publish_view=stale)
        self.assertFalse(r["publicationVerified"])
        self.assertEqual(r["lastStage"],"PUBLIC_READBACK")
        self.assertEqual(s.writes.count(("PATCH","/releases/333")),1)
        self.assertEqual([x["reason"] for x in d if x["category"]=="NEW_RELEASE_STOP"],["PUBLIC_VISIBILITY_TIMEOUT"])
        self.assertFalse(any("/releases/download/" in x[1] for x in s.events))

    def test_public_readback_rejects_any_mismatch_even_with_stale_draft(self):
        cases=(("id",444,"NEW_RELEASE_IDENTITY"),
               ("tag_name","foreign","NEW_RELEASE_TAG"),
               ("target_commitish","f"*40,"NEW_RELEASE_TARGET"),
               ("name","other","NEW_RELEASE_NAME"),
               ("body",p.BODY.replace("\n","\r\n"),"NEW_RELEASE_BODY"),
               ("draft","true","NEW_RELEASE_DRAFT_STATE"),
               ("prerelease",True,"NEW_RELEASE_PRERELEASE_STATE"),
               ("assets",None,"NEW_RELEASE_ASSET_SHAPE"),
               ("assets",[],"NEW_RELEASE_ASSET_COUNT"))
        for field,wrong,reason in cases:
            for auth_expected,by_tag_expected,scope in ((True,False,"authenticated-by-id"),(False,False,"anonymous-by-id"),(False,True,"anonymous-by-tag")):
                with self.subTest(field=field,scope=scope):
                    def view(auth,by_tag,value):
                        if (auth,by_tag)==(auth_expected,by_tag_expected):
                            value["draft"]=True
                            value[field]=wrong
                        return value
                    r,s,d=self.run_case(post_publish_view=view)
                    self.assertFalse(r["publicationVerified"])
                    self.assertEqual(r["lastStage"],"PUBLIC_READBACK")
                    self.assertEqual(s.writes.count(("PATCH","/releases/333")),1)
                    stops=[x["reason"] for x in d if x["category"]=="NEW_RELEASE_STOP"]
                    self.assertEqual(stops,[reason])
                    refused=[(x["view"],x["reason"]) for x in d if x["category"]=="PUBLIC_RELEASE_METADATA_REFUSED"]
                    self.assertEqual(refused,[(scope,reason)])
                    self.assertFalse(any("/releases/download/" in x[1] for x in s.events))
    def test_public_readback_stale_draft_with_wrong_asset_never_waits(self):
        for field,wrong,reason in (("id",99999,"ASSET_IDENTITY_MISMATCH"),
                                    ("digest",None,"ASSET_DIGEST_MISMATCH"),
                                    ("digest","sha256:"+"f"*64,"ASSET_DIGEST_MISMATCH")):
            with self.subTest(field=field,wrong=wrong):
                def view(auth,by_tag,value):
                    if not auth and by_tag:
                        value["draft"]=True
                        value["assets"]=[dict(value["assets"][0],**{field:wrong}),*value["assets"][1:]]
                    return value
                r,s,d=self.run_case(post_publish_view=view)
                self.assertFalse(r["publicationVerified"])
                self.assertEqual(s.writes.count(("PATCH","/releases/333")),1)
                self.assertEqual([x["reason"] for x in d if x["category"]=="NEW_RELEASE_STOP"],[reason])
                self.assertFalse(any(x["category"]=="PUBLIC_VISIBILITY_PENDING" for x in d))
                self.assertFalse(any("/releases/download/" in x[1] for x in s.events))

    def test_public_readback_final_draft_regression_refuses(self):
        observed=[0]
        def view(auth,by_tag,value):
            observed[0]+=1
            if observed[0]>3:value["draft"]=True
            return value
        r,s,d=self.run_case(post_publish_view=view)
        self.assertFalse(r["publicationVerified"])
        self.assertEqual(s.writes.count(("PATCH","/releases/333")),1)
        self.assertEqual(len([x for x in s.events if "/releases/download/" in x[1]]),9)
        self.assertEqual([x["reason"] for x in d if x["category"]=="NEW_RELEASE_STOP"],["NEW_RELEASE_DRAFT_STATE"])
    def test_checksum_and_reverify(self):
        self.assertEqual(len(self.records),9)
        raw=self.records[p.CHECKSUM].path.read_text()
        self.assertEqual(len(raw.splitlines()),8)
        for n,rec in self.records.items():
            p.verify_bytes(rec)
            if n!=p.CHECKSUM:self.assertIn(rec.sha256+"  "+n+"\n",raw)
        with self.assertRaises(p.Refused):
            p.prepare_records(self.temp,self.ctx,dict(self.manifest,version="1.0.1"),self.manifest_sha)
    def hosted_env(self):
        event=self.temp/"event.json"
        event.write_bytes(p.canonical({"inputs":{"intent":p.INTENT,"tag":p.TAG,"targets":"all",
              "source_commit":self.ctx["sourceCommit"],"handoff_source_tree":self.ctx["sourceTree"],
              "sign_after_encryption":"true","prepare_publication":"true","execute_publication":"true"}}))
        return {"GITHUB_ACTIONS":"true","CI":"true","RUNNER_ENVIRONMENT":"github-hosted",
                "GITHUB_REPOSITORY":p.REPO,"GITHUB_REPOSITORY_ID":str(p.REPO_ID),
                "GITHUB_EVENT_NAME":"workflow_dispatch","GITHUB_REF":"refs/heads/main",
                "GITHUB_WORKFLOW":p.WORKFLOW,"GITHUB_WORKFLOW_REF":p.REPO+"/"+p.WORKFLOW_PATH+"@refs/heads/main",
                "GITHUB_JOB":"execute_publication","GITHUB_ACTOR":"ojbkxc","GITHUB_ACTOR_ID":str(p.OWNER_ID),
                "GITHUB_TRIGGERING_ACTOR":"ojbkxc","PIXH_SIGNING_INTENT":p.INTENT,
                "GITHUB_EVENT_PATH":str(event),"GITHUB_SHA":self.ctx["sourceCommit"],"GITHUB_WORKFLOW_SHA":self.ctx["sourceCommit"],
                "PIXH_EXPECTED_SOURCE":self.ctx["sourceCommit"],"PIXH_EXPECTED_TREE":self.ctx["sourceTree"],
                "GITHUB_RUN_ID":self.ctx["runId"],"GITHUB_RUN_ATTEMPT":"1",
                "RUNNER_OS":"Linux","RUNNER_ARCH":"X64","PIXH_EXECUTE_PUBLICATION":"true",
                "PIXH_PUBLISH_READY":"true","PIXH_PUBLICATION_ENVIRONMENT":"pixh-production-publishing"}

    def test_cli_preflight_and_explicit_execute_scope(self):
        env=self.hosted_env();server=Server(self)
        with patch.dict(os.environ,dict(env,GH_TOKEN="synthetic-read"),clear=True),patch.object(sys,"argv",["publish_v104.py","--preflight"]),patch.object(p.urllib.request,"build_opener",return_value=SimpleNamespace(open=server.open)),patch("builtins.print"):
            self.assertEqual(p.main(),0)
        self.assertEqual(server.writes,[])
        # Require exact event authority before any request.
        with patch.dict(os.environ,dict(env,GITHUB_ACTOR="foreign",GH_TOKEN="synthetic-read"),clear=True),patch.object(sys,"argv",["publish_v104.py","--preflight"]),patch.object(p.urllib.request,"build_opener") as opener,patch("builtins.print"):
            self.assertEqual(p.main(),1);opener.assert_not_called()
        self.records[p.CHECKSUM].path.unlink();self.records[p.CHECKSUM].path.parent.rmdir()
        def verified(temp,ctx,actual_env,*,expected_signed_set_sha256):
            self.assertNotIn("PIXH_PUBLICATION_WRITE_TOKEN",actual_env)
            self.assertEqual(expected_signed_set_sha256,self.manifest_sha)
            # Test fixture only; genuine crypto is the separate publisher intake helper.
            return self.manifest
        self.manifest["publicKeyFingerprint"]="e"*64
        self.manifest_sha=p.sha(p.canonical(self.manifest))
        helper=SimpleNamespace(context=lambda e,m:(self.ctx,self.temp),verify_new_signed_set=verified)
        server=Server(self);real_backend=p.LiveBackend
        def factory(token,ctx,**kw):
            server.expected_body=kw.get("release_body",p.BODY)
            return real_backend(token,ctx,now=server.now,sleep=server.sleep,**kw)
        with patch.dict(os.environ,dict(env,PIXH_PUBLICATION_WRITE_TOKEN="synthetic-write"),clear=True),patch.object(sys,"argv",["publish_v104.py","--execute-publication","--signed-set-sha256",self.manifest_sha]),patch.dict(sys.modules,{"hosted_protected_publisher":helper}),patch.object(p.urllib.request,"build_opener",return_value=SimpleNamespace(open=server.open)),patch.object(p,"LiveBackend",side_effect=factory),patch("builtins.print"):
            self.assertEqual(p.main(),0)
        self.assertEqual(server.writes[-1],("PATCH","/releases/333"))

    def test_worker_preflight_authenticated_only_and_full_guards_retained(self):
        # Same actual CLI path per job, not a separate weakened preflight.
        for job in ("verify","build","sign","publish","execute_publication"):
            with self.subTest(job=job):
                env=self.hosted_env();server=Server(self)
                env.update(GITHUB_JOB=job,GH_TOKEN="synthetic-read")
                with patch.dict(os.environ,env,clear=True),patch.object(sys,"argv",["publish_v104.py","--preflight"]),patch.object(p.urllib.request,"build_opener",return_value=SimpleNamespace(open=server.open)),patch("builtins.print"):
                    self.assertEqual(p.main(),0)
                self.assertEqual(server.writes,[])
                relative=[(path.removeprefix("/repos/"+p.REPO),auth) for _,path,auth in server.events]
                self.assertIn(("/git/ref/tags/"+p.TAG,True),relative)
                self.assertIn(("/releases/tags/"+p.TAG,True),relative)
                self.assertIn(("/releases",True),relative)
                if job in ("verify","execute_publication"):
                    self.assertIn(("/git/ref/tags/"+p.TAG,False),relative)
                    self.assertIn(("/releases/tags/"+p.TAG,False),relative)
                else:self.assertTrue(all(auth for _,auth in relative))
        # Auth-only workers still reject a hidden draft and no retry on errors.
        server=Server(self);server.fail="draft-conflict"
        b=p.LiveBackend("synthetic-token",self.ctx,progress=lambda _:None)
        with patch.object(b.opener,"open",side_effect=server.open):
            with self.assertRaisesRegex(p.Refused,"NEW_RELEASE_EXISTS"):b.preflight(public_check=False)
        self.assertEqual(server.writes,[])

    def test_http_refusal_sanitized_scope_and_numeric_rate_indicators(self):
        rows=[];b=p.LiveBackend("synthetic-token",self.ctx,progress=rows.append)
        cases=[(True,"/actions/runs/123","OWNER_RUN",{"X-RateLimit-Remaining":"0","X-RateLimit-Reset":"1798800000","Retry-After":"60"},
                (0,1798800000,60,True)),
               (False,"/git/ref/tags/"+p.TAG,"NEW_TAG_REF",{"X-RateLimit-Remaining":"secret-rate","X-RateLimit-Reset":"secret-reset","Retry-After":"secret-http-date"},
                (None,None,None,True)),
               (True,"/releases?per_page=100&page=1","RELEASE_LIST",{},(None,None,None,False))]
        for auth,path,endpoint,headers,expected in cases:
            rows.clear();calls=[]
            def refuse(req,timeout):
                calls.append(req.get_method())
                raise urllib.error.HTTPError(req.full_url,403,"private error",headers,io.BytesIO(b"private body"))
            with patch.object(b.opener,"open",side_effect=refuse),self.assertRaisesRegex(p.Refused,"HTTP_REFUSED"):
                b.json(path,auth=auth,missing=True)
            self.assertEqual(calls,["GET"])
            row=rows[0]
            self.assertEqual((row["endpoint"],row["authenticated"],row["httpStatus"]),(endpoint,auth,403))
            self.assertEqual(tuple(row[k] for k in ("rateRemaining","rateResetEpoch","retryAfterSeconds","retryAfterPresent")),expected)
            for forbidden in ("synthetic-token","https://","secret-","private error","private body","per_page"):
                self.assertNotIn(forbidden,repr(row))

    def test_draft_cannot_be_latest_or_publish_early(self):
        backend=p.LiveBackend("synthetic-token",self.ctx,progress=lambda _:None)
        payload={"tag_name":p.TAG,"target_commitish":self.ctx["sourceCommit"],"name":"Pixh "+p.TAG,
                 "body":p.BODY,"draft":True,"prerelease":False,"make_latest":"false"}
        with patch.object(backend.opener,"open") as open_:
            for value in ({**payload,"make_latest":"true"},{**payload,"make_latest":"legacy"},
                          {**payload,"draft":False},{**payload,"tag_name":"v1.0.1"},
                          {k:v for k,v in payload.items() if k!="make_latest"}):
                with self.subTest(value=value),self.assertRaisesRegex(p.Refused,"DRAFT_SCOPE"):
                    backend.json("/releases","POST",value)
            open_.assert_not_called()

    def test_initial_main_exact_and_later_reviewed_snapshot_descendant(self):
        for strict in (True,False):
            server=Server(self);server.main_sha="e"*40;logs=[]
            backend=p.LiveBackend("synthetic-token",self.ctx,progress=logs.append,
                now=server.now,sleep=server.sleep,allow_descendant=not strict)
            with patch.object(backend.opener,"open",side_effect=server.open):
                if strict:
                    with self.assertRaisesRegex(p.Refused,"MAIN_MOVED"):backend.verify_owner_run()
                    self.assertEqual(server.compare_calls,[])
                else:
                    backend.verify_owner_run()
                    backend.preflight(public_check=False)
                    self.assertEqual(backend.last_main_head,server.main_sha)
                    self.assertTrue(all(c==(self.ctx["sourceCommit"],server.main_sha) for c in server.compare_calls))
                    self.assertTrue(any(x["category"]=="SOURCE_SNAPSHOT_PROVEN" for x in logs))
            self.assertEqual(server.writes,[])

    def test_snapshot_policy_requires_exact_successful_initial_verify_job(self):
        for change in (
            lambda job:{"total_count":1,"jobs":[dict(job,conclusion="failure")]},
            lambda job:{"total_count":1,"jobs":[dict(job,head_sha="e"*40)]},
            lambda job:{"total_count":1,"jobs":[dict(job,steps=job["steps"][:-1])]},
            lambda job:{"total_count":2,"jobs":[job]},
            lambda job:{"total_count":2,"jobs":[job,dict(job,id=1235)]},
        ):
            server=Server(self);server.main_sha="e"*40;server.verify_job_override=change
            backend=p.LiveBackend("synthetic-token",self.ctx,progress=lambda _:None,allow_descendant=True)
            with patch.object(backend.opener,"open",side_effect=server.open):
                with self.assertRaises(p.Refused):backend.verify_owner_run()
            self.assertEqual(server.writes,[]);self.assertEqual(server.compare_calls,[])
            self.assertFalse(backend.snapshot_approved)

    def test_snapshot_compare_rejects_non_descendant_or_unbound_head(self):
        for alteration in (
            {"status":"diverged"},{"status":"behind"},{"behind_by":1},{"ahead_by":0},
            {"merge_base_commit":{"sha":"f"*40}},{"base_commit":{"sha":"f"*40}},
            {"commits":[{"sha":"f"*40}]},{"total_commits":2},
            {"ahead_by":2,"total_commits":2,"commits":[{"sha":"e"*40},{"sha":"e"*40}]},
        ):
            with self.subTest(alteration=alteration):
                server=Server(self);server.main_sha="e"*40
                server.compare_override=lambda source,head,base:dict(base,**alteration)
                backend=p.LiveBackend("synthetic-token",self.ctx,progress=lambda _:None,allow_descendant=True)
                with patch.object(backend.opener,"open",side_effect=server.open):
                    with self.assertRaisesRegex(p.Refused,"MAIN_(NOT_DESCENDANT|ANCESTRY_COMMIT_LIST)"):
                        backend.verify_owner_run()
                self.assertEqual(server.writes,[])

    def test_snapshot_unpaginated_compare_bounded_latest_commit_and_moved_ref(self):
        server=Server(self);server.main_sha="e"*40
        def limited(source,head,base):
            return dict(base,ahead_by=251,total_commits=251,
                        commits=[{"sha":f"{i+1:040x}"} for i in range(249)]+[{"sha":head}])
        server.compare_override=limited
        backend=p.LiveBackend("synthetic-token",self.ctx,progress=lambda _:None,allow_descendant=True)
        with patch.object(backend.opener,"open",side_effect=server.open):
            backend.verify_owner_run()
        self.assertEqual(backend.last_main_head,server.main_sha)
        self.assertEqual(server.writes,[])
        server=Server(self);server.main_sha="e"*40;server.main_sequence=["e"*40,"f"*40]
        backend=p.LiveBackend("synthetic-token",self.ctx,progress=lambda _:None,allow_descendant=True)
        with patch.object(backend.opener,"open",side_effect=server.open):
            with self.assertRaisesRegex(p.Refused,"MAIN_MOVED_DURING_CHECK"):backend.verify_owner_run()
        self.assertEqual(server.writes,[])

    def test_snapshot_detects_backward_main_movement_within_invocation(self):
        server=Server(self);server.main_sha="e"*40
        backend=p.LiveBackend("synthetic-token",self.ctx,progress=lambda _:None,allow_descendant=True)
        with patch.object(backend.opener,"open",side_effect=server.open):
            backend.verify_owner_run()
            server.main_sha=self.ctx["sourceCommit"]
            server.compare_override=lambda source,head,base:dict(base,status="behind",behind_by=1,ahead_by=0,total_commits=0,commits=[])
            with self.assertRaisesRegex(p.Refused,"MAIN_NOT_DESCENDANT"):backend.verify_main()
        self.assertEqual(server.writes,[])

    def test_snapshot_advanced_main_final_publish_still_exact_reviewed_source(self):
        server=Server(self);server.main_sha="e"*40;logs=[]
        backend=p.LiveBackend("synthetic-token",self.ctx,progress=logs.append,now=server.now,
                              sleep=server.sleep,allow_descendant=True)
        with patch.object(backend.opener,"open",side_effect=server.open):
            result=p.execute(backend,self.records,self.manifest_sha)
        self.assertTrue(result["publicationVerified"])
        self.assertEqual(result["sourceCommit"],self.ctx["sourceCommit"])
        self.assertEqual(server.release["target_commitish"],self.ctx["sourceCommit"])
        self.assertEqual(server.writes.count(("PATCH","/releases/333")),1)
        self.assertTrue(all(c==(self.ctx["sourceCommit"],server.main_sha) for c in server.compare_calls))
        self.assertNotIn("v1.0.1",repr(server.writes))

    def test_no_old_release_mutation_paths(self):
        backend=p.LiveBackend("synthetic-token",self.ctx,progress=lambda _:None)
        for tag,release_id in (("v1.0.1",505612377),("v1.0.2",506660190),("v1.0.3",507608039)):
            backend.release_id=release_id
            with self.subTest(tag=tag),patch.object(backend.opener,"open") as open_:
                for method,url in (("PATCH",p.API+f"/releases/{release_id}"),
                                   ("DELETE",p.API+f"/git/refs/tags/{tag}"),
                                   ("POST",p.UPLOAD+f"/releases/{release_id}/assets")):
                    with self.assertRaises(p.Refused):backend.request(method,url)
                open_.assert_not_called()


if __name__=="__main__":unittest.main()
