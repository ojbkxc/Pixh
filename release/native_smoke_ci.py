"""Run only the dedicated synthetic native CI executables; never normal PIXH."""
import argparse
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import tempfile

MODES = {
    "catalog": ("--pixh-native-smoke", b"PIXH_NATIVE_SMOKE_VERIFIED_V1"),
    "transcript": ("--pixh-native-transcript-smoke", b"PIXH_NATIVE_TRANSCRIPT_SMOKE_VERIFIED_V1"),
}
DIAGNOSTIC = re.compile(rb"PIXH_SMOKE_(?:STAGE|FAILURE)_[0-9]{1,3}")
MAX_LOG = 65536


def fixed_diagnostics(root):
    for name in ("stdout.log", "stderr.log"):
        path = root / name
        if not path.is_file() or path.stat().st_size > MAX_LOG:
            continue
        for line in path.read_bytes().splitlines():
            if DIAGNOSTIC.fullmatch(line):
                print(line.decode("ascii"))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("mode", choices=MODES)
    args = parser.parse_args()
    if os.environ.get("CI") != "true" or os.environ.get("GITHUB_REPOSITORY") != "ojbkxc/PIXH":
        raise SystemExit("native smoke requires isolated PIXH CI")
    platform = os.environ["RUNNER_OS"]
    if platform not in ("Windows", "Linux", "macOS"):
        raise SystemExit("unexpected runner")
    flag, marker = MODES[args.mode]
    binary = Path("target/debug/pixh.exe" if platform == "Windows" else "target/debug/pixh").resolve(strict=True)
    root = Path(tempfile.mkdtemp(prefix="pixh-native-ci-", dir=os.environ["RUNNER_TEMP"]))
    env = os.environ.copy()
    env.pop("TAURI_CONFIG", None)
    for key in ("TMPDIR", "TMP", "TEMP"):
        path = root / "tmp"
        path.mkdir(mode=0o700, exist_ok=True)
        env[key] = str(path)
    command = [str(binary), flag]
    if platform == "Linux":
        for key, name in (("HOME", "home"), ("XDG_CONFIG_HOME", "config"),
                          ("XDG_DATA_HOME", "data"), ("XDG_CACHE_HOME", "cache"),
                          ("XDG_RUNTIME_DIR", "runtime")):
            path = root / name
            path.mkdir(mode=0o700)
            env[key] = str(path)
        command = ["xvfb-run", "--auto-servernum", "--server-args=-screen 0 1600x1000x24",
                   "dbus-run-session", "--", *command]
    timed_out = False
    with (root / "stdout.log").open("wb") as out, (root / "stderr.log").open("wb") as err:
        child = subprocess.Popen(command, env=env, stdout=out, stderr=err, start_new_session=os.name != "nt")
        try:
            status = child.wait(timeout=75)
        except subprocess.TimeoutExpired:
            timed_out = True
            if os.name != "nt":
                try:
                    os.killpg(child.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
            else:
                child.kill()
            status = child.wait(timeout=10)
    stdout = root / "stdout.log"
    if timed_out or status != 0 or stdout.stat().st_size > MAX_LOG or stdout.read_bytes().splitlines().count(marker) != 1:
        fixed_diagnostics(root)
        raise SystemExit("PIXH native smoke timed out" if timed_out else f"PIXH native smoke failed (exit {status})")
    if os.name != "nt":
        try:
            os.killpg(child.pid, 0)
        except ProcessLookupError:
            pass
        else:
            raise SystemExit("PIXH native smoke process group not quiescent")
    shutil.rmtree(root)
    print(marker.decode("ascii"))


if __name__ == "__main__":
    main()
