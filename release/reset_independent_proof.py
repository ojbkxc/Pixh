"""Independent reset signed-set consumer, GET/decrypt/verify only.

No signing key, contents:write token, release mutation or publication mode.
The separate outgoing custody identity is consumed only by decrypt.
"""
from __future__ import annotations

import argparse
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from datetime import datetime,timezone

from private_candidate import ROOT,command
from reset_candidate_policy import (REPO,REPO_ID,OWNER,OWNER_ID,INTENT,VERSION,
    canonical,sha,matches,SHA,OID,ID,require,no_secret_env,pinned_baseline,live_baseline)
from reset_candidate_collect import validate_plan,inspect
from reset_candidate_preflight import ResetRead
from reset_protected_signer import (WORKFLOW as SIGN_WORKFLOW,WORKFLOW_PATH as SIGN_PATH,
    COLLECTION_MARKER,SIGNED_MARKER,ARTIFACT_MARKER,put)
from reset_signing_proof import source_identity,read_canonical,verify_final_set
from reset_candidate_selection import bounded_list,require_steps,positive
from actions_ciphertext_intake import (ActionsRead,marker,strict_json,unpack_ciphertext,
    MAX_RESET_SIGNED_CIPHER,MAX_RESET_SIGNED_ARCHIVE)
from hosted_encrypted_target import PIN,download_archive,extract_tools,inspect_ciphertext
from hosted_protected_signer import download_tool,TAURI_EXE,MINISIGN_EXE
from encrypted_handoff import IDENTITY,AGE_VERSION,MAX_TARGET,MAX_SIGNED,age_env,check_age,unpack_exact
from sign_verified_candidate import digest,read_small
from signing_handoff import owned_directory
from verify_detached_signature import _public_key
from target_policy import RUNNERS,ARTIFACT_EXTENSIONS

WORKFLOW="Pixh independent reset signed proof"
WORKFLOW_PATH=".github/workflows/reset-v101-proof.yml"
SIGN_JOB="Sign and independently verify fresh reset candidate"
STEPS=("Verify owner signing workflow intent","Verify explicit candidate selection plan",
       "Prepare independently pinned signer tools and public policy",
       "Collect exact approved reset ciphertext artifacts","Decrypt only selected ciphertext in protected custody",
       "Verify all four exact decrypted team product candidates","Sign exact installers with independent Pixh updater key",
       "Independently verify exact signed set and encrypt proof","Upload encrypted signed proof only",
       "Record encrypted signed proof artifact identity")
MAX_PLAN=32*1024


def proof_paths(env):
    temp=Path(env["RUNNER_TEMP"]).resolve(strict=True);owned_directory(temp)
    return {"temp":temp,"plan":temp/"pixh-reset-proof-plan.json","baseline":temp/"pixh-reset-proof-baseline.json",
       "tools":temp/"pixh-reset-proof-tools","incoming":temp/"pixh-reset-signed-proof-incoming",
       "decrypted":temp/"pixh-reset-proof-decrypted"}


def scope(env,root=ROOT):
    no_secret_env(env)
    require(env.get("GITHUB_ACTIONS")=="true" and env.get("CI")=="true"
            and env.get("RUNNER_ENVIRONMENT")=="github-hosted" and env.get("RUNNER_OS")=="Linux" and env.get("RUNNER_ARCH")=="X64"
            and env.get("GITHUB_REPOSITORY")==REPO and env.get("GITHUB_REPOSITORY_ID")==str(REPO_ID)
            and env.get("GITHUB_EVENT_NAME")=="workflow_dispatch" and env.get("GITHUB_REF")=="refs/heads/main"
            and env.get("GITHUB_WORKFLOW")==WORKFLOW
            and env.get("GITHUB_WORKFLOW_REF")==REPO+"/"+WORKFLOW_PATH+"@refs/heads/main"
            and env.get("GITHUB_JOB")=="proof" and env.get("GITHUB_RUN_ATTEMPT")=="1"
            and env.get("GITHUB_ACTOR")==OWNER and env.get("GITHUB_ACTOR_ID")==str(OWNER_ID)
            and env.get("GITHUB_TRIGGERING_ACTOR")==OWNER
            and env.get("PIXH_RESET_PROOF_ENVIRONMENT")=="pixh-production-publishing"
            and env.get("PIXH_RESET_PROOF_INTENT")==INTENT
            and env.get("PIXH_RESET_PROOF_APPROVED")=="true"
            and matches(OID,env.get("PIXH_RESET_PROOF_COMMIT"))
            and env.get("PIXH_RESET_PROOF_COMMIT")==env.get("GITHUB_SHA")==env.get("GITHUB_WORKFLOW_SHA")
            and all(matches(SHA,env.get(k)) for k in ("PIXH_RESET_COLLECT_PLAN_SHA256","PIXH_RESET_SELECTION_SHA256",
                     "PIXH_RESET_SIGNED_SET_SHA256","PIXH_PUBLISH_RECIPIENT_SHA256","PIXH_UPDATER_KEY_FINGERPRINT"))
            and all(matches(ID,env.get(k)) for k in ("PIXH_RESET_SIGNER_RUN_ID","PIXH_RESET_SIGNER_JOB_ID",
                                                   "PIXH_RESET_SIGNED_ARTIFACT_ID")),
            "reset-independent-proof-scope")
    p=proof_paths(env);plan=validate_plan(read_small(p["plan"],MAX_PLAN),env["PIXH_RESET_COLLECT_PLAN_SHA256"])
    event=strict_json(read_small(Path(env["GITHUB_EVENT_PATH"]),256*1024));inputs=event.get("inputs",{})
    keys={"intent":"PIXH_RESET_PROOF_INTENT","plan_sha256":"PIXH_RESET_COLLECT_PLAN_SHA256",
          "selection_sha256":"PIXH_RESET_SELECTION_SHA256","signed_set_sha256":"PIXH_RESET_SIGNED_SET_SHA256",
          "publish_recipient_sha256":"PIXH_PUBLISH_RECIPIENT_SHA256","updater_key_fingerprint":"PIXH_UPDATER_KEY_FINGERPRINT",
          "proof_commit":"PIXH_RESET_PROOF_COMMIT"}
    ids=":".join(env[k] for k in ("PIXH_RESET_SIGNER_RUN_ID","PIXH_RESET_SIGNER_JOB_ID","PIXH_RESET_SIGNED_ARTIFACT_ID"))
    # Group the three exact IDs in one input to stay within dispatch input
    # budget; never infer a job or artifact from a display name.
    require(type(inputs) is dict and set(inputs)==set(keys)|{"plan_b64","signer_ids","approve_proof"}
            and all(inputs[k]==env[v] for k,v in keys.items()) and inputs["signer_ids"]==ids
            and inputs["approve_proof"] in (True,"true"),"reset-independent-proof-dispatch")
    require(plan["recipientSha256"]!=env["PIXH_PUBLISH_RECIPIENT_SHA256"],"reset-independent-recipient")
    source_identity(Path(root),plan)
    commit=env["PIXH_RESET_PROOF_COMMIT"]
    command("git","merge-base","--is-ancestor",plan["sourceCommit"],commit,cwd=root)
    require(command("git","show",plan["sourceCommit"]+":"+WORKFLOW_PATH,cwd=root)==
            command("git","show",commit+":"+WORKFLOW_PATH,cwd=root)==
            read_small(Path(root)/WORKFLOW_PATH,64*1024),"reset-independent-proof-workflow-blob")
    return p,plan


def signer_run(api,env,plan,root=ROOT):
    rid=env["PIXH_RESET_SIGNER_RUN_ID"];run=api.json("/actions/runs/"+rid+"/attempts/1")
    require(run.get("id")==int(rid) and run.get("run_attempt")==1 and run.get("head_branch")=="main"
            and matches(OID,run.get("head_sha")) and run.get("name")==SIGN_WORKFLOW and run.get("path")==SIGN_PATH
            and run.get("event")=="workflow_dispatch" and run.get("status")=="completed"
            and run.get("conclusion")=="success","reset-independent-signer-run")
    for k in ("actor","triggering_actor"):
        require(run.get(k,{}).get("id")==OWNER_ID and run[k].get("login")==OWNER,"reset-independent-signer-owner")
    for k in ("repository","head_repository"):
        require(run.get(k,{}).get("id")==REPO_ID and run[k].get("full_name")==REPO,"reset-independent-signer-repo")
    command("git","merge-base","--is-ancestor",plan["sourceCommit"],run["head_sha"],cwd=root)
    require(command("git","show",plan["sourceCommit"]+":"+SIGN_PATH,cwd=root)==
            command("git","show",run["head_sha"]+":"+SIGN_PATH,cwd=root),"reset-independent-signer-workflow")
    jobs=bounded_list(api.json("/actions/runs/"+rid+"/attempts/1/jobs?per_page=100"),"jobs")
    found=[j for j in jobs if j.get("name")==SIGN_JOB];jid=int(env["PIXH_RESET_SIGNER_JOB_ID"])
    require(len(found)==1 and found[0]["id"]==jid,"reset-independent-signer-job")
    j=found[0]
    require(j.get("run_id")==int(rid) and j.get("head_sha")==run["head_sha"] and j.get("head_branch")=="main"
            and j.get("workflow_name")==SIGN_WORKFLOW and j.get("status")=="completed" and j.get("conclusion")=="success"
            and "ubuntu-24.04" in j.get("labels",[]) and "self-hosted" not in j.get("labels",[]),"reset-independent-job-scope")
    nums=require_steps(j,STEPS)
    def log(step,prefix):return marker(api.read(f"/actions/jobs/{jid}/steps/{step}/logs",blob=True),prefix)
    collection=log(nums[3],COLLECTION_MARKER)
    expected_collection={"schema":"pixh-reset-ciphertext-collection-v1",
        "selectionSha256":env["PIXH_RESET_SELECTION_SHA256"],"planSha256":env["PIXH_RESET_COLLECT_PLAN_SHA256"],
        "ciphertextCount":4,"ciphertextBytesVerified":True,"decrypted":False,"signed":False,"publicationAuthorized":False}
    require(canonical(collection)==canonical(expected_collection),"reset-independent-collection")
    envelope=log(nums[-3],SIGNED_MARKER);rec=log(nums[-1],ARTIFACT_MARKER)
    expected={"schema":"pixh-reset-signed-ciphertext-v1","intent":INTENT,"version":VERSION,
       "sourceCommit":plan["sourceCommit"],"sourceTree":plan["sourceTree"],"candidateRunId":plan["runId"],
       "selectionSha256":env["PIXH_RESET_SELECTION_SHA256"],"collectionReceiptSha256":sha(canonical(collection)),
       "baselineSha256":plan["baselineSha256"],"signedSetSha256":env["PIXH_RESET_SIGNED_SET_SHA256"],
       "signerCommit":run["head_sha"],"signerRunId":rid,"signerRunAttempt":"1",
       "recipientSha256":env["PIXH_PUBLISH_RECIPIENT_SHA256"],"ageVersion":AGE_VERSION,"ageSha256":PIN["linux-x64"][4],
       "ciphertext":"pixh-reset-v1.0.1-signed.age","publicationAuthorized":False}
    require(type(envelope) is dict and set(envelope)==set(expected)|{"checksumSha256","ciphertextBytes","ciphertextSha256"}
            and all(envelope[k]==v and type(envelope[k]) is type(v) for k,v in expected.items())
            and matches(SHA,envelope["checksumSha256"]) and matches(SHA,envelope["ciphertextSha256"])
            and positive(envelope["ciphertextBytes"]) and envelope["ciphertextBytes"]<=MAX_RESET_SIGNED_CIPHER,
            "reset-independent-signed-envelope")
    aid=int(env["PIXH_RESET_SIGNED_ARTIFACT_ID"]);name=f"pixh-reset-signed-encrypted-v{VERSION}-{rid}-1"
    expected_record={"schema":"pixh-reset-signed-artifact-v1","signerRunId":rid,
          "signerRunAttempt":"1","artifactName":name,"artifactId":aid,"envelopeSha256":sha(canonical(envelope)),
          "signedSetSha256":envelope["signedSetSha256"],"selectionSha256":envelope["selectionSha256"],
          "publicationAuthorized":False}
    require(type(rec) is dict and set(rec)==set(expected_record)|{"artifactSha256"}
            and all(rec[k]==v and type(rec[k]) is type(v) for k,v in expected_record.items())
            and matches(SHA,rec["artifactSha256"]),"reset-independent-artifact-marker")
    a=api.json(f"/actions/artifacts/{aid}")
    require(a.get("id")==aid and a.get("name")==name and a.get("expired") is False
            and a.get("digest")=="sha256:"+rec["artifactSha256"] and positive(a.get("size_in_bytes"))
            and a["size_in_bytes"]<=MAX_RESET_SIGNED_ARCHIVE
            and a.get("archive_download_url")==f"https://api.github.com/repos/{REPO}/actions/artifacts/{aid}/zip",
            "reset-independent-artifact-api")
    ident=a.get("workflow_run",{})
    require(ident.get("id")==int(rid) and ident.get("repository_id")==REPO_ID and ident.get("head_repository_id")==REPO_ID
            and ident.get("head_branch")=="main" and ident.get("head_sha")==run["head_sha"],
            "reset-independent-artifact-run")
    return envelope,collection,{"id":aid,"size":a["size_in_bytes"],"sha256":rec["artifactSha256"]}


def setup(env):
    p,plan=scope(env)
    p["tools"].mkdir(mode=0o700)
    archive=p["tools"]/"age.archive";download_archive("linux-x64",archive)
    age,_=extract_tools("linux-x64",archive,p["tools"]);check_age(age,PIN["linux-x64"][4])
    download_tool("minisign",p["tools"])
    key=env.get("PIXH_UPDATER_PUBLIC_KEY","").strip().encode("ascii")
    _,fingerprint=_public_key(key)
    require(fingerprint==env["PIXH_UPDATER_KEY_FINGERPRINT"],"reset-independent-key")
    put(p["tools"]/"updater-public.key",key)
    put(p["baseline"],canonical(pinned_baseline()))


def collect_proof(env):
    token=env.pop("PIXH_RESET_COLLECT_READ_TOKEN","")
    p,plan=scope(env);api=ActionsRead(token)
    # Independently authenticate the original candidate selection again.
    raw,_=inspect(api,plan,datetime.now(timezone.utc))
    require(sha(raw)==env["PIXH_RESET_SELECTION_SHA256"],"reset-independent-candidate-selection")
    baseline=live_baseline(ResetRead(token,plan),pinned_baseline())
    require(baseline["baselineSha256"]==plan["baselineSha256"],"reset-independent-baseline")
    env_record,collection,a=signer_run(api,env,plan)
    p["incoming"].mkdir(mode=0o700)
    with tempfile.TemporaryDirectory(prefix=".pixh-reset-signed-proof-",dir=p["temp"]) as tmp:
        z=Path(tmp).resolve()/"signed.zip"
        api.archive(a["id"],z,a["size"],a["sha256"],max_archive=MAX_RESET_SIGNED_ARCHIVE)
        require(digest(z,MAX_RESET_SIGNED_ARCHIVE)==(a["size"],a["sha256"]),"reset-independent-archive")
        cipher=p["incoming"]/env_record["ciphertext"]
        unpack_ciphertext(z,cipher,env_record,max_cipher=MAX_RESET_SIGNED_CIPHER)
        require(digest(cipher,MAX_RESET_SIGNED_CIPHER)==(env_record["ciphertextBytes"],env_record["ciphertextSha256"]),
                "reset-independent-ciphertext")
    again,again_env=inspect(api,plan,datetime.now(timezone.utc))
    require(again==raw and signer_run(api,env,plan)==(env_record,collection,a),"reset-independent-control-plane")
    put(p["incoming"]/"selection.json",raw)
    put(p["incoming"]/"collection.json",canonical(collection))
    put(p["incoming"]/"envelope.json",canonical(env_record))


def decrypt(env):
    identity=env.pop("PIXH_PUBLISH_AGE_IDENTITY","")
    require(type(identity) is str and IDENTITY.fullmatch(identity),"reset-independent-custody-identity")
    try:
        p,plan=scope(env)
        _,e=read_canonical(p["incoming"]/"envelope.json",8192)
        cipher=p["incoming"]/"pixh-reset-v1.0.1-signed.age";age=p["tools"]/"age"
        require(e["signedSetSha256"]==env["PIXH_RESET_SIGNED_SET_SHA256"]
                and e["recipientSha256"]==env["PIXH_PUBLISH_RECIPIENT_SHA256"]
                and digest(cipher,MAX_RESET_SIGNED_CIPHER)==(e["ciphertextBytes"],e["ciphertextSha256"]),
                "reset-independent-decrypt-binding")
        before=check_age(age,PIN["linux-x64"][4]);inspect_ciphertext(p["tools"]/"age-inspect",PIN["linux-x64"][5],cipher)
        require(not os.path.lexists(p["decrypted"]),"reset-independent-decrypt-existing")
        with tempfile.TemporaryDirectory(prefix=".pixh-reset-proof-decrypt-",dir=p["temp"]) as tmp:
            work=Path(tmp).resolve();archive=work/"payload.zip"
            result=subprocess.run([str(age),"-d","-i","-","-o",str(archive),str(cipher)],
                       cwd=work,env=age_env(),input=(identity+"\n").encode("ascii"),
                       stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,check=False,timeout=120)
            identity=""
            require(result.returncode==0 and digest(age,MAX_TARGET)==before
                    and digest(cipher,MAX_RESET_SIGNED_CIPHER)==(e["ciphertextBytes"],e["ciphertextSha256"]),
                    "reset-independent-decrypt-failed")
            dest=work/"verified";dest.mkdir(mode=0o700)
            expected={"signed-set.json","SHA256SUMS.txt"}
            for t in RUNNERS:
                name=f"Pixh-{VERSION}-{t}.{ARTIFACT_EXTENSIONS[t]}"
                expected.update(t+"/"+n for n in (name,name+".sig",t+".receipt.json",t+".handoff.json",t+".signed.json"))
            unpack_exact(archive,expected,dest,MAX_SIGNED,max_members=22)
            require(sha(read_small(dest/"signed-set.json",MAX_PLAN))==e["signedSetSha256"]
                    and sha(read_small(dest/"SHA256SUMS.txt",4096))==e["checksumSha256"],
                    "reset-independent-decrypted-proof-digest")
            require(not os.path.lexists(p["decrypted"]),"reset-independent-decrypt-race")
            dest.rename(p["decrypted"])
        # Manifest/checksum authorities live outside the target-only intake.
        root=p["decrypted"];intake=root/"targets";intake.mkdir(mode=0o700)
        for t in RUNNERS:(root/t).rename(intake/t)
    finally:
        identity=""


def verify(env):
    p,plan=scope(env);incoming=p["incoming"];root=p["decrypted"]
    collection=read_small(incoming/"collection.json",4096)
    result=verify_final_set(approved_signed_set=root/"signed-set.json",
        expected_signed_set_sha=env["PIXH_RESET_SIGNED_SET_SHA256"],checksum_file=root/"SHA256SUMS.txt",
        intake=root/"targets",selection_path=incoming/"selection.json",expected_selection_sha=env["PIXH_RESET_SELECTION_SHA256"],
        baseline_path=p["baseline"],expected_baseline_sha=plan["baselineSha256"],
        collection_receipt_path=incoming/"collection.json",expected_collection_sha=sha(collection),source_root=ROOT,
        signer_sha256=TAURI_EXE,public_key=p["tools"]/"updater-public.key",key_fingerprint=env["PIXH_UPDATER_KEY_FINGERPRINT"],
        verifier=p["tools"]/"minisign",verifier_sha256=MINISIGN_EXE)
    _,envelope=read_canonical(incoming/"envelope.json",8192)
    require(result["publicationAuthorized"] is False
            and result["checksumSha256"]==envelope["checksumSha256"]
            and result["signedSetSha256"]==envelope["signedSetSha256"]==env["PIXH_RESET_SIGNED_SET_SHA256"]
            and envelope["selectionSha256"]==env["PIXH_RESET_SELECTION_SHA256"]
            and envelope["collectionReceiptSha256"]==sha(collection),
            "reset-independent-proof-authorization")
    receipt={**result,"sourceCommit":plan["sourceCommit"],"sourceTree":plan["sourceTree"],
             "candidateRunId":plan["runId"],"selectionSha256":env["PIXH_RESET_SELECTION_SHA256"],
             "baselineSha256":plan["baselineSha256"],"collectionReceiptSha256":sha(collection),
             "signerRunId":env["PIXH_RESET_SIGNER_RUN_ID"],"signerJobId":env["PIXH_RESET_SIGNER_JOB_ID"],
             "signedArtifactId":env["PIXH_RESET_SIGNED_ARTIFACT_ID"],"signedCiphertextSha256":envelope["ciphertextSha256"],
             "proofRunId":env["GITHUB_RUN_ID"],"proofCommit":env["PIXH_RESET_PROOF_COMMIT"],
             "backupBindings":[{"tag":r["tag"],"archiveSha256":r["backupArchiveSha256"],
                                "manifestSha256":r["backupManifestSha256"]} for r in pinned_baseline()["releases"]],
             "publicationAuthorized":False}
    print("PIXH_RESET_INDEPENDENT_PROOF_V1 "+canonical(receipt).decode("ascii").rstrip("\n"),flush=True)


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode",choices=("setup","collect","decrypt","verify"))
    args=parser.parse_args()
    try:{"setup":setup,"collect":collect_proof,"decrypt":decrypt,"verify":verify}[args.mode](os.environ)
    except Exception:
        print("Independent reset signed proof refused.",file=sys.stderr);return 1
    return 0


if __name__=="__main__":sys.exit(main())
