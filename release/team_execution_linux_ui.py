"""Linux private installed-product UI ownership primitives, no generic IPC or JS."""
import http.client
from contextlib import contextmanager
import ipaddress
import json
import os
from pathlib import Path
import re
import socket
import stat
import time

from private_candidate import command, file_digest, require
from team_execution_loopback_fixture import ENDPOINT, PORT as FIXTURE_PORT, MODEL, MEMBER, ROLE, TITLES, DESCRIPTIONS
PORT,NATIVE_PORT=4444,4445
MAX_RESPONSE=128*1024
ORIGINS=frozenset(("tauri://localhost","tauri://localhost/","tauri://localhost/index.html"))
ELEMENT_KEY="element-6066-11e4-a52e-4f735466cecf"
DRIVER_REGISTRY="tauri-driver 2.1.0 (registry+https://github.com/rust-lang/crates.io-index)"
TEAM='button[data-view="team"]'
SETTINGS='button[data-view="settings"]'
TEXTS={
 TEAM:("团队任务",),SETTINGS:("设置",),
 "#team-setup-refresh":("读取团队设置",),"#team-setup-enable":("启用原生团队目录",),
 "#team-execution-refresh":("读取执行配置",),"#team-execution-enable":("启用执行配置",),
 "#provider-enable":("启用原生模型服务",),"#provider-create-submit":("确认并创建模型配置",),
 "#catalog-refresh":("读取团队目录",),"#catalog-create-member":("添加原生成员",),
 "#catalog-create-task":("创建原生任务",),"#catalog-save":("保存原生目录",),
 "#team-member-profiles > summary":("成员模型配置",),
 "#team-member-profiles-refresh":("读取成员绑定",),"#team-member-profile-save":("确认绑定模型配置",),
}
INPUTS={"#provider-endpoint":(ENDPOINT,),"#provider-model":(MODEL,),
 "#catalog-field-name":(MEMBER,),"#catalog-field-roleLabel":(ROLE,),
 "#catalog-field-title":TITLES,"#catalog-field-description":DESCRIPTIONS}
OBSERVE=frozenset((*TEXTS,*INPUTS,"#provider-transport","#provider-mode","#provider-key","#provider-status","#provider-list",
 "#provider-transport option[value=\"local-loopback-anonymous\"]",
 "#catalog-board","#catalog-status","#team-setup-status","#team-execution-status",
 "#team-member-profiles-status","#team-member-profile-list","#team-member-choice","#team-profile-choice",
 "#catalog-field-kind","#catalog-field-memberId",
 "#catalog-field-kind option[value=\"agent-seat\"]","#catalog-field-kind option[value=\"planned-execution\"]"))
def labels(selector):
    if selector in TEXTS:return TEXTS[selector]
    for prefix,values in (("catalog-assign-",("分配成员",)),("team-action-read-",("查看运行状态","刷新运行状态")),
         ("team-action-send-",("运行任务",)),("team-action-cancel-",("请求取消运行",)),
         ("team-action-review-accept-",("接受结果",))):
        if re.fullmatch("#"+prefix+r"[1-9][0-9]{0,15}",selector):return values
    raise ValueError("webdriver-control-not-allowed")
def click_control_code(selector):
    # Static selector-to-category mapping only; durable record IDs, raw DOM
    # contents and arbitrary selectors are never echoed in diagnostics.
    require(bool(labels(selector)),"webdriver-control-not-allowed")
    if selector==TEAM:return "nav-team"
    if selector==SETTINGS:return "nav-settings"
    if selector=="#team-member-profiles > summary":return "team-member-profiles-summary"
    if selector in TEXTS:
        require(re.fullmatch(r"#[a-z0-9-]+",selector) is not None,"webdriver-control-not-allowed")
        return selector[1:]
    for family in ("catalog-assign","team-action-read","team-action-send",
                   "team-action-cancel","team-action-review-accept"):
        if re.fullmatch("#"+family+r"-[1-9][0-9]{0,15}",selector):
            return family
    raise ValueError("webdriver-control-not-allowed")

def selector_allowed(selector):
    if selector in OBSERVE:return True
    if re.fullmatch(r'#(?:team-member-choice|team-profile-choice|catalog-field-memberId) option\[value="[1-9][0-9]{0,15}"\]',selector):return True
    try:return bool(labels(selector))
    except ValueError:return False
DIALOGS=frozenset((
 ("Pixh - Enable native team catalog","Enable local team catalog"),
 ("Pixh - Enable team execution storage","Enable local execution setup"),
 ("Pixh - Enable model runtime","Enable for this session"),
 ("Pixh - Confirm provider configuration","Cancel"),
 ("Pixh - Confirm provider configuration","Confirm setup"),
 ("Pixh - Bind team member model","Bind member model"),
 ("Pixh - Confirm team task request","Cancel"),
 ("Pixh - Confirm team task request","Send task once"),
 ("Pixh - Review team task result","Confirm review"),
))
def safe_loopback_facts(uid, caps, no_new_privs, namespace, parent, interfaces, addresses, routes):
    require(uid != 0 and caps == (0, 0) and no_new_privs == "1"
            and re.fullmatch(r"net:\[\d+\]", namespace)
            and re.fullmatch(r"net:\[\d+\]", parent) and namespace != parent
            and interfaces == [(1, "lo")], "webdriver-private-loopback")
    require(type(addresses) is list and len(addresses) == 1, "webdriver-loopback-address")
    lo = addresses[0]
    require(lo.get("ifname") == "lo" and "UP" in lo.get("flags", [])
            and "LOOPBACK" in lo.get("flags", []), "webdriver-loopback-address")
    local = [(row.get("local"), row.get("prefixlen")) for row in lo.get("addr_info", [])]
    require(len(local) == len(set(local)) and set(local) in (
        {("127.0.0.1", 8)}, {("127.0.0.1", 8), ("::1", 128)}), "webdriver-loopback-address")
    require(routes and all(type(route) is dict for route in routes), "webdriver-loopback-route")
    for route in routes:
        dst = route.get("dst", "")
        require(route.get("dev") == "lo" and dst != "default"
                and not any(key in route for key in ("gateway", "via", "nexthops", "multipath")),
                "webdriver-loopback-route")
        net = ipaddress.ip_network(dst, strict=False)
        require((net.version == 4 and net.subnet_of(ipaddress.ip_network("127.0.0.0/8")))
                or (net.version == 6 and net == ipaddress.ip_network("::1/128")),
                "webdriver-loopback-route")
    return namespace


def verify_namespace(env):
    require(not any(k in env for k in ("GITHUB_TOKEN","GH_TOKEN","ACTIONS_RUNTIME_TOKEN",
        "ACTIONS_ID_TOKEN_REQUEST_TOKEN","ACTIONS_ID_TOKEN_REQUEST_URL","TAURI_CONFIG",
        "WEBKIT_INSPECTOR_SERVER","TAURI_WEBVIEW_AUTOMATION","TAURI_AUTOMATION"))
        and not any(k.startswith("PIXH_NATIVE_SMOKE") for k in env)
        and re.fullmatch(r":\d+(?:\.0)?", env.get("DISPLAY",""))
        and bool(env.get("DBUS_SESSION_BUS_ADDRESS")), "webdriver-private-session")
    st = dict(line.split(":", 1) for line in Path("/proc/self/status").read_text().splitlines() if ":" in line)
    routes = json.loads(command("ip","-j","route","show","table","all"))
    routes += json.loads(command("ip","-j","-6","route","show","table","all"))
    namespace = safe_loopback_facts(os.geteuid(), (int(st["CapEff"],16),int(st["CapPrm"],16)),
        st["NoNewPrivs"].strip(), os.readlink("/proc/self/ns/net"), env["PIXH_WEBDRIVER_PARENT_NETNS"],
        socket.if_nameindex(), json.loads(command("ip","-j","address","show")), routes)
    bus = command("gdbus","call","--session","--dest","org.freedesktop.DBus",
                  "--object-path","/org/freedesktop/DBus","--method",
                  "org.freedesktop.DBus.GetConnectionUnixProcessID","org.freedesktop.DBus").decode()
    match = re.fullmatch(r"\(uint32 ([1-9]\d*),\)\s*",bus)
    require(match is not None,"webdriver-session-bus")
    pid = int(match.group(1))
    require(Path(f"/proc/{pid}").stat().st_uid == os.geteuid()
            and os.readlink(f"/proc/{pid}/ns/net") == namespace,"webdriver-session-bus")
    process_isolated(pid,namespace)
    return namespace


def exact_tools(env):
    temp = Path(env["RUNNER_TEMP"]).resolve(strict=True)
    toolroot = temp / "pixh-webdriver-tools"
    require(toolroot.resolve(strict=True) == toolroot, "webdriver-tool-root")
    receipt = toolroot / ".crates2.json"
    require(receipt.is_file() and not receipt.is_symlink() and receipt.stat().st_size <= 65536,
            "webdriver-tool-receipt")
    entries = json.loads(receipt.read_text())["installs"]
    require(set(entries) == {DRIVER_REGISTRY} and entries[DRIVER_REGISTRY]["bins"] == ["tauri-driver"],
            "webdriver-tool-pin")
    driver = toolroot / "bin" / "tauri-driver"
    webkit = Path("/usr/bin/WebKitWebDriver")
    for binary in (driver, webkit):
        require(binary.resolve(strict=True) == binary and stat.S_ISREG(binary.lstat().st_mode)
                and os.access(binary, os.X_OK), "webdriver-tool-binary")
    version = command("dpkg-query","-W","-f=${Version}","webkit2gtk-driver").decode().strip()
    lib = command("dpkg-query","-W","-f=${Version}","libwebkit2gtk-4.1-0").decode().strip()
    require(version == lib and re.fullmatch(r"2\.\d+\.\d+-[0-9A-Za-z.+~:-]+", version)
            and command("dpkg-query","-S",str(webkit)).decode().strip().split(": ")[0] == "webkit2gtk-driver"
            and not command("dpkg","-V","webkit2gtk-driver"), "webdriver-native-abi")
    return driver, webkit, {"tauriDriverVersion":"2.1.0","tauriDriverSha256":file_digest(driver)[1],
      "webkitPackageVersion":version,"webkitDriverSha256":file_digest(webkit)[1]}


def token(value):
    require(isinstance(value, str) and re.fullmatch(r"[A-Za-z0-9_-]{1,128}", value),
            "webdriver-token")
    return value


def json_unique(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, "webdriver-json-duplicate")
        result[key] = value
    return result


def session_payload(native):
    return {"capabilities":{"alwaysMatch":{"browserName":"wry",
            "tauri:options":{"application":str(native),"args":[]}},"firstMatch":[{}]}}

def permitted_command(method,path,body,native,session,action):
    if (method,path,body)==("GET","/status",None): return True
    if method=="POST" and path=="/session":
        return session is None and body==session_payload(native)
    if session is None: return False
    prefix="/session/"+token(session)+"/"
    if not path.startswith(prefix): return False
    suffix=path[len(prefix):]
    if method=="GET" and body is None:
        return suffix in ("url","title","window/handles") or re.fullmatch(
            r"element/[A-Za-z0-9_-]{1,128}/(?:displayed|enabled|text|property/value|selected)",suffix) is not None
    if method=="POST" and suffix=="elements":
        return type(body) is dict and set(body)=={"using","value"} and body["using"]=="css selector" and selector_allowed(body["value"])
    if method!="POST" or action is None: return False
    kind,item,value=action
    if kind=="click": return suffix=="element/"+token(item)+"/click" and body=={}
    if kind=="clear": return suffix=="element/"+token(item)+"/clear" and body=={}
    if kind=="keys": return (value in {v for vs in INPUTS.values() for v in vs}
                            and suffix=="element/"+token(item)+"/value" and body=={"text":value})
    return False

def control_code(kind,selector):
    if kind=="click":return click_control_code(selector)
    if kind=="enter":
        require(selector in INPUTS,"webdriver-input-scope")
        return "catalog-field-role-label" if selector=="#catalog-field-roleLabel" else selector[1:]
    if kind=="select":
        require(selector in ("#provider-transport","#catalog-field-kind","#catalog-field-memberId",
                             "#team-member-choice","#team-profile-choice"),"webdriver-option-scope")
        return "catalog-field-member-id" if selector=="#catalog-field-memberId" else selector[1:]
    raise ValueError("webdriver-control-kind")


@contextmanager
def control_phase(kind,control,stage):
    require(kind in ("click","enter","select") and stage in
            ("wait","label","option","before-act","action","after-clear","keys","after-keys","after-select"),
            "webdriver-control-stage")
    try:
        yield
    except WebDriverTransportError as exc:
        # No raw selectors, tokens, response bodies or transport text.
        # 'action' and 'keys' mean the request may have been attempted; they
        # are diagnostics only, never permission to retry.
        marker="webdriver-"+kind+"-"+control+"-"+stage+"-"+exc.operation+"-"+exc.phase+"-"+exc.category
        require(re.fullmatch(r"[a-z0-9-]{1,96}",marker) is not None,"webdriver-control-diagnostic-bound")
        raise ValueError(marker) from None
    except ValueError as exc:
        # Status and body-limit errors also carry a fixed operation. Accept
        # only this explicitly reviewed grammar, not arbitrary error text.
        raw=exc.args[0] if len(exc.args)==1 else None
        match=re.fullmatch(r"webdriver-http-(status|session|elements|url|title|handles|displayed|enabled|text|value|selected|click|clear|keys)-(status-(?:[1-5][0-9]{2}|invalid)|body-limit)",raw) if type(raw) is str else None
        if match is None:raise
        marker="webdriver-"+kind+"-"+control+"-"+stage+"-"+match[1]+"-"+match[2]
        require(re.fullmatch(r"[a-z0-9-]{1,96}",marker) is not None,"webdriver-control-diagnostic-bound")
        raise ValueError(marker) from None

def wire_operation(method,path,session,action):
    # Called only after permitted_command. Never echo session/element tokens.
    if path=="/status":return "status"
    if path=="/session":return "session"
    suffix=path[len("/session/"+token(session)+"/"):]
    if suffix=="elements":return "elements"
    if suffix in ("url","title"):return suffix
    if suffix=="window/handles":return "handles"
    if method=="GET":
        return {"displayed":"displayed","enabled":"enabled","text":"text",
                "property/value":"value","selected":"selected"}[suffix.split("/",2)[2]]
    return {"click":"click","clear":"clear","keys":"keys"}[action[0]]


class WebDriverTransportError(ValueError):
    def __init__(self,operation,phase,category):
        self.operation=operation;self.phase=phase;self.category=category
        super().__init__("webdriver-http-"+operation+"-"+phase+"-"+category)


def wire_error_category(exc):
    # RemoteDisconnected is both an HTTPException and ConnectionResetError:
    # classify it first, with no raw status line, bytes or address.
    for klass,category in ((http.client.RemoteDisconnected,"remote-disconnect"),
        (http.client.IncompleteRead,"incomplete-read"),(http.client.BadStatusLine,"bad-status-line"),
        (http.client.LineTooLong,"line-too-long"),(http.client.UnknownProtocol,"unknown-protocol"),
        (http.client.CannotSendRequest,"send-state"),(http.client.ResponseNotReady,"response-state"),
        (http.client.HTTPException,"protocol"),(TimeoutError,"timeout"),
        (ConnectionResetError,"connection-reset"),(ConnectionRefusedError,"connection-refused"),
        (BrokenPipeError,"broken-pipe"),(OSError,"os")):
        if isinstance(exc,klass):return category
    raise ValueError("webdriver-http-exception-kind")

class ExecutionEnableObservation:
    """One internal exception to the no retry rule, for a read-only GET.

    Created only by the controlled exercise after its first genuine catalog
    dialog/readback and acknowledged execution-refresh click. It grants no
    new action permission; the original exact click checks remain mandatory.
    """
    def __init__(self,session,window):
        self.session=token(session);self.window=token(window)
        self._claimed=False;self._used=False

    def begin(self,client,selector):
        require(not self._claimed and selector=="#team-execution-enable"
                and client.session==self.session and client._readback_deadline is None,
                "webdriver-execution-enable-observation-scope")
        self._claimed=True

    def identity(self,client,recheck):
        recheck()
        require(client.session==self.session and client._readback_deadline is not None
                and time.monotonic()<client._readback_deadline,
                "webdriver-execution-enable-observation-identity")
        try:
            current=client.window()
        except WebDriverTransportError as exc:
            raise ValueError("webdriver-execution-enable-recheck-"+exc.operation+"-"+exc.phase+"-"+exc.category) from None
        require(current==self.window and client.session==self.session,
                "webdriver-execution-enable-observation-identity")
        recheck()
        require(client.session==self.session and time.monotonic()<client._readback_deadline,
                "webdriver-execution-enable-observation-identity")

    def recover_enabled(self,client,selector,item,recheck,exc):
        if (not self._claimed or self._used or selector!="#team-execution-enable"
                or (exc.operation,exc.phase,exc.category)!=("enabled","headers","remote-disconnect")):
            raise exc
        self._used=True
        self.identity(client,recheck)
        # Exact same DOM element and visibility; a disappearing, replaced or
        # hidden control is not proof. Only retry this single enabled GET.
        require(client.element(selector)==item and client.property(item,"displayed") is True,
                "webdriver-execution-enable-observation-element")
        enabled=client.property(item,"enabled")
        self.identity(client,recheck)
        return enabled

class WebDriver:
    def __init__(self, native):
        self.native = native
        self.session = None
        self._action = None
        self._readback_deadline = None

    def request(self, method, path, body=None):
        # Fixed direct loopback, no environment proxy, redirect, arbitrary URL,
        # script, navigation, Tauri IPC, or developer-tools API.
        require(permitted_command(method,path,body,self.native,self.session,self._action),
                "webdriver-command-refused")
        operation=wire_operation(method,path,self.session,self._action)
        timeout=15
        if self._readback_deadline is not None:
            timeout=min(timeout,self._readback_deadline-time.monotonic())
            require(timeout>0,"webdriver-readback-deadline")
        conn=None;phase="send"
        try:
            conn = http.client.HTTPConnection("127.0.0.1", PORT, timeout=timeout)
            raw = json.dumps(body).encode() if body is not None else None
            conn.request(method, path, body=raw,
                         headers={"Content-Type":"application/json","Connection":"close"})
            phase="headers";response = conn.getresponse()
            phase="body";raw = response.read(MAX_RESPONSE+1)
            require(len(raw) <= MAX_RESPONSE,"webdriver-http-"+operation+"-body-limit")
            status=response.status
            require(type(status) is int and 100<=status<=599,"webdriver-http-"+operation+"-status-invalid")
            require(status==200,"webdriver-http-"+operation+"-status-"+str(status))
            doc = json.loads(raw, object_pairs_hook=json_unique)
            require(type(doc) is dict and set(doc) == {"value"}, "webdriver-envelope")
            return doc["value"]
        except (http.client.HTTPException,OSError) as exc:
            raise WebDriverTransportError(operation,phase,wire_error_category(exc)) from None
        finally:
            if conn is not None:conn.close()

    def ready(self):
        value = self.request("GET", "/status")
        return type(value) is dict and value.get("ready") is True

    def start(self):
        value = self.request("POST", "/session", session_payload(self.native))
        require(type(value) is dict and type(value.get("capabilities")) is dict, "webdriver-session")
        self.session = token(value.get("sessionId"))

    def get(self, suffix):
        require(suffix in ("url","title","window/handles"), "webdriver-command")
        return self.request("GET", "/session/"+token(self.session)+"/"+suffix)

    def window(self):
        handles = self.get("window/handles")
        require(type(handles) is list and len(handles) == 1 and self.get("url") in ORIGINS
                and self.get("title") == "Pixh", "webdriver-owned-origin")
        return token(handles[0])

    def element(self,selector):
        require(selector_allowed(selector),"webdriver-selector")
        items=self.request("POST","/session/"+token(self.session)+"/elements",{"using":"css selector","value":selector})
        require(type(items) is list and len(items)<=1,"webdriver-element-ambiguity")
        if not items: return None
        require(type(items[0]) is dict and set(items[0])=={ELEMENT_KEY},"webdriver-element")
        return token(items[0][ELEMENT_KEY])
    def property(self,item,name):
        require(name in ("displayed","enabled","text","property/value","selected"),"webdriver-property")
        return self.request("GET","/session/"+token(self.session)+"/element/"+token(item)+"/"+name)
    def visible(self,selector,enabled=False):
        item=self.element(selector)
        if item is None or self.property(item,"displayed") is not True: return None
        if enabled and self.property(item,"enabled") is not True: return None
        return item
    def text(self,selector,expected):
        item=self.visible(selector)
        return item if item and self.property(item,"text")==expected else None
    def act(self,kind,item,value=None):
        self._action=(kind,item,value)
        try:
            endpoint={"click":"click","clear":"clear","keys":"value"}[kind]
            body={"text":value} if kind=="keys" else {}
            require(self.request("POST","/session/"+token(self.session)+"/element/"+token(item)+"/"+endpoint,body) is None,
                    "webdriver-action-result")
        finally: self._action=None
    def click(self,selector,recheck,*,enabled_observation=None):
        control=click_control_code(selector)
        if enabled_observation is not None:
            require(type(enabled_observation) is ExecutionEnableObservation,
                    "webdriver-execution-enable-observation-scope")
            enabled_observation.begin(self,selector)
        expected=labels(selector)
        last="not-observed"
        def ready():
            nonlocal last
            item=self.element(selector)
            if item is None:
                last="absent";return None
            displayed=self.property(item,"displayed")
            if displayed is not True:
                last="hidden" if displayed is False else "invalid-display";return None
            try:
                enabled=self.property(item,"enabled")
            except WebDriverTransportError as exc:
                if enabled_observation is None:raise
                enabled=enabled_observation.recover_enabled(self,selector,item,recheck,exc)
            if enabled is not True:
                last="disabled" if enabled is False else "invalid-enabled";return None
            last="ready"
            return item
        if enabled_observation is not None:
            # Same existing readiness deadline. The observation is one-shot
            # and the deadline applies to all identity/readback requests.
            self._readback_deadline=time.monotonic()+25
        try:
            with control_phase("click",control,"wait"):
                item=wait_for(ready,"webdriver-click-visible")
            if enabled_observation is not None:
                require(time.monotonic()<=self._readback_deadline,
                        "webdriver-execution-enable-observation-deadline")
        except ValueError as exc:
            if exc.args!=("webdriver-click-visible",):raise
            raise ValueError("webdriver-click-visible-"+control+"-"+last) from None
        finally:
            if enabled_observation is not None:self._readback_deadline=None
        with control_phase("click",control,"label"):
            require(self.property(item,"text") in expected,"webdriver-click-label-"+control)
        recheck()
        with control_phase("click",control,"before-act"):
            require(self.visible(selector,True)==item and self.property(item,"text") in expected,
                    "webdriver-control-changed-"+control)
        with control_phase("click",control,"action"):
            self.act("click",item)
    def enter(self,selector,value,recheck):
        require(selector in INPUTS and value in INPUTS[selector],"webdriver-input-scope")
        control=control_code("enter",selector)
        with control_phase("enter",control,"wait"):
            item=wait_for(lambda:self.visible(selector,True),"webdriver-input-visible")
        recheck()
        with control_phase("enter",control,"before-act"):
            require(self.visible(selector,True)==item,"webdriver-input-changed")
        with control_phase("enter",control,"action"):
            self.act("clear",item)
        with control_phase("enter",control,"after-clear"):
            require(self.property(item,"property/value")=="","webdriver-input-not-cleared")
        with control_phase("enter",control,"keys"):
            self.act("keys",item,value)
        with control_phase("enter",control,"after-keys"):
            require(self.property(item,"property/value")==value,"webdriver-input-readback")
    def select(self,selector,option,value,expected_label,recheck):
        code=control_code("select",selector)
        with control_phase("select",code,"wait"):
            control=wait_for(lambda:self.visible(selector,True),"webdriver-option-visible")
        with control_phase("select",code,"option"):
            item=self.element(option)
            require(item and self.property(item,"text")==expected_label and self.property(item,"enabled") is True,
                    "webdriver-option")
        recheck()
        with control_phase("select",code,"before-act"):
            require(self.visible(selector,True)==control and self.element(option)==item
                    and self.property(item,"text")==expected_label,"webdriver-option-changed")
        with control_phase("select",code,"action"):
            self.act("click",item)
        with control_phase("select",code,"after-select"):
            require(self.property(item,"selected") is True and self.property(control,"property/value")==value,
                    "webdriver-option-readback")


def process_stamp(pid):
    fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")",1)[1].split()
    require(len(fields) >= 20, "webdriver-proc-stat")
    return int(fields[1]), int(fields[2]), int(fields[19])


def owned_child(parent, exe, work, namespace, group):
    # Kernel child list, not arbitrary process-name lookup. Each accepted
    # exact executable must be a direct child inside the same private group.
    pids = Path(f"/proc/{parent}/task/{parent}/children").read_text().split()
    require(len(pids) <= 64 and all(x.isdecimal() for x in pids), "webdriver-child-bound")
    matches = []
    for raw in pids:
        pid = int(raw)
        try:
            if Path(f"/proc/{pid}/exe").resolve(strict=True) != exe:
                continue
            stamp = process_stamp(pid)
            require(stamp[:2] == (parent, group) and Path(f"/proc/{pid}").stat().st_uid == os.geteuid()
                    and Path(f"/proc/{pid}/cwd").resolve(strict=True) == work
                    and os.readlink(f"/proc/{pid}/ns/net") == namespace, "webdriver-child-identity")
            matches.append((pid, stamp))
        except FileNotFoundError:
            continue
    require(len(matches) <= 1, "webdriver-child-ambiguity")
    return matches[0] if matches else None


def wait_for(probe, code, seconds=25):
    deadline = time.monotonic()+seconds
    while time.monotonic() < deadline:
        value = probe()
        if value:
            return value
        time.sleep(.1)
    raise ValueError(code)


def exact_inspector(pid):
    # The inherited fixture environment is nonsecret. Read only the two
    # explicit automation variables and never print any raw environment.
    raw = Path(f"/proc/{pid}/environ").read_bytes()
    require(len(raw) <= 65536, "webdriver-app-environment")
    rows = raw.split(b"\0")
    flags = [r for r in rows if r.startswith(b"TAURI_WEBVIEW_AUTOMATION=")]
    endpoint = [r for r in rows if r.startswith(b"WEBKIT_INSPECTOR_SERVER=")]
    require(flags == [b"TAURI_WEBVIEW_AUTOMATION=true"] and len(endpoint) == 1,
            "webdriver-app-automation")
    m = re.fullmatch(rb"WEBKIT_INSPECTOR_SERVER=127\.0\.0\.1:(\d{1,5})",endpoint[0])
    require(m is not None and 0 < int(m.group(1)) <= 65535
            and int(m.group(1)) not in (PORT,NATIVE_PORT,FIXTURE_PORT), "webdriver-app-inspector")
    return int(m.group(1))


def listeners(expected):
    found = {}
    for line in command("ss","-H","-ltnp").decode().splitlines():
        cols = line.split(None,5)
        require(len(cols) == 6, "webdriver-listener")
        m = re.fullmatch(r"127\.0\.0\.1:(\d+)", cols[3])
        require(m is not None, "webdriver-listener-nonlocal")
        port = int(m.group(1))
        owner = re.findall(r"\bpid=(\d+),", cols[5])
        require(len(owner) == 1 and port not in found, "webdriver-listener-owner")
        found[port] = int(owner[0])
    require(found == expected, "webdriver-listener-set")


def require_no_sidecars(root):
    profile = root/"profile-v1"
    for suffix in ("-wal","-shm","-journal"):
        path = profile/("catalog-v2.sqlite3"+suffix)
        require(not path.exists() and not path.is_symlink(),"webdriver-profile-sidecars")


def window_rows(raw):
    rows = []
    for line in raw.decode().splitlines():
        parts = line.split(None, 4)
        require(len(parts) == 5 and re.fullmatch(r"0x[0-9a-fA-F]+", parts[0])
                and parts[2].isdigit(), "linux-product-ui-window-list")
        rows.append((int(parts[0], 16), int(parts[2]), parts[4]))
    return rows


def one(items, code):
    require(len(items) <= 1, code)
    return items[0] if items else None


def wait_native(probe, code, seconds=20):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        result = probe()
        if result is not None:
            return result
        time.sleep(.1)
    raise ValueError(code)


def walk(root):
    stack = [(root, 0)]
    count = 0
    while stack:
        item, depth = stack.pop()
        count += 1
        require(item is not None and count <= 4096 and depth <= 40,
                "linux-product-ui-tree-bound")
        yield item
        num = item.get_child_count()
        require(0 <= num <= 4096 and count + num <= 4096, "linux-product-ui-child-bound")
        stack.extend((item.get_child_at_index(i), depth+1) for i in reversed(range(num)))


def unique_visible(root, name, roles, visible, owner):
    found = []
    for item in walk(root):
        if item.get_name() == name and item.get_role_name() in roles and visible(item):
            require(owner(item), "linux-product-ui-accessible-owner")
            found.append(item)
    return one(found, "linux-product-ui-ambiguous-control")


def x11_modal_frame(raw, properties, window, parent, pid):
    # GTK 3.24's WindowAccessible SCREEN extents are GDK frame extents.
    # On EWMH X11 GDK derives them from the exact client geometry and
    # _NET_FRAME_EXTENTS (left, right, top, bottom), not an approximate hitbox.
    def field(pattern, value):
        rows = re.findall(pattern, value, re.MULTILINE)
        require(len(rows) == 1, "linux-product-ui-modal-geometry")
        return rows[0]

    wid = field(r"^xwininfo: Window id: (0x[0-9a-fA-F]+)(?:[ \t].*)?$", raw)
    require(int(wid, 16) == window
            and field(r"^[ \t]*Map State:[ \t]*(\S+)[ \t]*$", raw) == "IsViewable"
            and field(r"^[ \t]*Border width:[ \t]*(\d+)[ \t]*$", raw) == "0",
            "linux-product-ui-modal-geometry")
    x, y, width, height = (int(field(pattern, raw)) for pattern in (
        r"^[ \t]*Absolute upper-left X:[ \t]*(-?\d+)[ \t]*$",
        r"^[ \t]*Absolute upper-left Y:[ \t]*(-?\d+)[ \t]*$",
        r"^[ \t]*Width:[ \t]*(\d+)[ \t]*$",
        r"^[ \t]*Height:[ \t]*(\d+)[ \t]*$",
    ))
    require(0 <= x <= 16384 and 0 <= y <= 16384
            and 0 < width <= 16384 and 0 < height <= 16384,
            "linux-product-ui-modal-geometry")
    require(int(field(r"^WM_TRANSIENT_FOR\(WINDOW\): window id # (0x[0-9a-fA-F]+)$",
                      properties), 16) == parent and parent != window
            and int(field(r"^_NET_WM_PID\(CARDINAL\) = ([1-9]\d*)$", properties)) == pid,
            "linux-product-ui-modal-parent")
    states = field(r"^_NET_WM_STATE\(ATOM\) = ([A-Z0-9_, ]+)$", properties).split(", ")
    require("_NET_WM_STATE_MODAL" in states and len(states) == len(set(states))
            and all(re.fullmatch(r"_NET_WM_STATE_[A-Z0-9_]+", state) for state in states),
            "linux-product-ui-modal-x11-state")
    frame = field(r"^_NET_FRAME_EXTENTS\(CARDINAL\) = (\d+), (\d+), (\d+), (\d+)$", properties)
    left, right, top, bottom = map(int, frame)
    require(all(0 <= v <= 512 for v in (left, right, top, bottom))
            and x >= left and y >= top, "linux-product-ui-modal-geometry")
    return (x-left, y-top, width+left+right, height+top+bottom)


def native_dialog_name(item, title):
    name, role = item.get_name(), item.get_role_name()
    # Older GtkMessageDialog Warning sets ATK_ROLE_ALERT and accessible name
    # "Warning" irrespective of its visual title. The caller independently
    # verifies the exact X11 title, owner, transient, active modal and frame.
    return (name == title and role in ("dialog", "alert")) or (name, role) == ("Warning", "alert")


def unique_native_dialog(items, title, visible, modal, owner, extents, frame):
    matches = []
    for item in items:
        if item is not None and native_dialog_name(item, title) and visible(item):
            require(owner(item) and modal(item), "linux-product-ui-dialog-identity")
            matches.append(item)
    item = one(matches, "linux-product-ui-top-ambiguous")
    if item is not None:
        require(extents(item) == frame, "linux-product-ui-modal-geometry")
    return item


def verify_atspi_api(api):
    # AT-SPI 2.52 C get_name is deprecated and renamed to get_action_name
    # in GI language bindings. Verify the exact callable interface before
    # compiling or launching the product; never fall back to a guessed action.
    methods = {
        "Accessible": ("get_action_iface", "get_application", "get_process_id",
                       "get_child_count", "get_child_at_index", "get_name",
                       "get_role_name", "get_state_set", "get_component_iface",
                       "get_selection_iface", "get_text_iface"),
        "Action": ("get_n_actions", "get_action_name", "do_action"),
        "Component": ("get_extents", "grab_focus"),
        "Selection": ("select_child", "get_selected_child", "get_n_selected_children"),
        "Text": ("get_text",),
        "StateSet": ("contains",),
    }
    require(all(callable(getattr(getattr(api, owner, None), method, None))
                for owner, names in methods.items() for method in names)
            and all(callable(getattr(api, name, None)) for name in ("init", "get_desktop")),
            "linux-product-ui-atspi-interfaces")


def exact_action(api, item):
    action = item.get_action_iface()
    require(action is not None and 0 < api.Action.get_n_actions(action) <= 8,
            "linux-product-ui-action-unavailable")
    choices = [i for i in range(api.Action.get_n_actions(action))
               if api.Action.get_action_name(action, i) in ("click", "press", "activate")]
    require(len(choices) == 1, "linux-product-ui-action-ambiguous")
    require(api.Action.do_action(action, choices[0]) is True, "linux-product-ui-action-refused")


class NativeDialogs:
    def __init__(self, api, pid, recheck):
        self.a=api; self.pid=pid; self.recheck=recheck
        require(api.init() in (0, 1), "native-atspi-init")
        self.main=wait_native(lambda: self.window("Pixh"),"native-main-window")
    def process(self):
        self.recheck()

    def window(self, title):
        self.process()
        rows = window_rows(command("wmctrl", "-lp"))
        return one([w for w, p, t in rows if p == self.pid and t == title],
                   "linux-product-ui-window-ambiguous")

    def active(self, window):
        self.process()
        return int(command("xdotool", "getactivewindow").strip()) == window

    def focus(self, window):
        self.process()
        command("wmctrl", "-ia", hex(window))
        require(wait_native(lambda: True if self.active(window) else None,
                         "linux-product-ui-focus", 5), "linux-product-ui-focus")

    def same_application(self,item):
        app=item.get_application()
        return app is not None and app.get_process_id()==self.pid

    def states(self, item, *names):
        state = item.get_state_set()
        return state is not None and all(state.contains(getattr(self.a.StateType, n)) for n in names)

    def visible(self, item, *, enabled=True):
        if not self.states(item, "SHOWING", "VISIBLE"):
            return False
        if enabled and not self.states(item, "ENABLED", "SENSITIVE"):
            return False
        c = item.get_component_iface()
        if c is None:
            return False
        box = self.a.Component.get_extents(c, self.a.CoordType.SCREEN)
        return box is not None and box.width > 0 and box.height > 0 and box.x >= 0 and box.y >= 0

    def application(self):
        self.process()
        desktop = self.a.get_desktop(0)
        require(desktop is not None and desktop.get_child_count() <= 128,
                "linux-product-ui-desktop")
        apps = [desktop.get_child_at_index(i) for i in range(desktop.get_child_count())]
        return one([a for a in apps if a is not None and a.get_process_id() == self.pid],
                   "linux-product-ui-app-ambiguous")

    def top(self, title, roles):
        app = self.application()
        if app is None:
            return None
        require(app.get_child_count() <= 32, "linux-product-ui-top-level-bound")
        matches = []
        for i in range(app.get_child_count()):
            item = app.get_child_at_index(i)
            if (item is not None and item.get_name() == title
                    and item.get_role_name() in roles and self.visible(item, enabled=False)):
                require(item.get_process_id() == self.pid, "linux-product-ui-top-owner")
                matches.append(item)
        return one(matches, "linux-product-ui-top-ambiguous")

    def modal_frame(self, title, dialog):
        require(dialog != self.main and self.window("Pixh") == self.main
                and self.window(title) == dialog and self.active(dialog),
                "linux-product-ui-modal-window-changed")
        info = command("xwininfo", "-id", hex(dialog)).decode()
        properties = command("xprop", "-id", hex(dialog), "WM_TRANSIENT_FOR",
                             "_NET_WM_PID", "_NET_WM_STATE", "_NET_FRAME_EXTENTS").decode()
        return x11_modal_frame(info, properties, dialog, self.main, self.pid)

    def screen_extents(self, item):
        component = item.get_component_iface()
        require(component is not None, "linux-product-ui-modal-geometry")
        box = self.a.Component.get_extents(component, self.a.CoordType.SCREEN)
        require(box is not None, "linux-product-ui-modal-geometry")
        return (box.x, box.y, box.width, box.height)

    def dialog_root(self, title, frame):
        app = self.application()
        if app is None:
            return None
        require(app.get_child_count() <= 32, "linux-product-ui-top-level-bound")
        return unique_native_dialog(
            (app.get_child_at_index(i) for i in range(app.get_child_count())), title,
            lambda item: self.visible(item, enabled=False),
            lambda item: self.states(item, "MODAL"),
            lambda item: item.get_process_id() == self.pid and self.same_application(item),
            self.screen_extents, frame)

    def decision(self, title, button, content, before_action):
        require((title,button) in DIALOGS,
                "native-dialog-policy")
        dialog = wait_native(lambda: self.window(title), "linux-product-ui-native-dialog")
        transient = command("xprop", "-id", hex(dialog), "WM_TRANSIENT_FOR").decode().strip()
        match = re.fullmatch(r"WM_TRANSIENT_FOR\(WINDOW\): window id # (0x[0-9a-fA-F]+)", transient)
        require(dialog != self.main and match is not None and int(match.group(1), 16) == self.main,
                "linux-product-ui-modal-parent")
        self.focus(dialog)
        frame = self.modal_frame(title, dialog)
        root = wait_native(lambda: self.dialog_root(title, frame),
                        "linux-product-ui-native-accessible")
        names = []
        for item in walk(root):
            if item.get_role_name() in ("label", "text", "paragraph", "static") and self.visible(item, enabled=False):
                require(item.get_process_id() == self.pid, "linux-product-ui-dialog-content-owner")
                names.append(item.get_name() or "")
                text = item.get_text_iface()
                if text is not None:
                    names.append(self.a.Text.get_text(text, 0, -1))
        require(all(part in " ".join(names) for part in content),
                "linux-product-ui-dialog-content")
        target=wait_native(lambda: unique_visible(root,button,("push button","button"),
                          self.visible,self.same_application),"native-button-unavailable")
        require(target.get_process_id() == self.pid and self.same_application(target)
                and self.visible(target), "linux-product-ui-native-button-owner")
        # Repeat exact native ownership/modal/geometry after reading the body
        # and resolving the sole semantic button. Never send coordinate input.
        require(self.dialog_root(title, frame) == root
                and self.modal_frame(title, dialog) == frame
                and native_dialog_name(root, title) and root.get_process_id() == self.pid
                and self.same_application(root) and self.states(root, "MODAL")
                and self.visible(root, enabled=False) and self.screen_extents(root) == frame,
                "linux-product-ui-dialog-identity")
        require(self.active(dialog) and target.get_process_id() == self.pid
                and self.same_application(target) and self.visible(target),
                "linux-product-ui-native-button-owner")
        before_action()
        exact_action(self.a, target)
        wait_native(lambda: True if self.window(title) is None else None,
                 "linux-product-ui-dialog-dismissal")



def process_isolated(pid,namespace,expected_env=None):
    require(Path(f"/proc/{pid}").stat().st_uid==os.geteuid()
            and os.readlink(f"/proc/{pid}/ns/net")==namespace,"fixture-process-namespace")
    st=dict(line.split(":",1) for line in Path(f"/proc/{pid}/status").read_text().splitlines() if ":" in line)
    require(all(int(st[key].strip(),16)==0 for key in ("CapEff","CapPrm","CapAmb","CapInh"))
            and st["NoNewPrivs"].strip()=="1","fixture-process-caps")
    if expected_env is not None:
        raw=Path(f"/proc/{pid}/environ").read_bytes()
        require(len(raw)<=65536,"fixture-environment-bound")
        rows=[item.split(b"=",1) for item in raw.split(b"\0") if item]
        require(all(len(row)==2 for row in rows),"fixture-environment")
        names=[r[0] for r in rows]
        require(len(names)==len(set(names)) and not any(k.upper().startswith(b"TAURI_SIGNING_") or k.upper() in
                (b"GH_TOKEN",b"GITHUB_TOKEN",b"ACTIONS_RUNTIME_TOKEN",b"ACTIONS_ID_TOKEN_REQUEST_TOKEN")
                for k in names),"fixture-environment")
        actual=dict(rows)
        require(all(actual.get(k.encode())==v.encode() for k,v in expected_env.items()),"fixture-environment")

def private_display(env,namespace):
    # Own Xvfb and private D-Bus socket process must be visible in this
    # namespace; no unrelated host display or accessibility bus.
    display=env["DISPLAY"].split(".",1)[0]
    xauth=Path(env["XAUTHORITY"])
    require(xauth.is_absolute() and xauth.resolve(strict=True)==xauth
            and xauth.is_file() and xauth.stat().st_uid==os.geteuid()
            and stat.S_IMODE(xauth.stat().st_mode)==0o600,"fixture-xauth")
    # Xvfb-run itself is the parent wrapper, not the product process.
    # The one exact local X socket/owner must correlate with its argv.
    rows=command("ss","-H","-xlpn").decode().splitlines()
    target="/tmp/.X11-unix/X"+display[1:]
    owners=[]
    for row in rows:
        if target not in row.split(): continue
        matches=re.findall(r"\bpid=(\d+),",row)
        require(len(matches)==1,"fixture-x11-listener")
        owners.append(int(matches[0]))
    require(len(set(owners))==1,"fixture-x11-listener")
    pid=owners[0]
    process_isolated(pid,namespace)
    require(Path(f"/proc/{pid}/exe").resolve(strict=True)==Path("/usr/bin/Xvfb").resolve(strict=True)
            and display.encode() in Path(f"/proc/{pid}/cmdline").read_bytes().split(b"\0"),
            "fixture-x11-process")
    # Verify accessibility bus only after GI init creates it. Session bus
    # identity is already proven by verify_namespace.
    return pid
