"""Pure consistency binder for a future full, reset-only native receipt.

NOT authentication, a driver, publication approval, or a replacement for the
closed require_full_acceptance gate. A protected collector must obtain the
expected marker digest from the *exact completed successful job's* unique
reviewed acceptance step, validate Git source/tree and actual artifact bytes,
and compare the owner-reviewed driver/fixture protocol and matrix separately.
A caller who fabricates both inputs can satisfy any offline shape predicate.
Do not wire this module to the exporter until actual ordinary installed OS
interaction emits this contract and the separate provenance path is reviewed.
"""
import json

from reset_candidate_policy import (
    INTENT, VERSION, REPO, REPO_ID, WORKFLOW, WORKFLOW_PATH,
    SHA, OID, ID, canonical, sha, matches, require, unique,
)
from target_policy import ARTIFACT_EXTENSIONS, RUNNERS

SCHEMA = "pixh-reset-full-native-interaction-v1"
FEATURES = "native-team-execution-product,tauri/custom-protocol"
MAX_RECEIPT = 32 * 1024
MAX_SIBLING = 128 * 1024
MAX_ASSET = 128 * 1024 * 1024
MAX_NATIVE = 128 * 1024 * 1024
MAX_REVISION = 9_007_199_254_740_991
BASE_FIELDS = {
    "schema", "repository", "repositoryId", "intent", "version",
    "sourceCommit", "sourceTree", "workflow", "workflowPath",
    "target", "runId", "runAttempt", "jobId", "runner", "features",
    "overlaySha256", "driverInventorySha256", "fixtureProtocolSha256",
    "asset", "assetBytes", "assetSha256", "nativeBytes", "nativeSha256",
    "noticeInventorySha256", "buildReceiptSha256",
    "candidateReceiptSha256", "systemReceiptSha256",
}
EXPECTATION_FIELDS = BASE_FIELDS | {
    "markerReceiptSha256", "approvedRequestSha256", "unknownRequestSha256",
    "expectedAssistantBodySha256",
}
EVIDENCE_FIELDS = BASE_FIELDS | {"interaction", "publicationAuthorized"}


def exact_fields(row, fields, code):
    require(type(row) is dict and set(row) == fields, code)


def integer(value, low, high):
    return type(value) is int and low <= value <= high


def read_receipt(raw):
    require(type(raw) is bytes and 0 < len(raw) <= MAX_RECEIPT, "full-native-size")
    try:
        obj = json.loads(raw.decode("ascii"), object_pairs_hook=unique)
        require(type(obj) is dict and raw == canonical(obj), "full-native-canonical")
    except (UnicodeError, ValueError, RecursionError) as exc:
        raise ValueError("full-native-json") from exc
    return obj


def check_base(row):
    require(row["schema"] == SCHEMA and row["repository"] == REPO
            and type(row["repositoryId"]) is int and row["repositoryId"] == REPO_ID
            and row["intent"] == INTENT and row["version"] == VERSION
            and row["workflow"] == WORKFLOW and row["workflowPath"] == WORKFLOW_PATH
            and row["features"] == FEATURES and type(row["target"]) is str and row["target"] in RUNNERS,
            "full-native-scope")
    target = row["target"]
    require(row["runner"] == RUNNERS[target][0]
            and row["asset"] == f"Pixh-{VERSION}-{target}.{ARTIFACT_EXTENSIONS[target]}"
            and all(matches(OID, row[k]) for k in ("sourceCommit", "sourceTree"))
            and all(matches(ID, row[k]) for k in ("runId", "runAttempt", "jobId"))
            and 1 <= int(row["runAttempt"]) <= 30
            and integer(row["assetBytes"], 1, MAX_ASSET)
            and integer(row["nativeBytes"], 1, MAX_NATIVE)
            and all(matches(SHA, row[k]) for k in BASE_FIELDS if k.endswith("Sha256")),
            "full-native-binding")


def sibling_digest(obj):
    require(type(obj) is dict, "full-native-sibling-shape")
    try:
        raw = canonical(obj)
        require(0 < len(raw) <= MAX_SIBLING, "full-native-sibling-size")
    except (TypeError, ValueError, RecursionError, OverflowError) as exc:
        raise ValueError("full-native-sibling-json") from exc
    return sha(raw)


def check_siblings(row, candidate, system):
    # Full receipt is a sibling, NOT nested into either hashed receipt.
    # Actual caller must first revalidate installer/native bytes and existing
    # product/system proofs. No file is read by this pure function.
    require(sibling_digest(candidate) == row["candidateReceiptSha256"]
            and sibling_digest(system) == row["systemReceiptSha256"],
            "full-native-sibling-digest")
    record = candidate.get("candidate")
    build = candidate.get("nativeProductBuild")
    normal = system.get("normalLaunch")
    notices = candidate.get("noticeResources")
    require(all(type(x) is dict for x in (record, build, normal, notices)),
            "full-native-sibling-shape")
    require(record == {"schemaVersion": 1, "version": VERSION, "tag": "v" + VERSION,
                      "sourceCommit": row["sourceCommit"], "target": row["target"],
                      "asset": row["asset"], "bytes": row["assetBytes"],
                      "sha256": row["assetSha256"]}
            and type(record["schemaVersion"]) is int and type(record["bytes"]) is int
            and candidate.get("nativeSha256") == row["nativeSha256"]
            and all(candidate.get(k) == row[k] for k in ("sourceTree", "runId", "runAttempt"))
            and candidate.get("status") == "verified-unsigned-candidate-byte-inspection"
            and candidate.get("scope") == "private-extracted-normal-executable"
            and candidate.get("signatureStatus") == "not-verified"
            and candidate.get("publication") == "disabled"
            and notices.get("inventorySha256") == row["noticeInventorySha256"]
            and notices.get("licenseComplianceVerified") is False
            and sibling_digest(build) == row["buildReceiptSha256"]
            and all(build.get(k) == row[k] for k in ("sourceCommit", "sourceTree", "target",
                "runId", "runAttempt", "features", "overlaySha256", "nativeBytes", "nativeSha256"))
            and build.get("intent") == INTENT and build.get("version") == VERSION
            and type(build.get("nativeBytes")) is int
            and matches(SHA, build.get("baselineNativeSha256"))
            and build["baselineNativeSha256"] != row["nativeSha256"],
            "full-native-candidate-binding")
    require(system.get("status") == "disposable-runner-system-install-and-remove-verified"
            and system.get("systemInstallationPerformed") is True
            and system.get("sourceCommit") == row["sourceCommit"]
            and system.get("target") == row["target"]
            and system.get("assetSha256") == row["assetSha256"]
            and system.get("noticeInventorySha256") == row["noticeInventorySha256"]
            and system.get("signatureStatus") == "not-verified"
            and system.get("publication") == "disabled"
            and normal.get("scope") == "system-installed-normal-executable"
            and normal.get("nativeProductBuild") == build
            and type(normal.get("nativeBytes")) is int
            and normal["nativeBytes"] == row["nativeBytes"]
            and normal.get("nativeSha256") == row["nativeSha256"],
            "full-native-system-binding")


def check_interaction(x, expected):
    exact_fields(x, {"scope", "environment", "denial", "approved", "unknown", "reopen"},
                 "full-native-interaction-shape")
    # Enum describes a reviewed driver capability, not independently measured
    # confinement. Real driver must prove literal loopback + no external
    # egress in the owned ordinary installation; no fixture-only executable.
    require(x["environment"] == "ordinary-installed-native-ui-literal-loopback-no-egress",
            "full-native-interaction-environment")
    scope, deny, good, unknown, reopen = (x[k] for k in ("scope", "denial", "approved", "unknown", "reopen"))
    exact_fields(scope, {"workspaceId", "workspaceEpoch"}, "full-native-interaction-scope")
    require(all(matches(ID, v) for v in scope.values()), "full-native-interaction-scope")
    exact_fields(deny, {"taskId", "decision", "posts", "beforeRevision", "afterRevision",
                        "beforeDurableSha256", "afterDurableSha256"}, "full-native-denial-shape")
    require(matches(ID, deny["taskId"]) and deny["decision"] == "owned-native-dialog-denied"
            and type(deny["posts"]) is list and deny["posts"] == [0, 0]
            and all(type(v) is int for v in deny["posts"])
            and integer(deny["beforeRevision"], 1, MAX_REVISION)
            and type(deny["afterRevision"]) is int and deny["afterRevision"] == deny["beforeRevision"]
            and matches(SHA, deny["beforeDurableSha256"])
            and deny["afterDurableSha256"] == deny["beforeDurableSha256"],
            "full-native-denial")
    common = {"taskId", "runId", "fence", "decision", "posts", "requestSha256",
              "admittedRevision", "closedRevision", "durableReadbackSha256"}
    exact_fields(good, common | {"resultId", "assistantBodySha256", "outcome",
                                "reviewDecision", "reviewRevision"}, "full-native-approved-shape")
    exact_fields(unknown, common | {"resultId", "assistantBodySha256", "outcome",
                                   "cancelRevision", "localStop"}, "full-native-unknown-shape")
    for row, start, key in ((good, 0, "approvedRequestSha256"), (unknown, 1, "unknownRequestSha256")):
        require(all(matches(ID, row[k]) for k in ("taskId", "runId", "fence"))
                and row["decision"] == "owned-native-dialog-approved"
                and type(row["posts"]) is list and row["posts"] == [start, start + 1]
                and all(type(v) is int for v in row["posts"])
                and row["requestSha256"] == expected[key]
                and matches(SHA, row["durableReadbackSha256"])
                and integer(row["admittedRevision"], 1, MAX_REVISION)
                and integer(row["closedRevision"], row["admittedRevision"] + 1, MAX_REVISION),
                "full-native-approved-dispatch")
    require(good["taskId"] == deny["taskId"]
            and deny["afterRevision"] < good["admittedRevision"]
            and good["outcome"] == "durable-accepted-assistant-result"
            and matches(ID, good["resultId"])
            and good["assistantBodySha256"] == expected["expectedAssistantBodySha256"]
            and good["reviewDecision"] == "owned-native-dialog-accepted-result"
            and integer(good["reviewRevision"], good["closedRevision"] + 1, MAX_REVISION)
            and good["reviewRevision"] < unknown["admittedRevision"]
            and integer(unknown["cancelRevision"], unknown["admittedRevision"] + 1,
                        unknown["closedRevision"] - 1)
            and unknown["localStop"] == "owned-worker-returned-after-native-cancel"
            and unknown["taskId"] != good["taskId"] and unknown["runId"] != good["runId"]
            and unknown["fence"] != good["fence"]
            and unknown["outcome"] == "durable-remote-outcome-unknown-without-reply"
            and unknown["resultId"] is None and unknown["assistantBodySha256"] is None,
            "full-native-durable-outcomes")
    exact_fields(reopen, {"nativeSha256", "assetSha256", "posts", "beforeRevision", "afterRevision",
                          "beforeDurableSha256", "afterDurableSha256"}, "full-native-reopen-shape")
    # Digest of the ordered two final durable observations, not a second
    # independent full catalog hash or mere "reopened" boolean.
    durable = sha(canonical({"accepted": good["durableReadbackSha256"],
                             "unknown": unknown["durableReadbackSha256"]}))
    require(reopen["nativeSha256"] == expected["nativeSha256"]
            and reopen["assetSha256"] == expected["assetSha256"]
            and type(reopen["posts"]) is list and reopen["posts"] == [2, 2]
            and all(type(v) is int for v in reopen["posts"])
            and integer(reopen["beforeRevision"], unknown["closedRevision"], MAX_REVISION)
            and type(reopen["afterRevision"]) is int and reopen["afterRevision"] == reopen["beforeRevision"]
            and reopen["beforeDurableSha256"] == durable
            and reopen["afterDurableSha256"] == durable,
            "full-native-reopen-no-replay")


def bind_full_acceptance(raw, *, expected, candidate, system):
    """Consistency only. expected is supplied separately by authorized caller.

    In the future it must be re-derived from exact source/build/asset readback,
    authenticated same-run/attempt/job marker and owner-reviewed driver and
    request/result pins. Never derive expected from raw or from a sibling
    receipt alone. An all-correct return below still cannot authorize release.
    """
    exact_fields(expected, EXPECTATION_FIELDS, "full-native-expected-shape")
    check_base(expected)
    require(all(matches(SHA, expected[k]) for k in EXPECTATION_FIELDS - BASE_FIELDS)
            and expected["approvedRequestSha256"] != expected["unknownRequestSha256"],
            "full-native-expected-pins")
    row = read_receipt(raw)
    exact_fields(row, EVIDENCE_FIELDS, "full-native-receipt-shape")
    check_base(row)
    require(all(type(row[k]) is type(expected[k]) and row[k] == expected[k] for k in BASE_FIELDS)
            and row["publicationAuthorized"] is False
            and sha(raw) == expected["markerReceiptSha256"], "full-native-independent-binding")
    check_siblings(row, candidate, system)
    check_interaction(row["interaction"], expected)
    return {"schema": "pixh-reset-full-native-consistency-only-v1",
            **{k: row[k] for k in ("sourceCommit", "sourceTree", "target", "runId",
                "runAttempt", "jobId", "assetSha256", "nativeSha256", "noticeInventorySha256")},
            "fullAcceptanceSha256": expected["markerReceiptSha256"],
            "publicationAuthorized": False}
