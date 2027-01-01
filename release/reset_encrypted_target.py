"""Fresh-reset native target encryption only. No signing or release writes."""
from __future__ import annotations

import argparse
import os
from pathlib import Path
import sys
import tempfile

from encrypted_handoff import (AGE_VERSION, EXTRA_CIPHER, MAX_TARGET, encrypt_files,
    check_age, no_identity_env, strict_json)
from hosted_encrypted_target import (PIN, download_archive, extract_tools,
    inspect_ciphertext)
from sign_verified_candidate import digest, read_small, MAX_RECEIPT
from signing_handoff import owned_directory
from export_unsigned_release import (RESET_PRODUCT_RECEIPT_SCOPE, load_identity,
    trusted_product_context, validate_product_installed)
from product_build_policy import resolve_product_policy
from reset_candidate_policy import INTENT, VERSION, canonical, sha, matches, SHA, ID, require
from reset_candidate_selection import (ENVELOPE, ARTIFACT, envelope_base,
    validate_envelope, validate_artifact_record)

HANDOFF = "pixh-reset-private-signing-handoff-v1"
TARGET_MARKER = "PIXH_RESET_ENCRYPTED_TARGET_V1 "
ARTIFACT_MARKER = "PIXH_RESET_ENCRYPTED_ARTIFACT_V1 "


def scope(env):
    no_identity_env()
    require(env.get("PIXH_HANDOFF_TRANSFER_READY")=="true"
            and env.get("PIXH_RESET_INTENT")==INTENT and env.get("GITHUB_JOB")=="build",
            "reset-encryption-scope")
    ctx = trusted_product_context()
    require(ctx["intent"]==INTENT and ctx["version"]==VERSION and ctx["target"] in PIN,
            "reset-encryption-context")
    return {**ctx,"features":resolve_product_policy(VERSION,INTENT).features}


def make_handoff(ctx, asset, receipt, *, identity=None):
    """Same native/system product proof validated again before encryption.

    The distinct reset wrapper will not be admitted by the legacy signer.
    This local receipt is not a cryptographic signature or authority.
    """
    no_identity_env()
    target=ctx["target"]
    require(ctx["intent"]==INTENT and ctx["version"]==VERSION
            and ctx["features"]==resolve_product_policy(VERSION,INTENT).features,
            "reset-handoff-context")
    if identity is None:identity=load_identity()
    raw=read_small(receipt,MAX_RECEIPT)
    obj=strict_json(raw)
    require(type(obj) is dict and set(obj)=={"scope","candidateReceipt","systemReceipt"}
            and obj["scope"]==RESET_PRODUCT_RECEIPT_SCOPE and raw==canonical(obj),
            "reset-handoff-receipt")
    product_ctx={k:v for k,v in ctx.items() if k!="features"}
    name,size,asset_sha=validate_product_installed(identity,obj["candidateReceipt"],
                                        obj["systemReceipt"],target,product_ctx)
    require(asset.name==name and receipt.name==target+".receipt.json"
            and digest(asset,MAX_TARGET)==(size,asset_sha)
            and read_small(receipt,MAX_RECEIPT)==raw,"reset-handoff-bytes")
    native=obj["candidateReceipt"]["nativeProductBuild"]["nativeSha256"]
    return {**envelope_base(ctx,target,int(ctx["runAttempt"])),
            "schema":HANDOFF,"asset":name,"assetBytes":size,"assetSha256":asset_sha,
            "nativeSha256":native,"stageReceipt":receipt.name,"stageReceiptSha256":sha(raw),
            "handoffAuthorization":False,"publicationAuthorized":False}


def stage_paths(env,ctx):
    temp=Path(env["RUNNER_TEMP"]).resolve(strict=True)
    owned_directory(temp)
    asset_dir,receipt_dir=temp/"staged-assets",temp/"staged-receipts"
    owned_directory(asset_dir);owned_directory(receipt_dir)
    assets=list(asset_dir.iterdir());receipt=receipt_dir/(ctx["target"]+".receipt.json")
    require(len(assets)==1 and set(receipt_dir.iterdir())=={receipt},"reset-handoff-stage")
    return temp,assets[0],receipt


def output_paths(temp,target):
    return temp/"pixh-reset-encrypted-output"/(target+".age"),temp/"pixh-reset-encrypted-envelope.json"


def bind_record(ctx,asset,receipt,ciphertext,envelope):
    target=ctx["target"];attempt=int(ctx["runAttempt"])
    validate_envelope(envelope,ctx,target,attempt)
    fresh=make_handoff(ctx,asset,receipt)
    require(envelope["handoffSha256"]==sha(canonical(fresh))
            and all(envelope[k]==fresh[k] for k in ("asset","assetBytes","assetSha256",
                                                   "nativeSha256","stageReceiptSha256"))
            and ciphertext.name==target+".age"
            and digest(ciphertext,MAX_TARGET+EXTRA_CIPHER)==
                (envelope["ciphertextBytes"],envelope["ciphertextSha256"])
            and set(ciphertext.parent.iterdir())=={ciphertext},"reset-handoff-envelope-binding")


def encrypt(env):
    ctx=scope(env);target=ctx["target"]
    temp,asset,receipt=stage_paths(env,ctx)
    handoff=make_handoff(ctx,asset,receipt)
    recipient=env.get("PIXH_HANDOFF_RECIPIENT","")
    require(type(recipient) is str and len(recipient)<=4096 and recipient.isascii()
            and sha(recipient.encode("ascii"))==ctx["recipientSha256"],"reset-handoff-recipient")
    ciphertext,proof=output_paths(temp,target)
    ciphertext.parent.mkdir(mode=0o700)
    require(not os.path.lexists(proof),"reset-handoff-output-exists")
    with tempfile.TemporaryDirectory(prefix="pixh-reset-age-",dir=temp) as tmp:
        work=Path(tmp).resolve()
        handoff_file=work/(target+".handoff.json")
        raw=canonical(handoff)
        with handoff_file.open("xb") as f:f.write(raw)
        require(read_small(handoff_file,MAX_RECEIPT)==raw,"reset-handoff-write")
        archive=work/"age.archive"
        download_archive(target,archive)
        age,inspector=extract_tools(target,archive,work)
        check_age(age,PIN[target][4])
        cipher_bytes,cipher_sha=encrypt_files(files={asset.name:asset,receipt.name:receipt,
                handoff_file.name:handoff_file},ciphertext=ciphertext,recipient=recipient,
                recipient_sha256=ctx["recipientSha256"],age=age,age_sha256=PIN[target][4],
                limit=MAX_TARGET)
        inspect_ciphertext(inspector,PIN[target][5],ciphertext)
        require(read_small(handoff_file,MAX_RECEIPT)==raw,"reset-handoff-changed")
        envelope={**envelope_base(ctx,target,int(ctx["runAttempt"])), "schema":ENVELOPE,
                  **{k:handoff[k] for k in ("asset","assetBytes","assetSha256",
                                           "nativeSha256","stageReceiptSha256")},
                  "handoffSha256":sha(raw),"ciphertext":ciphertext.name,
                  "ciphertextBytes":cipher_bytes,"ciphertextSha256":cipher_sha,
                  "ageVersion":AGE_VERSION,"ageSha256":PIN[target][4],
                  "publicationAuthorized":False}
        bind_record(ctx,asset,receipt,ciphertext,envelope)
    require(scope(env)==ctx,"reset-handoff-context-changed")
    raw=canonical(envelope)
    with proof.open("xb") as out:out.write(raw)
    require(read_small(proof,8192)==raw,"reset-envelope-write")
    with open(env["GITHUB_OUTPUT"],"a",encoding="utf-8",newline="\n") as out:
        out.write("envelope_sha256="+sha(raw)+"\n")
    print(TARGET_MARKER+raw.decode("ascii").rstrip("\n"),flush=True)
    return envelope


def record_artifact(env):
    ctx=scope(env);target=ctx["target"];attempt=int(ctx["runAttempt"])
    temp,asset,receipt=stage_paths(env,ctx)
    ciphertext,proof=output_paths(temp,target)
    raw=read_small(proof,8192);envelope=strict_json(raw)
    require(raw==canonical(envelope) and env.get("PIXH_ENVELOPE_SHA256")==sha(raw),
            "reset-envelope-post-upload")
    bind_record(ctx,asset,receipt,ciphertext,envelope)
    aid=env.get("PIXH_ARTIFACT_ID","");digest_hex=env.get("PIXH_ARTIFACT_DIGEST","").removeprefix("sha256:")
    name=f"pixh-reset-encrypted-v{VERSION}-{ctx['runId']}-{attempt}-{target}"
    require(matches(ID,aid) and matches(SHA,digest_hex) and env.get("PIXH_ARTIFACT_NAME")==name,
            "reset-artifact-identity")
    record={**envelope_base(ctx,target,attempt),"schema":ARTIFACT,
            "artifactName":name,"artifactId":int(aid),"artifactSha256":digest_hex,
            "envelopeSha256":sha(raw)}
    validate_artifact_record(record,envelope,ctx,target,attempt)
    require(scope(env)==ctx,"reset-artifact-context-changed")
    print(ARTIFACT_MARKER+canonical(record).decode("ascii").rstrip("\n"),flush=True)
    return record


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode",choices=("encrypt","record"))
    args=parser.parse_args()
    try:
        (encrypt if args.mode=="encrypt" else record_artifact)(os.environ)
    except Exception:
        # Do not emit exception contents, paths, tool output or environment.
        print("Reset ciphertext handoff refused.",file=sys.stderr)
        return 1
    return 0


if __name__=="__main__":
    sys.exit(main())
