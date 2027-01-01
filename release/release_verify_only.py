"""Verify a reserved release tag and existing-release absence, without writes.

This does not authorize uploading artifacts, creating tags/releases or publishing.
All remote operations are read-only and limited to the canonical public repo.
"""
import argparse
import os
from pathlib import Path
import re
import subprocess
import sys
import urllib.error
import urllib.request

from repo_identity import REPOSITORY, same_repository

ROOT = Path(__file__).resolve().parents[1]
SHA = re.compile(r"[0-9a-f]{40}")
TAG = re.compile(r"v(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)")


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def git(*args, root=ROOT):
    env = dict(os.environ, GIT_TERMINAL_PROMPT="0")
    completed = subprocess.run(
        ["git", *args], cwd=root, env=env, capture_output=True,
        text=True, encoding="utf-8", timeout=30, check=False,
    )
    require(completed.returncode == 0, "release-tag-git-read-failed")
    return completed.stdout.rstrip("\n")


def parse_remote_tag(raw, tag, commit, local_object):
    ref = f"refs/tags/{tag}"
    allowed = {ref, ref + "^{}"}
    entries = {}
    for line in raw.splitlines():
        fields = line.split("\t")
        require(len(fields) == 2 and SHA.fullmatch(fields[0])
                and fields[1] in allowed and fields[1] not in entries,
                "release-tag-remote-ambiguous")
        entries[fields[1]] = fields[0]
    require(ref in entries and entries[ref] == local_object
            and entries.get(ref + "^{}", entries[ref]) == commit,
            "release-tag-remote-mismatch")
    # Annotated tags must have the peeled ref, lightweight tags must not.
    require((ref + "^{}" in entries) == (local_object != commit),
            "release-tag-remote-dereference")
    return entries[ref]


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def require_absent_release(tag, token, opener=None):
    require(bool(token) and "\r" not in token and "\n" not in token,
            "release-read-token-required")
    if opener is None:
        opener = urllib.request.build_opener(NoRedirect())
    req = urllib.request.Request(
        f"https://api.github.com/repos/{REPOSITORY}/releases/tags/{tag}",
        headers={"Accept": "application/vnd.github+json",
                 "Authorization": f"Bearer {token}",
                 "User-Agent": "Pixh-release-verification"},
        method="GET",
    )
    try:
        with opener.open(req, timeout=30):
            # Any successful response indicates possible pre-existing release.
            raise ValueError("release-already-exists")
    except urllib.error.HTTPError as exc:
        try:
            require(exc.code == 404, "release-read-failed")
        finally:
            exc.close()
    except (urllib.error.URLError, TimeoutError, OSError):
        raise ValueError("release-read-failed") from None


def verify(tag, commit, expected_object=None, *, root=ROOT, opener=None):
    require(TAG.fullmatch(tag) and SHA.fullmatch(commit)
            and (expected_object is None or SHA.fullmatch(expected_object)),
            "release-tag-input")
    require(os.environ.get("GITHUB_EVENT_NAME") == "workflow_dispatch"
            and os.environ.get("GITHUB_ACTIONS") == "true"
            and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted"
            and same_repository(os.environ.get("GITHUB_REPOSITORY"))
            and os.environ.get("GITHUB_SHA") == commit,
            "release-tag-hosted-source")
    require(git("rev-parse", "HEAD", root=root) == commit,
            "release-tag-checkout-mismatch")
    ref = f"refs/tags/{tag}"
    local_object = git("rev-parse", "--verify", ref, root=root)
    require(SHA.fullmatch(local_object)
            and git("rev-parse", "--verify", ref + "^{commit}", root=root) == commit
            and (expected_object is None or expected_object == local_object),
            "release-tag-local-mismatch")
    # No reliance on a mutable remote alias; validate exact tag and peeled ref.
    remote = git("ls-remote", "--exit-code", f"https://github.com/{REPOSITORY}.git",
                 ref, ref + "^{}", root=root)
    tag_object = parse_remote_tag(remote, tag, commit, local_object)
    require_absent_release(tag, os.environ.get("GH_TOKEN", ""), opener)
    return tag_object


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--verify-tag", required=True)
    parser.add_argument("--commit", required=True)
    parser.add_argument("--tag-object")
    args = parser.parse_args()
    try:
        print(verify(args.verify_tag, args.commit, args.tag_object))
    except (ValueError, OSError, subprocess.SubprocessError):
        # Avoid raw responses, URLs, environment, and token disclosure.
        print("Exact release reservation verification failed.", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
