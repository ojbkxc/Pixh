"""Private unsigned candidate packaging on an isolated native CI runner.

No public uploads, installer execution, credentials, or updater activation.
All platform adapters produce the same evidence after comparing the package's
embedded executable with the exact separately compiled normal release binary.
The workflow must first pass the dedicated native feature smoke; that smoke
binary is not the candidate executable.
"""
from repo_identity import same_repository
from target_policy import POLICY, ARTIFACT_EXTENSIONS
import argparse
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import stat
import struct
import subprocess
import sys
import tarfile
import tempfile

from private_notice_resources import (prepare_notice_resources, extract_deb_notice_member,
    extract_nsis_notices, verify_notice_readback, nsis_member_types)

ROOT = Path(__file__).resolve().parent.parent
CLI = "@tauri-apps/cli@2.12.1"
LIMIT = 2 * 1024 * 1024 * 1024


def require(ok, code):
    if not ok:
        raise ValueError(code)

def command(*args, cwd=ROOT):
    return subprocess.run(args, cwd=cwd, check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE).stdout

def assert_bundle_source_clean(root=ROOT):
    """Retain strict fail-closed git status, showing only safe path/hash metadata."""
    if not command("git", "status", "--porcelain", "--untracked-files=no", cwd=root):
        return
    # Only tracked/index changes from git, no raw file contents or diffs.
    # The prior checkout was clean; HEAD is the before Git blob.
    diagnostic = {"status":"bundle-mutated-source","trackedChanges":[],"omittedChanges":0}
    try:
        names = command("git", "diff", "--name-only", "--no-renames", "-z", "HEAD", "--", cwd=root).split(b"\0")
        for raw in (x for x in names if x):
            if len(diagnostic["trackedChanges"]) >= 32 or not re.fullmatch(rb"[A-Za-z0-9._/-]{1,240}",raw):
                diagnostic["omittedChanges"] += 1
                continue
            name=raw.decode("ascii")
            if name.startswith("/") or any(p in ("",".","..") for p in name.split("/")):
                diagnostic["omittedChanges"] += 1
                continue
            before=subprocess.run(["git","rev-parse","--verify","HEAD:"+name],cwd=root,
                                  stdout=subprocess.PIPE,stderr=subprocess.DEVNULL)
            prior=before.stdout.decode().strip() if before.returncode==0 else None
            # Never inspect symlinks, reparse points or redirected parents.
            path=root/name
            current=None
            try:
                meta=path.lstat()
                if stat.S_ISREG(meta.st_mode) and not getattr(meta,"st_file_attributes",0)&0x400 and path.resolve(strict=True)==path.absolute():
                    current=command("git","hash-object","--no-filters","--",name,cwd=root).decode().strip()
            except (OSError,subprocess.CalledProcessError):
                pass
            # Working blob is raw bytes; no Git filters, no writes.
            diagnostic["trackedChanges"].append({"path":name,
                "headBlob":prior if prior and re.fullmatch("[0-9a-f]{40}",prior) else None,
                "workingBlobRaw":current if current and re.fullmatch("[0-9a-f]{40}",current) else None})
    except (OSError,subprocess.CalledProcessError,UnicodeError):
        diagnostic["detailsUnavailable"]=True
    print(json.dumps(diagnostic,separators=(",",":")),file=sys.stderr)
    raise ValueError("bundle-mutated-source")

def file_digest(path):
    meta = path.lstat()
    require(stat.S_ISREG(meta.st_mode) and not getattr(meta, "st_file_attributes", 0) & 0x400, "not-regular")
    require(0 < meta.st_size <= LIMIT, "file-limit")
    with path.open("rb") as file:
        digest = hashlib.file_digest(file, "sha256").hexdigest()
    require(path.stat().st_size == meta.st_size, "size-changed")
    return meta.st_size, digest

def assert_arch(path, platform):
    with path.open("rb") as file:
        head = file.read(64)
        if platform == "linux-x64":
            require(len(head) >= 20 and head[:6] == b"\x7fELF\x02\x01" and struct.unpack_from("<H", head, 18)[0] == 62, "not-linux-x64")
        elif platform == "windows-x64":
            require(len(head) == 64 and head[:2] == b"MZ", "not-pe")
            pos = struct.unpack_from("<I", head, 60)[0]
            require(64 <= pos <= 1024 * 1024, "bad-pe-offset")
            file.seek(pos)
            pe = file.read(6)
            require(pe == b"PE\0\0\x64\x86", "not-windows-x64")
        else:
            expected = b"x86_64" if platform == "macos-x64" else b"arm64"
            require(command("lipo", "-archs", str(path)).strip() == expected, "not-exact-macos-architecture")

def inspect_deb(artifact, work, version, notice_plan=None):
    require(command("dpkg-deb", "-f", str(artifact), "Architecture").strip() == b"amd64", "deb-architecture")
    require(command("dpkg-deb", "-f", str(artifact), "Version").decode().strip() == version, "deb-version")
    out = work / "pixh"
    count = 0
    notice_seen = set()
    notice_root = work / "notice-readback"
    if notice_plan is not None:
        notice_root.mkdir()
    proc = subprocess.Popen(["dpkg-deb", "--fsys-tarfile", str(artifact)], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    try:
        with tarfile.open(fileobj=proc.stdout, mode="r|*") as tar:
            for item in tar:
                # Read only this exact payload member, never extract a tree.
                if item.name in ("./usr/bin/pixh", "usr/bin/pixh"):
                    require(item.isfile() and 0 < item.size <= LIMIT and count == 0, "deb-payload-member")
                    with out.open("xb") as file:
                        shutil.copyfileobj(tar.extractfile(item), file)
                    count += 1
                if notice_plan is not None:
                    extract_deb_notice_member(tar,item,notice_root,notice_plan,notice_seen)
        proc.stdout.close()
        require(proc.wait() == 0 and count == 1, "deb-payload-missing")
        if notice_plan is not None:
            require(notice_seen == set(notice_plan.files), "deb-notice-member-missing")
    finally:
        proc.stdout.close()
        if proc.poll() is None:
            proc.kill()
            proc.wait()
    return out

def inspect_nsis(artifact, work, notice_plan=None):
    seven = shutil.which("7z") or str(Path(os.environ["ProgramFiles"]) / "7-Zip" / "7z.exe")
    listing = command(seven, "l", "-slt", "-ba", str(artifact)).decode("utf-8", "strict")
    members = [line[len("Path = "):] for line in listing.splitlines() if line.startswith("Path = ")]
    exact = [m for m in members if m.replace("\\", "/") in ("pixh.exe", "$INSTDIR/pixh.exe")]
    require(len(exact) == 1, "nsis-payload-missing-or-ambiguous")
    out = work / "pixh.exe"
    # -spd disables wildcard interpretation. Stream a single member to a new file.
    with out.open("xb") as file:
        proc = subprocess.run([seven, "x", "-so", "-spd", str(artifact), exact[0]], stdout=file, stderr=subprocess.PIPE)
    require(proc.returncode == 0, "nsis-readback")
    if notice_plan is not None:
        return out, extract_nsis_notices(seven,artifact,members,work,notice_plan,command,nsis_member_types(listing))
    return out

def inspect_dmg(artifact, work, identity, platform, expected_digest, copy_app=False, notice_plan=None,
                *, published_native_sha=None):
    # Existing candidate build callers still require the exact size+SHA
    # tuple from their compiled normal binary. Only the independently
    # validated public audit supplies the original release receipt SHA
    # without size; derive the actual tuple after matching that hash.
    if published_native_sha is not None:
        require(expected_digest is None and isinstance(published_native_sha,str) and
                re.fullmatch("[0-9a-f]{64}",published_native_sha), "public-dmg-native-hash")
    else:
        require(isinstance(expected_digest,tuple) and len(expected_digest)==2, "dmg-native-digest")
    mount = work / "mount"
    mount.mkdir()
    command("hdiutil", "attach", "-readonly", "-nobrowse", "-mountpoint", str(mount), str(artifact))
    try:
        app = mount / "Pixh.app"
        contents = app / "Contents"
        with (contents / "Info.plist").open("rb") as file:
            info = plistlib.load(file)
        require(info.get("CFBundleIdentifier") == identity["appIdentifier"] and
                info.get("CFBundleShortVersionString") == identity["version"] and
                info.get("CFBundleExecutable") == "pixh", "dmg-app-metadata")
        native = contents / "MacOS" / "pixh"
        actual_digest = file_digest(native)
        if published_native_sha is not None:
            require(actual_digest[1] == published_native_sha, "public-dmg-native-byte-mismatch")
            expected_digest = actual_digest
        else:
            require(actual_digest == expected_digest, "dmg-native-byte-mismatch")
        assert_arch(native, platform)
        notice_result = verify_notice_readback(contents/"Resources",notice_plan,"macos") if notice_plan is not None else None
        copied = None
        if copy_app:
            destination = work / "Pixh.app"
            require(not destination.exists(), "private-app-destination-exists")
            command("ditto", str(app), str(destination))
            copied = destination / "Contents" / "MacOS" / "pixh"
            require(file_digest(copied) == expected_digest, "dmg-copied-native-mismatch")
            if notice_plan is not None:
                require(verify_notice_readback(destination/"Contents"/"Resources",notice_plan,"macos")==notice_result,"copied-dmg-notices-mismatch")
        return (copied,notice_result) if notice_plan is not None else copied
    finally:
        command("hdiutil", "detach", str(mount))


def inspect_package_payload(artifact, work, identity, platform, notice_plan, *,
                            expected_digest=None, published_native_sha=None, copy_app=False):
    """Read back one package with either a compiled tuple or a pinned public SHA.

    Callers establish their own source/asset/job authority before reaching this
    common inspector. A public SHA-only audit must copy the macOS app so its
    actual native size and bytes can be independently checked after detaching.
    The private exact-tuple path may inspect a mounted DMG without copying it.
    """
    require(platform in POLICY and notice_plan is not None, "package-inspection-target")
    exact = expected_digest is not None
    if exact:
        require(published_native_sha is None and type(expected_digest) is tuple
                and len(expected_digest) == 2 and type(expected_digest[0]) is int
                and 0 < expected_digest[0] <= LIMIT
                and isinstance(expected_digest[1], str)
                and re.fullmatch("[0-9a-f]{64}", expected_digest[1]),
                "package-inspection-compiled-digest")
    else:
        require(isinstance(published_native_sha, str)
                and re.fullmatch("[0-9a-f]{64}", published_native_sha),
                "package-inspection-public-digest")
    _, _, _, bundle = POLICY[platform]
    if bundle == "deb":
        payload = inspect_deb(artifact, work, identity["version"], notice_plan)
        notices = verify_notice_readback(work / "notice-readback", notice_plan, "linux")
    elif bundle == "nsis":
        payload, notices = inspect_nsis(artifact, work, notice_plan)
    else:
        require(bundle == "dmg", "package-inspection-bundle")
        require(exact or copy_app, "package-inspection-public-dmg-copy")
        payload, notices = inspect_dmg(artifact, work, identity, platform,
                                       expected_digest, copy_app, notice_plan,
                                       published_native_sha=published_native_sha)
        if exact:
            # inspect_dmg validated the mounted native architecture and exact
            # tuple, plus the copied payload/notice bytes when requested.
            require((payload is not None) == copy_app, "package-inspection-dmg-copy")
            return payload, expected_digest, notices

    assert_arch(payload, platform)
    actual = file_digest(payload)
    if exact:
        require(actual == expected_digest, f"{bundle}-payload-byte-mismatch")
    else:
        require(actual[1] == published_native_sha, "public-audit-native-digest")
    return payload, actual, notices


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--platform", required=True, choices=POLICY)
    parser.add_argument("--normal-launch", action="store_true")
    parser.add_argument("--system-install", action="store_true", help="explicit isolated hosted-runner install gate")
    product_flags=parser.add_mutually_exclusive_group()
    product_flags.add_argument("--model-runtime-product", action="store_true", help="require exact same-job native model feature build receipt")
    product_flags.add_argument("--reset-team-product", action="store_true", help="require exact fresh-reset native team product build receipt")
    product_flags.add_argument("--team-execution-acceptance", action="store_true",
                               help="private exact team-execution build/install startup acceptance only")
    parser.add_argument("--team-execution-loopback",action="store_true",
                        help="explicit Linux isolated native UI proof while exact package is installed")
    product_flags.add_argument("--windows-combined-acceptance",action="store_true")
    product_flags.add_argument("--linux-lsp-acceptance",action="store_true")
    args = parser.parse_args()
    from windows_combined_acceptance import requested as combined_requested, is_context as combined_context
    from linux_lsp_acceptance import requested as lsp_requested, is_context as lsp_context
    require(args.linux_lsp_acceptance is lsp_requested(os.environ)
            and (not args.linux_lsp_acceptance or (args.system_install and args.normal_launch
                 and args.platform=="linux-x64")),"candidate-linux-lsp-mode")
    require(args.windows_combined_acceptance is combined_requested(os.environ)
            and (not args.windows_combined_acceptance or (args.system_install and args.normal_launch
                 and args.platform=="windows-x64")),"candidate-windows-combined-mode")
    require(args.team_execution_loopback is (os.environ.get("PIXH_RUN_INSTALLED_TEAM_LOOPBACK")=="1")
            and (not args.team_execution_loopback or
                 (args.team_execution_acceptance and args.system_install and args.platform=="linux-x64")),
            "candidate-team-loopback-mode")
    from team_execution_acceptance import LINUX_ATSPI_ENTRYPOINT, MAC_AX_ENTRYPOINT, WIN_PREFLIGHT_ENTRYPOINT, WIN_UIA_ENTRYPOINT, WIN_UIA_DENIAL_ENTRYPOINT
    from team_execution_linux_atspi_preflight import ENV as LINUX_ATSPI_ENV, INTENT as LINUX_ATSPI_INTENT
    linux_atspi_requested=os.environ.get(LINUX_ATSPI_ENV)==LINUX_ATSPI_INTENT
    require((LINUX_ATSPI_ENV not in os.environ or linux_atspi_requested) and
            (not linux_atspi_requested or (args.team_execution_acceptance and args.system_install and
             args.platform=="linux-x64" and not args.team_execution_loopback)),
            "candidate-linux-atspi-preflight-mode")
    from team_execution_windows_uia_preflight import INTENT as WIN_UIA_INTENT, DENIAL_INTENT as WIN_UIA_DENIAL_INTENT
    from team_execution_windows_preflight import INTENT as WIN_PREFLIGHT_INTENT
    from team_execution_macos_ax_preflight import INTENT_PREFLIGHT
    mac_ax_requested=os.environ.get("PIXH_MAC_TEAM_AX_PREFLIGHT_INTENT")==INTENT_PREFLIGHT
    require(("PIXH_MAC_TEAM_AX_PREFLIGHT_INTENT" not in os.environ or mac_ax_requested) and
            (not mac_ax_requested or (args.team_execution_acceptance and args.system_install and
             args.platform in ("macos-x64","macos-arm64"))),"candidate-macos-ax-preflight-mode")
    win_preflight_requested=os.environ.get("PIXH_RUN_INSTALLED_TEAM_WINDOWS_PREFLIGHT")==WIN_PREFLIGHT_INTENT
    require(("PIXH_RUN_INSTALLED_TEAM_WINDOWS_PREFLIGHT" not in os.environ or win_preflight_requested) and
            (not win_preflight_requested or (args.team_execution_acceptance and args.system_install and
             args.platform=="windows-x64")),"candidate-windows-modal-preflight-mode")
    win_uia_denial_requested=os.environ.get("PIXH_WINDOWS_TEAM_UIA_PREFLIGHT_INTENT")==WIN_UIA_DENIAL_INTENT
    win_uia_requested=os.environ.get("PIXH_WINDOWS_TEAM_UIA_PREFLIGHT_INTENT") in (WIN_UIA_INTENT,WIN_UIA_DENIAL_INTENT)
    require(("PIXH_WINDOWS_TEAM_UIA_PREFLIGHT_INTENT" not in os.environ or win_uia_requested) and
            (not win_uia_requested or (args.team_execution_acceptance and args.system_install and
             args.platform=="windows-x64" and not win_preflight_requested)),"candidate-windows-uia-mode")
    from private_product_build import reset_requested, reset_context, execution_requested, execution_context
    require(args.reset_team_product is reset_requested(os.environ),"candidate-reset-product-mode")
    require(args.team_execution_acceptance is execution_requested(os.environ),
            "candidate-execution-acceptance-mode")
    product_requested=args.model_runtime_product or args.reset_team_product or args.team_execution_acceptance or args.windows_combined_acceptance or args.linux_lsp_acceptance
    require(not args.reset_team_product or args.system_install,"reset-product-requires-system-install")
    require(not args.team_execution_acceptance or args.system_install,
            "execution-acceptance-requires-system-install")
    require(not args.system_install or args.normal_launch, "system-install-requires-normal-launch")
    require(not product_requested or args.normal_launch, "product-requires-normal-launch")
    platform = args.platform
    host_os, arch, triple, bundle = POLICY[platform]
    source = os.environ["GITHUB_SHA"]
    require(same_repository(os.environ.get("GITHUB_REPOSITORY")) and os.environ.get("CI") == "true", "not-pixh-ci")
    require(os.environ.get("RUNNER_OS") == host_os and os.environ.get("RUNNER_ARCH") == arch, "runner-architecture")
    require(re.fullmatch("[0-9a-f]{40}", source) and command("git", "rev-parse", "HEAD").decode().strip() == source, "source-mismatch")
    tree = command("git", "rev-parse", "HEAD^{tree}").decode().strip()
    require(re.fullmatch("[0-9a-f]{40}", tree) and not command("git", "status", "--porcelain", "--untracked-files=no"), "source-not-clean")
    require(f"host: {triple}" in command("rustc", "-vV").decode().splitlines(), "rust-host")
    signing_names = {"APPLE_CERTIFICATE", "APPLE_CERTIFICATE_PASSWORD", "APPLE_SIGNING_IDENTITY", "APPLE_ID", "APPLE_PASSWORD", "APPLE_TEAM_ID", "APPLE_API_KEY", "APPLE_API_ISSUER", "WINDOWS_CERTIFICATE", "WINDOWS_CERTIFICATE_PASSWORD"}
    require(not any(key.startswith("TAURI_SIGNING_") or key in signing_names for key in os.environ), "unexpected-signing-environment")
    ident = json.loads((ROOT / "release/identity.json").read_text())
    conf = json.loads((ROOT / "apps/desktop/src-tauri/tauri.conf.json").read_text())
    require(ident["publication"] == {"state":"disabled","updateEndpoint":None,"updaterPublicKey":None,"signingEnabled":False}, "publication-not-disabled")
    require(conf["productName"] == ident["product"] == "Pixh", "base-product")
    require(conf["bundle"]["active"] is False and conf["bundle"]["createUpdaterArtifacts"] is False and conf["version"] == ident["version"] and conf["identifier"] == ident["appIdentifier"], "base-config")
    extension = ident["artifactExtensions"][platform]
    require(ARTIFACT_EXTENSIONS[platform] == extension, "bundle-format-policy")
    target = Path(json.loads(command("cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"))["target_directory"])
    native = target / "release" / ("pixh.exe" if host_os == "Windows" else "pixh")
    before = file_digest(native)
    assert_arch(native, platform)
    product = None
    if product_requested:
        from private_product_build import verify_product_build
        product = verify_product_build(platform, native, source, tree, before)
        require(combined_context(product) is args.windows_combined_acceptance,"candidate-windows-combined-receipt-mode")
        require(lsp_context(product) is args.linux_lsp_acceptance,"candidate-linux-lsp-receipt-mode")
        require(reset_context(product) is args.reset_team_product,"candidate-product-receipt-mode")
        require(execution_context(product) is args.team_execution_acceptance,
                "candidate-execution-acceptance-receipt-mode")
        if args.team_execution_acceptance:
            require(type(product.get("linuxLoopbackRequested")) is bool
                    and args.team_execution_loopback is (platform=="linux-x64" and product["linuxLoopbackRequested"]),
                    "candidate-team-loopback-dispatch")
            require(linux_atspi_requested is (product.get("entrypoint")==LINUX_ATSPI_ENTRYPOINT),
                    "candidate-linux-atspi-preflight-dispatch")
            require(mac_ax_requested is (product.get("entrypoint")==MAC_AX_ENTRYPOINT),
                    "candidate-macos-ax-preflight-dispatch")
            require(win_preflight_requested is (product.get("entrypoint")==WIN_PREFLIGHT_ENTRYPOINT),
                    "candidate-windows-modal-preflight-dispatch")
            require(win_uia_requested is (product.get("entrypoint") in (WIN_UIA_ENTRYPOINT,WIN_UIA_DENIAL_ENTRYPOINT)) and
                    win_uia_denial_requested is (product.get("entrypoint")==WIN_UIA_DENIAL_ENTRYPOINT),
                    "candidate-windows-uia-dispatch")
    bundle_dir = target / "release" / "bundle" / bundle
    require(not bundle_dir.exists() or not any(bundle_dir.iterdir()), "stale-bundle-directory")
    # Bundle only the normal release executable, not the dedicated smoke feature binary.
    # Override only in this invocation, and never enable updater artifacts.
    overlay = {"bundle":{"active":True,"createUpdaterArtifacts":False}}
    npx = shutil.which("npx.cmd" if host_os == "Windows" else "npx")
    require(npx is not None, "tauri-cli-missing")
    cli = [npx, "--yes", "--package", CLI, "tauri"]
    app_dir = ROOT / "apps/desktop"
    require(command(*cli, "--version", cwd=app_dir).decode().strip() == "tauri-cli 2.12.1", "tauri-cli-version")
    with tempfile.TemporaryDirectory(prefix="pixh-bundle-config-", dir=os.environ["RUNNER_TEMP"]) as config_dir:
        config_root = Path(config_dir)
        notice_plan = prepare_notice_resources(ROOT,config_root/"notice-stage",host_os.lower())
        overlay["bundle"]["resources"] = notice_plan.resources
        if host_os == "macOS":
            # Existing product artwork is preserved; prepare the required ICNS container.
            iconset = config_root / "Pixh.iconset"
            iconset.mkdir()
            image = ROOT / "apps/desktop/src-tauri/icons/icon.png"
            for dimension in (16, 32, 128, 256, 512):
                for scale in (1, 2):
                    name = f"icon_{dimension}x{dimension}" + ("@2x" if scale == 2 else "") + ".png"
                    pixels = dimension * scale
                    command("sips", "-z", str(pixels), str(pixels), str(image), "--out", str(iconset / name))
            icns = config_root / "Pixh.icns"
            command("iconutil", "-c", "icns", str(iconset), "-o", str(icns))
            overlay["bundle"]["icon"] = [str(icns)]
        config = config_root / "candidate.conf.json"
        config.write_text(json.dumps(overlay,separators=(",",":")),encoding="utf-8")
        subprocess.run([*cli, "bundle", "--bundles", bundle, "--no-binary-patching", "--no-sign", "--config", str(config)], cwd=app_dir, check=True)
    require(file_digest(native) == before, "native-binary-changed-by-bundler")
    assert_bundle_source_clean()
    candidates = [p for p in bundle_dir.iterdir() if p.suffix.lower() == "." + extension]
    require(len(candidates) == 1, "expected-single-candidate")
    actual = candidates[0]
    if host_os == "Windows":
        require(f"_{ident['version']}_" in actual.name, "nsis-version-filename")
    size, digest = file_digest(actual)
    with tempfile.TemporaryDirectory(prefix="pixh-candidate-", dir=os.environ["RUNNER_TEMP"]) as directory:
        work = Path(directory).resolve(strict=True)
        asset_name = f"Pixh-{ident['version']}-{platform}.{extension}"
        candidate = work / asset_name
        shutil.copyfile(actual, candidate)
        payload, _, notice_result = inspect_package_payload(
            candidate, work, ident, platform, notice_plan,
            expected_digest=before, copy_app=args.normal_launch)
        if args.team_execution_acceptance:
            from private_product_build import source_context, receipt_path
            from team_execution_acceptance import snapshot_native_for_startup, build_record
            from sign_verified_candidate import read_small
            startup_context=source_context(platform)
            startup_build_path=receipt_path(startup_context)
            startup_build_raw=read_small(startup_build_path,8192)
            require(json.loads(startup_build_raw)==product and file_digest(native)==before,
                    "candidate-startup-build-custody")
            startup_native=snapshot_native_for_startup(work,payload,before)
            require(build_record(startup_context,product["baselineNativeSha256"],startup_native)==product,
                    "candidate-startup-snapshot-build")
        record = {"schemaVersion":1,"version":ident["version"],"tag":"v"+ident["version"],"sourceCommit":source,"target":platform,"asset":asset_name,"bytes":size,"sha256":digest}
        manifest = work / "candidate.json"
        manifest.write_text(json.dumps(record, separators=(",",":")),encoding="utf-8")
        verified = command("cargo", "run", "--locked", "--quiet", "-p", "pixh-package", "--bin", "verify-candidate", "--", str(manifest), str(candidate), platform, source)
        require(verified.strip() == b"candidate-artifact-byte-match", "rust-byte-verifier")
        require(file_digest(actual) == (size,digest), "candidate-changed")
        normal = {"normalBinaryExecution":False}
        if args.normal_launch:
            from private_normal_launch import verify_normal_launch
            normal = verify_normal_launch(payload, platform, work, ident, before,
                                          product_runtime=product_requested)
        candidate_receipt = {"status":"verified-unsigned-candidate-byte-inspection","candidate":record,
                             "nativeSha256":before[1],"sourceTree":tree,
                             "runId":os.environ["GITHUB_RUN_ID"],"runAttempt":os.environ["GITHUB_RUN_ATTEMPT"],
                             "noticeResources":notice_result,
                             "signatureStatus":"not-verified","actualSystemInstallation":False,
                             **normal,"functionalSmokeScope":"separate-feature-workflow-gate",
                             "publication":"disabled"}
        if product is not None:
            require(product["nativeSha256"] == before[1], "product-package-native-binding")
            require(all(normal.get(flag) is True for flag in
                        ("productStartupNoMigration","productStartupNoProviderMetadata")),
                    "product-package-startup-proof")
            candidate_receipt["nativeProductBuild"] = product
        print(json.dumps(candidate_receipt, separators=(",", ":")))
        if args.system_install:
            from private_system_install import verify_system_install
            options={"team_execution_loopback":True} if args.team_execution_loopback else {}
            if linux_atspi_requested: options["team_linux_atspi_preflight"]=True
            if mac_ax_requested: options["team_macos_ax_preflight"]=True
            if win_preflight_requested: options["team_windows_preflight"]=True
            if win_uia_requested: options["team_windows_uia_preflight"]=True
            if args.windows_combined_acceptance: options["windows_combined_acceptance"]=True
            if args.linux_lsp_acceptance: options["linux_lsp_acceptance"]=True
            installed = verify_system_install(candidate, record, ident, platform, work, before,
                                              notice_plan, payload, normal, product_runtime=product is not None,**options)
            if product is not None:
                # Same invocation: only after the installed path was actually
                # hashed and its ordinary product startup proof passed.
                launch = installed["normalLaunch"]
                require(type(launch.get("nativeBytes")) is int and
                        (launch.get("nativeBytes"),launch.get("nativeSha256"))==before,
                        "product-installed-native-binding")
                launch["nativeProductBuild"] = product
            print(json.dumps(installed, separators=(",", ":")))
            if args.linux_lsp_acceptance:
                from private_product_build import source_context, verify_product_build
                from linux_lsp_acceptance import verify_final
                ctx=source_context(platform)
                require(verify_product_build(platform,native,source,tree,before)==product
                        and file_digest(candidate)==(size,digest) and file_digest(payload)==before,
                        "candidate-linux-lsp-held-custody")
                observed=verify_final(ctx,product,candidate_receipt,installed,record,notice_plan.inventory_sha256)
                print("PIXH_INSTALLED_LINUX_LSP_STATUS_VERIFIED "+json.dumps(observed,separators=(",",":")),flush=True)
                return  # private read-only evidence; never create exportable receipt pair
            if args.windows_combined_acceptance:
                from private_product_build import source_context, verify_product_build
                from windows_combined_uia_probe import verify_final
                ctx=source_context(platform)
                require(verify_product_build(platform,native,source,tree,before)==product
                        and file_digest(candidate)==(size,digest) and file_digest(payload)==before,
                        "candidate-windows-combined-held-custody")
                observed=verify_final(ctx,product,candidate_receipt,installed,record,notice_plan.inventory_sha256)
                print("PIXH_WINDOWS_COMBINED_UIA_NAVIGATION_VERIFIED "+json.dumps(observed,separators=(",",":")),flush=True)
                return  # private opt-in; never construct an exportable receipt pair
            if args.team_execution_acceptance:
                # Separate opt-in startup/setup evidence, never an exportable
                # candidate receipt pair and never full execution acceptance.
                from team_execution_acceptance import verify_installed_startup
                require(source_context(platform)==startup_context and read_small(startup_build_path,8192)==startup_build_raw
                        and file_digest(native)==before and file_digest(payload)==before,
                        "candidate-startup-held-custody")
                acceptance=verify_installed_startup(startup_context,product,
                        candidate_receipt,installed,candidate,startup_native)
                require(read_small(startup_build_path,8192)==startup_build_raw and file_digest(native)==before
                        and file_digest(payload)==before,"candidate-startup-held-custody")
                print(json.dumps(acceptance,separators=(",",":")))
                if args.team_execution_loopback:
                    from team_execution_linux_launch import validate
                    fixture=validate(installed["normalLaunch"]["teamExecutionLoopback"],
                                     source_context(platform),product,(record["bytes"],record["sha256"]))
                    print("PIXH_INSTALLED_TEAM_EXECUTION_LINUX_V1 "+json.dumps(fixture,separators=(",",":")))
                else:
                    require("teamExecutionLoopback" not in installed["normalLaunch"],
                            "candidate-unexpected-team-loopback")
                if linux_atspi_requested:
                    from team_execution_linux_atspi_preflight import validate_final_preflight
                    observed=validate_final_preflight(installed["normalLaunch"]["linuxTeamAtspiPreflight"],
                            source_context(platform),product,(record["bytes"],record["sha256"]))
                    print("PIXH_LINUX_TEAM_ATSPI_PREFLIGHT_READY "+json.dumps(observed,separators=(",", ":")),flush=True)
                else:
                    require("linuxTeamAtspiPreflight" not in installed["normalLaunch"],
                            "candidate-unexpected-linux-atspi-preflight")
                if mac_ax_requested:
                    from team_execution_macos_ax_preflight import validate_final_preflight
                    observed=validate_final_preflight(installed["normalLaunch"]["macTeamAxPreflight"],
                            source_context(platform),product,(record["bytes"],record["sha256"]))
                    ready=observed["status"]=="read-only-ax-exposure-observed"
                    print(("PIXH_MAC_TEAM_AX_PREFLIGHT_READY " if ready else "PIXH_MAC_TEAM_AX_PREFLIGHT_BLOCKED ")
                          +json.dumps(observed,separators=(",",":")),flush=True)
                    require(ready,"candidate-macos-ax-preflight-blocked")
                else:
                    require("macTeamAxPreflight" not in installed["normalLaunch"],
                            "candidate-unexpected-macos-ax-preflight")
                if win_preflight_requested:
                    from team_execution_windows_preflight import validate_final_preflight
                    observed=validate_final_preflight(installed["normalLaunch"]["windowsTeamModalPreflight"],
                            source_context(platform),product,(record["bytes"],record["sha256"]))
                    print("PIXH_WINDOWS_TEAM_MODAL_PREFLIGHT_READY "+json.dumps(observed,separators=(",",":")),flush=True)
                else:
                    require("windowsTeamModalPreflight" not in installed["normalLaunch"],
                            "candidate-unexpected-windows-modal-preflight")
                if win_uia_denial_requested:
                    from team_execution_windows_uia_preflight import validate_final_denial
                    observed=validate_final_denial(installed["normalLaunch"]["windowsTeamUiaDenial"],
                            source_context(platform),product,(record["bytes"],record["sha256"]))
                    require("windowsTeamUiaPreflight" not in installed["normalLaunch"],"candidate-unexpected-windows-uia-preflight")
                    print("PIXH_WINDOWS_TEAM_UIA_DENIAL_VERIFIED "+json.dumps(observed,separators=(",",":")),flush=True)
                elif win_uia_requested:
                    from team_execution_windows_uia_preflight import validate_final_preflight
                    observed=validate_final_preflight(installed["normalLaunch"]["windowsTeamUiaPreflight"],
                            source_context(platform),product,(record["bytes"],record["sha256"]))
                    ready=observed["status"]=="read-only-uia-exposure-observed"
                    print(("PIXH_WINDOWS_TEAM_UIA_PREFLIGHT_READY " if ready else "PIXH_WINDOWS_TEAM_UIA_PREFLIGHT_BLOCKED ")
                          +json.dumps(observed,separators=(",",":")),flush=True)
                    require(ready,"candidate-windows-uia-preflight-blocked")
                else:
                    require("windowsTeamUiaPreflight" not in installed["normalLaunch"],
                            "candidate-unexpected-windows-uia-preflight")
                if not win_uia_denial_requested:
                    require("windowsTeamUiaDenial" not in installed["normalLaunch"],"candidate-unexpected-windows-uia-denial")
                return
            from private_job_context import CONTEXT_ENV, pair_after_system_install
            pair = pair_after_system_install(ident, candidate_receipt, installed, candidate,
                source=source, tree=tree, run_id=os.environ["GITHUB_RUN_ID"],
                attempt=os.environ["GITHUB_RUN_ATTEMPT"], target=platform,
                notice_inventory=notice_plan.inventory_sha256,
                context_raw=os.environ.get(CONTEXT_ENV, ""))
            print(json.dumps(pair, separators=(",", ":")))


if __name__ == "__main__":
    main()
