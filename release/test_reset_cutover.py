"""Only local synthetic ports; no real writer exists."""
import copy
from pathlib import Path
import tempfile
import unittest
import zipfile

import reset_cutover as c

class Journal:
    def __init__(self):self.log=[]
    def begin(self,sha):
        if self.log:raise ValueError("already started")
        self.log.append(("begin",sha))
    def intent(self,kind,data,prior):self.log.append(("intent",kind))
    def confirm(self,kind,after):self.log.append(("confirm",kind))
    def finish(self,digest):self.log.append(("finish",digest))

class Remote:
    def __init__(self,plan):
        self.state=copy.deepcopy(plan["initial"]);self.plan=plan
        self.calls=[];self.fail=None;self.bad_public=False
    def observe(self):return copy.deepcopy(self.state)
    def conditional_write(self,kind,data,before):
        assert before==self.state
        self.calls.append(kind)
        s=self.state
        if kind=="delete_release":del s["releases"][data["tag"]]
        elif kind=="delete_tag":del s["tags"][data["tag"]]
        elif kind=="create_annotated_tag":s["tags"][c.TAG]={"object":"a"*40,"commit":data["commit"]}
        elif kind=="create_nonlatest_draft":s["releases"][c.TAG]={"id":555,"draft":True,"assets":{},
            "targetCommitish":data["commit"],"tagObject":data["tagObject"],"signedSetSha256":data["signedSetSha256"]}
        elif kind=="upload_new_asset":s["releases"][c.TAG]["assets"][data["name"]]={"id":1000+len(self.calls),
            "bytes":data["bytes"],"sha256":data["sha256"]}
        elif kind=="publish_new_release":s["releases"][c.TAG]["draft"]=False
        else:raise AssertionError(kind)
        if kind==self.fail:raise TimeoutError("synthetic lost acknowledgement")
        return self.observe()
    def verify_bytes(self,rid,tag,public):
        if public and self.bad_public:return {}
        return {"id":rid,"tag":tag,"sourceCommit":self.plan["sourceCommit"],
            "tagObject":self.state["tags"][tag]["object"],"assets":self.plan["assets"],
            "detachedSignaturesVerified":True,"public":public}

def fixture():
    old=c.pinned_baseline()["releases"]
    source="b"*40;tree="c"*40
    assets={f"Pixh-{c.VERSION}-{t}.{c.ARTIFACT_EXTENSIONS[t]}{suffix}":{"bytes":3,"sha256":"1"*64}
            for t in c.RUNNERS for suffix in ("",".sig")}
    assets["SHA256SUMS.txt"]={"bytes":20,"sha256":"2"*64}
    return {"schema":c.PLAN_SCHEMA,"intent":c.INTENT,"version":c.VERSION,
       "proofSha256":"e"*64,"proofRunId":"123","proofJobId":"124",
       "backupBytesVerified":[{"tag":r["tag"],"archiveBytes":1000,
           "archiveSha256":r["backupArchiveSha256"],"manifestSha256":r["backupManifestSha256"],
           "assetCount":len(r["assets"])} for r in old],
       "publicationAuthorized":False,"sourceCommit":source,"sourceTree":tree,
       "signedSetSha256":"d"*64,"assets":assets,"initial":{"repository":c.REPO,"repositoryId":c.REPO_ID,
       "defaultBranch":"main","branches":{"main":source},"mainTree":tree,
       "tags":{r["tag"]:{"object":r["tagObjectSha"],"commit":r["sourceCommit"]} for r in old},
       "releases":{r["tag"]:{"id":r["releaseId"],"metadataSha256":r["metadataSha256"],
          "assets":r["assets"]} for r in old}}}

class Tests(unittest.TestCase):
    def exercise(self,p,remote,journal,approved=True,assets=None):
        raw=c.canonical(p)
        return c.exercise_cutover(raw,c.sha(raw),remote=remote,journal=journal,
            local_assets=lambda:p["assets"] if assets is None else assets,
            approve=lambda _:approved)
    def test_verified_new_keeps_old_fallback_until_public(self):
        p=fixture();r=Remote(p);j=Journal()
        result=self.exercise(p,r,j)
        self.assertEqual(r.calls,["delete_release","delete_tag","create_annotated_tag",
            "create_nonlatest_draft"]+["upload_new_asset"]*9+["publish_new_release","delete_release","delete_tag"])
        self.assertEqual(set(r.state["releases"]),{c.TAG})
        self.assertEqual(result["assets"],9)
        self.assertEqual(j.log[-1][0],"finish")
    def test_bad_public_readback_retains_v102(self):
        p=fixture();r=Remote(p);r.bad_public=True;j=Journal()
        with self.assertRaisesRegex(ValueError,"public-byte-readback"):self.exercise(p,r,j)
        self.assertIn("v1.0.2",r.state["releases"])
        self.assertEqual(r.calls[-1],"publish_new_release")
    def test_lost_write_response_does_not_retry(self):
        p=fixture();r=Remote(p);r.fail="delete_release";j=Journal()
        with self.assertRaises(c.CutoverUnknown):self.exercise(p,r,j)
        self.assertEqual(r.calls,["delete_release"])
        self.assertEqual(j.log[-1],("intent","delete_release"))
        with self.assertRaises(ValueError):self.exercise(p,r,j)
        self.assertEqual(r.calls,["delete_release"])
    def test_no_writes_wrong_branch_tag_assets_approval(self):
        for mode in ("branch","tag","asset","approve"):
            p=fixture();r=Remote(p);j=Journal()
            if mode=="branch":r.state["branches"]["other"]="a"*40
            if mode=="tag":r.state["tags"][c.TAG]["object"]="a"*40
            with self.subTest(mode=mode),self.assertRaises(ValueError):
                self.exercise(p,r,j,approved=mode!="approve",assets={} if mode=="asset" else None)
            self.assertFalse(r.calls)
    def test_actual_backup_zip_bytes_and_manifest(self):
        with tempfile.TemporaryDirectory() as t:
            p=Path(t).resolve()/"backup.zip";manifest=b"synthetic-manifest";asset=b"synthetic-asset"
            with zipfile.ZipFile(p,"w") as z:
                z.writestr("BACKUP-MANIFEST.json",manifest);z.writestr("assets/a.deb",asset)
            old={"tag":"v1.0.1","backupArchiveSha256":c.sha(p.read_bytes()),
                 "backupManifestSha256":c.sha(manifest),"assets":{"a.deb":{"bytes":len(asset),"sha256":c.sha(asset)}}}
            self.assertEqual(c.backup_bytes(p,old)["assetCount"],1)
            bad=copy.deepcopy(old);bad["backupManifestSha256"]="0"*64
            with self.assertRaisesRegex(ValueError,"manifest-digest"):c.backup_bytes(p,bad)
            bad=copy.deepcopy(old);bad["assets"]["a.deb"]["sha256"]="0"*64
            with self.assertRaisesRegex(ValueError,"asset-digest"):c.backup_bytes(p,bad)
            p.write_bytes(p.read_bytes()+b"changed")
            with self.assertRaisesRegex(ValueError,"archive"):c.backup_bytes(p,old)

if __name__=="__main__":unittest.main()
