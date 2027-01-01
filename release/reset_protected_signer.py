"""Protected fresh-reset signer only; no publication/deletion authority.

Manual separately reviewed workflow. Each invocation receives only the
credential needed by that mode. Never enable a signing step until the exact
candidate selection, workflow/source custody and protected environment have
been verified by the owner. The CLI has no release mutation mode.
"""
from __future__ import annotations

import argparse
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from datetime import datetime, timezone

from private_candidate import ROOT, command
from reset_candidate_policy import (REPO,REPO_ID,OWNER,OWNER_ID,INTENT,VERSION,
    pinned_baseline,live_baseline,canonical,sha,matches,SHA,OID,ID,require,no_secret_env)
from reset_candidate_collect import validate_plan,collect
from reset_candidate_preflight import ResetRead
from actions_ciphertext_intake import ActionsRead,strict_json
from reset_candidate_selection import validate_envelope,AGE_PINS
from reset_signing_proof import (read_selection,load_authority,source_identity,verify_target,
    producer_context,verify_unsigned_intake,verify_signed_intake,expected_signed_receipt,
    read_canonical,verify_final_set,backup_bindings,INTAKE_SCHEMA)
from reset_encrypted_target import make_handoff
from target_policy import RUNNERS,ARTIFACT_EXTENSIONS
from hosted_protected_signer import TAURI_EXE,MINISIGN_EXE,download_tool,prepare_public_policy
from hosted_encrypted_target import PIN,download_archive,extract_tools,inspect_ciphertext
from encrypted_handoff import (IDENTITY_ENV,IDENTITY,AGE_VERSION,MAX_TARGET,EXTRA_CIPHER,
    MAX_SIGNED,age_env,check_age,unpack_exact,encrypt_files)
from sign_verified_candidate import (digest,read_small,MAX_RECEIPT,MAX_SIGNATURE,
    _sign_validated_candidate,secret_free_verifier_environment,take_signer_secrets,KEY,PASSWORD)
from signing_handoff import owned_directory
from verify_detached_signature import verify_detached_signature

WORKFLOW="Pixh fresh reset signing proof"
WORKFLOW_PATH=".github/workflows/reset-v101-signing.yml"
COLLECTION_MARKER="PIXH_RESET_SIGNER_COLLECTION_V1 "
SIGNED_MARKER="PIXH_RESET_SIGNED_CIPHERTEXT_V1 "
ARTIFACT_MARKER="PIXH_RESET_SIGNED_ARTIFACT_V1 "
MAX_PLAN=32*1024


def scoped_env(env,mode):
    allowed={"collect":{"PIXH_RESET_COLLECT_READ_TOKEN"},"decrypt":{IDENTITY_ENV},
             "sign":{KEY,PASSWORD}}.get(mode,set())
    # Filter allowed values only for the no-secret *check*, not for child env.
    # The corresponding one-shot mode subsequently pops or consumes them.
    no_secret_env({k:v for k,v in env.items() if k not in allowed})
    require(env.get("GITHUB_ACTIONS")=="true" and env.get("CI")=="true"
            and env.get("RUNNER_ENVIRONMENT")=="github-hosted" and env.get("RUNNER_OS")=="Linux"
            and env.get("RUNNER_ARCH")=="X64" and env.get("GITHUB_REPOSITORY")==REPO
            and env.get("GITHUB_REPOSITORY_ID")==str(REPO_ID)
            and env.get("GITHUB_EVENT_NAME")=="workflow_dispatch" and env.get("GITHUB_REF")=="refs/heads/main"
            and env.get("GITHUB_WORKFLOW")==WORKFLOW
            and env.get("GITHUB_WORKFLOW_REF")==REPO+"/"+WORKFLOW_PATH+"@refs/heads/main"
            and env.get("GITHUB_JOB")=="sign" and env.get("GITHUB_RUN_ATTEMPT")=="1"
            and matches(ID,env.get("GITHUB_RUN_ID"))
            and env.get("GITHUB_ACTOR")==OWNER and env.get("GITHUB_ACTOR_ID")==str(OWNER_ID)
            and env.get("GITHUB_TRIGGERING_ACTOR")==OWNER
            and env.get("PIXH_RESET_SIGNING_INTENT")==INTENT and env.get("PIXH_SIGNING_READY")=="true"
            and env.get("PIXH_RESET_SIGN_AFTER_APPROVAL")=="true"
            and env.get("PIXH_RESET_SIGNING_ENVIRONMENT")=="pixh-production-signing"
            and matches(OID,env.get("PIXH_RESET_SIGNER_COMMIT"))
            and env.get("PIXH_RESET_SIGNER_COMMIT")==env.get("GITHUB_SHA")==env.get("GITHUB_WORKFLOW_SHA")
            and all(matches(SHA,env.get(k)) for k in ("PIXH_RESET_COLLECT_PLAN_SHA256",
                      "PIXH_RESET_SELECTION_SHA256","PIXH_PUBLISH_RECIPIENT_SHA256","PIXH_UPDATER_KEY_FINGERPRINT")),
            "reset-protected-signer-scope")


def paths(env):
    temp=Path(env["RUNNER_TEMP"]).resolve(strict=True);owned_directory(temp)
    return {"temp":temp,"plan":temp/"pixh-reset-collect-plan.json","baseline":temp/"pixh-reset-baseline.json",
            "tools":temp/"pixh-reset-signing-tools","collection":temp/"pixh-reset-collected",
            "intake":temp/"pixh-reset-decrypted","final":temp/"pixh-reset-signed-ciphertext"}


def scope(env,mode,root=ROOT):
    scoped_env(env,mode)
    p=paths(env)
    plan=validate_plan(read_small(p["plan"],MAX_PLAN),env["PIXH_RESET_COLLECT_PLAN_SHA256"])
    require(plan["recipientSha256"]!=env["PIXH_PUBLISH_RECIPIENT_SHA256"],"reset-signer-recipient-separation")
    event=strict_json(read_small(Path(env["GITHUB_EVENT_PATH"]),256*1024))
    inputs=event.get("inputs",{})
    require(type(inputs) is dict and set(inputs)=={"intent","plan_b64","plan_sha256","selection_sha256",
                       "signer_commit","publish_recipient_sha256","updater_key_fingerprint","approve_sign"}
            and inputs["intent"]==INTENT and inputs["plan_sha256"]==env["PIXH_RESET_COLLECT_PLAN_SHA256"]
            and inputs["selection_sha256"]==env["PIXH_RESET_SELECTION_SHA256"]
            and inputs["signer_commit"]==env["PIXH_RESET_SIGNER_COMMIT"]
            and inputs["publish_recipient_sha256"]==env["PIXH_PUBLISH_RECIPIENT_SHA256"]
            and inputs["updater_key_fingerprint"]==env["PIXH_UPDATER_KEY_FINGERPRINT"]
            and inputs["approve_sign"] in (True,"true"),"reset-signer-dispatch")
    # Independently reviewed signer workflow may run after main advanced, but
    # the executed helper checkout is exact producer source. Require identical
    # workflow blob at both immutable commits and proved ancestor.
    source_identity(Path(root),plan)
    signer_commit=env["PIXH_RESET_SIGNER_COMMIT"]
    command("git","merge-base","--is-ancestor",plan["sourceCommit"],signer_commit,cwd=root)
    old=command("git","show",plan["sourceCommit"]+":"+WORKFLOW_PATH,cwd=root)
    new=command("git","show",signer_commit+":"+WORKFLOW_PATH,cwd=root)
    require(old==new and read_small(Path(root)/WORKFLOW_PATH,64*1024)==old,
            "reset-signer-workflow-blob")
    return p,plan


def put(path,raw):
    with path.open("xb") as f:f.write(raw)
    require(read_small(path,256*1024)==raw,"reset-signer-write")


def authority(env,p,plan):
    selection=p["collection"]/"trusted/selection.json"
    receipt=p["collection"]/"trusted/receipt.json"
    expected_receipt=canonical({"schema":"pixh-reset-ciphertext-collection-v1",
        "selectionSha256":env["PIXH_RESET_SELECTION_SHA256"],"planSha256":env["PIXH_RESET_COLLECT_PLAN_SHA256"],
        "ciphertextCount":4,"ciphertextBytesVerified":True,"decrypted":False,"signed":False,"publicationAuthorized":False})
    require(read_small(receipt,4096)==expected_receipt,"reset-signer-collection-receipt")
    return {"intake":p["intake"],"selection_path":selection,
            "expected_selection_sha":env["PIXH_RESET_SELECTION_SHA256"],
            "baseline_path":p["baseline"],"expected_baseline_sha":plan["baselineSha256"],
            "collection_receipt_path":receipt,"expected_collection_sha":sha(expected_receipt),
            "source_root":ROOT}


def setup(env):
    p,plan=scope(env,"setup")
    p["tools"].mkdir(mode=0o700);p["intake"].mkdir(mode=0o700)
    put(p["baseline"],canonical(pinned_baseline()))
    # Only public key and separate outward public recipient enter setup.
    prepare_public_policy({**env,"PIXH_CI_RECIPIENT_SHA256":plan["recipientSha256"]},p["tools"])
    archive=p["tools"]/"age.archive"
    download_archive("linux-x64",archive)
    age,_=extract_tools("linux-x64",archive,p["tools"])
    check_age(age,PIN["linux-x64"][4])
    download_tool("cargo-tauri",p["tools"]);download_tool("minisign",p["tools"])
    print("PIXH_RESET_SIGNER_TOOLS_PINNED_V1",flush=True)


def collect_ciphertexts(env):
    token=env.pop("PIXH_RESET_COLLECT_READ_TOKEN","")
    p,plan=scope(env,"collect")
    # Read old releases exactly; no permission to delete or replace them.
    old=live_baseline(ResetRead(token,plan),pinned_baseline())
    require(old["baselineSha256"]==plan["baselineSha256"],"reset-signer-old-baseline")
    result=collect(ActionsRead(token),plan,env["PIXH_RESET_SELECTION_SHA256"],p["collection"])
    require(result["publicationAuthorized"] is False,"reset-signer-collector-authorization")
    print(COLLECTION_MARKER+canonical(result).decode("ascii").rstrip("\n"),flush=True)


def decrypt(env,target):
    identity=env.pop(IDENTITY_ENV,"")
    require(type(identity) is str and IDENTITY.fullmatch(identity),"reset-signer-decrypt-identity")
    try:
        p,plan=scope(env,"decrypt")
        args=authority(env,p,plan)
        selected=read_selection(args["selection_path"],args["expected_selection_sha"])
        row=next(r for r in selected["targets"] if r["target"]==target)
        _,envelope=read_canonical(p["collection"]/"trusted"/(target+".envelope.json"),8192)
        ctx=producer_context(selected,row)
        validate_envelope(envelope,ctx,target,int(row["runAttempt"]))
        require(sha(canonical(envelope))==row["envelopeSha256"],"reset-signer-decrypt-envelope")
        cipher=p["collection"]/"ciphertext"/(target+".age");destination=p["intake"]/target
        owned_directory(destination.parent)
        require(not os.path.lexists(destination) and digest(cipher,MAX_TARGET+EXTRA_CIPHER)==
                (row["ciphertextBytes"],row["ciphertextSha256"]),"reset-signer-decrypt-bytes")
        age=p["tools"]/"age";before=check_age(age,PIN["linux-x64"][4])
        inspect_ciphertext(p["tools"]/"age-inspect",PIN["linux-x64"][5],cipher)
        with tempfile.TemporaryDirectory(prefix=".pixh-reset-decrypt-",dir=p["temp"]) as tmp:
            work=Path(tmp).resolve();archive=work/"payload.zip"
            result=subprocess.run([str(age),"-d","-i","-","-o",str(archive),str(cipher)],
                cwd=work,env=age_env(),input=(identity+"\n").encode("ascii"),
                stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,check=False,timeout=120)
            identity=""
            require(result.returncode==0 and digest(age,MAX_TARGET)==before
                    and digest(cipher,MAX_TARGET+EXTRA_CIPHER)==
                    (row["ciphertextBytes"],row["ciphertextSha256"]),"reset-signer-decrypt-failed")
            directory=work/target;directory.mkdir(mode=0o700)
            name=envelope["asset"]
            unpack_exact(archive,{name,target+".receipt.json",target+".handoff.json"},directory,MAX_TARGET)
            verified=verify_target(work,source_identity(ROOT,selected),selected,row,signed=False)
            require(verified["handoffAuthorization"] is False and not os.path.lexists(destination),
                    "reset-signer-decrypt-stage")
            directory.rename(destination)
        print("PIXH_RESET_DECRYPTED_TARGET_V1 "+target,flush=True)
    finally:
        identity=""


def unsigned(env):
    p,plan=scope(env,"unsigned")
    verified=verify_unsigned_intake(**authority(env,p,plan))
    put(p["temp"]/"pixh-reset-unsigned-proof.json",canonical(verified))
    print("PIXH_RESET_UNSIGNED_PROOF_V1 "+sha(canonical(verified)),flush=True)


def signer_tools(env,p):
    return {"signer_sha256":TAURI_EXE,"public_key":p["tools"]/"updater-public.key",
            "key_fingerprint":env["PIXH_UPDATER_KEY_FINGERPRINT"],
            "verifier":p["tools"]/"minisign","verifier_sha256":MINISIGN_EXE}


def sign_one(env,target):
    # Remove every signing variable before source/checkout or crypto-tool
    # subprocesses. Only the shared primitive's dedicated signer child receives
    # the extracted one-shot key; never put it back into ambient environment.
    secrets=take_signer_secrets()
    try:
        return _sign_one_owned(env,target,secrets)
    finally:
        secrets.clear()


def _sign_one_owned(env,target,secrets):
    p,plan=scope(env,"sign")
    args=authority(env,p,plan);tools=signer_tools(env,p)
    selected=read_selection(args["selection_path"],args["expected_selection_sha"])
    rows=selected["targets"];by_target={row["target"]:row for row in rows};row=by_target[target]
    index=[r["target"] for r in rows].index(target)
    directory=p["intake"]/target
    name=f"Pixh-{VERSION}-{target}.{ARTIFACT_EXTENSIONS[target]}"
    stage=directory/(target+".receipt.json");asset=directory/name
    # The existing one-shot primitive pops signing key/password before this
    # callback or any child process. Validate every target again, including
    # exact cryptographically verified already-signed sorted prefix.
    def validate(path,platform,source,version):
        require(path==stage and platform==target and source==plan["sourceCommit"] and version==VERSION,
                "reset-signer-stage-scope")
        actual,baseline,collection,identity=load_authority(args["selection_path"],args["expected_selection_sha"],
            args["baseline_path"],args["expected_baseline_sha"],args["collection_receipt_path"],
            args["expected_collection_sha"],ROOT,p["intake"])
        require(actual==selected and {q.name for q in p["intake"].iterdir()}==set(RUNNERS),
                "reset-signer-selection-changed")
        current=None;records=[]
        for i,r in enumerate(rows):
            h=verify_target(p["intake"],identity,selected,r,signed=i<index)
            records.append(h)
            if i<index:
                d=p["intake"]/r["target"];sig=d/(h["asset"]+".sig")
                sig_size,sig_sha=digest(sig,MAX_SIGNATURE)
                with secret_free_verifier_environment():
                    proof=verify_detached_signature(asset=d/h["asset"],signature=sig,
                        public_key=tools["public_key"],verifier=tools["verifier"],
                        expected_basename=h["asset"],expected_asset_sha256=h["assetSha256"],
                        expected_key_fingerprint=tools["key_fingerprint"],expected_verifier_sha256=MINISIGN_EXE,version=VERSION)
                expect=expected_signed_receipt(selected=selected,row=r,handoff=h,
                   selection_sha=args["expected_selection_sha"],collection_sha=args["expected_collection_sha"],
                   signer_sha=TAURI_EXE,key_fingerprint=tools["key_fingerprint"],verifier_sha=MINISIGN_EXE,
                   signature_bytes=sig_size,signature_sha=sig_sha,proof=proof)
                require(read_small(d/(r["target"]+".signed.json"),MAX_RECEIPT)==canonical(expect),
                        "reset-signer-prefix-proof")
            elif i==index:current=h
        # Verify byte-exact prior unsigned aggregate is the one independently
        # approved/recorded immediately before any signing key was injected.
        proof=read_small(p["temp"]/"pixh-reset-unsigned-proof.json",256*1024)
        expected={"schema":INTAKE_SCHEMA,"selectionSha256":args["expected_selection_sha"],
                  "collectionReceiptSha256":args["expected_collection_sha"],"collectionPlanSha256":collection["planSha256"],
                  "baselineSha256":args["expected_baseline_sha"],"backupBindings":backup_bindings(baseline),
                  **{k:selected[k] for k in ("sourceCommit","sourceTree","overlaySha256","runId","intent",
                                            "version","recipientSha256","features")},
                  "targets":records,"installedReceiptsBound":True,"backupBytesVerifiedHere":False,
                  "signatureVerificationPerformedHere":False,"publicationAuthorized":False}
        require(proof==canonical(expected),"reset-signer-unsigned-proof")
        return producer_context(selected,row),name,(row["assetBytes"],row["assetSha256"]),row["stageReceiptSha256"]
    low=_sign_validated_candidate(asset=asset,receipt_path=stage,platform=target,
         expected_source=plan["sourceCommit"],signer=p["tools"]/"cargo-tauri",
         **tools,version=VERSION,stage_validator=validate,signer_secrets=secrets)
    handoff=strict_json(read_small(directory/(target+".handoff.json"),MAX_RECEIPT))
    require(sha(canonical(handoff))==row["handoffSha256"],"reset-signer-handoff-changed")
    receipt=expected_signed_receipt(selected=selected,row=row,handoff=handoff,
          selection_sha=args["expected_selection_sha"],collection_sha=args["expected_collection_sha"],
          signer_sha=TAURI_EXE,key_fingerprint=tools["key_fingerprint"],verifier_sha=MINISIGN_EXE,
          signature_bytes=low["signatureBytes"],signature_sha=low["signatureSha256"],proof=low["verification"])
    put(directory/(target+".signed.json"),canonical(receipt))
    print("PIXH_RESET_SIGNED_TARGET_V1 "+target,flush=True)


def final_encrypt(env):
    p,plan=scope(env,"final");args=authority(env,p,plan);tools=signer_tools(env,p)
    raw,sums=verify_signed_intake(**args,**tools)
    signed_manifest=p["temp"]/"pixh-reset-signed-set.json";checksum=p["temp"]/"SHA256SUMS.txt"
    put(signed_manifest,raw);put(checksum,sums)
    # Independent final local readback including exact manifest+checksum raw bytes.
    verify_final_set(approved_signed_set=signed_manifest,expected_signed_set_sha=sha(raw),
                     checksum_file=checksum,**args,**tools)
    manifest=strict_json(raw)
    files={"signed-set.json":signed_manifest,"SHA256SUMS.txt":checksum}
    for row in manifest["targets"]:
        t,name=row["target"],row["asset"]
        for member in (name,name+".sig",t+".receipt.json",t+".handoff.json",t+".signed.json"):
            files[t+"/"+member]=p["intake"]/t/member
    require(len(files)==22,"reset-signer-final-members")
    p["final"].mkdir(mode=0o700);cipher=p["final"]/"pixh-reset-v1.0.1-signed.age"
    recipient=read_small(p["tools"]/"publish-recipient",8192).decode("ascii").rstrip("\n")
    size,digest_hex=encrypt_files(files=files,ciphertext=cipher,recipient=recipient,
         recipient_sha256=env["PIXH_PUBLISH_RECIPIENT_SHA256"],age=p["tools"]/"age",
         age_sha256=PIN["linux-x64"][4],limit=MAX_SIGNED,max_members=22)
    inspect_ciphertext(p["tools"]/"age-inspect",PIN["linux-x64"][5],cipher)
    verify_final_set(approved_signed_set=signed_manifest,expected_signed_set_sha=sha(raw),
                     checksum_file=checksum,**args,**tools)
    envelope={"schema":"pixh-reset-signed-ciphertext-v1","intent":INTENT,"version":VERSION,
       "sourceCommit":plan["sourceCommit"],"sourceTree":plan["sourceTree"],"candidateRunId":plan["runId"],
       "selectionSha256":args["expected_selection_sha"],"collectionReceiptSha256":args["expected_collection_sha"],
       "baselineSha256":plan["baselineSha256"],"signedSetSha256":sha(raw),"checksumSha256":sha(sums),
       "signerCommit":env["PIXH_RESET_SIGNER_COMMIT"],"signerRunId":env["GITHUB_RUN_ID"],"signerRunAttempt":"1",
       "recipientSha256":env["PIXH_PUBLISH_RECIPIENT_SHA256"],"ageVersion":AGE_VERSION,
       "ageSha256":PIN["linux-x64"][4],"ciphertext":cipher.name,"ciphertextBytes":size,"ciphertextSha256":digest_hex,
       "publicationAuthorized":False}
    put(p["temp"]/"pixh-reset-signed-envelope.json",canonical(envelope))
    print(SIGNED_MARKER+canonical(envelope).decode("ascii").rstrip("\n"),flush=True)


def record(env):
    p,plan=scope(env,"record");args=authority(env,p,plan)
    raw,e=read_canonical(p["temp"]/"pixh-reset-signed-envelope.json",8192)
    cipher=p["final"]/"pixh-reset-v1.0.1-signed.age"
    name=f"pixh-reset-signed-encrypted-v{VERSION}-{env['GITHUB_RUN_ID']}-1"
    aid=env.get("PIXH_ARTIFACT_ID","");hexdigest=env.get("PIXH_ARTIFACT_DIGEST","").removeprefix("sha256:")
    require(e["schema"]=="pixh-reset-signed-ciphertext-v1" and e["selectionSha256"]==args["expected_selection_sha"]
            and e["collectionReceiptSha256"]==args["expected_collection_sha"] and e["baselineSha256"]==plan["baselineSha256"]
            and e["sourceCommit"]==plan["sourceCommit"] and e["sourceTree"]==plan["sourceTree"]
            and e["signerCommit"]==env["PIXH_RESET_SIGNER_COMMIT"] and e["signerRunId"]==env["GITHUB_RUN_ID"]
            and e["recipientSha256"]==env["PIXH_PUBLISH_RECIPIENT_SHA256"] and e["publicationAuthorized"] is False
            and digest(cipher,MAX_SIGNED+EXTRA_CIPHER)==(e["ciphertextBytes"],e["ciphertextSha256"])
            and e["signedSetSha256"]==sha(read_small(p["temp"]/"pixh-reset-signed-set.json",MAX_PLAN))
            and e["checksumSha256"]==sha(read_small(p["temp"]/"SHA256SUMS.txt",4096))
            and matches(ID,aid) and matches(SHA,hexdigest) and env.get("PIXH_ARTIFACT_NAME")==name,
            "reset-signer-final-artifact")
    marker={"schema":"pixh-reset-signed-artifact-v1","signerRunId":env["GITHUB_RUN_ID"],
            "signerRunAttempt":"1","artifactName":name,"artifactId":int(aid),"artifactSha256":hexdigest,
            "envelopeSha256":sha(raw),"signedSetSha256":e["signedSetSha256"],
            "selectionSha256":e["selectionSha256"],"publicationAuthorized":False}
    print(ARTIFACT_MARKER+canonical(marker).decode("ascii").rstrip("\n"),flush=True)


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode",choices=("setup","collect","decrypt","unsigned","sign","final","record"))
    parser.add_argument("--target",choices=RUNNERS)
    args=parser.parse_args()
    try:
        require((args.mode in ("decrypt","sign"))==bool(args.target),"reset-signer-mode")
        if args.mode in ("decrypt","sign"):
            (decrypt if args.mode=="decrypt" else sign_one)(os.environ,args.target)
        else:
            {"setup":setup,"collect":collect_ciphertexts,"unsigned":unsigned,"final":final_encrypt,"record":record}[args.mode](os.environ)
    except Exception:
        print("Protected reset signer refused; no positive proof.",file=sys.stderr)
        return 1
    return 0


if __name__=="__main__":
    sys.exit(main())
