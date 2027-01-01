"""Independent anonymous Pixh v1.0.2 public readback. GET only, no publisher.

Expected hashes MUST come from the separately trusted pre-public signed plan
and exact draft/tag creation evidence (not the release being audited). The
digest parameter is a trust input, not a signature or authorization.
"""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import tempfile
import urllib.error
import urllib.parse
import urllib.request

REPO="ojbkxc/Pixh"
REPO_ID=1519224815
API="https://api.github.com/repos/"+REPO
TAG="v1.0.2"
SHA=re.compile(r"[0-9a-f]{64}\Z")
OID=re.compile(r"[0-9a-f]{40}\Z")
META=512*1024
MAX_ASSET=2*1024*1024*1024
MAX_TOTAL=2*1024*1024*1024
ASSETS=("Pixh-1.0.2-linux-x64.deb","Pixh-1.0.2-macos-arm64.dmg",
        "Pixh-1.0.2-macos-x64.dmg","Pixh-1.0.2-windows-x64.exe")
SUMS="SHA256SUMS.txt"
NAMES=frozenset((*ASSETS,*(name+".sig" for name in ASSETS),SUMS))
OLD={"tag":"v1.0.1","tagObjectSha":"f87f41083518fee60e7f47874d902b170fd69d9b",
     "sourceCommit":"3f89d5fad4ee2b003a7e363e16b02aaf2c4e933d",
     "sourceTree":"c6ca21a4cd49339c05f0c94565619aff1876ea83","releaseId":505612377,
     "publishedAt":"2027-01-01T12:45:49Z",
     "targetCommitish":"3f89d5fad4ee2b003a7e363e16b02aaf2c4e933d",
     "assets":{
        "Pixh-1.0.1-linux-x64.deb":(979150373,4744318,"a69bfc42558b451b57f25ec8939821c910d6bf55b5f51b1e1ba53886f2f1e034"),
        "Pixh-1.0.1-macos-arm64.dmg":(979150352,4510700,"e73cddb802374e49545e00b1641d85f42419aafac4a7292fd3fba11ee17b7611"),
        "Pixh-1.0.1-macos-x64.dmg":(979150358,4714963,"f6f8f2c635d91710b2c2fcb0c5470fb6400805619ec5cd08656d16c0f5a3ca0b"),
        "Pixh-1.0.1-windows-x64.exe":(979150369,2978339,"4130dfefea098457571b8c5925086a35418e6994667d4db34ecae4fb31836f0d"),
        SUMS:(979150359,368,"7747abbc196e2f291a8b321eb55b9e80bb263866ffe4467086fc657abba45d39")}}
OLD_META="18ef679822b32f06e3809da0b94f93240e255fcec280f0b84db730581a070b65"
OLD_CRLF_META="9c3cdf58cbf02e70c1ed7f91bafe2ffb61c21b842a51fb61f6aff968996d7665"
OLD_CRLF_BODY="256c184b6d49bc9d7c0f1814032028bf9dacdd25093e1e0ca89bb50f5fb05b72"
OLD_LF_BODY="99846bf894a180bec163c5a4feaead0638e4bb3f175ffea38f29ac70d2e49905"
META_FIELDS=("name","body","target_commitish","draft","prerelease","immutable","tag_name","id")
CDN={"release-assets.githubusercontent.com","objects.githubusercontent.com","github-releases.githubusercontent.com"}


class Refused(ValueError):
    pass


STAGES=frozenset(("PLAN","SOURCE","NEW_SNAPSHOT","OLD_SNAPSHOT","DOWNLOAD_NEW",
                  "DOWNLOAD_OLD","SIGNATURES","READBACK","FINAL"))
AUDIT_STAGE="PLAN"


def boundary(stage):
    global AUDIT_STAGE
    check(stage in STAGES,"audit-stage")
    AUDIT_STAGE=stage


def check(ok, reason):
    if not ok:
        raise Refused(reason)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def canonical(data):
    return (json.dumps(data,sort_keys=True,separators=(",",":"),ensure_ascii=True)+"\n").encode("ascii")


def unique(pairs):
    out={}
    for key,value in pairs:
        check(key not in out,"audit-duplicate-json-key")
        out[key]=value
    return out


def loads(data):
    return json.loads(data.decode("utf-8"),object_pairs_hook=unique)


def ordinary(path):
    check(path.is_absolute() and path.resolve(strict=True)==path and not path.is_symlink()
          and stat.S_ISREG(path.lstat().st_mode) and path.lstat().st_nlink==1,
          "audit-local-ordinary-file")


def small(path,limit):
    ordinary(path)
    with path.open("rb") as f:
        raw=f.read(limit+1)
    check(len(raw)<=limit,"audit-local-limit")
    return raw


def digest(path):
    ordinary(path)
    with path.open("rb") as f:
        return (path.stat().st_size,hashlib.file_digest(f,"sha256").hexdigest())


def expected_plan(raw,pin):
    check(isinstance(pin,str) and SHA.fullmatch(pin) and sha(raw)==pin,"audit-plan-pin")
    m=loads(raw)
    check(type(m) is dict and set(m)=={"schema","repository","repositoryId","tag","version",
        "sourceCommit","sourceTree","tagObjectSha","releaseId","releaseName","releaseBodySha256","targetCommitish",
        "publicKeyFingerprint","verifierSha256","runId","runAttempt","overlaySha256","signedSetSha256","assets"},"audit-plan-shape")
    check(m["schema"]=="pixh-v102-independent-public-readback-v1" and m["repository"]==REPO
          and type(m["repositoryId"]) is int and m["repositoryId"]==REPO_ID
          and m["tag"]==TAG and m["version"]=="1.0.2"
          and type(m["releaseId"]) is int and m["releaseId"]>0 and m["releaseId"]!=OLD["releaseId"]
          and m["releaseName"]=="Pixh v1.0.2"
          and isinstance(m["targetCommitish"],str) and m["targetCommitish"] in (m["sourceCommit"],"main")
          and all(isinstance(m[k],str) and re.fullmatch(r"[1-9]\d{0,18}",m[k]) for k in ("runId","runAttempt")),
          "audit-plan-identity")
    check(all(isinstance(m[k],str) and OID.fullmatch(m[k]) for k in
              ("sourceCommit","sourceTree","tagObjectSha"))
          and m["tagObjectSha"]!=OLD["tagObjectSha"] and m["sourceCommit"]!=OLD["sourceCommit"]
          and all(isinstance(m[k],str) and SHA.fullmatch(m[k]) for k in
                  ("releaseBodySha256","publicKeyFingerprint","verifierSha256","overlaySha256","signedSetSha256")),"audit-plan-digests")
    rows=m["assets"]
    check(type(rows) is dict and set(rows)==NAMES,"audit-plan-asset-set")
    for name,row in rows.items():
        limit=8192 if name.endswith(".sig") else 4096 if name==SUMS else MAX_ASSET
        check(type(row) is dict and set(row)=={"id","bytes","sha256"} and type(row["id"]) is int and row["id"]>0
              and row["id"] not in {item[0] for item in OLD["assets"].values()} and type(row["bytes"]) is int
              and 0<row["bytes"]<=limit and isinstance(row["sha256"],str) and SHA.fullmatch(row["sha256"]),
              "audit-plan-asset")
    check(len({row["id"] for row in rows.values()})==len(rows),"audit-plan-asset-id")
    check(sum(row["bytes"] for row in rows.values())<=MAX_TOTAL,"audit-plan-total")
    sums=checksum_text(rows)
    check((len(sums),sha(sums))==(rows[SUMS]["bytes"],rows[SUMS]["sha256"]),"audit-plan-checksum")
    return m


def checksum_text(rows):
    return "".join(f'{rows[name]["sha256"]}  {name}\n' for name in sorted(set(rows)-{SUMS})).encode("ascii")


def url_ok(url,hosts):
    u=urllib.parse.urlsplit(url)
    check(u.scheme=="https" and u.hostname in hosts and u.port in (None,443)
          and u.username is None and u.password is None and not u.fragment,
          "audit-unsafe-https-url")


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self,*args,**kwargs):
        return None


class Anonymous:
    def __init__(self):
        self.opener=urllib.request.build_opener(urllib.request.ProxyHandler({}),NoRedirect())
        self.remaining=None
        self.api_calls=0

    def open(self,url,kind):
        # API JSON never follows redirects. Public binary downloads may only
        # follow a bounded GitHub CDN redirect, never any credentials/proxy.
        allowed={"api.github.com"} if kind=="json" else {"github.com",*CDN}
        for _ in range(3):
            url_ok(url,allowed)
            req=urllib.request.Request(url,method="GET",headers={
                "User-Agent":"Pixh-independent-public-readback",
                "Accept":"application/vnd.github+json" if kind=="json" else "application/octet-stream",
                "X-GitHub-Api-Version":"2026-03-10","Cache-Control":"no-cache,no-store","Pragma":"no-cache"})
            try:
                response=self.opener.open(req,timeout=45)
            except urllib.error.HTTPError as error:
                if kind=="asset" and error.code==302:
                    loc=error.headers.get("Location")
                    error.close()
                    check(isinstance(loc,str),"audit-asset-redirect")
                    url_ok(loc,CDN)
                    url=loc
                    continue
                status=error.code
                error.close()
                if status in (403,429): raise Refused("audit-rate-limited-or-denied") from None
                if status==404: raise Refused("audit-not-public") from None
                raise Refused("audit-http-unavailable") from None
            check(response.status==200 and response.geturl()==url,"audit-http-not-exact")
            if kind=="json":
                raw=response.headers.get("X-RateLimit-Remaining","")
                check(raw.isdecimal(),"audit-rate-budget-unavailable")
                remaining=int(raw)
                if self.remaining is None:
                    check(remaining>=40,"audit-rate-budget-insufficient")
                else:
                    check(0<=remaining<=self.remaining,"audit-rate-budget-changed")
                self.remaining=remaining
                self.api_calls+=1
                check(remaining>0 and self.api_calls<=40,"audit-rate-budget-exhausted")
            return response
        raise Refused("audit-redirect-limit")

    def get(self,path,*,list_response=False):
        check(path.startswith("/") or path=="","audit-api-path")
        with self.open(API+path,"json") as response:
            raw=response.read(META+1)
            check(len(raw)<=META,"audit-api-limit")
            check(not list_response or 'rel="next"' not in response.headers.get("Link",""),
                  "audit-list-pagination")
        result=loads(raw)
        check(type(result) is (list if list_response else dict),"audit-api-shape")
        return result

    def download(self,tag,name,record,path):
        check(name==path.name and not path.exists() and not path.is_symlink(),"audit-destination")
        url="https://github.com/"+REPO+"/releases/download/"+tag+"/"+name
        count=0
        h=hashlib.sha256()
        with self.open(url,"asset") as response,path.open("xb") as output:
            while True:
                block=response.read(min(128*1024,record["bytes"]-count+1))
                if not block: break
                count+=len(block)
                check(count<=record["bytes"],"audit-asset-oversize")
                h.update(block);output.write(block)
        actual=(count,h.hexdigest())
        check(actual==(record["bytes"],record["sha256"]) and digest(path)==actual,"audit-asset-bytes")


def metadata_digest(release):
    check(all(key in release for key in META_FIELDS),"audit-release-fields")
    return sha(canonical({key:release[key] for key in META_FIELDS}))


def old_metadata(release):
    actual=metadata_digest(release)
    if actual==OLD_META: return actual
    check(actual==OLD_CRLF_META and isinstance(release["body"],str),"audit-old-release-metadata")
    raw=release["body"].encode("utf-8")
    normalized=release["body"].replace("\r\n","\n")
    clean=normalized.encode("utf-8")
    check(len(raw)==1957 and raw.count(b"\r\n")==37 and sha(raw)==OLD_CRLF_BODY
          and len(clean)==1920 and b"\r" not in clean and sha(clean)==OLD_LF_BODY
          and metadata_digest({**release,"body":normalized})==OLD_META,
          "audit-old-release-metadata")
    return OLD_META


def asset_rows(rows,expected,tag):
    check(type(rows) is list and len(rows)==len(expected),"audit-asset-count")
    found={}
    ids=set()
    for row in rows:
        check(type(row) is dict and row.get("name") in expected,"audit-asset-name")
        name=row["name"]; pin=expected[name]
        aid=row.get("id")
        check(name not in found and type(aid) is int and aid>0 and aid not in ids
              and ("id" not in pin or pin["id"]==aid)
              and row.get("state")=="uploaded" and type(row.get("size")) is int
              and row["size"]==pin["bytes"] and row.get("digest")=="sha256:"+pin["sha256"]
              and row.get("url")==API+"/releases/assets/"+str(aid)
              and row.get("browser_download_url")=="https://github.com/"+REPO+"/releases/download/"+tag+"/"+name,
              "audit-asset-metadata")
        ids.add(aid)
        found[name]=(aid,row["size"],row["digest"])
    check(set(found)==set(expected),"audit-asset-set")
    return found


def release_view(release,m,expected,old=False):
    check(type(release.get("id")) is int and release["id"]==m["releaseId"]
          and release.get("tag_name")==m["tag"] and release.get("target_commitish")==m["targetCommitish"]
          and release.get("draft") is False and release.get("prerelease") is False
          and type(release.get("immutable")) is bool
          and isinstance(release.get("published_at"),str)
          and re.fullmatch(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ",release["published_at"]),
          "audit-release-view")
    if old:
        check(release["published_at"]==OLD["publishedAt"],"audit-old-published-at")
        meta=old_metadata(release)
    else:
        check(release.get("name")==m["releaseName"] and isinstance(release.get("body"),str)
              and sha(release["body"].encode("utf-8"))==m["releaseBodySha256"],"audit-release-body")
        meta=metadata_digest(release)
    return {"meta":meta,"publishedAt":release["published_at"],
            "immutable":release["immutable"],"assets":asset_rows(release.get("assets"),expected,m["tag"])}


def snapshot(c,m,expected,old=False):
    ref=c.get("/git/ref/tags/"+m["tag"])
    check(ref.get("ref")=="refs/tags/"+m["tag"] and
          ref.get("object",{}).get("type")=="tag" and ref["object"].get("sha")==m["tagObjectSha"],
          "audit-tag-ref")
    tag=c.get("/git/tags/"+m["tagObjectSha"])
    check(tag.get("sha")==m["tagObjectSha"] and tag.get("tag")==m["tag"]
          and tag.get("object",{}).get("type")=="commit"
          and tag["object"].get("sha")==m["sourceCommit"],"audit-tag-target")
    commit=c.get("/git/commits/"+m["sourceCommit"])
    check(commit.get("sha")==m["sourceCommit"] and commit.get("tree",{}).get("sha")==m["sourceTree"],
          "audit-source-tree")
    by_tag=release_view(c.get("/releases/tags/"+m["tag"]),m,expected,old)
    by_id=release_view(c.get("/releases/"+str(m["releaseId"])),m,expected,old)
    check(by_tag==by_id,"audit-release-views-differ")
    rows=c.get("/releases/"+str(m["releaseId"])+"/assets?per_page=100&page=1",list_response=True)
    check(asset_rows(rows,expected,m["tag"])==by_tag["assets"],"audit-asset-views-differ")
    return by_tag


def checked_repo(c):
    repo=c.get("")
    check(repo.get("id")==REPO_ID and repo.get("full_name")==REPO and repo.get("private") is False,
          "audit-repository")


def source_identity(c,m):
    row=c.get("/contents/release/identity.json?ref="+m["sourceCommit"])
    check(row.get("type")=="file" and row.get("encoding")=="base64"
          and row.get("path")=="release/identity.json","audit-source-identity")
    raw=base64.b64decode(row["content"].replace("\n",""),validate=True)
    check(len(raw)<=8192 and row.get("size")==len(raw)
          and row.get("sha")==hashlib.sha1(b"blob "+str(len(raw)).encode()+b"\0"+raw).hexdigest(),
          "audit-source-identity-bytes")
    identity=loads(raw)
    check(identity.get("repository")==REPO and identity.get("version")=="1.0.2"
          and identity.get("appIdentifier")=="com.ojbkxc.pixh"
          and identity.get("publication")=={"state":"disabled","updateEndpoint":None,
                                          "updaterPublicKey":None,"signingEnabled":False},
          "audit-source-updater-policy")


def old_expected():
    return {name:{"id":row[0],"bytes":row[1],"sha256":row[2]} for name,row in OLD["assets"].items()}


def audit(c,m,work,public_key,verifier,verify):
    check(work.is_absolute() and work.resolve(strict=True)==work and work.is_dir()
          and not work.is_symlink() and not any(work.iterdir()),"audit-owned-work")
    old=old_expected()
    total=sum(row["bytes"] for row in (*m["assets"].values(),*old.values()))
    check(shutil.disk_usage(work).free>=total+128*1024*1024,"audit-disk-budget")
    boundary("SOURCE")
    checked_repo(c)
    source_identity(c,m)
    boundary("NEW_SNAPSHOT")
    new_before=snapshot(c,m,m["assets"])
    boundary("OLD_SNAPSHOT")
    old_before=snapshot(c,OLD,old,True)
    paths={}
    for target,records,name in ((TAG,m["assets"],"new"),(OLD["tag"],old,"old")):
        boundary("DOWNLOAD_NEW" if target==TAG else "DOWNLOAD_OLD")
        root=work/name;root.mkdir(mode=0o700)
        for filename,row in records.items():
            path=root/filename
            c.download(target,filename,row,path)
            paths[(target,filename)]=path
    boundary("SIGNATURES")
    check(small(paths[(TAG,SUMS)],4096)==checksum_text(m["assets"]),"audit-checksum-file")
    for name in ASSETS:
        proof=verify(asset=paths[(TAG,name)],signature=paths[(TAG,name+".sig")],
            public_key=public_key,verifier=verifier,expected_basename=name,
            expected_asset_sha256=m["assets"][name]["sha256"],
            expected_key_fingerprint=m["publicKeyFingerprint"],
            expected_verifier_sha256=m["verifierSha256"])
        check(proof.get("schema")=="pixh-tauri-detached-signature-v1"
              and proof.get("detachedSignatureVerified") is True and proof.get("version")=="1.0.2"
              and proof.get("asset")==name and proof.get("assetSha256")==m["assets"][name]["sha256"]
              and proof.get("signatureSha256")==m["assets"][name+".sig"]["sha256"]
              and proof.get("publicKeyFingerprint")==m["publicKeyFingerprint"]
              and proof.get("verifierSha256")==m["verifierSha256"]
              and proof.get("osCodeSigningVerified") is False and proof.get("automaticUpdaterVerified") is False
              and proof.get("publicationAuthorized") is False,
              "audit-signature-proof")
    boundary("READBACK")
    checked_repo(c)
    check(snapshot(c,m,m["assets"])==new_before and snapshot(c,OLD,old,True)==old_before,
          "audit-remote-changed")
    for target,records in ((TAG,m["assets"]),(OLD["tag"],old)):
        for name,row in records.items():
            check(digest(paths[(target,name)])==(row["bytes"],row["sha256"]),"audit-local-bytes-changed")
    boundary("FINAL")
    return {"status":"verified-public-v102-exact-byte-and-detached-signature-readback",
            "repository":REPO,"version":"1.0.2","sourceCommit":m["sourceCommit"],
            "sourceTree":m["sourceTree"],"tagObjectSha":m["tagObjectSha"],"releaseId":m["releaseId"],
            "targetCommitish":m["targetCommitish"],"runId":m["runId"],"runAttempt":m["runAttempt"],"overlaySha256":m["overlaySha256"],
            "signedSetSha256":m["signedSetSha256"],
            "newAssetsDownloaded":9,"detachedSignaturesVerified":4,
            "publicKeyFingerprint":m["publicKeyFingerprint"],"oldTagAndFiveAssetsUnchanged":True,
            "oldReleaseId":OLD["releaseId"],"releaseImmutable":new_before["immutable"],
            "updaterPolicyDisabled":True,"osCodeSigningVerified":False,"automaticUpdaterVerified":False,
            "systemInstallPerformedHere":False,"publicationMutatedHere":False}


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--expected",type=Path,required=True)
    parser.add_argument("--expected-sha256",required=True)
    parser.add_argument("--public-key",type=Path,required=True)
    parser.add_argument("--verifier",type=Path,required=True)
    args=parser.parse_args()
    check(not any(k.upper().startswith("TAURI_SIGNING_") or k.upper() in
        ("PIXH_HANDOFF_AGE_IDENTITY","PIXH_PUBLISH_AGE_IDENTITY","GITHUB_TOKEN","GH_TOKEN",
         "ACTIONS_RUNTIME_TOKEN","ACTIONS_ID_TOKEN_REQUEST_TOKEN") for k in os.environ),
        "audit-no-secret-or-publisher-environment")
    m=expected_plan(small(args.expected,16384),args.expected_sha256)
    # This module intentionally requires the independently reviewed v1.0.2
    # verification helper after the version lane updates it. No monkeypatching
    # a version, accepting unsigned proof, or substituting a key.
    from verify_detached_signature import VERSION, verify_detached_signature
    check(VERSION=="1.0.2","audit-verifier-version")
    ordinary(args.public_key);ordinary(args.verifier)
    with tempfile.TemporaryDirectory(prefix="pixh-public-v102-audit-") as temp:
        result=audit(Anonymous(),m,Path(temp).resolve(strict=True),
                     args.public_key,args.verifier,verify_detached_signature)
        result["expectedPlanSha256"]=args.expected_sha256
        print(json.dumps(result,separators=(",",":")))


if __name__=="__main__":
    try:
        main()
    except Refused as error:
        # Only our own fixed literal error codes; never third-party strings.
        reason=error.args[0] if len(error.args)==1 and type(error.args[0]) is str and re.fullmatch(r"audit-[a-z-]{1,64}",error.args[0]) else "audit-refused"
        raise SystemExit("PIXH_PUBLIC_V102_REFUSAL="+AUDIT_STAGE+":"+reason) from None
    except Exception:
        # Never expose raw network URLs (CDN bearer query), response data,
        # private filesystem paths, signer output, or environment.
        raise SystemExit("PIXH_PUBLIC_V102_REFUSAL="+AUDIT_STAGE+":audit-refused") from None
