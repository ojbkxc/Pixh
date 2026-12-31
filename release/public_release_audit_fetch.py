"""Anonymous read-only byte admission for the already-published Pixh v1.0.1.

Public metadata is pinned, not inferred from moving main or a new build.
Only the selected known public asset is streamed into fresh scratch. No
installer execution, upload, tag/release mutation, or signing/authority claim.
A separate trusted hosted-runner audit guard must precede this helper.
"""
from dataclasses import dataclass
import hashlib
import json
from pathlib import Path
import re
import shutil
import stat
import urllib.parse
import urllib.request

from private_candidate import file_digest, require

MANIFEST = Path(__file__).resolve().with_name("public_release_v1_0_1_audit.json")
API = "https://api.github.com/repos/ojbkxc/Pixh"
DOWNLOAD = "https://github.com/ojbkxc/Pixh/releases/download/v1.0.1/"
HOSTS = {"api.github.com", "github.com", "release-assets.githubusercontent.com",
         "objects.githubusercontent.com"}
TARGET_EXTENSIONS = {"linux-x64":"deb","windows-x64":"exe","macos-x64":"dmg","macos-arm64":"dmg"}
SHA256 = re.compile(r"[0-9a-f]{64}")
SHA1 = re.compile(r"[0-9a-f]{40}")
POSITIVE = re.compile(r"[1-9][0-9]*")
JSON_LIMIT = 512*1024
CHECKSUM_LIMIT = 4096
ASSET_LIMIT = 32*1024*1024

def _safe_url(url):
    parsed=urllib.parse.urlsplit(url)
    require(parsed.scheme=="https" and parsed.hostname in HOSTS and
            parsed.port in (None,443) and parsed.username is None and
            parsed.password is None and not parsed.fragment,
            "public-audit-unsafe-url")

class _PublicRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        _safe_url(newurl)
        require(req.get_method()=="GET", "public-audit-redirect-method")
        return super().redirect_request(req, fp, code, msg, headers, newurl)

def _anonymous_opener():
    opener=urllib.request.build_opener(_PublicRedirect())
    def fetch(url, kind):
        _safe_url(url)
        # No Authorization header, cookies, or caller token. Public assets only.
        accept="application/vnd.github+json" if kind=="json" else "application/octet-stream"
        req=urllib.request.Request(url,headers={"User-Agent":"Pixh-public-release-audit",
            "Accept":accept,"X-GitHub-Api-Version":"2022-11-28"},method="GET")
        return opener.open(req,timeout=60)
    return fetch

def _unique_object(pairs):
    result={}
    for key,value in pairs:
        require(key not in result,"public-audit-duplicate-json-key")
        result[key]=value
    return result

def _json(raw):
    return json.loads(raw.decode("utf-8"),object_pairs_hook=_unique_object)

def _read_bounded(fetch,url,kind,limit):
    _safe_url(url)
    with fetch(url,kind) as response:
        require(response.status==200,"public-audit-http-status")
        _safe_url(response.geturl())
        output=response.read(limit+1)
        require(len(output)<=limit,"public-audit-response-limit")
    return output

def _get_json(fetch,path):
    require((path=="" or path.startswith("/")) and ".." not in path and "?" not in path,
            "public-audit-api-path")
    result=_json(_read_bounded(fetch,API+path,"json",JSON_LIMIT))
    require(type(result) is dict,"public-audit-json-object")
    return result

def _strict_id(value):
    return type(value) is int and value>0

def _manifest_shape(m):
    require(type(m) is dict and m.get("schemaVersion")==1 and
            m.get("scope")=="pinned-public-release-post-publication-audit-input-not-authorization" and
            m.get("repository")=="ojbkxc/Pixh" and m.get("repositoryId")==1519224815 and
            m.get("releaseId")==505612377 and m.get("tag")=="v1.0.1" and
            m.get("version")=="1.0.1" and m.get("publishedAt")=="2026-12-31T16:50:08Z" and
            m.get("originalEvidenceScope")=="unsigned-candidate-extraction-and-normal-launch-not-system-install",
            "public-audit-manifest-identity")
    for key in ("tagObjectSha","sourceCommit","sourceTree"):
        require(isinstance(m.get(key),str) and SHA1.fullmatch(m[key]),"public-audit-manifest-sha")
    for key in ("originalRunId","originalRunAttempt"):
        require(isinstance(m.get(key),str) and POSITIVE.fullmatch(m[key]),"public-audit-manifest-run")
    notices=m["notices"]
    require(SHA256.fullmatch(notices["inventorySha256"]) and
            notices["projectLicenseVerified"] is True and notices["licenseComplianceVerified"] is False,
            "public-audit-manifest-notices")
    checksum=m["checksum"]
    require(checksum["name"]=="SHA256SUMS.txt" and _strict_id(checksum["id"]) and
            type(checksum["bytes"]) is int and 0<checksum["bytes"]<=CHECKSUM_LIMIT and
            SHA256.fullmatch(checksum["sha256"]), "public-audit-manifest-checksum")
    assets=m["assets"]
    require(type(assets) is dict and set(assets)==set(TARGET_EXTENSIONS),"public-audit-manifest-targets")
    for target,ext in TARGET_EXTENSIONS.items():
        item=assets[target]
        require(item["name"]==f"Pixh-1.0.1-{target}.{ext}" and _strict_id(item["id"]) and
                type(item["bytes"]) is int and 0<item["bytes"]<=ASSET_LIMIT and
                SHA256.fullmatch(item["sha256"]) and SHA256.fullmatch(item["nativeSha256"]) and
                SHA256.fullmatch(item["originalCandidateReceiptSha256"]) and
                POSITIVE.fullmatch(item["originalJobId"]),"public-audit-manifest-asset")
    require(len({i["id"] for i in assets.values()}|{checksum["id"]})==5 and
            len({i["originalJobId"] for i in assets.values()})==4 and
            len({i["sha256"] for i in assets.values()})==4,
            "public-audit-manifest-duplicates")
    return m

def _validate_asset_metadata(actual,expected):
    require(type(actual) is dict and type(actual.get("id")) is int and
            actual["id"]==expected["id"] and actual.get("name")==expected["name"] and
            type(actual.get("size")) is int and actual["size"]==expected["bytes"] and
            actual.get("digest")=="sha256:"+expected["sha256"] and
            actual.get("state")=="uploaded" and
            actual.get("browser_download_url")==DOWNLOAD+expected["name"],
            "public-audit-release-asset-mismatch")

def _validate_live_state(m,fetch):
    repo=_get_json(fetch,"")
    # Only identity fields below are used; no API response URL is followed.
    require(repo.get("id")==m["repositoryId"] and repo.get("full_name")==m["repository"] and
            repo.get("private") is False,"public-audit-repository-mismatch")
    ref=_get_json(fetch,"/git/ref/tags/v1.0.1")
    require(ref.get("ref")=="refs/tags/v1.0.1" and ref.get("object",{}).get("type")=="tag" and
            ref["object"].get("sha")==m["tagObjectSha"],"public-audit-tag-ref-mismatch")
    tag=_get_json(fetch,"/git/tags/"+m["tagObjectSha"])
    require(tag.get("sha")==m["tagObjectSha"] and tag.get("tag")==m["tag"] and
            tag.get("object",{}).get("type")=="commit" and
            tag["object"].get("sha")==m["sourceCommit"],"public-audit-tag-target-mismatch")
    commit=_get_json(fetch,"/git/commits/"+m["sourceCommit"])
    require(commit.get("sha")==m["sourceCommit"] and
            commit.get("tree",{}).get("sha")==m["sourceTree"],"public-audit-source-tree-mismatch")
    release=_get_json(fetch,"/releases/tags/v1.0.1")
    require(release.get("id")==m["releaseId"] and release.get("tag_name")==m["tag"] and
            release.get("target_commitish")==m["sourceCommit"] and
            release.get("published_at")==m["publishedAt"] and release.get("draft") is False and
            release.get("prerelease") is False,"public-audit-release-mismatch")
    expected={a["name"]:a for a in [m["checksum"],*m["assets"].values()]}
    rows=release.get("assets")
    require(type(rows) is list and len(rows)==len(expected),"public-audit-release-asset-count")
    seen=set()
    for row in rows:
        name=row.get("name")
        require(name in expected and name not in seen,"public-audit-release-asset-name")
        seen.add(name)
        _validate_asset_metadata(row,expected[name])
    require(seen==set(expected),"public-audit-release-asset-set")

def _validate_checksum(m,fetch):
    expected=m["checksum"]
    raw=_read_bounded(fetch,DOWNLOAD+expected["name"],"asset",CHECKSUM_LIMIT)
    require(len(raw)==expected["bytes"] and hashlib.sha256(raw).hexdigest()==expected["sha256"],
            "public-audit-checksum-bytes")
    rows={}
    for line in raw.decode("ascii").splitlines():
        parts=line.split("  ")
        require(len(parts)==2 and parts[1] not in rows,"public-audit-checksum-rows")
        rows[parts[1]]=parts[0]
    require(rows=={a["name"]:a["sha256"] for a in m["assets"].values()},
            "public-audit-checksum-set")

@dataclass(frozen=True)
class VerifiedPublicAsset:
    """Local byte-admission evidence; not execution or release authorization."""
    path: Path
    manifest: dict
    target: str
    asset: dict

def _fetch_verified(m,target,work,fetch):
    """Internal routine; manifest is trusted reviewed source, never a UI input."""
    m=_manifest_shape(m)
    require(target in m["assets"],"public-audit-target")
    work=Path(work)
    require(work.is_absolute() and work.resolve(strict=True)==work,"public-audit-work-alias")
    meta=work.lstat()
    require(stat.S_ISDIR(meta.st_mode) and not work.is_symlink() and
            not getattr(meta,"st_file_attributes",0)&0x400 and not any(work.iterdir()),
            "public-audit-work-not-fresh")
    asset=m["assets"][target]
    require(shutil.disk_usage(work).free>=max(128*1024*1024,asset["bytes"]*3),
            "public-audit-insufficient-scratch")
    _validate_live_state(m,fetch)
    _validate_checksum(m,fetch)
    dest=work/asset["name"]
    require(not dest.exists() and not dest.is_symlink(),"public-audit-destination-exists")
    count=0
    digest=hashlib.sha256()
    url=DOWNLOAD+asset["name"]
    _safe_url(url)
    with fetch(url,"asset") as response:
        require(response.status==200,"public-audit-http-status")
        _safe_url(response.geturl())
        with dest.open("xb") as output:
            while True:
                block=response.read(min(128*1024,asset["bytes"]-count+1))
                if not block:
                    break
                count+=len(block)
                require(count<=asset["bytes"],"public-audit-asset-oversize")
                digest.update(block)
                output.write(block)
    # On failure no verified result is returned. Leave a partial file only in
    # disposable private scratch, never use it or overwrite a previous file.
    require(count==asset["bytes"] and digest.hexdigest()==asset["sha256"] and
            file_digest(dest)==(asset["bytes"],asset["sha256"]),"public-audit-asset-bytes")
    _validate_live_state(m,fetch)
    require(file_digest(dest)==(asset["bytes"],asset["sha256"]),"public-audit-asset-changed")
    return VerifiedPublicAsset(dest,m,target,asset)

def fetch_public_v101(target,work):
    """Use only the checked-in pinned manifest and anonymous official HTTPS GETs."""
    manifest=_json(MANIFEST.read_bytes())
    return _fetch_verified(manifest,target,work,_anonymous_opener())

def _recheck_verified(m,verified,fetch):
    m=_manifest_shape(m)
    require(type(verified) is VerifiedPublicAsset and verified.manifest==m and
            verified.target in m["assets"] and verified.asset==m["assets"][verified.target],
            "public-audit-recheck-binding")
    asset=m["assets"][verified.target]
    path=verified.path
    require(path.is_absolute() and path.resolve(strict=True)==path and
            path.name==asset["name"],"public-audit-recheck-path")
    require(file_digest(path)==(asset["bytes"],asset["sha256"]),"public-audit-recheck-bytes")
    _validate_live_state(m,fetch)
    require(file_digest(path)==(asset["bytes"],asset["sha256"]),"public-audit-recheck-changed")

def recheck_public_v101(verified):
    """After actual uninstall, recheck live pinned metadata and same local bytes.

    No binary re-download, no mutation, no authentication or authority claim.
    """
    manifest=_json(MANIFEST.read_bytes())
    _recheck_verified(manifest,verified,_anonymous_opener())
