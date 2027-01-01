"""Install-owner adapter for the reviewed ordinary-product Linux UI driver.

Not a standalone workflow. Call only while actual same-byte package remains
installed and validated by private_system_install. No global firewall,
network changes or credential inheritance. The private namespace fails
closed if native runner support or tool ownership cannot be proved.
"""
import json
import os
import re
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
            "PATH","CARGO_HOME","RUSTUP_HOME","USER","LOGNAME")
MAX_RECEIPT=16*1024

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
    uid,gid=os.getuid(),os.getgid()
    require(uid!=0 and gid!=0,"team-ui-launch-nonroot")
    parent=os.readlink("/proc/self/ns/net")
    # No ambient secrets or inherited user display. App/profile, D-Bus and
    # Xauthority are created under this exclusive owned temp root.
    with tempfile.TemporaryDirectory(prefix="pixh-team-loopback-scope-",dir=temp) as loc:
        work=Path(loc).resolve(strict=True)
        require(stat.S_IMODE(work.stat().st_mode)==0o700,"team-ui-launch-scratch")
        clean={k:env[k] for k in ENV_FIELDS if k in env}
        clean.update(HOME=str(work),XDG_RUNTIME_DIR=str(work),TMPDIR=str(work),LANG="C.UTF-8",LC_ALL="C.UTF-8",
                     DBUS_SYSTEM_BUS_ADDRESS="unix:path="+str(work/"no-system-bus"),
                     PIXH_WEBDRIVER_PARENT_NETNS=parent)
        # Fixed argv only; parent namespace remains unchanged. Bring up only
        # the isolated lo, drop all capabilities before display and drivers.
        argv=["sudo","-n","/usr/bin/unshare","--net","--fork","--kill-child=SIGKILL","--",
              "/bin/bash","-euc",'/usr/sbin/ip link set dev lo up; exec /usr/bin/setpriv "$@"',"--",
              f"--reuid={uid}",f"--regid={gid}","--clear-groups","--no-new-privs",
              "--bounding-set=-all","--inh-caps=-all","--ambient-caps=-all","--",
              "/usr/bin/env","-i",*[f"{k}={v}" for k,v in clean.items()],
              "/usr/bin/xvfb-run","--auto-servernum","--server-args=-screen 0 1600x1000x24 -nolisten tcp",
              "/usr/bin/dbus-run-session","--","/usr/bin/python3",
              str(ROOT/"release/team_execution_installed_linux.py"),"--installed-native",str(native),
              "--installer",str(installer)]
        proc=subprocess.run(argv,cwd=ROOT,env={"PATH":env["PATH"],"LANG":"C.UTF-8"},
                            stdout=subprocess.PIPE,stderr=subprocess.PIPE,check=False,timeout=300)
        if proc.returncode!=0:
            lines=proc.stderr[-MAX_RECEIPT:].decode("ascii","replace").splitlines()
            markers=[line for line in lines if re.fullmatch(
                r"PIXH_INSTALLED_TEAM_EXECUTION_REFUSED [a-z0-9-]{1,96}",line)]
            raise ValueError(markers[0] if len(markers)==1 else "team-ui-launch-proof-unavailable")
        require(0<len(proc.stdout)<=MAX_RECEIPT,"team-ui-launch-proof-unavailable")
        result=json.loads(proc.stdout)
    require(os.readlink("/proc/self/ns/net")==parent and file_digest(native)==expected
            and file_digest(installer)==asset and receipt_path(context).read_bytes()==raw,
            "team-ui-launch-byte-or-namespace-change")
    return validate(result,context,build,asset)
