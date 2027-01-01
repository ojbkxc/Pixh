"""Pure offline reset candidate tests; no API, key, real backup or authority."""
import copy
import unittest
from unittest.mock import patch
import reset_candidate_policy as p
from product_build_policy import resolve_product_policy

SOURCE="a"*40
TREE="b"*40
TIP="c"*40
V102_BODY=("Pixh v1.0.2\n\n"
           "Four desktop installers and detached Tauri updater-format signatures are provided. "
           "SHA256SUMS.txt contains installer and signature hashes. "
           "OS code signing, macOS notarization and automatic updater operation have not been verified.\n\n"
           "Source commit: `fb41d22539c6903c8b63abaeedffe212bdd9d257`\n"
           "Source tree: `eacee6e6711f8f1704ad0ab458bfb6fda39be8c4`\n"
           "Build run: `53161433419/1`\n"
           "Public key fingerprint: `bed3ae00b2ffc4232e0166c5751995128369c3ac5d720c2a01efed4d5b168269`\n"
           "Signed set SHA-256: `abf58d04c8d2014e46d151d40e54d2a9ece345f4194184fe825f78780df704da`\n")


def ref(tip):
    return {"ref":"refs/heads/main","object":{"type":"commit","sha":tip}}


def fixture(job="verify",attempt="1",target=None):
    raw=p.canonical(p.pinned_baseline())
    inputs={"intent":p.INTENT,"source_commit":SOURCE,"source_tree":TREE,
            "tag":p.TAG,"targets":"all","baseline_sha256":p.sha(raw),
            "handoff_recipient_sha256":"d"*64}
    env={"GITHUB_ACTIONS":"true","CI":"true","RUNNER_ENVIRONMENT":"github-hosted",
         "GITHUB_REPOSITORY":p.REPO,"GITHUB_REPOSITORY_ID":str(p.REPO_ID),
         "GITHUB_EVENT_NAME":"workflow_dispatch","GITHUB_REF":"refs/heads/main",
         "GITHUB_WORKFLOW":p.WORKFLOW,
         "GITHUB_WORKFLOW_REF":p.REPO+"/"+p.WORKFLOW_PATH+"@refs/heads/main",
         "GITHUB_JOB":job,"GITHUB_ACTOR":p.OWNER,"GITHUB_ACTOR_ID":str(p.OWNER_ID),
         "GITHUB_TRIGGERING_ACTOR":p.OWNER,"PIXH_RESET_INTENT":p.INTENT,
         "PIXH_EXPECTED_SOURCE":SOURCE,"PIXH_EXPECTED_TREE":TREE,
         "GITHUB_SHA":SOURCE,"GITHUB_WORKFLOW_SHA":SOURCE,
         "GITHUB_RUN_ID":"123","GITHUB_RUN_ATTEMPT":attempt,
         "PIXH_RESET_BASELINE_SHA256":p.sha(raw),"PIXH_HANDOFF_RECIPIENT_SHA256":"d"*64,
         "RUNNER_OS":"Linux","RUNNER_ARCH":"X64"}
    if target:
        env["PIXH_TARGET_PLATFORM"]=target
        env["RUNNER_OS"]={"linux-x64":"Linux","windows-x64":"Windows",
                          "macos-x64":"macOS","macos-arm64":"macOS"}[target]
        env["RUNNER_ARCH"]=p.RUNNERS[target][1]
    identity={"repository":p.REPO,"version":p.VERSION,"product":"Pixh",
              "appIdentifier":"com.ojbkxc.pixh","publication":{
                  "state":"disabled","updateEndpoint":None,"updaterPublicKey":None,
                  "signingEnabled":False},"artifactExtensions":dict(p.ARTIFACT_EXTENSIONS)}
    overlay=p.canonical(resolve_product_policy(p.VERSION,p.INTENT).expected_overlay())
    return [env,{"inputs":inputs},{"commit":SOURCE,"tree":TREE,"trackedClean":True},
            identity,overlay,overlay,raw]


class FakeApi:
    def __init__(self):
        self.routes={"":{"id":p.REPO_ID,"full_name":p.REPO,"private":False,"visibility":"public",
                       "archived":False,"owner":{"id":p.OWNER_ID,"login":p.OWNER}}}
        self.paths=[]
        for r in p.pinned_baseline()["releases"]:
            tag=r["tag"]
            body="synthetic old body" if tag=="v1.0.1" else V102_BODY
            assets=[{"name":name,"id":a["id"],"size":a["bytes"],"state":"uploaded",
                     "digest":"sha256:"+a["sha256"],
                     "url":"https://api.github.com/repos/"+p.REPO+"/releases/assets/"+str(a["id"]),
                     "browser_download_url":"https://github.com/"+p.REPO+"/releases/download/"+tag+"/"+name}
                    for name,a in r["assets"].items()]
            view={"id":r["releaseId"],"tag_name":tag,"target_commitish":r["targetCommitish"],
                  "name":"Pixh "+tag,"body":body,"draft":False,"prerelease":False,"immutable":False,
                  "published_at":r["publishedAt"],"assets":assets}
            self.routes.update({"/git/ref/tags/"+tag:{"ref":"refs/tags/"+tag,
                                  "object":{"type":"tag","sha":r["tagObjectSha"]}},
                                "/git/tags/"+r["tagObjectSha"]:{"sha":r["tagObjectSha"],"tag":tag,
                                  "object":{"type":"commit","sha":r["sourceCommit"]}},
                                "/git/commits/"+r["sourceCommit"]:{"sha":r["sourceCommit"],
                                  "tree":{"sha":r["sourceTree"]}},
                                "/releases/tags/"+tag:copy.deepcopy(view),
                                "/releases/"+str(r["releaseId"]):copy.deepcopy(view),
                                "/releases/"+str(r["releaseId"])+"/assets?per_page=100&page=1":copy.deepcopy(assets)})
    def get(self,path,*,list_response=False):
        self.paths.append(path)
        return copy.deepcopy(self.routes[path])


class Tests(unittest.TestCase):
    def test_exact_candidate_and_all_four_build_attempts(self):
        ctx=p.candidate_context(*fixture())
        self.assertEqual(ctx["sourceCommit"],SOURCE)
        self.assertEqual(ctx["features"],"native-team-product,tauri/custom-protocol")
        self.assertFalse(ctx["publicationAuthorized"])
        self.assertFalse(ctx["backupBytesVerifiedHere"])
        for target in p.RUNNERS:
            ctx=p.candidate_context(*fixture("build","2",target))
            self.assertEqual((ctx["target"],ctx["runAttempt"]),(target,"2"))
            self.assertFalse(ctx["publicationAuthorized"])

    def test_baseline_pin_is_exact_even_if_different_plan_rehashed(self):
        b=p.pinned_baseline()
        raw=p.canonical(b)
        self.assertEqual(p.validate_baseline(raw,p.sha(raw)),b)
        self.assertEqual(p.sha(raw),"91aa6406f57fc0213acf9bc44b54f342d2e88e3b3d085617b14e4e530a26e4a4")
        for key,val in (("releaseId",123),("tagObjectSha","f"*40),("backupArchiveSha256","0"*64),
                        ("backupManifestSha256","0"*64),("metadataSha256","0"*64)):
            bad=copy.deepcopy(b);bad["releases"][0][key]=val
            raw=p.canonical(bad)
            with self.subTest(key=key),self.assertRaises(ValueError):
                p.validate_baseline(raw,p.sha(raw))
        b["releases"].pop()
        self.assertEqual(len(p.pinned_baseline()["releases"]),2)

    def test_context_refuses_legacy_intent_foreign_actor_or_secret(self):
        for key,val in (("GITHUB_ACTOR","foreign"),("GITHUB_TRIGGERING_ACTOR","foreign"),
                        ("GITHUB_WORKFLOW_SHA","e"*40),("GITHUB_JOB","publish"),
                        ("GITHUB_RUN_ATTEMPT","2"),("PIXH_RESET_INTENT","encrypt-replacement-v1.0.1"),
                        ("TAURI_SIGNING_PRIVATE_KEY","synthetic"),("PIXH_PUBLICATION_WRITE_TOKEN","synthetic"),
                        ("GH_TOKEN","synthetic")):
            with self.subTest(key=key):
                args=fixture();args[0][key]=val
                with self.assertRaises(ValueError):p.candidate_context(*args)

    def test_context_refuses_mixed_source_overlay_identity_or_dispatch(self):
        args=fixture();args[2]["tree"]="f"*40
        with self.assertRaises(ValueError):p.candidate_context(*args)
        args=fixture();args[4]+=b" "
        with self.assertRaises(ValueError):p.candidate_context(*args)
        args=fixture();args[3]["version"]="1.0.2"
        with self.assertRaises(ValueError):p.candidate_context(*args)
        args=fixture();args[1]["inputs"]["execute_publication"]="true"
        with self.assertRaises(ValueError):p.candidate_context(*args)

    def test_source_snapshot_exact_initial_and_build_descendant_only(self):
        ctx=p.candidate_context(*fixture())
        commit={"sha":SOURCE,"tree":{"sha":TREE}}
        self.assertEqual(p.verify_source_snapshot(ctx,ref(SOURCE),commit,main_readback=ref(SOURCE))["observedMain"],SOURCE)
        ahead={"base_commit":{"sha":SOURCE},"merge_base_commit":{"sha":SOURCE},
               "status":"ahead","ahead_by":1,"behind_by":0,"total_commits":1,
               "commits":[{"sha":TIP}]}
        with self.assertRaises(ValueError):
            p.verify_source_snapshot(ctx,ref(TIP),commit,compare=ahead,main_readback=ref(TIP))
        ctx=p.candidate_context(*fixture("build","2","linux-x64"))
        self.assertEqual(p.verify_source_snapshot(ctx,ref(TIP),commit,compare=ahead,main_readback=ref(TIP))["observedMain"],TIP)
        for changed in (dict(ahead,behind_by=1),dict(ahead,status="diverged"),dict(ahead,commits=[{"sha":"f"*40}]),
                        dict(ahead,total_commits=2)):
            with self.assertRaises(ValueError):
                p.verify_source_snapshot(ctx,ref(TIP),commit,compare=changed,main_readback=ref(TIP))
        with self.assertRaises(ValueError):
            p.verify_source_snapshot(ctx,ref(TIP),commit,compare=ahead,main_readback=ref("f"*40))

    def test_live_baseline_exact_and_never_claims_backup_byte_proof(self):
        api=FakeApi();baseline=p.pinned_baseline()
        real_digest=p.metadata_digest
        # Only old body fixture is synthetic: no unpublished old archive bytes
        # required by unit tests. The v1.0.2 exact body is tested unmocked.
        def digest(r):
            if r["id"]==505612377 and r["body"]=="synthetic old body":
                return baseline["releases"][0]["metadataSha256"]
            return real_digest(r)
        self.assertEqual(real_digest(api.routes["/releases/506660190"]),baseline["releases"][1]["metadataSha256"])
        with patch.object(p,"metadata_digest",side_effect=digest):
            receipt=p.live_baseline(api,baseline)
            self.assertEqual([r["assetCount"] for r in receipt["releases"]],[5,9])
            self.assertFalse(receipt["backupBytesVerifiedHere"])
            self.assertFalse(receipt["publicationAuthorized"])
            self.assertEqual(len(api.paths),13)
            for field,bad in (("id",999),("draft",True),("immutable",True),("prerelease",True),
                              ("body","changed"),("target_commitish","main"),("assets",[])):
                api=FakeApi();api.routes["/releases/tags/v1.0.2"][field]=bad
                with self.subTest(field=field),self.assertRaises(ValueError):
                    p.live_baseline(api,baseline)
            api=FakeApi();api.routes["/git/ref/tags/v1.0.1"]["object"]["sha"]="e"*40
            with self.assertRaises(ValueError):p.live_baseline(api,baseline)
            api=FakeApi();api.routes["/releases/506660190/assets?per_page=100&page=1"][0]["digest"]="sha256:"+"e"*64
            with self.assertRaises(ValueError):p.live_baseline(api,baseline)


if __name__=="__main__":
    unittest.main()
