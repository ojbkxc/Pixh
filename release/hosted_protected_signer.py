"""Protected Linux signer setup and ciphertext-only final receipt.

No production secret is accepted by this helper. The separate protected
decrypt/sign workflow steps invoke existing helpers with only their own key.
No public release, ref mutation, raw asset upload or key generation here.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tarfile
import urllib.request

from encrypted_handoff import (AGE_VERSION, RECIPIENT, check_age, encrypt_signed_set,
                               no_identity_env, strict_json)
from hosted_encrypted_target import (PIN, OfficialRedirect, check_url, copy_tool,
                                     download_archive, extract_tools, inspect_ciphertext)
from repo_identity import REPOSITORY_ID
from sign_verified_candidate import digest, read_small
from signing_handoff import canonical, owned_directory
from verify_detached_signature import _public_key

from release_mode import version_for_intent, workflow_for_intent, NEW_INTENT, installer_name

SHA = re.compile(r"[0-9a-f]{64}\Z")
SHA40 = re.compile(r"[0-9a-f]{40}\Z")
POSITIVE = re.compile(r"[1-9][0-9]*\Z")
MAX_ARCHIVE = 32 * 1024 * 1024
TAURI_ARCHIVE = "04ef3a9a2ed7b7dc479bef08ab40deee80065c99fc778f79ebce775eb72bbeff"
TAURI_EXE = "936be007aec41d768b98e86b2fabff1388cf1720f43053294a1d4966be735563"
MINISIGN_ARCHIVE = "9a599b48ba6eb7b1e80f12f36b94ceca7c00b7a5173c95c3efc88d9822957e73"
MINISIGN_EXE = "2c74dffcc1c9a5ee55957c60971998ace2b89f22585631594ec2152c588af8db"
TOOLS = {
    "cargo-tauri": ("https://github.com/tauri-apps/tauri/releases/download/tauri-cli-v2.12.1/cargo-tauri-x86_64-unknown-linux-gnu.tgz",
                    TAURI_ARCHIVE, "cargo-tauri", TAURI_EXE,
                    ["tauri","--version"], b"tauri-cli 2.12.1\n"),
    "minisign": ("https://github.com/jedisct1/minisign/releases/download/0.12/minisign-0.12-linux.tar.gz",
                 MINISIGN_ARCHIVE, "minisign-linux/x86_64/minisign", MINISIGN_EXE,
                 ["-v"], b"minisign 0.12\n"),
}


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def scope(env):
    no_identity_env()
    intent=env.get("PIXH_SIGNING_INTENT")
    version_for_intent(intent)
    workflow,path=workflow_for_intent(intent)
    require(not any(key.upper() in ("PIXH_PUBLISH_AGE_IDENTITY","PIXH_ACTIONS_READ_TOKEN",
                                    "GH_TOKEN","GITHUB_TOKEN") for key in env),
            "signer setup must not receive credentials")
    require(env.get("GITHUB_ACTIONS") == "true" and env.get("CI") == "true"
            and env.get("RUNNER_ENVIRONMENT") == "github-hosted"
            and env.get("RUNNER_OS") == "Linux" and env.get("RUNNER_ARCH") == "X64"
            and env.get("GITHUB_REPOSITORY") == "ojbkxc/Pixh"
            and env.get("GITHUB_REPOSITORY_ID") == str(REPOSITORY_ID)
            and env.get("GITHUB_EVENT_NAME") == "workflow_dispatch"
            and env.get("GITHUB_REF") == "refs/heads/main"
            and env.get("GITHUB_WORKFLOW") == workflow
            and env.get("GITHUB_WORKFLOW_REF") == "ojbkxc/Pixh/"+path+"@refs/heads/main"
            and (intent != NEW_INTENT or (env.get("GITHUB_WORKFLOW_SHA") == env.get("PIXH_EXPECTED_SOURCE")
                 and env.get("GITHUB_RUN_ATTEMPT") == "1"))
            and env.get("GITHUB_JOB") == "sign"
            and env.get("PIXH_SIGNING_READY") == "true"
            and env.get("PIXH_SIGN_AFTER_ENCRYPTION") == "true"
            and env.get("GITHUB_SHA") == env.get("PIXH_EXPECTED_SOURCE")
            and SHA40.fullmatch(env.get("PIXH_EXPECTED_SOURCE",""))
            and SHA40.fullmatch(env.get("PIXH_EXPECTED_TREE",""))
            and POSITIVE.fullmatch(env.get("GITHUB_RUN_ID",""))
            and POSITIVE.fullmatch(env.get("GITHUB_RUN_ATTEMPT","")),
            "unexpected protected signer scope")
    return {"sourceCommit":env["PIXH_EXPECTED_SOURCE"],"sourceTree":env["PIXH_EXPECTED_TREE"],
            "runId":env["GITHUB_RUN_ID"],"runAttempt":env["GITHUB_RUN_ATTEMPT"]}


def put(path, raw):
    with path.open("xb") as out:
        out.write(raw)
    require(read_small(path,256*1024)==raw,"setup readback mismatch")


def prepare_public_policy(env, directory):
    ci = env.get("PIXH_CI_RECIPIENT_SHA256","")
    publisher = env.get("PIXH_PUBLISH_RECIPIENT","")
    publish_sha = env.get("PIXH_PUBLISH_RECIPIENT_SHA256","")
    updater = env.get("PIXH_UPDATER_PUBLIC_KEY","")
    fingerprint = env.get("PIXH_UPDATER_KEY_FINGERPRINT","")
    require(all(SHA.fullmatch(s) for s in (ci,publish_sha,fingerprint))
            and ci != publish_sha and RECIPIENT.fullmatch(publisher)
            and hashlib.sha256(publisher.encode("ascii")).hexdigest() == publish_sha
            and len(updater) <= 8192, "approved distinct public custody/signing trust required")
    raw = updater.strip().encode("ascii")
    _, actual = _public_key(raw)
    require(actual == fingerprint, "updater public-key fingerprint mismatch")
    put(directory/"publish-recipient",publisher.encode("ascii")+b"\n")
    put(directory/"updater-public.key",raw)
    put(directory/"age-digests.json",canonical({target:vals[4] for target,vals in PIN.items()}))


def download_tool(name,directory):
    url,archive_sha,member,exe_sha,version_args,version = TOOLS[name]
    archive = directory/(name+".archive")
    check_url(url)
    opener=urllib.request.build_opener(OfficialRedirect())
    with opener.open(urllib.request.Request(url,headers={"User-Agent":"Pixh-pinned-signer"}),
                     timeout=60) as response:
        check_url(response.geturl())
        require(response.status==200,"tool download refused")
        with archive.open("xb") as out:
            total=0
            while block:=response.read(1024*1024):
                total+=len(block)
                require(total<=MAX_ARCHIVE,"oversize pinned archive")
                out.write(block)
    require(digest(archive,MAX_ARCHIVE)[1]==archive_sha,"tool archive pin mismatch")
    path=directory/name
    with tarfile.open(archive,"r:gz") as bundle:
        matches=[m for m in bundle.getmembers() if m.name==member]
        require(len(matches)==1 and matches[0].isreg(),"unexpected pinned tar member")
        with bundle.extractfile(matches[0]) as source:
            copy_tool(source,path,matches[0].size)
    require(digest(path,MAX_ARCHIVE)[1]==exe_sha,"pinned signer tool mismatch")
    result=subprocess.run([str(path),*version_args],env={"LANG":"C"},
        stdin=subprocess.DEVNULL,stdout=subprocess.PIPE,stderr=subprocess.PIPE,
        check=False,timeout=15)
    require(result.returncode==0 and not result.stderr and result.stdout==version,
            "pinned tool version mismatch")
    require(digest(path,MAX_ARCHIVE)[1]==exe_sha,"pinned tool changed")
    return path


def setup(env):
    scope(env)
    temp=Path(env["RUNNER_TEMP"]).resolve(strict=True)
    owned_directory(temp)
    directory=temp/"pixh-signing-tools"
    directory.mkdir(mode=0o700)
    prepare_public_policy(env,directory)
    archive=directory/"age.archive"
    download_archive("linux-x64",archive)
    age,_ = extract_tools("linux-x64",archive,directory)
    check_age(age,PIN["linux-x64"][4])
    for name in TOOLS:
        download_tool(name,directory)
    print("PIXH_SIGNER_TOOLS_PINNED_V1",flush=True)


def incoming(env):
    expected=scope(env)
    temp=Path(env["RUNNER_TEMP"]).resolve(strict=True)
    tools=temp/"pixh-signing-tools"
    intake=temp/"pixh-ciphertext-intake"
    # Collector authenticated exact trusted job/artifact metadata separately.
    for target,values in PIN.items():
        envelope=strict_json(read_small(intake/"trusted"/(target+".envelope.json"),8192))
        cipher=intake/"ciphertext"/(target+".age")
        require(type(envelope) is dict and envelope.get("target")==target
                and all(envelope.get(k)==v for k,v in expected.items())
                and envelope.get("recipientSha256")==env["PIXH_CI_RECIPIENT_SHA256"]
                and envelope.get("ageSha256")==values[4]
                and envelope.get("ciphertext")==cipher.name
                and envelope.get("asset")==installer_name(version_for_intent(env["PIXH_SIGNING_INTENT"]),target)
                and digest(cipher,130*1024*1024)==
                    (envelope.get("ciphertextBytes"),envelope.get("ciphertextSha256")),
                "incoming ciphertext mismatch")
        inspect_ciphertext(tools/"age-inspect",PIN["linux-x64"][5],cipher)
    print("PIXH_SIGNER_INCOMING_PQ_VERIFIED_V1",flush=True)


def final_encrypt(env):
    expected=scope(env)
    version=version_for_intent(env["PIXH_SIGNING_INTENT"])
    temp=Path(env["RUNNER_TEMP"]).resolve(strict=True)
    tools=temp/"pixh-signing-tools"
    intake=temp/"pixh-ciphertext-intake"
    signed=temp/"pixh-decrypted-intake"
    final_dir=temp/"pixh-publishing-ciphertext"
    final_dir.mkdir(mode=0o700)
    trusted=strict_json(read_small(intake/"trusted"/"handoff-digests.json",256*1024))
    manifest=temp/"signed-set.json"
    cipher=final_dir/f"pixh-v{version}-signed.age"
    envelope=encrypt_signed_set(root=signed,trusted_digests=trusted,
        expected_source=expected["sourceCommit"],signer_sha256=TAURI_EXE,
        public_key=tools/"updater-public.key",key_fingerprint=env["PIXH_UPDATER_KEY_FINGERPRINT"],
        verifier=tools/"minisign",verifier_sha256=MINISIGN_EXE,
        owner_recipient=read_small(tools/"publish-recipient",8192).decode("ascii").rstrip("\n"),
        owner_recipient_sha256=env["PIXH_PUBLISH_RECIPIENT_SHA256"],
        intake_recipient_sha256=env["PIXH_CI_RECIPIENT_SHA256"],
        ciphertext=cipher,signed_manifest=manifest,age=tools/"age",age_sha256=PIN["linux-x64"][4], version=version)
    inspect_ciphertext(tools/"age-inspect",PIN["linux-x64"][5],cipher)
    require(all(envelope.get(k)==v for k,v in expected.items())
            and envelope.get("publicationAuthorized") is False
            and {p.name for p in final_dir.iterdir()}=={cipher.name},
            "signed ciphertext scope mismatch")
    raw=canonical(envelope)
    put(temp/"pixh-publishing-envelope.json",raw)
    print("PIXH_SIGNED_CIPHERTEXT_V1 "+raw.decode("ascii").rstrip("\n"),flush=True)


def record_artifact(env):
    expected=scope(env)
    version=version_for_intent(env["PIXH_SIGNING_INTENT"])
    temp=Path(env["RUNNER_TEMP"]).resolve(strict=True)
    raw=read_small(temp/"pixh-publishing-envelope.json",8192)
    envelope=strict_json(raw)
    cipher=temp/"pixh-publishing-ciphertext"/f"pixh-v{version}-signed.age"
    require(raw==canonical(envelope) and all(envelope.get(k)==v for k,v in expected.items())
            and envelope.get("phase")=="signed-set"
            and envelope.get("ciphertext")==cipher.name
            and envelope.get("recipientSha256")==env["PIXH_PUBLISH_RECIPIENT_SHA256"]
            and envelope.get("publicationAuthorized") is False
            and digest(cipher,514*1024*1024)==(envelope.get("ciphertextBytes"),envelope.get("ciphertextSha256")),
            "signed ciphertext changed after upload")
    name=f"pixh-signed-encrypted-v{version}-{expected['runId']}-{expected['runAttempt']}"
    identifier=env.get("PIXH_ARTIFACT_ID","")
    sha=env.get("PIXH_ARTIFACT_DIGEST","").removeprefix("sha256:")
    require(POSITIVE.fullmatch(identifier) and len(identifier)<=19
            and SHA.fullmatch(sha) and env.get("PIXH_ARTIFACT_NAME")==name,
            "signed ciphertext artifact identity mismatch")
    marker={"schema":"pixh-signed-encrypted-actions-artifact-v1",**expected,
            "artifactName":name,"artifactId":int(identifier),"artifactSha256":sha,
            "envelopeSha256":hashlib.sha256(raw).hexdigest(),"publicationAuthorized":False}
    print("PIXH_SIGNED_CIPHERTEXT_ARTIFACT_V1 "+canonical(marker).decode("ascii").rstrip("\n"),flush=True)


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("mode",choices=("setup","incoming","encrypt-final","record"))
    args=p.parse_args()
    try:
        {"setup":setup,"incoming":incoming,"encrypt-final":final_encrypt,
         "record":record_artifact}[args.mode](os.environ)
    except Exception:
        print("Protected signer setup or ciphertext verification refused.",file=sys.stderr)
        return 1
    return 0


if __name__=="__main__":
    sys.exit(main())
