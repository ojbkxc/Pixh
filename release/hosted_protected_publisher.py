"""Protected same-run publisher preparation; never writes to GitHub."""
from __future__ import annotations
import argparse
import hashlib
import os
from pathlib import Path
import subprocess
import sys

import actions_ciphertext_intake as actions
from encrypted_handoff import check_age, strict_json
from hosted_protected_signer import (PIN, TAURI_EXE, MINISIGN_EXE, prepare_public_policy,
                                     download_archive, extract_tools, download_tool,
                                     inspect_ciphertext)
from publisher_actions_intake import collect_signed
from publisher_intake import (decrypt_signed_candidate, SIGNED_CIPHER, SIGNED_MANIFEST,
                              PUBLISH_IDENTITY, INTAKE_IDENTITY, require)
from publisher_rollback import (capture_fresh_rollback,verify_fresh_rollback,
                                OLD_RELEASE_METADATA_SHA256,old_preflight)
from replacement_preflight import BACKUP_ARCHIVE,BACKUP_MANIFEST,NoRedirect
from replacement_plan import _plan_from_verified
from sign_verified_candidate import read_small
from signing_handoff import canonical,owned_directory,verify_signed_intake
import urllib.request


def require_publication_job(env,inputs):
    require(env.get("GITHUB_JOB") in ("publish","execute_publication"),"publisher-job-identity")
    if env.get("GITHUB_JOB")=="execute_publication":
        require(env.get("PIXH_EXECUTE_PUBLICATION")=="true"
                and env.get("PIXH_PUBLISH_READY")=="true"
                and env.get("GITHUB_ACTOR")=="ojbkxc"
                and env.get("GITHUB_ACTOR_ID")=="48278853"
                and env.get("GITHUB_TRIGGERING_ACTOR")=="ojbkxc"
                and env.get("GITHUB_RUN_ATTEMPT")=="1"
                and inputs.get("execute_publication") in ("true",True),"publisher-execution-owner-approval")
    else:
        require("PIXH_EXECUTE_PUBLICATION" not in env and "PIXH_PUBLISH_READY" not in env,
                "publisher-proof-only-context")


def context(env,mode):
    allowed={"collect":{"PIXH_ACTIONS_READ_TOKEN"},"decrypt":{PUBLISH_IDENTITY},
             "rollback-plan":{"GH_TOKEN"},"setup":set(),"inspect":set()}[mode]
    restricted={"PIXH_ACTIONS_READ_TOKEN",PUBLISH_IDENTITY,INTAKE_IDENTITY,"GH_TOKEN","GITHUB_TOKEN",
                "PIXH_PUBLICATION_WRITE_TOKEN"}
    require(not any(k.upper().startswith("TAURI_SIGNING_") or
                    (k.upper() in restricted and k.upper() not in allowed) for k in env),
            "publisher-secret-scope")
    require(env.get("GITHUB_ACTIONS")=="true" and env.get("CI")=="true"
            and env.get("RUNNER_ENVIRONMENT")=="github-hosted"
            and env.get("RUNNER_OS")=="Linux" and env.get("RUNNER_ARCH")=="X64"
            and env.get("GITHUB_REPOSITORY")=="ojbkxc/Pixh"
            and env.get("GITHUB_REPOSITORY_ID")==str(actions.REPOSITORY_ID)
            and env.get("GITHUB_EVENT_NAME")=="workflow_dispatch"
            and env.get("GITHUB_REF")=="refs/heads/main"
            and env.get("GITHUB_WORKFLOW")==actions.WORKFLOW
            and env.get("GITHUB_WORKFLOW_REF")=="ojbkxc/Pixh/.github/workflows/release.yml@refs/heads/main"
            and env.get("GITHUB_JOB") in ("publish","execute_publication")
            and env.get("PIXH_PREPARE_PUBLICATION")=="true"
            and env.get("PIXH_SIGN_AFTER_ENCRYPTION")=="true"
            and env.get("PIXH_SIGNING_INTENT")==actions.INTENT
            and env.get("GITHUB_SHA")==env.get("GITHUB_WORKFLOW_SHA")==env.get("PIXH_EXPECTED_SOURCE"),
            "publisher-hosted-context")
    source,tree=env.get("PIXH_EXPECTED_SOURCE",""),env.get("PIXH_EXPECTED_TREE","")
    rid,attempt=env.get("GITHUB_RUN_ID",""),env.get("GITHUB_RUN_ATTEMPT","")
    require(actions.OID.fullmatch(source) and actions.OID.fullmatch(tree)
            and actions.ID.fullmatch(rid) and actions.ID.fullmatch(attempt),"publisher-source-id")
    workspace=Path(env["GITHUB_WORKSPACE"]).resolve(strict=True)
    temp=Path(env["RUNNER_TEMP"]).resolve(strict=True)
    event=Path(env["GITHUB_EVENT_PATH"])
    require(event.is_file() and event.stat().st_size<=actions.MAX_CONTROL,"publisher-event-size")
    inputs=strict_json(event.read_bytes()).get("inputs",{})
    require(type(inputs) is dict and inputs.get("intent")==actions.INTENT
            and inputs.get("source_commit")==source and inputs.get("tag")=="v1.0.1"
            and inputs.get("targets")=="all" and inputs.get("prepare_publication") in ("true",True)
            and inputs.get("sign_after_encryption") in ("true",True),"publisher-dispatch")
    require_publication_job(env,inputs)
    git_env={"PATH":env.get("PATH",""),"GIT_CONFIG_NOSYSTEM":"1","GIT_CONFIG_GLOBAL":"/dev/null","LC_ALL":"C"}
    def git(*argv):
        return subprocess.run(["git","-c","core.fsmonitor=false","-C",str(workspace),*argv],
                    env=git_env,check=True,stdout=subprocess.PIPE,stderr=subprocess.DEVNULL,
                    timeout=20).stdout.decode("ascii")
    require(git("rev-parse","HEAD","HEAD^{tree}").split()==[source,tree]
            and not git("status","--porcelain","--untracked-files=no"),"publisher-checkout")
    overlay=workspace/"apps/desktop/src-tauri/tauri.model-runtime-overlay.json"
    _,sha=actions.file_digest(overlay)
    return {"sourceCommit":source,"sourceTree":tree,"runId":rid,"runAttempt":attempt,"overlaySha256":sha},temp


def write_exact(path,raw):
    with path.open("xb") as out:
        out.write(raw)
    require(read_small(path,256*1024)==raw,"publisher-local-write-readback")


def trusted_local(temp,ctx):
    incoming=temp/"pixh-publisher-intake"
    raw=read_small(incoming/"intake.json",256*1024)
    receipt=strict_json(raw)
    envelope=strict_json(read_small(incoming/"signed-envelope.json",8192))
    require(receipt.get("schema")=="pixh-publisher-actions-intake-v1"
            and all(receipt.get(k)==v and envelope.get(k)==v for k,v in ctx.items())
            and receipt.get("envelopeSha256")==hashlib.sha256(canonical(envelope)).hexdigest()
            and receipt.get("signedSetSha256")==envelope.get("signedSetSha256")
            and receipt.get("ciphertextSha256")==envelope.get("ciphertextSha256")
            and receipt.get("publicationAuthorized") is False,"publisher-trusted-intake")
    handoff_raw=read_small(incoming/"handoff-digests.json",4096)
    require(receipt.get("handoffDigestsSha256")==hashlib.sha256(handoff_raw).hexdigest(),"publisher-handoff-digest-readback")
    handoffs=strict_json(handoff_raw)
    return incoming,envelope,handoffs


def run(mode,env):
    # Consume Actions read token in process only; it must never reach git/tools.
    token=os.environ.pop("PIXH_ACTIONS_READ_TOKEN","") if mode=="collect" else ""
    ctx,temp=context(env,mode)
    tools=temp/"pixh-publisher-tools"
    if mode=="setup":
        tools.mkdir(mode=0o700)
        prepare_public_policy(env,tools)
        archive=tools/"age.archive"
        download_archive("linux-x64",archive)
        age,_=extract_tools("linux-x64",archive,tools)
        check_age(age,PIN["linux-x64"][4])
        download_tool("minisign",tools)
        print("PIXH_PUBLISHER_TOOLS_PINNED_V1")
        return
    if mode=="collect":
        pins=strict_json(read_small(tools/"age-digests.json",4096))
        result=collect_signed(actions.ActionsRead(token),ctx,pins,env["PIXH_CI_RECIPIENT_SHA256"],
                              env["PIXH_PUBLISH_RECIPIENT_SHA256"],temp/"pixh-publisher-intake")
        print("PIXH_PUBLISHER_CIPHERTEXT_INTAKE_V1 "+canonical(result).decode("ascii").strip())
        return
    incoming,envelope,handoffs=trusted_local(temp,ctx)
    dest=temp/"pixh-publisher-verified"
    if mode=="inspect":
        inspect_ciphertext(tools/"age-inspect",PIN["linux-x64"][5],incoming/SIGNED_CIPHER)
        print("PIXH_PUBLISHER_INCOMING_PQ_VERIFIED_V1")
        return
    if mode=="decrypt":
        result=decrypt_signed_candidate(envelope=envelope,context=ctx,ciphertext=incoming/SIGNED_CIPHER,
            destination=dest,recipient_sha256=env["PIXH_PUBLISH_RECIPIENT_SHA256"],
            encrypt_age_sha256=PIN["linux-x64"][4],intake_recipient_sha256=env["PIXH_CI_RECIPIENT_SHA256"],
            age=tools/"age",age_sha256=PIN["linux-x64"][4],trusted_handoffs=handoffs,
            signer_sha256=TAURI_EXE,public_key=tools/"updater-public.key",
            key_fingerprint=env["PIXH_UPDATER_KEY_FINGERPRINT"],verifier=tools/"minisign",
            verifier_sha256=MINISIGN_EXE)
        print("PIXH_PUBLISHER_DECRYPTED_VERIFIED_V1 "+canonical(result).decode("ascii").strip())
        return
    rollback_root=temp/"pixh-publisher-rollback"
    proof=capture_fresh_rollback(destination=rollback_root,source_commit=ctx["sourceCommit"],
                                 trusted_release_metadata_sha256=OLD_RELEASE_METADATA_SHA256)
    # One more authoritative GET before the read-only plan, then remove token
    # before detached signature verification or any crypto tool execution.
    preflight=old_preflight(ctx["sourceCommit"],Path(env["GITHUB_WORKSPACE"]).resolve(),
                            urllib.request.build_opener(urllib.request.ProxyHandler({}),NoRedirect()))
    os.environ.pop("GH_TOKEN",None)
    raw=read_small(dest/SIGNED_MANIFEST,256*1024)
    verified=verify_signed_intake(root=dest/"targets",trusted_digests=handoffs,
        expected_source=ctx["sourceCommit"],signer_sha256=TAURI_EXE,public_key=tools/"updater-public.key",
        key_fingerprint=env["PIXH_UPDATER_KEY_FINGERPRINT"],verifier=tools/"minisign",
        verifier_sha256=MINISIGN_EXE)
    fresh=verify_fresh_rollback(rollback_root,ctx["sourceCommit"],proof["receiptSha256"],OLD_RELEASE_METADATA_SHA256)
    plan=_plan_from_verified(preflight=preflight,context=ctx,signed_raw=raw,verified_signed=verified,
        trusted_signed_set_sha256=envelope["signedSetSha256"],trusted_handoffs=handoffs,
        backup={"archiveSha256":BACKUP_ARCHIVE,"manifestSha256":BACKUP_MANIFEST,
                "originalExternalBackupBytesVerifiedHere":False},fresh_rollback=fresh,
        signer_sha256=TAURI_EXE,key_fingerprint=env["PIXH_UPDATER_KEY_FINGERPRINT"],verifier_sha256=MINISIGN_EXE)
    plan_dir=temp/"pixh-publisher-plan"
    plan_dir.mkdir(mode=0o700)
    write_exact(plan_dir/"replacement-plan.json",canonical(plan))
    write_exact(plan_dir/"SHA256SUMS.txt",plan["checksumFileText"].encode("ascii"))
    plan_sha=hashlib.sha256(canonical(plan)).hexdigest()
    # Only digest-valued outputs, no plaintext installers, private paths or credentials.
    output=Path(env["GITHUB_OUTPUT"])
    with output.open("a",encoding="ascii") as f:
        f.write(f"plan_sha256={plan_sha}\n"
                f"rollback_receipt_sha256={proof['receiptSha256']}\n"
                f"signed_set_sha256={envelope['signedSetSha256']}\n")
    print("PIXH_PUBLISHER_READ_ONLY_PLAN_V1 "+canonical({"sourceCommit":ctx["sourceCommit"],
          "signedSetSha256":envelope["signedSetSha256"],"rollbackReceiptSha256":proof["receiptSha256"],
          "planSha256":plan_sha,"assetCount":len(plan["newAssets"]),
          "publicationAuthorized":False}).decode("ascii").strip())


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("mode",choices=("setup","collect","inspect","decrypt","rollback-plan"))
    args=p.parse_args()
    try:
        run(args.mode,dict(os.environ))
        return 0
    except Exception:
        print("Protected publisher preparation refused; no publication authorized.",file=sys.stderr)
        return 1


if __name__=="__main__":
    raise SystemExit(main())
