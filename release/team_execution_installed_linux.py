"""Real ordinary installed Linux Pixh UI acceptance driver (source-only).

No debug/runtime fixture feature, native test IPC, JS execution, remote
provider, key or setup bypass. Must run inside a reviewed fresh loopback-only
network namespace with private display/session bus; installer owner invokes
while the exact package is installed. No standalone install/uninstall.
"""
from contextlib import closing,contextmanager
import json
import http.client
import os
from pathlib import Path
import re
import select
import signal
import sqlite3
import subprocess
import sys
import tempfile
import time

from private_candidate import command, file_digest, require
from private_product_build import source_context, receipt_path
from private_normal_launch import fresh_profile, cleanup_identity, profile_identity, remove_owned_profile, linux_close, launch_once
from native_smoke_ci import enable_linux_subreaper, wait_linux_group_quiescent
from reset_candidate_policy import canonical,sha
from team_execution_acceptance import build_record,MAX_ASSET,INTENT
from team_execution_linux_launch import verify_isolated_rustc
from team_execution_loopback_fixture import *
from team_execution_linux_ui import (
    TEAM,SETTINGS,PORT as DRIVER_PORT,NATIVE_PORT,WebDriver,WebDriverTransportError,ExecutionEnableObservation,NativeDialogs,
    verify_namespace,exact_tools,process_isolated,private_display,owned_child,wait_for,
    listeners,exact_inspector,verify_atspi_api,
)

TEAM_TITLE="Pixh - Enable native team catalog"
EXEC_TITLE="Pixh - Enable team execution storage"
ENABLE_TITLE="Pixh - Enable model runtime"
SETUP_TITLE="Pixh - Confirm provider configuration"
BIND_TITLE="Pixh - Bind team member model"
SEND_TITLE="Pixh - Confirm team task request"
REVIEW_TITLE="Pixh - Review team task result"
LOCAL_WARNING="Local service on this computer. HTTP is not encrypted. No API key is sent."


def strict_id(value):
    require(type(value) is str and re.fullmatch(r"[1-9][0-9]{0,15}",value)
            and int(value)<2**53,"team-ui-id")
    return int(value)


def revision(root):
    db=root/"profile-v1"/"catalog-v2.sqlite3"
    require(db.is_file() and not db.is_symlink(),"team-ui-catalog")
    with closing(sqlite3.connect(db.as_uri()+"?mode=ro",uri=True,timeout=2)) as c:
        r=c.execute("SELECT revision FROM catalog_meta WHERE singleton=1").fetchone()
        require(r and type(r[0]) is int and 0<r[0]<2**53,"team-ui-revision")
        return r[0]


def text(client,selector):
    item=client.visible(selector)
    return client.property(item,"text") if item else ""


def visible_id(client,label):
    def read():
        board=text(client,"#catalog-board")
        matches=re.findall(re.escape(label)+r" · #([1-9][0-9]{0,15})(?![0-9])",board)
        # The member name may appear in task assign labels; all observed
        # occurrences must agree on one exact durable ID.
        require(len(set(matches))<=1,"team-ui-ambiguous-id")
        return strict_id(matches[0]) if matches else None
    return wait_for(read,"team-ui-id-readback")


def profile_row(client):
    def read():
        raw=text(client,"#provider-list")
        matches=re.findall(re.escape(MODEL)+r" · #([1-9][0-9]{0,15}) / v([1-9][0-9]{0,15}) · 当前配置 · 本机 HTTP（无需密钥）",raw)
        require(len(set(matches))<=1,"team-ui-profile-ambiguous")
        return tuple(map(strict_id,matches[0])) if matches else None
    return wait_for(read,"team-ui-profile-readback")


def content_contains(client,selector,parts):
    return all(part in text(client,selector) for part in parts)


READBACK_STAGES={
    "team-enabled":("#team-setup-status",(TEAM_TITLE,"Enable local team catalog")),
    "execution-enabled":("#team-execution-status",(EXEC_TITLE,"Enable local execution setup")),
    "runtime-enabled":("#provider-status",(ENABLE_TITLE,"Enable for this session")),
    "profile-denied":("#provider-status",(SETUP_TITLE,"Cancel")),
    "profile-approved":("#provider-status",(SETUP_TITLE,"Confirm setup")),
    "task-assigned":("#catalog-board",None),
    "member-bound":("#team-member-profiles-status",(BIND_TITLE,"Bind member model")),
    "send-denied":("#catalog-board",(SEND_TITLE,"Cancel")),
    "review-accepted":("#catalog-board",(REVIEW_TITLE,"Confirm review")),
    "cancel-recorded":("#catalog-board",None),
}


def wait_ui_readback(client,selector,parts,stage,recheck,window,disposition=None):
    require(stage in READBACK_STAGES and READBACK_STAGES[stage]==(selector,disposition),
            "team-ui-readback-stage")
    # Exactly the original 25 s observation budget, and at most one
    # observation retry after a genuine native decision has dismissed.
    # No replay of any action, setup, model request, or modal response.
    require(client._readback_deadline is None,"team-ui-readback-reentrant")
    initial_session=client.session
    require(type(initial_session) is str and initial_session,"team-ui-readback-session")
    deadline=time.monotonic()+25
    client._readback_deadline=deadline
    recovered=False
    prefix="team-ui-read-"+stage+"-"
    try:
        while time.monotonic()<deadline:
            try:
                if content_contains(client,selector,parts):
                    require(time.monotonic()<=deadline,"team-ui-readback-deadline")
                    return
            except WebDriverTransportError as exc:
                # Only RemoteDisconnected at the read-only selector/display/
                # text observation; no other protocol or connection errors.
                if recovered or disposition is None or exc.category!="remote-disconnect" or exc.operation not in ("elements","displayed","text"):
                    raise ValueError(prefix+exc.operation+"-"+exc.phase+"-"+exc.category) from None
                recovered=True
                # Revalidate the originally pinned native process, group,
                # namespace, driver, bytes and listeners; then exact same
                # session and originally pinned window. Any recheck failure
                # is terminal. Never open a new session or re-click.
                recheck()
                require(time.monotonic()<deadline and client.session==initial_session,
                        "team-ui-readback-session-changed")
                try:
                    current=client.window()
                except WebDriverTransportError as recheck_error:
                    raise ValueError(prefix+"recheck-"+recheck_error.operation+"-"+recheck_error.category) from None
                require(current==window and client.session==initial_session,
                        "team-ui-readback-session-changed")
                recheck()
            except ValueError as exc:
                code=refusal_code(exc)
                if code and code.startswith("webdriver-http-"):
                    raise ValueError(prefix+code[len("webdriver-http-"):]) from None
                raise
            time.sleep(min(.1,max(0,deadline-time.monotonic())))
        raise ValueError(prefix+"timeout")
    finally:
        client._readback_deadline=None

def exercise(client,dialogs,fixture,root,recheck,window):
    def counts(expected):
        require(fixture.counts()==(expected,0),"team-ui-unexpected-request")
    def before(expected,authorize=None):
        def check():
            recheck();counts(expected)
            if authorize is not None:fixture.authorize_once(authorize)
        return check
    def click(selector,*,enabled_observation=None):
        with environment_check("ui-focus"):
            dialogs.focus(dialogs.main)
        with environment_check("ui-click"):
            if enabled_observation is None:client.click(selector,recheck)
            else:client.click(selector,recheck,enabled_observation=enabled_observation)
    def enter(selector,value):
        with environment_check("ui-focus"):
            dialogs.focus(dialogs.main)
        with environment_check("ui-enter"):
            client.enter(selector,value,recheck)
    def choose(selector,value,label):
        with environment_check("ui-focus"):
            dialogs.focus(dialogs.main)
        with environment_check("ui-select"):
            client.select(selector,selector+' option[value="'+str(value)+'"]',str(value),label,recheck)
    def wait_text(stage,selector,*parts,disposition=None):
        with environment_check("ui-readback"):
            wait_ui_readback(client,selector,parts,stage,recheck,window,disposition)
    def decision(title,button,body,count,authorize=None):
        with environment_check("ui-dialog"):
            dialogs.decision(title,button,body,before(count,authorize))
        # Only after the verified native dialog disposition and dismissal.
        return (title,button)
    recheck();counts(0)
    click(TEAM);click("#team-setup-refresh")
    rev=revision(root);click("#team-setup-enable")
    modal=decision(TEAM_TITLE,"Enable local team catalog",(f"Catalog revision: {rev}","verify a private backup",
             "does not enable model runtime"),0)
    wait_text("team-enabled","#team-setup-status","原生团队目录已启用",disposition=modal)
    click("#team-execution-refresh")
    rev=revision(root)
    # Exact stage from hosted bdb928: the catalog modal and its committed
    # readback already passed, and the refresh click returned normally.
    # No renderer token; this one test-owned permit cannot replay either.
    click("#team-execution-enable",enabled_observation=ExecutionEnableObservation(client.session,window))
    modal=decision(EXEC_TITLE,"Enable local execution setup",(f"Catalog revision: {rev}","upgrade it to v5",
             "does not activate a provider"),0)
    wait_text("execution-enabled","#team-execution-status","执行配置已启用",disposition=modal)
    click(SETTINGS)
    rev=revision(root);click("#provider-enable")
    modal=decision(ENABLE_TITLE,"Enable for this session",(f"Catalog revision: {rev}",
             "does not send a model request"),0)
    wait_text("runtime-enabled","#provider-status","原生模型服务已启用",disposition=modal)
    def fill_profile():
        choose("#provider-transport","local-loopback-anonymous","本机 HTTP 服务（无需密钥）")
        enter("#provider-endpoint",ENDPOINT);enter("#provider-model",MODEL)
        mode=client.element("#provider-mode");key=client.element("#provider-key")
        require(mode and key and client.property(mode,"property/value")=="anonymous"
                and client.property(mode,"displayed") is False
                and client.property(key,"displayed") is False
                and client.property(key,"property/value")=="","team-ui-local-no-credential")
    fill_profile();click("#provider-create-submit")
    setup=(ENDPOINT,"Model: "+MODEL,"Anonymous; no credential.",LOCAL_WARNING,"No model request will be sent by setup.")
    modal=decision(SETUP_TITLE,"Cancel",setup,0)
    wait_text("profile-denied","#provider-status","未批准模型配置",disposition=modal)
    counts(0)
    fill_profile();click("#provider-create-submit")
    modal=decision(SETUP_TITLE,"Confirm setup",setup,0)
    wait_text("profile-approved","#provider-status","模型配置已启用，发送前仍需原生确认。",disposition=modal)
    profile,profile_rev=profile_row(client);counts(0)
    click(TEAM);click("#catalog-refresh")
    click("#catalog-create-member");choose("#catalog-field-kind","agent-seat","计划智能体席位（未配置运行时）")
    enter("#catalog-field-name",MEMBER);enter("#catalog-field-roleLabel",ROLE);click("#catalog-save")
    member=visible_id(client,MEMBER)
    tasks=[]
    for title,desc in zip(TITLES,DESCRIPTIONS):
        click("#catalog-create-task");choose("#catalog-field-kind","planned-execution","计划执行任务（未启动）")
        enter("#catalog-field-title",title);enter("#catalog-field-description",desc);click("#catalog-save")
        task=visible_id(client,title);require(task not in tasks,"team-ui-task-id");tasks.append(task)
        click(f"#catalog-assign-{task}");choose("#catalog-field-memberId",member,f"{MEMBER} · #{member}")
        click("#catalog-save")
        wait_text("task-assigned","#catalog-board",title+f" · #{task}","负责人："+MEMBER+f" · #{member}")
    click("#team-member-profiles > summary");click("#team-member-profiles-refresh")
    choose("#team-member-choice",member,f"{MEMBER} · #{member}")
    choose("#team-profile-choice",profile,f"{MODEL} · #{profile} / v{profile_rev}")
    click("#team-member-profile-save")
    modal=decision(BIND_TITLE,"Bind member model",("Member: "+MEMBER+f" / id {member} / revision ",
             f"Profile: {profile} / revision {profile_rev}","Model: "+MODEL,"Destination: "+ENDPOINT,
             LOCAL_WARNING,"No credential is copied"),0)
    wait_text("member-bound","#team-member-profiles-status","成员模型绑定已核验",disposition=modal)
    def send(task,index,approve):
        counts(index)
        click(f"#team-action-read-{task}");click(f"#team-action-send-{task}")
        body=(f"Task: {TITLES[index]} / id {task}",f"Assigned member: {MEMBER} / id {member}",
              "Destination: "+ENDPOINT,"Model: "+MODEL,f"Profile: {profile} / revision {profile_rev}",
              f"Context: task description, member role and 0 dependency records; {len(context_text(index).encode())} content bytes",
              LOCAL_WARNING,"No automatic resend")
        return decision(SEND_TITLE,"Send task once" if approve else "Cancel",body,index,index if approve else None)
    modal=send(tasks[0],0,False)
    wait_text("send-denied","#catalog-board","未批准本次操作。",disposition=modal);counts(0)
    send(tasks[0],0,True)
    wait_for(lambda:fixture.counts()==(1,0),"team-ui-first-post")
    def refresh_until(task,parts,seconds=20):
        deadline=time.monotonic()+seconds
        while time.monotonic()<deadline:
            counts(1 if task==tasks[0] else 2)
            if content_contains(client,"#catalog-board",parts):return
            click(f"#team-action-read-{task}")
            time.sleep(.2)
        raise ValueError("team-ui-outcome-readback")
    refresh_until(tasks[0],("已关闭","待审核",REPLY))
    board=text(client,"#catalog-board")
    run_ids=re.findall(r"运行 #([1-9][0-9]{0,15})",board)
    result_ids=re.findall(r"结果 #([1-9][0-9]{0,15}) · 待审核",board)
    require(len(set(run_ids))==len(set(result_ids))==1,"team-ui-review-binding")
    run,result=strict_id(run_ids[0]),strict_id(result_ids[0])
    click(f"#team-action-review-accept-{tasks[0]}")
    modal=decision(REVIEW_TITLE,"Confirm review",(f"Task: {tasks[0]}",f"Run: {run}",f"Result: {result}",
             f"Result body: {len(REPLY.encode())} bytes","accepted result may satisfy","No model request"),1)
    wait_text("review-accepted","#catalog-board","审核接受已核验。","已接受",REPLY,disposition=modal);counts(1)
    send(tasks[1],1,True)
    require(fixture.pending.wait(8),"team-ui-unknown-post");counts(2)
    # Hold the second actual stream and request cancellation; native worker
    # settles remote outcome unknown, never a synthetic result.
    click(f"#team-action-cancel-{tasks[1]}")
    # A click alone is not a committed cancellation. A natural EOF or
    # refused/unknown acknowledgement must not pass as a cancel proof.
    wait_text("cancel-recorded","#catalog-board","取消请求已记录，不代表远端已停止。")
    counts(2)
    refresh_until(tasks[1],("远端结果未知","已关闭"));counts(2)
    require(not content_contains(client,"#catalog-board",("任务运行记录已核验。","待审核")),"team-ui-unknown-result")
    return tuple(tasks),member,run,result


# Diagnostic scope labels are from this reviewed driver alone. Exception
# text, command arguments, paths, output and environment values are never
# included in the fallback. Preserve all previously fixed assertion codes.
def refusal_code(exc):
    reason=exc.args[0] if isinstance(exc,ValueError) and len(exc.args)==1 else ""
    if type(reason) is str and reason in (
        "product-build-hosted-ci","product-build-runner","product-build-source",
        "product-build-rust-host","product-build-run","product-build-execution-mode",
        "product-build-execution-admission"):
        return reason
    return (reason if type(reason) is str and len(reason)<=96 and re.fullmatch(
        r"(?:team-[a-z0-9-]+|webdriver-[a-z0-9-]+|linux-product-ui-[a-z0-9-]+|fixture-[a-z0-9-]+|native-[a-z0-9-]+)",reason)
        else None)


@contextmanager
def environment_check(stage):
    require(stage in ("rustc","source-context","namespace","display","tools","gi","listeners",
        "profile-prep","window-manager","fixture-start","driver-start","native-driver-owner",
        "webdriver-ready","webdriver-session","product-child","product-owner","native-dialog-owner",
        "atspi-bus","exercise","ui-focus","ui-click","ui-enter","ui-select","ui-readback","ui-dialog",
        "normal-exit","driver-exit","durable-readback","reopen","profile-cleanup","process-cleanup","final-bytes"),
            "team-ui-check-stage")
    try:
        yield
    except Exception as exc:
        code=refusal_code(exc)
        if code:
            raise
        if isinstance(exc,subprocess.CalledProcessError):
            # Only identify a reviewed fixed executable, never argv or output.
            cmd=exc.cmd
            name=cmd[0] if isinstance(cmd,(list,tuple)) and cmd and type(cmd[0]) is str else None
            category="command-"+name if name in ("git","rustc","ip","gdbus","ss","dpkg","dpkg-query","wmctrl","xdotool","xprop","xwininfo","openbox") else "command"
        elif isinstance(exc,FileNotFoundError):category="missing-file"
        elif isinstance(exc,PermissionError):category="permission"
        elif isinstance(exc,ImportError):category="import"
        elif isinstance(exc,KeyError):category="missing-field"
        elif isinstance(exc,subprocess.TimeoutExpired):category="timeout"
        elif isinstance(exc,http.client.HTTPException):category="webdriver-http"
        elif isinstance(exc,sqlite3.Error):category="sqlite"
        elif isinstance(exc,TimeoutError):category="timeout"
        elif isinstance(exc,TypeError):category="type"
        elif isinstance(exc,AttributeError):category="attribute"
        elif isinstance(exc,ValueError):category="invalid-value"
        elif isinstance(exc,OSError):category="os"
        else:category="unexpected"
        raise ValueError("team-ui-check-"+stage+"-"+category) from None

def native_environment(context):
    require(context["intent"]==INTENT and context["target"]=="linux-x64"
            and context["linuxLoopbackRequested"] is True,"team-ui-private-intent")
    with environment_check("namespace"):
        namespace=verify_namespace(os.environ)
    with environment_check("display"):
        display_pid=private_display(os.environ,namespace)
    with environment_check("tools"):
        driver,webkit,tools=exact_tools(os.environ)
    with environment_check("gi"):
        import gi
        gi.require_version("Atspi","2.0")
        from gi.repository import Atspi
        verify_atspi_api(Atspi)
    with environment_check("listeners"):
        listeners({})
    print("PIXH_TEAM_UI_STAGE environment-verified",file=sys.stderr,flush=True)
    return namespace,display_pid,driver,webkit,tools,Atspi


def isolated_app_scope(work):
    app_names={"PATH","LANG","LC_ALL","DISPLAY","XAUTHORITY","DBUS_SESSION_BUS_ADDRESS","USER","LOGNAME"}
    app_env={k:v for k,v in os.environ.items() if k in app_names}
    root=fresh_profile("linux-x64",work,"com.ojbkxc.pixh",app_env)
    app_env["DBUS_SYSTEM_BUS_ADDRESS"]="unix:path="+str(work/"no-system-bus")
    return root,app_env


def start_window_manager(work,app_env):
    return subprocess.Popen(["openbox"],cwd=work,env=app_env,
                            stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)


def verify_window_manager(wm,namespace,app_env):
    time.sleep(1);require(wm.poll() is None,"team-ui-window-manager")
    process_isolated(wm.pid,namespace,app_env)
    listeners({})


def start_webdriver(driver,webkit,work,app_env):
    return subprocess.Popen([str(driver),"--port",str(DRIVER_PORT),"--native-port",str(NATIVE_PORT),
        "--native-host","127.0.0.1","--native-driver",str(webkit)],cwd=work,env=app_env,
        start_new_session=True,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)


def owned_webdriver_ready(proc,webkit,native,work,namespace,app_env,extra_listeners):
    with environment_check("native-driver-owner"):
        native_pid,native_stamp=wait_for(lambda:owned_child(proc.pid,webkit,work,namespace,proc.pid),
                                         "team-ui-webkit-child")
    with environment_check("webdriver-ready"):
        client=WebDriver(native)
        def ready():
            try:return client.ready()
            except (OSError,ValueError):return False
        wait_for(ready,"team-ui-driver-ready")
        # Same actual process and listener checks used during install, before
        # any session opens. The only preflight HTTP method is GET /status.
        require(proc.poll() is None and
                owned_child(proc.pid,webkit,work,namespace,proc.pid)==(native_pid,native_stamp),
                "team-ui-driver-owner-changed")
        for pid in (proc.pid,native_pid):process_isolated(pid,namespace,app_env)
        listeners({DRIVER_PORT:proc.pid,NATIVE_PORT:native_pid,**extra_listeners})
    return client,native_pid,native_stamp


def idle_driver_preflight(namespace,driver,webkit):
    # Actual no-product setup: identical shell scope, tools, owned WM and
    # driver launch and /status. No IPC, WebDriver session or provider.
    with environment_check("profile-prep"):
        enable_linux_subreaper()
        temp=Path(os.environ["RUNNER_TEMP"]).resolve(strict=True)
    with environment_check("profile-cleanup"), tempfile.TemporaryDirectory(prefix="pixh-installed-team-",dir=temp) as tmp:
        work=Path(tmp).resolve(strict=True)
        with environment_check("profile-prep"):
            root,app_env=isolated_app_scope(work)
        with environment_check("window-manager"):
            wm=start_window_manager(work,app_env)
        proc=None
        try:
            with environment_check("window-manager"):
                verify_window_manager(wm,namespace,app_env)
            with environment_check("driver-start"):
                proc=start_webdriver(driver,webkit,work,app_env)
            client,native_pid,native_stamp=owned_webdriver_ready(
                proc,webkit,Path("/usr/bin/pixh"),work,namespace,app_env,{})
            with environment_check("webdriver-ready"):
                require(client.session is None and wm.poll() is None and
                        not root.exists() and not root.is_symlink(),"team-ui-idle-preflight-no-product")
        finally:
            with environment_check("process-cleanup"):
                try:
                    if proc is not None:
                        # Only the new test-owned driver group, exactly the
                        # existing failure-cleanup method; no running app or
                        # session and no inference of a normal product exit.
                        if proc.poll() is None:
                            os.killpg(proc.pid,signal.SIGKILL);proc.wait(timeout=10)
                        quiescent,_=wait_linux_group_quiescent(proc.pid)
                        require(quiescent,"team-ui-idle-preflight-driver-cleanup")
                finally:
                    if wm.poll() is None:wm.terminate();wm.wait(timeout=10)
        with environment_check("profile-cleanup"):
            listeners({})
            require(not root.exists() and not root.is_symlink(),
                    "team-ui-idle-preflight-no-product")

def environment_preflight():
    with environment_check("rustc"):
        verify_isolated_rustc(os.environ)
    with environment_check("source-context"):
        context=source_context("linux-x64")
    namespace,display_pid,driver,webkit,tools,Atspi=native_environment(context)
    idle_driver_preflight(namespace,driver,webkit)
    # Environment and idle driver service only; no app/session/provider.
    return {"schema":"pixh-team-ui-environment-preflight-v2",**{k:context[k] for k in
            ("sourceCommit","sourceTree","target","runId","runAttempt","entrypoint")},
            "environmentVerified":True,"ownedWindowManagerVerified":True,
            "ownedDriverStatusVerified":True,"driverCleanupVerified":True,
            "nativeLaunched":False,"sessionCreated":False,
            "providerListenerOpened":False,"publicationAuthorized":False}


def run_installed(native,installer):
    with environment_check("rustc"):
        verify_isolated_rustc(os.environ)
    with environment_check("source-context"):
        context=source_context("linux-x64")
    require(context["intent"]==INTENT and context["target"]=="linux-x64" and context["linuxLoopbackRequested"] is True,"team-ui-private-intent")
    require(native==Path("/usr/bin/pixh") and native.resolve(strict=True)==native
            and command("dpkg-query","-S",str(native)).decode().strip()=="pixh: /usr/bin/pixh",
            "team-ui-installed-package")
    require(command("dpkg-query","-W","-f=${Status}\t${Version}\t${Architecture}","pixh").decode()
            ==f"install ok installed\t{context['version']}\tamd64","team-ui-installed-version")
    temp=Path(os.environ["RUNNER_TEMP"]).resolve(strict=True)
    require(installer.is_relative_to(temp) and installer.name==f"Pixh-{context['version']}-linux-x64.deb",
            "team-ui-installer-path")
    asset=file_digest(installer);require(0<asset[0]<=MAX_ASSET,"team-ui-installer-bytes")
    native_digest=file_digest(native)
    raw=receipt_path(context).read_bytes();build=json.loads(raw)
    require(build==build_record(context,build["baselineNativeSha256"],native),"team-ui-build-receipt")
    namespace,display_pid,driver,webkit,tools,Atspi=native_environment(context)
    with environment_check("profile-prep"):
        enable_linux_subreaper()
    with environment_check("profile-cleanup"), tempfile.TemporaryDirectory(prefix="pixh-installed-team-",dir=temp) as tmp:
        with environment_check("profile-prep"):
            work=Path(tmp).resolve(strict=True)
            root,app_env=isolated_app_scope(work)
        with environment_check("window-manager"):
            wm=start_window_manager(work,app_env)
        proc=None
        try:
            with environment_check("window-manager"):
                verify_window_manager(wm,namespace,app_env)
            with environment_check("fixture-start"), serve(lambda:verify_namespace(os.environ)) as fixture:
                with environment_check("fixture-start"):
                    listeners({PORT:os.getpid()})
                with environment_check("driver-start"):
                    proc=start_webdriver(driver,webkit,work,app_env)
                client,native_pid,native_stamp=owned_webdriver_ready(
                    proc,webkit,native,work,namespace,app_env,{PORT:os.getpid()})
                with environment_check("webdriver-session"):
                    client.start()
                with environment_check("product-child"):
                    product_pid,stamp=wait_for(lambda:owned_child(native_pid,native,work,namespace,proc.pid),"team-ui-product-child")
                    inspector=exact_inspector(product_pid)
                def recheck():
                    with environment_check("product-owner"):
                        require(proc.poll() is None and owned_child(proc.pid,webkit,work,namespace,proc.pid)==(native_pid,native_stamp)
                                and owned_child(native_pid,native,work,namespace,proc.pid)==(product_pid,stamp)
                                and verify_namespace(os.environ)==namespace and private_display(os.environ,namespace)==display_pid
                                and file_digest(native)==native_digest and file_digest(installer)==asset,"team-ui-ownership-changed")
                        for pid in (proc.pid,native_pid,product_pid):process_isolated(pid,namespace,app_env)
                        listeners({DRIVER_PORT:proc.pid,NATIVE_PORT:native_pid,inspector:product_pid,PORT:os.getpid()})
                with environment_check("native-dialog-owner"):
                    recheck();window=client.window();dialogs=NativeDialogs(Atspi,product_pid,recheck)
                with environment_check("atspi-bus"):
                    # Verify the AT-SPI accessibility bus itself belongs to the
                    # same no-egress namespace before authorizing any modal.
                    address=command("gdbus","call","--session","--dest","org.a11y.Bus",
                        "--object-path","/org/a11y/bus","--method","org.a11y.Bus.GetAddress").decode()
                    m=re.fullmatch(r"\('([^']+)',\)\s*",address)
                    require(m is not None and m.group(1).startswith("unix:"),"team-ui-atspi-address")
                    out=command("gdbus","call","--address",m.group(1),"--dest","org.freedesktop.DBus",
                        "--object-path","/org/freedesktop/DBus","--method",
                        "org.freedesktop.DBus.GetConnectionUnixProcessID","org.freedesktop.DBus").decode()
                    m=re.fullmatch(r"\(uint32 ([1-9]\d*),\)\s*",out);require(m is not None,"team-ui-atspi-bus")
                    process_isolated(int(m.group(1)),namespace)
                with environment_check("exercise"):
                    tasks,member,run,result=exercise(client,dialogs,fixture,root,recheck,window)
                with environment_check("normal-exit"):
                    recheck();require(client.window()==window,"team-ui-window-changed")
                    observed=cleanup_identity(root,"linux-x64")
                    pidfd=os.pidfd_open(product_pid)
                    try:
                        linux_close(product_pid,"Pixh")
                        require(bool(select.select([pidfd],[],[],25)[0]),"team-ui-app-exit")
                    finally:os.close(pidfd)
                    wait_for(lambda:not Path(f"/proc/{product_pid}").exists(),"team-ui-app-reap")
                with environment_check("driver-exit"):
                    proc.terminate();require(proc.wait(timeout=15)==0,"team-ui-driver-exit")
                    quiescent,_=wait_linux_group_quiescent(proc.pid);require(quiescent,"team-ui-driver-cleanup")
                    listeners({PORT:os.getpid()})
                with environment_check("durable-readback"):
                    require(fixture.counts()==(2,0),"team-ui-request-count")
                    durable=readback(root,tasks,member,fixture.posts)
                    require(durable[tasks[0]][:2]==(run,result),"team-ui-review-durable")
                    prior=profile_identity(root)
                with environment_check("reopen"):
                    # Reopen exact installed executable directly (no driver or
                    # setup approval): no active runtime, no replay; verify exit
                    # and durable evidence unchanged, not a simulated UI state.
                    launch_once(native,"linux-x64",work,app_env,"Pixh")
                    require(profile_identity(root)==prior and readback(root,tasks,member,fixture.posts)==durable
                            and fixture.counts()==(2,0),"team-ui-reopen-no-replay")
            with environment_check("profile-cleanup"):
                listeners({})
                require(cleanup_identity(root,"linux-x64")==observed,"team-ui-profile-identity")
                remove_owned_profile(root,"linux-x64",observed)
        finally:
            with environment_check("process-cleanup"):
                if proc is not None and proc.poll() is None:
                    os.killpg(proc.pid,signal.SIGKILL);proc.wait(timeout=10);wait_linux_group_quiescent(proc.pid)
                if wm.poll() is None:wm.terminate();wm.wait(timeout=10)
    with environment_check("final-bytes"):
        require(file_digest(native)==native_digest and file_digest(installer)==asset
                and receipt_path(context).read_bytes()==raw and exact_tools(os.environ)[2]==tools,
                "team-ui-final-bytes")
    return {"schema":"pixh-installed-team-execution-loopback-v1",**{k:context[k] for k in
            ("sourceCommit","sourceTree","target","runId","runAttempt","features","overlaySha256","entrypoint")},
            "nativeSha256":native_digest[1],"assetSha256":asset[1],"buildReceiptSha256":sha(canonical(build)),
            "tools":tools,"actualNativeDialogs":True,"zeroPostBeforeApproval":True,
            "exactPosts":2,"requestSha256":[h.hex() for h in fixture.posts],
            "durableAcceptedResult":True,"durableRemoteUnknownWithoutReply":True,
            "sameInstalledBinaryReopenNoReplay":True,"publicationAuthorized":False}


if __name__=="__main__":
    import argparse
    print("PIXH_TEAM_UI_STAGE python-imports-ready",file=sys.stderr,flush=True)
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--environment-preflight",action="store_true")
    parser.add_argument("--installed-native",type=Path)
    parser.add_argument("--installer",type=Path)
    args=parser.parse_args()
    try:
        require((args.environment_preflight and args.installed_native is None and args.installer is None)
                or (not args.environment_preflight and args.installed_native is not None and args.installer is not None),
                "team-ui-driver-mode")
        result=environment_preflight() if args.environment_preflight else run_installed(args.installed_native,args.installer)
        print(canonical(result).decode(),end="")
    except Exception as exc:
        raise SystemExit("PIXH_INSTALLED_TEAM_EXECUTION_REFUSED "+(refusal_code(exc) or "unclassified")) from None
