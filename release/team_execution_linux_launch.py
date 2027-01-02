"""Install-owner adapter for the reviewed ordinary-product Linux UI driver.

Not a standalone workflow. Call only while actual same-byte package remains
installed and validated by private_system_install. No global firewall,
network changes or credential inheritance. The private namespace fails
closed if native runner support or tool ownership cannot be proved.
"""
import json
import os
import re
import shutil
from pathlib import Path
import stat
import subprocess
import tempfile

from private_candidate import ROOT,command,file_digest,require
from private_product_build import source_context,receipt_path
from reset_candidate_policy import canonical,sha,no_secret_env,SHA,matches
from team_execution_acceptance import INTENT,build_record
from team_execution_loopback_fixture import request_bytes,digest

ENV_FIELDS=("GITHUB_ACTIONS","CI","RUNNER_ENVIRONMENT","RUNNER_OS","RUNNER_ARCH",
            "GITHUB_REPOSITORY","GITHUB_REPOSITORY_ID","GITHUB_EVENT_NAME","GITHUB_JOB",
            "GITHUB_WORKFLOW","GITHUB_WORKFLOW_REF","GITHUB_REF","GITHUB_WORKFLOW_SHA",
            "GITHUB_SHA","GITHUB_RUN_ID","GITHUB_RUN_ATTEMPT","GITHUB_ACTOR","GITHUB_ACTOR_ID",
            "GITHUB_TRIGGERING_ACTOR","GITHUB_EVENT_PATH","RUNNER_TEMP","PIXH_TARGET_PLATFORM",
            "PIXH_TEAM_EXECUTION_ACCEPTANCE_INTENT","PIXH_EXPECTED_SOURCE","PIXH_EXPECTED_TREE",
            "PIXH_LINUX_TEAM_ATSPI_PREFLIGHT_INTENT","PIXH_LINUX_LSP_ACCEPTANCE_INTENT",
            "PATH","USER","LOGNAME")
MAX_RECEIPT=16*1024
MAX_DIAGNOSTIC=1024*1024

def validate(receipt,context,build,asset):
    expected={k:context[k] for k in ("sourceCommit","sourceTree","target","runId","runAttempt",
                                     "features","overlaySha256","entrypoint")}
    expected.update(schema="pixh-installed-team-execution-loopback-v1",
        nativeSha256=build["nativeSha256"],assetSha256=asset[1],buildReceiptSha256=sha(canonical(build)),
        actualNativeDialogs=True,zeroPostBeforeApproval=True,exactPosts=2,
        requestSha256=[digest(request_bytes(i)).hex() for i in (0,1)],
        durableAcceptedResult=True,durableRemoteUnknownWithoutReply=True,
        sameInstalledBinaryReopenNoReplay=True,publicationAuthorized=False)
    require(type(receipt) is dict and set(receipt)==set(expected)|{"tools"}
            and all(type(receipt[k]) is type(v) and receipt[k]==v for k,v in expected.items()),
            "team-ui-receipt-binding")
    tools=receipt["tools"]
    require(type(tools) is dict and set(tools)=={"tauriDriverVersion","tauriDriverSha256",
             "webkitPackageVersion","webkitDriverSha256"} and tools["tauriDriverVersion"]=="2.1.0"
            and all(matches(SHA,tools[k]) for k in ("tauriDriverSha256","webkitDriverSha256"))
            and type(tools["webkitPackageVersion"]) is str and len(tools["webkitPackageVersion"])<=128,
            "team-ui-tool-receipt")
    return receipt

STAGES=("netns-entered","loopback-up","privileges-dropped","xvfb-ready",
        "dbus-ready","python-imports-ready","environment-verified")
_STAGE_PREFIX="PIXH_TEAM_UI_STAGE "
_REFUSAL_PREFIX="PIXH_INSTALLED_TEAM_EXECUTION_REFUSED "


def xvfb_failure(returncode,stderr,server_error):
    """Only fixed categories from the exact xvfb-run exit codes and bounded log."""
    require(type(server_error) is bytes and len(server_error)<=MAX_DIAGNOSTIC,
            "team-ui-xvfb-error-bound")
    raw=(stderr+b"\n"+server_error).lower()
    for needles,kind in (
        ((b"cannot establish any listening sockets",b"server is already active for display"),"socket-conflict"),
        ((b"permission denied",b"operation not permitted"),"permission-refused"),
        ((b"could not create lock file",b"could not create lock"),"lock-refused"),
        ((b"failed to compile keymap",b"could not open default font"),"resource-refused"),
    ):
        if any(needle in raw for needle in needles):
            return "xvfb-"+kind
    return {1:"xvfb-start-refused",2:"xvfb-no-command",3:"xvfb-xauth-unavailable",
            4:"xvfb-temp-collision",5:"xvfb-cleanup-refused",6:"xvfb-arguments-refused"}.get(
                returncode,"xvfb-wrapper-exit")


def stage_result(stderr,returncode,server_error=b""):
    """Return only fixed ordered stage facts, never raw command output."""
    require(type(stderr) is bytes and len(stderr)<=MAX_DIAGNOSTIC,"team-ui-launch-diagnostic-bound")
    lines=stderr.decode("ascii","replace").splitlines()
    observed=[line[len(_STAGE_PREFIX):] for line in lines if line.startswith(_STAGE_PREFIX)]
    refused=[line[len(_REFUSAL_PREFIX):] for line in lines if line.startswith(_REFUSAL_PREFIX)]
    require(observed==list(STAGES[:len(observed)]) and len(observed)<=len(STAGES)
            and len(refused)<=1 and all(re.fullmatch(r"[a-z0-9-]{1,96}",r) for r in refused),
            "team-ui-launch-stage-marker-invalid")
    last=observed[-1] if observed else "before-netns"
    if returncode!=0:
        category=(refused[0] if refused else
                  xvfb_failure(returncode,stderr,server_error) if last=="privileges-dropped"
                  else "child-exit")
        raise ValueError("team-ui-launch-refused-"+last+"-"+category)
    require(observed==list(STAGES) and not refused,"team-ui-launch-stage-incomplete")
    return last


RUST_TOOLCHAIN="1.90.0"
RUST_HOST="x86_64-unknown-linux-gnu"
RUSTC_PATH="PIXH_PRIVATE_RUSTC_PATH"
RUSTC_SHA="PIXH_PRIVATE_RUSTC_SHA256"


def rustc_identity(path,env):
    require(path.is_absolute() and path.resolve(strict=True)==path
            and path.name=="rustc"
            and os.access(path,os.X_OK),"team-ui-rustc-path")
    meta=path.lstat()
    require(stat.S_ISREG(meta.st_mode),"team-ui-rustc-path")
    before=file_digest(path)
    # Real compiler, not rustup's shim. No installer, network or default-home
    # lookup is needed to report its own version.
    checked=subprocess.run([str(path),"-vV"],cwd=ROOT,env=env,check=True,
                            stdout=subprocess.PIPE,stderr=subprocess.PIPE,timeout=10)
    rows=checked.stdout.decode("ascii").splitlines()
    require(len(checked.stdout)<=4096 and rows.count("release: "+RUST_TOOLCHAIN)==1
            and rows.count("host: "+RUST_HOST)==1
            and path.resolve(strict=True)==path and os.path.samestat(meta,path.lstat())
            and file_digest(path)==before,"team-ui-rustc-identity")
    return before[1]


def resolve_installed_rustc(env):
    # Explicit list check prevents rustup from installing a missing version.
    # The parent is the original hosted build environment; do not inherit its
    # HOME, Cargo/Rustup config or credentials into the acceptance sandbox.
    clean=env.copy();clean["RUSTUP_AUTO_INSTALL"]="0"
    def probe(*argv):
        try:
            result=subprocess.run(argv,cwd=ROOT,env=clean,check=True,stdout=subprocess.PIPE,
                                  stderr=subprocess.PIPE,timeout=10)
            require(len(result.stdout)<=8192,"team-ui-rustc-resolution-bound")
            return result.stdout.decode("utf-8")
        except (OSError,subprocess.SubprocessError,UnicodeError):
            raise ValueError("team-ui-rustc-resolution") from None
    toolchain=RUST_TOOLCHAIN+"-"+RUST_HOST
    listed=probe("rustup","toolchain","list").splitlines()
    require(sum(row.split()[0]==toolchain for row in listed if row.split())==1,
            "team-ui-rustc-toolchain-unavailable")
    path=Path(probe("rustup","which","--toolchain",RUST_TOOLCHAIN,"rustc").strip())
    require(path.parent.name=="bin" and path.parent.parent.name==toolchain,
            "team-ui-rustc-toolchain-path")
    # Keep the path/hash proof stable even if resolver output changes.
    try:
        digest=rustc_identity(path,clean)
    except (OSError,subprocess.SubprocessError,UnicodeError):
        raise ValueError("team-ui-rustc-resolution") from None
    return path,digest


def verify_isolated_rustc(env):
    path=Path(env.get(RUSTC_PATH,""))
    digest=env.get(RUSTC_SHA,"")
    require(matches(SHA,digest) and path.is_absolute()
            and path.parent.name=="bin" and path.parent.parent.name==RUST_TOOLCHAIN+"-"+RUST_HOST
            and not any(name in env for name in ("RUSTUP_HOME","CARGO_HOME"))
            and env.get("RUSTUP_AUTO_INSTALL")=="0"
            and env.get("PATH","").split(os.pathsep)[0]==str(path.parent)
            and shutil.which("rustc",path=env["PATH"])==str(path),"team-ui-rustc-isolated")
    require(rustc_identity(path,env)==digest,"team-ui-rustc-digest")
    return path

def namespace_argv(env,work,uid,gid,parent,args,rustc,*,atspi_readonly=False):
    require(type(atspi_readonly) is bool,"team-ui-launch-driver-mode")
    clean={k:env[k] for k in ENV_FIELDS if k in env}
    path,digest=rustc
    clean.update(PATH=str(path.parent)+os.pathsep+clean['PATH'],RUSTUP_AUTO_INSTALL="0",
                 **{RUSTC_PATH:str(path),RUSTC_SHA:digest})
    clean.update(HOME=str(work),XDG_RUNTIME_DIR=str(work),TMPDIR=str(work),LANG="C.UTF-8",LC_ALL="C.UTF-8",
                 DBUS_SYSTEM_BUS_ADDRESS="unix:path="+str(work/"no-system-bus"),
                 PIXH_WEBDRIVER_PARENT_NETNS=parent)
    # Every shell fragment is fixed; path/argument values are passed only via
    # argv. Marker emission does not grant permission or replace a live check.
    return ["sudo","-n","/usr/bin/unshare","--net","--fork","--kill-child=SIGKILL","--",
            "/bin/bash","-euc",
            'printf "%s\n" "PIXH_TEAM_UI_STAGE netns-entered" >&2; /usr/sbin/ip link set dev lo up; printf "%s\n" "PIXH_TEAM_UI_STAGE loopback-up" >&2; exec /usr/bin/setpriv "$@"',"--",
            f"--reuid={uid}",f"--regid={gid}","--clear-groups","--no-new-privs",
            "--bounding-set=-all","--inh-caps=-all","--ambient-caps=-all","--",
            "/usr/bin/env","-i",*[f"{k}={v}" for k,v in clean.items()],
            # Ubuntu noble xvfb-run explicitly executes its command with
            # 2>&1. Save stderr only after privilege drop, restore it inside
            # the Xvfb child before D-Bus/Python to keep JSON stdout clean.
            "/bin/bash","-euc",'exec 3>&2; printf "%s\n" "PIXH_TEAM_UI_STAGE privileges-dropped" >&3; exec "$@"',"--",
            "/usr/bin/xvfb-run","--auto-servernum","--server-args=-screen 0 1600x1000x24 -nolisten tcp",
            "--auth-file="+str(work/"Xauthority"),"--error-file="+str(work/"xvfb-error.log"),
            "/bin/bash","-euc",'printf "%s\n" "PIXH_TEAM_UI_STAGE xvfb-ready" >&3; exec "$@" 2>&3 3>&-',"--",
            "/usr/bin/dbus-run-session","--",
            "/bin/bash","-euc",'printf "%s\n" "PIXH_TEAM_UI_STAGE dbus-ready" >&2; exec "$@"',"--",
            "/usr/bin/python3",str(ROOT/("release/team_execution_linux_atspi_preflight.py" if atspi_readonly
                                        else "release/team_execution_installed_linux.py")),*args]


def private_regular(path,uid,limit):
    info=path.lstat()
    require(path.resolve(strict=True)==path and stat.S_ISREG(info.st_mode)
            and info.st_uid==uid and info.st_nlink==1 and stat.S_IMODE(info.st_mode)==0o600
            and 0<=info.st_size<=limit,"team-ui-xvfb-private-file")
    return info


def prepare_xvfb_files(work,uid):
    info=work.lstat()
    require(work.resolve(strict=True)==work and stat.S_ISDIR(info.st_mode) and info.st_uid==uid
            and stat.S_IMODE(info.st_mode)==0o700,"team-ui-launch-scratch")
    for name in ("Xauthority","xvfb-error.log"):
        path=work/name
        fd=os.open(path,os.O_WRONLY|os.O_CREAT|os.O_EXCL|os.O_NOFOLLOW,0o600)
        os.close(fd)
        private_regular(path,uid,0)


def read_xvfb_error(work,uid):
    path=work/"xvfb-error.log"
    before=private_regular(path,uid,MAX_DIAGNOSTIC)
    fd=os.open(path,os.O_RDONLY|os.O_NOFOLLOW)
    try:
        require(os.path.samestat(before,os.fstat(fd)),"team-ui-xvfb-error-identity")
        with os.fdopen(fd,"rb",closefd=False) as stream:
            raw=stream.read(MAX_DIAGNOSTIC+1)
        after=private_regular(path,uid,MAX_DIAGNOSTIC)
        require(os.path.samestat(before,after) and before.st_size==after.st_size==len(raw),
                "team-ui-xvfb-error-changed")
        return raw
    finally:
        os.close(fd)


def verified_namespace_process(env,args,timeout,*,atspi_readonly=False):
    uid,gid=os.getuid(),os.getgid()
    require(uid!=0 and gid!=0,"team-ui-launch-nonroot")
    rustc=resolve_installed_rustc(env)
    parent=os.readlink("/proc/self/ns/net")
    temp=Path(env["RUNNER_TEMP"]).resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="pixh-team-loopback-scope-",dir=temp) as loc:
        work=Path(loc).resolve(strict=True)
        prepare_xvfb_files(work,uid)
        argv=namespace_argv(env,work,uid,gid,parent,args,rustc,atspi_readonly=atspi_readonly)
        proc=subprocess.run(argv,cwd=ROOT,env={"PATH":env["PATH"],"LANG":"C.UTF-8"},
                            stdout=subprocess.PIPE,stderr=subprocess.PIPE,check=False,timeout=timeout)
        stage_result(proc.stderr,proc.returncode,read_xvfb_error(work,uid))
        # xauth may atomically replace its own authority file. Verify owned
        # regular path and mode; never read or log its cookie contents.
        private_regular(work/"Xauthority",uid,64*1024)
        require(0<len(proc.stdout)<=MAX_RECEIPT,"team-ui-launch-proof-unavailable")
        result=json.loads(proc.stdout)
    require(os.readlink("/proc/self/ns/net")==parent,"team-ui-launch-namespace-change")
    return result


def preflight():
    """Same actual sandbox/tool checks, before expensive native builds.
    No app, fixture listener, install or external request is created.
    """
    env=os.environ.copy();no_secret_env(env)
    context=source_context("linux-x64")
    require(context["intent"]==INTENT and context["linuxLoopbackRequested"] is True
            and env.get("PIXH_RUN_INSTALLED_TEAM_LOOPBACK")=="1","team-ui-preflight-admission")
    result=verified_namespace_process(env,["--environment-preflight"],90)
    expected={k:context[k] for k in ("sourceCommit","sourceTree","target","runId","runAttempt","entrypoint")}
    expected.update(schema="pixh-team-ui-environment-preflight-v2",environmentVerified=True,
                    ownedWindowManagerVerified=True,ownedDriverStatusVerified=True,driverCleanupVerified=True,
                    nativeLaunched=False,sessionCreated=False,providerListenerOpened=False,publicationAuthorized=False)
    require(type(result) is dict and set(result)==set(expected)
            and all(type(result[k]) is type(v) and result[k]==v for k,v in expected.items()),
            "team-ui-preflight-receipt")
    print("PIXH_TEAM_UI_ENVIRONMENT_PREFLIGHT_V2 "+canonical(result).decode("ascii").rstrip("\n"))
    return result


def launch(native,installer,expected):
    env=os.environ.copy();no_secret_env(env)
    context=source_context("linux-x64")
    require(context["intent"]==INTENT and context["linuxLoopbackRequested"] is True and env.get("PIXH_ALLOW_DISPOSABLE_SYSTEM_INSTALL")=="1"
            and env.get("PIXH_RUN_INSTALLED_TEAM_LOOPBACK")=="1"
            and native==Path("/usr/bin/pixh") and native.resolve(strict=True)==native
            and file_digest(native)==expected,"team-ui-launch-admission")
    temp=Path(env["RUNNER_TEMP"]).resolve(strict=True)
    require(installer.is_relative_to(temp) and installer.resolve(strict=True)==installer,
            "team-ui-launch-package")
    asset=file_digest(installer)
    raw=receipt_path(context).read_bytes();build=json.loads(raw)
    require(build==build_record(context,build["baselineNativeSha256"],native),"team-ui-launch-build")
    result=verified_namespace_process(env,["--installed-native",str(native),"--installer",str(installer)],300)
    require(file_digest(native)==expected and file_digest(installer)==asset
            and receipt_path(context).read_bytes()==raw,"team-ui-launch-byte-change")
    return validate(result,context,build,asset)


if __name__=="__main__":
    import argparse
    parser=argparse.ArgumentParser(description="Private Linux native UI environment preflight only.")
    parser.add_argument("--environment-preflight",required=True,action="store_true")
    args=parser.parse_args()
    preflight()
