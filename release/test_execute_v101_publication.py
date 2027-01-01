"""Mock publication state machine and safety boundary tests. No real writes."""
from dataclasses import replace
import hashlib
import io
from pathlib import Path
import tempfile
import unittest
import urllib.error
from unittest.mock import patch

import execute_v101_publication as pub


def h(data):return hashlib.sha256(data).hexdigest()


class Backend:
    def __init__(self,p,fail=None):
        self.p=p;self.s=p.old;self.fail=fail;self.fired=False
        self.blobs={a.id:p.old_paths[a.name].read_bytes() for a in p.old.assets}
        self.next=2000;self.events=[];self.foreign=False

    def snapshot(self,public=False):return None if public and self.s.draft else self.s
    def verify_repository(self,public_check=False):self.events.append(("repository",public_check))
    def verify_owner_run(self):self.events.append(("owner-run",))
    def prepare_tags(self,p):self.events.append(("prepare-tags",))
    def main_exact(self):self.events.append(("main-exact",))
    def fault(self,what,when):
        if self.fail==(what,when) and not self.fired:
            self.fired=True
            raise pub.Refused("injected-failure")
    def patch_release(self,**fields):
        key="hide" if fields=={"draft":True} else "publish" if fields=={"draft":False} else "notes"
        self.events.append((key,));self.fault(key,"before")
        self.s=replace(self.s,**fields);self.fault(key,"after")
    def upload(self,name,path,r,label=None,content_type="application/octet-stream"):
        self.events.append(("upload",name,self.s.draft));self.fault("upload","before")
        assert self.s.draft and name not in {a.name for a in self.s.assets}
        b=path.read_bytes();a=pub.Asset(self.next,name,len(b),h(b),label,content_type)
        self.next+=1;self.blobs[a.id]=b
        self.s=pub.with_assets(self.s,[*self.s.assets,a])
        if self.foreign and not self.fired:
            self.fired=True
            foreign=pub.Asset(99999,"foreign.bin",1,h(b"x"),None,"application/octet-stream")
            self.s=pub.with_assets(self.s,[*self.s.assets,foreign]);self.blobs[foreign.id]=b"x"
            raise pub.Refused("foreign")
        self.fault("upload","after")
        return a
    def rename(self,id,name):
        self.events.append(("rename",id,name,self.s.draft));self.fault("rename","before")
        assert self.s.draft and name not in {a.name for a in self.s.assets}
        self.s=pub.with_assets(self.s,[replace(a,name=name) if a.id==id else a for a in self.s.assets])
        self.fault("rename","after")
    def delete(self,id):
        self.events.append(("delete",id,self.s.draft));self.fault("delete","before")
        assert self.s.draft
        self.s=pub.with_assets(self.s,[a for a in self.s.assets if a.id!=id]);del self.blobs[id]
        self.fault("delete","after")
    def cas_tag(self,old,new):
        self.events.append(("tag",old,new,self.s.draft));self.fault("tag","before")
        assert old==self.s.tag_object and self.s.draft
        source,tree=(self.p.context["sourceCommit"],self.p.context["sourceTree"]) if new==self.p.new_tag else (pub.OLD_COMMIT,pub.OLD_TREE)
        self.s=replace(self.s,tag_object=new,source=source,tree=tree)
        self.fault("tag","after")
    def exact_download(self,a,public=False):
        self.events.append(("read",a.id,a.name,public))
        assert self.blobs[a.id] and (len(self.blobs[a.id]),h(self.blobs[a.id]))==(a.bytes,a.sha256)
        if public:assert not self.s.draft


class EngineTests(unittest.TestCase):
    def setUp(self):
        self.tmp=tempfile.TemporaryDirectory();self.addCleanup(self.tmp.cleanup)
        root=Path(self.tmp.name);oldp=root/"old";newp=root/"new";oldp.mkdir();newp.mkdir()
        old_paths={};new_paths={};old_assets=[];new_records={}
        names=[x[0] for x in pub.ASSETS.values()]
        for i,n in enumerate(names):
            b=("old"+n).encode();p=oldp/n;p.write_bytes(b);old_paths[n]=p
            old_assets.append(pub.Asset(10+i,n,len(b),h(b),None,"application/octet-stream"))
        for n in [*names[:-1],*(x+".sig" for x in names[:-1]),names[-1]]:
            b=("new"+n).encode();p=newp/n;p.write_bytes(b);new_paths[n]=p
            new_records[n]={"name":n,"bytes":len(b),"sha256":h(b)}
        self.ctx={"sourceCommit":"a"*40,"sourceTree":"b"*40,"runId":"123","runAttempt":"1","overlaySha256":"c"*64}
        old=pub.State(pub.OLD_RELEASE,"Old","Old notes","main",False,False,False,pub.TAG,pub.OLD_TAG,pub.OLD_COMMIT,pub.OLD_TREE,tuple(sorted(old_assets)))
        raw=b"new-tag-raw"
        self.p=pub.Prepared(self.ctx,{},old,old_paths,new_paths,new_records,b"old-tag-raw",raw,pub.oid(raw),"New","New notes")

    def assert_old(self,b,ids=True):
        self.assertFalse(b.s.draft);self.assertEqual(b.s.tag_object,pub.OLD_TAG)
        self.assertEqual((b.s.name,b.s.body),(self.p.old.name,self.p.old.body))
        actual={a.name:a for a in b.s.assets}
        self.assertEqual(set(actual),set(self.p.old_paths))
        for a in self.p.old.assets:
            q=actual[a.name];self.assertEqual((q.sha256,q.bytes),(a.sha256,a.bytes))
            if ids:self.assertEqual(q.id,a.id)

    def test_full_replacement_stages_before_old_deletion_and_one_publish(self):
        b=Backend(self.p);result=pub.Engine(b,self.p).run()
        self.assertTrue(result["publicationVerified"])
        self.assertFalse(b.s.draft);self.assertEqual(b.s.release_id,pub.OLD_RELEASE)
        self.assertEqual(b.s.tag_object,self.p.new_tag)
        self.assertEqual({a.name for a in b.s.assets},set(self.p.new_records))
        first_delete=next(i for i,x in enumerate(b.events) if x[0]=="delete")
        before=b.events[:first_delete]
        self.assertEqual(len([x for x in before if x[0]=="upload"]),9)
        self.assertTrue(any(x[0]=="tag" for x in before))
        # Canonical new bytes all read back before deletion of any old IDs.
        newids={a.id for a in b.s.assets}
        self.assertEqual({x[1] for x in before if x[0]=="read" and x[1] in newids and x[2] in self.p.new_records},newids)
        self.assertEqual(sum(x[0]=="publish" for x in b.events),1)
        self.assertFalse(result["atomicReplacement"])
        self.assertTrue(result["publicDownloadVerified"])
        self.assertEqual(len(result["observedAssets"]),9)
        self.assertEqual(result["observedTagObject"],self.p.new_tag)

    def test_hide_refusal_leaves_public_old_untouched(self):
        b=Backend(self.p,("hide","before"));r=pub.Engine(b,self.p).run()
        self.assertEqual(r["status"],"publication-state-uncertain-maintenance-required")
        self.assertTrue(r["hideAttempted"]);self.assertFalse(r["rollbackAttempted"])
        self.assert_old(b)
        self.assertFalse(any(x[0] in ("upload","rename","delete","tag") for x in b.events))

    def test_unverifiable_hide_never_touches_assets(self):
        b=Backend(self.p)
        b.snapshot=lambda public=False:b.s  # even draft is still publicly visible
        r=pub.Engine(b,self.p).run()
        self.assertEqual(r["status"],"publication-state-uncertain-maintenance-required")
        self.assertEqual(b.s.assets,self.p.old.assets)
        self.assertFalse(r["rollbackAttempted"])
        self.assertFalse(any(x[0] in ("upload","rename","delete","tag") for x in b.events))

    def test_hide_timeout_stale_old_public_then_late_commit_no_false_unchanged(self):
        b=Backend(self.p)
        old_patch=b.patch_release
        def delayed(**fields):
            if fields=={"draft":True}:
                b.events.append(("hide",))
                raise pub.Refused("timeout-before-late-server-commit")
            old_patch(**fields)
        b.patch_release=delayed
        result=pub.Engine(b,self.p).run()
        self.assertEqual(result["status"],"publication-state-uncertain-maintenance-required")
        self.assertTrue(result["hideAttempted"]);self.assertFalse(result["rollbackAttempted"])
        b.s=replace(b.s,draft=True) # latent server commitment after caller stopped
        self.assertEqual(b.s.assets,self.p.old.assets)
        self.assertFalse(any(x[0] in ("upload","rename","delete","tag","publish") for x in b.events))

    def test_unknown_hide_stops_hidden_without_asset_mutation(self):
        b=Backend(self.p,("hide","after"));r=pub.Engine(b,self.p).run()
        self.assertEqual(r["status"],"publication-state-uncertain-maintenance-required")
        self.assertTrue(b.s.draft)
        self.assertFalse(r["rollbackAttempted"])
        self.assertEqual(b.s.assets,self.p.old.assets)
        self.assertFalse(any(x[0] in ("upload","rename","delete","tag") for x in b.events))

    def test_unknown_upload_or_tag_rollback_exact_old(self):
        for mode in (("upload","after"),("tag","after"),("rename","after")):
            b=Backend(self.p,mode);r=pub.Engine(b,self.p).run()
            with self.subTest(mode=mode):
                self.assertEqual(r["status"],"replacement-rolled-back")
                self.assertFalse(r["publicationVerified"])
                self.assert_old(b)

    def test_old_deletion_failure_restores_bytes_with_new_id(self):
        b=Backend(self.p,("delete","after"));r=pub.Engine(b,self.p).run()
        self.assertEqual(r["status"],"replacement-rolled-back")
        self.assert_old(b,ids=False)
        self.assertNotEqual({a.id for a in b.s.assets},{a.id for a in self.p.old.assets})
        self.assertFalse(r["oldAssetIdsGuaranteedRestored"])

    def test_foreign_state_stops_without_deleting(self):
        b=Backend(self.p);b.foreign=True;r=pub.Engine(b,self.p).run()
        self.assertEqual(r["status"],"publication-state-uncertain-maintenance-required")
        self.assertTrue(b.s.draft);self.assertTrue(any(a.name=="foreign.bin" for a in b.s.assets))
        self.assertFalse(any(x[0]=="delete" for x in b.events))

    def test_unknown_publish_reconciles_without_retry(self):
        b=Backend(self.p,("publish","after"));r=pub.Engine(b,self.p).run()
        self.assertTrue(r["publicationVerified"])
        self.assertEqual(sum(x[0]=="publish" for x in b.events),1)
        self.assertFalse(b.s.draft)

    def test_delayed_publish_timeout_with_stale_draft_never_rolls_back(self):
        b=Backend(self.p);old_patch=b.patch_release
        def delayed(**fields):
            if fields=={"draft":False}:
                b.events.append(("publish",))
                raise pub.Refused("timeout-before-late-server-commit")
            old_patch(**fields)
        b.patch_release=delayed
        result=pub.Engine(b,self.p).run()
        self.assertEqual(result["status"],"publication-state-uncertain-maintenance-required")
        self.assertTrue(result["publishAttempted"]);self.assertFalse(result["rollbackAttempted"])
        publish_index=next(i for i,x in enumerate(b.events) if x[0]=="publish")
        self.assertFalse(any(x[0] in ("hide","upload","rename","delete","tag","notes","publish")
                             for x in b.events[publish_index+1:]))
        self.assertTrue(b.s.draft) # stale authenticated state and public 404
        b.s=replace(b.s,draft=False) # delayed server commit after local stop
        self.assertEqual(b.s.tag_object,self.p.new_tag)
        self.assertEqual({a.name for a in b.s.assets},set(self.p.new_records))

    def test_successful_publish_but_stale_draft_or_failed_public_read_never_writes(self):
        for stale in (True,False):
            b=Backend(self.p);old_patch=b.patch_release;old_snapshot=b.snapshot
            pending=[False]
            def patcher(**fields):
                old_patch(**fields)
                if fields=={"draft":False}:pending[0]=True
            def snap(public=False):
                if not pending[0]:return old_snapshot(public)
                if stale:return None if public else replace(b.s,draft=True)
                if public:raise pub.Refused("public-readback-unavailable")
                return b.s
            b.patch_release=patcher;b.snapshot=snap
            result=pub.Engine(b,self.p).run()
            with self.subTest(stale=stale):
                self.assertEqual(result["status"],"publication-state-uncertain-maintenance-required")
                self.assertTrue(result["publishAttempted"]);self.assertFalse(result["rollbackAttempted"])
                i=next(i for i,x in enumerate(b.events) if x[0]=="publish")
                self.assertFalse(any(x[0] in ("hide","upload","rename","delete","tag","notes","publish")
                                     for x in b.events[i+1:]))
                self.assertFalse(b.s.draft)

    def test_acknowledged_publish_one_stale_read_then_good_is_terminal_uncertainty(self):
        b=Backend(self.p);old_patch=b.patch_release;old_snapshot=b.snapshot
        flagged=[False];reads=[0]
        def patcher(**fields):
            old_patch(**fields)
            if fields=={"draft":False}:flagged[0]=True
        def snap(public=False):
            if flagged[0]:
                reads[0]+=1
                if reads[0]==1:return replace(b.s,draft=True)
            return old_snapshot(public)
        b.patch_release=patcher;b.snapshot=snap
        r=pub.Engine(b,self.p).run()
        self.assertEqual(r["status"],"publication-state-uncertain-maintenance-required")
        self.assertEqual(reads[0],1)
        self.assertFalse(r["rollbackAttempted"])

    def test_unknown_upload_prestate_and_foreign_delete_or_second_upload_stop(self):
        for mode in ("prestate","foreign-delete","second-upload"):
            b=Backend(self.p);old_upload=b.upload
            def upload(name,path,r,label=None,content_type="application/octet-stream"):
                if mode=="prestate":
                    b.events.append(("upload",name,b.s.draft))
                else:
                    added=old_upload(name,path,r,label,content_type)
                    if mode=="foreign-delete":
                        foreign=b.s.assets[0];b.s=pub.with_assets(b.s,[a for a in b.s.assets if a.id!=foreign.id])
                    else:
                        a=pub.Asset(99999,"second-upload.bin",1,h(b"x"),None,"application/octet-stream")
                        b.s=pub.with_assets(b.s,[*b.s.assets,a])
                raise pub.Refused("ambiguous-upload")
            b.upload=upload
            r=pub.Engine(b,self.p).run()
            with self.subTest(mode=mode):
                self.assertEqual(r["status"],"publication-state-uncertain-maintenance-required")
                self.assertFalse(r["rollbackAttempted"])
                self.assertFalse(any(x[0] in ("delete","rename","tag","publish") for x in b.events))

    def test_repository_visibility_change_prevents_rollback(self):
        b=Backend(self.p,("upload","after"));orig=b.verify_repository
        def repo(public_check=False):
            if b.fired:raise pub.Refused("repository-no-longer-public")
            orig(public_check)
        b.verify_repository=repo
        r=pub.Engine(b,self.p).run()
        self.assertEqual(r["status"],"publication-state-uncertain-maintenance-required")
        self.assertFalse(r["rollbackAttempted"])
        self.assertFalse(any(x[0] in ("delete","rename","tag","publish") for x in b.events))

    def test_public_success_rejects_foreign_metadata_and_label(self):
        for field in ("target_commitish","asset-label","asset-type"):
            b=Backend(self.p);orig=b.patch_release
            def patched(**fields):
                orig(**fields)
                if fields=={"draft":False}:
                    if field=="target_commitish":b.s=replace(b.s,target_commitish="foreign")
                    else:
                        a=b.s.assets[0]
                        changed=replace(a,label="foreign") if field=="asset-label" else replace(a,content_type="foreign")
                        b.s=pub.with_assets(b.s,[changed if x.id==a.id else x for x in b.s.assets])
            b.patch_release=patched
            r=pub.Engine(b,self.p).run()
            with self.subTest(field=field):
                self.assertEqual(r["status"],"publication-state-uncertain-maintenance-required")
                self.assertFalse(r["rollbackAttempted"])

    def test_progress_markers_bound_confirmed_and_pending_without_raw_body(self):
        b=Backend(self.p);events=[]
        result=pub.Engine(b,self.p,progress=events.append).run()
        self.assertTrue(result["publicationVerified"])
        self.assertTrue(events)
        for event in events:
            self.assertEqual(event["schema"],"pixh-v101-maintenance-progress-v1")
            self.assertNotIn("Old notes",str(event));self.assertNotIn("New notes",str(event))
            self.assertTrue(pub.SHA.fullmatch(event["stateSha256"]))
        first=events[0]
        self.assertEqual(first["phase"],"before-write")
        self.assertTrue(first["expectedDraft"])

    def test_real_adapter_tag_lease_exact_argument_shape(self):
        b=object.__new__(pub.LiveBackend);calls=[]
        b.git=lambda *args,**kw:calls.append((args,kw))
        b.cas_tag(pub.OLD_TAG,self.p.new_tag)
        args,kw=calls[0]
        self.assertEqual(args,("push","--porcelain","--force-with-lease=refs/tags/"+pub.TAG+":"+pub.OLD_TAG,
                               pub.GIT_URL,self.p.new_tag+":refs/tags/"+pub.TAG))
        self.assertEqual(kw,{"auth":True})
        for invalid in ("",self.p.new_tag,"main"):
            with self.assertRaises(pub.Refused):b.cas_tag(invalid,self.p.new_tag)
        self.assertEqual(len(calls),1)

    def test_real_adapter_repository_visibility_owner_and_public_no_token(self):
        b=pub.LiveBackend("synthetic-token",Path("/unused"),self.ctx)
        calls=[]
        class Response(io.BytesIO):
            status=200
        valid={"id":pub.REPO_ID,"full_name":pub.REPO,"visibility":"public",
               "private":False,"archived":False,"owner":{"login":"ojbkxc","id":pub.OWNER_ID}}
        def open_(req,timeout):
            calls.append((req.full_url,dict(req.header_items())))
            return Response(pub.canonical(valid))
        with patch.object(b.opener,"open",side_effect=open_):
            b.verify_repository(public_check=True)
        self.assertEqual([u for u,_ in calls],[pub.API,pub.API])
        self.assertIn("Authorization",calls[0][1])
        self.assertNotIn("Authorization",calls[1][1])
        for change in ({"private":True},{"visibility":"private"},
                       {"owner":{"login":"foreign","id":pub.OWNER_ID}},
                       {"owner":{"login":"ojbkxc","id":1}},{"id":123}):
            with self.subTest(change=change),patch.object(b.opener,"open",
                 return_value=Response(pub.canonical(dict(valid,**change)))),self.assertRaises(pub.Refused):
                b.verify_repository()

    def test_cdn_redirect_drops_authorization(self):
        b=pub.LiveBackend("synthetic-token",Path("/unused"),self.ctx)
        calls=[]
        class Response(io.BytesIO):
            status=200
        def open_(req,timeout):
            calls.append((req.full_url,dict(req.header_items())))
            if len(calls)==1:
                raise urllib.error.HTTPError(req.full_url,302,"",{"Location":"https://release-assets.githubusercontent.com/object?sig=synthetic"},None)
            return Response(b"fixture")
        with patch.object(b.opener,"open",side_effect=open_):
            with b.request("GET",pub.API+"/releases/assets/1",allow_cdn=True) as r:
                self.assertEqual(r.read(),b"fixture")
        self.assertIn("Authorization",calls[0][1])
        self.assertNotIn("Authorization",calls[1][1])
        self.assertFalse(pub.cdn("https://release-assets.githubusercontent.com.evil.example/x"))
        self.assertFalse(pub.cdn("https://token@release-assets.githubusercontent.com/x"))


if __name__=="__main__":
    unittest.main()
