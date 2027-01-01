"""Hosted unsigned-target encryption only; no signer, private key or release API.

age v1.4.0 archive and executable pins independently verified via official
Sigsum proofs (publisher keys from upstream SIGSUM.md, policy
sigsum-generic-2025-1). Re-download exactly those bytes on the real native
runner; no installer scripts or foreign binary execution.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
import urllib.request
from urllib.parse import urlsplit
import zipfile

from encrypted_handoff import (AGE_VERSION, EXTRA_CIPHER, MAX_TARGET, age_env,
                               check_age, encrypt_target, no_identity_env,
                               strict_json)
from sign_verified_candidate import digest, read_small
from signing_handoff import canonical, make_handoff, owned_directory, write_handoff

from release_mode import version_for_intent, workflow_for_intent, NEW_INTENT, installer_name

INTENT = "encrypt-replacement-v1.0.1"
HEX40 = re.compile(r"[0-9a-f]{40}\Z")
HEX64 = re.compile(r"[0-9a-f]{64}\Z")
POSITIVE = re.compile(r"[1-9][0-9]*\Z")
MAX_ARCHIVE = 32 * 1024 * 1024
MAX_TOOL = 64 * 1024 * 1024
PIN = {
    "linux-x64": ("Linux", "X64", "linux/amd64", "63d2f666efd5456eff86c956449ecb322f2b6eb6c5a5af4714ebb318650867cd",
                  "6626cb0c408c915ed7a0142e07a372407b7026acc851ae9850bdfed17f5707af",
                  "8335bc01e1aafbcb18d58d6e83ba0ba261fa2aad891736e5a07627fb694c486f"),
    "windows-x64": ("Windows", "X64", "windows/amd64", "127128b0b996b289f83515cf623665c720260cbfbb3546fbf5954e5f50b7b45f",
                    "9524968f96e3295ff5366c722aa60270e6833f3e4f6886660558fba34fc377a7",
                    "729e5dd4e04d785e51a9cd72f383478479252163cfccb0abbf600362a0630ba0"),
    "macos-x64": ("macOS", "X64", "darwin/amd64", "1e85787809b37cd1917f67029f47f47ee9c9940545beb1f60e08ee5feac3fade",
                  "25b244c6fca260dd487b6374b735cee50846462a2c8a9c15c476decd275bfca4",
                  "f8bf9ee4cf52e363b2ab9a771c3d7acc1ab8aa8c964bc95ab5651968882d5f7d"),
    "macos-arm64": ("macOS", "ARM64", "darwin/arm64", "4df1e454ac5385da12332df159e74c1c834cd59aac80dc084d0dcac3a9ce4876",
                    "07af3c9eb6db71ff3a59ab89a08fa7af08bd80bbf4d8295b1c5fe0a61de2dc81",
                    "687a8a05339c2c5f9cac0475c5b710ec52902336cdbbb0e7a261cba7c1178d23"),
}
HOSTS = {"dl.filippo.io", "github.com", "release-assets.githubusercontent.com",
         "objects.githubusercontent.com"}


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def check_url(url):
    parsed = urlsplit(url)
    require(parsed.scheme == "https" and parsed.hostname in HOSTS
            and parsed.username is None and parsed.password is None
            and parsed.port in (None, 443) and not parsed.fragment,
            "unapproved age download URL")


class OfficialRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        check_url(newurl)
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def download_archive(platform, destination):
    url = "https://dl.filippo.io/age/v1.4.0?for=" + PIN[platform][2]
    check_url(url)
    opener = urllib.request.build_opener(OfficialRedirect())
    request = urllib.request.Request(url, headers={"User-Agent": "Pixh-verified-age-bootstrap"})
    with opener.open(request, timeout=60) as response:
        check_url(response.geturl())
        require(response.status == 200, "age archive HTTP refusal")
        total = 0
        with destination.open("xb") as output:
            while block := response.read(1024 * 1024):
                total += len(block)
                require(total <= MAX_ARCHIVE, "age archive too large")
                output.write(block)
    require(digest(destination, MAX_ARCHIVE)[1] == PIN[platform][3],
            "age archive not independently pinned bytes")


def copy_tool(source, path, size):
    require(0 < size <= MAX_TOOL, "invalid age tool size")
    with path.open("xb") as output:
        remaining = size
        while remaining:
            block = source.read(min(remaining, 1024 * 1024))
            require(bool(block), "truncated age tool")
            output.write(block)
            remaining -= len(block)
        require(not source.read(1), "oversize age tool")
    path.chmod(0o700)


def extract_tools(platform, archive, directory):
    require(digest(archive, MAX_ARCHIVE)[1] == PIN[platform][3], "age archive changed")
    suffix = ".exe" if platform == "windows-x64" else ""
    names = ["age" + suffix, "age-inspect" + suffix]
    if suffix:
        with zipfile.ZipFile(archive) as bundle:
            infos = bundle.infolist()
            for name in names:
                members = [m for m in infos if m.filename == "age/" + name]
                require(len(members) == 1, "missing/duplicate age tool")
                member = members[0]
                require(not member.is_dir() and not member.flag_bits & 1 and
                        stat.S_IFMT(member.external_attr >> 16) in (0, stat.S_IFREG),
                        "unsupported age ZIP tool")
                with bundle.open(member) as source:
                    copy_tool(source, directory / name, member.file_size)
    else:
        with tarfile.open(archive, "r:gz") as bundle:
            members = bundle.getmembers()
            for name in names:
                found = [m for m in members if m.name == "age/" + name]
                require(len(found) == 1 and found[0].isfile(), "invalid age tar tool")
                with bundle.extractfile(found[0]) as source:
                    copy_tool(source, directory / name, found[0].size)
    paths = [directory / name for name in names]
    require(all(digest(path, MAX_TOOL)[1] == expected
                for path, expected in zip(paths, PIN[platform][4:])), "age executable digest mismatch")
    require(digest(archive, MAX_ARCHIVE)[1] == PIN[platform][3], "age archive changed")
    return paths


def inspect_ciphertext(tool, expected_sha, ciphertext):
    before = digest(tool, MAX_TOOL)
    require(before[1] == expected_sha, "age-inspect executable mismatch")
    ver = subprocess.run([str(tool), "--version"], env=age_env(), stdin=subprocess.DEVNULL,
                         capture_output=True, timeout=15, check=False)
    require(ver.returncode == 0 and not ver.stderr and
            ver.stdout in (b"v1.4.0\n", b"v1.4.0\r\n"), "age-inspect version mismatch")
    result = subprocess.run([str(tool), "--json", str(ciphertext)], env=age_env(),
                            stdin=subprocess.DEVNULL, capture_output=True, timeout=30, check=False)
    require(result.returncode == 0 and not result.stderr and len(result.stdout) <= 8192,
            "age-inspect refused ciphertext")
    info = strict_json(result.stdout)
    require(type(info) is dict and info.get("version") == "age-encryption.org/v1"
            and info.get("postquantum") == "yes" and info.get("armor") is False
            and info.get("stanza_types") == ["mlkem768x25519"]
            and digest(tool, MAX_TOOL) == before, "not one native hybrid PQ ciphertext")


def scope(env):
    no_identity_env()
    intent=env.get("PIXH_HANDOFF_INTENT")
    version_for_intent(intent)
    workflow,path=workflow_for_intent(intent)
    source, tree = env.get("PIXH_EXPECTED_SOURCE", ""), env.get("PIXH_EXPECTED_TREE", "")
    target, run, attempt = (env.get(k, "") for k in
                            ("PIXH_TARGET_PLATFORM", "GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT"))
    require(env.get("GITHUB_ACTIONS") == "true" and env.get("CI") == "true"
            and env.get("RUNNER_ENVIRONMENT") == "github-hosted"
            and env.get("GITHUB_REPOSITORY") == "ojbkxc/Pixh"
            and env.get("GITHUB_REPOSITORY_ID") == "1519224815"
            and env.get("GITHUB_EVENT_NAME") == "workflow_dispatch"
            and env.get("GITHUB_REF") == "refs/heads/main"
            and env.get("GITHUB_WORKFLOW") == workflow
            and (intent != NEW_INTENT or (env.get("GITHUB_WORKFLOW_REF") == "ojbkxc/Pixh/"+path+"@refs/heads/main"
                  and env.get("GITHUB_WORKFLOW_SHA") == source and attempt=="1"))
            and env.get("GITHUB_JOB") == "build"
            and env.get("PIXH_HANDOFF_TRANSFER_READY") == "true"
            and env.get("GITHUB_SHA") == source
            and HEX40.fullmatch(source) and HEX40.fullmatch(tree)
            and POSITIVE.fullmatch(run) and POSITIVE.fullmatch(attempt)
            and target in PIN and (env.get("RUNNER_OS"), env.get("RUNNER_ARCH")) == PIN[target][:2],
            "unexpected hosted encryption scope")
    return {"sourceCommit": source, "sourceTree": tree, "runId": run,
            "runAttempt": attempt, "target": target}


def output_paths(temp, target):
    return (temp / "pixh-encrypted-output" / (target + ".age"),
            temp / "pixh-encrypted-envelope.json")


def bind_envelope(env, expected, ciphertext, envelope):
    require(type(envelope) is dict and
            all(envelope.get(k) == val for k, val in expected.items()) and
            envelope.get("schema") == "pixh-age-custody-v1"
            and envelope.get("phase") == "unsigned-target"
            and envelope.get("asset") == installer_name(version_for_intent(env["PIXH_HANDOFF_INTENT"]),expected["target"])
            and envelope.get("ageVersion") == AGE_VERSION
            and envelope.get("ageSha256") == PIN[expected["target"]][4]
            and envelope.get("recipientSha256") == env.get("PIXH_HANDOFF_RECIPIENT_SHA256")
            and envelope.get("ciphertext") == ciphertext.name
            and envelope.get("publicationAuthorized") is False
            and HEX64.fullmatch(envelope.get("handoffSha256", ""))
            and digest(ciphertext, MAX_TARGET + EXTRA_CIPHER) ==
                (envelope.get("ciphertextBytes"), envelope.get("ciphertextSha256"))
            and {p.name for p in ciphertext.parent.iterdir()} == {ciphertext.name},
            "ciphertext envelope/target/run mismatch")


def encrypt(env):
    phase = "scope"
    try:
        expected = scope(env)
        version=version_for_intent(env["PIXH_HANDOFF_INTENT"])
        target, source = expected["target"], expected["sourceCommit"]
        phase = "staged-input"
        temp = Path(env["RUNNER_TEMP"]).resolve(strict=True)
        owned_directory(temp)
        asset_dir, receipt_dir = temp / "staged-assets", temp / "staged-receipts"
        owned_directory(asset_dir)
        owned_directory(receipt_dir)
        assets = list(asset_dir.iterdir())
        require(len(assets) == 1, "expected one staged installer")
        asset = assets[0]
        receipt = receipt_dir / (target + ".receipt.json")
        require(set(receipt_dir.iterdir()) == {receipt}, "expected one staged product receipt")
        phase = "handoff-verification"
        record = make_handoff(platform=target, asset=asset, receipt=receipt, expected_source=source, version=version)
        require(all(record[k] == val for k, val in expected.items()), "stage scope mismatch")
        phase = "recipient-policy"
        recipient = env.get("PIXH_HANDOFF_RECIPIENT", "")
        recipient_sha = env.get("PIXH_HANDOFF_RECIPIENT_SHA256", "")
        require(HEX64.fullmatch(recipient_sha) and len(recipient) <= 4096
                and hashlib.sha256(recipient.encode("ascii")).hexdigest() == recipient_sha,
                "recipient fingerprint not independently approved")
        phase = "ciphertext-destination"
        ciphertext, proof = output_paths(temp, target)
        ciphertext.parent.mkdir(mode=0o700)
        require(not os.path.lexists(proof), "existing envelope")
        with tempfile.TemporaryDirectory(prefix="pixh-age-native-", dir=temp) as scratch:
            work = Path(scratch).resolve()
            handoff = work / (target + ".handoff.json")
            phase = "handoff-write"
            write_handoff(platform=target, asset=asset, receipt=receipt, out=handoff, expected_source=source, version=version)
            archive = work / "age.archive"
            phase = "pinned-tool-download"
            download_archive(target, archive)
            phase = "pinned-tool-validation"
            age, inspector = extract_tools(target, archive, work)
            check_age(age, PIN[target][4])
            phase = "encrypt-target"
            envelope = encrypt_target(platform=target, asset=asset, receipt=receipt, handoff=handoff,
                ciphertext=ciphertext, expected_source=source, recipient=recipient,
                recipient_sha256=recipient_sha, age=age, age_sha256=PIN[target][4], version=version)
            phase = "ciphertext-inspection"
            inspect_ciphertext(inspector, PIN[target][5], ciphertext)
            phase = "envelope-binding"
            bind_envelope(env, expected, ciphertext, envelope)
        phase = "receipt-write"
        raw = canonical(envelope)
        with proof.open("xb") as output:
            output.write(raw)
        require(read_small(proof, 8192) == raw, "envelope readback failed")
        phase = "marker-output"
        with open(env["GITHUB_OUTPUT"], "a", encoding="utf-8", newline="\n") as output:
            output.write("envelope_sha256=" + hashlib.sha256(raw).hexdigest() + "\n")
        print("PIXH_ENCRYPTED_TARGET_V1 " + raw.decode("ascii").rstrip("\n"), flush=True)

    except Exception:
        raise HandoffRefusal(phase) from None

def record_artifact(env):
    phase = "scope"
    try:
        expected = scope(env)
        target, run, attempt = (expected[k] for k in ("target", "runId", "runAttempt"))
        phase = "record-input"
        temp = Path(env["RUNNER_TEMP"]).resolve(strict=True)
        ciphertext, proof = output_paths(temp, target)
        raw = read_small(proof, 8192)
        envelope = strict_json(raw)
        require(canonical(envelope) == raw and hashlib.sha256(raw).hexdigest() ==
                env.get("PIXH_ENVELOPE_SHA256"), "trusted envelope changed after upload")
        phase = "envelope-binding"
        bind_envelope(env, expected, ciphertext, envelope)
        phase = "record-identity"
        identifier = env.get("PIXH_ARTIFACT_ID", "")
        archive_sha = env.get("PIXH_ARTIFACT_DIGEST", "").removeprefix("sha256:")
        version=version_for_intent(env["PIXH_HANDOFF_INTENT"])
        name = f"pixh-encrypted-v{version}-{run}-{attempt}-{target}"
        require(POSITIVE.fullmatch(identifier) and len(identifier) <= 19
                and HEX64.fullmatch(archive_sha) and env.get("PIXH_ARTIFACT_NAME") == name,
                "invalid exact upload receipt")
        phase = "marker-output"
        marker = {"schema": "pixh-encrypted-actions-artifact-v1", **expected,
                  "artifactName": name, "artifactId": int(identifier),
                  "artifactSha256": archive_sha, "envelopeSha256": hashlib.sha256(raw).hexdigest()}
        print("PIXH_ENCRYPTED_ARTIFACT_V1 " + canonical(marker).decode("ascii").rstrip("\n"), flush=True)

    except Exception:
        raise HandoffRefusal(phase) from None

class HandoffRefusal(ValueError):
    """A fixed local phase only; never includes the original exception."""

HANDOFF_PHASES = frozenset((
    "scope","staged-input","handoff-verification","recipient-policy","ciphertext-destination",
    "handoff-write","pinned-tool-download","pinned-tool-validation","encrypt-target",
    "ciphertext-inspection","envelope-binding","receipt-write","marker-output",
    "record-input","record-identity",
))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("encrypt", "record"))
    args = parser.parse_args()
    try:
        (encrypt if args.mode == "encrypt" else record_artifact)(os.environ)
    except Exception as exc:
        # A strictly enumerated local phase is sufficient to locate refusal;
        # never expose original exception values, paths, recipients or env.
        phase=exc.args[0] if isinstance(exc,HandoffRefusal) and len(exc.args)==1 else "unknown"
        if type(phase) is not str or phase not in HANDOFF_PHASES:
            phase="unknown"
        print("Hosted ciphertext handoff refused. phase="+phase, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
