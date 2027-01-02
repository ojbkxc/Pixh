"""Canonical source-lock notice resources and actual extracted-byte readback.

Package all observed original notice material once; the full Cargo.lock universe
is intentionally NOT described as the final linked runtime dependency graph.
Reuse scripts/verify_installer_notices.py for manifest/reference integrity.
"""
from dataclasses import dataclass
import hashlib
import json
import posixpath
from pathlib import Path, PurePosixPath
import re
import shutil
import subprocess
import sys

PREFIX = "pixh-notices/"
NOTICE_DIR = PREFIX + "rust"
PROJECT_LICENSE = PREFIX + "LICENSE"
MANIFEST_NAMES = {"manifest.json", "repository-supplement.json", "remaining-source-evidence.json"}
MAX_FILES = 4096
MAX_TOTAL = 32 * 1024 * 1024


@dataclass
class NoticePlan:
    resources: dict
    files: dict
    expected: dict
    verifier: Path
    inventory_sha256: str
    pi_archive: tuple | None = None


def require(condition, code):
    if not condition:
        raise ValueError(code)


def digest(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def rows(result):
    return {r["path"]:(r["bytes"],r["sha256"]) for r in result["inventory"] if r["path"].startswith(PREFIX)}


# Parse only the verifier's bounded, fixed-code refusal report. Never expose
# subprocess arguments, paths, arbitrary stdout/stderr, or exception strings.
REFUSAL_CODES = {
    "archive-gap-list",
    "archive-manifest-scope",
    "archive-notice-list",
    "candidate-byte-limit",
    "candidate-directory-changed",
    "candidate-directory-limit",
    "candidate-entry-limit",
    "candidate-file-changed",
    "candidate-file-limit",
    "candidate-file-opened-state-mismatch",
    "candidate-file-opened-attributes-mismatch",
    "candidate-file-opened-attributes-unavailable",
    "candidate-file-opened-birthtime-mismatch",
    "candidate-file-opened-birthtime-unavailable",
    "candidate-file-opened-ctime-mismatch",
    "candidate-file-opened-ctime-semantics-mismatch",
    "candidate-file-opened-dev-mismatch",
    "candidate-file-opened-identity-unavailable",
    "candidate-file-opened-ino-mismatch",
    "candidate-file-opened-mode-mismatch",
    "candidate-file-opened-mtime-mismatch",
    "candidate-file-opened-nlink-mismatch",
    "candidate-file-opened-size-mismatch",
    "candidate-file-size",
    "candidate-root-not-absolute",
    "duplicate-manifest-json-key",
    "invalid-expected-hashes",
    "invalid-or-unavailable-candidate",
    "invalid-project-license-expectation",
    "nonordinary-candidate-entry",
    "notice-git-blob-mismatch",
    "notice-manifest-changed",
    "notice-manifest-hash",
    "notice-package-count",
    "notice-package-duplicate",
    "notice-package-identity",
    "notice-ref-count",
    "notice-ref-invalid",
    "notice-text-missing-or-mismatch",
    "notice-total-size",
    "portable-path-collision",
    "project-license-byte-mismatch",
    "project-license-expectation-pair",
    "redirected-candidate-entry",
    "remaining-source-binding",
    "remaining-source-depth",
    "remaining-source-gap-mismatch",
    "remaining-source-gap-scope",
    "remaining-source-storage",
    "repository-supplement-binding",
    "supplement-gap-mismatch",
    "supplement-gap-scope",
    "unbound-notice-text",
    "unbound-remaining-source-evidence",
    "unsafe-archive-path",
    "unsafe-portable-path",
    "unsupported-platform",
}


def verifier_refusal(stdout):
    if not isinstance(stdout, bytes) or len(stdout) > 4096:
        return "notice-verifier-unavailable"
    try:
        report = json.loads(stdout)
    except (ValueError, UnicodeError, RecursionError):
        return "notice-verifier-unavailable"
    if (type(report) is dict and set(report) == {"status", "code", "licenseComplianceVerified"}
            and report["status"] == "refused" and report["licenseComplianceVerified"] is False
            and type(report["code"]) is str and report["code"] in REFUSAL_CODES):
        return report["code"]
    return "notice-verifier-unavailable"


def audit(root, plan, platform):
    args = [sys.executable, str(plan.verifier), "--candidate", str(root.resolve(strict=True)),
            "--platform", platform, "--notice-dir", NOTICE_DIR,
            "--project-license-path", PROJECT_LICENSE, "--project-license-sha256", plan.expected["license"]]
    for k in ("lock", "archive", "supplement", "remaining"):
        if k in plan.expected:
            args += ["--"+k+"-sha256", plan.expected[k]]
    try:
        run = subprocess.run(args, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False, timeout=120)
    except subprocess.TimeoutExpired:
        raise ValueError("notice-verifier-timeout") from None
    except OSError:
        raise ValueError("notice-verifier-unavailable") from None
    if run.returncode != 0:
        raise ValueError("notice-verifier-refused:" + verifier_refusal(run.stdout))
    try:
        result = json.loads(run.stdout)
    except (ValueError, UnicodeError, RecursionError):
        raise ValueError("notice-verifier-invalid-result") from None
    require(type(result) is dict, "notice-verifier-invalid-result")
    require(result.get("status") == "candidate-notice-bytes-and-resource-inventory-verified" and
            result.get("licenseComplianceVerified") is False and
            result.get("projectLicense", {}).get("verified") is True, "notice-audit")
    return result


def prepare_notice_resources(source, stage, platform):
    # Use exact tracked paths only, never arbitrary files found in a source directory.
    tracked = subprocess.run(["git","ls-files","-z","--","LICENSE","third-party-notices/rust"],
                             cwd=source, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=True).stdout.decode().split("\0")
    tracked = [p for p in tracked if p]
    require(len(tracked)==len(set(tracked)) and len(tracked)<=MAX_FILES, "notice-source-count")
    require("LICENSE" in tracked, "project-license-missing")
    stage.mkdir()
    resources={}
    source_rows={}
    count=0
    manifests=set()
    for name in tracked:
        if name=="LICENSE":
            target=PROJECT_LICENSE
        else:
            tail=name.removeprefix("third-party-notices/rust/")
            if tail in MANIFEST_NAMES:
                manifests.add(tail)
            elif not re.fullmatch(r"texts/[a-f0-9]{64}\.txt",tail):
                raise ValueError("unexpected-tracked-notice-path")
            target=NOTICE_DIR+"/"+tail
        original=source/name
        require(original.is_file() and not original.is_symlink() and
                original.resolve(strict=True)==original.absolute(),"redirected-source-notice")
        size=original.stat().st_size
        count+=size
        require(size>0 and count<=MAX_TOTAL, "notice-source-limit")
        staged=stage/target
        staged.parent.mkdir(parents=True,exist_ok=True)
        shutil.copyfile(original,staged)
        sha=digest(original)
        require(staged.stat().st_size==size and digest(staged)==sha,"notice-stage-byte-mismatch")
        resources[staged.as_posix()]=target
        source_rows[target]=(size,sha)
    require({"manifest.json","repository-supplement.json"}<=manifests,"notice-manifests-missing")
    expected={"lock":digest(source/"Cargo.lock"),"archive":source_rows[NOTICE_DIR+"/manifest.json"][1],
              "supplement":source_rows[NOTICE_DIR+"/repository-supplement.json"][1],"license":source_rows[PROJECT_LICENSE][1]}
    if "remaining-source-evidence.json" in manifests:
        expected["remaining"]=source_rows[NOTICE_DIR+"/remaining-source-evidence.json"][1]
    inventory_sha=hashlib.sha256(json.dumps(sorted(source_rows.items()),separators=(",",":")).encode()).hexdigest()
    plan=NoticePlan(resources,source_rows,expected,source/"scripts/verify_installer_notices.py",inventory_sha)
    require(rows(audit(stage,plan,platform))==source_rows,"source-notice-inventory-mismatch")
    return plan


PI_ARCHIVE = "Pixh-pi.zip"


def verify_pi_resource(candidate_root, plan):
    expected = getattr(plan, "pi_archive", None)
    if expected is None:
        return
    path = candidate_root / PI_ARCHIVE
    require(path.is_file() and not path.is_symlink() and
            not getattr(path.lstat(), "st_file_attributes", 0) & 0x400 and
            path.stat().st_size == expected[0] and digest(path) == expected[1],
            "packaged-pi-runtime-mismatch")


def verify_notice_readback(candidate_root, plan, platform):
    verify_pi_resource(candidate_root, plan)
    result=audit(candidate_root,plan,platform)
    require(rows(result)==plan.files,"packaged-notice-inventory-mismatch")
    n=result["notices"]
    return {"scope":"actual-package-notice-resource-subset-not-linked-runtime-graph",
            "inventorySha256":plan.inventory_sha256,"files":len(plan.files),
            "bytes":sum(r[0] for r in plan.files.values()),"projectLicenseVerified":True,
            "distinctOriginalNoticeTexts":n["verifiedDistinctTextFiles"],
            "archiveOriginalNoticeAbsences":n["archiveOriginalNoticeAbsences"],
            "remainingSourceEvidenceRows":n["remainingSourceEvidenceRows"],
            "licenseComplianceVerified":False}


def notice_dirs(plan):
    return {str(parent) for name in plan.files for parent in PurePosixPath(name).parents if str(parent)!="."}


def extract_deb_notice_member(tar, item, destination, plan, seen):
    raw=item.name
    name=raw.removeprefix("./").rstrip("/")
    prefix="usr/lib/Pixh/"
    ancestors={"usr","usr/lib","usr/lib/Pixh"}
    normalized=posixpath.normpath(raw.replace("\\","/")).lstrip("/")
    notice_target=(prefix+PREFIX).rstrip("/")
    normalized_folded=normalized.casefold()
    target_folded=notice_target.casefold()
    if not (normalized_folded in {a.casefold() for a in ancestors} or
            normalized_folded==target_folded or normalized_folded.startswith(target_folded+"/") or
            "pixh-notices" in raw.casefold()):
        return
    require(name==normalized and not raw.startswith("/") and "\\" not in raw and
            all(p not in ("",".","..") for p in name.split("/")),"unsafe-deb-notice-alias")
    if name in ancestors:
        require(item.isdir(),"unsafe-deb-notice-ancestor")
        return
    require(name==notice_target or name.startswith(notice_target+"/"),"unexpected-deb-notice-prefix")
    rel=name.removeprefix(prefix)
    if rel in notice_dirs(plan):
        require(item.isdir(), "unsafe-deb-notice-dir")
        return
    require(rel in plan.files and rel not in seen and item.isfile() and item.size==plan.files[rel][0],"unexpected-deb-notice-member")
    path=destination/rel
    path.parent.mkdir(parents=True,exist_ok=True)
    with path.open("xb") as file:
        shutil.copyfileobj(tar.extractfile(item),file)
    seen.add(rel)


def nsis_member_types(listing):
    members={}
    current=None
    for line in listing.splitlines():
        if line.startswith("Path = "):
            current=line[len("Path = "):]
            members.setdefault(current,{})
        elif current is not None and " = " in line:
            key,value=line.split(" = ",1)
            if key in ("Symbolic Link","Hard Link","Folder"):
                members[current][key]=value
    return members


def extract_nsis_notices(seven, artifact, members, work, plan, command, member_types=None):
    # 7-Zip exposes either relative paths or $INSTDIR paths. One layout only,
    # exact safe member names, no wildcards and no broad tree extraction.
    selected={}
    layout=None
    directories=notice_dirs(plan)
    for raw in members:
        normal=raw.replace("\\","/").rstrip("/")
        prefix="$INSTDIR/" if normal.startswith("$INSTDIR/") else ""
        rel=normal.removeprefix(prefix)
        canonical=posixpath.normpath(rel)
        if "pixh-notices" in rel.casefold() or canonical.casefold()=="pixh-notices" or canonical.casefold().startswith(PREFIX):
            require(rel==canonical and (rel=="pixh-notices" or rel.startswith(PREFIX)) and
                    all(p not in ("",".","..") for p in rel.split("/")),"unsafe-nsis-notice-alias")
            meta=(member_types or {}).get(raw,{})
            require(not meta.get("Symbolic Link") and not meta.get("Hard Link"),"linked-nsis-notice-member")
            if rel in directories:
                require(meta.get("Folder","+")!="-" ,"nsis-notice-ancestor-not-directory")
                continue
            require(meta.get("Folder","-")!="+", "nsis-notice-member-not-file")
            require(rel in plan.files and rel not in selected,"unexpected-nsis-notice-member")
            require(layout is None or layout==prefix,"mixed-nsis-resource-layout")
            layout=prefix
            selected[rel]=raw
    require(set(selected)==set(plan.files),"nsis-notice-member-missing")
    if getattr(plan, "pi_archive", None) is not None:
        matches = [m for m in members if posixpath.basename(m.replace(chr(92), "/")).casefold() == PI_ARCHIVE.casefold()]
        require(len(matches) == 1 and matches[0].replace(chr(92), "/") == layout + PI_ARCHIVE,
                "nsis-pi-runtime-member")
        meta = (member_types or {}).get(matches[0], {})
        require(not meta.get("Symbolic Link") and not meta.get("Hard Link") and
                meta.get("Folder", "-") != "+", "nsis-pi-runtime-type")
        selected[PI_ARCHIVE] = matches[0]
    extraction=work/"notice-readback"
    extraction.mkdir()
    listfile=work/"notice-members.txt"
    listfile.write_text("\n".join(selected.values())+"\n",encoding="utf-8")
    command(seven,"x","-y","-spd","-scsUTF-8","-o"+str(extraction),str(artifact),"@"+str(listfile))
    candidate_root=extraction/("$INSTDIR" if layout else "")
    return verify_notice_readback(candidate_root,plan,"windows")
