"""Native Linux product UI denial gate; no UI injection or external model.

Run only inside a separately provisioned, empty disposable network namespace
containing the private Xvfb, D-Bus session, Openbox, AT-SPI and product child.
No network namespace or firewall is created/modified by this script.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time

TARGET = "linux-x64"
INTENT = "verify-product-ui-setup-denied-send"
ENDPOINT = "https://example.test/v1/chat/completions"
MODEL = "fixture-model"
PROMPT = "Pixh denial fixture"
ENABLE = "Pixh - Enable model runtime"
SETUP = "Pixh - Confirm provider configuration"
SEND = "Pixh - Confirm provider request"
POLICY = {
    ENABLE: ("Enable for this session", ("Catalog revision: 2", "verify a private backup",
                                        "This does not send a model request")),
    SETUP: ("Confirm setup", ("https://example.test:443/v1/chat/completions",
                             "Model: fixture-model", "Anonymous; no credential.",
                             "No model request will be sent by setup.")),
    SEND: ("Cancel", ("https://example.test:443/v1/chat/completions",
                      "Model: fixture-model", "Context: 1 messages, 19 content bytes",
                      "User message: 3 / catalog revision 3", "No automatic resend.")),
}
MARKER = "PIXH_PRODUCT_UI_LINUX_SETTINGS_DENIAL_OBSERVED_V1"
BASE = "be5021347005d7cf0f7f8a01bcf8835e25607209"
WORKFLOW_PATH = ".github/workflows/ui-denial-linux-private.yml"
CANDIDATE_LOG = "pixh-linux-ui-denial-candidate.jsonl"
SHARED_VERIFIER_BLOB = "56366536a0770619fe4f4231aa5c86c27d606db5"
ADDED_PATHS = frozenset({
    WORKFLOW_PATH, "release/private_product_ui_denial.py",
    "release/private_product_ui_denial_linux.py", "release/test_private_product_ui_denial_linux.py",
})
NORMAL_FLAGS = ("normalBinaryExecution", "normalWindowObserved", "normalExitVerified",
                "profileReopenVerified", "profileRemoved")
STAGES = tuple("PIXH_PRODUCT_UI_LINUX_STAGE_"+x for x in
              ("MAIN","SETTINGS","MIGRATION","PROFILE","CHAT","DENIED","CLOSED"))


# Fixed, allowlisted diagnostics. No raw exception string, accessibility tree,
# process path, display value, credential, or arbitrary subprocess output.
DIAGNOSTIC_PREFIX = "PIXH_PRODUCT_UI_LINUX_DIAGNOSTIC="
DIAGNOSTIC_PHASES = frozenset({
    "PREFLIGHT",
    "WINDOW",
    "FOCUS",
    "MAIN_ROOT",
    "CONTROL",
    "ACTION",
    "EDIT",
    "SELECTION",
    "DIALOG",
    "READBACK",
    "CLOSE",
    "CUSTODY",
})
DIAGNOSTIC_CODES = frozenset({
    "linux-product-ui-accessible-owner",
    "linux-product-ui-action-ambiguous",
    "linux-product-ui-action-refused",
    "linux-product-ui-action-unavailable",
    "linux-product-ui-ambiguous-control",
    "linux-product-ui-app-ambiguous",
    "linux-product-ui-atspi-init",
    "linux-product-ui-atspi-interfaces",
    "linux-product-ui-atspi-preflight",
    "linux-product-ui-build-changed",
    "linux-product-ui-bus-identity",
    "linux-product-ui-bus-namespace",
    "linux-product-ui-child",
    "linux-product-ui-child-bound",
    "linux-product-ui-cleanup",
    "linux-product-ui-control-changed",
    "linux-product-ui-control-unavailable",
    "linux-product-ui-desktop",
    "linux-product-ui-dialog-content",
    "linux-product-ui-dialog-content-owner",
    "linux-product-ui-dialog-dismissal",
    "linux-product-ui-dialog-identity",
    "linux-product-ui-dialog-policy",
    "linux-product-ui-driver-binary",
    "linux-product-ui-driver-parent",
    "linux-product-ui-driver-work",
    "linux-product-ui-edit-focus",
    "linux-product-ui-edit-readback",
    "linux-product-ui-focus",
    "linux-product-ui-hosted-intent",
    "linux-product-ui-isolated-network",
    "linux-product-ui-main-accessible",
    "linux-product-ui-main-changed",
    "linux-product-ui-main-window",
    "linux-product-ui-modal-parent",
    "linux-product-ui-modal-geometry",
    "linux-product-ui-modal-x11-state",
    "linux-product-ui-modal-window-changed",
    "linux-product-ui-native-accessible",
    "linux-product-ui-native-button-owner",
    "linux-product-ui-native-controls",
    "linux-product-ui-native-dialog",
    "linux-product-ui-native-path",
    "linux-product-ui-network-changed",
    "linux-product-ui-no-network-address",
    "linux-product-ui-normal-close",
    "linux-product-ui-normal-exit",
    "linux-product-ui-option",
    "linux-product-ui-option-owner",
    "linux-product-ui-prerequisite",
    "linux-product-ui-private-session",
    "linux-product-ui-proc-stat",
    "linux-product-ui-process-identity",
    "linux-product-ui-profile-identity",
    "linux-product-ui-selection",
    "linux-product-ui-selection-readback",
    "linux-product-ui-selection-refused",
    "linux-product-ui-shared-verifier",
    "linux-product-ui-source",
    "linux-product-ui-source-scope",
    "linux-product-ui-source-shape",
    "linux-product-ui-toolchain-home",
    "linux-product-ui-top-ambiguous",
    "linux-product-ui-top-level-bound",
    "linux-product-ui-top-owner",
    "linux-product-ui-tree-bound",
    "linux-product-ui-unexpected-overlay",
    "linux-product-ui-unexpected-target-dir",
    "linux-product-ui-unexpected-token",
    "linux-product-ui-window-ambiguous",
    "linux-product-ui-window-list",
    "linux-product-ui-window-manager",
    "product-ui-candidate-log-ambiguous",
    "product-ui-candidate-log-changed",
    "product-ui-candidate-log-missing",
    "product-ui-candidate-log-size",
    "product-ui-candidate-normal-binding",
    "product-ui-candidate-record",
    "product-ui-install-binding",
    "product-ui-pair-scope",
    "VALUE",
    "ATTRIBUTE",
    "TYPE",
    "RUNTIME",
    "OS",
    "SUBPROCESS",
    "TIMEOUT",
    "GI",
    "OTHER",
})
diagnostic_phase = "PREFLIGHT"


def boundary(phase):
    global diagnostic_phase
    require(phase in DIAGNOSTIC_PHASES, "linux-product-ui-native-controls")
    diagnostic_phase = phase


def diagnostic(error):
    if isinstance(error, ValueError) and len(error.args) == 1 and type(error.args[0]) is str \
            and error.args[0] in DIAGNOSTIC_CODES:
        code = error.args[0]
    elif isinstance(error, subprocess.TimeoutExpired):
        code = "TIMEOUT"
    elif isinstance(error, subprocess.SubprocessError):
        code = "SUBPROCESS"
    elif isinstance(error, AttributeError):
        code = "ATTRIBUTE"
    elif isinstance(error, TypeError):
        code = "TYPE"
    elif isinstance(error, OSError):
        code = "OS"
    elif isinstance(error, ValueError):
        code = "VALUE"
    elif type(error).__module__ == "gi.repository.GLib" or type(error).__module__ == "gi._error":
        code = "GI"
    elif isinstance(error, RuntimeError):
        code = "RUNTIME"
    else:
        code = "OTHER"
    return DIAGNOSTIC_PREFIX + diagnostic_phase + ":" + code


def child_diagnostic(raw):
    # Only exact one fixed diagnostic from the child is relayed. Never relay
    # arbitrary stderr, even when it resembles a diagnostic.
    matches = []
    for line in raw.decode("ascii", errors="replace").splitlines():
        if not line.startswith(DIAGNOSTIC_PREFIX):
            continue
        phase, sep, code = line[len(DIAGNOSTIC_PREFIX):].partition(":")
        if sep and phase in DIAGNOSTIC_PHASES and code in DIAGNOSTIC_CODES:
            matches.append(DIAGNOSTIC_PREFIX + phase + ":" + code)
    return matches[0] if len(matches) == 1 else None


OWNER_RELATION_PREFIX = "PIXH_PRODUCT_UI_LINUX_OWNER_RELATION="
PID_RELATIONS = frozenset(("SAME", "OTHER", "UNKNOWN"))
APP_RELATIONS = PID_RELATIONS | {"ABSENT"}
PARENT_RELATIONS = frozenset(("RECIPROCAL", "ROOT_UNVERIFIED", "ABSENT",
                              "CYCLE", "BOUND", "UNKNOWN"))


def pid_relation(value, expected):
    if type(value) is not int or value <= 0:
        return "UNKNOWN"
    return "SAME" if value == expected else "OTHER"


def observed_pid(item, expected):
    try:
        return pid_relation(item.get_process_id(), expected)
    except Exception:
        return "UNKNOWN"


def observed_parent_chain(item, root):
    # Diagnostic only. Never authorize an action using this result. Bound the
    # read-only traversal and classify any missing reciprocal edge separately.
    seen = []
    current = item
    reciprocal = True
    try:
        for _ in range(40):
            if current == root:
                return "RECIPROCAL" if reciprocal else "ROOT_UNVERIFIED"
            if any(current == prior for prior in seen):
                return "CYCLE"
            seen.append(current)
            parent = current.get_parent()
            if parent is None:
                return "ABSENT"
            if reciprocal:
                try:
                    index = current.get_index_in_parent()
                    count = parent.get_child_count()
                    reciprocal = (type(index) is int and type(count) is int
                                  and 0 <= index < count <= 4096
                                  and parent.get_child_at_index(index) == current)
                except Exception:
                    reciprocal = False
            current = parent
    except Exception:
        return "UNKNOWN"
    return "BOUND"


def owner_relation(item, root, app, app_pid, expected):
    # app_pid is the value used by the existing failing authorization check,
    # not a separately guessed process. All output values are fixed enums.
    root_class = observed_pid(root, expected)
    app_class = "ABSENT" if app is None else pid_relation(app_pid, expected)
    node_class = observed_pid(item, expected)
    parent_class = observed_parent_chain(item, root)
    return (OWNER_RELATION_PREFIX+"ROOT_"+root_class+":APP_"+app_class+
            ":NODE_"+node_class+":PARENT_"+parent_class)


def child_owner_relation(raw, fixed):
    # Report exactly one valid relationship only after the original EDIT
    # ownership denial. Never emit unrecognized stdout/stderr or raw IDs.
    if fixed != DIAGNOSTIC_PREFIX+"EDIT:linux-product-ui-accessible-owner":
        return None
    matches = []
    for line in raw.decode("ascii", errors="replace").splitlines():
        if not line.startswith(OWNER_RELATION_PREFIX):
            continue
        values = line[len(OWNER_RELATION_PREFIX):].split(":")
        if (len(values) == 4 and values[0].startswith("ROOT_")
                and values[0][5:] in PID_RELATIONS and values[1].startswith("APP_")
                and values[1][4:] in APP_RELATIONS and values[2].startswith("NODE_")
                and values[2][5:] in PID_RELATIONS and values[3].startswith("PARENT_")
                and values[3][7:] in PARENT_RELATIONS):
            matches.append(line)
    return matches[0] if len(matches) == 1 else None


def require(condition, code):
    if not condition:
        raise ValueError(code)


def command(*args):
    return subprocess.run(args, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                          check=True, timeout=10).stdout.decode("utf-8", "strict")


def guard_environment(env, *, private_session=True):
    from repo_identity import REPOSITORY_ID, same_repository
    require(sys.platform == "linux" and env.get("GITHUB_ACTIONS") == "true"
            and env.get("CI") == "true" and env.get("RUNNER_ENVIRONMENT") == "github-hosted"
            and env.get("RUNNER_OS") == "Linux" and env.get("RUNNER_ARCH") == "X64"
            and same_repository(env.get("GITHUB_REPOSITORY"))
            and env.get("GITHUB_REPOSITORY_ID") == str(REPOSITORY_ID)
            and env.get("GITHUB_EVENT_NAME") == "push"
            and env.get("GITHUB_JOB") == "ui_denial"
            and env.get("GITHUB_WORKFLOW") == "Pixh private Linux product UI denial"
            and re.fullmatch(r"refs/heads/ui-denial-audit/linux-[A-Za-z0-9._-]+", env.get("GITHUB_REF", ""))
            and env.get("GITHUB_WORKFLOW_SHA") == env.get("GITHUB_SHA")
            and env.get("PIXH_PRODUCT_UI_AUDIT_INTENT") == INTENT,
            "linux-product-ui-hosted-intent")
    require("TAURI_CONFIG" not in env and not any(k.startswith("PIXH_NATIVE_SMOKE") for k in env),
            "linux-product-ui-unexpected-overlay")
    require(not env.get("CARGO_TARGET_DIR"), "linux-product-ui-unexpected-target-dir")
    if not private_session:
        return
    require(not any(k in env for k in ("GITHUB_TOKEN","GH_TOKEN","ACTIONS_RUNTIME_TOKEN",
                                      "ACTIONS_ID_TOKEN_REQUEST_TOKEN","ACTIONS_ID_TOKEN_REQUEST_URL")),
            "linux-product-ui-unexpected-token")
    require(re.fullmatch(r":[0-9]+(?:\.0)?", env.get("DISPLAY", ""))
            and bool(env.get("DBUS_SESSION_BUS_ADDRESS"))
            and not env.get("NO_AT_BRIDGE")
            and re.fullmatch(r"net:\[\d+\]", env.get("PIXH_PRODUCT_UI_PARENT_NETNS", "")),
            "linux-product-ui-private-session")


def verify_scratch_source(env, git=None):
    from private_candidate import command as source_git
    git = git or source_git
    source = env.get("GITHUB_SHA", "")
    require(re.fullmatch(r"[0-9a-f]{40}", source or ""), "linux-product-ui-source-shape")
    require(git("git", "rev-parse", "HEAD").decode().strip() == source
            and git("git", "rev-list", "--parents", "-n", "1", "HEAD").decode().split() == [source, BASE]
            and not git("git", "status", "--porcelain", "--untracked-files=no"),
            "linux-product-ui-source")
    raw = git("git", "diff", "--name-status", "--no-renames", "-z", BASE, "HEAD").split(b"\0")
    require(len(raw) == 2*len(ADDED_PATHS)+1 and raw[-1] == b"", "linux-product-ui-source-scope")
    pairs = list(zip(raw[0:-1:2], raw[1:-1:2]))
    require(all(status == b"A" for status, _ in pairs)
            and {path.decode("ascii") for _, path in pairs} == ADDED_PATHS,
            "linux-product-ui-source-scope")
    require(git("git", "rev-parse", "HEAD:release/private_product_ui_denial.py").decode().strip()
            == SHARED_VERIFIER_BLOB, "linux-product-ui-shared-verifier")


def candidate_pair(path,build):
    """Bind the previous same-invocation local receipts; not authentication."""
    from private_product_ui_denial import checked_file, unique_json
    from private_candidate import file_digest
    checked_file(path)
    size, log_sha=file_digest(path)
    require(size <= 8*1024*1024,"product-ui-candidate-log-size")
    raw=path.read_bytes()
    require(hashlib.sha256(raw).hexdigest()==log_sha,"product-ui-candidate-log-changed")
    receipts={}
    wanted={"verified-unsigned-candidate-byte-inspection",
            "disposable-runner-system-install-and-remove-verified",
            "same-job-private-install-pair-unavailable"}
    for line in raw.splitlines():
        if not line.lstrip().startswith(b"{"):
            continue
        try:
            obj=json.loads(line,object_pairs_hook=unique_json)
        except json.JSONDecodeError:
            continue
        if type(obj) is dict and obj.get("status") in wanted:
            status=obj["status"]
            require(status not in receipts,"product-ui-candidate-log-ambiguous")
            receipts[status]=obj
    require(set(receipts)==wanted,"product-ui-candidate-log-missing")
    candidate=receipts["verified-unsigned-candidate-byte-inspection"]
    installed=receipts["disposable-runner-system-install-and-remove-verified"]
    unavailable=receipts["same-job-private-install-pair-unavailable"]
    record=candidate.get("candidate")
    notices=candidate.get("noticeResources")
    require(type(record) is dict and record.get("schemaVersion")==1
            and record.get("version")=="1.0.1" and record.get("tag")=="v1.0.1"
            and record.get("target")==TARGET and record.get("sourceCommit")==build["sourceCommit"]
            and record.get("asset")=="Pixh-1.0.1-linux-x64.deb"
            and type(record.get("bytes")) is int and record["bytes"]>0
            and isinstance(record.get("sha256"),str) and re.fullmatch(r"[0-9a-f]{64}",record["sha256"]),
            "product-ui-candidate-record")
    require(candidate.get("sourceTree")==build["sourceTree"]
            and candidate.get("runId")==build["runId"] and candidate.get("runAttempt")==build["runAttempt"]
            and candidate.get("nativeProductBuild")==build
            and candidate.get("nativeSha256")==build["nativeSha256"]
            and candidate.get("scope")=="private-extracted-normal-executable"
            and all(candidate.get(flag) is True for flag in (*NORMAL_FLAGS,
                "productStartupNoMigration","productStartupNoProviderMetadata"))
            and candidate.get("systemInstallationPerformed") is False
            and candidate.get("actualSystemInstallation") is False
            and candidate.get("signatureStatus")=="not-verified" and candidate.get("publication")=="disabled"
            and candidate.get("functionalSmokeScope")=="separate-feature-workflow-gate"
            and type(notices) is dict and notices.get("projectLicenseVerified") is True
            and notices.get("licenseComplianceVerified") is False
            and isinstance(notices.get("inventorySha256"),str) and re.fullmatch(r"[0-9a-f]{64}",notices["inventorySha256"]),
            "product-ui-candidate-normal-binding")
    normal=installed.get("normalLaunch")
    require(installed.get("scope")=="native-package-install"
            and installed.get("sourceCommit")==build["sourceCommit"] and installed.get("target")==TARGET
            and installed.get("assetSha256")==record["sha256"]
            and installed.get("noticeInventorySha256")==notices["inventorySha256"]
            and installed.get("systemInstallationPerformed") is True
            and installed.get("uninstallScope")=="owned-package-or-app-removed"
            and installed.get("signatureStatus")=="not-verified"
            and installed.get("licenseComplianceVerified") is False
            and installed.get("gatekeeperOrSmartScreenVerified") is False
            and installed.get("publication")=="disabled" and type(normal) is dict
            and normal.get("scope")=="system-installed-normal-executable"
            and normal.get("systemInstallationPerformed") is False
            and type(normal.get("nativeBytes")) is int
            and normal.get("nativeBytes")==build["nativeBytes"]
            and normal.get("nativeSha256")==build["nativeSha256"]
            and normal.get("nativeProductBuild")==build
            and all(normal.get(flag) is True for flag in (*NORMAL_FLAGS,
                "productStartupNoMigration","productStartupNoProviderMetadata")),
            "product-ui-install-binding")
    # This isolated workflow does not satisfy the older native workflow's
    # authoritative job-ID guard. Never invent a same-job authenticated pair.
    require(unavailable=={"status":"same-job-private-install-pair-unavailable",
                          "reason":"authoritative-job-lookup-unavailable",
                          "sourceCommit":build["sourceCommit"],"sourceTree":build["sourceTree"],
                          "runId":build["runId"],"runAttempt":build["runAttempt"],"target":TARGET,
                          "stagingAuthorized":False,"publication":"disabled"},
            "product-ui-pair-scope")
    from staging_install_preflight import receipt_digest
    return {"candidateReceiptSha256":receipt_digest(candidate),
            "systemReceiptSha256":receipt_digest(installed),"candidateLogSha256":log_sha,
            "candidateAssetSha256":record["sha256"],"candidateAssetBytes":record["bytes"],
            "sameInvocationInstallReceiptsBound":True,"authoritativeJobPairAvailable":False,
            "installedProductStartupPolicyVerified":True,
            "installedNativeProductBuildBound":True}


def namespace_facts():
    status = dict(line.split(":", 1) for line in Path("/proc/self/status").read_text().splitlines()
                  if ":" in line)
    return {
        "uid": os.geteuid(), "namespace": os.readlink("/proc/self/ns/net"),
        # Captured by the reviewed hosted wrapper *before* unshare. Reading
        # PID 1's ns link is not portable for an unprivileged runner user.
        "parent_namespace": os.environ["PIXH_PRODUCT_UI_PARENT_NETNS"],
        "caps_effective": int(status["CapEff"].strip(), 16),
        "caps_permitted": int(status["CapPrm"].strip(), 16),
        "no_new_privs": status["NoNewPrivs"].strip(),
        "interfaces": socket.if_nameindex(),
        "addresses": json.loads(command("ip", "-j", "address", "show")),
        "routes4": json.loads(command("ip", "-j", "route", "show", "table", "all")),
        "routes6": json.loads(command("ip", "-j", "-6", "route", "show", "table", "all")),
    }


def verify_namespace(facts):
    require(facts["uid"] != 0 and facts["namespace"] != facts["parent_namespace"]
            and re.fullmatch(r"net:\[\d+\]", facts["namespace"])
            and facts["caps_effective"] == facts["caps_permitted"] == 0
            and facts["no_new_privs"] == "1"
            and facts["interfaces"] == [(1, "lo")]
            and facts["routes4"] == facts["routes6"] == [],
            "linux-product-ui-isolated-network")
    rows = facts["addresses"]
    require(type(rows) is list and len(rows) == 1 and rows[0].get("ifname") == "lo"
            and rows[0].get("addr_info") == [] and "UP" not in rows[0].get("flags", []),
            "linux-product-ui-no-network-address")
    return facts["namespace"]


def process_stamp(pid):
    fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    # after comm: state, ppid, ... starttime is field 22
    require(len(fields) >= 20, "linux-product-ui-proc-stat")
    return int(fields[1]), int(fields[19])


def verify_process(pid, parent, started, binary, namespace, work):
    require(pid > 1 and process_stamp(pid) == (parent, started)
            and Path(f"/proc/{pid}").stat().st_uid == os.geteuid()
            and Path(f"/proc/{pid}/exe").resolve(strict=True) == binary
            and Path(f"/proc/{pid}/cwd").resolve(strict=True) == work
            and os.readlink(f"/proc/{pid}/ns/net") == namespace,
            "linux-product-ui-process-identity")


def window_rows(raw):
    rows = []
    for line in raw.splitlines():
        parts = line.split(None, 4)
        require(len(parts) == 5 and re.fullmatch(r"0x[0-9a-fA-F]+", parts[0])
                and parts[2].isdigit(), "linux-product-ui-window-list")
        rows.append((int(parts[0], 16), int(parts[2]), parts[4]))
    return rows


def one(items, code):
    require(len(items) <= 1, code)
    return items[0] if items else None


def wait_for(probe, code, seconds=20):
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


class Driver:
    def __init__(self, api, pid, parent, started, native, namespace, work):
        self.a = api
        self.pid = pid
        self.parent = parent
        self.started = started
        self.native = native
        self.namespace = namespace
        self.work = work
        require(api.init() in (0, 1), "linux-product-ui-atspi-init")
        boundary("WINDOW")
        self.main = wait_for(lambda: self.window("Pixh"), "linux-product-ui-main-window", 30)

    def process(self):
        verify_process(self.pid, self.parent, self.started, self.native, self.namespace, self.work)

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
        require(wait_for(lambda: True if self.active(window) else None,
                         "linux-product-ui-focus", 5), "linux-product-ui-focus")

    def same_application(self, item, diagnostic_root=None):
        # A WebKit child may implement a remote accessible subtree, but the
        # top-level accessible's owning bus process must be the exact product.
        # Refuse an unbound or foreign subtree rather than guessing its owner.
        app = item.get_application()
        app_pid = app.get_process_id() if app is not None else None
        allowed = app is not None and app_pid == self.pid
        if not allowed and diagnostic_root is not None and diagnostic_phase == "EDIT":
            try:
                print(owner_relation(item, diagnostic_root, app, app_pid, self.pid),
                      file=sys.stderr, flush=True)
            except Exception:
                # A diagnostic must not change the original ownership denial.
                pass
        return allowed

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
        info = command("xwininfo", "-id", hex(dialog))
        properties = command("xprop", "-id", hex(dialog), "WM_TRANSIENT_FOR",
                             "_NET_WM_PID", "_NET_WM_STATE", "_NET_FRAME_EXTENTS")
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

    def main_root(self):
        require(self.window("Pixh") == self.main, "linux-product-ui-main-changed")
        return wait_for(lambda: self.top("Pixh", ("frame", "window")),
                        "linux-product-ui-main-accessible")

    def control(self, root, name, roles, enabled=True):
        return wait_for(lambda: unique_visible(root, name, roles,
                        lambda e: self.visible(e, enabled=enabled),
                        lambda e: self.same_application(e, diagnostic_root=root)),
                        "linux-product-ui-control-unavailable")

    def press(self, name):
        boundary("FOCUS")
        self.focus(self.main)
        boundary("MAIN_ROOT")
        root = self.main_root()
        boundary("CONTROL")
        item = self.control(root, name, ("push button", "button"))
        require(self.active(self.main) and self.same_application(item) and self.visible(item),
                "linux-product-ui-control-changed")
        boundary("ACTION")
        exact_action(self.a, item)

    def edit(self, name, value):
        boundary("EDIT")
        self.focus(self.main)
        root = self.main_root()
        item = self.control(root, name, ("entry", "text"))
        c = item.get_component_iface()
        require(c is not None and self.a.Component.grab_focus(c) is True
                and self.states(item, "EDITABLE", "FOCUSED")
                and self.active(self.main), "linux-product-ui-edit-focus")
        # Fixed nonsecret fixture, genuine keyboard input scoped to the
        # exact accessible focus; no DOM/script assignment.
        command("xdotool", "key", "--clearmodifiers", "ctrl+a")
        require(self.active(self.main) and self.states(item, "FOCUSED"), "linux-product-ui-edit-focus")
        command("xdotool", "type", "--clearmodifiers", "--delay", "5", "--", value)
        text = item.get_text_iface()
        require(text is not None and self.a.Text.get_text(text, 0, -1) == value,
                "linux-product-ui-edit-readback")

    def anonymous(self):
        boundary("SELECTION")
        self.focus(self.main)
        item = self.control(self.main_root(), "认证方式", ("combo box",))
        sel = item.get_selection_iface()
        require(sel is not None and item.get_child_count() <= 16, "linux-product-ui-selection")
        # Only an exactly named child reported by the actual Selection
        # interface; do not guess a menu row, offset, or key sequence.
        options = []
        for i in range(item.get_child_count()):
            child = item.get_child_at_index(i)
            if child is not None and child.get_name() == "无需密钥":
                require(self.same_application(child), "linux-product-ui-option-owner")
                options.append(i)
        require(len(options) == 1 and self.active(self.main), "linux-product-ui-option")
        require(self.a.Selection.select_child(sel, options[0]) is True,
                "linux-product-ui-selection-refused")
        selected = self.a.Selection.get_selected_child(sel, 0)
        require(self.a.Selection.get_n_selected_children(sel) == 1
                and selected is not None and selected.get_name() == "无需密钥"
                and self.same_application(selected), "linux-product-ui-selection-readback")

    def decision(self, title):
        boundary("DIALOG")
        require(title in POLICY, "linux-product-ui-dialog-policy")
        button, content = POLICY[title]
        dialog = wait_for(lambda: self.window(title), "linux-product-ui-native-dialog")
        transient = command("xprop", "-id", hex(dialog), "WM_TRANSIENT_FOR").strip()
        match = re.fullmatch(r"WM_TRANSIENT_FOR\(WINDOW\): window id # (0x[0-9a-fA-F]+)", transient)
        require(dialog != self.main and match is not None and int(match.group(1), 16) == self.main,
                "linux-product-ui-modal-parent")
        self.focus(dialog)
        frame = self.modal_frame(title, dialog)
        root = wait_for(lambda: self.dialog_root(title, frame),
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
        target = self.control(root, button, ("push button", "button"))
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
        exact_action(self.a, target)  # Send policy has only Cancel.
        wait_for(lambda: True if self.window(title) is None else None,
                 "linux-product-ui-dialog-dismissal")

    def run(self):
        print(STAGES[0], flush=True)
        self.press("设置")
        print(STAGES[1], flush=True)
        self.press("启用原生模型服务")
        self.decision(ENABLE)
        print(STAGES[2], flush=True)
        self.edit("完整 HTTPS Chat Completions 地址（不含 API Key，不自动追加路径）", ENDPOINT)
        self.edit("模型 ID", MODEL)
        self.anonymous()
        self.press("确认并创建模型配置")
        self.decision(SETUP)
        print(STAGES[3], flush=True)
        self.press("对话")
        print(STAGES[4], flush=True)
        self.edit("工作区消息", PROMPT)
        self.press("发送给模型")
        self.decision(SEND)
        print(STAGES[5], flush=True)
        boundary("READBACK")
        self.focus(self.main)
        root = self.main_root()
        for text in ("消息已保存；未批准发送。", PROMPT):
            self.control(root, text, ("label", "text", "static", "paragraph", "status bar"), enabled=False)
        require(self.window("Pixh") == self.main and self.active(self.main),
                "linux-product-ui-normal-close")
        boundary("CLOSE")
        command("wmctrl", "-ic", hex(self.main))
        print(STAGES[6], flush=True)
        print(MARKER, flush=True)


def drive(pid, parent, started, native, work):
    guard_environment(os.environ)
    verify_scratch_source(os.environ)
    namespace = verify_namespace(namespace_facts())
    require(parent == os.getppid(), "linux-product-ui-driver-parent")
    from private_candidate import file_digest
    from private_product_build import native_path, source_context, verify_product_build
    context = source_context(TARGET)
    require(native == native_path(TARGET), "linux-product-ui-driver-binary")
    verify_product_build(TARGET, native, context["sourceCommit"],
                         context["sourceTree"], file_digest(native))
    require(work.is_absolute() and work.resolve(strict=True) == work
            and work.parent == Path(os.environ["RUNNER_TEMP"]).resolve(strict=True)
            and work.name.startswith("pixh-linux-product-ui-denial-"),
            "linux-product-ui-driver-work")
    verify_process(pid, parent, started, native, namespace, work)
    import gi
    gi.require_version("Atspi", "2.0")
    from gi.repository import Atspi
    verify_atspi_api(Atspi)
    Driver(Atspi, pid, parent, started, native, namespace, work).run()


def run():
    env = os.environ.copy()
    guard_environment(env)
    verify_scratch_source(env)
    namespace = verify_namespace(namespace_facts())
    for tool in ("openbox", "wmctrl", "xdotool", "ip", "xprop", "xwininfo", "gdbus"):
        require(shutil.which(tool), "linux-product-ui-prerequisite")
    # Prove the session bus daemon is also in this isolated namespace before
    # it can provide accessibility objects from another desktop.
    bus = command("gdbus", "call", "--session", "--dest", "org.freedesktop.DBus",
                  "--object-path", "/org/freedesktop/DBus", "--method",
                  "org.freedesktop.DBus.GetConnectionUnixProcessID", "org.freedesktop.DBus")
    match = re.fullmatch(r"\(uint32 ([1-9][0-9]*),\)\s*", bus)
    require(match is not None, "linux-product-ui-bus-identity")
    bus_pid = int(match.group(1))
    require(Path(f"/proc/{bus_pid}").stat().st_uid == os.geteuid()
            and os.readlink(f"/proc/{bus_pid}/ns/net") == namespace,
            "linux-product-ui-bus-namespace")
    # Establish the private AT-SPI connection before application startup.
    # No desktop preference or global accessibility setting is changed.
    import gi
    gi.require_version("Atspi", "2.0")
    from gi.repository import Atspi
    verify_atspi_api(Atspi)
    require(Atspi.init() in (0, 1) and Atspi.get_desktop(0) is not None,
            "linux-product-ui-atspi-preflight")
    from private_candidate import file_digest
    from private_normal_launch import fresh_profile, cleanup_identity, remove_owned_profile
    from private_product_build import native_path, source_context, verify_product_build
    # Shared pure durable verifier from the exact Windows denial candidate;
    # no Windows-specific launch/firewall function is invoked.
    from private_product_ui_denial import verify_durable_state
    context = source_context(TARGET)
    native = native_path(TARGET)
    require(native.is_absolute() and native.resolve(strict=True) == native, "linux-product-ui-native-path")
    digest = file_digest(native)
    build = verify_product_build(TARGET, native, context["sourceCommit"], context["sourceTree"], digest)
    receipt_log = Path(env["RUNNER_TEMP"]).resolve(strict=True) / CANDIDATE_LOG
    bound = candidate_pair(receipt_log, build)
    app_names = {"PATH", "LANG", "LC_ALL", "DISPLAY", "XAUTHORITY", "DBUS_SESSION_BUS_ADDRESS",
                 "AT_SPI_BUS_ADDRESS", "USER", "LOGNAME", "XDG_SESSION_TYPE"}
    driver_names = {"GITHUB_ACTIONS", "CI", "RUNNER_ENVIRONMENT", "RUNNER_OS", "RUNNER_ARCH",
                    "GITHUB_REPOSITORY", "GITHUB_REPOSITORY_ID", "PIXH_PRODUCT_UI_AUDIT_INTENT",
                    "PIXH_PRODUCT_UI_PARENT_NETNS", "GITHUB_SHA", "GITHUB_RUN_ID",
                    "GITHUB_RUN_ATTEMPT", "RUNNER_TEMP", "GITHUB_EVENT_NAME", "GITHUB_JOB",
                    "GITHUB_WORKFLOW", "GITHUB_REF", "GITHUB_WORKFLOW_SHA"}
    # Cargo metadata and rustc host verification use the already installed
    # same-job toolchain/cache; these path variables are not passed to product.
    tool_names = {"CARGO_HOME", "RUSTUP_HOME", "CARGO_TARGET_DIR"}
    app_env = {k: v for k, v in env.items() if k in app_names}
    with tempfile.TemporaryDirectory(prefix="pixh-linux-product-ui-denial-",
                                     dir=Path(env["RUNNER_TEMP"]).resolve(strict=True)) as temp:
        work = Path(temp).resolve(strict=True)
        root = fresh_profile(TARGET, work, "com.ojbkxc.pixh", app_env)
        driver_env = {**app_env, **{k: env[k] for k in driver_names},
                      **{k: env[k] for k in tool_names if k in env}}
        # Preserve toolchain's normal home only in the driver process,
        # never in the app. Explicit cargo/rustup dirs are preferred.
        if "CARGO_HOME" not in driver_env or "RUSTUP_HOME" not in driver_env:
            require(env.get("HOME"), "linux-product-ui-toolchain-home")
            driver_env.setdefault("CARGO_HOME", str(Path(env["HOME"]) / ".cargo"))
            driver_env.setdefault("RUSTUP_HOME", str(Path(env["HOME"]) / ".rustup"))
        wm = subprocess.Popen(["openbox"], cwd=work, env=app_env,
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        proc = None
        try:
            time.sleep(1)
            require(wm.poll() is None, "linux-product-ui-window-manager")
            proc = subprocess.Popen([str(native)], cwd=work, env=app_env,
                                    stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            parent, started = process_stamp(proc.pid)
            require(parent == os.getpid(), "linux-product-ui-child")
            verify_process(proc.pid, parent, started, native, namespace, work)
            result = subprocess.run([sys.executable, str(Path(__file__).resolve()), "--drive",
                                     str(proc.pid), str(parent), str(started), str(native), str(work)],
                                    cwd=work, env=driver_env, stdout=subprocess.PIPE,
                                    stderr=subprocess.PIPE, timeout=180, check=False)
            seen = result.stdout.decode("ascii", errors="replace").splitlines()
            if result.returncode or tuple(seen) != (*STAGES, MARKER):
                prior = [stage for stage in STAGES if stage in seen]
                print("PIXH_PRODUCT_UI_LINUX_REFUSAL_LAST_STAGE="+(prior[-1] if prior else "NONE"))
                fixed = child_diagnostic(result.stderr)
                if fixed is not None:
                    print(fixed, flush=True)
                owner = child_owner_relation(result.stderr, fixed)
                if owner is not None:
                    print(owner, flush=True)
                raise ValueError("linux-product-ui-native-controls")
            boundary("CUSTODY")
            require(proc.wait(timeout=25) == 0, "linux-product-ui-normal-exit")
            require(verify_namespace(namespace_facts()) == namespace, "linux-product-ui-network-changed")
            identity = cleanup_identity(root, TARGET)
            durable = verify_durable_state(root)
            require(cleanup_identity(root, TARGET) == identity, "linux-product-ui-profile-identity")
            remove_owned_profile(root, TARGET, identity)
            require(not root.exists() and not root.is_symlink(), "linux-product-ui-cleanup")
        finally:
            # Only actual child process handles, no broad process-name kill.
            if proc is not None and proc.poll() is None:
                proc.kill()
                proc.wait(timeout=10)
            if wm.poll() is None:
                wm.terminate()
                wm.wait(timeout=10)
        require(verify_product_build(TARGET, native, context["sourceCommit"],
                                     context["sourceTree"], digest) == build
                and candidate_pair(receipt_log, build) == bound,
                "linux-product-ui-build-changed")
        verify_scratch_source(env)
    print(json.dumps({
        "status": "verified-native-product-ui-setup-denied-send",
        "scope": "disposable-hosted-product-ui-denial-not-model-response",
        "nativeProductBuild": build, "actualNativeWindow": True, "actualOsDialogs": True,
        "nativeSendDenied": True, "isolatedNetworkNamespaceVerified": True,
        "normalExitVerified": True, "profileRemoved": True,
        "externalModelResponseVerified": False, "publication": "disabled", **bound, **durable,
    }, separators=(",", ":")))


if __name__ == "__main__":
    try:
        parser = argparse.ArgumentParser()
        group = parser.add_mutually_exclusive_group()
        group.add_argument("--drive", nargs=5)
        group.add_argument("--preflight", action="store_true")
        args = parser.parse_args()
        if args.preflight:
            guard_environment(os.environ, private_session=False)
            verify_scratch_source(os.environ)
            print("PIXH_PRODUCT_UI_LINUX_REVIEWED_SCRATCH_READY")
        elif args.drive:
            pid, parent, started, binary, work = args.drive
            drive(int(pid), int(parent), int(started), Path(binary), Path(work))
        else:
            run()
    except Exception as error:
        print(diagnostic(error), file=sys.stderr, flush=True)
        # Fixed diagnostics only; never raw path, UI tree, environment, stderr.
        raise SystemExit("linux-product-ui-denial-audit-refused") from None
