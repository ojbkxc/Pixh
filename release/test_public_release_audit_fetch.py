"""Synthetic anonymous HTTP and local scratch tests, never download real binaries."""
import copy
import hashlib
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch, Mock
import urllib.request

from public_release_audit_fetch import (API, DOWNLOAD, MANIFEST, _fetch_verified,
    _manifest_shape, _safe_url, _PublicRedirect, _anonymous_opener, _recheck_verified)

def sha(data):
    return hashlib.sha256(data).hexdigest()

class Response(io.BytesIO):
    status=200
    def __init__(self,data,url):
        super().__init__(data)
        self.url=url
    def geturl(self):
        return self.url

class SyntheticRelease:
    def __init__(self):
        self.manifest=json.loads(MANIFEST.read_text(encoding="utf-8"))
        self.contents={}
        # Only the injected internal test fixture uses synthetic payload bytes.
        for target,asset in self.manifest["assets"].items():
            data=("synthetic installer "+target).encode()
            self.contents[asset["name"]]=data
            asset.update(bytes=len(data),sha256=sha(data))
        checksum="".join(f"{asset['sha256']}  {asset['name']}\n"
                         for asset in self.manifest["assets"].values()).encode()
        self.contents["SHA256SUMS.txt"]=checksum
        self.manifest["checksum"].update(bytes=len(checksum),sha256=sha(checksum))
        m=self.manifest
        self.repo={"id":m["repositoryId"],"full_name":m["repository"],"private":False}
        self.ref={"ref":"refs/tags/v1.0.1","object":{"type":"tag","sha":m["tagObjectSha"]}}
        self.tag={"sha":m["tagObjectSha"],"tag":m["tag"],
                  "object":{"type":"commit","sha":m["sourceCommit"]}}
        self.commit={"sha":m["sourceCommit"],"tree":{"sha":m["sourceTree"]}}
        self.release={"id":m["releaseId"],"tag_name":m["tag"],"target_commitish":m["sourceCommit"],
                      "published_at":m["publishedAt"],"draft":False,"prerelease":False,
                      "assets":[{"id":x["id"],"name":x["name"],"size":x["bytes"],
                                 "digest":"sha256:"+x["sha256"],"state":"uploaded",
                                 "browser_download_url":DOWNLOAD+x["name"]}
                                for x in [m["checksum"],*m["assets"].values()]]}
        self.calls=[]
        self.change_after=False
        self.release_reads=0
    def fetch(self,url,kind):
        self.calls.append((url,kind))
        m=self.manifest
        if url==API: data=self.repo
        elif url==API+"/git/ref/tags/v1.0.1": data=self.ref
        elif url==API+"/git/tags/"+m["tagObjectSha"]: data=self.tag
        elif url==API+"/git/commits/"+m["sourceCommit"]: data=self.commit
        elif url==API+"/releases/tags/v1.0.1":
            self.release_reads+=1
            data=copy.deepcopy(self.release)
            if self.change_after and self.release_reads>1:
                data["assets"][0]["id"]+=1
        elif url.startswith(DOWNLOAD):
            return Response(self.contents[url.removeprefix(DOWNLOAD)],url)
        else: raise AssertionError("unexpected request")
        return Response(json.dumps(data).encode(),url)

class AuditFetchTests(unittest.TestCase):
    def setUp(self):
        self.fixture=SyntheticRelease()
        self.tmp=tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.work=Path(self.tmp.name).resolve()
    def fetch(self,target="windows-x64"):
        return _fetch_verified(self.fixture.manifest,target,self.work,self.fixture.fetch)
    def test_pinned_manifest(self):
        m=_manifest_shape(json.loads(MANIFEST.read_text()))
        self.assertEqual(m["releaseId"],505612377)
        self.assertEqual(m["checksum"]["bytes"],368)
        self.assertEqual(m["assets"]["windows-x64"]["bytes"],2978339)
        self.assertEqual(m["sourceCommit"],"3f89d5fad4ee2b003a7e363e16b02aaf2c4e933d")
    def test_exact_selected_bytes_and_pre_post_metadata(self):
        result=self.fetch()
        self.assertEqual(result.path.read_bytes(),self.fixture.contents[result.asset["name"]])
        self.assertEqual(result.target,"windows-x64")
        self.assertEqual(self.fixture.release_reads,2)
        self.assertEqual([url.removeprefix(DOWNLOAD) for url,kind in self.fixture.calls if kind=="asset"],
                         ["SHA256SUMS.txt",result.asset["name"]])
    def test_tag_moved_refused_before_checksum_or_asset(self):
        self.fixture.ref["object"]["sha"]="a"*40
        with self.assertRaisesRegex(ValueError,"tag-ref-mismatch"): self.fetch()
        self.assertFalse(any(kind=="asset" for _,kind in self.fixture.calls))
    def test_repository_id_and_tree_mismatch(self):
        self.fixture.repo["id"]+=1
        with self.assertRaisesRegex(ValueError,"repository-mismatch"): self.fetch()
        self.fixture=SyntheticRelease()
        self.fixture.commit["tree"]["sha"]="a"*40
        with self.assertRaisesRegex(ValueError,"source-tree-mismatch"): self.fetch()
    def test_changed_release_metadata_refused_before_bytes(self):
        for key,value in (("id",9),("digest","sha256:"+"f"*64),("size",99),("name","other.exe"),
                          ("browser_download_url","https://example.invalid/asset"),("state","new")):
            self.fixture=SyntheticRelease()
            self.fixture.release["assets"][1][key]=value
            with self.assertRaises(ValueError): self.fetch()
            self.assertFalse(any(kind=="asset" for _,kind in self.fixture.calls))
        self.assertFalse(any(self.work.iterdir()))
    def test_checksum_changed_refused_before_selected_asset(self):
        self.fixture.contents["SHA256SUMS.txt"]=b"changed"
        with self.assertRaisesRegex(ValueError,"checksum-bytes"): self.fetch()
        self.assertEqual([url for url,kind in self.fixture.calls if kind=="asset"],[DOWNLOAD+"SHA256SUMS.txt"])
        self.assertFalse(any(self.work.iterdir()))
    def test_wrong_asset_bytes_fail_closed(self):
        target="windows-x64"
        name=self.fixture.manifest["assets"][target]["name"]
        for mode in ("same-size","short","long"):
            with tempfile.TemporaryDirectory() as tmp:
                self.work=Path(tmp).resolve()
                self.fixture=SyntheticRelease()
                original=self.fixture.contents[name]
                self.fixture.contents[name]=(b"X"+original[1:] if mode=="same-size" else
                                              original[:-1] if mode=="short" else original+b"X")
                with self.assertRaises(ValueError): self.fetch()
    def test_release_metadata_changes_after_download(self):
        self.fixture.change_after=True
        with self.assertRaisesRegex(ValueError,"release-asset-mismatch"): self.fetch()
        self.assertEqual(self.fixture.release_reads,2)
    def test_post_install_recheck_metadata_and_local_bytes(self):
        result=self.fetch()
        calls_before=len(self.fixture.calls)
        _recheck_verified(self.fixture.manifest,result,self.fixture.fetch)
        self.assertEqual(self.fixture.release_reads,3)
        self.assertTrue(all(kind=="json" for _,kind in self.fixture.calls[calls_before:]))
        self.fixture.release["assets"][0]["id"]+=1
        with self.assertRaisesRegex(ValueError,"release-asset-mismatch"):
            _recheck_verified(self.fixture.manifest,result,self.fixture.fetch)
        # Even intact public metadata cannot bless a changed local file.
        self.fixture.release["assets"][0]["id"]-=1
        result.path.write_bytes(b"mutated after install")
        with self.assertRaisesRegex(ValueError,"recheck-bytes"):
            _recheck_verified(self.fixture.manifest,result,self.fixture.fetch)

    def test_non_fresh_work_refused_without_network(self):
        (self.work/"existing").write_text("keep")
        with self.assertRaisesRegex(ValueError,"work-not-fresh"): self.fetch()
        self.assertFalse(self.fixture.calls)
    def test_untrusted_redirect_and_urls_refused(self):
        for url in ("http://github.com/a","https://example.invalid/a",
                    "https://user:pass@github.com/a","https://github.com:444/a"):
            with self.assertRaises(ValueError): _safe_url(url)
        request=urllib.request.Request(API)
        with self.assertRaises(ValueError):
            _PublicRedirect().redirect_request(request,None,302,"redirect",{},"https://example.invalid/a")
    def test_anonymous_get_has_no_authorization(self):
        opener=Mock()
        with patch("urllib.request.build_opener",return_value=opener):
            _anonymous_opener()(API,"json")
        req=opener.open.call_args.args[0]
        self.assertEqual(req.get_method(),"GET")
        self.assertFalse(any(k.lower() in ("authorization","cookie") for k,v in req.header_items()))

if __name__=="__main__":
    unittest.main()
