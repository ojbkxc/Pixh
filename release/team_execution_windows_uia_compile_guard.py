"""Candidate-only Windows parser and literal C# compilation guard. Never launches Pixh."""
from __future__ import annotations
import os
import re
from pathlib import Path
import subprocess

from team_execution_windows_uia_preflight import TARGET,safe_environment,denial_subprocess_observation,require
from team_execution_acceptance import WIN_UIA_DENIAL_ENTRYPOINT

SCRIPT=Path(__file__).with_name("team_execution_windows_uia_compile.ps1")
PHASES=("PARSE_COMMON","PARSE_READONLY","PARSE_DENIAL","ASSEMBLIES","COMPILE_COMMON","COMPILE_DENIAL")
PARSE_ERRORS=frozenset(("UnexpectedToken","MissingEndCurlyBrace","MissingEndParenthesisInExpression",
                         "MissingEndParenthesisInMethodCall","TerminatorExpectedAtEndOfString",
                         "MissingExpression","InvalidVariableReferenceWithDrive","OTHER"))


def compiled_result(rc,stdout):
    if not isinstance(stdout,bytes) or len(stdout)>2048:return "INVALID"
    try:lines=stdout.decode("ascii","strict").splitlines()
    except UnicodeDecodeError:return "INVALID"
    expected=["PIXH_UIA_COMPILE_PHASE="+p for p in PHASES]+["PIXH_UIA_COMPILE_READY"]
    if rc==0 and lines==expected:return "READY"
    if rc==0:return "INVALID"
    phase="HOST"
    for i,p in enumerate(PHASES):
        if len(lines)>i and lines[i]=="PIXH_UIA_COMPILE_PHASE="+p:phase=p
        else:break
    valid_block="PIXH_UIA_COMPILE_BLOCKED="+phase
    if valid_block not in lines:return "INVALID"
    if phase.startswith("PARSE_"):
        label=phase.removeprefix("PARSE_")
        observed=[]
        for line in lines:
            match=re.fullmatch("PIXH_UIA_COMPILE_PARSE_ERROR="+label+r":([A-Za-z]+):L([0-9]{1,5}):C([0-9]{1,4})",line)
            if match and match[1] in PARSE_ERRORS:
                l,c=int(match[2]),int(match[3])
                if ((l==0 and c==0) or 1<=l<=10000 and 1<=c<=1000) and match[2]==str(l) and match[3]==str(c):
                    observed.append(phase+":"+match[1]+f":L{l}:C{c}")
        if len(observed)==1:return observed[0]
    return phase


def main():
    from private_product_build import source_context
    ctx=source_context(TARGET)
    require(os.name=="nt" and ctx["entrypoint"]==WIN_UIA_DENIAL_ENTRYPOINT
            and ctx["publicationAuthorized"] is False,"windows-uia-compile-scope")
    env=safe_environment(os.environ,Path(os.environ["RUNNER_TEMP"]).resolve(strict=True))
    powershell=Path(env["SYSTEMROOT"])/"System32"/"WindowsPowerShell"/"v1.0"/"powershell.exe"
    require(powershell.is_absolute() and SCRIPT.resolve(strict=True)==SCRIPT.absolute(),"windows-uia-compile-path")
    try:
        done=subprocess.run([str(powershell),"-NoProfile","-NonInteractive","-STA","-File",str(SCRIPT)],
                            env=env,stdout=subprocess.PIPE,stderr=subprocess.PIPE,timeout=90)
    except subprocess.TimeoutExpired as exc:
        print("PIXH_WINDOWS_UIA_COMPILE_BLOCKED=TIMEOUT",flush=True)
        print("PIXH_WINDOWS_UIA_COMPILE_DIAGNOSTIC="+denial_subprocess_observation(None,exc.stdout,exc.stderr),flush=True)
        raise SystemExit(1) from None
    status=compiled_result(done.returncode,done.stdout)
    if status!="READY":
        print("PIXH_WINDOWS_UIA_COMPILE_BLOCKED="+status,flush=True)
        print("PIXH_WINDOWS_UIA_COMPILE_DIAGNOSTIC="+denial_subprocess_observation(done.returncode,done.stdout,done.stderr),flush=True)
        raise SystemExit(1) from None
    print("PIXH_WINDOWS_UIA_COMPILE_READY",flush=True)


if __name__=="__main__":
    main()
