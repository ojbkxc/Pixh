"""Offline unit contracts; no GitHub request, real signature, or publication."""
import base64
import hashlib
import json
from pathlib import Path
import tempfile
import unittest
from unittest import mock

import audit_v102_public as gate


def fixture():
    data={name:("synthetic:"+name).encode() for name in gate.NAMES if name!=gate.SUMS}
    assets={name:{"id":1000+i,"bytes":len(raw),"sha256":gate.sha(raw)}
            for i,(name,raw) in enumerate(sorted(data.items()))}
    data[gate.SUMS]=gate.checksum_text(assets)
    assets[gate.SUMS]={"id":1100,"bytes":len(data[gate.SUMS]),"sha256":gate.sha(data[gate.SUMS])}
    m={"schema":"pixh-v102-independent-public-readback-v1","repository":gate.REPO,
       "repositoryId":gate.REPO_ID,"tag":gate.TAG,"version":"1.0.2","sourceCommit":"a"*40,
       "sourceTree":"b"*40,"tagObjectSha":"c"*40,"releaseId":1234,"targetCommitish":"a"*40,
       "releaseName":"Pixh v1.0.2","releaseBodySha256":gate.sha(b"fixture body"),
       "publicKeyFingerprint":"d"*64,"verifierSha256":"e"*64,"runId":"456","runAttempt":"1",
       "overlaySha256":"1"*64,"signedSetSha256":"2"*64,"assets":assets}
    return m,data


def remote_rows(m):
    return [{"id":row["id"],"name":name,"size":row["bytes"],"state":"uploaded",
             "digest":"sha256:"+row["sha256"],"url":gate.API+"/releases/assets/"+str(row["id"]),
             "browser_download_url":"https://github.com/"+gate.REPO+"/releases/download/"+m["tag"]+"/"+name}
            for name,row in m["assets"].items()]


def release(m,rows):
    return {"id":m["releaseId"],"name":m["releaseName"],"body":"fixture body",
            "tag_name":m["tag"],"target_commitish":m["targetCommitish"],"draft":False,
            "prerelease":False,"immutable":False,"published_at":"2027-01-01T00:00:00Z","assets":rows}


class Fake:
    def __init__(self,m,data):
        self.m,self.data=m,data
        rows=remote_rows(m)
        ident=gate.canonical({"repository":gate.REPO,"version":"1.0.2","appIdentifier":"com.ojbkxc.pixh",
          "publication":{"state":"disabled","updateEndpoint":None,"updaterPublicKey":None,"signingEnabled":False}})
        self.routes={
          "":{"id":gate.REPO_ID,"full_name":gate.REPO,"private":False},
          "/git/ref/tags/"+m["tag"]:{"ref":"refs/tags/"+m["tag"],"object":{"type":"tag","sha":m["tagObjectSha"]}},
          "/git/tags/"+m["tagObjectSha"]:{"sha":m["tagObjectSha"],"tag":m["tag"],
              "object":{"type":"commit","sha":m["sourceCommit"]}},
          "/git/commits/"+m["sourceCommit"]:{"sha":m["sourceCommit"],"tree":{"sha":m["sourceTree"]}},
          "/releases/tags/"+m["tag"]:release(m,rows),
          "/releases/"+str(m["releaseId"]):release(m,rows),
          "/releases/"+str(m["releaseId"])+"/assets?per_page=100&page=1":rows,
          "/contents/release/identity.json?ref="+m["sourceCommit"]:{"type":"file","encoding":"base64",
              "path":"release/identity.json","size":len(ident),"content":base64.b64encode(ident).decode(),
              "sha":hashlib.sha1(b"blob "+str(len(ident)).encode()+b"\0"+ident).hexdigest()}}
        self.downloaded=[]
    def get(self,path,*,list_response=False):
        return self.routes[path]
    def download(self,tag,name,record,path):
        self.downloaded.append((tag,name))
        path.write_bytes(self.data[(tag,name)])


class Contracts(unittest.TestCase):
    def plan(self,m):
        raw=gate.canonical(m)
        return gate.expected_plan(raw,gate.sha(raw))

    def test_exact_plan_and_distinct_names_ids_checksum(self):
        m,_=fixture()
        self.assertEqual(self.plan(m),m)
        raw=gate.canonical(m)
        with self.assertRaises(ValueError):
            gate.expected_plan(raw,"0"*64)
        for key,value in (("tag","v1.0.1"),("sourceCommit",gate.OLD["sourceCommit"]),
                          ("releaseId",gate.OLD["releaseId"]),("runAttempt","0")):
            with self.subTest(key=key),self.assertRaises(ValueError):
                self.plan(dict(m,**{key:value}))
        for altered in (
            {k:v for k,v in m["assets"].items() if not k.endswith(".sig")},
            dict(m["assets"],**{gate.ASSETS[0]:dict(m["assets"][gate.ASSETS[0]],id=m["assets"][gate.SUMS]["id"])}),
            dict(m["assets"],**{gate.SUMS:dict(m["assets"][gate.SUMS],sha256="9"*64)}),
        ):
            with self.assertRaises(ValueError):
                self.plan(dict(m,assets=altered))

    def test_asset_state_id_and_independent_views_must_match(self):
        m,_=fixture();rows=remote_rows(m)
        self.assertEqual(len(gate.asset_rows(rows,m["assets"],gate.TAG)),9)
        for patch in ({"state":"starter"},{"digest":None},{"id":999},{"size":999},
                      {"browser_download_url":"https://example.test/fixture"}):
            with self.subTest(patch=patch),self.assertRaises(ValueError):
                gate.asset_rows([dict(rows[0],**patch),*rows[1:]],m["assets"],gate.TAG)
        c=Fake(m,{})
        gate.snapshot(c,m,m["assets"])
        c.routes["/releases/"+str(m["releaseId"])]["draft"]=True
        with self.assertRaises(ValueError):
            gate.snapshot(c,m,m["assets"])
        c=Fake(m,{})
        c.routes["/git/ref/tags/"+gate.TAG]["object"]["sha"]="9"*40
        with self.assertRaises(ValueError):
            gate.snapshot(c,m,m["assets"])

    def test_pinned_target_commitish_does_not_replace_annotated_tag_proof(self):
        m,_=fixture()
        for target in (m["sourceCommit"],"main"):
            with self.subTest(target=target):
                plan=dict(m,targetCommitish=target)
                self.assertEqual(self.plan(plan),plan)
                c=Fake(plan,{})
                gate.snapshot(c,plan,plan["assets"])
                other="main" if target==plan["sourceCommit"] else plan["sourceCommit"]
                c.routes["/releases/"+str(plan["releaseId"])]["target_commitish"]=other
                with self.assertRaises(ValueError):
                    gate.snapshot(c,plan,plan["assets"])
                c=Fake(plan,{})
                c.routes["/git/tags/"+plan["tagObjectSha"]]["object"]["sha"]="9"*40
                with self.assertRaises(ValueError):
                    gate.snapshot(c,plan,plan["assets"])
        for invalid in ("master","refs/heads/main","9"*40,None):
            with self.subTest(invalid=invalid),self.assertRaises(ValueError):
                self.plan(dict(m,targetCommitish=invalid))
        with self.assertRaises(ValueError):
            self.plan({k:v for k,v in m.items() if k!="targetCommitish"})

    def test_old_restored_publication_timestamp_and_target_must_match(self):
        m=dict(gate.OLD,assets=gate.old_expected(),releaseName="Pixh v1.0.1")
        rows=remote_rows(m)
        actual=release(m,rows)
        self.assertEqual(m["targetCommitish"],m["sourceCommit"])
        self.assertEqual(gate.OLD["publishedAt"],"2027-01-01T12:45:49Z")
        actual["published_at"]=m["publishedAt"]
        with mock.patch.object(gate,"old_metadata",return_value="synthetic"):
            gate.release_view(actual,m,m["assets"],True)
            for patch in ({"published_at":"2026-12-31T16:50:08Z"},{"target_commitish":"main"}):
                with self.subTest(patch=patch),self.assertRaises(ValueError):
                    gate.release_view(dict(actual,**patch),m,m["assets"],True)

    def test_source_policy_from_exact_commit_and_old_pins(self):
        m,_=fixture(); c=Fake(m,{})
        gate.source_identity(c,m)
        c.routes["/contents/release/identity.json?ref="+m["sourceCommit"]]["sha"]="0"*40
        with self.assertRaises(ValueError):
            gate.source_identity(c,m)
        self.assertEqual(len(gate.old_expected()),5)
        self.assertEqual(gate.OLD["releaseId"],505612377)
        with self.assertRaises(ValueError):
            gate.old_metadata(release(m,remote_rows(m)))

    def test_full_synthetic_pipeline_counts_download_and_verifier_calls(self):
        m,data=fixture()
        old_m=dict(m,tag="v1.0.1",tagObjectSha="3"*40,sourceCommit="4"*40,
                   sourceTree="5"*40,releaseId=1235,targetCommitish="4"*40,publishedAt="2027-01-01T00:00:00Z")
        old_data={"old-a":b"a","old-b":b"b","old-c":b"c","old-d":b"d",gate.SUMS:b"sums"}
        old_rows={name:{"id":2000+i,"bytes":len(raw),"sha256":gate.sha(raw)}
                  for i,(name,raw) in enumerate(old_data.items())}
        old_m["assets"]=old_rows
        old_pins=dict(old_m,assets={name:(row["id"],row["bytes"],row["sha256"])
                                   for name,row in old_rows.items()})
        c=Fake(m,{**{(gate.TAG,k):v for k,v in data.items()},
                  **{("v1.0.1",k):v for k,v in old_data.items()}})
        c.routes.update({k:v for k,v in Fake(old_m,{}).routes.items() if k and
                         not k.startswith("/contents")})
        def synthetic_verify(**kwargs):
            self.assertEqual(kwargs["version"],"1.0.2")
            name=kwargs["expected_basename"]
            return {"schema":"pixh-tauri-detached-signature-v1","version":"1.0.2","asset":name,
                    "assetSha256":m["assets"][name]["sha256"],
                    "signatureSha256":m["assets"][name+".sig"]["sha256"],
                    "publicKeyFingerprint":m["publicKeyFingerprint"],"verifierSha256":m["verifierSha256"],
                    "detachedSignatureVerified":True,"osCodeSigningVerified":False,
                    "automaticUpdaterVerified":False,"publicationAuthorized":False}
        verify=mock.Mock(side_effect=synthetic_verify)
        with mock.patch.object(gate,"OLD",old_pins),mock.patch.object(gate,"old_metadata",return_value="synthetic"),tempfile.TemporaryDirectory() as scratch:
            result=gate.audit(c,m,Path(scratch).resolve(),None,None,verify)
            self.assertEqual(len(c.downloaded),14)
            self.assertEqual(verify.call_count,4)
            self.assertEqual(result["newAssetsDownloaded"],9)
            self.assertTrue(result["oldTagAndFiveAssetsUnchanged"])
            self.assertFalse(result["systemInstallPerformedHere"])
        # Losing any signature proof must refuse; unit fixture is not crypto.
        verify=mock.Mock(return_value={})
        with mock.patch.object(gate,"OLD",old_pins),mock.patch.object(gate,"old_metadata",return_value="synthetic"),tempfile.TemporaryDirectory() as scratch:
            with self.assertRaises(ValueError):
                gate.audit(c,m,Path(scratch).resolve(),None,None,verify)
            self.assertEqual(verify.call_count,1)

    def test_cli_imports_actual_legacy_default_without_requiring_global_version(self):
        import verify_detached_signature as verifier
        self.assertEqual(verifier.VERSION,"1.0.1")
        m,_=fixture()
        with tempfile.TemporaryDirectory() as scratch:
            root=Path(scratch).resolve()
            plan=root/"plan.json";raw=gate.canonical(m);plan.write_bytes(raw)
            pub=root/"pub";pub.write_bytes(b"synthetic")
            exe=root/"minisign";exe.write_bytes(b"synthetic")
            argv=["audit", "--expected",str(plan),"--expected-sha256",gate.sha(raw),
                  "--public-key",str(pub),"--verifier",str(exe)]
            with mock.patch("sys.argv",argv),mock.patch.dict("os.environ",{},clear=True),mock.patch.object(gate,"audit",return_value={}) as audit,mock.patch("builtins.print"):
                gate.main()
                audit.assert_called_once()
                self.assertIs(audit.call_args.args[-1],verifier.verify_detached_signature)

    def test_closed_redirect_and_exact_get_only(self):
        for url in ("http://github.com/fixture","https://evil.test/fixture",
                    "https://user@github.com/fixture","https://github.com:444/fixture"):
            with self.assertRaises(ValueError):
                gate.url_ok(url,{"github.com"})
        c=gate.Anonymous()
        with mock.patch.object(c.opener,"open") as open_:
            with self.assertRaises(ValueError):
                c.open("https://evil.test/fixture","asset")
            open_.assert_not_called()
        with self.assertRaises(ValueError):
            gate.loads(b'{"x":1,"x":2}')


if __name__=="__main__":
    unittest.main()
