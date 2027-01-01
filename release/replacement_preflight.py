"""Read-only preflight for the one explicitly authorized Pixh v1.0.1 replacement.

No backup bytes are read here. Both approved backup digests identify external
evidence, not proof of custody inside this disposable runner. No signing,
tag/release/asset mutation, publication or artifact transfer is authorized.
"""
import argparse
import json
import os
import subprocess
import sys
import urllib.error
import urllib.request

from release_verify_only import ROOT, SHA, NoRedirect, git, parse_remote_tag, require
from repo_identity import REPOSITORY, REPOSITORY_ID, same_repository

TAG = "v1.0.1"
OLD_TAG = "f87f41083518fee60e7f47874d902b170fd69d9b"
OLD_COMMIT = "3f89d5fad4ee2b003a7e363e16b02aaf2c4e933d"
OLD_RELEASE = 505612377
BACKUP_MANIFEST = "df264bfcc7752ef110930bc6a0ee6ef6d374b160b0f9a4b04c645ad448d34dbf"
BACKUP_ARCHIVE = "815b9ee182c5288aaf8cce3562d7691311a0033568f0e9e8b0fe8713ac9daa88"
ASSETS = {
    979150373: ("Pixh-1.0.1-linux-x64.deb", 4744318,
                "a69bfc42558b451b57f25ec8939821c910d6bf55b5f51b1e1ba53886f2f1e034"),
    979150352: ("Pixh-1.0.1-macos-arm64.dmg", 4510700,
                "e73cddb802374e49545e00b1641d85f42419aafac4a7292fd3fba11ee17b7611"),
    979150358: ("Pixh-1.0.1-macos-x64.dmg", 4714963,
                "f6f8f2c635d91710b2c2fcb0c5470fb6400805619ec5cd08656d16c0f5a3ca0b"),
    979150369: ("Pixh-1.0.1-windows-x64.exe", 2978339,
                "4130dfefea098457571b8c5925086a35418e6994667d4db34ecae4fb31836f0d"),
    979150359: ("SHA256SUMS.txt", 368,
                "7747abbc196e2f291a8b321eb55b9e80bb263866ffe4467086fc657abba45d39"),
}
LIMIT = 256 * 1024


def validate_assets(rows):
    require(type(rows) is list and len(rows) == len(ASSETS), "replacement-asset-count")
    seen = set()
    for row in rows:
        require(type(row) is dict and type(row.get("id")) is int
                and row["id"] in ASSETS and row["id"] not in seen,
                "replacement-asset-identity")
        name, size, digest = ASSETS[row["id"]]
        require(row.get("name") == name and type(row.get("size")) is int
                and row["size"] == size and row.get("digest") == "sha256:" + digest
                and row.get("state") == "uploaded", "replacement-asset-state")
        seen.add(row["id"])
    require(seen == set(ASSETS), "replacement-asset-coverage")


def validate_release(row):
    require(type(row) is dict and type(row.get("id")) is int
            and row["id"] == OLD_RELEASE and row.get("tag_name") == TAG
            and row.get("immutable") is False and row.get("draft") is False
            and row.get("prerelease") is False, "replacement-release-state")
    validate_assets(row.get("assets"))


def api_read(path, token, opener):
    require(bool(token) and "\r" not in token and "\n" not in token,
            "replacement-read-token-required")
    req = urllib.request.Request(
        f"https://api.github.com/repos/{REPOSITORY}{path}",
        headers={"Accept": "application/vnd.github+json",
                 "Authorization": f"Bearer {token}",
                 "User-Agent": "Pixh-replacement-verification"},
        method="GET",
    )
    try:
        with opener.open(req, timeout=30) as response:
            require(response.status == 200 and not response.headers.get("Link"),
                    "replacement-api-response")
            raw = response.read(LIMIT + 1)
            require(len(raw) <= LIMIT, "replacement-api-limit")
            return json.loads(raw)
    except urllib.error.HTTPError as exc:
        exc.close()
        raise ValueError("replacement-api-read-failed") from None
    except (urllib.error.URLError, TimeoutError, OSError, UnicodeError, ValueError):
        raise ValueError("replacement-api-read-failed") from None


def verify(new_source, old_tag, old_commit, old_release, backup_manifest, backup_archive,
           *, root=ROOT, opener=None):
    require(SHA.fullmatch(new_source) and new_source != OLD_COMMIT
            and old_tag == OLD_TAG and old_commit == OLD_COMMIT
            and old_release == str(OLD_RELEASE)
            and backup_manifest == BACKUP_MANIFEST and backup_archive == BACKUP_ARCHIVE,
            "replacement-reservation-input")
    require(os.environ.get("GITHUB_EVENT_NAME") == "workflow_dispatch"
            and os.environ.get("GITHUB_ACTIONS") == "true"
            and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted"
            and same_repository(os.environ.get("GITHUB_REPOSITORY"))
            and os.environ.get("GITHUB_SHA") == new_source,
            "replacement-hosted-source")
    require(git("rev-parse", "HEAD", root=root) == new_source,
            "replacement-checkout-mismatch")
    ref = "refs/tags/" + TAG
    require(git("rev-parse", "--verify", ref, root=root) == OLD_TAG
            and git("rev-parse", "--verify", ref + "^{commit}", root=root) == OLD_COMMIT
            and git("cat-file", "-t", OLD_TAG, root=root) == "tag",
            "replacement-local-tag-mismatch")
    raw = git("ls-remote", "--exit-code", f"https://github.com/{REPOSITORY}.git",
              ref, ref + "^{}", root=root)
    require(parse_remote_tag(raw, TAG, OLD_COMMIT, OLD_TAG) == OLD_TAG,
            "replacement-remote-tag-mismatch")
    if opener is None:
        opener = urllib.request.build_opener(NoRedirect())
    token = os.environ.get("GH_TOKEN", "")
    repo = api_read("", token, opener)
    require(type(repo) is dict and type(repo.get("id")) is int
            and repo["id"] == REPOSITORY_ID and same_repository(repo.get("full_name")),
            "replacement-repository-identity")
    validate_release(api_read(f"/releases/{OLD_RELEASE}", token, opener))
    validate_release(api_read(f"/releases/tags/{TAG}", token, opener))
    validate_assets(api_read(f"/releases/{OLD_RELEASE}/assets?per_page=100", token, opener))
    # A tag change during API reads must not pass. This is still a read-only
    # snapshot, not an authorization or atomic lock for future mutation.
    raw = git("ls-remote", "--exit-code", f"https://github.com/{REPOSITORY}.git",
              ref, ref + "^{}", root=root)
    require(parse_remote_tag(raw, TAG, OLD_COMMIT, OLD_TAG) == OLD_TAG,
            "replacement-remote-tag-changed")
    return {"status": "replacement-preflight-read-only", "sourceCommit": new_source,
            "oldTagObject": OLD_TAG, "oldCommit": OLD_COMMIT, "oldReleaseId": OLD_RELEASE,
            "oldAssetCount": len(ASSETS), "backupManifestSha256": BACKUP_MANIFEST,
            "backupArchiveSha256": BACKUP_ARCHIVE, "backupBytesVerifiedHere": False,
            "signaturesVerifiedHere": False, "publicationAuthorized": False}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-commit", required=True)
    parser.add_argument("--old-tag-object", required=True)
    parser.add_argument("--old-commit", required=True)
    parser.add_argument("--old-release-id", required=True)
    parser.add_argument("--backup-manifest-sha256", required=True)
    parser.add_argument("--backup-archive-sha256", required=True)
    args = parser.parse_args()
    try:
        print(json.dumps(verify(args.source_commit, args.old_tag_object, args.old_commit,
                                args.old_release_id, args.backup_manifest_sha256,
                                args.backup_archive_sha256), sort_keys=True))
    except (ValueError, OSError, subprocess.SubprocessError):
        print("Exact replacement reservation verification failed.", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
