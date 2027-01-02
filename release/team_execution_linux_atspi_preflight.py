"""Private Linux installed-app AT-SPI exposure only; no automation session.

Official libatspi Accessible.get_process_id queries the accessible application's
D-Bus connection PID. WebKitGTK can embed a web-process accessibility subtree,
so every remote node must be bound to the independently owned native app or its
verified package WebKit renderer ancestry. No action, focus, text entry, consent,
provider request, WebDriver, inspector or developer IPC is invoked.
"""
import json
import os
from pathlib import Path
import re
import signal
import stat
import subprocess
import sys
import tempfile
import time

from private_candidate import ROOT,command,file_digest,require
from private_product_build import source_context,receipt_path
from private_normal_launch import (fresh_profile,profile_identity,cleanup_identity,
    verify_product_startup_disabled,remove_owned_profile,linux_close)
from native_smoke_ci import enable_linux_subreaper,wait_linux_group_quiescent
from reset_candidate_policy import canonical,sha,no_secret_env
from team_execution_acceptance import (INTENT as EXECUTION_INTENT,LINUX_ATSPI_REF,LINUX_ATSPI_ENTRYPOINT,
    MAX_ASSET,build_record)
from team_execution_linux_launch import verified_namespace_process,verify_isolated_rustc
from team_execution_linux_ui import (verify_namespace,private_display,process_stamp,
    process_isolated,listeners,window_rows,wait_for)

INTENT="verify-installed-team-linux-atspi-readonly-v1"
ENV="PIXH_LINUX_TEAM_ATSPI_PREFLIGHT_INTENT"
CONTROLS={"team":"团队任务","settings":"设置"}
WEBKIT_PACKAGE="libwebkit2gtk-4.1-0"
SCHEMA="pixh-installed-linux-team-atspi-readonly-v1"
CONTEXT_FIELDS=("sourceCommit","sourceTree","target","runId","runAttempt","features","overlaySha256","entrypoint")


def scoped(context,env):
    require(context.get("intent")==EXECUTION_INTENT and context.get("target")=="linux-x64"
            and context.get("entrypoint")==LINUX_ATSPI_ENTRYPOINT
            and context.get("linuxLoopbackRequested") is False
            and context.get("publicationAuthorized") is False
            and env.get("GITHUB_REF")==LINUX_ATSPI_REF and env.get(ENV)==INTENT
            and "PIXH_RUN_INSTALLED_TEAM_LOOPBACK" not in env,
            "team-atspi-scope")


def expected_receipt(context,build,asset,owners):
    require(type(owners) is dict and set(owners)==set(CONTROLS)
            and all(mode in ("native-host","verified-webkit-renderer") for mode in owners.values()),
            "team-atspi-receipt-owners")
    return {"schema":SCHEMA,"status":"read-only-atspi-exposure-observed",
            **{key:context[key] for key in CONTEXT_FIELDS},
            "buildReceiptSha256":sha(canonical(build)),"nativeSha256":build["nativeSha256"],
            "assetSha256":asset[1],"ownedWindowVerified":True,"accessibilityBusVerified":True,
            "controls":{key:{"owner":owners[key],"visible":True,"enabled":True,"standardActionExposed":True}
                        for key in CONTROLS},
            "profileUnchanged":True,"ordinaryExitVerified":True,"processGroupReaped":True,
            "noProviderMetadataOrMigration":True,"webdriverSessionCreated":False,
            "providerListenerOpened":False,"controlActionInvoked":False,
            "nativeConsentVerified":False,"controlledExecutionVerified":False,"teamExecution":False,
            "publicationAuthorized":False}


def validate_final_preflight(receipt,context,build,asset):
    require(type(receipt) is dict and type(receipt.get("controls")) is dict
            and set(receipt["controls"])==set(CONTROLS)
            and all(type(value) is dict for value in receipt["controls"].values()),
            "team-atspi-receipt-shape")
    owners={key:value.get("owner") for key,value in receipt["controls"].items()}
    expected=expected_receipt(context,build,asset,owners)
    # Canonical exact bytes reject integer/bool substitutions or extra data.
    require(canonical(receipt)==canonical(expected),"team-atspi-receipt-binding")
    return receipt


def launch(native,installer,expected):
    env=os.environ.copy();no_secret_env(env)
    context=source_context("linux-x64");scoped(context,env)
    require(env.get("PIXH_ALLOW_DISPOSABLE_SYSTEM_INSTALL")=="1"
            and native==Path("/usr/bin/pixh") and native.resolve(strict=True)==native
            and file_digest(native)==expected,
            "team-atspi-installed-admission")
    temp=Path(env["RUNNER_TEMP"]).resolve(strict=True)
    require(installer.is_relative_to(temp) and installer.resolve(strict=True)==installer
            and installer.name==f"Pixh-{context['version']}-linux-x64.deb","team-atspi-installer")
    asset=file_digest(installer);require(0<asset[0]<=MAX_ASSET,"team-atspi-asset-size")
    raw=receipt_path(context).read_bytes();build=json.loads(raw)
    require(build==build_record(context,build["baselineNativeSha256"],native),"team-atspi-build")
    result=verified_namespace_process(env,["--installed-native",str(native),"--installer",str(installer)],150,
                                      atspi_readonly=True)
    require(file_digest(native)==expected and file_digest(installer)==asset
            and receipt_path(context).read_bytes()==raw,"team-atspi-byte-change")
    return validate_final_preflight(result,context,build,asset)


def launch_lsp(native,installer,expected):
    import linux_lsp_acceptance as lsp
    env=os.environ.copy();no_secret_env(env)
    context=source_context("linux-x64");lsp.checked(context)
    require(lsp.requested(env) and env.get(lsp.ENV)==lsp.INTENT and env.get("GITHUB_REF")==lsp.REF
            and env.get("PIXH_ALLOW_DISPOSABLE_SYSTEM_INSTALL")=="1"
            and native==Path("/usr/bin/pixh") and native.resolve(strict=True)==native
            and file_digest(native)==expected,"lsp-installed-launch-admission")
    temp=Path(env["RUNNER_TEMP"]).resolve(strict=True)
    require(installer.is_relative_to(temp) and installer.resolve(strict=True)==installer
            and installer.name==f"Pixh-{context['version']}-linux-x64.deb","lsp-installed-launch-package")
    asset=file_digest(installer)
    require(0<asset[0]<=lsp.MAX_ASSET,"lsp-installed-launch-size")
    raw=receipt_path(context).read_bytes();build=json.loads(raw)
    require(build==lsp.build_record(context,build["baselineNativeSha256"],expected),"lsp-installed-launch-build")
    result=verified_namespace_process(env,["--lsp-status","--installed-native",str(native),"--installer",str(installer)],180,
                                      atspi_readonly=True)
    require(file_digest(native)==expected and file_digest(installer)==asset
            and source_context("linux-x64")==context and receipt_path(context).read_bytes()==raw,
            "lsp-installed-launch-byte-change")
    return lsp.verify_status(result,context,build,asset)


def renderer_binary():
    entries=command("dpkg-query","-L",WEBKIT_PACKAGE).decode().splitlines()
    require(len(entries)<=4096,"team-atspi-renderer-package-bound")
    paths=[Path(row) for row in entries if row.startswith("/") and Path(row).name=="WebKitWebProcess"]
    require(len(paths)==1,"team-atspi-renderer-package")
    path=paths[0]
    owner=command("dpkg-query","-S",str(path)).decode().strip()
    require(path.resolve(strict=True)==path and stat.S_ISREG(path.lstat().st_mode)
            and os.access(path,os.X_OK) and owner in
              (WEBKIT_PACKAGE+": "+str(path),WEBKIT_PACKAGE+":amd64: "+str(path))
            and not command("dpkg","-V",WEBKIT_PACKAGE),"team-atspi-renderer-package")
    return path,file_digest(path)


def atspi_api():
    import gi
    gi.require_version("Atspi","2.0")
    from gi.repository import Atspi
    methods={"Accessible":("get_application","get_process_id","get_parent","get_child_count",
        "get_child_at_index","get_name","get_role_name","get_state_set","get_component_iface","get_action_iface"),
        "StateSet":("contains",),"Component":("get_extents",),
        "Action":("get_n_actions","get_action_name")}
    require(all(callable(getattr(getattr(Atspi,owner,None),method,None))
        for owner,names in methods.items() for method in names)
        and all(callable(getattr(Atspi,name,None)) for name in ("init","get_desktop","set_timeout")),
        "team-atspi-read-api")
    Atspi.set_timeout(1000,5000)
    require(Atspi.init() in (0,1),"team-atspi-init")
    return Atspi


def bus_identity(namespace):
    raw=command("gdbus","call","--session","--dest","org.a11y.Bus",
                "--object-path","/org/a11y/bus","--method","org.a11y.Bus.GetAddress").decode()
    m=re.fullmatch(r"\('([^']+)',\)\s*",raw)
    require(m is not None and re.fullmatch(r"unix:(?:path|abstract)=[^;,'\s]+(?:,guid=[0-9a-f]{32})?",m.group(1)),
            "team-atspi-bus-address")
    out=command("gdbus","call","--address",m.group(1),"--dest","org.freedesktop.DBus",
                "--object-path","/org/freedesktop/DBus","--method",
                "org.freedesktop.DBus.GetConnectionUnixProcessID","org.freedesktop.DBus").decode()
    m=re.fullmatch(r"\(uint32 ([1-9]\d*),\)\s*",out);require(m is not None,"team-atspi-bus-pid")
    pid=int(m.group(1));process_isolated(pid,namespace)
    require(Path(f"/proc/{pid}/exe").resolve(strict=True)==Path("/usr/bin/dbus-daemon").resolve(strict=True),
            "team-atspi-bus-binary")
    return pid,process_stamp(pid)


def window_frame(raw,properties,window,pid):
    def field(pattern,value):
        rows=re.findall(pattern,value,re.MULTILINE)
        require(len(rows)==1,"team-atspi-window-geometry")
        return rows[0]
    require(int(field(r"^xwininfo: Window id: (0x[0-9a-fA-F]+)(?:[ \t].*)?$",raw),16)==window
            and field(r"^[ \t]*Map State:[ \t]*(\S+)[ \t]*$",raw)=="IsViewable"
            and field(r"^[ \t]*Border width:[ \t]*(\d+)[ \t]*$",raw)=="0"
            and int(field(r"^_NET_WM_PID\(CARDINAL\) = ([1-9]\d*)$",properties))==pid,
            "team-atspi-window-identity")
    x,y,w,h=(int(field(pattern,raw)) for pattern in (
        r"^[ \t]*Absolute upper-left X:[ \t]*(-?\d+)[ \t]*$",
        r"^[ \t]*Absolute upper-left Y:[ \t]*(-?\d+)[ \t]*$",
        r"^[ \t]*Width:[ \t]*(\d+)[ \t]*$",r"^[ \t]*Height:[ \t]*(\d+)[ \t]*$"))
    l,r,t,b=map(int,field(r"^_NET_FRAME_EXTENTS\(CARDINAL\) = (\d+), (\d+), (\d+), (\d+)$",properties))
    require(all(0<=v<=512 for v in (l,r,t,b)) and x>=l and y>=t and w>0 and h>0
            and x+w+r<=1600 and y+h+b<=1000,"team-atspi-window-geometry")
    return (x-l,y-t,w+l+r,h+t+b)


def native_window(pid):
    rows=window_rows(command("wmctrl","-lp"))
    own=[window for window,owner,title in rows if owner==pid and title=="Pixh"]
    require(len(own)<=1,"team-atspi-window-ambiguous")
    if not own:return None
    window=own[0]
    require(int(command("xdotool","getactivewindow").strip())==window,"team-atspi-window-not-active")
    raw=command("xwininfo","-id",hex(window)).decode()
    prop=command("xprop","-id",hex(window),"_NET_WM_PID","_NET_FRAME_EXTENTS").decode()
    return window,window_frame(raw,prop,window,pid)


def ancestry(pid,root_pid,root_stamp,namespace,renderer):
    # get_process_id is an AT-SPI D-Bus connection PID query, not a name.
    # Require real executable and kernel parent chain all the way to our
    # exact process; all links in the same owned group and namespace.
    if pid==root_pid:
        require(process_stamp(pid)==root_stamp,"team-atspi-host-owner")
        return ("native-host",((pid,root_stamp),))
    require(type(pid) is int and pid>0 and Path(f"/proc/{pid}/exe").resolve(strict=True)==renderer,
            "team-atspi-renderer-pid")
    chain=[];seen=set();current=pid
    for _ in range(8):
        require(current>0 and current not in seen,"team-atspi-renderer-ancestry")
        seen.add(current);process_isolated(current,namespace)
        stamp=process_stamp(current)
        require(stamp[1]==root_pid and stamp[2]>=root_stamp[2],"team-atspi-renderer-group")
        chain.append((current,stamp))
        if current==root_pid:
            require(stamp==root_stamp,"team-atspi-host-owner")
            require(all(process_stamp(p)==s for p,s in chain),"team-atspi-renderer-ancestry-changed")
            return ("verified-webkit-renderer",tuple(chain))
        current=stamp[0]
    raise ValueError("team-atspi-renderer-ancestry")


def states(api,item,*required):
    st=item.get_state_set()
    require(st is not None and not st.contains(api.StateType.DEFUNCT)
            and not st.contains(api.StateType.STALE),"team-atspi-accessible-state")
    return all(st.contains(getattr(api.StateType,name)) for name in required)


def extents(api,item):
    component=item.get_component_iface();require(component is not None,"team-atspi-component")
    box=api.Component.get_extents(component,api.CoordType.SCREEN)
    require(box is not None,"team-atspi-component")
    values=(box.x,box.y,box.width,box.height)
    require(all(type(v) is int for v in values),"team-atspi-component")
    return values


def within(box,frame):
    x,y,w,h=box;fx,fy,fw,fh=frame
    return w>0 and h>0 and x>=fx and y>=fy and x+w<=fx+fw and y+h<=fy+fh


def action_exposure(api,item):
    action=item.get_action_iface();require(action is not None,"team-atspi-action-pattern")
    n=api.Action.get_n_actions(action);require(0<n<=8,"team-atspi-action-pattern")
    matches=[i for i in range(n) if api.Action.get_action_name(action,i) in ("click","press","activate")]
    require(len(matches)==1,"team-atspi-action-pattern")
    return action,matches[0]


class OwnedParentEdgeChanged(ValueError):
    """Only an otherwise owned, non-reciprocal edge may settle read-only."""
    def __init__(self,item_owner,expected_owner,observed_owner):
        super().__init__("team-atspi-tree-parent-mismatch")
        modes={"native-host":"host","verified-webkit-renderer":"renderer"}
        require(all(mode in modes for mode in (item_owner,expected_owner,observed_owner)),
                "team-atspi-tree-parent-owner")
        self.category="team-atspi-owned-parent-mismatch-"+"-".join(
            modes[mode] for mode in (item_owner,expected_owner,observed_owner))


def read_owned_nodes(api,root_pid,frame,ownership,deadline,specs):
    """One bounded owned AT-SPI tree traversal for fixed semantic observations.
    Specs map static internal keys to (label,allowed roles,state,action exposure).
    Never invoke actions here. No renderer-provided path, label, or role.
    """
    desktop=api.get_desktop(0)
    require(desktop is not None,"team-atspi-desktop")
    count=desktop.get_child_count();require(0<=count<=64,"team-atspi-desktop-bound")
    apps=[]
    for index in range(count):
        item=desktop.get_child_at_index(index)
        if item is not None and item.get_process_id()==root_pid:apps.append(item)
    require(len(apps)<=1,"team-atspi-application-ambiguous")
    if not apps:return None
    app=apps[0];require(ownership(app)=="native-host","team-atspi-app-owner")
    count=app.get_child_count();require(0<=count<=64,"team-atspi-window-bound")
    frames=[]
    for index in range(count):
        item=app.get_child_at_index(index)
        require(item is not None and ownership(item)=="native-host","team-atspi-window-owner")
        if item.get_name()=="Pixh" and item.get_role_name() in ("frame","window") and states(api,item,"SHOWING","VISIBLE"):
            require(item.get_parent()==app and extents(api,item)==frame,"team-atspi-window-association")
            frames.append(item)
    require(len(frames)<=1,"team-atspi-window-ambiguous")
    if not frames:return None
    stack=[(frames[0],app,0)];visited=0;found={};seen_controls=set()
    while stack:
        require(time.monotonic()<deadline,"team-atspi-observation-timeout")
        item,parent,depth=stack.pop()
        visited+=1
        require(item is not None,"team-atspi-tree-null-item")
        require(visited<=2048,"team-atspi-tree-node-count")
        require(depth<=32,"team-atspi-tree-depth")
        mode=ownership(item)
        observed_parent=item.get_parent()
        require(observed_parent is not None,"team-atspi-tree-parent-null")
        if observed_parent!=parent:
            # No names, roles, object paths or IDs from an unbound parent.
            # Foreign/unverified ownership raises immediately, never settles.
            raise OwnedParentEdgeChanged(mode,ownership(parent),ownership(observed_parent))
        # Only inspect the fixed semantic labels after proving actual owner.
        name=item.get_name()
        role=item.get_role_name()
        keys=[key for key,(label,roles,_,_) in specs.items() if name==label and role in roles]
        require(len(keys)<=1,"team-atspi-control-ambiguous")
        if keys:
            key=keys[0];require(key not in seen_controls,"team-atspi-control-ambiguous");seen_controls.add(key)
            if node_state(api,item,specs[key][2]):
                require(within(extents(api,item),frame),"team-atspi-control-geometry")
                if specs[key][3]:action_exposure(api,item)
                found[key]=(mode,item)
        if depth>=32:
            require(item.get_child_count()==0,"team-atspi-tree-depth")
            continue
        num=item.get_child_count()
        require(0<=num<=2048,"team-atspi-tree-child-count")
        require(visited+len(stack)+num<=2048,"team-atspi-tree-node-count")
        stack.extend((item.get_child_at_index(i),item,depth+1) for i in reversed(range(num)))
    if set(found)!=set(specs):return None
    # Re-read the exact same fixed controls; not an action or focus command.
    for key,(mode,item) in found.items():
        label,roles,state,action=specs[key]
        require(ownership(item)==mode and item.get_name()==label and item.get_role_name() in roles
            and node_state(api,item,state) and within(extents(api,item),frame),"team-atspi-control-changed")
        if action:action_exposure(api,item)
    return found

def node_state(api,item,mode):
    if not states(api,item,"SHOWING","VISIBLE"):return False
    if mode=="enabled":return states(api,item,"ENABLED","SENSITIVE")
    if mode=="disabled":return not states(api,item,"ENABLED") and not states(api,item,"SENSITIVE")
    require(mode=="visible","team-atspi-control-state-policy")
    return True

def read_controls(api,root_pid,frame,ownership,deadline):
    specs={key:(label,("push button","button"),"enabled",True) for key,label in CONTROLS.items()}
    found=read_owned_nodes(api,root_pid,frame,ownership,deadline,specs)
    return None if found is None else {key:mode for key,(mode,_) in found.items()}

# Exact ordinary UI route: three navigation-only actions, one explicit read.
# These labels are the real nativeLsp UI controls, not a production test path.
_LSP_BUTTON=("push button","button")
_LSP_STATUS=("status bar","notification","label","text","paragraph","static")
LSP_NAVIGATION=(
    ("settings","设置"),
    ("security","凭据与权限"),
    ("navigation","打开本机语言服务"),
)
LSP_READ="读取原生语言服务状态"
LSP_START="原生选择并确认启动"
LSP_INITIAL="请读取当前原生语言服务状态。"
LSP_IDLE="当前原生未开启会话。只依据实际状态，不自动执行。"

def lsp_read_idle(api,root_pid,frame,ownership,recheck,window_check,deadline):
    require(callable(getattr(api.Action,"do_action",None)),"team-atspi-lsp-action-api")
    owners={}
    parent_settle_used=False
    def wait_nodes(specs):
        nonlocal parent_settle_used
        while time.monotonic()<deadline:
            recheck();window_check()
            try:
                result=read_owned_nodes(api,root_pid,frame,ownership,deadline,specs)
            except OwnedParentEdgeChanged as changed:
                # Across the whole status route, at most one fresh read-only
                # rewalk. No object from a failed tree is reused, and no action
                # is repeated. A foreign parent, null parent or other refusal
                # never enters this path. Persistent mismatch is not accepted.
                if parent_settle_used or time.monotonic()+.2>=deadline:
                    raise ValueError(changed.category) from None
                parent_settle_used=True
                time.sleep(.2)
                recheck();window_check()
                try:
                    result=read_owned_nodes(api,root_pid,frame,ownership,deadline,specs)
                except OwnedParentEdgeChanged as persistent:
                    raise ValueError(persistent.category) from None
            if result is not None:return result
            time.sleep(.2)
        raise ValueError("team-atspi-lsp-control-unavailable")
    def invoke(key,label,found):
        # Called only with four fixed navigation/read labels. Revalidate
        # owner, window, exact role, name, action exposure and current state
        # immediately before the single actual action; never retry a write.
        recheck();window_check()
        mode,item=found[key]
        require(item.get_name()==label and item.get_role_name() in _LSP_BUTTON
                and ownership(item)==mode and node_state(api,item,"enabled")
                and within(extents(api,item),frame),"team-atspi-lsp-action-changed")
        action,index=action_exposure(api,item)
        require(api.Action.do_action(action,index) is True,"team-atspi-lsp-action-refused")
        owners[key]=mode
    for key,label in LSP_NAVIGATION:
        invoke(key,label,wait_nodes({key:(label,_LSP_BUTTON,"enabled",True)}))
    found=wait_nodes({"read":(LSP_READ,_LSP_BUTTON,"enabled",True),
                      "initialStatus":(LSP_INITIAL,_LSP_STATUS,"visible",False),
                      "start":(LSP_START,_LSP_BUTTON,"disabled",False)})
    owners["initialStatus"]=found["initialStatus"][0]
    invoke("read",LSP_READ,found)
    idle=wait_nodes({"idleStatus":(LSP_IDLE,_LSP_STATUS,"visible",False),
                     "start":(LSP_START,_LSP_BUTTON,"enabled",True)})
    owners["idleStatus"]=idle["idleStatus"][0]
    require(idle["start"][0]==found["start"][0],"team-atspi-lsp-start-owner-changed")
    owners["start"]=idle["start"][0]
    recheck();window_check()
    return owners


def run_installed(native,installer,*,lsp_status=False):
    require(type(lsp_status) is bool,"team-atspi-mode")
    verify_isolated_rustc(os.environ);context=source_context("linux-x64")
    if lsp_status:
        import linux_lsp_acceptance as lsp
        lsp.checked(context)
        require(lsp.requested(os.environ) and os.environ.get(lsp.ENV)==lsp.INTENT
                and os.environ.get("GITHUB_REF")==lsp.REF,"team-atspi-lsp-scope")
    else:scoped(context,os.environ)
    require(native==Path("/usr/bin/pixh") and native.resolve(strict=True)==native
            and command("dpkg-query","-S",str(native)).decode().strip()=="pixh: /usr/bin/pixh"
            and command("dpkg-query","-W","-f=${Status}\t${Version}\t${Architecture}","pixh").decode()
                ==f"install ok installed\t{context['version']}\tamd64","team-atspi-installed-package")
    temp=Path(os.environ["RUNNER_TEMP"]).resolve(strict=True)
    require(installer.is_relative_to(temp) and installer.resolve(strict=True)==installer
            and installer.name==f"Pixh-{context['version']}-linux-x64.deb","team-atspi-installer")
    asset=file_digest(installer);native_digest=file_digest(native)
    require(0<asset[0]<=MAX_ASSET,"team-atspi-asset-size")
    raw=receipt_path(context).read_bytes();build=json.loads(raw)
    require(build==(lsp.build_record(context,build["baselineNativeSha256"],native_digest)
                    if lsp_status else build_record(context,build["baselineNativeSha256"],native)),"team-atspi-build")
    namespace=verify_namespace(os.environ);display=private_display(os.environ,namespace)
    renderer,renderer_digest=renderer_binary();listeners({})
    api=atspi_api();bus=bus_identity(namespace);enable_linux_subreaper()
    print("PIXH_TEAM_UI_STAGE environment-verified",file=sys.stderr,flush=True)
    app_names={"PATH","LANG","LC_ALL","DISPLAY","XAUTHORITY","DBUS_SESSION_BUS_ADDRESS","USER","LOGNAME"}
    app_env={k:v for k,v in os.environ.items() if k in app_names}
    with tempfile.TemporaryDirectory(prefix="pixh-atspi-readonly-",dir=temp) as tmp:
        work=Path(tmp).resolve(strict=True)
        root=fresh_profile("linux-x64",work,"com.ojbkxc.pixh",app_env)
        app_env["DBUS_SYSTEM_BUS_ADDRESS"]="unix:path="+str(work/"no-system-bus")
        wm=subprocess.Popen(["openbox"],cwd=work,env=app_env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
        proc=None
        try:
            time.sleep(1);require(wm.poll() is None,"team-atspi-window-manager")
            process_isolated(wm.pid,namespace,app_env);listeners({})
            proc=subprocess.Popen([str(native)],cwd=work,env=app_env,start_new_session=True,
                                  stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
            stamp=process_stamp(proc.pid)
            require(stamp[:2]==(os.getpid(),proc.pid),"team-atspi-native-owner")
            proven={}
            def recheck():
                require(proc.poll() is None and process_stamp(proc.pid)==stamp
                        and Path(f"/proc/{proc.pid}/exe").resolve(strict=True)==native
                        and Path(f"/proc/{proc.pid}/cwd").resolve(strict=True)==work
                        and verify_namespace(os.environ)==namespace and private_display(os.environ,namespace)==display
                        and bus_identity(namespace)==bus and file_digest(native)==native_digest
                        and file_digest(installer)==asset and file_digest(renderer)==renderer_digest,
                        "team-atspi-owner-changed")
                process_isolated(proc.pid,namespace,app_env)
                listeners({})
                for pid,(mode,chain) in proven.items():
                    require(ancestry(pid,proc.pid,stamp,namespace,renderer)==(mode,chain),
                            "team-atspi-renderer-owner-changed")
            def owns(item):
                # Public libatspi get_process_id is the D-Bus identity of the
                # accessible's application. Do not accept arbitrary name match.
                pid=item.get_process_id()
                require(type(pid) is int and pid>0,"team-atspi-accessible-owner")
                mode,chain=ancestry(pid,proc.pid,stamp,namespace,renderer)
                if pid in proven:require(proven[pid]==(mode,chain),"team-atspi-renderer-owner-changed")
                else:proven[pid]=(mode,chain)
                app=item.get_application()
                require(app is not None and app.get_process_id() in (proc.pid,pid),
                        "team-atspi-accessible-application")
                return mode
            window,frame=wait_for(lambda:native_window(proc.pid),"team-atspi-native-window")
            recheck()
            wait_for(lambda:(root/"profile-v1"/"catalog-v2.sqlite3").is_file(),"team-atspi-profile-ready")
            before=profile_identity(root);owned=cleanup_identity(root,"linux-x64")
            verify_product_startup_disabled(root)
            def window_check():
                require(native_window(proc.pid)==(window,frame),"team-atspi-window-changed")
            if lsp_status:
                controls=lsp_read_idle(api,proc.pid,frame,owns,recheck,window_check,time.monotonic()+45)
            else:
                deadline=time.monotonic()+25
                controls=None
                while time.monotonic()<deadline:
                    recheck();window_check()
                    controls=read_controls(api,proc.pid,frame,owns,deadline)
                    if controls is not None:break
                    time.sleep(.2)
                require(controls is not None,"team-atspi-controls-unavailable")
            recheck()
            require(native_window(proc.pid)==(window,frame) and profile_identity(root)==before,
                    "team-atspi-profile-or-window-changed")
            verify_product_startup_disabled(root)
            # LSP mode used only fixed navigation/read-only status controls.
            # Neither mode invokes a business start, model, consent or picker.
            linux_close(proc.pid,"Pixh")
            require(proc.wait(timeout=20)==0,"team-atspi-normal-exit")
            quiescent,_=wait_linux_group_quiescent(proc.pid);require(quiescent,"team-atspi-process-cleanup")
            listeners({})
            require(cleanup_identity(root,"linux-x64")==owned and profile_identity(root)==before,
                    "team-atspi-profile-changed")
            verify_product_startup_disabled(root);remove_owned_profile(root,"linux-x64",owned)
        finally:
            try:
                if proc is not None and proc.poll() is None:
                    os.killpg(proc.pid,signal.SIGKILL);proc.wait(timeout=10)
                    wait_linux_group_quiescent(proc.pid)
            finally:
                if wm.poll() is None:wm.terminate();wm.wait(timeout=10)
    require(file_digest(native)==native_digest and file_digest(installer)==asset
            and receipt_path(context).read_bytes()==raw,"team-atspi-final-bytes")
    return (lsp.expected_status(context,build,asset,controls) if lsp_status
            else expected_receipt(context,build,asset,controls))


if __name__=="__main__":
    import argparse
    print("PIXH_TEAM_UI_STAGE python-imports-ready",file=sys.stderr,flush=True)
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lsp-status",action="store_true")
    parser.add_argument("--installed-native",type=Path,required=True)
    parser.add_argument("--installer",type=Path,required=True)
    args=parser.parse_args()
    try:
        print(canonical(run_installed(args.installed_native,args.installer,lsp_status=args.lsp_status)).decode(),end="")
    except Exception as exc:
        reason=exc.args[0] if isinstance(exc,ValueError) and len(exc.args)==1 else None
        if type(reason) is str and re.fullmatch(r"(?:team-atspi|lsp-installed)-[a-z0-9-]{1,80}",reason):
            code=reason
        elif isinstance(exc,subprocess.CalledProcessError):code="team-atspi-command-refused"
        elif isinstance(exc,subprocess.TimeoutExpired):code="team-atspi-command-timeout"
        elif isinstance(exc,PermissionError):code="team-atspi-permission"
        elif isinstance(exc,FileNotFoundError):code="team-atspi-missing-file"
        elif isinstance(exc,ImportError):code="team-atspi-import-refused"
        else:code="team-atspi-observation-refused"
        raise SystemExit("PIXH_INSTALLED_TEAM_EXECUTION_REFUSED "+code) from None
