"""Fresh reset cutover planning and a transport-free executor contract.

No CLI, network client, token or GitHub write adapter exists here. A future
protected publisher must independently authenticate the owner proof job/log,
re-run detached signature verification and establish exclusive mutation scope.
GitHub's unconditional ref DELETE is NOT the conditional operation below.
"""
from __future__ import annotations

from pathlib import Path
from copy import deepcopy
import zipfile

from reset_candidate_policy import (
    REPO, REPO_ID, INTENT, VERSION, TAG, canonical, sha, matches, require,
    OID, SHA, ID, pinned_baseline, strict_plan,
)
from reset_signing_proof import SIGNED_SET_SCHEMA, backup_bindings
from sign_verified_candidate import digest, read_small, MAX_SIGNATURE
from target_policy import RUNNERS, ARTIFACT_EXTENSIONS

MAX_BACKUP = 128 * 1024 * 1024
MAX_ASSET = 128 * 1024 * 1024
PLAN_SCHEMA = "pixh-reset-cutover-plan-v1"
PROOF_SCHEMA = "pixh-reset-independent-signed-set-readback-v1"


def backup_bytes(path, old):
    """Exact owner-held archive bytes, not merely a claimed backup digest."""
    size, measured = digest(path, MAX_BACKUP)
    require(measured == old["backupArchiveSha256"], "cutover-backup-archive")
    with zipfile.ZipFile(path) as archive:
        entries = archive.infolist()
        require(len(entries) <= 64 and len({i.filename for i in entries}) == len(entries),
                "cutover-backup-members")
        manifests = [i for i in entries if Path(i.filename).name.lower() == "backup-manifest.json"]
        require(len(manifests) == 1 and manifests[0].file_size <= 256 * 1024,
                "cutover-backup-manifest")
        require(sha(archive.read(manifests[0])) == old["backupManifestSha256"],
                "cutover-backup-manifest-digest")
        for name, pin in old["assets"].items():
            found = [i for i in entries if Path(i.filename).name == name]
            require(len(found) == 1 and found[0].file_size == pin["bytes"] <= MAX_ASSET,
                    "cutover-backup-asset")
            require(sha(archive.read(found[0])) == pin["sha256"], "cutover-backup-asset-digest")
    require(digest(path, MAX_BACKUP) == (size, measured), "cutover-backup-race")
    return {"tag":old["tag"],"archiveBytes":size,"archiveSha256":measured,
            "manifestSha256":old["backupManifestSha256"],"assetCount":len(old["assets"])}


def signed_assets(root, manifest):
    rows = manifest["targets"]
    require(type(rows) is list and len(rows) == len(RUNNERS), "cutover-target-count")
    files = {}
    for t, row in zip(sorted(RUNNERS), rows):
        name = f"Pixh-{VERSION}-{t}.{ARTIFACT_EXTENSIONS[t]}"
        require(row["target"] == t and row["asset"] == name and row["signature"] == name+".sig",
                "cutover-target-name")
        for n, length, checksum, limit in ((name,"assetBytes","assetSha256",MAX_ASSET),
                (name+".sig","signatureBytes","signatureSha256",MAX_SIGNATURE)):
            size, measured = digest(root/"targets"/t/n,limit)
            require(type(row[length]) is int and (size,measured)==(row[length],row[checksum]),
                    "cutover-signed-asset")
            files[n] = {"bytes":size,"sha256":measured}
    raw = read_small(root/"SHA256SUMS.txt",4096)
    expected = "".join(f"{files[n]['sha256']}  {n}\n" for n in sorted(files)).encode("ascii")
    require(raw==expected and manifest["checksum"]=={
        "name":"SHA256SUMS.txt","bytes":len(raw),"sha256":sha(raw)}, "cutover-checksum")
    files["SHA256SUMS.txt"]={"bytes":len(raw),"sha256":sha(raw)}
    return files


def make_plan(*, signed_root, signed_set_sha, proof_raw, proof_sha, proof_job_id,
              backup_paths, read_remote, authenticated_proof, reverify_signed):
    """Read-only. Callbacks must authenticate actual proof and actual remote
    observations. No plan from this helper grants publication authorization.
    """
    baseline = pinned_baseline()
    require(matches(SHA,signed_set_sha) and matches(SHA,proof_sha)
            and matches(ID,proof_job_id), "cutover-approval-pins")
    proof = strict_plan(proof_raw)
    require(sha(proof_raw)==proof_sha and proof["schema"]==PROOF_SCHEMA
            and proof["signedSetSha256"]==signed_set_sha
            and proof["detachedSignaturesVerified"] is True and type(proof["assetCount"]) is int
            and proof["assetCount"]==9 and proof["publicationAuthorized"] is False
            and proof["backupBytesVerifiedHere"] is False, "cutover-proof")
    for k in ("candidateRunId","signerRunId","signerJobId","signedArtifactId","proofRunId"):
        require(matches(ID,proof[k]),"cutover-proof-id")
    for k in ("sourceCommit","sourceTree","proofCommit"):
        require(matches(OID,proof[k]),"cutover-proof-source")
    for k in ("selectionSha256","baselineSha256","collectionReceiptSha256",
              "signedCiphertextSha256","checksumSha256"):
        require(matches(SHA,proof[k]),"cutover-proof-digest")
    require(proof["baselineSha256"]==sha(canonical(baseline))
            and proof["backupBindings"]==[{"tag":r["tag"],"archiveSha256":r["backupArchiveSha256"],
                "manifestSha256":r["backupManifestSha256"]} for r in baseline["releases"]],
            "cutover-proof-baseline")
    require(authenticated_proof(proof_raw, proof_job_id) is True,"cutover-proof-authentication")
    raw=read_small(signed_root/"signed-set.json",32*1024);manifest=strict_plan(raw)
    require(sha(raw)==signed_set_sha and manifest["schema"]==SIGNED_SET_SCHEMA
            and manifest["intent"]==INTENT and manifest["version"]==VERSION
            and manifest["detachedSignaturesVerified"] is True
            and manifest["installedReceiptsBound"] is True
            and manifest["publicationAuthorized"] is False
            and manifest["backupBindings"]==backup_bindings(baseline)
            and all(manifest[k]==proof[k] for k in ("sourceCommit","sourceTree","selectionSha256",
                 "baselineSha256","collectionReceiptSha256"))
            and manifest["runId"]==proof["candidateRunId"]
            and manifest["checksum"]["sha256"]==proof["checksumSha256"],"cutover-signed-set-binding")
    require(reverify_signed() == {k:proof[k] for k in ("schema","signedSetSha256","checksumSha256",
              "detachedSignaturesVerified","assetCount","backupBytesVerifiedHere","publicationAuthorized")},
              "cutover-local-crypto")
    assets=signed_assets(signed_root,manifest)
    require(set(backup_paths)=={r["tag"] for r in baseline["releases"]},"cutover-backup-set")
    backups=[backup_bytes(backup_paths[r["tag"]],r) for r in baseline["releases"]]
    old={r["tag"]:{"id":r["releaseId"],"metadataSha256":r["metadataSha256"],
                  "assets":r["assets"]} for r in baseline["releases"]}
    expected={"repository":REPO,"repositoryId":REPO_ID,"defaultBranch":"main",
              "branches":{"main":proof["sourceCommit"]},"mainTree":proof["sourceTree"],
              "tags":{r["tag"]:{"object":r["tagObjectSha"],"commit":r["sourceCommit"]} for r in baseline["releases"]},
              "releases":old}
    require(read_remote()==expected and read_remote()==expected,"cutover-exact-remote-baseline")
    require(signed_assets(signed_root,manifest)==assets
            and read_small(signed_root/"signed-set.json",32*1024)==raw,"cutover-signed-race")
    return canonical({"schema":PLAN_SCHEMA,"intent":INTENT,"version":VERSION,
        "sourceCommit":proof["sourceCommit"],"sourceTree":proof["sourceTree"],
        "proofSha256":proof_sha,"proofRunId":proof["proofRunId"],"proofJobId":proof_job_id,
        "signedSetSha256":signed_set_sha,"backupBytesVerified":backups,"assets":assets,
        "initial":expected,"publicationAuthorized":False})


def validate_cutover_plan(p):
    old=pinned_baseline()["releases"]
    require(set(p)=={"schema","intent","version","sourceCommit","sourceTree","proofSha256",
            "proofRunId","proofJobId","signedSetSha256","backupBytesVerified","assets",
            "initial","publicationAuthorized"} and p["schema"]==PLAN_SCHEMA and p["intent"]==INTENT
            and p["version"]==VERSION and p["publicationAuthorized"] is False
            and matches(OID,p["sourceCommit"]) and matches(OID,p["sourceTree"])
            and p["sourceCommit"] not in {r["sourceCommit"] for r in old}
            and all(matches(SHA,p[k]) for k in ("proofSha256","signedSetSha256"))
            and all(matches(ID,p[k]) for k in ("proofRunId","proofJobId")),"cutover-plan-shape")
    require(type(p["backupBytesVerified"]) is list and len(p["backupBytesVerified"])==2,
            "cutover-plan-backups")
    for b,r in zip(p["backupBytesVerified"],old):
        require(set(b)=={"tag","archiveBytes","archiveSha256","manifestSha256","assetCount"}
                and b["tag"]==r["tag"] and b["archiveSha256"]==r["backupArchiveSha256"]
                and b["manifestSha256"]==r["backupManifestSha256"]
                and type(b["archiveBytes"]) is int and 0<b["archiveBytes"]<=MAX_BACKUP
                and type(b["assetCount"]) is int and b["assetCount"]==len(r["assets"]),
                "cutover-plan-backup-pin")
    names={f"Pixh-{VERSION}-{t}.{ARTIFACT_EXTENSIONS[t]}{suffix}"
           for t in RUNNERS for suffix in ("",".sig")} | {"SHA256SUMS.txt"}
    require(type(p["assets"]) is dict and set(p["assets"])==names,"cutover-plan-asset-set")
    for name,row in p["assets"].items():
        limit=MAX_SIGNATURE if name.endswith(".sig") else 4096 if name=="SHA256SUMS.txt" else MAX_ASSET
        require(type(row) is dict and set(row)=={"bytes","sha256"} and type(row["bytes"]) is int
                and 0<row["bytes"]<=limit and matches(SHA,row["sha256"]),"cutover-plan-asset-pin")
    expected={"repository":REPO,"repositoryId":REPO_ID,"defaultBranch":"main",
        "branches":{"main":p["sourceCommit"]},"mainTree":p["sourceTree"],
        "tags":{r["tag"]:{"object":r["tagObjectSha"],"commit":r["sourceCommit"]} for r in old},
        "releases":{r["tag"]:{"id":r["releaseId"],"metadataSha256":r["metadataSha256"],
                            "assets":r["assets"]} for r in old}}
    require(p["initial"]==expected,"cutover-plan-remote-pin")
    return p


class CutoverUnknown(RuntimeError):
    """A write may have occurred. Stop: never automatic resume/retry/rollback."""


def exercise_cutover(plan_raw, approved_sha, *, remote, journal, local_assets, approve):
    """Transport-free executor contract, only invoked by synthetic test ports.

    Remote must offer conditional compare-and-write over the exact observed
    state, including immutable old ref identity, with exclusive mutation
    custody. Unconditional GitHub REST DELETE /git/refs is not such a port.
    Journal must be create-only, durable, and not permit a reused plan.
    """
    p=validate_cutover_plan(strict_plan(plan_raw))
    require(p["schema"]==PLAN_SCHEMA and p["publicationAuthorized"] is False
            and matches(SHA,approved_sha) and sha(plan_raw)==approved_sha
            and approve(approved_sha) is True,"cutover-explicit-approval")
    state=p["initial"]
    require(remote.observe()==state and local_assets()==p["assets"],"cutover-prewrite-recheck")
    journal.begin(approved_sha)
    # The port returns the expected full new state. Every mutation is preceded
    # by a durable intent record and exact observation, followed by readback.
    # Any failure after intent is conservatively unknown, never retry.
    def step(kind, data, expected_change):
        nonlocal state
        require(remote.observe()==state and local_assets()==p["assets"],"cutover-state-changed")
        journal.intent(kind,data,sha(canonical(state)))
        try:
            after=remote.conditional_write(kind,data,state)
            require(expected_change(state,after), "cutover-unexpected-transition")
            require(remote.observe()==after,"cutover-postwrite-mismatch")
            journal.confirm(kind,sha(canonical(after)))
        except Exception as exc:
            raise CutoverUnknown("cutover-write-outcome-unknown:"+kind) from exc
        state=after
    def change(kind,data,edit):
        def expected(before,after):
            desired=deepcopy(before)
            edit(desired,after)
            return desired==after and type(after) is dict
        step(kind,data,expected)

    old={r["tag"]:r for r in pinned_baseline()["releases"]}
    require(set(state["tags"])==set(state["releases"])==set(old)
            and state["branches"]=={"main":p["sourceCommit"]}
            and state["mainTree"]==p["sourceTree"],"cutover-old-scope")

    def retire(tag):
        original=old[tag]
        require(state["releases"][tag]=={"id":original["releaseId"],
                "metadataSha256":original["metadataSha256"],"assets":original["assets"]}
                and state["tags"][tag]=={"object":original["tagObjectSha"],
                      "commit":original["sourceCommit"]},"cutover-retire-identity")
        change("delete_release",{"tag":tag,"id":original["releaseId"],
               "metadataSha256":original["metadataSha256"]},
               lambda desired,_: desired["releases"].pop(tag))
        change("delete_tag",{"tag":tag,"expectedObject":original["tagObjectSha"],
                            "expectedCommit":original["sourceCommit"]},
               lambda desired,_: desired["tags"].pop(tag))

    retire(TAG)
    def new_tag(desired,after):
        row=after["tags"][TAG]
        require(set(row)=={"object","commit"} and matches(OID,row["object"])
                and row["object"] not in {r["tagObjectSha"] for r in old.values()}
                and row["commit"]==p["sourceCommit"],"cutover-new-tag")
        desired["tags"][TAG]=row
    change("create_annotated_tag",{"tag":TAG,"commit":p["sourceCommit"]},new_tag)
    def draft(desired,after):
        row=after["releases"][TAG]
        require(set(row)=={"id","draft","assets","targetCommitish","tagObject","signedSetSha256"}
                and type(row["id"]) is int and row["id"]>0
                and row["id"] not in {r["releaseId"] for r in old.values()}
                and row["draft"] is True and row["assets"]=={}
                and row["targetCommitish"]==p["sourceCommit"]
                and row["tagObject"]==state["tags"][TAG]["object"]
                and row["signedSetSha256"]==p["signedSetSha256"],"cutover-new-draft")
        desired["releases"][TAG]=row
    change("create_nonlatest_draft",{"tag":TAG,"commit":p["sourceCommit"],
           "tagObject":state["tags"][TAG]["object"],"signedSetSha256":p["signedSetSha256"]},draft)
    new_id=state["releases"][TAG]["id"]
    for name,pin in sorted(p["assets"].items()):
        def asset(desired,after):
            row=after["releases"][TAG]["assets"][name]
            require(set(row)=={"id","bytes","sha256"} and type(row["id"]) is int and row["id"]>0
                    and row["id"] not in {a["id"] for r in state["releases"].values()
                                         for a in r["assets"].values()}
                    and row["bytes"]==pin["bytes"] and type(row["bytes"]) is int
                    and row["sha256"]==pin["sha256"],"cutover-new-asset")
            desired["releases"][TAG]["assets"][name]=row
        change("upload_new_asset",{"releaseId":new_id,"name":name,**pin},asset)
    def read_bytes(public):
        return remote.verify_bytes(new_id,TAG,public=public)=={
            "id":new_id,"tag":TAG,"sourceCommit":p["sourceCommit"],
            "tagObject":state["tags"][TAG]["object"],"assets":p["assets"],
            "detachedSignaturesVerified":True,"public":public}
    require(read_bytes(False),
            "cutover-draft-byte-readback")
    def public(desired,_):
        desired["releases"][TAG]["draft"]=False
    change("publish_new_release",{"releaseId":new_id,"tag":TAG,"makeLatest":True},public)
    # Cannot retire the fallback on a draft-visible, stale or unverified result.
    require(read_bytes(True)
            and remote.observe()==state,"cutover-public-byte-readback")
    retire("v1.0.2")
    require(set(state["releases"])=={TAG} and set(state["tags"])=={TAG}
            and state["branches"]=={"main":p["sourceCommit"]}
            and read_bytes(True)
            and remote.observe()==state,"cutover-final-readback")
    journal.finish(sha(canonical(state)))
    return {"releaseId":new_id,"sourceCommit":p["sourceCommit"],"assets":9,
            "syntheticContractOnly":True}
