"""Synthetic consistency predicates only; no real native evidence or I/O."""
from copy import deepcopy
import unittest

from full_acceptance_evidence import (
    BASE_FIELDS, EXPECTATION_FIELDS, FEATURES, SCHEMA, bind_full_acceptance,
)
from reset_candidate_policy import (
    INTENT, VERSION, REPO, REPO_ID, WORKFLOW, WORKFLOW_PATH, canonical, sha,
)
from target_policy import ARTIFACT_EXTENSIONS, RUNNERS


def digest(tag):
    return sha(tag.encode())


def fixture(target):
    source, tree = "a" * 40, "b" * 40
    native, asset_sha = digest("native-" + target), digest("asset-" + target)
    overlay = digest("overlay")
    notice = digest("notices")
    asset = f"Pixh-{VERSION}-{target}.{ARTIFACT_EXTENSIONS[target]}"
    build = {"schemaVersion": 2, "sourceCommit": source, "sourceTree": tree, "target": target,
             "runId": "12", "runAttempt": "2", "features": FEATURES, "overlaySha256": overlay,
             "nativeBytes": 4096, "nativeSha256": native, "baselineNativeSha256": digest("baseline"),
             "intent": INTENT, "version": VERSION}
    candidate = {"candidate": {"schemaVersion": 1, "version": VERSION, "tag": "v" + VERSION,
                               "sourceCommit": source, "target": target, "asset": asset,
                               "bytes": 8192, "sha256": asset_sha},
                 "nativeProductBuild": build, "nativeSha256": native, "sourceTree": tree,
                 "runId": "12", "runAttempt": "2", "status": "verified-unsigned-candidate-byte-inspection",
                 "scope": "private-extracted-normal-executable", "signatureStatus": "not-verified",
                 "publication": "disabled",
                 "noticeResources": {"inventorySha256": notice, "licenseComplianceVerified": False}}
    system = {"status": "disposable-runner-system-install-and-remove-verified",
              "systemInstallationPerformed": True, "sourceCommit": source, "target": target,
              "assetSha256": asset_sha, "noticeInventorySha256": notice,
              "signatureStatus": "not-verified", "publication": "disabled",
              "normalLaunch": {"scope": "system-installed-normal-executable",
                               "nativeProductBuild": build, "nativeBytes": 4096, "nativeSha256": native}}
    common = {"schema": SCHEMA, "repository": REPO, "repositoryId": REPO_ID,
              "intent": INTENT, "version": VERSION, "sourceCommit": source, "sourceTree": tree,
              "workflow": WORKFLOW, "workflowPath": WORKFLOW_PATH, "target": target,
              "runId": "12", "runAttempt": "2", "jobId": "42", "runner": RUNNERS[target][0],
              "features": FEATURES, "overlaySha256": overlay,
              "driverInventorySha256": digest("reviewed driver"), "fixtureProtocolSha256": digest("reviewed fixture"),
              "asset": asset, "assetBytes": 8192, "assetSha256": asset_sha,
              "nativeBytes": 4096, "nativeSha256": native, "noticeInventorySha256": notice,
              "buildReceiptSha256": sha(canonical(build)),
              "candidateReceiptSha256": sha(canonical(candidate)), "systemReceiptSha256": sha(canonical(system))}
    assert set(common) == BASE_FIELDS
    # Independent expected request/result pins here are synthetic fixture
    # constants, NOT from the proposed receipt, actual job log or real OS.
    pins = {"approvedRequestSha256": digest("expected request 1"),
            "unknownRequestSha256": digest("expected request 2"),
            "expectedAssistantBodySha256": digest("fixed assistant response")}
    before = digest("before denial")
    after = sha(canonical({"accepted": digest("accepted"), "unknown": digest("unknown")}))
    row = {**common, "publicationAuthorized": False, "interaction": {
        "scope": {"workspaceId": "1", "workspaceEpoch": "1"},
        "environment": "ordinary-installed-native-ui-literal-loopback-no-egress",
        "denial": {"taskId": "3", "decision": "owned-native-dialog-denied", "posts": [0, 0],
                   "beforeRevision": 10, "afterRevision": 10,
                   "beforeDurableSha256": before, "afterDurableSha256": before},
        "approved": {"taskId": "3", "runId": "4", "fence": "5", "decision": "owned-native-dialog-approved",
                     "posts": [0, 1], "requestSha256": pins["approvedRequestSha256"],
                     "admittedRevision": 11, "closedRevision": 12, "durableReadbackSha256": digest("accepted"),
                     "resultId": "6", "assistantBodySha256": pins["expectedAssistantBodySha256"],
                     "outcome": "durable-accepted-assistant-result",
                     "reviewDecision": "owned-native-dialog-accepted-result", "reviewRevision": 13},
        "unknown": {"taskId": "7", "runId": "8", "fence": "9", "decision": "owned-native-dialog-approved",
                    "posts": [1, 2], "requestSha256": pins["unknownRequestSha256"],
                    "admittedRevision": 14, "closedRevision": 16, "durableReadbackSha256": digest("unknown"),
                    "resultId": None, "assistantBodySha256": None,
                    "outcome": "durable-remote-outcome-unknown-without-reply", "cancelRevision": 15,
                    "localStop": "owned-worker-returned-after-native-cancel"},
        "reopen": {"nativeSha256": native, "assetSha256": asset_sha, "posts": [2, 2],
                   "beforeRevision": 16, "afterRevision": 16,
                   "beforeDurableSha256": after, "afterDurableSha256": after}}}
    expected = {**common, **pins, "markerReceiptSha256": sha(canonical(row))}
    assert set(expected) == EXPECTATION_FIELDS
    return row, expected, candidate, system


class FullAcceptanceEvidenceTests(unittest.TestCase):
    def test_all_supported_targets_consistency_only(self):
        for target in RUNNERS:
            row, expected, candidate, system = fixture(target)
            result = bind_full_acceptance(canonical(row), expected=expected, candidate=candidate, system=system)
            self.assertEqual(result["schema"], "pixh-reset-full-native-consistency-only-v1")
            self.assertEqual(result["fullAcceptanceSha256"], expected["markerReceiptSha256"])
            self.assertIs(result["publicationAuthorized"], False)
            self.assertNotIn("authenticated", result)
            self.assertNotIn("signingAuthorized", result)

    def test_changed_marker_not_self_authenticating(self):
        row, expected, candidate, system = fixture("linux-x64")
        row["interaction"]["approved"]["durableReadbackSha256"] = digest("different")
        with self.assertRaisesRegex(ValueError, "full-native-independent-binding"):
            bind_full_acceptance(canonical(row), expected=expected, candidate=candidate, system=system)

    def test_scope_and_identity_wrong_even_if_marker_rebound(self):
        for field, value in (("sourceCommit", "c"*40), ("sourceTree", "d"*40), ("jobId", "43"),
                             ("runAttempt", "3"), ("runId", "13"), ("assetSha256", digest("other asset")),
                             ("nativeSha256", digest("other binary")), ("driverInventorySha256", digest("other driver")),
                             ("fixtureProtocolSha256", digest("other fixture")), ("publicationAuthorized", True),
                             ("nativeBytes", True), ("target", ["linux-x64"])):
            with self.subTest(field=field):
                row, expected, candidate, system = fixture("linux-x64")
                row[field] = value
                expected["markerReceiptSha256"] = sha(canonical(row))
                with self.assertRaises(ValueError):
                    bind_full_acceptance(canonical(row), expected=expected, candidate=candidate, system=system)

    def test_rebound_semantic_errors_still_refused(self):
        for stage, key, value in (
            ("denial", "posts", [0, 1]), ("denial", "posts", [False, False]),
            ("denial", "afterRevision", 11), ("denial", "afterDurableSha256", digest("mutation")),
            ("approved", "posts", [0, 2]), ("approved", "requestSha256", digest("other request")),
            ("approved", "assistantBodySha256", digest("wrong reply")), ("approved", "decision", "synthetic-approved"),
            ("approved", "resultId", None), ("approved", "closedRevision", 11),
            ("approved", "reviewDecision", "synthetic-review"), ("approved", "reviewRevision", 12),
            ("unknown", "resultId", "6"), ("unknown", "assistantBodySha256", digest("fake reply")),
            ("unknown", "runId", "4"), ("unknown", "fence", "5"), ("unknown", "taskId", "3"),
            ("unknown", "outcome", "not-attempted"), ("unknown", "cancelRevision", 16),
            ("unknown", "localStop", "worker-still-active"),
            ("reopen", "posts", [2, 3]), ("reopen", "afterRevision", 17),
            ("approved", "durableReadbackSha256", digest("different accepted result")),
            ("reopen", "afterDurableSha256", digest("different")), ("reopen", "nativeSha256", digest("old binary")),
        ):
            with self.subTest(stage=stage, key=key):
                row, expected, candidate, system = fixture("windows-x64")
                row["interaction"][stage][key] = value
                expected["markerReceiptSha256"] = sha(canonical(row))
                with self.assertRaises(ValueError):
                    bind_full_acceptance(canonical(row), expected=expected, candidate=candidate, system=system)

    def test_sibling_mismatch_refused_even_if_receipt_shape_rebound(self):
        for side, field, value in (
            ("candidate", "nativeSha256", digest("other binary")),
            ("system", "assetSha256", digest("other installer")),
            ("system", "systemInstallationPerformed", False),
            ("system", "normalLaunch", {"scope": "synthetic-debug-binary"}),
        ):
            with self.subTest(side=side, field=field):
                row, expected, candidate, system = fixture("macos-arm64")
                obj = candidate if side == "candidate" else system
                obj[field] = value
                key = side + "ReceiptSha256"
                row[key] = expected[key] = sha(canonical(obj))
                expected["markerReceiptSha256"] = sha(canonical(row))
                with self.assertRaises(ValueError):
                    bind_full_acceptance(canonical(row), expected=expected, candidate=candidate, system=system)

    def test_partial_startup_fake_booleans_and_private_fixture_rejected(self):
        row, expected, candidate, system = fixture("linux-x64")
        for bad in ({"schema": "pixh-team-execution-installed-startup-v1",
                     "installedStartupVerified": True, "controlledExecutionVerified": True,
                     "publicationAuthorized": False},
                    {**row, "actualNativeDialogs": True},
                    {**row, "interaction": {**row["interaction"], "environment": "private-synthetic-fixture"}}):
            expect = deepcopy(expected)
            expect["markerReceiptSha256"] = sha(canonical(bad))
            with self.assertRaises(ValueError):
                bind_full_acceptance(canonical(bad), expected=expect, candidate=candidate, system=system)

    def test_hostile_sibling_input_refused_with_fixed_category(self):
        row, expected, candidate, system = fixture("linux-x64")
        cycle = {}
        cycle["recursive"] = cycle
        for bad in ({"bytes": b"not JSON"}, {0: "mixed keys", "x": 2},
                    {"nan": float("nan")}, {"big": "x" * 131073}, cycle):
            with self.assertRaisesRegex(ValueError, "full-native-sibling-json"):
                bind_full_acceptance(canonical(row), expected=expected, candidate=bad, system=system)

    def test_noncanonical_duplicate_or_missing_expected_marker_refused(self):
        row, expected, candidate, system = fixture("macos-x64")
        raw = canonical(row)
        for bad in (raw[:-1], b" " + raw, b'{"schema":"forged",' + raw[1:], b"\xff", b"x"*32769):
            with self.assertRaises(ValueError):
                bind_full_acceptance(bad, expected=expected, candidate=candidate, system=system)
        del expected["markerReceiptSha256"]
        with self.assertRaises(ValueError):
            bind_full_acceptance(raw, expected=expected, candidate=candidate, system=system)


if __name__ == "__main__":
    unittest.main()
