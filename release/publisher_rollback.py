"""Fresh hosted rollback bytes for v1.0.1; GET only, no public mutations.

This is a new independently verified rollback directory, NOT the original
private Library ZIP. Original backup digests are external pinned evidence.
Only the exact old five asset IDs and exact old annotated tag are read.
"""
from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import urllib.error
import urllib.parse
import urllib.request

from replacement_preflight import (ASSETS, BACKUP_ARCHIVE, BACKUP_MANIFEST,
                                   OLD_COMMIT, OLD_RELEASE, OLD_TAG, TAG,
                                   REPOSITORY, REPOSITORY_ID, ROOT, NoRedirect,
                                   api_read, validate_release,
                                   verify)
from signing_handoff import canonical, owned_directory
from sign_verified_candidate import digest, read_small

SHA = re.compile(r"[0-9a-f]{64}\Z")
OLD_TREE = "c6ca21a4cd49339c05f0c94565619aff1876ea83"
OLD_RELEASE_METADATA_SHA256 = "18ef679822b32f06e3809da0b94f93240e255fcec280f0b84db730581a070b65"
# The owner restored the exact old public release after a failed draft transition.
# GitHub UI round-tripped its body from LF to exactly 37 CRLF pairs; accept only
# this independently pinned representation of the same original metadata.
RESTORED_CRLF_METADATA_SHA256 = "9c3cdf58cbf02e70c1ed7f91bafe2ffb61c21b842a51fb61f6aff968996d7665"
RESTORED_CRLF_BODY_SHA256 = "256c184b6d49bc9d7c0f1814032028bf9dacdd25093e1e0ca89bb50f5fb05b72"
ORIGINAL_LF_BODY_SHA256 = "99846bf894a180bec163c5a4feaead0638e4bb3f175ffea38f29ac70d2e49905"
RESTORED_CRLF_BODY_BYTES = 1957
ORIGINAL_LF_BODY_BYTES = 1920
RESTORED_CRLF_PAIRS = 37
MAX_META = 256 * 1024
CDN = {"release-assets.githubusercontent.com", "objects.githubusercontent.com"}
META_FIELDS = ("name","body","target_commitish","draft","prerelease","immutable","tag_name","id")


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def no_key_env():
    require(not any(k.upper().startswith("TAURI_SIGNING_") or
                    k.upper() in ("PIXH_HANDOFF_AGE_IDENTITY","PIXH_PUBLISH_AGE_IDENTITY")
                    for k in os.environ), "rollback-no-secret-environment")


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def release_metadata_digest(release):
    validate_release(release)
    require(all(k in release for k in META_FIELDS)
            and (release["name"] is None or type(release["name"]) is str)
            and (release["body"] is None or type(release["body"]) is str)
            and type(release["target_commitish"]) is str,
            "rollback-release-restoration-fields")
    fields={k:release[k] for k in META_FIELDS}
    raw_digest=sha(canonical(fields))
    if raw_digest!=RESTORED_CRLF_METADATA_SHA256:
        return raw_digest
    # This is not a generalized line-ending equivalence rule: both whole
    # metadata digests and both exact body bytes/digests must match the pins.
    body=fields["body"]
    require(type(body) is str,"rollback-restored-body-type")
    raw_body=body.encode("utf-8")
    normalized=body.replace("\r\n","\n")
    normalized_body=normalized.encode("utf-8")
    require(len(raw_body)==RESTORED_CRLF_BODY_BYTES
            and raw_body.count(b"\r\n")==RESTORED_CRLF_PAIRS
            and b"\r" not in normalized_body
            and sha(raw_body)==RESTORED_CRLF_BODY_SHA256
            and len(normalized_body)==ORIGINAL_LF_BODY_BYTES
            and sha(normalized_body)==ORIGINAL_LF_BODY_SHA256
            and sha(canonical({**fields,"body":normalized}))==OLD_RELEASE_METADATA_SHA256,
            "rollback-restored-metadata-not-exact-original")
    return OLD_RELEASE_METADATA_SHA256


ASSET_RESTORATION_FIELDS=("id","name","size","digest","state","label","content_type")


def restoration_record(release):
    """Keep actual restoration fields; omit dynamic counts/timestamps from cross-job plan binding."""
    release_metadata_digest(release)
    assets=[]
    for row in sorted(release["assets"],key=lambda item:item["id"]):
        require(all(k in row for k in ASSET_RESTORATION_FIELDS)
                and (row["label"] is None or type(row["label"]) is str)
                and type(row["content_type"]) is str and bool(row["content_type"]),
                "rollback-asset-restoration-fields")
        assets.append({k:row[k] for k in ASSET_RESTORATION_FIELDS})
    return {**{k:release[k] for k in META_FIELDS},"assets":assets}


def approved_redirect(location):
    require(type(location) is str and 0 < len(location) <= 8192
            and not any(ord(c) < 32 for c in location), "rollback-redirect-shape")
    try:
        url = urllib.parse.urlsplit(location)
        require(url.scheme == "https" and url.hostname in CDN and url.port in (None,443)
                and url.username is None and url.password is None and not url.fragment
                and url.path.startswith("/") and len(url.path)>1,
                "rollback-redirect-host")
    except ValueError:
        raise ValueError("rollback-redirect-refused") from None
    return location


def _stream_response(response, destination, size, expected_digest):
    require(response.status == 200, "rollback-asset-response")
    content_length=response.headers.get("Content-Length")
    require(content_length is None or content_length == str(size), "rollback-asset-length")
    h=hashlib.sha256()
    count=0
    with destination.open("xb") as output:
        while True:
            block=response.read(min(1024*1024,size+1-count))
            if not block:
                break
            count+=len(block)
            require(count<=size, "rollback-asset-size")
            h.update(block)
            output.write(block)
    require(count==size and h.hexdigest()==expected_digest
            and digest(destination,size)==(size,expected_digest), "rollback-asset-bytes")


def download_old_asset(asset_id, destination, token, opener):
    """Official exact ID GET. One CDN redirect only; Authorization stays at GitHub API."""
    require(type(asset_id) is int and asset_id in ASSETS and type(token) is str
            and token and "\n" not in token and "\r" not in token, "rollback-asset-id")
    name,size,expected_digest=ASSETS[asset_id]
    require(destination.name==name and not os.path.lexists(destination), "rollback-asset-destination")
    first=urllib.request.Request(f"https://api.github.com/repos/{REPOSITORY}/releases/assets/{asset_id}",
        headers={"Accept":"application/octet-stream","Authorization":"Bearer "+token,
                 "User-Agent":"Pixh-rollback-verification"},method="GET")
    try:
        try:
            response=opener.open(first,timeout=60)
        except urllib.error.HTTPError as e:
            try:
                require(e.code in (302,303,307), "rollback-asset-redirect-status")
                redirect=approved_redirect(e.headers.get("Location"))
            finally:
                e.close()
            # Do not propagate any token, cookies or inherited redirect policy.
            request=urllib.request.Request(redirect,headers={"Accept":"application/octet-stream",
                        "User-Agent":"Pixh-rollback-verification"},method="GET")
            response=opener.open(request,timeout=60)
        with response:
            _stream_response(response,destination,size,expected_digest)
    except urllib.error.HTTPError as e:
        e.close()
        raise ValueError("rollback-asset-read-failed") from None
    except (OSError,ValueError,urllib.error.URLError,TimeoutError):
        raise ValueError("rollback-asset-read-failed") from None


def verify_checksums(raw):
    rows={}
    for line in raw.decode("ascii").splitlines():
        m=re.fullmatch(r"([0-9a-f]{64})  ([A-Za-z0-9._-]+)",line)
        require(m is not None and m[2] not in rows, "rollback-checksum-shape")
        rows[m[2]]=m[1]
    require(rows=={name:hash_ for name,_,hash_ in ASSETS.values() if name!="SHA256SUMS.txt"},
            "rollback-checksum-coverage")


def verify_raw_tag(payload):
    require(type(payload) is bytes and 0 < len(payload) <= MAX_META
            and hashlib.sha1(b"tag "+str(len(payload)).encode("ascii")+b"\0"+payload).hexdigest()==OLD_TAG
            and payload.startswith(("object "+OLD_COMMIT+"\ntype commit\ntag "+TAG+"\n").encode("ascii")),
            "rollback-raw-annotated-tag")


def old_preflight(source,root,opener):
    return verify(source,OLD_TAG,OLD_COMMIT,str(OLD_RELEASE),BACKUP_MANIFEST,BACKUP_ARCHIVE,
                  root=root,opener=opener)


def capture_fresh_rollback(*, destination: Path, source_commit, trusted_release_metadata_sha256,
                           root=ROOT, opener=None):
    """Hosted read-only proof plus locally owned rollback data; not original ZIP."""
    no_key_env()
    require(trusted_release_metadata_sha256 == OLD_RELEASE_METADATA_SHA256,
            "rollback-original-metadata-pin-required")
    owned_directory(destination.parent)
    require(not os.path.lexists(destination),"rollback-existing-destination")
    if opener is None:
        opener=urllib.request.build_opener(urllib.request.ProxyHandler({}),NoRedirect())
    token=os.environ.get("GH_TOKEN","")
    preflight=old_preflight(source_commit,root,opener)
    release=api_read(f"/releases/{OLD_RELEASE}",token,opener)
    require(release_metadata_digest(release)==trusted_release_metadata_sha256,
            "rollback-old-metadata-changed")
    release=restoration_record(release)
    # Existing preflight binds local and authoritative remote annotated refs.
    git_env={"PATH":os.environ.get("PATH",""),"GIT_CONFIG_NOSYSTEM":"1","GIT_CONFIG_GLOBAL":"/dev/null","LC_ALL":"C"}
    tree=subprocess.run(["git","-c","core.fsmonitor=false","rev-parse",OLD_COMMIT+"^{tree}"],cwd=root,env=git_env,
                        stdin=subprocess.DEVNULL,stdout=subprocess.PIPE,stderr=subprocess.DEVNULL,check=False,timeout=30)
    require(tree.returncode==0 and tree.stdout.decode("ascii").strip()==OLD_TREE,"rollback-old-source-tree")
    result=subprocess.run(["git","-c","core.fsmonitor=false","cat-file","tag",OLD_TAG],cwd=root,env=git_env,stdin=subprocess.DEVNULL,
                          stdout=subprocess.PIPE,stderr=subprocess.DEVNULL,check=False,timeout=30)
    require(result.returncode==0,"rollback-tag-read")
    payload=result.stdout
    verify_raw_tag(payload)
    destination.mkdir(mode=0o700)
    asset_dir=destination/"assets"
    asset_dir.mkdir(mode=0o700)
    for asset_id,(name,_,_) in sorted(ASSETS.items()):
        download_old_asset(asset_id,asset_dir/name,token,opener)
    verify_checksums(read_small(asset_dir/"SHA256SUMS.txt",4096))
    # Recheck all old external state after real downloads, before issuing proof.
    require(old_preflight(source_commit,root,opener)==preflight
            and restoration_record(api_read(f"/releases/{OLD_RELEASE}",token,opener))==release,"rollback-old-state-changed")
    with (destination/"release-restoration.json").open("xb") as f:
        f.write(canonical(release))
    with (destination/"tag-object.raw").open("xb") as f:
        f.write(payload)
    receipt={"schema":"pixh-v101-hosted-fresh-rollback-v1","sourceCommit":source_commit,
             "oldTagObject":OLD_TAG,"oldCommit":OLD_COMMIT,"oldTree":OLD_TREE,"oldReleaseId":OLD_RELEASE,
             "oldAssets":[{"id":aid,"name":name,"bytes":size,"sha256":hash_}
                          for aid,(name,size,hash_) in sorted(ASSETS.items())],
             "releaseRestorationSha256":sha(canonical(release)),
             "releaseMetadataSha256":trusted_release_metadata_sha256,
             "rawTagSha256":sha(payload),"originalExternalBackupManifestSha256":BACKUP_MANIFEST,
             "originalExternalBackupArchiveSha256":BACKUP_ARCHIVE,
             "originalExternalBackupBytesVerifiedHere":False,"freshRollbackBytesVerifiedHere":True,
             "publicationAuthorized":False}
    with (destination/"rollback-receipt.json").open("xb") as f:
        f.write(canonical(receipt))
    verify_fresh_rollback(destination,source_commit,sha(canonical(receipt)),trusted_release_metadata_sha256)
    return {"receipt":receipt,"receiptSha256":sha(canonical(receipt))}


def verify_fresh_rollback(root, source_commit, trusted_receipt_sha256, trusted_release_metadata_sha256):
    """Rehash current local rollback bytes before any later mutation."""
    require(trusted_release_metadata_sha256 == OLD_RELEASE_METADATA_SHA256, "rollback-original-metadata-pin-required")
    owned_directory(root)
    require({p.name for p in root.iterdir()}=={"assets","release-restoration.json","tag-object.raw","rollback-receipt.json"},
            "rollback-local-inventory")
    assets=root/"assets"
    owned_directory(assets)
    require({p.name for p in assets.iterdir()}=={name for name,_,_ in ASSETS.values()},
            "rollback-local-assets")
    for name,size,expected in ASSETS.values():
        require(digest(assets/name,size)==(size,expected),"rollback-local-asset-bytes")
    verify_checksums(read_small(assets/"SHA256SUMS.txt",4096))
    restoration=read_small(root/"release-restoration.json",MAX_META)
    from encrypted_handoff import strict_json
    release=strict_json(restoration)
    require(release_metadata_digest(release)==trusted_release_metadata_sha256
            and restoration==canonical(restoration_record(release)),"rollback-local-metadata")
    raw_tag=read_small(root/"tag-object.raw",MAX_META)
    verify_raw_tag(raw_tag)
    raw=read_small(root/"rollback-receipt.json",MAX_META)
    require(sha(raw)==trusted_receipt_sha256,"rollback-receipt-digest")
    expected={"schema":"pixh-v101-hosted-fresh-rollback-v1","sourceCommit":source_commit,
             "oldTagObject":OLD_TAG,"oldCommit":OLD_COMMIT,"oldTree":OLD_TREE,"oldReleaseId":OLD_RELEASE,
             "oldAssets":[{"id":aid,"name":name,"bytes":size,"sha256":hash_}
                          for aid,(name,size,hash_) in sorted(ASSETS.items())],
             "releaseRestorationSha256":sha(restoration),
             "releaseMetadataSha256":trusted_release_metadata_sha256,
             "rawTagSha256":sha(raw_tag),"originalExternalBackupManifestSha256":BACKUP_MANIFEST,
             "originalExternalBackupArchiveSha256":BACKUP_ARCHIVE,
             "originalExternalBackupBytesVerifiedHere":False,"freshRollbackBytesVerifiedHere":True,
             "publicationAuthorized":False}
    require(raw==canonical(expected),"rollback-receipt-identity")
    return expected
