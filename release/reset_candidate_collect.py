"""Read-only reconstruction/transfer of explicitly selected reset ciphertexts.

No decryption, signing, publication, artifact upload or remote write occurs.
The caller provides reviewed original run/source/tree/overlay/recipient and
four explicit attempt/job/artifact IDs. Re-fetch all control-plane evidence
after transfer; require same-byte canonical selection SHA. No attempt mixing
across source snapshots and no inference from latest artifact name.
"""
from __future__ import annotations

import argparse
from datetime import datetime, timezone
import hashlib
import os
from pathlib import Path
import sys
import tempfile

from actions_ciphertext_intake import ActionsRead, marker, unpack_ciphertext, strict_json
from sign_verified_candidate import digest, read_small, MAX_RECEIPT
from signing_handoff import owned_directory
from reset_candidate_selection import (SCHEMA, VERIFY_JOB, BUILD_STEPS, verify_run,
    verify_job, require_steps, bounded_list, selection, positive, MAX_ARCHIVE)
from reset_candidate_preflight import ADMISSION_MARKER
from reset_encrypted_target import TARGET_MARKER, ARTIFACT_MARKER
from reset_candidate_policy import (INTENT, VERSION, SCHEMA_ADMISSION, canonical, sha,
    matches, SHA, OID, ID, require, no_secret_env, pinned_baseline)
from target_policy import RUNNERS

PLAN_SCHEMA="pixh-reset-candidate-collect-plan-v1"
MAX_PLAN=32*1024


def validate_plan(raw,pin):
    require(type(raw) is bytes and 0<len(raw)<=MAX_PLAN and matches(SHA,pin)
            and sha(raw)==pin,"reset-collect-plan-pin")
    plan=strict_json(raw)
    require(type(plan) is dict and raw==canonical(plan) and set(plan)=={
        "schema","intent","version","runId","sourceCommit","sourceTree","overlaySha256",
        "baselineSha256","recipientSha256","targets"}
        and plan["schema"]==PLAN_SCHEMA and plan["intent"]==INTENT and plan["version"]==VERSION
        and matches(ID,plan["runId"]) and all(matches(OID,plan[k]) for k in ("sourceCommit","sourceTree"))
        and all(matches(SHA,plan[k]) for k in ("overlaySha256","baselineSha256","recipientSha256"))
        and plan["baselineSha256"]==sha(canonical(pinned_baseline()))
        and type(plan["targets"]) is dict and set(plan["targets"])==set(RUNNERS),
        "reset-collect-plan")
    for row in plan["targets"].values():
        require(type(row) is dict and set(row)=={"attempt","jobId","artifactId"}
                and all(positive(v) for v in row.values()) and row["attempt"]<=30,
                "reset-collect-choice")
    require(len({row["jobId"] for row in plan["targets"].values()})==len(RUNNERS)
            and len({row["artifactId"] for row in plan["targets"].values()})==len(RUNNERS),
            "reset-collect-choice-duplicate")
    return plan


def read_marker(api,job_id,step,prefix):
    require(positive(job_id) and positive(step),"reset-collect-step-id")
    return marker(api.read(f"/actions/jobs/{job_id}/steps/{step}/logs",blob=True),prefix)


def inspect(api,plan,now):
    run_path="/actions/runs/"+plan["runId"]
    current=api.json(run_path)
    attempt=current.get("run_attempt")
    require(positive(attempt) and attempt<=30,"reset-collect-current-attempt")
    verify_run(current,plan,attempt)
    require(attempt>=max(r["attempt"] for r in plan["targets"].values()),"reset-collect-future-attempt")
    initial=api.json(run_path+"/attempts/1")
    verify_run(initial,plan,1)
    initial_jobs=api.json(run_path+"/attempts/1/jobs?per_page=100")
    jobs=bounded_list(initial_jobs,"jobs")
    verified=[j for j in jobs if j.get("name")==VERIFY_JOB]
    require(len(verified)==1,"reset-collect-initial-verify")
    job=verified[0];verify_job(job,plan,1,VERIFY_JOB,"ubuntu-24.04")
    steps=require_steps(job,("Evaluate exact owner reset candidate intent",
                         "Validate exact source and preserved old release baseline",
                         "Run release and workspace verification"))
    admission=read_marker(api,job["id"],steps[1],ADMISSION_MARKER)
    require(type(admission) is dict and set(admission)=={"schema","intent","version","sourceCommit",
                "sourceTree","overlaySha256","runId","runAttempt","target","baselineSha256",
                "recipientSha256","features","productReceipt","publicationAuthorized","backupBytesVerifiedHere"}
            and admission["schema"]==SCHEMA_ADMISSION and admission["runAttempt"]=="1"
            and admission["target"] is None and admission["publicationAuthorized"] is False
            and admission["backupBytesVerifiedHere"] is False
            and all(admission[k]==plan[k] for k in ("intent","version","sourceCommit","sourceTree",
                         "overlaySha256","runId","baselineSha256","recipientSha256")),
            "reset-collect-admission-marker")
    cached={1:(initial,initial_jobs)};observations={}
    for target,choice in plan["targets"].items():
        a=choice["attempt"]
        if a not in cached:
            prefix=run_path+f"/attempts/{a}"
            cached[a]=(api.json(prefix),api.json(prefix+"/jobs?per_page=100"))
        run,jobs_obj=cached[a];verify_run(run,admission,a)
        found=[j for j in bounded_list(jobs_obj,"jobs") if j.get("name")==f"Verify reset installer ({target})"]
        require(len(found)==1 and found[0]["id"]==choice["jobId"],"reset-collect-attempt-membership")
        selected=found[0];verify_job(selected,admission,a,f"Verify reset installer ({target})",RUNNERS[target][0])
        numbers=require_steps(selected,BUILD_STEPS)
        env=read_marker(api,selected["id"],numbers[-3],TARGET_MARKER)
        rec=read_marker(api,selected["id"],numbers[-1],ARTIFACT_MARKER)
        require(rec.get("artifactId")==choice["artifactId"],"reset-collect-selected-artifact")
        artifact=api.json(f"/actions/artifacts/{choice['artifactId']}")
        observations[target]={"attempt":a,"attemptRun":run,"attemptJobs":jobs_obj,
            "jobId":choice["jobId"],"envelope":env,"artifactRecord":rec,"artifact":artifact}
    raw=selection(admission,initial,initial_jobs,observations,now)
    # Latest attempt can change while observing earlier immutable attempts.
    # Require unchanged current run identity and no concurrent rerun.
    again=api.json(run_path);verify_run(again,plan,attempt)
    require(again.get("conclusion")==current.get("conclusion"),"reset-collect-run-changed")
    return raw,{t:row["envelope"] for t,row in observations.items()}


def collect(api,plan,expected_selection_sha,output,*,now=lambda:datetime.now(timezone.utc)):
    require(matches(SHA,expected_selection_sha),"reset-collect-selection-pin")
    require(output.is_absolute() and not os.path.lexists(output),"reset-collect-output")
    owned_directory(output.parent)
    raw,envelopes=inspect(api,plan,now())
    require(sha(raw)==expected_selection_sha,"reset-collect-selection-digest")
    chosen=strict_json(raw)
    with tempfile.TemporaryDirectory(prefix=".pixh-reset-intake-",dir=output.parent) as tmp:
        work=Path(tmp).resolve();stage=work/"stage";stage.mkdir(mode=0o700)
        cipher=stage/"ciphertext";trusted=stage/"trusted"
        cipher.mkdir(mode=0o700);trusted.mkdir(mode=0o700)
        for row in chosen["targets"]:
            target=row["target"];z=work/(target+".zip")
            api.archive(row["artifactId"],z,row["artifactBytes"],row["artifactSha256"])
            require(digest(z,MAX_ARCHIVE)==(row["artifactBytes"],row["artifactSha256"]),
                    "reset-collect-archive-digest")
            dst=cipher/(target+".age")
            unpack_ciphertext(z,dst,envelopes[target])
            require(digest(dst,MAX_ARCHIVE)==(row["ciphertextBytes"],row["ciphertextSha256"]),
                    "reset-collect-cipher-digest")
            with dst.open("rb") as f:
                require(f.read(22)==b"age-encryption.org/v1\n","reset-collect-cipher-format")
            (trusted/(target+".envelope.json")).write_bytes(canonical(envelopes[target]))
        again,again_env=inspect(api,plan,now())
        require(again==raw and again_env==envelopes,"reset-collect-control-plane-changed")
        (trusted/"selection.json").write_bytes(raw)
        receipt={"schema":"pixh-reset-ciphertext-collection-v1","selectionSha256":sha(raw),
                 "planSha256":sha(canonical(plan)),"ciphertextCount":4,
                 "ciphertextBytesVerified":True,"decrypted":False,"signed":False,
                 "publicationAuthorized":False}
        (trusted/"receipt.json").write_bytes(canonical(receipt))
        require(not os.path.lexists(output),"reset-collect-output-changed")
        stage.rename(output)
    return receipt


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--plan",type=Path,required=True)
    parser.add_argument("--plan-sha256",required=True)
    parser.add_argument("--selection-sha256")
    parser.add_argument("--output",type=Path)
    args=parser.parse_args()
    try:
        token=os.environ.pop("PIXH_RESET_COLLECT_READ_TOKEN","")
        no_secret_env(os.environ)
        plan=validate_plan(read_small(args.plan,MAX_PLAN),args.plan_sha256)
        api=ActionsRead(token)
        if args.selection_sha256 is None and args.output is None:
            # Inspect mode prints only a reviewed provenance manifest (no
            # secrets, private key, raw installer or ciphertext).
            raw,_=inspect(api,plan,datetime.now(timezone.utc))
            print(raw.decode("ascii").rstrip("\n"))
            print("PIXH_RESET_SELECTION_SHA256="+sha(raw),flush=True)
        else:
            require(args.selection_sha256 is not None and args.output is not None,
                    "reset-collect-mode")
            print(canonical(collect(api,plan,args.selection_sha256,args.output)).decode("ascii").rstrip("\n"))
    except Exception:
        print("Reset candidate ciphertext collection refused.",file=sys.stderr)
        return 1
    return 0


if __name__=="__main__":
    sys.exit(main())
