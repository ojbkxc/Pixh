"""Stage an offline-capable pi client with a target-specific verified Node executable."""
import argparse
import hashlib
import json
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.request
import zipfile

ROOT = Path(__file__).resolve().parents[2]
PI = ROOT / "pi-runtime"
NODE = "22.23.2"
TARGETS = {
    "linux-x64": ("linux-x64.tar.xz", "d60acfe00a2932254bb0ad20e01b0d74397a0875595de719654b214f4b03f307"),
    "windows-x64": ("win-x64.zip", "1177b4137ba5adaa56354ae40f1080c7450e8ae09cecb47da459d1c52ac99f97"),
    "macos-arm64": ("darwin-arm64.tar.gz", "61130f394c1630d211dd50aecc4353d379480f36d3ac913cd85dbba1aed585c6"),
    "macos-x64": ("darwin-x64.tar.gz", "58e99022c2ff89395576cc7fd4d98cea24bb68081475d5f88b801ee8729fb026"),
}


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def host_target():
    system = {"darwin":"macos", "win32":"windows","linux":"linux"}[sys.platform]
    arch = {"x86_64":"x64","amd64":"x64","arm64":"arm64","aarch64":"arm64"}[platform.machine().lower()]
    return f"{system}-{arch}"


def runtime(stage, target, archive):
    suffix, expected = TARGETS[target]
    name = f"node-v{NODE}-{suffix}"
    if archive is None:
        archive = stage.parent / name
        with urllib.request.urlopen(f"https://nodejs.org/dist/v{NODE}/{name}", timeout=90) as response:
            with archive.open("xb") as out:
                shutil.copyfileobj(response, out)
    if digest(archive) != expected or (PI/".node-version").read_text().strip() != NODE:
        raise ValueError("unverified Node archive or version drift")
    if target == "windows-x64":
        with zipfile.ZipFile(archive) as z:
            for item, dest in [("node.exe","node.exe"),("LICENSE","LICENSE.node")]:
                (stage/dest).write_bytes(z.read(name[:-4]+"/"+item))
    else:
        with tarfile.open(archive) as tar:
            for item, dest in [("bin/node","node"),("LICENSE","LICENSE.node")]:
                member = tar.getmember(name.split(".tar.")[0]+"/"+item)
                if not member.isfile():
                    raise ValueError("unexpected Node member")
                with tar.extractfile(member) as src:
                    (stage/dest).write_bytes(src.read())


def package_notices(stage):
    """Index text shipped in each locked package or a documented upstream supplement."""
    locked = json.loads((stage/"package-lock.json").read_text(encoding="utf8"))["packages"]
    notices = []
    for path, pin in sorted(locked.items()):
        if not path:
            continue
        base = stage/path
        info = json.loads((base/"package.json").read_text(encoding="utf8"))
        name = path.split("node_modules/")[-1]
        if info["name"] != name or info["version"] != pin["version"] or not pin.get("integrity"):
            raise ValueError("unverified module: " + name)
        sources = sorted(p.relative_to(stage).as_posix() for p in base.iterdir()
                         if p.is_file() and p.name.lower().startswith(("license","licence","copying","copyright")))
        if not sources:
            if name.startswith("@earendil-works/pi-") and pin["license"] == "MIT":
                sources = ["LICENSE.upstream-pi"]
            elif name.startswith("@aws-sdk/") and pin["license"] == "Apache-2.0":
                sources = ["node_modules/@aws-sdk/core/LICENSE"]
            elif name == "data-uri-to-buffer" and pin["version"] == "4.0.1":
                sources = [path+"/README.md"]
                if "(The MIT License)" not in (stage/sources[0]).read_text(encoding="utf8"):
                    raise ValueError("missing embedded MIT text")
            elif name == "proxy-agent-negotiate" and pin["version"] == "1.1.0":
                sources = ["LICENSE.proxy-agent-negotiate"]
            else:
                raise ValueError("missing upstream license: " + name)
        notices.append({"package":name,"version":pin["version"],"license":pin["license"],
                        "integrity":pin["integrity"],"texts":{file:digest(stage/file) for file in sources}})
    (stage/"THIRD-PARTY.json").write_text(json.dumps(notices,indent=2)+"\n",encoding="utf8")


def package(target, output, archive=None):
    if target != host_target():
        raise ValueError("native runner required")
    windows = target == "windows-x64"
    node = "node.exe" if windows else "node"
    launch = "Pixh-pi.cmd" if windows else "Pixh-pi.command" if target.startswith("macos") else "Pixh-pi.sh"
    with tempfile.TemporaryDirectory() as work:
        stage = Path(work)/"Pixh-pi"
        stage.mkdir()
        runtime(stage,target,archive)
        for name in ("LICENSE.upstream-pi","LICENSE.proxy-agent-negotiate","package.json","package-lock.json"):
            shutil.copyfile(PI/name, stage/name)
        shutil.copyfile(ROOT/"LICENSE",stage/"LICENSE.pixh")
        for name in ("pi/extension.mjs","pi/client.mjs","pi/index.html","pi/style.css","pi/README.md","desktop/pixh.png"):
            dest = stage/"apps"/name
            dest.parent.mkdir(parents=True,exist_ok=True)
            shutil.copyfile(ROOT/"apps"/name,dest)
        modules = PI/"node_modules"
        if not modules.is_dir() or modules.is_symlink():
            raise ValueError("missing installed upstream closure")
        for file in modules.rglob("*"):
            if ".bin" in file.parts or file.name == ".package-lock.json":
                continue
            if file.is_symlink():
                raise ValueError("unexpected link in pi dependencies")
            if file.is_file():
                dest = stage/file.relative_to(PI)
                dest.parent.mkdir(parents=True,exist_ok=True)
                shutil.copyfile(file,dest)
        package_notices(stage)
        cli = "node_modules/@earendil-works/pi-coding-agent/dist/bundle/cli.js"
        flags = "--no-extensions --no-mcp --no-tools --no-skills --no-context-files --no-approve"
        if windows:
            script = f'@echo off\r\nsetlocal\r\ncd /d "%~dp0" || exit /b 1\r\n".\\node.exe" "{cli}" {flags} -e "./apps/pi/extension.mjs"\r\n'
        else:
            script = f'#!/bin/sh\nset -eu\ncd "$(dirname "$0")"\nexec ./node "{cli}" {flags} -e ./apps/pi/extension.mjs\n'
        (stage/launch).write_bytes(script.encode())
        files = {f.relative_to(stage).as_posix():digest(f) for f in sorted(stage.rglob("*")) if f.is_file()}
        meta = {"target":target,"node":NODE,"pi":json.loads((stage/"package.json").read_text())["dependencies"]["@earendil-works/pi-coding-agent"],"files":files}
        (stage/"inventory.json").write_text(json.dumps(meta,sort_keys=True),encoding="utf8")
        with zipfile.ZipFile(output,"x",zipfile.ZIP_DEFLATED,compresslevel=4) as z:
            for name in [*files,"inventory.json"]:
                item=zipfile.ZipInfo("Pixh-pi/"+name)
                item.create_system=3
                item.external_attr=(0o100755 if name in (node,launch) else 0o100644)<<16
                z.writestr(item,(stage/name).read_bytes(),compress_type=zipfile.ZIP_DEFLATED,compresslevel=4)
        # Verify the actual exported bytes in a clean location with a space in its name.
        with zipfile.ZipFile(output) as z:
            z.extractall(Path(work)/"installed test")
        installed=Path(work)/"installed test"/"Pixh-pi"
        for name, sha in files.items():
            if digest(installed/name)!=sha:
                raise ValueError("pi installed byte mismatch")
        binary=installed/node
        binary.chmod(0o755)
        subprocess.run([str(binary),str(ROOT/"scripts/pi/check-client.mjs"),"apps/pi/extension.mjs"],
                       cwd=installed,timeout=50,check=True)
        print(target,meta["pi"],len(files),digest(output))


if __name__ == "__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("target",choices=TARGETS)
    parser.add_argument("output",type=Path)
    parser.add_argument("--archive",type=Path)
    args=parser.parse_args()
    package(args.target,args.output,args.archive)
