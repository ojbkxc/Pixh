"""Run only the dedicated synthetic native CI executables; never normal PIXH."""
from repo_identity import same_repository
import argparse
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import tempfile
import time
import sys

MODES = {
    "catalog": ("--pixh-native-smoke", b"PIXH_NATIVE_SMOKE_VERIFIED_V1"),
    "transcript": ("--pixh-native-transcript-smoke", b"PIXH_NATIVE_TRANSCRIPT_SMOKE_VERIFIED_V1"),
    "runtime": ("--pixh-native-runtime-smoke", b"PIXH_NATIVE_RUNTIME_SMOKE_VERIFIED_V1"),
    "team-webview": ("--pixh-native-team-catalog-smoke", b"PIXH_NATIVE_TEAM_CATALOG_SMOKE_VERIFIED_V1"),
}
DIAGNOSTIC = re.compile(rb"PIXH_(?:RUNTIME_|TEAM_CATALOG_)?SMOKE_(?:STAGE|FAILURE)_[0-9]{1,3}")
MAX_LOG = 65536
# This is a distinct post-exit curtain, never an extension of the native
# 40-second functional watchdog or the existing 75-second launch timeout.
GROUP_CLEANUP_SECONDS = 5.0


def enable_linux_subreaper():
    """Own orphan descendants of this private launcher before it creates any."""
    if sys.platform != "linux":
        raise OSError("Linux subreaper unavailable")
    import ctypes

    prctl = ctypes.CDLL(None, use_errno=True).prctl
    prctl.argtypes = (ctypes.c_int, ctypes.c_ulong, ctypes.c_ulong, ctypes.c_ulong, ctypes.c_ulong)
    prctl.restype = ctypes.c_int
    # PR_SET_CHILD_SUBREAPER: orphaned descendants of the private test
    # launcher become our waitable children instead of lingering zombies
    # adopted by PID 1. No system or unrelated process is adopted.
    if prctl(36, 1, 0, 0, 0) != 0:
        raise OSError(ctypes.get_errno(), "Linux child subreaper refused")


def wait_linux_group_quiescent(pgid, timeout=GROUP_CLEANUP_SECONDS):
    """Reap only already exited children in the owned group; never signal them."""
    if sys.platform != "linux" or type(pgid) is not int or pgid <= 0:
        raise ValueError("invalid isolated process group")
    deadline = time.monotonic() + timeout
    reaped = False
    while True:
        # The Popen leader has already been waited. Only waitable descendants
        # adopted by this process and belonging to that exact PGID qualify.
        for _ in range(128):
            try:
                pid, _ = os.waitpid(-pgid, os.WNOHANG)
            except ChildProcessError:
                break
            except InterruptedError:
                continue
            if pid == 0:
                break
            reaped = True
        # A zombie is not an active process, but still retains its group
        # identity until reaped. Never declare success until even killpg(0)
        # reports the entire group absent.
        try:
            os.killpg(pgid, 0)
        except ProcessLookupError:
            return True, reaped
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            return False, reaped
        time.sleep(min(0.05, remaining))



def fixed_diagnostics(root):
    for name in ("stdout.log", "stderr.log"):
        path = root / name
        if not path.is_file() or path.stat().st_size > MAX_LOG:
            continue
        for line in path.read_bytes().splitlines():
            if DIAGNOSTIC.fullmatch(line):
                print(line.decode("ascii"))


def team_webview_receipt_failure(root, platform):
    """Return a fixed numeric refusal code, never raw paths or log content.
    The marker, exact stage sequences and ownership rules remain mandatory."""
    stdout, stderr = root / "stdout.log", root / "stderr.log"
    try:
        if not stdout.is_file():
            return 202
        if stdout.stat().st_size > MAX_LOG:
            return 203
        if not stderr.is_file():
            return 206
        if stderr.stat().st_size > MAX_LOG:
            return 207
        lines = stderr.read_bytes().splitlines()
        out_lines = stdout.read_bytes().splitlines()
    except OSError:
        return 214
    if any(DIAGNOSTIC.fullmatch(line) and b"_FAILURE_" in line
           for line in lines + out_lines):
        return 208
    prefix = b"PIXH_TEAM_CATALOG_SMOKE_STAGE_"
    # A stage-looking but malformed line is not incidental output: reject
    # it regardless of which stream contains the otherwise valid sequence.
    def canonical_stage(line):
        return (DIAGNOSTIC.fullmatch(line) is not None
                and line == prefix + str(int(line[len(prefix):])).encode("ascii"))

    if any(line.startswith(prefix) and not canonical_stage(line)
           for line in lines + out_lines):
        return 209

    def stages_from(stream):
        return [int(line[len(prefix):]) for line in stream
                if line.startswith(prefix) and DIAGNOSTIC.fullmatch(line)]

    stderr_stages, stdout_stages = stages_from(lines), stages_from(out_lines)
    # Hosted Linux diagnostic 209 proved the private launcher can route the
    # complete child's diagnostics through stdout. Use exactly one stream,
    # never concatenate, deduplicate or infer order across two file handles.
    # All other platforms continue to require stderr.
    if stdout_stages:
        if platform != "Linux" or stderr_stages:
            return 209
        stages = stdout_stages
    else:
        stages = stderr_stages
    native = [stage for stage in stages if stage < 100 and stage != 83]
    observer = [stage for stage in stages if stage >= 100]
    if native != [1, 2, 8, 9, 10] or observer != list(range(100, 111)):
        return 210 if native != [1, 2, 8, 9, 10] else 211
    if stages.index(100) < stages.index(1) or stages.index(110) > stages.index(8):
        return 212
    if 83 in stages and (platform != "Windows" or stages.index(83) < stages.index(10)):
        return 213
    return None


def team_webview_receipt(root, platform):
    return team_webview_receipt_failure(root, platform) is None


def team_webview_launch_failure(root, platform, timed_out, status, marker):
    if timed_out:
        return 200
    if status != 0:
        return 201
    stdout = root / "stdout.log"
    try:
        if not stdout.is_file():
            return 202
        if stdout.stat().st_size > MAX_LOG:
            return 203
        count = stdout.read_bytes().splitlines().count(marker)
    except OSError:
        return 214
    if count != 1:
        return 204 if count == 0 else 205
    return team_webview_receipt_failure(root, platform)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("mode", choices=MODES)
    args = parser.parse_args()
    if os.environ.get("CI") != "true" or not same_repository(os.environ.get("GITHUB_REPOSITORY")):
        raise SystemExit("native smoke requires isolated PIXH CI")
    platform = os.environ["RUNNER_OS"]
    if platform not in ("Windows", "Linux", "macOS"):
        raise SystemExit("unexpected runner")
    flag, marker = MODES[args.mode]
    executable = {"runtime": "pixh-runtime-smoke", "team-webview": "pixh-team-catalog-smoke"}.get(args.mode, "pixh")
    binary = Path("target/debug") / (executable + (".exe" if platform == "Windows" else ""))
    binary = binary.resolve(strict=True)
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
        try:
            enable_linux_subreaper()
        except OSError:
            print("PIXH_SMOKE_FAILURE_60")
            raise SystemExit("PIXH native smoke private descendant custody unavailable")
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
    team_failure = (team_webview_launch_failure(root, platform, timed_out, status, marker)
                    if args.mode == "team-webview" else None)
    failed = (team_failure is not None if args.mode == "team-webview"
              else timed_out or status != 0 or stdout.stat().st_size > MAX_LOG
              or stdout.read_bytes().splitlines().count(marker) != 1)
    if failed:
        if team_failure is not None:
            print(f"PIXH_TEAM_CATALOG_SMOKE_FAILURE_{team_failure}")
        fixed_diagnostics(root)
        raise SystemExit("PIXH native smoke timed out" if timed_out else f"PIXH native smoke failed (exit {status})")
    if platform == "Linux":
        print("PIXH_SMOKE_STAGE_60")
        try:
            quiescent, reaped = wait_linux_group_quiescent(child.pid)
        except OSError:
            fixed_diagnostics(root)
            print("PIXH_SMOKE_FAILURE_64")
            raise SystemExit("PIXH native smoke descendant accounting failed")
        if reaped:
            print("PIXH_SMOKE_STAGE_61")
        if not quiescent:
            fixed_diagnostics(root)
            print("PIXH_SMOKE_FAILURE_63")
            raise SystemExit("PIXH native smoke process group not quiescent")
        print("PIXH_SMOKE_STAGE_62")
    elif os.name != "nt":
        try:
            os.killpg(child.pid, 0)
        except ProcessLookupError:
            pass
        else:
            fixed_diagnostics(root)
            raise SystemExit("PIXH native smoke process group not quiescent")
    shutil.rmtree(root)
    print(marker.decode("ascii"))


if __name__ == "__main__":
    main()
