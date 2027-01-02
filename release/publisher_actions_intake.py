"""Authenticated publisher intake of the exact signed same-run ciphertext."""
from __future__ import annotations
import hashlib
import os
from pathlib import Path
import tempfile

import actions_ciphertext_intake as intake
from publisher_intake import (validate_signed_envelope,validate_artifact_marker,
                              SIGNED_CIPHER, signed_cipher, require)
from release_mode import version_for_intent, workflow_for_intent

SIGN_JOB="Verify and sign encrypted replacement candidate"
ENC="Encrypt complete signed set to distinct publishing recipient only"
UPLOAD="Upload signed ciphertext only"
RECORD="Record signed ciphertext artifact identity"
ENVELOPE="PIXH_SIGNED_CIPHERTEXT_V1 "
ARTIFACT="PIXH_SIGNED_CIPHERTEXT_ARTIFACT_V1 "


def signer_job(obj,ctx,intent=intake.INTENT):
    version=version_for_intent(intent)
    workflow,_=workflow_for_intent(intent)
    new=version=="1.0.3"
    job_name="Verify and sign encrypted new release candidate" if new else SIGN_JOB
    matches=[j for j in intake.exact_list(obj,"jobs") if j.get("name")==job_name]
    require(len(matches)==1,"publisher-signer-job-unique")
    j=matches[0]
    require(j.get("run_id")==int(ctx["runId"]) and j.get("head_sha")==ctx["sourceCommit"]
            and j.get("head_branch")=="main" and j.get("workflow_name")==workflow
            and j.get("status")=="completed" and j.get("conclusion")=="success"
            and type(j.get("labels")) is list and "ubuntu-24.04" in j["labels"]
            and "self-hosted" not in j["labels"],"publisher-signer-job-scope")
    steps=j.get("steps")
    require(type(steps) is list and all(type(s) is dict and intake.positive(s.get("number")) for s in steps)
            and len({s["number"] for s in steps})==len(steps),"publisher-signer-steps")
    numbers=[]
    for name in (("Verify exact main and absent new release reservation" if new
                  else "Verify exact main and old replacement reservation"),
                 "Prepare independently pinned Linux signer tools and public policy",
                 "Collect exact authenticated ciphertext artifacts",
                 "Verify all incoming native PQ ciphertexts",
                 "Decrypt only trusted ciphertext in protected custody",
                 "Verify all four decrypted product candidates before signing",
                 "Sign exact installers with independent Pixh updater key",
                 "Verify complete signed set without private keys",ENC,
                 ("Recheck exact new reservation before ciphertext transfer" if new
                  else "Recheck exact old reservation before ciphertext transfer"),UPLOAD,RECORD):
        rows=[s for s in steps if s.get("name")==name]
        require(len(rows)==1 and rows[0].get("status")=="completed"
                and rows[0].get("conclusion")=="success","publisher-required-sign-step")
        numbers.append(rows[0]["number"])
    require(numbers==sorted(set(numbers)),"publisher-signer-step-order")
    return j["id"],numbers[-4],numbers[-1]


def artifact_bindings(obj,ctx,unsigned,signed,intent=intake.INTENT):
    rows=intake.exact_list(obj,"artifacts")
    require(len(rows)==len(intake.TARGETS)+1,"publisher-artifact-count")
    matching=[a for a in rows if a.get("name")==signed["artifactName"]]
    require(len(matching)==1,"publisher-signed-artifact-unique")
    a=matching[0];aid=signed["artifactId"]
    require(a["id"]==aid and a.get("digest")=="sha256:"+signed["artifactSha256"]
            and intake.positive(a.get("size_in_bytes")) and a["size_in_bytes"]<=intake.MAX_ARCHIVE
            and a.get("expired") is False and
            a.get("archive_download_url")==intake.API+f"/actions/artifacts/{aid}/zip",
            "publisher-signed-artifact-api-binding")
    run=a.get("workflow_run")
    require(type(run) is dict and run.get("id")==int(ctx["runId"])
            and run.get("repository_id")==intake.REPOSITORY_ID
            and run.get("head_repository_id")==intake.REPOSITORY_ID
            and run.get("head_branch")=="main" and run.get("head_sha")==ctx["sourceCommit"],
            "publisher-signed-artifact-run-binding")
    old_rows=[x for x in rows if x["id"]!=aid]
    builds=intake.exact_artifacts({"total_count":len(old_rows),"artifacts":old_rows},ctx,unsigned,intent=intent)
    return builds,(aid,a["size_in_bytes"],signed["artifactSha256"])


def collect_signed(api,ctx,pins,intake_recipient,publisher_recipient,output: Path,
                   intent=intake.INTENT):
    """Collect trusted control-plane markers; transfer only one signed ciphertext ZIP.
    Reuse existing bounded Actions transport. Current aggregate limit is the
    existing 130MiB ciphertext bound; larger future sets refuse, never truncate.
    """
    version=version_for_intent(intent)
    require(type(pins) is dict and set(pins)==set(intake.TARGETS)
            and all(intake.sha(v) for v in pins.values())
            and intake.sha(intake_recipient) and intake.sha(publisher_recipient)
            and intake_recipient!=publisher_recipient,"publisher-approved-pins")
    require(output.is_absolute() and not os.path.lexists(output)
            and output.parent.resolve(strict=True)==output.parent,"publisher-owned-output")
    run=f"/actions/runs/{ctx['runId']}"
    attempt=run+f"/attempts/{ctx['runAttempt']}"
    intake.verify_run(api.json(run),ctx,intent=intent);intake.verify_run(api.json(attempt),ctx,intent=intent)
    job_obj=api.json(attempt+"/jobs?per_page=100")
    builds=intake.build_jobs(job_obj,ctx,intent=intent)
    sign=signer_job(job_obj,ctx,intent=intent)
    envelopes,records={},{}
    # Independently reconstruct the original four successful build handoff
    # digests from authenticated logs, not from the encrypted signed set.
    for target,(jid,enc_step,record_step) in builds.items():
        e=intake.marker(api.read(f"/actions/jobs/{jid}/steps/{enc_step}/logs",blob=True),intake.ENVELOPE_MARKER)
        intake.check_envelope(e,ctx,target,pins,intake_recipient,intent=intent)
        r=intake.marker(api.read(f"/actions/jobs/{jid}/steps/{record_step}/logs",blob=True),intake.ARTIFACT_MARKER)
        intake.check_record(r,e,ctx,target,intent=intent)
        envelopes[target],records[target]=e,r
    jid,enc_step,record_step=sign
    signed=intake.marker(api.read(f"/actions/jobs/{jid}/steps/{enc_step}/logs",blob=True),ENVELOPE)
    validate_signed_envelope(signed,ctx,recipient_sha256=publisher_recipient,
                             encrypt_age_sha256=pins["linux-x64"],version=version)
    marker=intake.marker(api.read(f"/actions/jobs/{jid}/steps/{record_step}/logs",blob=True),ARTIFACT)
    validate_artifact_marker(marker,signed,ctx,version=version)
    binding=artifact_bindings(api.json(run+"/artifacts?per_page=100"),ctx,records,marker,intent=intent)
    aid,size,sha=binding[1]
    with tempfile.TemporaryDirectory(prefix=".pixh-publish-intake-",dir=output.parent) as temp:
        stage=Path(temp)/"stage";stage.mkdir(mode=0o700)
        archive=Path(temp)/"signed.zip"
        api.archive(aid,archive,size,sha)
        require(intake.file_digest(archive)==(size,sha),"publisher-archive-readback")
        cipher=stage/signed_cipher(version)
        intake.unpack_ciphertext(archive,cipher,signed)
        require(intake.file_digest(cipher)==(signed["ciphertextBytes"],signed["ciphertextSha256"]),
                "publisher-ciphertext-readback")
        with cipher.open("rb") as f:
            require(f.read(22)==b"age-encryption.org/v1\n","publisher-ciphertext-format")
        intake.verify_run(api.json(run),ctx,intent=intent);intake.verify_run(api.json(attempt),ctx,intent=intent)
        again=api.json(attempt+"/jobs?per_page=100")
        require(intake.build_jobs(again,ctx,intent=intent)==builds and signer_job(again,ctx,intent=intent)==sign
                and artifact_bindings(api.json(run+"/artifacts?per_page=100"),ctx,records,marker,intent=intent)==binding,
                "publisher-control-plane-changed")
        (stage/"signed-envelope.json").write_bytes(intake.canonical(signed))
        handoffs=intake.canonical({t:e["handoffSha256"] for t,e in envelopes.items()})
        (stage/"handoff-digests.json").write_bytes(handoffs)
        receipt={"schema":"pixh-publisher-actions-intake-v1",**ctx,
                 "signerJobId":jid,"artifactId":aid,"artifactSha256":sha,"artifactBytes":size,
                 "envelopeSha256":marker["envelopeSha256"],"signedSetSha256":signed["signedSetSha256"],
                 "ciphertextSha256":signed["ciphertextSha256"],"handoffDigestsSha256":hashlib.sha256(handoffs).hexdigest(),"publicationAuthorized":False}
        (stage/"intake.json").write_bytes(intake.canonical(receipt))
        require(not os.path.lexists(output),"publisher-intake-output-exists")
        stage.rename(output)
    return receipt
