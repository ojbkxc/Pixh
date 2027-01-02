"""Read-only exact same-run Actions ciphertext intake for Pixh signer.

No publication, decrypt, sign, dependency download, or key custody. Only a
dedicated actions:read token authenticates fixed GitHub API GETs. Public
artifact ciphertext is not private access; no plaintext artifact is accepted.
"""
import argparse
from product_build_policy import workspace_overlays
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import struct
import subprocess
import tempfile
import urllib.error
import urllib.parse
import urllib.request
import zipfile

from repo_identity import REPOSITORY_ID, same_repository
from target_policy import RUNNERS, ARTIFACT_EXTENSIONS
from release_mode import version_for_intent, workflow_for_intent, NEW_INTENT, installer_name

REPO = "ojbkxc/Pixh"
API = "https://api.github.com/repos/" + REPO
WORKFLOW = "Pixh release candidate verification"
WORKFLOW_PATH = ".github/workflows/release.yml"
INTENT = "encrypt-replacement-v1.0.1"
TOKEN_ENV = "PIXH_ACTIONS_READ_TOKEN"
FORBIDDEN = ("TAURI_SIGNING_PRIVATE_KEY", "TAURI_SIGNING_PRIVATE_KEY_PASSWORD",
             "PIXH_HANDOFF_AGE_IDENTITY")
TARGETS = tuple(RUNNERS)
ENCRYPT_STEP = "Encrypt verified installer handoff"
UPLOAD_STEP = "Upload encrypted target only"
RECORD_STEP = "Record ciphertext artifact identity"
ENVELOPE_MARKER = "PIXH_ENCRYPTED_TARGET_V1 "
ARTIFACT_MARKER = "PIXH_ENCRYPTED_ARTIFACT_V1 "
AGE_VERSION = "v1.4.0"
MAX_CIPHER = 130 * 1024 * 1024
MAX_ARCHIVE = MAX_CIPHER + 1024 * 1024
# Explicit new reset signed-set transport bound; legacy defaults unchanged.
MAX_RESET_SIGNED_CIPHER = 514 * 1024 * 1024
MAX_RESET_SIGNED_ARCHIVE = MAX_RESET_SIGNED_CIPHER + 1024 * 1024
MAX_CONTROL = 4 * 1024 * 1024
SHA = re.compile(r"[0-9a-f]{64}\Z")
OID = re.compile(r"[0-9a-f]{40}\Z")
ID = re.compile(r"[1-9][0-9]{0,18}\Z")
LOG_TIME = re.compile(r"^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d{1,9})?Z ")


class IntakeError(ValueError):
    pass


def require(ok, reason):
    if not ok:
        raise IntakeError(reason)


def positive(value):
    return type(value) is int and 0 < value < 10**19


def sha(value):
    return isinstance(value, str) and SHA.fullmatch(value) is not None


def strict_json(data):
    def unique(pairs):
        out = {}
        for key, value in pairs:
            require(key not in out, "duplicate-json-key")
            out[key] = value
        return out
    return json.loads(data, object_pairs_hook=unique,
                      parse_constant=lambda _: (_ for _ in ()).throw(IntakeError("json-constant")))


def canonical(value):
    # Same reviewed signing_handoff.canonical contract.
    return (json.dumps(value, sort_keys=True, ensure_ascii=True, separators=(",", ":")) + "\n").encode("ascii")


def file_digest(path):
    require(path.is_file() and not path.is_symlink() and path.stat().st_nlink == 1,
            "nonregular-file")
    with path.open("rb") as f:
        return path.stat().st_size, hashlib.file_digest(f, "sha256").hexdigest()


def no_keys(env):
    require(not any(k in env for k in FORBIDDEN), "keys-in-intake-context")


def hosted_context(env, expected_source, expected_tree, workspace, event, git, intent=INTENT):
    version=version_for_intent(intent)
    workflow,path=workflow_for_intent(intent)
    no_keys(env)
    require(OID.fullmatch(expected_source) and OID.fullmatch(expected_tree),
            "source-shape")
    require(env.get("GITHUB_ACTIONS") == "true" and env.get("CI") == "true"
            and env.get("RUNNER_ENVIRONMENT") == "github-hosted"
            and env.get("RUNNER_OS") == "Linux" and env.get("RUNNER_ARCH") == "X64"
            and same_repository(env.get("GITHUB_REPOSITORY"))
            and env.get("GITHUB_REPOSITORY_ID") == str(REPOSITORY_ID)
            and env.get("GITHUB_EVENT_NAME") == "workflow_dispatch"
            and env.get("GITHUB_REF") == "refs/heads/main"
            and env.get("GITHUB_JOB") == "sign"
            and env.get("GITHUB_WORKFLOW") == workflow
            and env.get("GITHUB_WORKFLOW_REF") == REPO + "/" + path + "@refs/heads/main"
            and env.get("GITHUB_SHA") == expected_source
            and env.get("GITHUB_WORKFLOW_SHA") == expected_source,
            "hosted-intake-scope")
    rid, attempt = env.get("GITHUB_RUN_ID", ""), env.get("GITHUB_RUN_ATTEMPT", "")
    require(ID.fullmatch(rid) and ID.fullmatch(attempt) and (intent != NEW_INTENT or attempt=="1"), "run-attempt-shape")
    inputs = event.get("inputs", {}) if type(event) is dict else {}
    require(type(inputs) is dict and inputs.get("intent") == intent
            and inputs.get("source_commit") == expected_source
            and inputs.get("tag") == "v"+version and inputs.get("targets") == "all",
            "dispatch-intent")
    require(git("rev-parse", "HEAD", "HEAD^{tree}").split() ==
            [expected_source, expected_tree]
            and not git("status", "--porcelain", "--untracked-files=no"),
            "checkout-source-tree")
    if version == "1.0.3":
        _, overlay_sha = workspace_overlays(workspace, lambda path: git("show", f"HEAD:{path}").encode("ascii"))
    else:
        overlay = workspace / "apps/desktop/src-tauri/tauri.model-runtime-overlay.json"
        require(overlay.resolve(strict=True) == overlay, "overlay-path")
        _, overlay_sha = file_digest(overlay)
    return {"sourceCommit": expected_source, "sourceTree": expected_tree,
            "runId": rid, "runAttempt": attempt, "overlaySha256": overlay_sha}


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def approved_blob_redirect(url):
    # Only redirects received from our authenticated fixed API endpoint.
    # Never send bearer token to a blob/CDN URL or follow its redirects.
    u = urllib.parse.urlsplit(url)
    host = u.hostname or ""
    return (u.scheme == "https" and u.port in (None, 443)
            and not u.username and not u.password and not u.fragment
            and re.fullmatch(r"(?:[a-z0-9]{1,63}\.)+(?:blob\.core\.windows\.net|actions\.githubusercontent\.com)", host)
            and not any(ord(c) < 33 or ord(c) == 127 for c in url))


class ActionsRead:
    def __init__(self, token):
        require(isinstance(token, str) and 1 <= len(token) <= 4096
                and all(33 <= ord(c) <= 126 for c in token), "token-shape")
        self._token = token
        # No ambient proxy, cookie manager or redirect bearer forwarding.
        self._opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())

    @contextmanager
    def response(self, path, *, blob=False):
        # All caller paths are constructed from fixed suffixes and numeric IDs.
        require(path.startswith("/actions/") and not any(c in path for c in ("#", "\\", "..")),
                "api-path")
        req = urllib.request.Request(API + path, method="GET", headers={
            "Authorization": "Bearer " + self._token,
            "Accept": "application/vnd.github+json",
            "X-GitHub-Api-Version": "2026-03-10",
            "User-Agent": "Pixh-ciphertext-intake"})
        try:
            response = self._opener.open(req, timeout=45)
        except urllib.error.HTTPError as e:
            if not blob or e.code not in (302, 303, 307, 308):
                e.close()
                raise IntakeError("actions-http-refused") from None
            url = e.headers.get("Location", "")
            e.close()
            require(approved_blob_redirect(url), "blob-redirect-refused")
            # Single authenticated-origin redirect to an unsigned request.
            try:
                response = self._opener.open(urllib.request.Request(url, method="GET",
                    headers={"User-Agent": "Pixh-ciphertext-intake"}), timeout=60)
            except urllib.error.URLError:
                raise IntakeError("blob-download-refused") from None
        except urllib.error.URLError:
            raise IntakeError("actions-network-refused") from None
        with response:
            require(response.status == 200, "actions-http-status")
            yield response

    def read(self, path, *, blob=False):
        with self.response(path, blob=blob) as r:
            data = r.read(MAX_CONTROL + 1)
        require(len(data) <= MAX_CONTROL, "control-size")
        return data

    def json(self, path):
        return strict_json(self.read(path))

    def archive(self, artifact_id, dest, size, digest, *, max_archive=MAX_ARCHIVE):
        require(type(max_archive) is int and max_archive in (MAX_ARCHIVE,MAX_RESET_SIGNED_ARCHIVE)
                and positive(artifact_id) and positive(size) and size <= max_archive and sha(digest),
                "archive-expected")
        h = hashlib.sha256()
        total = 0
        with self.response(f"/actions/artifacts/{artifact_id}/zip", blob=True) as r, dest.open("xb") as f:
            while chunk := r.read(65536):
                total += len(chunk)
                require(total <= size and total <= max_archive, "archive-overflow")
                h.update(chunk)
                f.write(chunk)
        require((total, h.hexdigest()) == (size, digest), "archive-digest")


def verify_run(run, ctx, intent=INTENT):
    workflow,path=workflow_for_intent(intent)
    require(type(run) is dict and run.get("id") == int(ctx["runId"])
            and run.get("run_attempt") == int(ctx["runAttempt"])
            and run.get("event") == "workflow_dispatch" and run.get("head_branch") == "main"
            and run.get("head_sha") == ctx["sourceCommit"]
            and run.get("path") == path
            and run.get("name") == workflow
            and run.get("status") in ("queued", "in_progress") and run.get("conclusion") is None,
            "run-scope")
    for key in ("repository", "head_repository"):
        repo = run.get(key)
        require(type(repo) is dict and repo.get("id") == REPOSITORY_ID
                and same_repository(repo.get("full_name")), "run-repository")


def exact_list(obj, key):
    rows = obj.get(key) if type(obj) is dict else None
    require(type(rows) is list and type(obj.get("total_count")) is int
            and obj["total_count"] == len(rows) <= 100
            and all(type(x) is dict and positive(x.get("id")) for x in rows)
            and len({x["id"] for x in rows}) == len(rows), "list-incomplete-or-duplicate")
    return rows


def build_jobs(obj, ctx, intent=INTENT):
    workflow,_=workflow_for_intent(intent)
    jobs = exact_list(obj, "jobs")
    expected = {f"Verify unsigned installer ({t})": t for t in TARGETS}
    result = {}
    for j in jobs:
        name = j.get("name")
        if name not in expected:
            require(not (isinstance(name, str) and name.startswith("Verify unsigned installer")), "unexpected-build-job")
            continue
        t = expected[name]
        require(t not in result and j.get("run_id") == int(ctx["runId"])
                and j.get("head_sha") == ctx["sourceCommit"] and j.get("head_branch") == "main"
                and j.get("workflow_name") == workflow
                and j.get("status") == "completed" and j.get("conclusion") == "success",
                "build-job-scope")
        labels = j.get("labels")
        require(type(labels) is list and RUNNERS[t][0] in labels and "self-hosted" not in labels,
                "build-runner")
        steps = j.get("steps")
        require(type(steps) is list and all(type(s) is dict and positive(s.get("number")) for s in steps)
                and len({s["number"] for s in steps}) == len(steps), "job-steps")
        numbers = []
        for name in ("Verify native host architecture and source",
                     "Compile and test exact native model product",
                     "Build and verify unsigned installer",
                     "Recheck exact release reservation after native work",
                     ENCRYPT_STEP, UPLOAD_STEP, RECORD_STEP):
            match = [s for s in steps if s.get("name") == name]
            require(len(match) == 1 and match[0].get("status") == "completed"
                    and match[0].get("conclusion") == "success", "required-build-step")
            numbers.append(match[0]["number"])
        require(numbers == sorted(set(numbers)), "build-step-order")
        result[t] = (j["id"], numbers[-3], numbers[-1])
    require(set(result) == set(TARGETS), "build-matrix-incomplete")
    return result


def marker(data, prefix):
    found = []
    for raw in data.decode("utf-8", errors="strict").splitlines():
        line = LOG_TIME.sub("", raw, count=1)
        if line.startswith(prefix):
            found.append(line[len(prefix):])
    require(len(found) == 1 and len(found[0]) <= 32768, "log-marker-unique")
    value = strict_json(found[0])
    require(type(value) is dict, "log-marker-object")
    return value


def check_envelope(rec, ctx, t, pins, recipient, intent=INTENT):
    version=version_for_intent(intent)
    keys = {"schema","phase","target","sourceCommit","sourceTree","runId","runAttempt",
            "overlaySha256","handoffSha256","asset","ciphertext","ciphertextBytes",
            "ciphertextSha256","recipientSha256","ageVersion","ageSha256","publicationAuthorized"}
    require(set(rec) == keys and all(rec[k] == v for k,v in ctx.items())
            and rec["schema"] == "pixh-age-custody-v1" and rec["phase"] == "unsigned-target"
            and rec["target"] == t and rec["asset"] == installer_name(version,t)
            and rec["ciphertext"] == t+".age"
            and positive(rec["ciphertextBytes"]) and rec["ciphertextBytes"] <= MAX_CIPHER
            and sha(rec["ciphertextSha256"]) and sha(rec["handoffSha256"])
            and rec["recipientSha256"] == recipient and rec["ageSha256"] == pins[t]
            and rec["ageVersion"] == AGE_VERSION and rec["publicationAuthorized"] is False,
            "envelope-context")


def expected_name(ctx, t, intent=INTENT):
    version=version_for_intent(intent)
    return f"pixh-encrypted-v{version}-{ctx['runId']}-{ctx['runAttempt']}-{t}"


def check_record(rec, envelope, ctx, t, intent=INTENT):
    keys = {"schema","sourceCommit","sourceTree","runId","runAttempt","target",
            "artifactName","artifactId","artifactSha256","envelopeSha256"}
    require(set(rec) == keys and rec["schema"] == "pixh-encrypted-actions-artifact-v1"
            and all(rec[k] == ctx[k] for k in ("sourceCommit","sourceTree","runId","runAttempt"))
            and rec["target"] == t and rec["artifactName"] == expected_name(ctx,t,intent)
            and positive(rec["artifactId"]) and sha(rec["artifactSha256"])
            and rec["envelopeSha256"] == hashlib.sha256(canonical(envelope)).hexdigest(),
            "artifact-log-context")


def exact_artifacts(obj, ctx, records, intent=INTENT):
    version_for_intent(intent)
    rows = exact_list(obj, "artifacts")
    require(len(rows) == len(TARGETS), "artifact-matrix-count")
    result = {}
    for t, record in records.items():
        require(record.get("artifactName")==expected_name(ctx,t,intent), "artifact-expected-name")
        matches = [a for a in rows if a.get("name") == record["artifactName"]]
        require(len(matches) == 1, "artifact-name-unique")
        a = matches[0]
        aid = record["artifactId"]
        require(a["id"] == aid and a.get("digest") == "sha256:"+record["artifactSha256"]
                and positive(a.get("size_in_bytes")) and a["size_in_bytes"] <= MAX_ARCHIVE
                and a.get("expired") is False
                and a.get("archive_download_url") == API + f"/actions/artifacts/{aid}/zip",
                "artifact-api-binding")
        run = a.get("workflow_run")
        require(type(run) is dict and run.get("id") == int(ctx["runId"])
                and run.get("repository_id") == REPOSITORY_ID
                and run.get("head_repository_id") == REPOSITORY_ID
                and run.get("head_branch") == "main" and run.get("head_sha") == ctx["sourceCommit"],
                "artifact-run-binding")
        result[t] = (aid,a["size_in_bytes"],record["artifactSha256"])
    require(len({x[0] for x in result.values()}) == len(TARGETS), "artifact-id-unique")
    return result


def unpack_ciphertext(archive, dest, env, *, max_cipher=MAX_CIPHER):
    """One ordinary .age member only; bounded streaming, no extractall."""
    require(type(max_cipher) is int and max_cipher in (MAX_CIPHER,MAX_RESET_SIGNED_CIPHER), "zip-policy")
    size, _ = file_digest(archive)
    require(22 <= size <= max_cipher+1024*1024, "zip-size")
    with archive.open("rb") as f, zipfile.ZipFile(f) as z:
        info = z.infolist()
        require(len(info) == 1 and not z.comment, "zip-members")
        i = info[0]
        mode = stat.S_IFMT(i.external_attr >> 16)
        require(i.filename == i.orig_filename == env["ciphertext"] == dest.name
                and not i.is_dir() and mode in (0,stat.S_IFREG)
                and not (i.external_attr & 0x410)
                and i.flag_bits & ~(0x8|0x800) == 0 and i.header_offset == 0
                and i.compress_type in (zipfile.ZIP_STORED,zipfile.ZIP_DEFLATED)
                and 0 < i.compress_size <= max_cipher
                and i.file_size == env["ciphertextBytes"] <= max_cipher
                and i.file_size <= 2*i.compress_size,
                "zip-member-shape")
        # Reject prefixes/trailers/hidden local records and multi-disk or ZIP64
        # containers; canonical bounded one-file Actions ZIP needs none of these.
        f.seek(size-22)
        end = struct.unpack("<4s4H2LH", f.read(22))
        require(end[:5] == (b"PK\x05\x06",0,0,1,1) and end[7] == 0
                and end[6] == z.start_dir and end[6]+end[5] == size-22,
                "zip-end-shape")
        f.seek(0)
        local = struct.unpack("<4s5H3L2H", f.read(30))
        require(local[0] == b"PK\x03\x04" and local[2] == i.flag_bits and local[3] == i.compress_type,
                "zip-local-shape")
        tail = 30+local[-2]+local[-1]+i.compress_size
        require(tail <= z.start_dir and z.start_dir-tail in (0,12,16), "zip-extra-local-data")
        f.seek(tail)
        between=f.read(z.start_dir-tail)
        if i.flag_bits & 8:
            require(between in (struct.pack("<3L",i.CRC,i.compress_size,i.file_size),
                               b"PK\x07\x08"+struct.pack("<3L",i.CRC,i.compress_size,i.file_size)),
                    "zip-descriptor")
        else:
            require(not between and local[6:9] == (i.CRC,i.compress_size,i.file_size), "zip-local-sizes")
        h = hashlib.sha256()
        count = 0
        with z.open(i) as inp, dest.open("xb") as out:
            while chunk := inp.read(65536):
                count += len(chunk)
                require(count <= i.file_size, "cipher-overflow")
                h.update(chunk)
                out.write(chunk)
        require((count,h.hexdigest()) == (env["ciphertextBytes"],env["ciphertextSha256"]),
                "cipher-digest")


def collect(api, ctx, pins, recipient, output, intent=INTENT):
    version_for_intent(intent)
    require(type(pins) is dict and set(pins) == set(TARGETS) and all(sha(x) for x in pins.values())
            and sha(recipient), "approved-encryption-policy")
    require(output.is_absolute() and not os.path.lexists(output)
            and output.parent.resolve(strict=True) == output.parent, "owned-intake-output")
    run = f"/actions/runs/{ctx['runId']}"
    attempt = run + f"/attempts/{ctx['runAttempt']}"
    verify_run(api.json(run),ctx,intent)
    verify_run(api.json(attempt),ctx,intent)
    jobs = build_jobs(api.json(attempt+"/jobs?per_page=100"),ctx,intent)
    envelopes, records = {}, {}
    for t,(jid,enc_step,record_step) in jobs.items():
        e = marker(api.read(f"/actions/jobs/{jid}/steps/{enc_step}/logs",blob=True),ENVELOPE_MARKER)
        check_envelope(e,ctx,t,pins,recipient,intent)
        a = marker(api.read(f"/actions/jobs/{jid}/steps/{record_step}/logs",blob=True),ARTIFACT_MARKER)
        check_record(a,e,ctx,t,intent)
        envelopes[t],records[t] = e,a
    artifacts = exact_artifacts(api.json(run+"/artifacts?per_page=100"),ctx,records,intent)
    # Public ciphertext must be one unique verified archive per target. Never
    # place receipt metadata from the artifact inside the trusted directory.
    with tempfile.TemporaryDirectory(prefix=".pixh-intake-",dir=output.parent) as temp:
        stage = Path(temp)/"stage"
        stage.mkdir(mode=0o700)
        (stage/"ciphertext").mkdir(mode=0o700)
        (stage/"trusted").mkdir(mode=0o700)
        rows = []
        for t in TARGETS:
            aid,size,digest = artifacts[t]
            z = Path(temp)/f"{t}.zip"
            api.archive(aid,z,size,digest)
            require(file_digest(z) == (size,digest),"artifact-archive-readback")
            envelope = envelopes[t]
            dst = stage/"ciphertext"/envelope["ciphertext"]
            unpack_ciphertext(z,dst,envelope)
            require(file_digest(dst) == (envelope["ciphertextBytes"],envelope["ciphertextSha256"]),
                    "cipher-readback")
            # Format sanity only: reviewed encrypt job and later actual age
            # decrypt authenticate bytes; a magic prefix is not crypto proof.
            with dst.open("rb") as f:
                require(f.read(22) == b"age-encryption.org/v1\n", "cipher-format")
            (stage/"trusted"/f"{t}.envelope.json").write_bytes(canonical(envelope))
            rows.append({"target":t,"jobId":jobs[t][0],"artifactId":aid,
                         "artifactSha256":digest,"artifactBytes":size,
                         "envelopeSha256":records[t]["envelopeSha256"],
                         "handoffSha256":envelope["handoffSha256"],
                         "ciphertextSha256":envelope["ciphertextSha256"]})
        # Detect run/attempt/job/artifact changes during transfer. No retries or
        # trust in mutable output from another attempt.
        verify_run(api.json(run),ctx,intent); verify_run(api.json(attempt),ctx,intent)
        require(build_jobs(api.json(attempt+"/jobs?per_page=100"),ctx,intent) == jobs
                and exact_artifacts(api.json(run+"/artifacts?per_page=100"),ctx,records,intent) == artifacts,
                "control-plane-changed")
        (stage/"trusted"/"handoff-digests.json").write_bytes(canonical({t:e["handoffSha256"] for t,e in envelopes.items()}))
        receipt={"schema":"pixh-actions-intake-v1",**ctx,"targets":rows,
                 "encryptedOnly":True,"origin":"authenticated-actions-step-logs-and-artifact-api",
                 "signingAuthorized":False,"publicationAuthorized":False}
        (stage/"trusted"/"intake.json").write_bytes(canonical(receipt))
        # Same private directory, rename only into absent destination.
        require(not os.path.lexists(output),"intake-destination-exists")
        stage.rename(output)
    return receipt


def main():
    p=argparse.ArgumentParser()
    p.add_argument("--expected-source",required=True);p.add_argument("--expected-tree",required=True)
    p.add_argument("--recipient-sha256",required=True)
    p.add_argument("--age-digests-json",type=Path,required=True)
    p.add_argument("--output",type=Path,required=True)
    p.add_argument("--intent", choices=(INTENT,NEW_INTENT), default=INTENT)
    args=p.parse_args()
    try:
        env=dict(os.environ)
        no_keys(env)
        # Remove the sole API token from process environment before git or any
        # future child process. Keep the token only in this API client memory.
        token=os.environ.pop(TOKEN_ENV,"")
        env.pop(TOKEN_ENV,None)
        workspace=Path(env["GITHUB_WORKSPACE"]).resolve(strict=True)
        runner=Path(env["RUNNER_TEMP"]).resolve(strict=True)
        eventp=Path(env["GITHUB_EVENT_PATH"])
        require(eventp.is_file() and eventp.stat().st_size<=MAX_CONTROL,"dispatch-event-size")
        event=strict_json(eventp.read_bytes())
        git_env={"PATH":env.get("PATH",""),"GIT_CONFIG_NOSYSTEM":"1",
                 "GIT_CONFIG_GLOBAL":"/dev/null","LC_ALL":"C"}
        def git(*argv):
            return subprocess.run(["git","-c","core.fsmonitor=false","-C",str(workspace),*argv],
                env=git_env,check=True,stdout=subprocess.PIPE,stderr=subprocess.DEVNULL,
                timeout=20).stdout.decode("ascii")
        ctx=hosted_context(env,args.expected_source,args.expected_tree,workspace,event,git,args.intent)
        require(args.output.parent.resolve(strict=True) == args.output.parent
                and args.output.parent.is_relative_to(runner),"output-not-runner-temp")
        require(args.age_digests_json.is_file() and not args.age_digests_json.is_symlink()
                and args.age_digests_json.stat().st_size<=4096,"age-policy-file")
        pins=strict_json(args.age_digests_json.read_bytes())
        result=collect(ActionsRead(token),ctx,pins,args.recipient_sha256,args.output,args.intent)
        print(canonical(result).decode("ascii").strip())
        return 0
    except Exception:
        # No raw API bodies, signed blob URLs, exceptions, token or paths.
        print("Pixh ciphertext intake refused.")
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
